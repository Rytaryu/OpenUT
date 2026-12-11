//! Tracker-map scan orientation and progress. All input times use one clock.

use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

use openut_core::event::PoseStatus;
use openut_space::{Handedness, Mat3, Quat, SignedAxis, Vec3};

use super::AreaOutcome;

const AREAS_PER_HEIGHT: u8 = 4;
const MARKS_PER_AREA: u8 = 8;
const ANGLE_EPSILON: f64 = 1e-9;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProgressMode {
    Pose,
    Timer,
    Button,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScanSettings {
    pub up_axis: SignedAxis,
    pub camera_axis: SignedAxis,
    /// Preserving is right-handed and reversing is left-handed.
    pub handedness: Handedness,
    pub progress: ProgressMode,
    pub level_deg: f64,
    pub reach_up_deg: f64,
    pub reach_down_deg: f64,
    pub reach_side_deg: f64,
    pub turn_tol_deg: f64,
    pub max_turn_deg_s: f64,
    pub hold: Duration,
    pub next_area: Duration,
    pub high_next: Duration,
    pub turn_hold: Duration,
    pub overspeed_hold: Duration,
    pub lost_show: Duration,
    pub area_max: Duration,
    pub area_timer: Duration,
}

impl Default for ScanSettings {
    fn default() -> Self {
        Self {
            up_axis: SignedAxis::PosY,
            camera_axis: SignedAxis::NegY,
            handedness: Handedness::Preserving,
            progress: ProgressMode::Pose,
            level_deg: 25.0,
            reach_up_deg: 40.0,
            reach_down_deg: 25.0,
            reach_side_deg: 45.0,
            turn_tol_deg: 25.0,
            max_turn_deg_s: 180.0,
            hold: Duration::from_millis(200),
            next_area: Duration::from_millis(4_400),
            high_next: Duration::from_millis(4_900),
            turn_hold: Duration::from_millis(1_500),
            overspeed_hold: Duration::from_secs(1),
            lost_show: Duration::from_millis(500),
            area_max: Duration::from_secs(60),
            area_timer: Duration::from_secs(25),
        }
    }
}

/// Validated directional thresholds and next-area heading tolerance.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScanConfig(ScanSettings);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScanConfigError {
    InvalidAngles,
    ZeroAreaDuration,
}

impl fmt::Display for ScanConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidAngles => "scan angles or rotation rate are out of range",
            Self::ZeroAreaDuration => "scan area durations must be positive",
        })
    }
}

impl std::error::Error for ScanConfigError {}

impl TryFrom<ScanSettings> for ScanConfig {
    type Error = ScanConfigError;

    fn try_from(settings: ScanSettings) -> Result<Self, Self::Error> {
        if !(0.0..90.0).contains(&settings.level_deg)
            || ![
                settings.reach_up_deg,
                settings.reach_down_deg,
                settings.reach_side_deg,
            ]
            .into_iter()
            .all(|degrees| degrees.is_finite() && degrees > 0.0 && degrees <= 90.0)
            || !settings.turn_tol_deg.is_finite()
            || settings.turn_tol_deg <= 0.0
            || settings.turn_tol_deg >= 45.0
            || !settings.max_turn_deg_s.is_finite()
            || settings.max_turn_deg_s <= 0.0
        {
            return Err(ScanConfigError::InvalidAngles);
        }
        if settings.area_max.is_zero() || settings.area_timer.is_zero() {
            return Err(ScanConfigError::ZeroAreaDuration);
        }
        Ok(Self(settings))
    }
}

impl ScanConfig {
    pub fn with_lost_show(mut self, lost_show: Duration) -> Self {
        self.0.lost_show = lost_show;
        self
    }

    pub fn progress_mode(self) -> ProgressMode {
        self.0.progress
    }

    pub fn reach_angles(self) -> ReachAngles {
        ReachAngles {
            up_deg: self.0.reach_up_deg,
            down_deg: self.0.reach_down_deg,
            side_deg: self.0.reach_side_deg,
        }
    }

    pub fn next_area_delay(self) -> Duration {
        self.0.next_area
    }

    pub fn high_next_delay(self) -> Duration {
        self.0.high_next
    }

    pub fn level_angle(self, orientation: Quat) -> Option<f64> {
        let facing = self.facing(orientation.normalized()?);
        let elevation = facing.dot(self.up());
        Some(
            elevation
                .abs()
                .atan2((facing - self.up() * elevation).norm())
                .to_degrees(),
        )
    }

    pub fn level_ok(self, orientation: Quat) -> bool {
        orientation
            .normalized()
            .and_then(|unit| self.level_forward(self.facing(unit)))
            .is_some()
    }

    fn facing(self, unit: Quat) -> Vec3 {
        unit.rotate(unit_axis(self.0.camera_axis))
    }

    fn up(self) -> Vec3 {
        unit_axis(self.0.up_axis)
    }

    fn left(self, forward: Vec3) -> Vec3 {
        let up = self.up();
        let cross = Vec3::new(
            up.y * forward.z - up.z * forward.y,
            up.z * forward.x - up.x * forward.z,
            up.x * forward.y - up.y * forward.x,
        );
        match self.0.handedness {
            Handedness::Preserving => cross,
            Handedness::Reversing => cross * -1.0,
        }
    }

    fn area_basis(self, forward: Vec3) -> Mat3 {
        let right = self.left(forward) * -1.0;
        let up = self.up();
        let back = forward * -1.0;
        Mat3::new([
            [right.x, up.x, back.x],
            [right.y, up.y, back.y],
            [right.z, up.z, back.z],
        ])
    }

    fn level_forward(self, facing: Vec3) -> Option<Vec3> {
        let up = self.up();
        let elevation = facing.dot(up);
        let horizontal = facing - up * elevation;
        let length = horizontal.norm();
        let level = elevation.abs().atan2(length).to_degrees();
        (length > f64::EPSILON && within(level, self.0.level_deg))
            .then(|| horizontal * length.recip())
    }

    fn aim(self, facing: Vec3, forward: Vec3) -> Option<Aim> {
        let amplitude = angle_deg(facing, forward);
        if amplitude < 1.0 {
            return Some(Aim { x: 0.0, y: 0.0 });
        }
        if !within(amplitude, 179.0) {
            return None;
        }
        // The left and up components omit the forward component by construction.
        let x = facing.dot(self.left(forward));
        let y = facing.dot(self.up());
        let scale = amplitude / x.hypot(y);
        Some(Aim {
            x: x * scale,
            y: y * scale,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CenterError {
    MissingPose,
    NotLevel,
}

impl fmt::Display for CenterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::MissingPose => "a valid tracker orientation is required to center a pose scan",
            Self::NotLevel => "the tracker is not level enough to center a pose scan",
        })
    }
}

impl std::error::Error for CenterError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScanHeight {
    Low,
    High,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TurnDirection {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum AreaQuality {
    Unknown,
    Good,
    Fair,
    Poor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScanHint {
    TrackingLost,
    MoveSlowly,
}

/// Degrees from the area's forward direction. Positive x is left, positive y is up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aim {
    pub x: f64,
    pub y: f64,
}

/// Directional reach thresholds shared by counting and the UI's active arc.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReachAngles {
    pub up_deg: f64,
    pub down_deg: f64,
    pub side_deg: f64,
}

impl ReachAngles {
    fn threshold(self, direction: usize) -> f64 {
        [self.up_deg, self.down_deg, self.side_deg, self.side_deg][direction]
    }
}

/// Returns up/down/left/right as 0/1/2/3, including the approved tie order.
pub fn reached_direction(aim: Option<Aim>, angles: ReachAngles) -> Option<usize> {
    let aim = aim.filter(|aim| aim.x.is_finite() && aim.y.is_finite())?;
    let components = [aim.y, -aim.y, aim.x, -aim.x];
    (0..4).find(|&direction| {
        let component = components[direction];
        let other = if direction < 2 {
            aim.x.abs()
        } else {
            aim.y.abs()
        };
        component + ANGLE_EPSILON >= angles.threshold(direction)
            && component + ANGLE_EPSILON >= other
    })
}

fn component(aim: Aim, direction: usize) -> f64 {
    [aim.y, -aim.y, aim.x, -aim.x][direction]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScanView {
    pub area: u8,
    /// Completed up, down, left, and right passes.
    pub marks: [u8; 4],
    pub armed: bool,
    pub aim: Option<Aim>,
    /// Unit rotation in the current area's model axes, including camera roll.
    pub orientation: Option<Quat>,
    pub hint: Option<ScanHint>,
    pub area_done: bool,
    pub quality: Option<AreaQuality>,
}

/// Transitions caused by one input. The current area remains available after completion.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScanUpdate {
    pub marks_added: u8,
    pub area_finished: Option<AreaQuality>,
    pub next_area_started: bool,
    /// First passes in all four directions, or completion of area 0/4.
    pub height_ready: bool,
    pub entry_trigger: Option<AreaStartTrigger>,
    pub turns_kept: [Option<KeptTurn>; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AreaStartTrigger {
    Facing,
    Kept,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeptTurn {
    pub area: u8,
    pub candidate: Option<TurnDirection>,
    pub dwell_ms: u64,
    pub lost_ms: u64,
}

#[derive(Clone, Copy)]
struct HeadingDwell {
    since: Duration,
    lost: Duration,
    lost_since: Option<Duration>,
}

impl HeadingDwell {
    fn new(at: Duration, tracking: bool) -> Self {
        Self {
            since: at,
            lost: Duration::ZERO,
            lost_since: (!tracking).then_some(at),
        }
    }

    fn tracking(&mut self, at: Duration, tracking: bool) {
        if tracking {
            if let Some(since) = self.lost_since.take() {
                self.lost = self.lost.saturating_add(at.saturating_sub(since));
            }
        } else if self.lost_since.is_none() {
            self.lost_since = Some(at);
        }
    }

    fn lost_at(self, at: Duration) -> Duration {
        self.lost.saturating_add(
            self.lost_since
                .map_or(Duration::ZERO, |since| at.saturating_sub(since)),
        )
    }
}

#[derive(Clone, Copy)]
struct RetainedHeading {
    completed: Duration,
}

/// Per-area counters. Elapsed time excludes every non-tracking interval.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScanMetrics {
    pub elapsed_ms: u64,
    pub lost_ms: u64,
    pub loss_count: u32,
    pub overspeed_count: u32,
    pub overspeed_notice_count: u32,
}

#[derive(Clone, Copy)]
struct Center {
    orientation: Quat,
    forward: Vec3,
    model_to_body: Mat3,
}

#[derive(Clone, Copy)]
struct Observation {
    facing: Vec3,
    orientation: Quat,
    fast: bool,
}

struct Area {
    index: u8,
    forward: Option<Vec3>,
    started: Duration,
    finished: Option<Duration>,
    marks: [u8; 4],
    armed: bool,
    last_mark: Option<usize>,
    hold: Option<(usize, Duration)>,
    disturbed: bool,
    lost: Duration,
    loss_count: u32,
    overspeed_count: u32,
    overspeed_notice_count: u32,
    height_ready: bool,
}

#[derive(Clone, Copy)]
struct CompletedArea {
    quality: AreaQuality,
    outcome: AreaOutcome,
}

impl Area {
    fn new(
        index: u8,
        started: Duration,
        forward: Option<Vec3>,
        lost_since: Option<Duration>,
    ) -> Self {
        Self {
            index,
            forward,
            started,
            finished: None,
            marks: [0; 4],
            armed: false,
            last_mark: None,
            hold: None,
            disturbed: false,
            lost: Duration::ZERO,
            loss_count: u32::from(lost_since.is_some()),
            overspeed_count: 0,
            overspeed_notice_count: 0,
            height_ready: false,
        }
    }

    fn lost_time(&self, at: Duration, lost_since: Option<Duration>) -> Duration {
        self.lost.saturating_add(
            lost_since
                .filter(|_| self.finished.is_none())
                .map_or(Duration::ZERO, |since| {
                    at.saturating_sub(since.max(self.started))
                }),
        )
    }

    fn elapsed(&self, at: Duration, lost_since: Option<Duration>) -> Duration {
        self.finished
            .unwrap_or(at)
            .saturating_sub(self.started)
            .saturating_sub(self.lost_time(at, lost_since))
    }

    fn ready(&mut self, update: &mut ScanUpdate) {
        if self.index.is_multiple_of(AREAS_PER_HEIGHT)
            && !self.height_ready
            && (self.marks.iter().all(|count| *count >= 1) || self.finished.is_some())
        {
            self.height_ready = true;
            update.height_ready = true;
        }
    }

    fn has_next_at_height(&self) -> bool {
        self.index % AREAS_PER_HEIGHT < AREAS_PER_HEIGHT - 1
    }
}

#[derive(Clone, Copy)]
struct PendingHeight {
    height: ScanHeight,
    earliest: Duration,
}

/// Counts scan passes without sending commands, reading clocks, or creating UI.
pub struct Scanner {
    config: ScanConfig,
    center: Option<Center>,
    turn_direction: Option<TurnDirection>,
    area: Option<Area>,
    completed: [Option<CompletedArea>; 8],
    now: Duration,
    last_pose: Option<Observation>,
    history: VecDeque<(Duration, Quat)>,
    pending_height: Option<PendingHeight>,
    turn_dwell: [Option<HeadingDwell>; 2],
    retained_heading: [Option<RetainedHeading>; 2],
    status: PoseStatus,
    lost_since: Option<Duration>,
    overspeed_until: Duration,
}

impl Scanner {
    pub(super) fn forget_heading(&mut self) {
        self.turn_dwell = [None; 2];
        self.retained_heading = [None; 2];
    }

    pub fn new(config: ScanConfig, center: Option<Quat>) -> Result<Self, CenterError> {
        let center = if config.0.progress == ProgressMode::Pose {
            let orientation = center
                .and_then(Quat::normalized)
                .ok_or(CenterError::MissingPose)?;
            let forward = config
                .level_forward(config.facing(orientation))
                .ok_or(CenterError::NotLevel)?;
            let facing = config.facing(orientation);
            // The level check excludes opposite vectors, so this is the
            // shortest rotation that makes the centered camera horizontal.
            let axis = Vec3::new(
                facing.y * forward.z - facing.z * forward.y,
                facing.z * forward.x - facing.x * forward.z,
                facing.x * forward.y - facing.y * forward.x,
            );
            let level = Quat::new(1.0 + facing.dot(forward), axis.x, axis.y, axis.z)
                .normalized()
                .ok_or(CenterError::NotLevel)?;
            let straight = (level * orientation).to_matrix();
            Some(Center {
                orientation,
                forward,
                model_to_body: straight.transpose() * config.area_basis(forward),
            })
        } else {
            None
        };
        Ok(Self {
            config,
            center,
            turn_direction: None,
            area: None,
            completed: [None; 8],
            now: Duration::ZERO,
            last_pose: None,
            history: VecDeque::new(),
            pending_height: None,
            turn_dwell: [None; 2],
            retained_heading: [None; 2],
            status: PoseStatus::Ok,
            lost_since: None,
            overspeed_until: Duration::ZERO,
        })
    }

    /// Queues an introduction. Geometry, dwell, and minimum delay are owned here.
    /// Returns acceptance of the queue; the actual start is a later update pulse.
    pub fn start_height_after(
        &mut self,
        height: ScanHeight,
        at: Duration,
        minimum: Duration,
    ) -> bool {
        if at < self.now || self.pending_height.is_some() || self.height_index(height).is_none() {
            return false;
        }
        self.now = at;
        self.pending_height = Some(PendingHeight {
            height,
            earliest: at.saturating_add(minimum),
        });
        self.turn_dwell = [None; 2];
        self.retained_heading = [None; 2];
        // The low introduction starts on the center button, whose valid pose is known.
        if height == ScanHeight::Low
            && self.last_pose.is_none()
            && let Some(center) = self.center
        {
            self.last_pose = Some(Observation {
                facing: self.config.facing(center.orientation),
                orientation: center.orientation,
                fast: false,
            });
        }
        if let Some(pose) = self.last_pose {
            self.observe_heading(at, Some(pose.facing));
        }
        true
    }

    fn height_index(&self, height: ScanHeight) -> Option<u8> {
        match (height, &self.area) {
            (ScanHeight::Low, None) => Some(0),
            (ScanHeight::High, Some(area))
                if area.index == AREAS_PER_HEIGHT - 1 && area.finished.is_some() =>
            {
                Some(AREAS_PER_HEIGHT)
            }
            _ => None,
        }
    }

    /// Low-level immediate entry; production introductions use `start_height_after`.
    pub fn start_height(&mut self, height: ScanHeight, at: Duration) -> bool {
        if at < self.now {
            return false;
        }
        let Some(index) = self.height_index(height) else {
            return false;
        };
        self.now = at;
        self.start_area(index, at, self.center.map(|center| center.forward));
        true
    }

    fn start_area(&mut self, index: u8, at: Duration, forward: Option<Vec3>) {
        let mut area = Area::new(index, at, forward, self.lost_since);
        area.disturbed = matches!(self.status, PoseStatus::Lost | PoseStatus::RecentlyLost);
        if self.status == PoseStatus::Ok {
            area.armed = self
                .last_pose
                .zip(forward)
                .and_then(|(pose, forward)| self.config.aim(pose.facing, forward))
                .is_some_and(|aim| {
                    reached_direction(Some(aim), self.config.reach_angles()).is_none()
                });
        }
        self.area = Some(area);
        self.pending_height = None;
        self.turn_dwell = [None; 2];
        self.retained_heading = [None; 2];
    }

    pub fn view(&self) -> Option<ScanView> {
        let area = self.area.as_ref()?;
        let pose = self.last_pose;
        let hint = if self.status != PoseStatus::Ok {
            Some(ScanHint::TrackingLost)
        } else if self.now < self.overspeed_until || pose.is_some_and(|item| item.fast) {
            Some(ScanHint::MoveSlowly)
        } else {
            None
        };
        Some(ScanView {
            area: area.index,
            marks: area.marks,
            armed: area.armed,
            aim: pose
                .zip(area.forward)
                .and_then(|(pose, forward)| self.config.aim(pose.facing, forward)),
            orientation: pose.zip(self.center).zip(area.forward).and_then(
                |((pose, center), forward)| {
                    Quat::from_matrix(
                        self.config.area_basis(forward).transpose()
                            * pose.orientation.to_matrix()
                            * center.model_to_body,
                    )
                },
            ),
            hint,
            area_done: area.finished.is_some(),
            quality: self.completed[usize::from(area.index)].map(|completed| completed.quality),
        })
    }

    pub fn metrics(&self) -> Option<ScanMetrics> {
        let area = self.area.as_ref()?;
        Some(ScanMetrics {
            elapsed_ms: millis(area.elapsed(self.now, self.lost_since)),
            lost_ms: millis(area.lost_time(self.now, self.lost_since)),
            loss_count: area.loss_count,
            overspeed_count: area.overspeed_count,
            overspeed_notice_count: area.overspeed_notice_count,
        })
    }

    /// Updates tracking during an introduction without progressing or turning an area.
    pub fn tracking(&mut self, at: Duration, status: PoseStatus) -> ScanUpdate {
        if at >= self.now {
            self.now = at;
            self.disarm_lost(at);
            self.set_tracking(at, status);
            self.last_pose = None;
            return ScanUpdate {
                turns_kept: self.observe_heading(at, None),
                ..ScanUpdate::default()
            };
        }
        ScanUpdate::default()
    }

    fn set_tracking(&mut self, at: Duration, status: PoseStatus) {
        self.status = status;
        if status == PoseStatus::Ok {
            if let Some(since) = self.lost_since.take() {
                self.last_pose = None;
                self.history.clear();
                if let Some(area) = self.area.as_mut().filter(|area| area.finished.is_none()) {
                    area.lost = area
                        .lost
                        .saturating_add(at.saturating_sub(since.max(area.started)));
                }
            }
        } else {
            self.history.clear();
            if self.lost_since.is_none() {
                self.lost_since = Some(at);
                if let Some(area) = self.area.as_mut().filter(|area| area.finished.is_none()) {
                    area.loss_count = area.loss_count.saturating_add(1);
                }
            }
            if let Some(area) = self.area.as_mut() {
                area.hold = None;
                if area.finished.is_none() {
                    area.disturbed |= matches!(status, PoseStatus::Lost | PoseStatus::RecentlyLost);
                }
            }
        }
        self.disarm_lost(at);
    }

    fn disarm_lost(&mut self, at: Duration) {
        if self
            .lost_since
            .is_some_and(|since| at - since >= self.config.0.lost_show)
            && let Some(area) = self.area.as_mut()
        {
            area.armed = false;
            area.last_mark = None;
        }
    }

    pub fn turn_direction(&self) -> Option<TurnDirection> {
        self.turn_direction
    }

    pub fn area_direction(&self) -> Option<Vec3> {
        self.area.as_ref()?.forward
    }

    pub fn results(&self) -> [Option<AreaQuality>; 8] {
        self.completed.map(|area| area.map(|area| area.quality))
    }

    pub fn outcomes(&self) -> [AreaOutcome; 8] {
        self.completed
            .map(|area| area.map_or(AreaOutcome::Todo, |area| area.outcome))
    }

    pub fn overall_result(&self) -> Option<AreaQuality> {
        if self.completed.iter().any(Option::is_none) {
            return None;
        }
        self.completed
            .iter()
            .flatten()
            .map(|area| area.quality)
            .max()
    }

    pub fn tick(&mut self, at: Duration) -> ScanUpdate {
        self.advance(at, false).unwrap_or_default()
    }

    pub fn note_overspeed(&mut self, at: Duration) -> ScanUpdate {
        let Some(update) = self.advance(at, false) else {
            return ScanUpdate::default();
        };
        if self.config.0.progress == ProgressMode::Pose {
            self.overspeed_until = at.saturating_add(self.config.0.overspeed_hold);
            if let Some(area) = self.area.as_mut().filter(|area| area.finished.is_none()) {
                area.disturbed = true;
                area.hold = None;
                area.overspeed_notice_count = area.overspeed_notice_count.saturating_add(1);
            }
        }
        update
    }

    pub fn press(&mut self, at: Duration) -> ScanUpdate {
        let Some(mut update) = self.advance(at, false) else {
            return ScanUpdate::default();
        };
        if self.config.0.progress == ProgressMode::Button
            && self.lost_since.is_none()
            && let Some(area) = self.area.as_mut().filter(|area| area.finished.is_none())
        {
            area.marks = [2; 4];
            update.marks_added = MARKS_PER_AREA;
            self.finish_area(at, AreaQuality::Unknown, AreaOutcome::Done, &mut update);
        }
        update
    }

    /// Valid orientations can establish a heading while tracking is lost.
    pub fn observe(
        &mut self,
        at: Duration,
        orientation: Option<Quat>,
        status: PoseStatus,
    ) -> ScanUpdate {
        if at < self.now {
            return ScanUpdate::default();
        }
        self.disarm_lost(at);
        self.set_tracking(at, status);
        let unit = orientation
            .filter(|_| {
                matches!(
                    status,
                    PoseStatus::Ok | PoseStatus::Lost | PoseStatus::RecentlyLost
                )
            })
            .and_then(Quat::normalized);
        let facing = if let Some((center, unit)) = self.center.zip(unit) {
            self.store_pose(at, center, unit, status == PoseStatus::Ok);
            Some(self.config.facing(unit))
        } else {
            self.last_pose = None;
            self.history.clear();
            if let Some(area) = self.area.as_mut() {
                area.hold = None;
            }
            None
        };
        let turns_kept = self.observe_heading(at, facing);
        let Some(mut update) = self.advance(at, true) else {
            return ScanUpdate::default();
        };
        update.turns_kept = turns_kept;
        if self.config.0.progress == ProgressMode::Pose
            && status == PoseStatus::Ok
            && self.pending_height.is_none()
        {
            self.count_pose(at, &mut update);
        }
        self.finish_expired_area(at, &mut update);
        update
    }

    fn store_pose(&mut self, at: Duration, center: Center, unit: Quat, tracking: bool) {
        let relative_orientation = unit * center.orientation.conjugate();
        let cutoff = at.saturating_sub(Duration::from_millis(50));
        let reference = self
            .history
            .iter()
            .rev()
            .find(|(time, _)| at.saturating_sub(*time) >= Duration::from_millis(50));
        let fast = tracking
            && reference.is_some_and(|(time, previous)| {
                let delta = relative_orientation * previous.conjugate();
                let angle = 2.0
                    * Vec3::new(delta.x, delta.y, delta.z)
                        .norm()
                        .atan2(delta.w.abs())
                        .to_degrees();
                !within(
                    angle,
                    self.config.0.max_turn_deg_s * at.saturating_sub(*time).as_secs_f64(),
                )
            });
        if tracking {
            // Keep only the latest reference at least 50ms old plus newer poses.
            while self.history.len() > 1 && self.history[1].0 <= cutoff {
                self.history.pop_front();
            }
            self.history.push_back((at, relative_orientation));
        }
        self.last_pose = Some(Observation {
            facing: self.config.facing(unit),
            orientation: unit,
            fast,
        });
    }

    fn count_pose(&mut self, at: Duration, update: &mut ScanUpdate) {
        let config = self.config;
        let Some(pose) = self.last_pose else {
            return;
        };
        let Some(area) = self.area.as_mut().filter(|area| area.finished.is_none()) else {
            return;
        };
        if update.area_finished.is_some() {
            return;
        }
        if pose.fast {
            area.overspeed_count = area.overspeed_count.saturating_add(1);
        }
        let Some(aim) = area
            .forward
            .and_then(|forward| config.aim(pose.facing, forward))
        else {
            area.hold = None;
            return;
        };
        if !area.armed {
            let returned = match area.last_mark {
                Some(direction) => within(
                    component(aim, direction),
                    config.reach_angles().threshold(direction) / 2.0,
                ),
                None => reached_direction(Some(aim), config.reach_angles()).is_none(),
            };
            if returned {
                area.armed = true;
            }
        }
        // Returning a swing is recognized even during an overspeed hold.
        let target = reached_direction(Some(aim), config.reach_angles()).filter(|&direction| {
            area.armed && area.marks[direction] < 2 && !pose.fast && at >= self.overspeed_until
        });
        let Some(target) = target else {
            area.hold = None;
            return;
        };
        let started = area
            .hold
            .filter(|(previous, _)| *previous == target)
            .map_or(at, |(_, since)| since);
        area.hold = Some((target, started));
        if at.saturating_sub(started) >= config.0.hold {
            area.marks[target] += 1;
            area.hold = None;
            area.armed = false;
            area.last_mark = Some(target);
            update.marks_added = 1;
            area.ready(update);
            if area.marks == [2; 4] {
                let quality = if area.disturbed {
                    AreaQuality::Fair
                } else {
                    AreaQuality::Good
                };
                self.finish_area(at, quality, AreaOutcome::Done, update);
            }
        }
    }

    fn heading_targets(&self) -> [Option<Vec3>; 2] {
        if self.pending_height.is_some() {
            return [self.center.map(|center| center.forward), None];
        }
        let Some(area) = self
            .area
            .as_ref()
            .filter(|area| area.finished.is_some() && area.has_next_at_height())
        else {
            return [None; 2];
        };
        let Some(forward) = area.forward else {
            return [None; 2];
        };
        let left = self.config.left(forward);
        match self.turn_direction {
            Some(TurnDirection::Left) => [Some(left), None],
            Some(TurnDirection::Right) => [None, Some(left * -1.0)],
            None => [Some(left), Some(left * -1.0)],
        }
    }

    fn observe_heading(&mut self, at: Duration, facing: Option<Vec3>) -> [Option<KeptTurn>; 2] {
        let mut kept = [None; 2];
        let horizontal = facing.and_then(|facing| self.config.level_forward(facing));
        let visibly_lost = self.status != PoseStatus::Ok
            && self
                .lost_since
                .is_some_and(|since| at.saturating_sub(since) >= self.config.0.lost_show);
        for (index, target) in self.heading_targets().into_iter().enumerate() {
            let fits = target.zip(horizontal).is_some_and(|(target, horizontal)| {
                within(angle_deg(target, horizontal), self.config.0.turn_tol_deg)
            });
            if fits {
                let dwell = self.turn_dwell[index]
                    .get_or_insert_with(|| HeadingDwell::new(at, self.status == PoseStatus::Ok));
                dwell.tracking(at, self.status == PoseStatus::Ok);
            } else {
                if visibly_lost
                    && target.is_some()
                    && self.retained_heading[index].is_none()
                    && let Some(dwell) = self.turn_dwell[index]
                    && at.saturating_sub(dwell.since) >= self.config.0.turn_hold
                {
                    self.retained_heading[index] = Some(RetainedHeading {
                        completed: dwell.since.saturating_add(self.config.0.turn_hold),
                    });
                    let area = self.pending_height.map_or_else(
                        || self.area.as_ref().map_or(0, |area| area.index + 1),
                        |pending| {
                            if pending.height == ScanHeight::Low {
                                0
                            } else {
                                4
                            }
                        },
                    );
                    kept[index] = Some(KeptTurn {
                        area,
                        candidate: (!area.is_multiple_of(AREAS_PER_HEIGHT)).then_some(
                            self.turn_direction.unwrap_or(if index == 0 {
                                TurnDirection::Left
                            } else {
                                TurnDirection::Right
                            }),
                        ),
                        dwell_ms: millis(at.saturating_sub(dwell.since)),
                        lost_ms: millis(dwell.lost_at(at)),
                    });
                }
                self.turn_dwell[index] = None;
            }
        }
        kept
    }

    fn try_entry(&mut self, at: Duration, update: &mut ScanUpdate) {
        if self.config.0.progress != ProgressMode::Pose {
            if let Some(pending) = self.pending_height.filter(|pending| at >= pending.earliest) {
                self.start_height(pending.height, at);
                update.next_area_started = true;
            }
            return;
        }
        if self.status != PoseStatus::Ok {
            return;
        }
        let candidate = (0..2)
            .filter_map(|candidate| {
                let facing = self.turn_dwell[candidate]
                    .filter(|dwell| at.saturating_sub(dwell.since) >= self.config.0.turn_hold)
                    .map(|dwell| {
                        (
                            dwell.since.saturating_add(self.config.0.turn_hold),
                            AreaStartTrigger::Facing,
                        )
                    });
                let kept = self.retained_heading[candidate]
                    .map(|heading| (heading.completed, AreaStartTrigger::Kept));
                facing
                    .into_iter()
                    .chain(kept)
                    .min_by_key(|(completed, _)| *completed)
                    .map(|(completed, trigger)| (completed, candidate, trigger))
            })
            .min_by_key(|(completed, candidate, _)| (*completed, *candidate));
        let Some((_, candidate, trigger)) = candidate else {
            return;
        };
        if let Some(pending) = self.pending_height {
            if at >= pending.earliest {
                self.start_height(pending.height, at);
                update.next_area_started = true;
                update.entry_trigger = Some(trigger);
            }
            return;
        }
        let Some(area) = self.area.as_ref().filter(|area| area.has_next_at_height()) else {
            return;
        };
        let Some(finished) = area.finished else {
            return;
        };
        if at < finished.saturating_add(self.config.0.next_area) {
            return;
        }
        let index = area.index + 1;
        let forward = self.heading_targets()[candidate];
        if self.turn_direction.is_none() {
            self.turn_direction = Some(if candidate == 0 {
                TurnDirection::Left
            } else {
                TurnDirection::Right
            });
        }
        self.start_area(index, at, forward);
        update.next_area_started = true;
        update.entry_trigger = Some(trigger);
    }

    fn advance(&mut self, at: Duration, from_pose: bool) -> Option<ScanUpdate> {
        if at < self.now {
            return None;
        }
        self.now = at;
        self.disarm_lost(at);
        let mut update = ScanUpdate::default();
        self.try_entry(at, &mut update);
        if self.pending_height.is_some() {
            return Some(update);
        }
        let Some(area) = self.area.as_mut() else {
            return Some(update);
        };
        let settings = self.config.0;
        if let Some(finished) = area.finished {
            if settings.progress == ProgressMode::Pose
                || !area.has_next_at_height()
                || at == finished
            {
                return Some(update);
            }
            *area = Area::new(area.index + 1, finished, None, self.lost_since);
            update.next_area_started = true;
        }
        let elapsed = area.elapsed(at, self.lost_since);
        if settings.progress == ProgressMode::Timer && self.lost_since.is_none() {
            let marks = (elapsed.as_nanos() * u128::from(MARKS_PER_AREA)
                / settings.area_timer.as_nanos())
            .min(u128::from(MARKS_PER_AREA)) as u8;
            let previous: u8 = area.marks.iter().sum();
            for index in previous..marks {
                let direction = usize::from(index) % area.marks.len();
                area.marks[direction] += 1;
            }
            update.marks_added = marks - previous;
            area.ready(&mut update);
            if marks == MARKS_PER_AREA {
                let finished = at.saturating_sub(elapsed.saturating_sub(settings.area_timer));
                self.finish_area(
                    finished,
                    AreaQuality::Unknown,
                    AreaOutcome::Done,
                    &mut update,
                );
                return Some(update);
            }
        }
        // Give an on-time pose a chance to finish the last hold before timing out.
        if !(from_pose && settings.progress == ProgressMode::Pose && elapsed == settings.area_max) {
            self.finish_expired_area(at, &mut update);
        }
        Some(update)
    }

    fn finish_expired_area(&mut self, at: Duration, update: &mut ScanUpdate) {
        let settings = self.config.0;
        if settings.progress == ProgressMode::Timer {
            return;
        }
        let Some(area) = self.area.as_ref().filter(|area| {
            area.finished.is_none() && area.elapsed(at, self.lost_since) >= settings.area_max
        }) else {
            return;
        };
        let quality = if settings.progress == ProgressMode::Pose {
            AreaQuality::Poor
        } else {
            AreaQuality::Unknown
        };
        let finished = at.saturating_sub(
            area.elapsed(at, self.lost_since)
                .saturating_sub(settings.area_max),
        );
        self.finish_area(finished, quality, AreaOutcome::TimedOut, update);
    }

    fn finish_area(
        &mut self,
        at: Duration,
        quality: AreaQuality,
        outcome: AreaOutcome,
        update: &mut ScanUpdate,
    ) {
        if let Some(area) = &mut self.area {
            area.lost = area.lost_time(at, self.lost_since);
            area.finished = Some(at);
            area.ready(update);
            area.armed = false;
            area.last_mark = None;
            area.hold = None;
            self.turn_dwell = [None; 2];
            self.retained_heading = [None; 2];
            self.completed[usize::from(area.index)] = Some(CompletedArea { quality, outcome });
            update.area_finished = Some(quality);
        }
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn unit_axis(axis: SignedAxis) -> Vec3 {
    match axis {
        SignedAxis::PosX => Vec3::new(1.0, 0.0, 0.0),
        SignedAxis::NegX => Vec3::new(-1.0, 0.0, 0.0),
        SignedAxis::PosY => Vec3::new(0.0, 1.0, 0.0),
        SignedAxis::NegY => Vec3::new(0.0, -1.0, 0.0),
        SignedAxis::PosZ => Vec3::new(0.0, 0.0, 1.0),
        SignedAxis::NegZ => Vec3::new(0.0, 0.0, -1.0),
    }
}

fn angle_deg(a: Vec3, b: Vec3) -> f64 {
    // Half-angle identity remains accurate around both zero and a half turn.
    2.0 * (a - b).norm().atan2((a + b).norm()).to_degrees()
}

fn within(value: f64, limit: f64) -> bool {
    value <= limit + ANGLE_EPSILON
}

#[cfg(test)]
mod varied_replay_tests;
