//! Joint-model position estimation. All inputs are in outgoing SteamVR space.
//!
//! `prepare` does not train. Send its result first, then call `learn` with the
//! same sample. `step` combines both calls for offline, deterministic replay.

mod engine;
mod fit;
mod learning;
mod leg;
mod mix;
mod model;
mod params;
mod parts;
mod prior;
mod resume;
mod ridge;
mod swaps;

use crate::{Quat, Vec3};
pub use engine::{
    Diagnostics, Estimator, LearningGuardStatistics, PairStatus, ScoreObservation, Standby,
    StandbyMethod, StandbyPose, Statistics,
};
pub use fit::{FitBaseline, FitCohortCounts, FitEvent, FitEventKind, FitSignature, FitStatus};
pub use learning::LearningRuleStatistics;
pub use mix::{LossDiagnostics, MixDiagnostics};
pub use params::{ParameterError, Params};
pub use parts::{PartEvent, PartEventKind, PartStatus};
pub use prior::{
    BinnedPrior, Part, PartPrior, PriorArchive, PriorError, PriorEvent, PriorGroup, PriorSnapshot,
    PriorState, PriorStatus, SubsetPrior,
};
pub use resume::{ResumeEnd, ResumeKind, ResumePart, ResumeReport, ResumeSide, WrongResume};
pub use ridge::{RidgeLearned, RidgeScoreObservation, RidgeStatus, RidgeSubsetStatus};
pub use swaps::{ModelSwapCounter, ModelSwaps};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Method {
    #[default]
    Joint,
    Ridge,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Gate {
    #[default]
    Score,
    Turn,
}

/// Stable session-local reference names; device names and serials are not used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReferenceId {
    Hmd,
    Left,
    Right,
    Tracker(u32),
    Vr(u32),
    /// An estimator event name, never an input device or learned slot.
    Ridge,
}

impl ReferenceId {
    pub fn name(self) -> String {
        match self {
            Self::Hmd => "hmd".to_owned(),
            Self::Left => "left".to_owned(),
            Self::Right => "right".to_owned(),
            Self::Tracker(id) => format!("tracker:{id}"),
            Self::Vr(id) => format!("vr:{id}"),
            Self::Ridge => "ridge".to_owned(),
        }
    }
}

/// A source-qualified reference pose. `valid` requires connected, finite,
/// Running_OK data; another OpenUT tracker must additionally be in Tracking
/// phase with outgoing state 0. Estimated poses must never be submitted here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reference {
    pub id: ReferenceId,
    pub at_us: u64,
    pub position: Vec3,
    pub rotation: Quat,
    pub valid: bool,
    pub worn: Option<bool>,
}

/// A dongle sample after the existing axis/body/calibration transforms.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackerSample {
    pub dev: u32,
    pub at_us: u64,
    pub status: i8,
    pub position: Vec3,
    pub rotation: Quat,
    pub velocity: Vec3,
    /// Existing bridge state, preserved during normal tracking.
    pub state: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Tracking,
    Estimating,
    Holding,
    Blending,
    Runaway,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    Start,
    Hold,
    Switch,
    Resume,
    Recover,
    Tracked,
    Runaway,
    Reset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Calibration,
    SpaceChange,
    Reconnect,
    State3,
    Outlier,
    RefLost,
    NoModel,
    NotReady,
    Still,
    Ood,
    Far,
    Residual,
    Agreed,
    Timeout,
    Runaway,
    Guarded,
    /// A runaway stop entered at the pose which ended a loss or state 3.
    Return,
    /// The same runaway stop goes on after a loss; not another detection.
    Continued,
    /// Tracking resumes within reach of the HMD, without a model to compare.
    Near,
}

/// Coordinate-free event metadata for the motion recorder and offline reports.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Event {
    pub at_us: u64,
    pub dev: u32,
    pub kind: EventKind,
    pub reference: Option<ReferenceId>,
    pub score_mm: Option<u64>,
    pub offset_mm: u64,
    pub reason: Option<Reason>,
}

/// A state 3 which kept the learning because OpenUT had just made this tracker
/// the host or repeated its start commands. Kept apart from the events: only the
/// app log uses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoleRestart {
    pub at_us: u64,
    pub dev: u32,
    /// From that command to this state 3.
    pub since_us: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EstimateOutput {
    pub position: Vec3,
    pub rotation: Quat,
    pub velocity: Vec3,
    pub state: u8,
    pub phase: Phase,
    pub events: Vec<Event>,
    pub clamped: bool,
}

/// The frozen branch and starting offset, shared by scoring and real losses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Offset {
    pub initial: Vec3,
    pub fixing: bool,
}

impl Offset {
    pub fn new(initial: Vec3, sigma: f64, params: &Params) -> Self {
        Self {
            initial,
            fixing: initial.norm() > params.start_m.max(params.start_sigma * sigma),
        }
    }
    pub fn value(self, elapsed_s: f64, params: &Params) -> Vec3 {
        let elapsed_s = elapsed_s.max(0.0);
        let length = self.initial.norm();
        if self.fixing {
            self.initial
                * if length > 0.0 {
                    (1.0 - params.fix_speed_m_s * elapsed_s / length).max(0.0)
                } else {
                    0.0
                }
        } else if params.offset_tau_s == 0.0 {
            self.initial * if elapsed_s == 0.0 { 1.0 } else { 0.0 }
        } else {
            self.initial * (-elapsed_s / params.offset_tau_s).exp()
        }
    }
}

pub(super) fn finite(v: Vec3) -> bool {
    [v.x, v.y, v.z].into_iter().all(f64::is_finite)
}
pub(super) fn seconds(us: u64) -> f64 {
    us as f64 / 1_000_000.0
}
pub(super) fn base_status(raw: i8) -> i8 {
    if raw == -1 {
        -1
    } else {
        (raw as u8 & 15) as i8
    }
}
