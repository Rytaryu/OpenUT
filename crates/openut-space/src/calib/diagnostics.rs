use std::time::Duration;

use super::{AccelFallback, ScaleEstimator, ScaleMethod, Stage2Reference};
use crate::{AxisMap, Calibration, Vec3};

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

/// The position-based fit outcomes. Sampling readiness is reported separately.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FitError {
    Unsolved,
    AxisMismatch,
    AxisConflict,
    GripSlipped,
    ScaleOutOfRange,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScaleMode {
    Estimated,
    FixedUnobservable,
    FixedByConfig,
    FixedImprecise,
    Shrunk,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxisScore {
    pub axis_map: AxisMap,
    /// Unclipped normalized residual J.
    pub residual: f64,
    pub scale: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxisChoice {
    pub decision: Result<AxisMap, FitError>,
    /// Clipped residual of the best alternative divided by that of the preferred group.
    pub residual_ratio: Option<f64>,
    pub known_axis_mismatch: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FigureEightFit {
    pub axis_map: AxisMap,
    pub calibration: Calibration,
    /// Position samples use controller time minus this offset after refinement.
    pub offset_ms: i32,
    pub sample_count: usize,
    pub position_rms_m: f64,
    pub orientation_spread_rad: f64,
    /// The controller center relative to the tracker center in mapped tracker coordinates.
    pub lever_arm_m: Vec3,
    pub lever_m: f64,
    pub lever_se_m: f64,
    pub axis_residual_ratio: Option<f64>,
    pub scale_mode: ScaleMode,
    pub off_pivot_rms_m: f64,
}

/// Refinement evidence retained after the coarse axis choice is final.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RefinementDiagnostics {
    pub position_offset_ms: i32,
    pub orientation_offset_ms: i32,
    pub theta_orientation_weight: f64,
    pub position_only_yaw_rad: f64,
}

/// The scale-one fit retained unchanged while the second stage is solved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageOneDiagnostics {
    pub fit: FigureEightFit,
    pub refinement: RefinementDiagnostics,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FigureEightDiagnostics {
    pub scale_method: Option<ScaleMethod>,
    pub scale_prior_source: Option<super::ScalePriorSource>,
    pub scale_history_count: Option<usize>,
    pub scale_history_map_check: Option<super::ScaleHistoryMapCheck>,
    pub scale_history_update: Option<super::ScaleHistoryUpdate>,
    pub stage2_reference: Option<Stage2Reference>,
    pub scale_estimator: Option<ScaleEstimator>,
    pub scale_estimator_used: Option<ScaleEstimator>,
    pub accel_fallback: Option<AccelFallback>,
    pub static_scale: Option<f64>,
    pub static_scale_se: Option<f64>,
    pub static_scale_se_hac: Option<f64>,
    pub static_sample_count: Option<usize>,
    pub accel_scale: Option<f64>,
    pub accel_beta_s2: Option<f64>,
    pub accel_scale_se: Option<f64>,
    pub accel_scale_se_hac: Option<f64>,
    pub accel_sample_count: Option<usize>,
    pub accel_rms_m_s2: Option<f64>,
    pub accel_position_rms_m: Option<f64>,
    pub stage1: Option<StageOneDiagnostics>,
    /// Position residual of the scale-one first-stage fit.
    pub stage1_position_rms_m: Option<f64>,
    /// Position residual of the positive free-scale fit at the first-stage yaw and offset.
    pub stage1_free_position_rms_m: Option<f64>,
    /// The selected stationary point in mapped tracker-map coordinates.
    pub stationary_point_m: Option<Vec3>,
    /// Movement of the mapped tracker mean between the two stages.
    pub stage2_grip_shift_mm: Option<f64>,
    /// The preferred candidate, including one rejected by fit quality or axis ambiguity.
    pub fit: Option<FigureEightFit>,
    /// Positive-scale candidates at the selected offset, in axis-group order.
    pub axis_scores: Vec<AxisScore>,
    pub residual_ratio: Option<f64>,
    pub known_axis_mismatch: bool,
    pub scale_mode: Option<ScaleMode>,
    pub off_pivot_rms_m: Option<f64>,
    pub refinement: Option<RefinementDiagnostics>,
    /// Absolute scale standard error; absent when skipped or not estimable.
    pub scale_se: Option<f64>,
    /// HAC scale standard error at the initial estimated fit.
    pub scale_se_hac: Option<f64>,
    /// Inflated data standard error including the independent floor.
    pub scale_se_used: Option<f64>,
    /// Weight retained from the initial estimated scale.
    pub scale_weight: Option<f64>,
    pub scale_post_sd: Option<f64>,
    /// Initial estimated scale before fixing or shrinking and refitting.
    pub estimated_scale: Option<f64>,
    /// Tracker-map up direction in raw SteamVR space; never applied to the fit.
    pub tilt_deg: Option<f64>,
    pub tilt_up_x: Option<f64>,
    pub tilt_up_z: Option<f64>,
    pub tilt_orientation_spread_rad: Option<f64>,
    /// Free scale refitted after removing the diagnostic world rotation.
    pub scale_tilt_removed: Option<f64>,
}
