//! Passive, connection-local long-loss records. This component performs no I/O.

use std::{collections::VecDeque, fmt};

use openut_dongle::record::TrackerLabel;
use openut_space::{Quat, Vec3};

pub const LOSS_HINT_MS: u64 = 60_000;
pub const STILL_WINDOW_MS: u64 = 10_000;
pub const STILL_DEG: f64 = 5.0;
/// Code of a tracker's own status text when it enters standby.
pub(super) const STANDBY_CODE: u16 = 11;
// Above the expected pose rate, but bounded even if a replay clock stalls.
const MAX_WINDOW_SAMPLES: usize = 4_096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    Host,
    Client,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EndReason {
    Recovered,
    NonTracking(i8),
    Standby,
    Disconnected,
    Shutdown,
    Setup,
}

impl fmt::Display for EndReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Recovered => f.write_str("復帰"),
            Self::NonTracking(status) => write!(f, "追跡でない状態（状態 {status}）"),
            Self::Standby => f.write_str("スタンバイ"),
            Self::Disconnected => f.write_str("切断"),
            Self::Shutdown => f.write_str("終了"),
            Self::Setup => f.write_str("セットアップ"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecordKind {
    Started,
    Ended(EndReason),
}

/// Contains only public diagnostic quantities, never raw positions or identities.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Record {
    pub at_ms: u64,
    pub tracker: TrackerLabel,
    pub role: Role,
    pub kind: RecordKind,
    pub elapsed_ms: u64,
    pub max_angle_deg: Option<f64>,
    pub stationary: Option<bool>,
    pub own_loss_reported: bool,
    pub distance_m: Option<f64>,
}

impl fmt::Display for Record {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = if self.tracker.0.is_ascii_uppercase() {
            self.tracker.0
        } else {
            '?'
        };
        let role = match self.role {
            Role::Host => "ホスト",
            Role::Client => "クライアント",
            Role::Unknown => "役割未確認",
        };
        let kind = match self.kind {
            RecordKind::Started => "始まり",
            RecordKind::Ended(_) => "終わり",
        };
        write!(
            f,
            "{} ms トラッカー {label}（{role}） 長い喪失の{kind}　喪失 {:.3} 秒",
            self.at_ms,
            self.elapsed_ms as f64 / 1_000.0,
        )?;
        let period = match self.kind {
            RecordKind::Started => "直前10秒",
            RecordKind::Ended(_) => "開始時",
        };
        write!(f, "　{period}")?;
        if let Some(stationary) = self.stationary {
            write!(
                f,
                "　{}",
                if stationary {
                    "静止"
                } else {
                    "動いている"
                }
            )?;
        } else {
            f.write_str("　静止状態未確認")?;
        }
        let angle_period = match self.kind {
            RecordKind::Started => "直前10秒の",
            RecordKind::Ended(_) => "喪失中の",
        };
        match self.max_angle_deg {
            Some(angle) => write!(f, "　{angle_period}向きの変化の最大 {angle:.2}°")?,
            None => f.write_str("　向きの変化未確認")?,
        }
        write!(
            f,
            "　自身の p83:0:0 {}",
            if self.own_loss_reported {
                "あり"
            } else {
                "なし"
            },
        )?;
        if let RecordKind::Ended(reason) = self.kind {
            write!(f, "　終わり方 {reason}")?;
        }
        if let Some(distance) = self.distance_m {
            write!(f, "　復帰時の位置の距離 {distance:.2} m")?;
        }
        Ok(())
    }
}

struct Episode {
    since_ms: u64,
    started: bool,
    role: Role,
    previous_position: Option<Vec3>,
    first_rotation: Option<Quat>,
    orientation_complete: bool,
    max_angle_deg: Option<f64>,
    rotations: VecDeque<(u64, Quat)>,
    incomplete_until_ms: Option<u64>,
    stationary: Option<bool>,
    own_loss_reported: bool,
}

impl Episode {
    fn observe_rotation(&mut self, now_ms: u64, rotation: Quat) {
        let Some(rotation) = rotation.normalized() else {
            self.orientation_complete = false;
            self.incomplete_until_ms = Some(now_ms.saturating_add(STILL_WINDOW_MS));
            return;
        };
        let first = *self.first_rotation.get_or_insert(rotation);
        let angle = angle_deg(first, rotation);
        self.max_angle_deg = Some(self.max_angle_deg.unwrap_or(0.0).max(angle));
        self.rotations.push_back((now_ms, rotation));
        self.prune(now_ms);
        if self.rotations.len() > MAX_WINDOW_SAMPLES {
            self.rotations.pop_front();
            self.incomplete_until_ms = Some(now_ms.saturating_add(STILL_WINDOW_MS));
        }
    }

    fn prune(&mut self, now_ms: u64) {
        let cutoff = now_ms.saturating_sub(STILL_WINDOW_MS);
        while self.rotations.front().is_some_and(|(at, _)| *at < cutoff) {
            self.rotations.pop_front();
        }
    }

    fn recent_angle(&self, now_ms: u64) -> Option<f64> {
        if self
            .incomplete_until_ms
            .is_some_and(|until| now_ms <= until)
        {
            return None;
        }
        let (_, first) = self.rotations.front()?;
        Some(
            self.rotations
                .iter()
                .map(|(_, rotation)| angle_deg(*first, *rotation))
                .fold(0.0, f64::max),
        )
    }
}

/// One detector belongs to one anonymous tracker on one connection.
pub struct Detector {
    tracker: TrackerLabel,
    now_ms: u64,
    tracked: bool,
    standby: bool,
    last_position: Option<Vec3>,
    episode: Option<Episode>,
    excluded: bool,
    /// Positions still come from the map that setup is replacing.
    on_replaced_map: bool,
}

impl Detector {
    pub fn new(tracker: TrackerLabel) -> Self {
        Self {
            tracker,
            now_ms: 0,
            tracked: false,
            standby: false,
            last_position: None,
            episode: None,
            excluded: false,
            on_replaced_map: false,
        }
    }

    /// Setup replaces the map, so its losses are neither counted nor compared
    /// with positions from the previous map. Tracking evidence is still kept.
    pub fn set_excluded(&mut self, at_ms: u64, excluded: bool) -> Vec<Record> {
        if self.excluded == excluded {
            return Vec::new();
        }
        self.excluded = excluded;
        self.on_replaced_map = excluded;
        if !excluded {
            self.now_ms = self.now_ms.max(at_ms);
            return Vec::new();
        }
        let records = self.finish(at_ms, EndReason::Setup);
        self.last_position = None;
        records
    }

    pub(crate) fn set_role(&mut self, role: Role) {
        if role != Role::Unknown
            && let Some(episode) = &mut self.episode
        {
            episode.role = role;
        }
    }

    pub fn observe_pose(
        &mut self,
        at_ms: u64,
        status: i8,
        rotation: Quat,
        position: Vec3,
        role: Role,
    ) -> Vec<Record> {
        self.now_ms = self.now_ms.max(at_ms);
        if self.standby {
            return Vec::new();
        }
        self.set_role(role);
        if !matches!(status, 3 | 4) {
            let reason = if status == 2 {
                EndReason::Recovered
            } else {
                EndReason::NonTracking(status)
            };
            let distance = (status == 2)
                .then_some(position)
                .filter(|value| finite(*value));
            let records = self.end_episode(reason, distance);
            if status == 2 {
                self.tracked = true;
                self.last_position = finite(position).then_some(position);
            } else {
                self.leave_replaced_map();
            }
            return records;
        }
        self.leave_replaced_map();
        if !self.tracked || self.excluded {
            return Vec::new();
        }
        let episode = self.episode.get_or_insert_with(|| Episode {
            since_ms: self.now_ms,
            started: false,
            role,
            previous_position: self.last_position,
            first_rotation: None,
            orientation_complete: true,
            max_angle_deg: None,
            rotations: VecDeque::new(),
            incomplete_until_ms: None,
            stationary: None,
            own_loss_reported: false,
        });
        if role != Role::Unknown {
            episode.role = role;
        }
        episode.observe_rotation(self.now_ms, rotation);
        self.advance_to(self.now_ms)
    }

    pub fn observe_status(&mut self, at_ms: u64, own: bool, code: u16) -> Vec<Record> {
        self.now_ms = self.now_ms.max(at_ms);
        if !own {
            return Vec::new();
        }
        if code == STANDBY_CODE {
            return self.finish(self.now_ms, EndReason::Standby);
        }
        if code == 0
            && let Some(episode) = &mut self.episode
        {
            episode.own_loss_reported = true;
        }
        Vec::new()
    }

    pub fn advance_to(&mut self, at_ms: u64) -> Vec<Record> {
        self.now_ms = self.now_ms.max(at_ms);
        let Some(episode) = &mut self.episode else {
            return Vec::new();
        };
        episode.prune(self.now_ms);
        let elapsed_ms = self.now_ms.saturating_sub(episode.since_ms);
        if episode.started || elapsed_ms < LOSS_HINT_MS {
            return Vec::new();
        }
        episode.started = true;
        let angle = episode.recent_angle(self.now_ms);
        // Treat exact threshold equality as moving despite quaternion roundoff.
        episode.stationary = angle.map(|value| value + 1e-9 < STILL_DEG);
        vec![Record {
            at_ms: self.now_ms,
            tracker: self.tracker,
            role: episode.role,
            kind: RecordKind::Started,
            elapsed_ms,
            max_angle_deg: angle,
            stationary: episode.stationary,
            own_loss_reported: episode.own_loss_reported,
            distance_m: None,
        }]
    }

    pub fn finish(&mut self, at_ms: u64, reason: EndReason) -> Vec<Record> {
        self.now_ms = self.now_ms.max(at_ms);
        let records = self.end_episode(reason, None);
        if matches!(
            reason,
            EndReason::Standby | EndReason::Disconnected | EndReason::Shutdown
        ) {
            self.tracked = false;
            self.last_position = None;
        }
        if reason == EndReason::Standby {
            self.standby = true;
        }
        records
    }

    /// Reports keep arriving on the previous map until the start command takes
    /// effect. The first untracked report shows that those positions are stale.
    fn leave_replaced_map(&mut self) {
        if std::mem::take(&mut self.on_replaced_map) {
            self.last_position = None;
        }
    }

    fn end_episode(&mut self, reason: EndReason, position: Option<Vec3>) -> Vec<Record> {
        // A terminal event can arrive before this timestamp's timer callback.
        // Qualify the elapsed loss before taking it, preserving start/end order
        // without requiring the caller to have advanced the timer first.
        let mut records = self.advance_to(self.now_ms);
        let Some(episode) = self.episode.take().filter(|episode| episode.started) else {
            return records;
        };
        let distance_m = position
            .zip(episode.previous_position)
            .map(|(current, previous)| (current - previous).norm())
            .filter(|distance| distance.is_finite());
        records.push(Record {
            at_ms: self.now_ms,
            tracker: self.tracker,
            role: episode.role,
            kind: RecordKind::Ended(reason),
            elapsed_ms: self.now_ms.saturating_sub(episode.since_ms),
            max_angle_deg: episode
                .orientation_complete
                .then_some(episode.max_angle_deg)
                .flatten(),
            stationary: episode.stationary,
            own_loss_reported: episode.own_loss_reported,
            distance_m,
        });
        records
    }
}

fn finite(value: Vec3) -> bool {
    [value.x, value.y, value.z].into_iter().all(f64::is_finite)
}

fn angle_deg(first: Quat, next: Quat) -> f64 {
    let dot = first.w * next.w + first.x * next.x + first.y * next.y + first.z * next.z;
    2.0 * dot.abs().clamp(0.0, 1.0).acos().to_degrees()
}

#[cfg(test)]
mod tests;
