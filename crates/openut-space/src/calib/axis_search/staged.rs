//! Scale-one refinement followed by a fixed-yaw scale fit.

use super::super::{Stage2Reference, StageOneDiagnostics};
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
}

pub(super) fn begin(
    coarse: FigureEightFit,
    aligned: &impl Fn(i32) -> Vec<SamplePair>,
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
    let Some(free) = free else {
        return Ok(StageOneFit::Complete(first));
    };

    diagnostics.estimated_scale = Some(free.calibration.scale);
    let error = jackknife(&first, aligned, config);
    diagnostics.scale_se = error;
    let Some(error) = error else {
        return Ok(StageOneFit::Complete(first));
    };
    let (mode, scale) = if config.scale_prior_sd == 0.0 {
        if imprecise_scale(Some(error), config.scale_se_max) {
            return Ok(StageOneFit::Complete(first));
        }
        (ScaleMode::Estimated, free.calibration.scale)
    } else {
        let hac = solve::scale_se_hac(
            &first.positions,
            first.fit.axis_map,
            first.fit.calibration.yaw_rad,
            config,
        );
        diagnostics.scale_se_hac = hac;
        let Some(posterior) =
            hac.and_then(|hac| shrink_scale(free.calibration.scale, error, hac, config))
        else {
            return Ok(StageOneFit::Complete(first));
        };
        diagnostics.scale_se_used = Some(posterior.error);
        diagnostics.scale_weight = Some(posterior.weight);
        diagnostics.scale_post_sd = Some(posterior.sd);
        (ScaleMode::Shrunk, posterior.scale)
    };
    // Eligibility must be known before exposing T1: an unavailable or imprecise
    // scale retains the original one-tick path. Only T2's geometry is deferred.
    Ok(StageOneFit::Pending(StageTwoFit { first, mode, scale }))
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
    match begin(coarse, aligned, config, diagnostics)? {
        StageOneFit::Complete(first) => Ok(first),
        StageOneFit::Pending(pending) => finish(pending, config, diagnostics),
    }
}

fn jackknife(
    full: &RefinedFit,
    aligned: &impl Fn(i32) -> Vec<SamplePair>,
    config: &FigureEightConfig,
) -> Option<f64> {
    let blocks = config.scale_jackknife_blocks;
    let n = full.positions.len();
    if blocks < 2 || n < blocks {
        return None;
    }
    let block_size = n / blocks;
    let mut ids: Vec<_> = full
        .positions
        .iter()
        .map(|sample| sample.controller_at)
        .collect();
    ids.sort_unstable();
    if ids.windows(2).any(|pair| pair[0] == pair[1]) {
        return None;
    }
    let mut scales = Vec::with_capacity(blocks);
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
        let (.., positions, _) = best_position(
            full.fit.axis_map,
            ScaleMode::FixedImprecise,
            1.0,
            full.fit.offset_ms,
            2,
            &positions_at,
            config,
        )?;
        let orientations: Vec<_> = full.orientations.iter().copied().filter(retained).collect();
        let first = solve::refine(
            &positions,
            &orientations,
            full.fit.axis_map,
            ScaleMode::FixedImprecise,
            config,
        )
        .ok()?;
        let free = solve::fixed_yaw(
            &positions,
            &orientations,
            full.fit.axis_map,
            first.calibration.yaw_rad,
            ScaleMode::Estimated,
            1.0,
            config,
        )
        .ok()?;
        scales.push(free.calibration.scale);
    }
    jackknife_error(&scales)
}

#[cfg(test)]
mod tests;
