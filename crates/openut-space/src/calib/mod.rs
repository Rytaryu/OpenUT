//! Calibration of raw dongle poses against SteamVR controller poses.

mod accel;
mod axis_search;
mod collect;
mod count;
mod diagnostics;
mod discrepancy;
mod history;
#[path = "legacy/axis_search.rs"]
mod legacy_axis_search;
#[path = "legacy/solve.rs"]
mod legacy_solve;
mod motion;
mod overlap;
mod pair;
mod solve;
mod tilt;

use std::time::Duration;

use crate::{AxisGroup, AxisMap, Calibration, Handedness, SignedAxis};

use collect::SamplePair;
pub(crate) use tilt::proper_rotation;

pub use axis_search::{FigureEightFitStep, PendingFigureEightFit, choose_axis};
pub use collect::{Collector, ControllerObservation, FigureEightCollector, TimedSample};
pub use count::{CountConfig, CountProgress, SampleConditions};
pub use diagnostics::{
    AxisChoice, AxisScore, CalibrationStage, CollectionDiagnostics, ControllerDiagnostic,
    FigureEightDiagnostics, FigureEightFit, FitDiagnostic, FitDiagnostics, FitError,
    PairDiagnostic, RefinementDiagnostics, ScaleMode, StageOneDiagnostics, TrackerDiagnostic,
};
pub use discrepancy::{
    AngleResidualBin, PredictionBin, PredictionDiagnostics, PredictionSample, ResidualBin,
    ResidualDiagnostics, TimeEstimate, TimeSearch, TimeSearchReason, VrTiming,
    estimate_grip_timing, estimate_vr_timing, prediction_errors, residual_diagnostics,
};
pub use history::{
    CarryScaleHistory, SCALE_HISTORY_HUBER_K, SCALE_HISTORY_LIMIT, SCALE_HISTORY_MAP_LIMIT,
    SCALE_HISTORY_MIN_SD, SCALE_HISTORY_NIGHT_SD, SCALE_HISTORY_PRIOR_SD, ScaleHistory,
    ScaleHistoryCarry, ScaleHistoryClear, ScaleHistoryEntry, ScaleHistoryMapCheck,
    ScaleHistoryMapReason, ScaleHistoryMaps, ScaleHistorySkip, ScaleHistoryUpdate, ScalePrior,
    ScalePriorSource, scale_history_candidate,
};
pub use motion::{MotionComparison, MotionDiagnostics, MotionFit};
pub use overlap::{
    AfterReferenceError, AfterReferenceScale, OverlapBatch, OverlapError, OverlapEvaluation,
    OverlapInterval, OverlapMotion, OverlapMotionSummary, OverlapScale, OverlapStatistics,
    OverlapStopSummary, OverlapTransform, OverlapTranslation, TransformDifference,
    compare_transforms, evaluate_overlap, evaluate_overlap_batch_on_interval,
    evaluate_overlap_on_times, evaluate_overlap_with_grip, fit_after_reference,
    mean_tracker_position, select_overlap_interval,
};
pub use pair::{MatchedPair, PairConfig};
pub use solve::off_pivot_rms_m;

/// New attempts use the observed map coordinates: positive y up, right-handed.
pub const KNOWN_AXIS_GROUP: Option<AxisGroup> = Some(AxisGroup {
    up: SignedAxis::PosY,
    handedness: Handedness::Preserving,
});

/// The final fit used by a new attempt, or explicitly selected during replay.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ScaleMethod {
    Staged,
    #[default]
    Joint,
}

/// The map point held in place when the second stage changes the scale.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Stage2Reference {
    #[default]
    Pivot,
    Grip,
}

/// Position model used only to estimate the second-stage scale.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ScaleEstimator {
    #[default]
    Static,
    Accel,
}

/// Why an acceleration estimate was replaced by the static position model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccelFallback {
    TooFewSamples,
    Unsolved,
    BetaOutOfRange,
    JackknifeFailed,
}

/// Collection and fit settings for the trajectory-based calibration.
#[derive(Clone, Debug, PartialEq)]
pub struct FigureEightConfig {
    pub scale_method: ScaleMethod,
    pub stage2_reference: Stage2Reference,
    pub scale_estimator: ScaleEstimator,
    /// Half-width of the local polynomial window, in milliseconds.
    pub accel_half_window_ms: u32,
    pub accel_poly_order: usize,
    pub accel_min_fraction: f64,
    pub accel_min_samples: usize,
    /// Inclusive acceleration-coefficient limits, in seconds squared.
    pub accel_beta_min: f64,
    pub accel_beta_max: f64,
    pub sample_hz: u32,
    pub timeout: Duration,
    pub max_offset_ms: i32,
    pub offset_step_ms: i32,
    /// Orientation term in the final yaw objective; zero keeps position-only yaw.
    pub theta_orientation_weight: f64,
    /// Half-width around the selected coarse position offset, sampled every 1 ms.
    pub fine_offset_ms: i32,
    /// Half-width around the refined position offset for orientation alignment.
    pub orientation_offset_ms: i32,
    pub min_correlation: f64,
    pub max_sample_gap: Duration,
    pub pair: PairConfig,
    pub count: CountConfig,
    pub known_axis_group: Option<AxisGroup>,
    pub lever_regularization: f64,
    pub scale_observability_min_m: f64,
    /// Maximum absolute scale standard error accepted from block jackknife fits.
    pub scale_se_max: f64,
    /// Contiguous controller-time blocks used to estimate scale uncertainty.
    pub scale_jackknife_blocks: usize,
    /// Prior center for scale shrinkage.
    pub scale_prior_center: f64,
    /// Prior standard deviation; zero retains the CA-2 switch.
    pub scale_prior_sd: f64,
    /// Inflation applied to the larger jackknife/HAC scale standard error.
    pub scale_se_inflation: f64,
    /// Independent standard-error floor added in quadrature.
    pub scale_se_floor: f64,
    /// Bartlett HAC lag measured in chronological controller samples.
    pub scale_hac_lag: usize,
    pub axis_position_unit_m: f64,
    pub axis_orientation_unit_rad: f64,
    pub axis_residual_floor: f64,
    pub yaw_tolerance_rad: f64,
    pub min_pivot_ratio: f64,
    pub max_position_rms_m: f64,
    pub max_orientation_spread_rad: f64,
    pub min_axis_residual_ratio: f64,
    pub min_scale: f64,
    pub max_scale: f64,
    pub fix_scale: bool,
}

impl Default for FigureEightConfig {
    fn default() -> Self {
        Self {
            scale_method: ScaleMethod::Staged,
            stage2_reference: Stage2Reference::Pivot,
            scale_estimator: ScaleEstimator::Accel,
            accel_half_window_ms: 150,
            accel_poly_order: 3,
            accel_min_fraction: 0.8,
            accel_min_samples: 60,
            accel_beta_min: -0.004,
            accel_beta_max: 0.008,
            sample_hz: 30,
            timeout: Duration::from_secs(20),
            max_offset_ms: 150,
            offset_step_ms: 5,
            theta_orientation_weight: 3.0,
            fine_offset_ms: 4,
            orientation_offset_ms: 15,
            min_correlation: 0.8,
            max_sample_gap: Duration::from_millis(50),
            pair: PairConfig::default(),
            count: CountConfig::default(),
            known_axis_group: KNOWN_AXIS_GROUP,
            lever_regularization: 0.0025,
            scale_observability_min_m: 0.01,
            scale_se_max: 0.015,
            scale_jackknife_blocks: 6,
            scale_prior_center: 1.0,
            scale_prior_sd: 0.05,
            scale_se_inflation: 1.25,
            scale_se_floor: 0.01,
            scale_hac_lag: 10,
            axis_position_unit_m: 0.01,
            axis_orientation_unit_rad: 3.0_f64.to_radians(),
            axis_residual_floor: 0.05,
            yaw_tolerance_rad: 1e-8,
            min_pivot_ratio: 1e-6,
            max_position_rms_m: 0.02,
            max_orientation_spread_rad: 3.0_f64.to_radians(),
            min_axis_residual_ratio: 1.5,
            min_scale: 0.85,
            max_scale: 1.15,
            fix_scale: false,
        }
    }
}

impl FigureEightConfig {
    /// Validates the optional acceleration settings without changing historical defaults.
    pub fn valid_acceleration_settings(&self) -> bool {
        (50..=500).contains(&self.accel_half_window_ms)
            && matches!(self.accel_poly_order, 2 | 3)
            && self.accel_min_fraction.is_finite()
            && self.accel_min_fraction > 0.0
            && self.accel_min_fraction <= 1.0
            && self.accel_min_samples > 0
            && self.accel_beta_min.is_finite()
            && self.accel_beta_max.is_finite()
            && self.accel_beta_min < self.accel_beta_max
    }

    /// Both endpoints are accepted; the coefficient has no sign constraint.
    pub fn acceleration_beta_in_range(&self, beta: f64) -> bool {
        beta.is_finite()
            && self.accel_beta_min.is_finite()
            && self.accel_beta_max.is_finite()
            && self.accel_beta_min < self.accel_beta_max
            && (self.accel_beta_min..=self.accel_beta_max).contains(&beta)
    }
}

/// Settings for the existing attempt format, used until the K3-5 workflow migration.
#[derive(Clone, Debug, PartialEq)]
pub struct CalibrationConfig {
    pub sample_hz: u32,
    pub timeout: Duration,
    pub max_offset_ms: i32,
    pub offset_step_ms: i32,
    pub min_correlation: f64,
    pub max_sample_gap: Duration,
    pub min_motion_rad: f64,
    pub min_axis_separation_rad: f64,
    pub min_pair_rotation_rad: f64,
    pub min_pivot_ratio: f64,
    pub max_position_rms_m: f64,
    pub max_orientation_spread_rad: f64,
    pub max_vertical_axis_error: f64,
    pub min_axis_residual_ratio: f64,
    pub min_scale: f64,
    pub max_scale: f64,
    pub fix_scale: bool,
}

impl Default for CalibrationConfig {
    fn default() -> Self {
        Self {
            sample_hz: 30,
            timeout: Duration::from_secs(20),
            max_offset_ms: 150,
            offset_step_ms: 5,
            min_correlation: 0.8,
            max_sample_gap: Duration::from_millis(50),
            min_motion_rad: 30.0_f64.to_radians(),
            min_axis_separation_rad: 45.0_f64.to_radians(),
            min_pair_rotation_rad: 15.0_f64.to_radians(),
            min_pivot_ratio: 1e-6,
            max_position_rms_m: 0.02,
            max_orientation_spread_rad: 3.0_f64.to_radians(),
            max_vertical_axis_error: 0.1,
            min_axis_residual_ratio: 1.5,
            min_scale: 0.9,
            max_scale: 1.1,
            fix_scale: false,
        }
    }
}

/// Outcomes the caller can use to choose how to continue a calibration attempt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CalibrationError {
    MoreRotation,
    Uncorrelated,
    GripSlipped,
    AxisMismatch,
    ScaleOutOfRange,
    TimedOut,
}

/// Number of sufficiently distinct rotation axes observed for a single tracker.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub enum RotationProgress {
    #[default]
    None,
    OneAxis,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalibrationResult {
    /// Replaces the configured axis map and is applied directly to raw dongle poses.
    pub axis_map: AxisMap,
    /// Applied after `axis_map` to position and orientation.
    pub calibration: Calibration,
    pub tracker: u32,
    pub controller: u32,
    /// The tracker pose was interpolated at controller time minus this offset.
    pub offset_ms: i32,
    pub correlation: f64,
    pub sample_count: usize,
    pub position_rms_m: f64,
    pub orientation_spread_rad: f64,
    pub vertical_axis_error: f64,
    /// Runner-up RMS divided by the winner's RMS, if there was a runner-up.
    pub axis_residual_ratio: Option<f64>,
}

impl Collector {
    /// Selects a device pair and fits the raw poses using the supplied clock value.
    pub fn calibrate(
        &self,
        now: Duration,
        config: &CalibrationConfig,
    ) -> Result<CalibrationResult, CalibrationError> {
        self.fit(now, config, None).map_err(|(error, _)| error)
    }

    /// Runs the same fit and retains diagnostic evidence from its original passes.
    pub fn calibrate_detailed(
        &self,
        now: Duration,
        config: &CalibrationConfig,
    ) -> (Result<CalibrationResult, CalibrationError>, FitDiagnostics) {
        let mut diagnostics = FitDiagnostics {
            stage: CalibrationStage::Success,
            pairs: Vec::new(),
            fit: None,
        };
        let result = self.fit(now, config, Some(&mut diagnostics));
        let result = result.map_err(|(error, stage)| {
            diagnostics.stage = stage;
            error
        });
        (result, diagnostics)
    }

    fn fit(
        &self,
        now: Duration,
        config: &CalibrationConfig,
        mut diagnostics: Option<&mut FitDiagnostics>,
    ) -> Result<CalibrationResult, (CalibrationError, CalibrationStage)> {
        let selection = self.select(
            now,
            config,
            diagnostics.as_deref_mut().map(|data| &mut data.pairs),
        )?;
        let fit = legacy_axis_search::search(
            &selection.pairs,
            config,
            diagnostics.map(|data| &mut data.fit),
        )?;
        Ok(CalibrationResult {
            axis_map: fit.axis_map,
            calibration: fit.candidate.calibration,
            tracker: selection.tracker,
            controller: selection.controller,
            offset_ms: selection.offset_ms,
            correlation: selection.correlation,
            sample_count: selection.pairs.len(),
            position_rms_m: fit.candidate.position_rms_m,
            orientation_spread_rad: fit.candidate.orientation_spread_rad,
            vertical_axis_error: fit.candidate.vertical_axis_error,
            axis_residual_ratio: fit.residual_ratio,
        })
    }
}
