//! Versioned calibration samples without device or computer identifiers.

use std::cmp::Reverse;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use openut_space::calib::{
    AccelFallback, AxisScore, CountConfig, CountProgress, FigureEightConfig,
    FigureEightDiagnostics, FigureEightFit, FitError, MatchedPair, PairConfig,
    RefinementDiagnostics, SampleConditions, ScaleEstimator, ScaleHistoryMapCheck,
    ScaleHistoryMapReason, ScaleHistorySkip, ScaleHistoryUpdate, ScaleMethod, ScaleMode,
    ScalePriorSource, Stage2Reference, StageOneDiagnostics, TimedSample,
};
use openut_space::{AxisGroup, AxisMap, Calibration, Pose, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::calib_flow::{
    AttemptDiagnostics, CalibrationFailure, CalibrationFlowConfig, CalibrationSampleDiagnostic,
};
use crate::steamvr::client::PoseDiagnostics;

const VERSION: u32 = 3;
const RETAINED_ATTEMPTS: usize = 20;
const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;
static WRITE_LOCK: Mutex<()> = Mutex::new(());

type AttemptFile = ((u64, u64), PathBuf);

/// Aggregate measurements only; stored alongside an attempt without device identities.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DashboardDiagnostics {
    pub draws: u64,
    pub uploads: u64,
    /// Successful image replies from each path; older traces did not record these counts.
    #[serde(default)]
    pub texture_uploads: u64,
    #[serde(default)]
    pub raw_uploads: u64,
    pub upload_median_ms: f64,
    pub upload_max_ms: f64,
    pub draw_median_ms: f64,
    pub draw_max_ms: f64,
    pub lowered: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AttemptTrace {
    pub started_at_unix_ms: u64,
    pub button_start: Option<ButtonStart>,
    pub config: CalibrationFlowConfig,
    pub elapsed: Duration,
    /// Input order is significant even when successive samples have older timestamps.
    pub events: Vec<AttemptEvent>,
    pub end: AttemptEnd,
    pub diagnostics: Option<AttemptDiagnostics>,
    pub steamvr: Option<PoseDiagnostics>,
    pub dashboard: Option<DashboardDiagnostics>,
    /// Raw poses from the selected pair after a successful calibration.
    pub after: Option<AfterTrace>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AfterTrace {
    pub tracker: u32,
    pub controller: u32,
    pub end: AfterEnd,
    pub events: Vec<AttemptEvent>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AfterEnd {
    Elapsed,
    NewAttempt,
    SpaceChanged,
    SteamvrQuit,
    Shutdown,
}

/// The anonymous tracker number and the original shared monotonic button timestamps.
/// The press precedes the attempt origin, so these times are not attempt-relative.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct ButtonStart {
    pub tracker: u32,
    pub pressed_at: Duration,
    pub released_at: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AttemptEvent {
    /// `device` is the zero-based tracker slot in this attempt.
    Tracker {
        device: u32,
        sample: TimedSample,
    },
    /// The same raw tracker sample, with the untransformed received motion.
    TrackerMotion {
        device: u32,
        sample: TimedSample,
        velocity_mps: Option<Vec3>,
        angular_velocity_rps: Option<Vec3>,
    },
    /// `device` is the zero-based controller slot in this attempt.
    Controller {
        device: u32,
        sample: TimedSample,
    },
    SteamvrTracker {
        device: u32,
        sample: TimedSample,
        velocity_mps: Vec3,
        angular_velocity_rps: Vec3,
    },
    ControllerDisplay {
        device: u32,
        sample: TimedSample,
        horizon_s: f64,
    },
    SteamvrTrackerDisplay {
        device: u32,
        sample: TimedSample,
        horizon_s: f64,
    },
    Tick {
        at: Duration,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptEnd {
    Completed,
    Cancelled,
    Failed(#[serde(with = "SavedFailure")] CalibrationFailure),
    /// The supplied replay settings did not reach an outcome in the recorded time.
    Incomplete,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "CalibrationFailure", rename_all = "snake_case")]
enum SavedFailure {
    NoMotion,
    Small,
    Uncorrelated,
    GripSlipped,
    AxisMismatch,
    AxisConflict,
    ScaleOutOfRange,
    SpaceUnavailable,
    SpaceChanged,
    SaveFailed,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum LegacyEnd {
    Completed,
    Cancelled,
    Failed(LegacyFailure),
    Incomplete,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum LegacyFailure {
    Fit(LegacyFitError),
    MissingControllerSamples,
    InsufficientTrackerMotion,
    InsufficientPairedMotion,
    AxisSolveFailed,
    SpaceUnavailable,
    SpaceChanged,
    SaveFailed,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum LegacyFitError {
    MoreRotation,
    Uncorrelated,
    GripSlipped,
    AxisMismatch,
    ScaleOutOfRange,
    TimedOut,
}

impl From<LegacyEnd> for AttemptEnd {
    fn from(end: LegacyEnd) -> Self {
        use CalibrationFailure as Failure;
        use LegacyFailure as Legacy;

        match end {
            LegacyEnd::Completed => Self::Completed,
            LegacyEnd::Cancelled => Self::Cancelled,
            LegacyEnd::Incomplete => Self::Incomplete,
            LegacyEnd::Failed(reason) => Self::Failed(match reason {
                Legacy::MissingControllerSamples
                | Legacy::InsufficientTrackerMotion
                | Legacy::InsufficientPairedMotion
                | Legacy::Fit(LegacyFitError::MoreRotation | LegacyFitError::TimedOut) => {
                    Failure::NoMotion
                }
                Legacy::AxisSolveFailed | Legacy::Fit(LegacyFitError::AxisMismatch) => {
                    Failure::AxisMismatch
                }
                Legacy::Fit(LegacyFitError::Uncorrelated) => Failure::Uncorrelated,
                Legacy::Fit(LegacyFitError::GripSlipped) => Failure::GripSlipped,
                Legacy::Fit(LegacyFitError::ScaleOutOfRange) => Failure::ScaleOutOfRange,
                Legacy::SpaceUnavailable => Failure::SpaceUnavailable,
                Legacy::SpaceChanged => Failure::SpaceChanged,
                Legacy::SaveFailed => Failure::SaveFailed,
            }),
        }
    }
}

#[derive(Deserialize)]
struct LegacyConfig {
    sample_hz: u32,
    timeout: Duration,
    max_offset_ms: i32,
    offset_step_ms: i32,
    min_correlation: f64,
    max_sample_gap: Duration,
    min_pivot_ratio: f64,
    max_position_rms_m: f64,
    max_orientation_spread_rad: f64,
    min_axis_residual_ratio: f64,
    min_scale: f64,
    max_scale: f64,
    fix_scale: bool,
}

fn default_theta_orientation_weight() -> f64 {
    FigureEightConfig::default().theta_orientation_weight
}

fn default_fine_offset_ms() -> i32 {
    FigureEightConfig::default().fine_offset_ms
}

fn default_orientation_offset_ms() -> i32 {
    FigureEightConfig::default().orientation_offset_ms
}

fn default_scale_se_max() -> f64 {
    FigureEightConfig::default().scale_se_max
}

fn default_scale_jackknife_blocks() -> usize {
    FigureEightConfig::default().scale_jackknife_blocks
}

fn default_scale_prior_center() -> f64 {
    1.0
}

fn legacy_scale_prior_sd() -> f64 {
    0.03
}

fn default_scale_se_inflation() -> f64 {
    FigureEightConfig::default().scale_se_inflation
}

fn default_scale_se_floor() -> f64 {
    FigureEightConfig::default().scale_se_floor
}

fn default_scale_hac_lag() -> usize {
    FigureEightConfig::default().scale_hac_lag
}

// Missing fields describe a historical recording, not a new attempt.
fn legacy_scale_method() -> ScaleMethod {
    ScaleMethod::Joint
}

fn default_stage2_reference() -> Stage2Reference {
    Stage2Reference::Pivot
}

fn legacy_scale_estimator() -> ScaleEstimator {
    ScaleEstimator::Static
}
fn legacy_accel_half_window_ms() -> u32 {
    150
}
fn legacy_accel_poly_order() -> usize {
    3
}
fn legacy_accel_min_fraction() -> f64 {
    0.8
}
fn legacy_accel_min_samples() -> usize {
    60
}
fn legacy_accel_beta_min() -> f64 {
    -0.004
}
fn legacy_accel_beta_max() -> f64 {
    0.008
}

impl From<LegacyConfig> for CalibrationFlowConfig {
    fn from(config: LegacyConfig) -> Self {
        let fit = FigureEightConfig {
            scale_method: ScaleMethod::Joint,
            stage2_reference: Stage2Reference::Pivot,
            scale_estimator: legacy_scale_estimator(),
            scale_prior_center: default_scale_prior_center(),
            scale_prior_sd: legacy_scale_prior_sd(),
            accel_half_window_ms: legacy_accel_half_window_ms(),
            accel_poly_order: legacy_accel_poly_order(),
            accel_min_fraction: legacy_accel_min_fraction(),
            accel_min_samples: legacy_accel_min_samples(),
            accel_beta_min: legacy_accel_beta_min(),
            accel_beta_max: legacy_accel_beta_max(),
            sample_hz: config.sample_hz,
            timeout: config.timeout,
            max_offset_ms: config.max_offset_ms,
            offset_step_ms: config.offset_step_ms,
            min_correlation: config.min_correlation,
            max_sample_gap: config.max_sample_gap,
            min_pivot_ratio: config.min_pivot_ratio,
            max_position_rms_m: config.max_position_rms_m,
            max_orientation_spread_rad: config.max_orientation_spread_rad,
            min_axis_residual_ratio: config.min_axis_residual_ratio,
            min_scale: config.min_scale,
            max_scale: config.max_scale,
            fix_scale: config.fix_scale,
            ..FigureEightConfig::default()
        };
        Self {
            fit,
            ..Self::default()
        }
    }
}

#[derive(Deserialize, Serialize)]
struct TraceConfig(#[serde(with = "SavedFlowConfig")] CalibrationFlowConfig);

#[derive(Deserialize, Serialize)]
#[serde(remote = "CalibrationFlowConfig", deny_unknown_fields)]
struct SavedFlowConfig {
    #[serde(with = "SavedFitConfig")]
    fit: FigureEightConfig,
    fit_retry_interval: Duration,
    fit_grace: Duration,
    hint_delay: Duration,
    hint_min_motion: Duration,
    uncorrelated_min_motion: Duration,
    small_min_duration: Duration,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "FigureEightConfig", deny_unknown_fields)]
struct SavedFitConfig {
    #[serde(default = "legacy_scale_method", with = "SavedScaleMethod")]
    scale_method: ScaleMethod,
    #[serde(default = "default_stage2_reference", with = "SavedStage2Reference")]
    stage2_reference: Stage2Reference,
    #[serde(default = "legacy_scale_estimator", with = "SavedScaleEstimator")]
    scale_estimator: ScaleEstimator,
    #[serde(default = "legacy_accel_half_window_ms")]
    accel_half_window_ms: u32,
    #[serde(default = "legacy_accel_poly_order")]
    accel_poly_order: usize,
    #[serde(default = "legacy_accel_min_fraction")]
    accel_min_fraction: f64,
    #[serde(default = "legacy_accel_min_samples")]
    accel_min_samples: usize,
    #[serde(default = "legacy_accel_beta_min")]
    accel_beta_min: f64,
    #[serde(default = "legacy_accel_beta_max")]
    accel_beta_max: f64,
    sample_hz: u32,
    timeout: Duration,
    max_offset_ms: i32,
    offset_step_ms: i32,
    #[serde(default = "default_theta_orientation_weight")]
    theta_orientation_weight: f64,
    #[serde(default = "default_fine_offset_ms")]
    fine_offset_ms: i32,
    #[serde(default = "default_orientation_offset_ms")]
    orientation_offset_ms: i32,
    #[serde(default = "default_scale_se_max")]
    scale_se_max: f64,
    #[serde(default = "default_scale_jackknife_blocks")]
    scale_jackknife_blocks: usize,
    #[serde(default = "default_scale_prior_center")]
    scale_prior_center: f64,
    #[serde(default = "legacy_scale_prior_sd")]
    scale_prior_sd: f64,
    #[serde(default = "default_scale_se_inflation")]
    scale_se_inflation: f64,
    #[serde(default = "default_scale_se_floor")]
    scale_se_floor: f64,
    #[serde(default = "default_scale_hac_lag")]
    scale_hac_lag: usize,
    min_correlation: f64,
    max_sample_gap: Duration,
    #[serde(with = "SavedPairConfig")]
    pair: PairConfig,
    #[serde(with = "SavedCountConfig")]
    count: CountConfig,
    #[serde(
        serialize_with = "serialize_axis_group",
        deserialize_with = "deserialize_axis_group"
    )]
    known_axis_group: Option<AxisGroup>,
    lever_regularization: f64,
    scale_observability_min_m: f64,
    axis_position_unit_m: f64,
    axis_orientation_unit_rad: f64,
    axis_residual_floor: f64,
    yaw_tolerance_rad: f64,
    min_pivot_ratio: f64,
    max_position_rms_m: f64,
    max_orientation_spread_rad: f64,
    min_axis_residual_ratio: f64,
    min_scale: f64,
    max_scale: f64,
    fix_scale: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "PairConfig", deny_unknown_fields)]
struct SavedPairConfig {
    speed_window: Duration,
    correlation_window: Duration,
    reevaluate_interval: Duration,
    switch_after: Duration,
    refine_window_ms: i32,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "CountConfig", deny_unknown_fields)]
struct SavedCountConfig {
    min_moving_speed_m_s: f64,
    paired_base_m_s: f64,
    paired_speed_fraction: f64,
    turn_window: Duration,
    min_turn_rad: f64,
    min_turn_second_std_m: f64,
    required_duration: Duration,
    required_horizontal_std_m: f64,
    required_second_std_m: f64,
    max_sample_interval: Duration,
    counting_hold: Duration,
}

#[derive(Deserialize, Serialize)]
struct TraceDiagnostics(#[serde(with = "SavedDiagnostics")] AttemptDiagnostics);

#[derive(Deserialize, Serialize)]
#[serde(remote = "AttemptDiagnostics")]
struct SavedDiagnostics {
    #[serde(default)]
    save_retries: u32,
    #[serde(with = "SavedProgress")]
    progress: CountProgress,
    #[serde(
        serialize_with = "serialize_fit_diagnostics",
        deserialize_with = "deserialize_fit_diagnostics"
    )]
    fit: Option<FigureEightDiagnostics>,
    #[serde(
        serialize_with = "serialize_fit_error",
        deserialize_with = "deserialize_fit_error"
    )]
    fit_error: Option<FitError>,
    fit_started_at: Option<Duration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stage1_applied_at: Option<Duration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stage2_applied_at: Option<Duration>,
    #[serde(
        serialize_with = "serialize_pair",
        deserialize_with = "deserialize_pair"
    )]
    pair: Option<MatchedPair>,
    #[serde(
        serialize_with = "serialize_samples",
        deserialize_with = "deserialize_samples"
    )]
    samples: Vec<CalibrationSampleDiagnostic>,
    first_figure_eight_at: Option<Duration>,
    figure_eight_fraction: f64,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "CountProgress")]
struct SavedProgress {
    duration: Duration,
    horizontal_std_m: f64,
    second_std_m: f64,
    current: f64,
    peak: f64,
    ready: bool,
    progress: u8,
    counting: bool,
    counted_ms: u64,
    last_counted: Option<Duration>,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "CalibrationSampleDiagnostic")]
struct SavedSampleDiagnostic {
    at: Duration,
    interval: Duration,
    #[serde(with = "SavedConditions")]
    conditions: SampleConditions,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "SampleConditions")]
struct SavedConditions {
    c1: bool,
    c2: bool,
    c3: bool,
    c4: bool,
    counted: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "MatchedPair")]
struct SavedPair {
    tracker: u32,
    controller: u32,
    offset_ms: i32,
    correlation: f64,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "FitError", rename_all = "snake_case")]
enum SavedFitError {
    Unsolved,
    AxisMismatch,
    AxisConflict,
    GripSlipped,
    ScaleOutOfRange,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "ScaleMode", rename_all = "snake_case")]
enum SavedScaleMode {
    Estimated,
    Shrunk,
    FixedUnobservable,
    FixedByConfig,
    FixedImprecise,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "ScaleMethod", rename_all = "snake_case")]
enum SavedScaleMethod {
    Staged,
    Joint,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "Stage2Reference", rename_all = "snake_case")]
enum SavedStage2Reference {
    Pivot,
    Grip,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "ScaleEstimator", rename_all = "snake_case")]
enum SavedScaleEstimator {
    Static,
    Accel,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "AccelFallback", rename_all = "snake_case")]
enum SavedAccelFallback {
    TooFewSamples,
    Unsolved,
    BetaOutOfRange,
    JackknifeFailed,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "StageOneDiagnostics")]
struct SavedStageOne {
    #[serde(with = "SavedFit")]
    fit: FigureEightFit,
    #[serde(with = "SavedRefinement")]
    refinement: RefinementDiagnostics,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "ScalePriorSource", rename_all = "snake_case")]
enum SavedScalePriorSource {
    History,
    TooFew,
    Suspended,
    Disabled,
    MapChanged,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "ScaleHistorySkip", rename_all = "snake_case")]
enum SavedScaleHistorySkip {
    NotStaged,
    Fixed,
    StaticFallback,
    OutOfRange,
    Imprecise,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "ScaleHistoryMapReason", rename_all = "snake_case")]
enum SavedScaleHistoryMapReason {
    AxisMap,
    Distance,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "ScaleHistoryMapCheck")]
struct SavedScaleHistoryMapCheck {
    changed: bool,
    #[serde(
        serialize_with = "serialize_history_map_reason",
        deserialize_with = "deserialize_history_map_reason"
    )]
    reason: Option<ScaleHistoryMapReason>,
    hand_distance_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    returned: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    returned_distance_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    returned_history_slot: Option<usize>,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "ScaleHistoryUpdate")]
struct SavedScaleHistoryUpdate {
    added: bool,
    #[serde(
        serialize_with = "serialize_scale_history_skip",
        deserialize_with = "deserialize_scale_history_skip"
    )]
    reason: Option<ScaleHistorySkip>,
    z: Option<f64>,
    deviation: i8,
    reset: bool,
    #[serde(default)]
    cleared_map_change: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "FigureEightDiagnostics")]
struct SavedFitDiagnostics {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_scale_prior_source",
        deserialize_with = "deserialize_scale_prior_source"
    )]
    scale_prior_source: Option<ScalePriorSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scale_history_count: Option<usize>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_history_map_check",
        deserialize_with = "deserialize_history_map_check"
    )]
    scale_history_map_check: Option<ScaleHistoryMapCheck>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_scale_history_update",
        deserialize_with = "deserialize_scale_history_update"
    )]
    scale_history_update: Option<ScaleHistoryUpdate>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_scale_estimator",
        deserialize_with = "deserialize_scale_estimator"
    )]
    scale_estimator: Option<ScaleEstimator>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_scale_estimator",
        deserialize_with = "deserialize_scale_estimator"
    )]
    scale_estimator_used: Option<ScaleEstimator>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_accel_fallback",
        deserialize_with = "deserialize_accel_fallback"
    )]
    accel_fallback: Option<AccelFallback>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    static_scale: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    static_scale_se: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    static_scale_se_hac: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    accel_scale: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    accel_beta_s2: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    accel_scale_se: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    accel_scale_se_hac: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    accel_rms_m_s2: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    accel_position_rms_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    static_sample_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    accel_sample_count: Option<usize>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_scale_method",
        deserialize_with = "deserialize_scale_method"
    )]
    scale_method: Option<ScaleMethod>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_stage2_reference",
        deserialize_with = "deserialize_stage2_reference"
    )]
    stage2_reference: Option<Stage2Reference>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_stage1",
        deserialize_with = "deserialize_stage1"
    )]
    stage1: Option<StageOneDiagnostics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stage1_position_rms_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stage1_free_position_rms_m: Option<f64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_stationary_point",
        deserialize_with = "deserialize_stationary_point"
    )]
    stationary_point_m: Option<Vec3>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stage2_grip_shift_mm: Option<f64>,
    #[serde(serialize_with = "serialize_fit", deserialize_with = "deserialize_fit")]
    fit: Option<FigureEightFit>,
    #[serde(
        serialize_with = "serialize_scores",
        deserialize_with = "deserialize_scores"
    )]
    axis_scores: Vec<AxisScore>,
    residual_ratio: Option<f64>,
    known_axis_mismatch: bool,
    #[serde(
        serialize_with = "serialize_scale_mode",
        deserialize_with = "deserialize_scale_mode"
    )]
    scale_mode: Option<ScaleMode>,
    off_pivot_rms_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scale_se: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    estimated_scale: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scale_se_hac: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scale_se_used: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scale_weight: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scale_post_sd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tilt_deg: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tilt_up_x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tilt_up_z: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tilt_orientation_spread_rad: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scale_tilt_removed: Option<f64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_refinement",
        deserialize_with = "deserialize_refinement"
    )]
    refinement: Option<RefinementDiagnostics>,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "RefinementDiagnostics")]
struct SavedRefinement {
    position_offset_ms: i32,
    orientation_offset_ms: i32,
    theta_orientation_weight: f64,
    position_only_yaw_rad: f64,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "FigureEightFit")]
struct SavedFit {
    #[serde(with = "axis_map")]
    axis_map: AxisMap,
    #[serde(with = "SavedCalibration")]
    calibration: Calibration,
    offset_ms: i32,
    sample_count: usize,
    position_rms_m: f64,
    orientation_spread_rad: f64,
    #[serde(with = "SavedVec3")]
    lever_arm_m: Vec3,
    lever_m: f64,
    lever_se_m: f64,
    axis_residual_ratio: Option<f64>,
    #[serde(with = "SavedScaleMode")]
    scale_mode: ScaleMode,
    off_pivot_rms_m: f64,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "Calibration")]
struct SavedCalibration {
    yaw_rad: f64,
    #[serde(with = "SavedVec3")]
    translation: Vec3,
    scale: f64,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "Vec3")]
struct SavedVec3 {
    x: f64,
    y: f64,
    z: f64,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "AxisScore")]
struct SavedScore {
    #[serde(with = "axis_map")]
    axis_map: AxisMap,
    residual: f64,
    scale: f64,
}

mod axis_map {
    use super::*;

    pub(super) fn serialize<S: serde::Serializer>(axis: &AxisMap, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(axis)
    }

    pub(super) fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<AxisMap, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

fn serialize_axis_group<S: serde::Serializer>(
    group: &Option<AxisGroup>,
    s: S,
) -> Result<S::Ok, S::Error> {
    group
        .map(|group| group.representative().to_string())
        .serialize(s)
}

fn deserialize_axis_group<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<AxisGroup>, D::Error> {
    Option::<String>::deserialize(d)?
        .map(|axis| axis.parse::<AxisMap>().map(AxisMap::group))
        .transpose()
        .map_err(serde::de::Error::custom)
}

// Serde's remote definitions operate on a single value. These adapters apply
// them within an Option or Vec without adding a serde dependency to openut-space.
macro_rules! saved_option {
    ($save:ident, $load:ident, $value:ty, $remote:literal) => {
        fn $save<S: serde::Serializer>(value: &Option<$value>, s: S) -> Result<S::Ok, S::Error> {
            #[derive(Serialize)]
            struct Saved<'a>(#[serde(with = $remote)] &'a $value);
            value.as_ref().map(Saved).serialize(s)
        }

        fn $load<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<$value>, D::Error> {
            #[derive(Deserialize)]
            struct Saved(#[serde(with = $remote)] $value);
            Ok(Option::<Saved>::deserialize(d)?.map(|value| value.0))
        }
    };
}

macro_rules! saved_vec {
    ($save:ident, $load:ident, $value:ty, $remote:literal) => {
        fn $save<S: serde::Serializer>(values: &[$value], s: S) -> Result<S::Ok, S::Error> {
            #[derive(Serialize)]
            struct Saved<'a>(#[serde(with = $remote)] &'a $value);
            s.collect_seq(values.iter().map(Saved))
        }

        fn $load<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<$value>, D::Error> {
            #[derive(Deserialize)]
            struct Saved(#[serde(with = $remote)] $value);
            Ok(Vec::<Saved>::deserialize(d)?
                .into_iter()
                .map(|value| value.0)
                .collect())
        }
    };
}

saved_option!(
    serialize_scale_prior_source,
    deserialize_scale_prior_source,
    ScalePriorSource,
    "SavedScalePriorSource"
);
saved_option!(
    serialize_scale_history_skip,
    deserialize_scale_history_skip,
    ScaleHistorySkip,
    "SavedScaleHistorySkip"
);
saved_option!(
    serialize_history_map_reason,
    deserialize_history_map_reason,
    ScaleHistoryMapReason,
    "SavedScaleHistoryMapReason"
);
saved_option!(
    serialize_history_map_check,
    deserialize_history_map_check,
    ScaleHistoryMapCheck,
    "SavedScaleHistoryMapCheck"
);
saved_option!(
    serialize_scale_history_update,
    deserialize_scale_history_update,
    ScaleHistoryUpdate,
    "SavedScaleHistoryUpdate"
);
saved_option!(
    serialize_fit_diagnostics,
    deserialize_fit_diagnostics,
    FigureEightDiagnostics,
    "SavedFitDiagnostics"
);
saved_option!(
    serialize_fit_error,
    deserialize_fit_error,
    FitError,
    "SavedFitError"
);
saved_option!(serialize_pair, deserialize_pair, MatchedPair, "SavedPair");
saved_option!(serialize_fit, deserialize_fit, FigureEightFit, "SavedFit");
saved_option!(
    serialize_refinement,
    deserialize_refinement,
    RefinementDiagnostics,
    "SavedRefinement"
);
saved_option!(
    serialize_scale_mode,
    deserialize_scale_mode,
    ScaleMode,
    "SavedScaleMode"
);
saved_option!(
    serialize_scale_method,
    deserialize_scale_method,
    ScaleMethod,
    "SavedScaleMethod"
);
saved_option!(
    serialize_stage2_reference,
    deserialize_stage2_reference,
    Stage2Reference,
    "SavedStage2Reference"
);
saved_option!(
    serialize_scale_estimator,
    deserialize_scale_estimator,
    ScaleEstimator,
    "SavedScaleEstimator"
);
saved_option!(
    serialize_accel_fallback,
    deserialize_accel_fallback,
    AccelFallback,
    "SavedAccelFallback"
);
saved_option!(
    serialize_stage1,
    deserialize_stage1,
    StageOneDiagnostics,
    "SavedStageOne"
);
saved_option!(
    serialize_stationary_point,
    deserialize_stationary_point,
    Vec3,
    "SavedVec3"
);
saved_vec!(
    serialize_samples,
    deserialize_samples,
    CalibrationSampleDiagnostic,
    "SavedSampleDiagnostic"
);
saved_vec!(
    serialize_scores,
    deserialize_scores,
    AxisScore,
    "SavedScore"
);

#[derive(Deserialize, Serialize)]
struct SavedTrace<C, E> {
    version: u32,
    started_at_unix_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    button_start: Option<ButtonStart>,
    config: C,
    elapsed: Duration,
    events: Vec<SavedEvent>,
    end: E,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    diagnostics: Option<TraceDiagnostics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    steamvr: Option<PoseDiagnostics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dashboard: Option<DashboardDiagnostics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    after: Option<SavedAfter>,
}

#[derive(Deserialize, Serialize)]
struct SavedAfter {
    tracker: u32,
    controller: u32,
    end: AfterEnd,
    events: Vec<SavedEvent>,
}

impl<C, E> SavedTrace<C, E>
where
    C: Into<CalibrationFlowConfig>,
    E: Into<AttemptEnd>,
{
    fn into_trace(self, migrate_legacy_tracker_rotation: bool) -> AttemptTrace {
        AttemptTrace {
            started_at_unix_ms: self.started_at_unix_ms,
            button_start: self.button_start,
            config: self.config.into(),
            elapsed: self.elapsed,
            events: self
                .events
                .into_iter()
                .filter_map(|event| event.into_event(migrate_legacy_tracker_rotation))
                .collect(),
            end: self.end.into(),
            diagnostics: self.diagnostics.map(|value| value.0),
            steamvr: self.steamvr,
            dashboard: self.dashboard,
            after: self.after.map(|after| AfterTrace {
                tracker: after.tracker,
                controller: after.controller,
                end: after.end,
                events: after
                    .events
                    .into_iter()
                    .filter_map(|event| event.into_event(migrate_legacy_tracker_rotation))
                    .collect(),
            }),
        }
    }
}

impl From<TraceConfig> for CalibrationFlowConfig {
    fn from(config: TraceConfig) -> Self {
        config.0
    }
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum SavedEvent {
    Tracker {
        device: u32,
        #[serde(flatten)]
        sample: SavedSample,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        velocity_mps: Option<[f64; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        angular_velocity_rps: Option<[f64; 3]>,
    },
    Controller {
        device: u32,
        #[serde(flatten)]
        sample: SavedSample,
    },
    SteamvrTracker {
        device: u32,
        #[serde(flatten)]
        sample: SavedSample,
        velocity_mps: [f64; 3],
        angular_velocity_rps: [f64; 3],
    },
    ControllerDisplay {
        device: u32,
        #[serde(flatten)]
        sample: SavedSample,
        horizon_s: f64,
    },
    SteamvrTrackerDisplay {
        device: u32,
        #[serde(flatten)]
        sample: SavedSample,
        horizon_s: f64,
    },
    Tick {
        at: Duration,
    },
    #[serde(other)]
    Unknown,
}

fn saved_vector(value: Vec3) -> [f64; 3] {
    [value.x, value.y, value.z]
}

fn motion_vector([x, y, z]: [f64; 3]) -> Vec3 {
    Vec3::new(x, y, z)
}

fn finite_vector(value: Vec3) -> bool {
    saved_vector(value).into_iter().all(f64::is_finite)
}

#[derive(Deserialize, Serialize)]
struct SavedSample {
    at: Duration,
    position_m: [f64; 3],
    rotation_wxyz: [f64; 4],
}

impl From<TimedSample> for SavedSample {
    fn from(sample: TimedSample) -> Self {
        let Vec3 { x, y, z } = sample.pose.position;
        let Quat {
            w,
            x: qx,
            y: qy,
            z: qz,
        } = sample.pose.rotation;
        Self {
            at: sample.at,
            position_m: [x, y, z],
            rotation_wxyz: [w, qx, qy, qz],
        }
    }
}

impl From<SavedSample> for TimedSample {
    fn from(sample: SavedSample) -> Self {
        let [x, y, z] = sample.position_m;
        let [w, qx, qy, qz] = sample.rotation_wxyz;
        Self {
            at: sample.at,
            pose: Pose {
                position: Vec3::new(x, y, z),
                rotation: Quat::new(w, qx, qy, qz),
            },
        }
    }
}

impl From<AttemptEvent> for SavedEvent {
    fn from(event: AttemptEvent) -> Self {
        match event {
            AttemptEvent::Tracker { device, sample } => Self::Tracker {
                device,
                sample: sample.into(),
                velocity_mps: None,
                angular_velocity_rps: None,
            },
            AttemptEvent::TrackerMotion {
                device,
                sample,
                velocity_mps,
                angular_velocity_rps,
            } => Self::Tracker {
                device,
                sample: sample.into(),
                velocity_mps: velocity_mps.map(saved_vector),
                angular_velocity_rps: angular_velocity_rps.map(saved_vector),
            },
            AttemptEvent::Controller { device, sample } => Self::Controller {
                device,
                sample: sample.into(),
            },
            AttemptEvent::SteamvrTracker {
                device,
                sample,
                velocity_mps,
                angular_velocity_rps,
            } => Self::SteamvrTracker {
                device,
                sample: sample.into(),
                velocity_mps: saved_vector(velocity_mps),
                angular_velocity_rps: saved_vector(angular_velocity_rps),
            },
            AttemptEvent::ControllerDisplay {
                device,
                sample,
                horizon_s,
            } => Self::ControllerDisplay {
                device,
                sample: sample.into(),
                horizon_s,
            },
            AttemptEvent::SteamvrTrackerDisplay {
                device,
                sample,
                horizon_s,
            } => Self::SteamvrTrackerDisplay {
                device,
                sample: sample.into(),
                horizon_s,
            },
            AttemptEvent::Tick { at } => Self::Tick { at },
        }
    }
}

impl SavedEvent {
    fn into_event(self, migrate_legacy_tracker_rotation: bool) -> Option<AttemptEvent> {
        Some(match self {
            Self::Tracker {
                device,
                mut sample,
                velocity_mps,
                angular_velocity_rps,
            } => {
                if migrate_legacy_tracker_rotation {
                    let [a, b, c, d] = sample.rotation_wxyz;
                    sample.rotation_wxyz = [b, a, d, c];
                }
                let sample = sample.into();
                if velocity_mps.is_none() && angular_velocity_rps.is_none() {
                    AttemptEvent::Tracker { device, sample }
                } else {
                    AttemptEvent::TrackerMotion {
                        device,
                        sample,
                        velocity_mps: velocity_mps.map(motion_vector),
                        angular_velocity_rps: angular_velocity_rps.map(motion_vector),
                    }
                }
            }
            Self::Controller { device, sample } => AttemptEvent::Controller {
                device,
                sample: sample.into(),
            },
            Self::SteamvrTracker {
                device,
                sample,
                velocity_mps,
                angular_velocity_rps,
            } => AttemptEvent::SteamvrTracker {
                device,
                sample: sample.into(),
                velocity_mps: motion_vector(velocity_mps),
                angular_velocity_rps: motion_vector(angular_velocity_rps),
            },
            Self::ControllerDisplay {
                device,
                sample,
                horizon_s,
            } => AttemptEvent::ControllerDisplay {
                device,
                sample: sample.into(),
                horizon_s,
            },
            Self::SteamvrTrackerDisplay {
                device,
                sample,
                horizon_s,
            } => AttemptEvent::SteamvrTrackerDisplay {
                device,
                sample: sample.into(),
                horizon_s,
            },
            Self::Tick { at } => AttemptEvent::Tick { at },
            Self::Unknown => return None,
        })
    }
}

/// Reads a complete trace from disk without reordering events or normalizing poses.
pub fn read(path: &Path) -> io::Result<AttemptTrace> {
    read_with_refinement_defaults(path).map(|(trace, _)| trace)
}

/// Also identifies older traces that need current defaults for refinement settings.
pub fn read_with_refinement_defaults(path: &Path) -> io::Result<(AttemptTrace, bool)> {
    decode_with_refinement_defaults(&read_bytes(path)?)
}

/// Diagnostic bundles accept the current format without migrating older traces.
pub(crate) fn read_current(path: &Path) -> io::Result<AttemptTrace> {
    let bytes = read_bytes(path)?;
    #[derive(Deserialize)]
    struct Header {
        version: u32,
    }
    let header: Header = serde_json::from_slice(&bytes).map_err(invalid_read)?;
    if header.version != VERSION {
        return Err(io::ErrorKind::Unsupported.into());
    }
    decode_with_refinement_defaults(&bytes).map(|(trace, _)| trace)
}

pub(crate) fn read_bytes(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

pub(crate) fn decode_with_refinement_defaults(bytes: &[u8]) -> io::Result<(AttemptTrace, bool)> {
    #[derive(Deserialize)]
    struct Header {
        version: u32,
        #[serde(default)]
        config: SettingsHeader,
    }
    #[derive(Default, Deserialize)]
    struct SettingsHeader {
        #[serde(default)]
        fit: Option<RefinementHeader>,
    }
    #[derive(Deserialize)]
    struct RefinementHeader {
        theta_orientation_weight: Option<f64>,
        fine_offset_ms: Option<i32>,
        orientation_offset_ms: Option<i32>,
        scale_se_max: Option<f64>,
        scale_jackknife_blocks: Option<usize>,
        scale_prior_sd: Option<f64>,
        scale_se_inflation: Option<f64>,
        scale_se_floor: Option<f64>,
        scale_hac_lag: Option<usize>,
    }
    let Header { version, config } = serde_json::from_slice(bytes).map_err(invalid_read)?;
    let used_defaults = config.fit.is_none_or(|fit| {
        fit.theta_orientation_weight.is_none()
            || fit.fine_offset_ms.is_none()
            || fit.orientation_offset_ms.is_none()
            || fit.scale_se_max.is_none()
            || fit.scale_jackknife_blocks.is_none()
            || fit.scale_prior_sd.is_none()
            || fit.scale_se_inflation.is_none()
            || fit.scale_se_floor.is_none()
            || fit.scale_hac_lag.is_none()
    });
    let trace = match version {
        VERSION => serde_json::from_slice::<SavedTrace<TraceConfig, AttemptEnd>>(bytes)
            .map(|trace| trace.into_trace(false))
            .map_err(invalid_read),
        2 => serde_json::from_slice::<SavedTrace<TraceConfig, AttemptEnd>>(bytes)
            .map(|trace| trace.into_trace(true))
            .map_err(invalid_read),
        1 => serde_json::from_slice::<SavedTrace<LegacyConfig, LegacyEnd>>(bytes)
            .map(|trace| trace.into_trace(true))
            .map_err(invalid_read),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }?;
    if trace
        .dashboard
        .as_ref()
        .is_some_and(|stats| !dashboard_values_are_valid(stats))
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if trace
        .diagnostics
        .as_ref()
        .and_then(|d| d.fit.as_ref())
        .and_then(|fit| fit.scale_history_map_check)
        .is_some_and(|check| !valid_history_map_check(check))
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((trace, used_defaults))
}

fn valid_history_map_check(check: ScaleHistoryMapCheck) -> bool {
    let valid_distance = |distance: f64| distance.is_finite() && distance >= 0.0;
    check.hand_distance_m.is_none_or(valid_distance)
        && check.returned_distance_m.is_none_or(valid_distance)
        && check.returned.is_none_or(|_| check.changed)
        && check
            .returned_history_slot
            .is_none_or(|slot| slot < openut_space::calib::SCALE_HISTORY_MAP_LIMIT)
        && (check.returned == Some(true)
            || (check.returned_distance_m.is_none() && check.returned_history_slot.is_none()))
}

/// Commits a complete trace to its own file and keeps the 20 newest attempts.
/// Saves within this process are serialized through retention.
pub fn write(directory: &Path, trace: &AttemptTrace) -> io::Result<()> {
    write_detailed(directory, trace).map_err(WriteFailure::into_io_error)
}

/// The operation is fixed text; formatting never exposes the source error's message.
pub(crate) struct WriteFailure {
    operation: &'static str,
    error: io::Error,
}

impl WriteFailure {
    fn new(operation: &'static str, error: io::Error) -> Self {
        Self { operation, error }
    }

    pub(crate) fn operation(&self) -> &'static str {
        self.operation
    }

    pub(crate) fn kind(&self) -> io::ErrorKind {
        self.error.kind()
    }

    pub(crate) fn raw_os_error(&self) -> Option<i32> {
        self.error.raw_os_error()
    }

    fn into_io_error(self) -> io::Error {
        self.error
    }
}

impl fmt::Display for WriteFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}: kind={}, os={:?}",
            self.operation(),
            self.kind(),
            self.raw_os_error()
        )
    }
}

impl fmt::Debug for WriteFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

/// A name reserved before post-completion samples finish arriving.
/// The empty temporary file prevents another writer from claiming the name.
pub(crate) struct ReservedAttempt {
    directory: PathBuf,
    destination: PathBuf,
    temporary: Option<PathBuf>,
    file: Option<File>,
    #[cfg(any(windows, test))]
    started_at_unix_ms: u64,
    #[cfg(any(windows, test))]
    name: String,
}

#[cfg(any(windows, test))]
impl ReservedAttempt {
    pub(crate) fn name(&self) -> &str {
        &self.name
    }
}

impl Drop for ReservedAttempt {
    fn drop(&mut self) {
        // Windows requires closing the handle before removing its reservation.
        drop(self.file.take());
        if let Some(temporary) = self.temporary.take() {
            let _ = fs::remove_file(temporary);
        }
    }
}

#[cfg(any(windows, test))]
pub(crate) fn reserve_attempt(
    directory: &Path,
    started_at_unix_ms: u64,
) -> Result<ReservedAttempt, WriteFailure> {
    let _guard = lock_write(&WRITE_LOCK)?;
    reserve_attempt_unlocked(directory, started_at_unix_ms)
}

fn reserve_attempt_unlocked(
    directory: &Path,
    started_at_unix_ms: u64,
) -> Result<ReservedAttempt, WriteFailure> {
    fs::create_dir_all(directory).map_err(|error| WriteFailure::new("create_directory", error))?;
    let (destination, temporary, file) = reserve_file(directory, started_at_unix_ms)?;
    // reserve_file always constructs the ASCII basename from the timestamp and sequence.
    #[cfg(any(windows, test))]
    let name = destination
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    Ok(ReservedAttempt {
        directory: directory.to_owned(),
        destination,
        temporary: Some(temporary),
        file: Some(file),
        #[cfg(any(windows, test))]
        started_at_unix_ms,
        #[cfg(any(windows, test))]
        name,
    })
}

pub(crate) fn write_detailed(directory: &Path, trace: &AttemptTrace) -> Result<(), WriteFailure> {
    // Reservation and retention must observe one complete in-process save at a time.
    let _guard = lock_write(&WRITE_LOCK)?;
    let bytes = trace_bytes(trace)?;
    let reserved = reserve_attempt_unlocked(directory, trace.started_at_unix_ms)?;
    write_reserved_bytes(reserved, &bytes)
}

/// Completes a previously reserved recording, preserving its basename in the history.
#[cfg(any(windows, test))]
pub(crate) fn write_reserved_detailed(
    trace: &AttemptTrace,
    reserved: ReservedAttempt,
) -> Result<(), WriteFailure> {
    let _guard = lock_write(&WRITE_LOCK)?;
    if trace.started_at_unix_ms != reserved.started_at_unix_ms {
        return Err(WriteFailure::new(
            "validate_reservation",
            io::ErrorKind::InvalidInput.into(),
        ));
    }
    let bytes = trace_bytes(trace)?;
    write_reserved_bytes(reserved, &bytes)
}

fn write_reserved_bytes(mut reserved: ReservedAttempt, bytes: &[u8]) -> Result<(), WriteFailure> {
    let file = reserved
        .file
        .as_mut()
        .ok_or_else(|| WriteFailure::new("write_temporary", io::ErrorKind::InvalidInput.into()))?;
    file.write_all(bytes)
        .map_err(|error| WriteFailure::new("write_temporary", error))?;
    file.sync_all()
        .map_err(|error| WriteFailure::new("sync_temporary", error))?;
    drop(reserved.file.take());
    let temporary = reserved
        .temporary
        .as_ref()
        .ok_or_else(|| WriteFailure::new("rename_temporary", io::ErrorKind::InvalidInput.into()))?;
    fs::rename(temporary, &reserved.destination)
        .map_err(|error| WriteFailure::new("rename_temporary", error))?;
    reserved.temporary = None;
    retain_attempts(&reserved.directory)
}

fn retain_attempts(directory: &Path) -> Result<(), WriteFailure> {
    let mut files = attempt_files_detailed(
        directory,
        ["retention_list", "retention_entry", "retention_file_type"],
    )?;
    files.sort_unstable_by_key(|(order, _)| Reverse(*order));
    for (_, path) in files.into_iter().skip(RETAINED_ATTEMPTS) {
        #[cfg(test)]
        tests::before_retention_remove();
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(WriteFailure::new("retention_remove", error)),
        }
    }
    Ok(())
}

/// Rebuilds only the typed fields, without saving a file or running retention.
pub fn to_bytes(trace: &AttemptTrace) -> io::Result<Vec<u8>> {
    trace_bytes(trace).map_err(WriteFailure::into_io_error)
}

fn trace_bytes(trace: &AttemptTrace) -> Result<Vec<u8>, WriteFailure> {
    if !trace_values_are_finite(trace) {
        return Err(WriteFailure::new(
            "validate_trace",
            io::ErrorKind::InvalidInput.into(),
        ));
    }
    let saved = SavedTrace {
        version: VERSION,
        started_at_unix_ms: trace.started_at_unix_ms,
        button_start: trace.button_start,
        config: TraceConfig(trace.config.clone()),
        elapsed: trace.elapsed,
        events: trace.events.iter().copied().map(SavedEvent::from).collect(),
        end: trace.end,
        diagnostics: trace.diagnostics.clone().map(TraceDiagnostics),
        steamvr: trace.steamvr.clone(),
        dashboard: trace.dashboard.clone(),
        after: trace.after.as_ref().map(|after| SavedAfter {
            tracker: after.tracker,
            controller: after.controller,
            end: after.end,
            events: after.events.iter().copied().map(SavedEvent::from).collect(),
        }),
    };
    let mut bytes = serde_json::to_vec(&saved)
        .map_err(invalid_write)
        .map_err(|error| WriteFailure::new("serialize_trace", error))?;
    bytes.push(b'\n');
    if bytes.len() > MAX_FILE_BYTES {
        return Err(WriteFailure::new(
            "validate_size",
            io::ErrorKind::InvalidInput.into(),
        ));
    }
    Ok(bytes)
}

fn lock_write(lock: &Mutex<()>) -> Result<MutexGuard<'_, ()>, WriteFailure> {
    lock.lock().map_err(|_| {
        WriteFailure::new(
            "write_lock",
            io::Error::other("calibration attempt write lock is poisoned"),
        )
    })
}

fn trace_values_are_finite(trace: &AttemptTrace) -> bool {
    let config = &trace.config.fit;
    [
        config.accel_min_fraction,
        config.accel_beta_min,
        config.accel_beta_max,
        config.min_correlation,
        config.theta_orientation_weight,
        config.scale_se_max,
        config.scale_prior_center,
        config.scale_prior_sd,
        config.scale_se_inflation,
        config.scale_se_floor,
        config.lever_regularization,
        config.scale_observability_min_m,
        config.axis_position_unit_m,
        config.axis_orientation_unit_rad,
        config.axis_residual_floor,
        config.yaw_tolerance_rad,
        config.min_pivot_ratio,
        config.max_position_rms_m,
        config.max_orientation_spread_rad,
        config.min_axis_residual_ratio,
        config.count.min_moving_speed_m_s,
        config.count.paired_base_m_s,
        config.count.paired_speed_fraction,
        config.count.min_turn_rad,
        config.count.min_turn_second_std_m,
        config.count.required_horizontal_std_m,
        config.count.required_second_std_m,
        config.min_scale,
        config.max_scale,
    ]
    .into_iter()
    .all(f64::is_finite)
        && trace
            .events
            .iter()
            .chain(trace.after.iter().flat_map(|after| &after.events))
            .all(|event| {
                let sample = match event {
                    AttemptEvent::Tracker { sample, .. }
                    | AttemptEvent::Controller { sample, .. } => sample,
                    AttemptEvent::TrackerMotion {
                        sample,
                        velocity_mps,
                        angular_velocity_rps,
                        ..
                    } => {
                        if !velocity_mps.is_none_or(finite_vector)
                            || !angular_velocity_rps.is_none_or(finite_vector)
                        {
                            return false;
                        }
                        sample
                    }
                    AttemptEvent::SteamvrTracker {
                        sample,
                        velocity_mps,
                        angular_velocity_rps,
                        ..
                    } => {
                        if !finite_vector(*velocity_mps) || !finite_vector(*angular_velocity_rps) {
                            return false;
                        }
                        sample
                    }
                    AttemptEvent::ControllerDisplay {
                        sample, horizon_s, ..
                    }
                    | AttemptEvent::SteamvrTrackerDisplay {
                        sample, horizon_s, ..
                    } => {
                        if !(0.0..=0.2).contains(horizon_s) {
                            return false;
                        }
                        sample
                    }
                    AttemptEvent::Tick { .. } => return true,
                };
                let Vec3 { x, y, z } = sample.pose.position;
                let Quat {
                    w,
                    x: qx,
                    y: qy,
                    z: qz,
                } = sample.pose.rotation;
                [x, y, z, w, qx, qy, qz].into_iter().all(f64::is_finite)
            })
        && trace
            .dashboard
            .as_ref()
            .is_none_or(dashboard_values_are_valid)
        && trace
            .diagnostics
            .as_ref()
            .is_none_or(diagnostics_values_are_finite)
}

fn dashboard_values_are_valid(diagnostics: &DashboardDiagnostics) -> bool {
    [
        diagnostics.upload_median_ms,
        diagnostics.upload_max_ms,
        diagnostics.draw_median_ms,
        diagnostics.draw_max_ms,
    ]
    .into_iter()
    .all(|value| value.is_finite() && value >= 0.0)
}

fn diagnostics_values_are_finite(diagnostics: &AttemptDiagnostics) -> bool {
    let CountProgress {
        horizontal_std_m,
        second_std_m,
        current,
        peak,
        ..
    } = diagnostics.progress;
    [
        horizontal_std_m,
        second_std_m,
        current,
        peak,
        diagnostics.figure_eight_fraction,
    ]
    .into_iter()
    .all(f64::is_finite)
        && diagnostics
            .pair
            .is_none_or(|pair| pair.correlation.is_finite())
        && diagnostics.fit.as_ref().is_none_or(|fit| {
            fit.scale_history_map_check
                .is_none_or(valid_history_map_check)
                && fit.scale_history_update.is_none_or(|update| {
                    update.z.is_none_or(f64::is_finite) && (-1..=1).contains(&update.deviation)
                })
                && fit.static_scale.is_none_or(f64::is_finite)
                && fit.static_scale_se.is_none_or(f64::is_finite)
                && fit.static_scale_se_hac.is_none_or(f64::is_finite)
                && fit.accel_scale.is_none_or(f64::is_finite)
                && fit.accel_beta_s2.is_none_or(f64::is_finite)
                && fit.accel_scale_se.is_none_or(f64::is_finite)
                && fit.accel_scale_se_hac.is_none_or(f64::is_finite)
                && fit.accel_rms_m_s2.is_none_or(f64::is_finite)
                && fit.accel_position_rms_m.is_none_or(f64::is_finite)
                && fit.stage1_position_rms_m.is_none_or(f64::is_finite)
                && fit.stage1_free_position_rms_m.is_none_or(f64::is_finite)
                && fit.stage2_grip_shift_mm.is_none_or(f64::is_finite)
                && fit
                    .stationary_point_m
                    .is_none_or(|p| [p.x, p.y, p.z].into_iter().all(f64::is_finite))
                && fit.stage1.is_none_or(|stage| {
                    stage.refinement.theta_orientation_weight.is_finite()
                        && stage.refinement.position_only_yaw_rad.is_finite()
                        && stage_fit_finite(stage.fit)
                })
                && fit.residual_ratio.is_none_or(f64::is_finite)
                && fit.off_pivot_rms_m.is_none_or(f64::is_finite)
                && fit.scale_se.is_none_or(f64::is_finite)
                && fit.estimated_scale.is_none_or(f64::is_finite)
                && fit.scale_se_hac.is_none_or(f64::is_finite)
                && fit.scale_se_used.is_none_or(f64::is_finite)
                && fit.scale_weight.is_none_or(f64::is_finite)
                && fit.scale_post_sd.is_none_or(f64::is_finite)
                && fit.tilt_deg.is_none_or(f64::is_finite)
                && fit.tilt_up_x.is_none_or(f64::is_finite)
                && fit.tilt_up_z.is_none_or(f64::is_finite)
                && fit.tilt_orientation_spread_rad.is_none_or(f64::is_finite)
                && fit.scale_tilt_removed.is_none_or(f64::is_finite)
                && fit.refinement.is_none_or(|refinement| {
                    refinement.theta_orientation_weight.is_finite()
                        && refinement.position_only_yaw_rad.is_finite()
                })
                && fit
                    .axis_scores
                    .iter()
                    .all(|score| score.residual.is_finite() && score.scale.is_finite())
                && fit.fit.is_none_or(|fit| {
                    let Vec3 {
                        x: lever_x,
                        y: lever_y,
                        z: lever_z,
                    } = fit.lever_arm_m;
                    let Vec3 { x, y, z } = fit.calibration.translation;
                    [
                        x,
                        y,
                        z,
                        lever_x,
                        lever_y,
                        lever_z,
                        fit.calibration.yaw_rad,
                        fit.calibration.scale,
                        fit.position_rms_m,
                        fit.orientation_spread_rad,
                        fit.lever_m,
                        fit.lever_se_m,
                        fit.off_pivot_rms_m,
                    ]
                    .into_iter()
                    .all(f64::is_finite)
                        && fit.axis_residual_ratio.is_none_or(f64::is_finite)
                })
        })
}

fn stage_fit_finite(fit: FigureEightFit) -> bool {
    let t = fit.calibration.translation;
    let e = fit.lever_arm_m;
    [
        t.x,
        t.y,
        t.z,
        e.x,
        e.y,
        e.z,
        fit.calibration.yaw_rad,
        fit.calibration.scale,
        fit.position_rms_m,
        fit.orientation_spread_rad,
        fit.lever_m,
        fit.lever_se_m,
        fit.off_pivot_rms_m,
    ]
    .into_iter()
    .all(f64::is_finite)
        && fit.axis_residual_ratio.is_none_or(f64::is_finite)
}

fn invalid_read(_: serde_json::Error) -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn invalid_write(_: serde_json::Error) -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

fn reserve_file(directory: &Path, start_ms: u64) -> Result<(PathBuf, PathBuf, File), WriteFailure> {
    let sequence = attempt_files_detailed(
        directory,
        [
            "reservation_list",
            "reservation_entry",
            "reservation_file_type",
        ],
    )?
    .into_iter()
    .filter_map(|((time, sequence), _)| (time == start_ms).then_some(sequence))
    .max()
    .map_or(Ok(0), next_sequence)
    .map_err(|error| WriteFailure::new("reservation_sequence", error))?;

    reserve_file_from_sequence(directory, start_ms, sequence)
}

fn reserve_file_from_sequence(
    directory: &Path,
    start_ms: u64,
    mut sequence: u64,
) -> Result<(PathBuf, PathBuf, File), WriteFailure> {
    loop {
        let name = format!("attempt-{start_ms:020}-{sequence:020}.json");
        let destination = directory.join(&name);
        // The temporary name reserves the final name across concurrent writers.
        let temporary = directory.join(format!(".{name}.tmp"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => match fs::symlink_metadata(&destination) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Ok((destination, temporary, file));
                }
                result => {
                    drop(file);
                    fs::remove_file(temporary)
                        .map_err(|error| WriteFailure::new("discard_temporary", error))?;
                    result.map_err(|error| WriteFailure::new("inspect_destination", error))?;
                }
            },
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                // Another writer can commit after the initial directory scan. On
                // Windows, reusing its temporary name while deletion is pending
                // yields AccessDenied rather than AlreadyExists. Only skip when
                // the final name is demonstrably occupied; other errors propagate.
                check_occupied_name(error, fs::symlink_metadata(&destination))
                    .map_err(|error| WriteFailure::new("reserve_temporary", error))?;
            }
        }
        sequence = next_sequence(sequence)
            .map_err(|error| WriteFailure::new("reservation_sequence", error))?;
    }
}

fn check_occupied_name(error: io::Error, destination: io::Result<fs::Metadata>) -> io::Result<()> {
    if error.kind() == io::ErrorKind::PermissionDenied && destination.is_ok() {
        Ok(())
    } else {
        Err(error)
    }
}

fn next_sequence(sequence: u64) -> io::Result<u64> {
    sequence
        .checked_add(1)
        .ok_or_else(|| io::ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
fn attempt_files(directory: &Path) -> io::Result<Vec<AttemptFile>> {
    attempt_files_detailed(directory, ["list", "entry", "file_type"])
        .map_err(WriteFailure::into_io_error)
}

fn attempt_files_detailed(
    directory: &Path,
    operations: [&'static str; 3],
) -> Result<Vec<AttemptFile>, WriteFailure> {
    let mut files = Vec::new();
    for entry in fs::read_dir(directory).map_err(|error| WriteFailure::new(operations[0], error))? {
        let entry = entry.map_err(|error| WriteFailure::new(operations[1], error))?;
        let name = entry.file_name();
        if let Some(order) = name.to_str().and_then(attempt_order)
            && entry
                .file_type()
                .map_err(|error| WriteFailure::new(operations[2], error))?
                .is_file()
        {
            files.push((order, entry.path()));
        }
    }
    Ok(files)
}

pub(crate) fn attempt_order(name: &str) -> Option<(u64, u64)> {
    let (time, sequence) = name
        .strip_prefix("attempt-")?
        .strip_suffix(".json")?
        .split_once('-')?;
    if time.len() != 20
        || sequence.len() != 20
        || !time
            .bytes()
            .chain(sequence.bytes())
            .all(|digit| digit.is_ascii_digit())
    {
        return None;
    }
    Some((time.parse().ok()?, sequence.parse().ok()?))
}

#[cfg(test)]
mod accel_tests;
#[cfg(test)]
mod history_tests;
#[cfg(test)]
mod staged_apply_tests;
#[cfg(test)]
mod staged_tests;
#[cfg(test)]
mod tests;
