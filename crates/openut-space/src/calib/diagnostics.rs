use std::time::Duration;

use crate::AxisMap;

/// The stage that determined the most recent calibration outcome.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CalibrationStage {
    MissingControllerSamples,
    InsufficientTrackerMotion,
    Uncorrelated,
    InsufficientPairedMotion,
    AxisSolveFailed,
    GripSlipped,
    AxisMismatch,
    ScaleOutOfRange,
    Success,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackerDiagnostic {
    pub device: u32,
    pub sample_count: usize,
    pub excessive_gaps: usize,
    pub one_axis_at: Option<Duration>,
    pub ready_at: Option<Duration>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControllerDiagnostic {
    pub device: u32,
    pub sample_count: usize,
    pub excessive_gaps: usize,
    pub usable_intervals: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CollectionDiagnostics {
    pub trackers: Vec<TrackerDiagnostic>,
    pub controllers: Vec<ControllerDiagnostic>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PairDiagnostic {
    pub tracker: u32,
    pub controller: u32,
    /// Peak among the tested offsets, even below the acceptance threshold.
    pub correlation: Option<f64>,
    pub offset_ms: Option<i32>,
    pub sample_count: usize,
    pub sufficient_motion: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FitDiagnostic {
    pub axis_map: AxisMap,
    pub position_rms_m: f64,
    pub orientation_spread_rad: f64,
    pub vertical_axis_error: f64,
    pub scale: f64,
    pub axis_residual_ratio: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FitDiagnostics {
    pub stage: CalibrationStage,
    pub pairs: Vec<PairDiagnostic>,
    pub fit: Option<FitDiagnostic>,
}
