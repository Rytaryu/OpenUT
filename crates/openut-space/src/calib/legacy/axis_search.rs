use crate::AxisMap;

use super::legacy_solve::{self as solve, Candidate};
use super::{CalibrationConfig, CalibrationError, CalibrationStage, FitDiagnostic, SamplePair};

pub(super) struct Fit {
    pub axis_map: AxisMap,
    pub candidate: Candidate,
    pub residual_ratio: Option<f64>,
}

pub(super) fn search(
    samples: &[SamplePair],
    config: &CalibrationConfig,
    mut diagnostics: Option<&mut Option<FitDiagnostic>>,
) -> Result<Fit, (CalibrationError, CalibrationStage)> {
    let mut candidates: Vec<_> = AxisMap::all()
        .filter(|axis| *axis == axis.group().representative())
        .filter_map(|axis_map| {
            solve::solve(samples, axis_map, config)
                .ok()
                .map(|candidate| (axis_map, candidate))
        })
        .collect();
    if candidates.is_empty() {
        return Err((
            CalibrationError::MoreRotation,
            CalibrationStage::AxisSolveFailed,
        ));
    }
    candidates.sort_by(|(map_a, a), (map_b, b)| {
        a.position_rms_m
            .total_cmp(&b.position_rms_m)
            .then_with(|| map_a.cmp(map_b))
    });
    let rejected = candidates.first().copied();
    let mut candidates = candidates.into_iter().filter(|(_, candidate)| {
        candidate.calibration.scale > 0.0 && candidate.position_rms_m.is_finite()
    });
    let Some((axis_map, candidate)) = candidates.next() else {
        if let (Some(diagnostics), Some((axis_map, candidate))) = (diagnostics, rejected) {
            *diagnostics = Some(metrics(axis_map, candidate, None));
        }
        return Err((
            CalibrationError::AxisMismatch,
            CalibrationStage::AxisMismatch,
        ));
    };
    let residual_ratio = candidates.next().map(|(_, runner_up)| {
        if runner_up.position_rms_m == candidate.position_rms_m {
            1.0 // Includes two exact fits.
        } else {
            runner_up.position_rms_m / candidate.position_rms_m
        }
    });
    if let Some(diagnostics) = diagnostics.as_mut() {
        **diagnostics = Some(metrics(axis_map, candidate, residual_ratio));
    }
    if residual_ratio.is_some_and(|ratio| ratio < config.min_axis_residual_ratio) {
        return Err((
            CalibrationError::AxisMismatch,
            CalibrationStage::AxisMismatch,
        ));
    }

    if candidate.position_rms_m > config.max_position_rms_m
        || candidate.orientation_spread_rad > config.max_orientation_spread_rad
    {
        return Err((CalibrationError::GripSlipped, CalibrationStage::GripSlipped));
    }
    if candidate.vertical_axis_error > config.max_vertical_axis_error {
        return Err((
            CalibrationError::AxisMismatch,
            CalibrationStage::AxisMismatch,
        ));
    }
    if !(config.min_scale..=config.max_scale).contains(&candidate.calibration.scale) {
        return Err((
            CalibrationError::ScaleOutOfRange,
            CalibrationStage::ScaleOutOfRange,
        ));
    }

    Ok(Fit {
        axis_map,
        candidate,
        residual_ratio,
    })
}

fn metrics(
    axis_map: AxisMap,
    candidate: Candidate,
    axis_residual_ratio: Option<f64>,
) -> FitDiagnostic {
    FitDiagnostic {
        axis_map,
        position_rms_m: candidate.position_rms_m,
        orientation_spread_rad: candidate.orientation_spread_rad,
        vertical_axis_error: candidate.vertical_axis_error,
        scale: candidate.calibration.scale,
        axis_residual_ratio,
    }
}
