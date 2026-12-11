//! Acceleration from a local polynomial fitted to the original tracker positions.

use std::time::Duration;

use crate::linalg::NormalEquations;
use crate::{AxisMap, Vec3};

use super::{FigureEightConfig, TimedSample};

/// Uses only raw positions observed by `sample_limit`, without interpolating them.
pub(super) fn at(
    samples: &[TimedSample],
    sample_limit: Duration,
    axis: AxisMap,
    center: Duration,
    config: &FigureEightConfig,
) -> Option<Vec3> {
    if !config.valid_acceleration_settings() {
        return None;
    }
    let half = Duration::from_millis(u64::from(config.accel_half_window_ms));
    let side = Duration::from_micros(u64::from(config.accel_half_window_ms) * 600);
    let left = center.checked_sub(side)?;
    let right = center.checked_add(side)?;
    let window: Vec<_> = samples
        .iter()
        .filter(|sample| sample.at <= sample_limit && sample.at.abs_diff(center) <= half)
        .collect();
    if window.len() < config.accel_poly_order + 3
        || window.first()?.at > left
        || window.last()?.at < right
        || window
            .windows(2)
            .any(|pair| pair[0].at >= pair[1].at || pair[1].at - pair[0].at > config.max_sample_gap)
    {
        return None;
    }
    match config.accel_poly_order {
        2 => fit::<3>(&window, axis, center, half, config.min_pivot_ratio),
        3 => fit::<4>(&window, axis, center, half, config.min_pivot_ratio),
        _ => None,
    }
}

fn fit<const N: usize>(
    samples: &[&TimedSample],
    axis: AxisMap,
    center: Duration,
    half: Duration,
    min_pivot_ratio: f64,
) -> Option<Vec3> {
    let mut equations = [NormalEquations::<N>::new(); 3];
    let half_s = half.as_secs_f64();
    // Removing a common position improves conditioning without changing c2.
    let origin = axis.apply_position(samples.first()?.pose.position);
    for sample in samples {
        let dt = if sample.at >= center {
            (sample.at - center).as_secs_f64()
        } else {
            -(center - sample.at).as_secs_f64()
        };
        let u = dt / half_s;
        let row = std::array::from_fn(|power| u.powi(power as i32));
        let p = axis.apply_position(sample.pose.position) - origin;
        if ![p.x, p.y, p.z].into_iter().all(f64::is_finite) {
            return None;
        }
        for (equation, target) in equations.iter_mut().zip([p.x, p.y, p.z]) {
            equation.add_row(row, target);
        }
    }
    let [x, y, z] =
        equations.map(|equation| equation.solve(min_pivot_ratio).map(|solution| solution[2]));
    let factor = 2.0 / half_s.powi(2);
    let acceleration = Vec3::new(x?, y?, z?) * factor;
    [acceleration.x, acceleration.y, acceleration.z]
        .into_iter()
        .all(f64::is_finite)
        .then_some(acceleration)
}

#[cfg(test)]
mod tests;
