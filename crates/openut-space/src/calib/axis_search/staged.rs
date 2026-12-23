//! Scale-one refinement followed by a fixed-yaw scale fit.

use super::super::collect::tracker_time;
use super::super::{AccelFallback, ScaleEstimator, Stage2Reference, StageOneDiagnostics};
use super::*;
use crate::{Quat, Vec3};

pub(super) enum StageOneFit {
    Complete(RefinedFit),
    Pending(StageTwoFit),
}

/// Frozen first-stage samples and the eligibility evidence for the second stage.
/// The final translation and lever are deliberately not solved until `finish`.
#[derive(Debug)]
pub(super) struct StageTwoFit {
    first: RefinedFit,
    mode: ScaleMode,
    scale: f64,
}

impl StageTwoFit {
    pub(super) fn first_fit(&self) -> FigureEightFit {
        self.first.fit
    }

    pub(super) fn tracker_mean(&self) -> Option<Vec3> {
        if self.first.positions.is_empty() {
            return None;
        }
        let axis = self.first.fit.axis_map;
        let mean =
            self.first
                .positions
                .iter()
                .enumerate()
                .fold(Vec3::ZERO, |mean, (index, pair)| {
                    mean + (axis.apply_position(pair.tracker.position) - mean)
                        * (1.0 / (index + 1) as f64)
                });
        [mean.x, mean.y, mean.z]
            .into_iter()
            .all(f64::is_finite)
            .then_some(mean)
    }

    pub(super) fn replace_scale_prior(
        &mut self,
        config: &FigureEightConfig,
        diagnostics: &mut FigureEightDiagnostics,
    ) {
        let (mode, scale) = scale_choice(config, diagnostics)
            .unwrap_or((self.first.fit.scale_mode, self.first.fit.calibration.scale));
        self.mode = mode;
        self.scale = scale;
    }
}

pub(super) fn begin(
    coarse: FigureEightFit,
    aligned: &impl Fn(i32) -> Vec<SamplePair>,
    acceleration: &impl Fn(Duration, AxisMap) -> Option<Vec3>,
    config: &FigureEightConfig,
    diagnostics: &mut FigureEightDiagnostics,
) -> Result<StageOneFit, FitError> {
    let mut fixed = coarse;
    if fixed.scale_mode == ScaleMode::Estimated {
        fixed.scale_mode = ScaleMode::FixedImprecise;
    }
    let first = refine_selected(fixed, aligned, config).ok_or(FitError::Unsolved)?;
    diagnostics.stage1 = Some(StageOneDiagnostics {
        fit: first.fit,
        refinement: first.evidence,
    });
    diagnostics.stage1_position_rms_m = Some(first.fit.position_rms_m);
    diagnostics.fit = Some(first.fit);
    diagnostics.refinement = Some(first.evidence);
    diagnostics.scale_mode = Some(first.fit.scale_mode);
    diagnostics.stage2_grip_shift_mm = Some(0.0);
    diagnostics.scale_estimator = Some(config.scale_estimator);

    let free = if coarse.scale_mode == ScaleMode::Estimated {
        solve::fixed_yaw(
            &first.positions,
            &first.orientations,
            first.fit.axis_map,
            first.fit.calibration.yaw_rad,
            ScaleMode::Estimated,
            1.0,
            config,
        )
        .ok()
        .filter(|fit| fit.calibration.scale > 0.0)
    } else {
        None
    };
    diagnostics.stage1_free_position_rms_m = free.map(|fit| fit.position_rms_m);
    // A scale mismatch alone is not grip slip. Keep the scale-one T1 unchanged,
    // and use its residual when a free fit is unavailable or scale is fixed.
    let mut quality = first.fit;
    if let Some(free) = free {
        quality.position_rms_m = free.position_rms_m;
    }
    check_quality(quality, config)?;
    if coarse.scale_mode != ScaleMode::Estimated {
        return Ok(StageOneFit::Complete(first));
    }

    let axis = first.fit.axis_map;
    let theta = first.fit.calibration.yaw_rad;
    diagnostics.static_sample_count = Some(first.positions.len());
    diagnostics.static_scale = free.map(|fit| fit.calibration.scale);
    let static_hac = free.and_then(|_| solve::scale_se_hac(&first.positions, axis, theta, config));
    diagnostics.static_scale_se_hac = static_hac;
    let accelerated =
        acceleration_samples(&first.positions, axis, first.fit.offset_ms, acceleration);
    diagnostics.accel_sample_count = Some(accelerated.len());
    diagnostics.accel_rms_m_s2 = (!accelerated.is_empty())
        .then(|| {
            (accelerated.iter().map(|(_, a)| a.dot(*a)).sum::<f64>() / accelerated.len() as f64)
                .sqrt()
        })
        .filter(|rms| rms.is_finite());
    let accel: Option<solve::AccelEstimate> =
        solve::fixed_yaw_accel(&accelerated, axis, theta, config).ok();
    if let Some(accel) = accel {
        diagnostics.accel_sample_count = Some(accel.sample_count);
        diagnostics.accel_rms_m_s2 = Some(accel.accel_rms_m_s2);
    }
    diagnostics.accel_scale = accel.map(|fit| fit.scale);
    diagnostics.accel_beta_s2 = accel.map(|fit| fit.beta_s2);
    diagnostics.accel_position_rms_m = accel.map(|fit| fit.position_rms_m);
    diagnostics.accel_scale_se_hac = accel.map(|fit| fit.scale_se_hac);
    let errors = jackknife(&first, aligned, acceleration, config);
    diagnostics.static_scale_se = errors.static_se;
    diagnostics.accel_scale_se = errors.accel_se;

    // Only the selected estimator feeds shrinking. Both models above retain
    // comparable evidence, including when Static is the requested estimator.
    let fallback = if !enough_acceleration(accelerated.len(), first.positions.len(), config) {
        Some(AccelFallback::TooFewSamples)
    } else if accel.is_none() {
        Some(AccelFallback::Unsolved)
    } else if !accel.is_some_and(|fit| config.acceleration_beta_in_range(fit.beta_s2)) {
        Some(AccelFallback::BetaOutOfRange)
    } else if errors.accel_se.is_none() {
        Some(AccelFallback::JackknifeFailed)
    } else {
        None
    };
    let used = if config.scale_estimator == ScaleEstimator::Accel && fallback.is_none() {
        ScaleEstimator::Accel
    } else {
        ScaleEstimator::Static
    };
    diagnostics.scale_estimator_used = Some(used);
    diagnostics.accel_fallback = (config.scale_estimator == ScaleEstimator::Accel)
        .then_some(fallback)
        .flatten();
    let (estimated, error, hac) = match used {
        ScaleEstimator::Static => (diagnostics.static_scale, errors.static_se, static_hac),
        ScaleEstimator::Accel => (
            accel.map(|fit| fit.scale),
            errors.accel_se,
            accel.map(|fit| fit.scale_se_hac),
        ),
    };
    diagnostics.estimated_scale = estimated;
    diagnostics.scale_se = error;
    diagnostics.scale_se_hac = hac;
    let Some((mode, scale)) = scale_choice(config, diagnostics) else {
        return Ok(StageOneFit::Complete(first));
    };
    // Eligibility must be known before exposing T1: an unavailable or imprecise
    // scale retains the original one-tick path. Only T2's geometry is deferred.
    Ok(StageOneFit::Pending(StageTwoFit { first, mode, scale }))
}

fn scale_choice(
    config: &FigureEightConfig,
    diagnostics: &mut FigureEightDiagnostics,
) -> Option<(ScaleMode, f64)> {
    diagnostics.scale_se_used = None;
    diagnostics.scale_weight = None;
    diagnostics.scale_post_sd = None;
    let (estimated, error) = diagnostics.estimated_scale.zip(diagnostics.scale_se)?;
    if config.scale_prior_sd == 0.0 {
        return (!imprecise_scale(Some(error), config.scale_se_max))
            .then_some((ScaleMode::Estimated, estimated));
    }
    let posterior = shrink_scale(estimated, error, diagnostics.scale_se_hac?, config)?;
    diagnostics.scale_se_used = Some(posterior.error);
    diagnostics.scale_weight = Some(posterior.weight);
    diagnostics.scale_post_sd = Some(posterior.sd);
    Some((ScaleMode::Shrunk, posterior.scale))
}

pub(super) fn finish(
    pending: StageTwoFit,
    config: &FigureEightConfig,
    diagnostics: &mut FigureEightDiagnostics,
) -> Result<RefinedFit, FitError> {
    let StageTwoFit {
        mut first,
        mode,
        scale,
    } = pending;
    if mode == ScaleMode::FixedImprecise {
        return Ok(first);
    }
    let axis = first.fit.axis_map;
    let theta = first.fit.calibration.yaw_rad;
    let tracker_mean = first.positions.iter().fold(Vec3::ZERO, |sum, sample| {
        sum + axis.apply_position(sample.tracker.position)
    }) * (first.positions.len() as f64).recip();
    let (candidate, stationary_point) = match config.stage2_reference {
        Stage2Reference::Pivot => {
            let candidate = solve::fixed_yaw(
                &first.positions,
                &first.orientations,
                axis,
                theta,
                mode,
                scale,
                config,
            )
            .map_err(|_| FitError::Unsolved)?;
            // The translation is affine in scale. A unit step avoids dividing
            // by a posterior scale that may be exactly one or extremely close.
            let doubled = solve::fixed_yaw(
                &first.positions,
                &first.orientations,
                axis,
                theta,
                ScaleMode::Shrunk,
                2.0,
                config,
            )
            .map_err(|_| FitError::Unsolved)?;
            let kappa = doubled.calibration.translation - first.fit.calibration.translation;
            let point = Quat::yaw(theta).conjugate().rotate(kappa * -1.0);
            (candidate, point)
        }
        Stage2Reference::Grip => {
            // e, rather than the unscaled lever d=e/s, stays fixed.
            let e = first.fit.lever_arm_m;
            let mut candidate = solve::fixed_yaw_grip(
                &first.positions,
                &first.orientations,
                axis,
                theta,
                scale,
                e,
                config,
            )
            .map_err(|_| FitError::Unsolved)?;
            // e is the stage-one estimate, not a newly known exact quantity.
            candidate.lever_se_m = first.fit.lever_se_m / scale;
            (candidate, tracker_mean)
        }
    };
    let mapped = |fit: &FigureEightFit| {
        Quat::yaw(fit.calibration.yaw_rad).rotate(tracker_mean * fit.calibration.scale)
            + fit.calibration.translation
    };
    let first_hand = mapped(&first.fit);
    first.fit = fitted_candidate(
        first.fit,
        candidate,
        first.fit.offset_ms,
        first.positions.len(),
    );
    first.fit.scale_mode = mode;
    diagnostics.stationary_point_m = Some(stationary_point);
    diagnostics.stage2_grip_shift_mm = Some((mapped(&first.fit) - first_hand).norm() * 1000.0);
    Ok(first)
}

#[cfg(test)]
fn refine(
    coarse: FigureEightFit,
    aligned: &impl Fn(i32) -> Vec<SamplePair>,
    config: &FigureEightConfig,
    diagnostics: &mut FigureEightDiagnostics,
) -> Result<RefinedFit, FitError> {
    match begin(coarse, aligned, &|_, _| None, config, diagnostics)? {
        StageOneFit::Complete(first) => Ok(first),
        StageOneFit::Pending(pending) => finish(pending, config, diagnostics),
    }
}

#[derive(Default)]
struct ScaleErrors {
    static_se: Option<f64>,
    accel_se: Option<f64>,
}

fn acceleration_samples(
    positions: &[SamplePair],
    axis: AxisMap,
    offset_ms: i32,
    acceleration: &impl Fn(Duration, AxisMap) -> Option<Vec3>,
) -> Vec<(SamplePair, Vec3)> {
    positions
        .iter()
        .filter_map(|sample| {
            let at = tracker_time(sample.controller_at, offset_ms)?;
            Some((*sample, acceleration(at, axis)?))
        })
        .collect()
}

fn enough_acceleration(available: usize, total: usize, config: &FigureEightConfig) -> bool {
    available >= config.accel_min_samples
        && available as f64 >= total as f64 * config.accel_min_fraction
}

fn jackknife(
    full: &RefinedFit,
    aligned: &impl Fn(i32) -> Vec<SamplePair>,
    acceleration: &impl Fn(Duration, AxisMap) -> Option<Vec3>,
    config: &FigureEightConfig,
) -> ScaleErrors {
    let blocks = config.scale_jackknife_blocks;
    let n = full.positions.len();
    if blocks < 2 || n < blocks {
        return ScaleErrors::default();
    }
    let block_size = n / blocks;
    let mut ids: Vec<_> = full
        .positions
        .iter()
        .map(|sample| sample.controller_at)
        .collect();
    ids.sort_unstable();
    if ids.windows(2).any(|pair| pair[0] == pair[1]) {
        return ScaleErrors::default();
    }
    let mut static_scales = Vec::with_capacity(blocks);
    let mut accel_scales = Vec::with_capacity(blocks);
    for block in 0..blocks {
        let start = block * block_size;
        let end = if block + 1 == blocks {
            n
        } else {
            start + block_size
        };
        let retained = |sample: &SamplePair| {
            ids.binary_search(&sample.controller_at)
                .is_ok_and(|index| !(start..end).contains(&index))
        };
        let positions_at = |offset| aligned(offset).into_iter().filter(retained).collect();
        let Some((offset_ms, positions, _)) = best_position(
            full.fit.axis_map,
            ScaleMode::FixedImprecise,
            1.0,
            full.fit.offset_ms,
            2,
            &positions_at,
            config,
        ) else {
            return ScaleErrors::default();
        };
        let orientations: Vec<_> = full.orientations.iter().copied().filter(retained).collect();
        let Ok(first) = solve::refine(
            &positions,
            &orientations,
            full.fit.axis_map,
            ScaleMode::FixedImprecise,
            config,
        ) else {
            return ScaleErrors::default();
        };
        if let Ok(free) = solve::fixed_yaw(
            &positions,
            &orientations,
            full.fit.axis_map,
            first.calibration.yaw_rad,
            ScaleMode::Estimated,
            1.0,
            config,
        ) {
            static_scales.push(free.calibration.scale);
        }
        let accelerated =
            acceleration_samples(&positions, full.fit.axis_map, offset_ms, acceleration);
        if enough_acceleration(accelerated.len(), positions.len(), config)
            && let Ok(fit) = solve::fixed_yaw_accel(
                &accelerated,
                full.fit.axis_map,
                first.calibration.yaw_rad,
                config,
            )
        {
            accel_scales.push(fit.scale);
        }
    }
    ScaleErrors {
        static_se: (static_scales.len() == blocks)
            .then(|| jackknife_error(&static_scales))
            .flatten(),
        accel_se: (accel_scales.len() == blocks)
            .then(|| jackknife_error(&accel_scales))
            .flatten(),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod accel_tests;
