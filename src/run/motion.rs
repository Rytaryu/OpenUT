//! Private motion collection; producers never wait for files, locks or queues.

use std::collections::VecDeque;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};

use openut_dongle::record::{Device, EndReason};
use openut_dongle::run::Stamp;

use super::recording::budget::Limits;
use super::recording::worker::{Config, Input, Message, MotionConfig, Notice};
use super::recording::{Recording, SessionName};
use crate::motion_record::{Gap, Host, Pose, Restart, Row, Settings, Space};

pub(crate) const PRIVATE_MOTION_NOTICE: &str =
    "動きの記録を取っています。部屋の中の位置が入るので、人に渡さないでください。";
pub(crate) const TOTAL_BYTES: u64 = 4 * 1024 * 1024 * 1024;
pub(crate) const RETENTION_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// Use the resolved runtime settings for every new motion-record header.
pub(super) fn settings(config: crate::config::RunConfig) -> Settings {
    Settings {
        send_velocity: config.bridge.send_velocity,
        angular_velocity: match config.bridge.angular_velocity {
            crate::config::AngularVelocity::Off => crate::motion_record::AngularVelocity::Off,
            crate::config::AngularVelocity::Body => crate::motion_record::AngularVelocity::Body,
            crate::config::AngularVelocity::Local => crate::motion_record::AngularVelocity::Local,
        },
        extra_prediction_ms: config.bridge.extra_prediction_ms,
        stop_horizon_ms: 0,
        estimate_mode: config.estimate.mode,
        estimate_report: config.estimate.report,
        estimate_runaway: config.estimate.runaway,
        estimate_method: config.estimate.method,
        estimate_gate: config.estimate.gate,
        estimate_turn_torso_deg: config.estimate.turn_torso_deg,
        estimate_turn_foot_deg: config.estimate.turn_foot_deg,
        estimate_turn_undecided_deg: config.estimate.turn_undecided_deg,
    }
}

pub(crate) struct MotionRecording {
    recording: Recording,
    at: Stamp,
    initial_space: Space,
    started: AtomicBool,
}

fn dummy_device() -> Device {
    Device {
        vid: 0,
        pid: 0,
        interface: 0,
        usage_page: 0,
        usage: 0,
    }
}

impl MotionRecording {
    pub(crate) fn open(
        local: &Path,
        at: Stamp,
        dongle_session: Option<SessionName>,
        settings: Settings,
        initial_space: Space,
    ) -> io::Result<Self> {
        let config = Config {
            motion: Some(MotionConfig {
                settings,
                initial_space: initial_space.clone(),
                dongle_session,
            }),
            limits: Limits {
                total_bytes: TOTAL_BYTES,
                retention_ms: RETENTION_MS,
                ..Limits::default()
            },
            ..Config::default()
        };
        Self::open_with(local, at, initial_space, config)
    }

    fn open_with(
        local: &Path,
        at: Stamp,
        initial_space: Space,
        config: Config,
    ) -> io::Result<Self> {
        Ok(Self {
            recording: Recording::open_with(local, at, dummy_device(), false, config)?,
            at,
            initial_space,
            started: AtomicBool::new(false),
        })
    }

    pub(crate) fn main(&self) -> MainProducer {
        MainProducer {
            output: self.output(),
            pending_space: Some(self.initial_space.clone()),
            pending_gap: 0,
            pending_settings: VecDeque::new(),
            pending_starts: Vec::new(),
        }
    }
    pub(crate) fn client(&self) -> ClientProducer {
        ClientProducer {
            output: self.output(),
            pending_gap: 0,
        }
    }
    fn output(&self) -> Output {
        Output {
            sender: self.recording.sender().map(Transport::Worker),
            dropped: self.recording.dropped(),
            at: self.at,
        }
    }
    pub(crate) fn notices(&self) -> impl Iterator<Item = String> + '_ {
        self.recording.raw_notices().map(|notice| {
            if matches!(&notice, Notice::Started(_)) {
                self.started.store(true, Ordering::Relaxed);
            }
            motion_notice(notice)
        })
    }
    /// Consumed after draining notices; true only for a successfully opened session.
    pub(crate) fn take_started(&self) -> bool {
        self.started.swap(false, Ordering::Relaxed)
    }
    #[cfg(test)]
    pub(crate) fn finish(self, at: Stamp, reason: EndReason) -> Vec<String> {
        self.finish_with_started(at, reason).0
    }
    pub(crate) fn finish_with_started(self, at: Stamp, reason: EndReason) -> (Vec<String>, bool) {
        let observed = self.started.load(Ordering::Relaxed);
        let (lines, started) = self.recording.finish_motion_with_started(at, reason);
        (lines, started || observed)
    }

    /// A detached IO pass never creates an absent motion directory.
    pub(crate) fn cleanup_existing(local: &Path) -> io::Result<()> {
        let local = local.to_owned();
        std::thread::Builder::new()
            .name("openut-motion-cleanup".into())
            .spawn(move || {
                let settings = Settings {
                    send_velocity: false,
                    angular_velocity: crate::motion_record::AngularVelocity::Off,
                    extra_prediction_ms: 0,
                    stop_horizon_ms: 0,
                    estimate_mode: crate::config::EstimateMode::Hold,
                    estimate_report: crate::config::EstimateReport::RotationOnly,
                    estimate_runaway: false,
                    estimate_method: crate::config::EstimateMethod::Joint,
                    estimate_gate: crate::config::EstimateGate::Score,
                    estimate_turn_torso_deg: 10,
                    estimate_turn_foot_deg: 10,
                    estimate_turn_undecided_deg: 10,
                };
                let initial_space = Space {
                    t: 0,
                    cause: crate::motion_record::SpaceCause::Start,
                    axis_map: "+x+y+z".into(),
                    calibration: None,
                    body_rotation: "+x+y+z".into(),
                    body_origin: crate::motion_record::BodyOrigin::Dongle,
                    origin_offset: [0.0; 3],
                };
                let config = Config {
                    motion: Some(MotionConfig {
                        settings,
                        initial_space,
                        dongle_session: None,
                    }),
                    cleanup_only: true,
                    limits: Limits {
                        total_bytes: TOTAL_BYTES,
                        retention_ms: RETENTION_MS,
                        ..Limits::default()
                    },
                    ..Config::default()
                };
                let lines = match Recording::open_with(
                    &local,
                    Stamp {
                        mono_us: 0,
                        wall_ms: 0,
                    },
                    dummy_device(),
                    false,
                    config,
                ) {
                    Ok(recording) => recording.finish_background(
                        Stamp {
                            mono_us: 0,
                            wall_ms: 0,
                        },
                        EndReason::Complete,
                    ),
                    Err(error) => vec![motion_notice(Notice::Write(error.kind()))],
                };
                #[cfg(windows)]
                {
                    let mut log = super::AppLog::open();
                    for line in lines {
                        log.write(format_args!("{line}"));
                    }
                }
                #[cfg(not(windows))]
                let _ = lines;
            })?;
        Ok(())
    }
}

pub(crate) fn motion_notice(notice: Notice) -> String {
    match notice {
        Notice::Started(name) => format!("動きの記録を始めました（motion\\{name}）。"),
        Notice::Closed(count) => format!("動きの記録を閉じました（セグメント {count} 個）。"),
        Notice::MotionClosed(segments, dropped) => format!(
            "動きの記録を閉じました（セグメント {segments} 個、入らなかった項目 {dropped} 件）。"
        ),
        notice => format!("動きの記録: {}", notice.line()),
    }
}

enum Transport {
    Worker(SyncSender<Message>),
    #[cfg(test)]
    Test(SyncSender<Row>),
    #[cfg(test)]
    Script(Box<dyn FnMut(Row) -> Result<(), bool> + Send>),
}
struct Output {
    sender: Option<Transport>,
    dropped: Arc<AtomicU64>,
    at: Stamp,
}
impl Output {
    fn send(&mut self, row: Row, at: Stamp) -> bool {
        let result = match &mut self.sender {
            Some(Transport::Worker(sender)) => sender
                .try_send(Message {
                    input: Input::Motion(row, at),
                    gap: 0,
                })
                .map_err(|error| matches!(error, TrySendError::Disconnected(_))),
            #[cfg(test)]
            Some(Transport::Test(sender)) => sender
                .try_send(row)
                .map_err(|error| matches!(error, TrySendError::Disconnected(_))),
            #[cfg(test)]
            Some(Transport::Script(send)) => send(row),
            None => return false,
        };
        match result {
            Ok(()) => true,
            Err(disconnected) => {
                if disconnected {
                    self.sender = None;
                }
                false
            }
        }
    }
    /// Internal clock wakeups are not wire records or lost collection items.
    fn heartbeat(&mut self, at: Stamp) {
        if let Some(Transport::Worker(sender)) = &self.sender
            && matches!(
                sender.try_send(Message {
                    input: Input::Idle(at),
                    gap: 0
                }),
                Err(TrySendError::Disconnected(_))
            )
        {
            self.sender = None;
        }
    }
    fn dropped(&self, count: u64) {
        let _ = self
            .dropped
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |total| {
                Some(total.saturating_add(count))
            });
    }
    fn t(&self, t: u64) -> u64 {
        t.saturating_sub(self.at.mono_us)
    }
}

pub(crate) struct MainProducer {
    output: Output,
    pending_space: Option<Space>,
    pending_gap: u64,
    pending_settings: VecDeque<crate::config::EstimateMode>,
    pending_starts: Vec<StartMark>,
}

/// A start command, recorded with the device which it interrupts.
#[derive(Clone, Copy)]
enum StartMark {
    Host(u8),
    Restart(u8),
}

impl StartMark {
    fn row(self, t: u64) -> Row {
        match self {
            Self::Host(dev) => Row::Host(Host { t, dev }),
            Self::Restart(dev) => Row::Restart(Restart { t, dev }),
        }
    }
}

impl MainProducer {
    pub(crate) fn mark_estimate_mode(&mut self, mode: crate::config::EstimateMode) {
        self.pending_settings.push_back(mode);
    }
    /// The next flush records the change at its own stamp, with or without a
    /// pose, so it must follow before any later input is routed.
    pub(crate) fn mark_host(&mut self, dev: u8) {
        self.pending_starts.push(StartMark::Host(dev));
    }
    /// The same for a repeat of the start commands in a long loss.
    pub(crate) fn mark_restart(&mut self, dev: u8) {
        self.pending_starts.push(StartMark::Restart(dev));
    }
    /// Drops what only the routed input of this iteration could have dated.
    pub(crate) fn discard_settings(&mut self) {
        let pending = (self.pending_settings.len() + self.pending_starts.len()) as u64;
        self.pending_settings.clear();
        self.pending_starts.clear();
        self.lose(pending);
    }
    pub(crate) fn mark_space(&mut self, space: Space) {
        if self.pending_space.replace(space).is_some() {
            self.lose(1);
        }
    }
    fn lose(&mut self, count: u64) {
        self.pending_gap = self.pending_gap.saturating_add(count);
        self.output.dropped(count);
    }
    /// Shutdown has no matching outgoing pose for retained estimator events.
    /// Count them before the final flush so a main-source gap can be emitted;
    /// the shared dropped total also preserves the count if the queue is full.
    pub(crate) fn finish_estimates(&mut self, at: Stamp, events: Vec<crate::motion_record::Est>) {
        self.lose(events.len() as u64);
        self.discard_settings();
        self.flush(at, None);
    }

    pub(crate) fn flush(&mut self, at: Stamp, pose: Option<Pose>) {
        self.flush_with_est(at, pose, Vec::new());
    }
    pub(crate) fn flush_with_est(
        &mut self,
        at: Stamp,
        pose: Option<Pose>,
        events: Vec<crate::motion_record::Est>,
    ) {
        let event_count = events.len() as u64;
        // Idle captures do not establish the first pose affected by a change.
        let settings = if pose.is_some() {
            std::mem::take(&mut self.pending_settings)
        } else {
            VecDeque::new()
        };
        let starts = std::mem::take(&mut self.pending_starts);
        let marks = (settings.len() + starts.len()) as u64;
        let t = self.output.t(at.mono_us);
        if self.pending_gap > 0 {
            let row = Row::Gap(Gap::main_queue(
                t,
                self.pending_gap,
                self.pending_space.is_some(),
            ));
            if !self.output.send(row, at) {
                if pose.is_some() {
                    self.lose(1);
                }
                self.lose(event_count);
                self.lose(marks);
                return;
            }
            self.pending_gap = 0;
        }
        if let Some(space) = &self.pending_space {
            let row = Row::Space(Space { t, ..space.clone() });
            if !self.output.send(row, at) {
                if pose.is_some() {
                    self.lose(1);
                }
                self.lose(event_count);
                self.lose(marks);
                return;
            }
            self.pending_space = None;
        }
        for start in starts {
            if !self.output.send(start.row(t), at) {
                self.lose(1);
            }
        }
        if let Some(mut pose) = pose {
            for mode in settings {
                if !self.output.send(
                    Row::Setting(crate::motion_record::Setting {
                        t,
                        estimate_mode: mode,
                    }),
                    at,
                ) {
                    self.lose(1);
                }
            }
            pose.t = t;
            if !self.output.send(Row::Pose(pose), at) {
                self.lose(1 + event_count);
                return;
            }
            for mut event in events {
                event.t = t;
                if !self.output.send(Row::Est(event), at) {
                    self.lose(1);
                }
            }
        } else {
            self.lose(event_count);
            self.output.heartbeat(at);
        }
    }
    #[cfg(test)]
    pub(crate) fn test_channel(capacity: usize) -> (Self, std::sync::mpsc::Receiver<Row>) {
        let (sender, receiver) = std::sync::mpsc::sync_channel(capacity);
        (
            Self {
                output: Output {
                    sender: Some(Transport::Test(sender)),
                    dropped: Arc::new(AtomicU64::new(0)),
                    at: Stamp {
                        mono_us: 0,
                        wall_ms: 0,
                    },
                },
                pending_space: None,
                pending_gap: 0,
                pending_settings: VecDeque::new(),
                pending_starts: Vec::new(),
            },
            receiver,
        )
    }
}

pub(crate) struct ClientProducer {
    output: Output,
    pending_gap: u64,
}
impl ClientProducer {
    pub(crate) fn send(&mut self, mut row: Row) {
        let original_t = row.t().unwrap_or(self.output.at.mono_us);
        let t = self.output.t(original_t);
        match &mut row {
            Row::Vr(value) => value.t = t,
            Row::SteamVr(value) => value.t = t,
            _ => return,
        }
        let at = Stamp {
            mono_us: original_t,
            wall_ms: self
                .output
                .at
                .wall_ms
                .saturating_add(i64::try_from(t / 1_000).unwrap_or(i64::MAX)),
        };
        if self.pending_gap > 0 {
            if !self
                .output
                .send(Row::Gap(Gap::client_queue(t, self.pending_gap)), at)
            {
                self.lose();
                return;
            }
            self.pending_gap = 0;
        }
        if !self.output.send(row, at) {
            self.lose();
        }
    }
    fn lose(&mut self) {
        self.pending_gap = self.pending_gap.saturating_add(1);
        self.output.dropped(1);
    }
    #[cfg(test)]
    pub(crate) fn test_channel(capacity: usize) -> (Self, std::sync::mpsc::Receiver<Row>) {
        let (sender, receiver) = std::sync::mpsc::sync_channel(capacity);
        (
            Self {
                output: Output {
                    sender: Some(Transport::Test(sender)),
                    dropped: Arc::new(AtomicU64::new(0)),
                    at: Stamp {
                        mono_us: 0,
                        wall_ms: 0,
                    },
                },
                pending_gap: 0,
            },
            receiver,
        )
    }
}

#[cfg(test)]
mod tests;
