//! Tracker-map scan orientation and progress. All input times use one clock.

use std::fmt;
use std::time::Duration;

use openut_core::event::PoseStatus;
use openut_space::{Handedness, Quat, SignedAxis, Vec3};

use super::AreaOutcome;

const AREAS_PER_HEIGHT: u8 = 4;
const MARKS_PER_AREA: u8 = 8;
const TARGET_DEG: f64 = 90.0;
const ANGLE_EPSILON: f64 = 1e-9;
// Up, down, left, right. Timer mode uses this order twice.
const TARGETS: [Aim; 4] = [
    Aim {
        x: 0.0,
        y: TARGET_DEG,
    },
    Aim {
        x: 0.0,
        y: -TARGET_DEG,
    },
    Aim {
        x: TARGET_DEG,
        y: 0.0,
    },
    Aim {
        x: -TARGET_DEG,
        y: 0.0,
    },
];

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
    pub reach_tol_deg: f64,
    pub front_deg: f64,
    pub turn_min_deg: f64,
    pub turn_tol_deg: f64,
    pub max_turn_deg_s: f64,
    pub hold: Duration,
    pub overspeed_hold: Duration,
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
            reach_tol_deg: 20.0,
            front_deg: 30.0,
            turn_min_deg: 60.0,
            turn_tol_deg: 30.0,
            max_turn_deg_s: 180.0,
            hold: Duration::from_millis(200),
            overspeed_hold: Duration::from_secs(1),
            area_max: Duration::from_secs(60),
            area_timer: Duration::from_secs(25),
        }
    }
}

/// Validated settings. The front and reach circles cannot overlap a turn or another target.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScanConfig(ScanSettings);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScanConfigError {
    InvalidAngles,
    OverlappingCircles,
    TurnInsideFront,
    ZeroAreaDuration,
}

impl fmt::Display for ScanConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidAngles => "scan angles or rotation rate are out of range",
            Self::OverlappingCircles => {
                "the front and reach circles or adjacent reach circles overlap"
            }
            Self::TurnInsideFront => "the turn threshold is inside the front circle",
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
                settings.front_deg,
                settings.reach_tol_deg,
                settings.turn_min_deg,
                settings.turn_tol_deg,
            ]
            .into_iter()
            .all(|degrees| (0.0..=180.0).contains(&degrees))
            || !settings.max_turn_deg_s.is_finite()
            || settings.max_turn_deg_s <= 0.0
        {
            return Err(ScanConfigError::InvalidAngles);
        }
        if settings.front_deg + settings.reach_tol_deg >= TARGET_DEG
            || settings.reach_tol_deg >= 63.0
        {
            return Err(ScanConfigError::OverlappingCircles);
        }
        if settings.front_deg >= settings.turn_min_deg {
            return Err(ScanConfigError::TurnInsideFront);
        }
        if settings.area_max.is_zero() || settings.area_timer.is_zero() {
            return Err(ScanConfigError::ZeroAreaDuration);
        }
        Ok(Self(settings))
    }
}

impl ScanConfig {
    pub fn progress_mode(self) -> ProgressMode {
        self.0.progress
    }

    pub fn reach_tol_deg(self) -> f64 {
        self.0.reach_tol_deg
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScanView {
    pub area: u8,
    /// Completed up, down, left, and right passes.
    pub marks: [u8; 4],
    pub armed: bool,
    pub aim: Option<Aim>,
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
}

#[derive(Clone, Copy)]
struct Center {
    orientation: Quat,
    forward: Vec3,
}

#[derive(Clone, Copy)]
struct Observation {
    at: Duration,
    facing: Vec3,
    relative_orientation: Quat,
    fast: bool,
}

struct Area {
    index: u8,
    forward: Option<Vec3>,
    started: Duration,
    finished: Option<Duration>,
    marks: [u8; 4],
    armed: bool,
    hold: Option<(usize, Duration)>,
    disturbed: bool,
}

#[derive(Clone, Copy)]
struct CompletedArea {
    quality: AreaQuality,
    outcome: AreaOutcome,
}

impl Area {
    fn new(index: u8, started: Duration, forward: Option<Vec3>) -> Self {
        Self {
            index,
            forward,
            started,
            finished: None,
            marks: [0; 4],
            armed: false,
            hold: None,
            disturbed: false,
        }
    }

    fn has_next_at_height(&self) -> bool {
        self.index % AREAS_PER_HEIGHT < AREAS_PER_HEIGHT - 1
    }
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
    tracking_unavailable: bool,
    overspeed_until: Duration,
}

impl Scanner {
    pub fn new(config: ScanConfig, center: Option<Quat>) -> Result<Self, CenterError> {
        let center = if config.0.progress == ProgressMode::Pose {
            let orientation = center
                .and_then(Quat::normalized)
                .ok_or(CenterError::MissingPose)?;
            let forward = config
                .level_forward(config.facing(orientation))
                .ok_or(CenterError::NotLevel)?;
            Some(Center {
                orientation,
                forward,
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
            tracking_unavailable: false,
            overspeed_until: Duration::ZERO,
        })
    }

    /// Starts the low or high scan after the caller finishes that height's introduction.
    pub fn start_height(&mut self, height: ScanHeight, at: Duration) -> bool {
        if at < self.now {
            return false;
        }
        let index = match (height, &self.area) {
            (ScanHeight::Low, None) => 0,
            (ScanHeight::High, Some(area))
                if area.index == AREAS_PER_HEIGHT - 1 && area.finished.is_some() =>
            {
                AREAS_PER_HEIGHT
            }
            _ => return false,
        };
        self.now = at;
        self.last_pose = None;
        self.tracking_unavailable = false;
        self.area = Some(Area::new(
            index,
            at,
            self.center.map(|center| center.forward),
        ));
        true
    }

    pub fn view(&self) -> Option<ScanView> {
        let area = self.area.as_ref()?;
        let pose = self.last_pose;
        let hint = if self.tracking_unavailable {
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
            orientation: pose.map(|pose| pose.relative_orientation),
            hint,
            area_done: area.finished.is_some(),
            quality: self.completed[usize::from(area.index)].map(|completed| completed.quality),
        })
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
            }
        }
        update
    }

    pub fn press(&mut self, at: Duration) -> ScanUpdate {
        let Some(mut update) = self.advance(at, false) else {
            return ScanUpdate::default();
        };
        if self.config.0.progress == ProgressMode::Button
            && let Some(area) = self.area.as_mut().filter(|area| area.finished.is_none())
        {
            area.marks = [2; 4];
            update.marks_added = MARKS_PER_AREA;
            self.finish_area(at, AreaQuality::Unknown, AreaOutcome::Done, &mut update);
        }
        update
    }

    /// Supplies a tracker pose. A non-tracking status resets dwell even without a quaternion.
    pub fn observe(
        &mut self,
        at: Duration,
        orientation: Option<Quat>,
        status: PoseStatus,
    ) -> ScanUpdate {
        let Some(mut update) = self.advance(at, true) else {
            return ScanUpdate::default();
        };
        if let Some(center) = self.center {
            let orientation = orientation
                .filter(|_| status == PoseStatus::Ok)
                .and_then(Quat::normalized);
            if let Some(unit) = orientation {
                self.observe_pose(at, center, unit, &mut update);
            } else {
                self.last_pose = None;
                self.tracking_unavailable = true;
                if let Some(area) = self.area.as_mut().filter(|area| area.finished.is_none()) {
                    area.hold = None;
                    area.disturbed |= matches!(status, PoseStatus::Lost | PoseStatus::RecentlyLost);
                }
            }
        }
        self.finish_expired_area(at, &mut update);
        update
    }

    fn observe_pose(
        &mut self,
        at: Duration,
        center: Center,
        orientation: Quat,
        update: &mut ScanUpdate,
    ) {
        let config = self.config;
        let facing = config.facing(orientation);
        let relative_orientation = orientation * center.orientation.conjugate();
        let fast = self.last_pose.is_some_and(|last| {
            let delta = relative_orientation * last.relative_orientation.conjugate();
            let angle = 2.0
                * Vec3::new(delta.x, delta.y, delta.z)
                    .norm()
                    .atan2(delta.w.abs())
                    .to_degrees();
            let elapsed = (at - last.at).as_secs_f64();
            !within(angle, config.0.max_turn_deg_s * elapsed)
        });
        self.last_pose = Some(Observation {
            at,
            facing,
            relative_orientation,
            fast,
        });
        self.tracking_unavailable = false;
        let Some(area) = self.area.as_mut() else {
            return;
        };
        if update.area_finished.is_some() {
            return;
        }
        let Some(forward) = area.forward else {
            return;
        };
        let front = within(angle_deg(facing, forward), config.0.front_deg);
        if front {
            area.armed = true;
            area.hold = None;
            return;
        }
        if area.finished.is_some() {
            self.try_turn(at, facing, update);
            return;
        }
        let mut target = None;
        if area.armed
            && !fast
            && at >= self.overspeed_until
            && let Some(aim) = config.aim(facing, forward)
        {
            target = TARGETS.iter().enumerate().position(|(index, target)| {
                area.marks[index] < 2
                    && within(
                        (aim.x - target.x).hypot(aim.y - target.y),
                        config.0.reach_tol_deg,
                    )
            });
        }
        let Some(target) = target else {
            area.hold = None;
            return;
        };
        let started = area
            .hold
            .filter(|(previous, _)| *previous == target)
            .map_or(at, |(_, since)| since);
        area.hold = Some((target, started));
        if at - started >= config.0.hold {
            area.marks[target] += 1;
            area.hold = None;
            area.armed = false;
            update.marks_added = 1;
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

    fn try_turn(&mut self, at: Duration, facing: Vec3, update: &mut ScanUpdate) {
        let Some(area) = self
            .area
            .as_ref()
            .filter(|area| area.armed && area.has_next_at_height())
        else {
            return;
        };
        let config = self.config;
        let Some((forward, horizontal)) = area.forward.zip(config.level_forward(facing)) else {
            return;
        };
        if angle_deg(forward, horizontal) + ANGLE_EPSILON < config.0.turn_min_deg {
            return;
        }
        let left = config.left(forward);
        let direction = self.turn_direction.or_else(|| {
            // At an exact tie the observation cannot establish a turn direction.
            let left_angle = angle_deg(left, horizontal);
            let right_angle = angle_deg(left * -1.0, horizontal);
            if (left_angle - right_angle).abs() <= ANGLE_EPSILON {
                None
            } else if left_angle < right_angle {
                Some(TurnDirection::Left)
            } else {
                Some(TurnDirection::Right)
            }
        });
        if let Some(direction) = direction {
            let next = match direction {
                TurnDirection::Left => left,
                TurnDirection::Right => left * -1.0,
            };
            if within(angle_deg(next, horizontal), config.0.turn_tol_deg) {
                self.turn_direction = Some(direction);
                self.area = Some(Area::new(area.index + 1, at, Some(next)));
                update.next_area_started = true;
            }
        }
    }

    fn advance(&mut self, at: Duration, from_pose: bool) -> Option<ScanUpdate> {
        if at < self.now {
            return None;
        }
        self.now = at;
        let mut update = ScanUpdate::default();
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
            *area = Area::new(area.index + 1, finished, None);
            update.next_area_started = true;
        }
        let elapsed = at - area.started;
        if settings.progress == ProgressMode::Timer {
            let marks = (elapsed.as_nanos() * u128::from(MARKS_PER_AREA)
                / settings.area_timer.as_nanos())
            .min(u128::from(MARKS_PER_AREA)) as u8;
            let previous: u8 = area.marks.iter().sum();
            for index in previous..marks {
                let direction = usize::from(index) % TARGETS.len();
                area.marks[direction] += 1;
            }
            update.marks_added = marks - previous;
            if marks == MARKS_PER_AREA {
                let finished = area.started.saturating_add(settings.area_timer);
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
        let Some(area) = self
            .area
            .as_ref()
            .filter(|area| area.finished.is_none() && at - area.started >= settings.area_max)
        else {
            return;
        };
        let quality = if settings.progress == ProgressMode::Pose {
            AreaQuality::Poor
        } else {
            AreaQuality::Unknown
        };
        let finished = area.started.saturating_add(settings.area_max);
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
            area.finished = Some(at);
            area.armed = false;
            area.hold = None;
            self.completed[usize::from(area.index)] = Some(CompletedArea { quality, outcome });
            update.area_finished = Some(quality);
        }
    }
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
