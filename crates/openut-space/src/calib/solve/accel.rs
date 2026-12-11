//! Fixed-yaw scale evidence with a local-acceleration predictor.

use super::{CandidateError, FigureEightConfig, LEVER, SCALE, dot, hac_error, map_samples};
use crate::calib::SamplePair;
use crate::linalg::NormalEquations;
use crate::{AxisMap, Quat, Vec3};

const BETA: usize = 7;

/// Evidence for scale selection only; beta is never part of the applied transform.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::calib) struct AccelEstimate {
    pub scale: f64,
    pub beta_s2: f64,
    pub position_rms_m: f64,
    pub sample_count: usize,
    pub accel_rms_m_s2: f64,
    pub scale_se_hac: f64,
}

/// Acceleration vectors are already in mapped tracker coordinates; poses are raw.
/// The caller has removed pairs whose raw tracker window could not yield acceleration.
pub(in crate::calib) fn fixed_yaw_accel(
    samples: &[(SamplePair, Vec3)],
    axis: AxisMap,
    theta: f64,
    config: &FigureEightConfig,
) -> Result<AccelEstimate, CandidateError> {
    if samples.len() < 3
        || !theta.is_finite()
        || !config.valid_acceleration_settings()
        || !(config.lever_regularization.is_finite() && config.lever_regularization >= 0.0)
        || !samples
            .iter()
            .all(|(_, a)| [a.x, a.y, a.z].into_iter().all(f64::is_finite))
    {
        return Err(CandidateError::Unsolved);
    }
    let positions: Vec<_> = samples.iter().map(|(sample, _)| *sample).collect();
    let positions = map_samples(&positions, axis).ok_or(CandidateError::Unsolved)?;
    let n = positions.len() as f64;
    let tracker_mean = positions
        .iter()
        .fold(Vec3::ZERO, |sum, sample| sum + sample.tracker.position)
        * n.recip();
    let controller_mean = positions
        .iter()
        .fold(Vec3::ZERO, |sum, sample| sum + sample.controller.position)
        * n.recip();
    let inverse_yaw = Quat::yaw(theta).conjugate();
    // Keeping acceleration uncentered is intentional: the translation columns
    // absorb its mean, exactly as in the uncentered position equation.
    let rows_for = |sample: &SamplePair, acceleration: Vec3| {
        let p = sample.tracker.position - tracker_mean;
        let target = inverse_yaw.rotate(sample.controller.position - controller_mean);
        let position = [p.x, p.y, p.z];
        let target = [target.x, target.y, target.z];
        let acceleration = [acceleration.x, acceleration.y, acceleration.z];
        let rotations = sample.tracker.rotation.to_matrix().rows;
        std::array::from_fn::<_, 3, _>(|row| {
            let rotation = rotations[row];
            let coefficients: [f64; 8] = std::array::from_fn(|column| match column {
                0..=2 => f64::from(u8::from(column == row)),
                3..=5 => rotation[column - 3],
                SCALE => position[row],
                _ => acceleration[row],
            });
            (coefficients, target[row])
        })
    };
    let mut equations = NormalEquations::<8>::new();
    for (sample, (_, acceleration)) in positions.iter().zip(samples) {
        for (row, target) in rows_for(sample, *acceleration) {
            equations.add_row(row, target);
        }
    }
    let ridge = config.lever_regularization.sqrt();
    for column in LEVER {
        let mut row = [0.0; 8];
        row[column] = ridge;
        equations.add_row(row, 0.0);
    }
    let solved = equations
        .solve(config.min_pivot_ratio)
        .ok_or(CandidateError::Unsolved)?;
    let scale = solved[SCALE];
    if scale <= 0.0 {
        return Err(CandidateError::NonPositiveScale);
    }
    let mut scale_basis = [0.0; 8];
    scale_basis[SCALE] = 1.0;
    let scale_column = equations
        .solve_with_rhs(scale_basis, config.min_pivot_ratio)
        .ok_or(CandidateError::Unsolved)?;
    let mut squared_error = 0.0;
    let mut squared_acceleration = 0.0;
    let mut influences = Vec::with_capacity(positions.len());
    for (sample, (_, acceleration)) in positions.iter().zip(samples) {
        let mut influence = 0.0;
        for (row, target) in rows_for(sample, *acceleration) {
            let residual = target - dot(row, solved);
            squared_error += residual * residual;
            influence += dot(row, scale_column) * residual;
        }
        squared_acceleration += acceleration.dot(*acceleration);
        influences.push((sample.controller_at, influence));
    }
    let position_rms_m = (squared_error / n).sqrt();
    let accel_rms_m_s2 = (squared_acceleration / n).sqrt();
    let scale_se_hac =
        hac_error(&mut influences, config.scale_hac_lag).ok_or(CandidateError::Unsolved)?;
    if ![
        scale,
        solved[BETA],
        position_rms_m,
        accel_rms_m_s2,
        scale_se_hac,
    ]
    .into_iter()
    .all(f64::is_finite)
    {
        return Err(CandidateError::Unsolved);
    }
    Ok(AccelEstimate {
        scale,
        beta_s2: solved[BETA],
        position_rms_m,
        sample_count: positions.len(),
        accel_rms_m_s2,
        scale_se_hac,
    })
}

#[cfg(test)]
mod tests;
