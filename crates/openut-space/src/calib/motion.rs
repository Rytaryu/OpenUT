//! Replay-only diagnostics for velocity-dependent position errors.

use std::time::Duration;

use crate::linalg::NormalEquations;
use crate::{AxisMap, Calibration, Mat3, Quat, Vec3};

use super::legacy_solve::map_samples;
use super::{FigureEightConfig, SamplePair, ScaleMode, TimedSample, solve};

#[derive(Clone, Debug, PartialEq)]
pub struct MotionFit {
    pub calibration: Calibration,
    pub position_rms_m: f64,
    pub sample_count: usize,
    /// Joint-fit matrix in raw SteamVR output coordinates, in seconds.
    pub velocity_matrix_s: Option<Mat3>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MotionComparison {
    pub counted_seconds: f64,
    pub admitted_sample_count: usize,
    pub velocity_sample_count: usize,
    pub without_velocity: Option<MotionFit>,
    pub with_velocity: Option<MotionFit>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MotionDiagnostics {
    /// Rows: SteamVR residual xyz; columns: controller velocity xyz. Unit: seconds.
    pub residual_velocity_matrix_s: Option<Mat3>,
    /// Pooled held-out explained fraction; negative values are retained.
    pub held_out_r_squared: Option<f64>,
    pub controller_rms_velocity_m_s: Option<Vec3>,
    pub full: MotionComparison,
    pub first_four_seconds: MotionComparison,
    pub first_six_seconds: MotionComparison,
}

#[derive(Clone, Copy)]
struct MovingSample {
    pair: SamplePair,
    velocity: Vec3,
}

pub(super) fn analyze(
    samples: &[(SamplePair, Duration)],
    controllers: &[TimedSample],
    axis: AxisMap,
    config: &FigureEightConfig,
) -> MotionDiagnostics {
    let positions: Vec<_> = samples.iter().map(|(pair, _)| *pair).collect();
    // Raw neighbors may extend beyond the admitted interval or a short prefix.
    // Compute velocity once; every comparison selects from this same cache.
    let moving = velocities(&positions, controllers, config);
    let positions: Vec<_> = moving.iter().map(|sample| sample.pair).collect();
    let baseline = solve::solve(&positions, axis, ScaleMode::Estimated, config).ok();
    let residuals = baseline.and_then(|fit| {
        let mapped = map_samples(
            &moving.iter().map(|sample| sample.pair).collect::<Vec<_>>(),
            axis,
        )?;
        let yaw = Quat::yaw(fit.calibration.yaw_rad);
        Some(
            mapped
                .iter()
                .zip(&moving)
                .map(|(pair, moving)| {
                    let predicted = yaw.rotate(
                        pair.tracker.position + pair.tracker.rotation.rotate(fit.lever_arm_m),
                    ) * fit.calibration.scale
                        + fit.calibration.translation;
                    (moving.velocity, pair.controller.position - predicted)
                })
                .collect::<Vec<_>>(),
        )
    });
    let residual_velocity_matrix_s = residuals
        .as_deref()
        .and_then(|rows| regress(rows, config.min_pivot_ratio));
    let held_out_r_squared = residuals
        .as_deref()
        .and_then(|rows| held_out(rows, config.min_pivot_ratio));
    let controller_rms_velocity_m_s = (!moving.is_empty())
        .then(|| {
            let mean = moving.iter().fold(Vec3::ZERO, |sum, sample| {
                sum + Vec3::new(
                    sample.velocity.x.powi(2),
                    sample.velocity.y.powi(2),
                    sample.velocity.z.powi(2),
                )
            }) * (moving.len() as f64).recip();
            Vec3::new(mean.x.sqrt(), mean.y.sqrt(), mean.z.sqrt())
        })
        .filter(|value| finite(*value));
    MotionDiagnostics {
        residual_velocity_matrix_s,
        held_out_r_squared,
        controller_rms_velocity_m_s,
        full: comparison(samples, &moving, None, axis, config),
        first_four_seconds: comparison(
            samples,
            &moving,
            Some(Duration::from_secs(4)),
            axis,
            config,
        ),
        first_six_seconds: comparison(samples, &moving, Some(Duration::from_secs(6)), axis, config),
    }
}

fn comparison(
    samples: &[(SamplePair, Duration)],
    moving: &[MovingSample],
    limit: Option<Duration>,
    axis: AxisMap,
    config: &FigureEightConfig,
) -> MotionComparison {
    let mut counted = Duration::ZERO;
    let mut positions = Vec::new();
    for &(pair, interval) in samples {
        let next = counted.saturating_add(interval);
        if limit.is_some_and(|limit| next > limit) {
            break;
        }
        counted = next;
        positions.push(pair);
    }
    let mut comparison = MotionComparison {
        counted_seconds: counted.as_secs_f64(),
        admitted_sample_count: positions.len(),
        ..MotionComparison::default()
    };
    let moving: Vec<_> = moving
        .iter()
        .copied()
        .filter(|sample| {
            positions
                .last()
                .is_some_and(|last| sample.pair.controller_at <= last.controller_at)
        })
        .collect();
    let positions: Vec<_> = moving.iter().map(|sample| sample.pair).collect();
    comparison.velocity_sample_count = moving.len();
    comparison.without_velocity = solve::solve(&positions, axis, ScaleMode::Estimated, config)
        .ok()
        .map(|fit| MotionFit {
            calibration: fit.calibration,
            position_rms_m: fit.position_rms_m,
            sample_count: positions.len(),
            velocity_matrix_s: None,
        });
    comparison.with_velocity = augmented_fit(&moving, axis, config);
    comparison
}

fn velocities(
    samples: &[SamplePair],
    controllers: &[TimedSample],
    config: &FigureEightConfig,
) -> Vec<MovingSample> {
    samples
        .iter()
        .filter_map(|&pair| {
            let center = controllers.partition_point(|sample| sample.at < pair.controller_at);
            if controllers.get(center)?.at != pair.controller_at {
                return None;
            }
            let start = center.checked_sub(3)?;
            let window = controllers.get(start..center.checked_add(4)?)?;
            let velocity =
                quadratic_velocity(window, config.max_sample_gap, config.min_pivot_ratio)?;
            Some(MovingSample { pair, velocity })
        })
        .collect()
}

fn quadratic_velocity(samples: &[TimedSample], max_gap: Duration, pivots: f64) -> Option<Vec3> {
    if samples.len() != 7
        || samples
            .windows(2)
            .any(|pair| pair[1].at <= pair[0].at || pair[1].at - pair[0].at > max_gap)
    {
        return None;
    }
    let center = samples[3].at;
    let times: Vec<_> = samples
        .iter()
        .map(|sample| {
            if sample.at >= center {
                (sample.at - center).as_secs_f64()
            } else {
                -(center - sample.at).as_secs_f64()
            }
        })
        .collect();
    let width = times
        .iter()
        .map(|value| value.abs())
        .fold(0.0_f64, f64::max);
    if !(width.is_finite() && width > 0.0) {
        return None;
    }
    let mut equations = [NormalEquations::<3>::new(); 3];
    for (sample, time) in samples.iter().zip(times) {
        let position = sample.pose.position;
        if !finite(position) {
            return None;
        }
        let time = time / width;
        for (equation, target) in equations
            .iter_mut()
            .zip([position.x, position.y, position.z])
        {
            equation.add_row([1.0, time, time * time], target);
        }
    }
    let velocity = Vec3::new(
        equations[0].solve(pivots)?[1],
        equations[1].solve(pivots)?[1],
        equations[2].solve(pivots)?[1],
    ) * width.recip();
    finite(velocity).then_some(velocity)
}

fn regress(rows: &[(Vec3, Vec3)], pivots: f64) -> Option<Mat3> {
    let mut equations = [NormalEquations::<3>::new(); 3];
    for &(velocity, residual) in rows {
        if !finite(velocity) || !finite(residual) {
            return None;
        }
        let row = [velocity.x, velocity.y, velocity.z];
        for (equation, target) in equations
            .iter_mut()
            .zip([residual.x, residual.y, residual.z])
        {
            equation.add_row(row, target);
        }
    }
    Some(Mat3::new([
        equations[0].solve(pivots)?,
        equations[1].solve(pivots)?,
        equations[2].solve(pivots)?,
    ]))
}

fn held_out(rows: &[(Vec3, Vec3)], pivots: f64) -> Option<f64> {
    if rows.len() < 6 {
        return None;
    }
    let total = rows
        .iter()
        .map(|(_, residual)| residual.dot(*residual))
        .sum::<f64>();
    if !(total.is_finite() && total > 0.0) {
        return None;
    }
    let size = rows.len() / 6;
    let mut predicted_error = 0.0;
    for block in 0..6 {
        let start = block * size;
        let end = if block == 5 { rows.len() } else { start + size };
        let training: Vec<_> = rows
            .iter()
            .enumerate()
            .filter(|(index, _)| !(start..end).contains(index))
            .map(|(_, row)| *row)
            .collect();
        let matrix = regress(&training, pivots)?;
        for &(velocity, residual) in &rows[start..end] {
            let error = residual - matrix * velocity;
            predicted_error += error.dot(error);
        }
    }
    let explained = 1.0 - predicted_error / total;
    explained.is_finite().then_some(explained)
}

// The extra nine coefficients map raw controller velocity to each equation's
// output axis. Working in Ry(-theta) coordinates keeps the predictor fixed, so
// the same one-dimensional yaw search used by the ordinary fit can be reused.
fn augmented_fit(
    samples: &[MovingSample],
    axis: AxisMap,
    config: &FigureEightConfig,
) -> Option<MotionFit> {
    if samples.len() < 6 {
        return None;
    }
    let mapped = map_samples(
        &samples.iter().map(|sample| sample.pair).collect::<Vec<_>>(),
        axis,
    )?;
    let n = samples.len() as f64;
    let tracker_mean = mapped
        .iter()
        .fold(Vec3::ZERO, |sum, sample| sum + sample.tracker.position)
        * n.recip();
    let controller_mean = mapped
        .iter()
        .fold(Vec3::ZERO, |sum, sample| sum + sample.controller.position)
        * n.recip();
    let mut rows = Vec::with_capacity(samples.len() * 3);
    for (sample, moving) in mapped.iter().zip(samples) {
        let p = sample.tracker.position - tracker_mean;
        let c = sample.controller.position - controller_mean;
        let positions = [p.x, p.y, p.z];
        let targets = [[0.0, c.x, -c.z], [c.y, 0.0, 0.0], [0.0, c.z, c.x]];
        for (axis, rotation) in sample
            .tracker
            .rotation
            .to_matrix()
            .rows
            .into_iter()
            .enumerate()
        {
            let mut row = [0.0; 16];
            row[axis] = 1.0;
            row[3..6].copy_from_slice(&rotation);
            row[6] = positions[axis];
            row[7 + axis * 3..10 + axis * 3].copy_from_slice(&[
                moving.velocity.x,
                moving.velocity.y,
                moving.velocity.z,
            ]);
            rows.push((row, targets[axis]));
        }
    }
    let mut equations = [NormalEquations::<16>::new(); 3];
    for &(row, targets) in &rows {
        for (equation, target) in equations.iter_mut().zip(targets) {
            equation.add_row(row, target);
        }
    }
    let ridge = config.lever_regularization.sqrt();
    for axis in 3..6 {
        let mut row = [0.0; 16];
        row[axis] = ridge;
        for equation in &mut equations {
            equation.add_row(row, 0.0);
        }
    }
    let coefficients = [
        equations[0].solve(config.min_pivot_ratio)?,
        equations[1].solve(config.min_pivot_ratio)?,
        equations[2].solve(config.min_pivot_ratio)?,
    ];
    let mut residuals = [[0.0; 3]; 3];
    for &(row, targets) in &rows {
        add_outer(
            &mut residuals,
            std::array::from_fn(|part| targets[part] - dot(row, coefficients[part])),
        );
    }
    for axis in 3..6 {
        add_outer(&mut residuals, coefficients.map(|part| ridge * part[axis]));
    }
    let solution = |theta: f64| {
        let (sin, cos) = theta.sin_cos();
        std::array::from_fn::<_, 16, _>(|index| {
            coefficients[0][index] + cos * coefficients[1][index] + sin * coefficients[2][index]
        })
    };
    let theta = solve::best_angle(|theta| {
        let scale = solution(theta)[6];
        if !(scale.is_finite() && scale > 0.0) {
            return f64::INFINITY;
        }
        let (sin, cos) = theta.sin_cos();
        let basis = [1.0, cos, sin];
        dot(basis, residuals.map(|row| dot(row, basis)))
    })?;
    let solved = solution(theta);
    let scale = solved[6];
    let translation = controller_mean
        + Quat::yaw(theta)
            .rotate(Vec3::new(solved[0], solved[1], solved[2]) - tracker_mean * scale);
    let (sin, cos) = theta.sin_cos();
    let squared_error = rows
        .iter()
        .map(|&(row, targets)| {
            (targets[0] + cos * targets[1] + sin * targets[2] - dot(row, solved)).powi(2)
        })
        .sum::<f64>();
    let rms = (squared_error / n).sqrt();
    let local_velocity = Mat3::new(std::array::from_fn(|row| {
        std::array::from_fn(|column| solved[7 + row * 3 + column])
    }));
    let velocity_matrix = Quat::yaw(theta).to_matrix() * local_velocity;
    if !finite(translation)
        || !rms.is_finite()
        || !velocity_matrix
            .rows
            .iter()
            .flatten()
            .all(|value| value.is_finite())
    {
        return None;
    }
    Some(MotionFit {
        calibration: Calibration::new(theta, translation, scale),
        position_rms_m: rms,
        sample_count: samples.len(),
        velocity_matrix_s: Some(velocity_matrix),
    })
}

fn dot<const N: usize>(a: [f64; N], b: [f64; N]) -> f64 {
    a.into_iter().zip(b).map(|(a, b)| a * b).sum()
}
fn add_outer(matrix: &mut [[f64; 3]; 3], values: [f64; 3]) {
    for (row, a) in matrix.iter_mut().zip(values) {
        for (entry, b) in row.iter_mut().zip(values) {
            *entry += a * b;
        }
    }
}
fn finite(value: Vec3) -> bool {
    [value.x, value.y, value.z].into_iter().all(f64::is_finite)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Pose;

    #[test]
    fn quadratic_velocity_is_exact_for_seven_irregular_times_and_rejects_gaps() {
        let times = [-0.09, -0.062, -0.021, 0.0, 0.029, 0.067, 0.105];
        let mut samples: Vec<_> = times
            .into_iter()
            .map(|t| {
                let controller = Pose {
                    position: Vec3::new(
                        1.0 + 2.0 * t + 3.0 * t * t,
                        -2.0 + 4.0 * t - 5.0 * t * t,
                        0.5 - 3.0 * t + 2.0 * t * t,
                    ),
                    rotation: Quat::IDENTITY,
                };
                TimedSample {
                    at: Duration::from_secs_f64(10.0 + t),
                    pose: controller,
                }
            })
            .collect();
        let velocity = quadratic_velocity(&samples, Duration::from_millis(50), 1e-6).unwrap();
        assert!((velocity - Vec3::new(2.0, 4.0, -3.0)).norm() < 1e-10);
        assert!(quadratic_velocity(&samples, Duration::from_millis(30), 1e-6).is_none());
        samples[4].pose.position.x = f64::NAN;
        assert!(quadratic_velocity(&samples, Duration::from_millis(50), 1e-6).is_none());
    }

    #[test]
    fn continuous_neighbors_are_cached_before_strict_counted_prefix_selection() {
        let raw: Vec<_> = (0..363)
            .map(|index| {
                let time = f64::from(index) * 0.02;
                TimedSample {
                    at: Duration::from_millis(index as u64 * 20),
                    pose: Pose {
                        position: Vec3::new(time, time * time, 0.3 * time * time + 0.2 * time),
                        rotation: Quat::IDENTITY,
                    },
                }
            })
            .collect();
        let admitted: Vec<_> = raw[60..360]
            .iter()
            .map(|sample| {
                (
                    SamplePair {
                        controller_at: sample.at,
                        tracker: sample.pose,
                        controller: sample.pose,
                    },
                    Duration::from_millis(20),
                )
            })
            .collect();
        let config = FigureEightConfig::default();
        let pairs: Vec<_> = admitted.iter().map(|(pair, _)| *pair).collect();
        let moving = velocities(&pairs, &raw, &config);
        assert_eq!(moving.len(), admitted.len());
        let prefix = comparison(
            &admitted,
            &moving,
            Some(Duration::from_secs(4)),
            AxisMap::IDENTITY,
            &config,
        );
        assert_eq!(prefix.admitted_sample_count, 200);
        assert_eq!(prefix.counted_seconds, 4.0);
        assert_eq!(prefix.velocity_sample_count, 200);
        // The last admitted center has three later raw neighbors, even though
        // none of those later samples belongs to this counted prefix.
        let boundary = &moving[199];
        assert_eq!(boundary.pair.controller_at, raw[259].at);
        assert!((boundary.velocity.y - 2.0 * 5.18).abs() < 1e-10);
        assert_eq!(velocities(&pairs[..200], &raw[..260], &config).len(), 197);
        let irregular_count: Vec<_> = admitted
            .iter()
            .map(|(pair, _)| (*pair, Duration::from_millis(31)))
            .collect();
        let prefix = comparison(
            &irregular_count,
            &moving,
            Some(Duration::from_secs(4)),
            AxisMap::IDENTITY,
            &config,
        );
        assert_eq!(prefix.admitted_sample_count, 129);
        assert!((prefix.counted_seconds - 3.999).abs() < 1e-12);
    }

    #[test]
    fn augmented_matrix_is_returned_in_raw_world_coordinates_at_nonzero_yaw() {
        let yaw = Quat::yaw(0.63);
        let matrix = Mat3::new([
            [0.01, -0.02, 0.03],
            [-0.04, 0.02, -0.03],
            [0.02, 0.01, -0.01],
        ]);
        let translation = Vec3::new(-0.3, 0.2, 0.4);
        let samples: Vec<_> = (0..150)
            .map(|index| {
                let time = f64::from(index) * 0.071;
                let rotation =
                    Quat::new((0.2 * time.sin()).cos(), (0.2 * time.sin()).sin(), 0.0, 0.0)
                        * Quat::new(
                            (0.17 * (1.3 * time).cos()).cos(),
                            0.0,
                            0.0,
                            (0.17 * (1.3 * time).cos()).sin(),
                        );
                let tracker = Pose {
                    position: Vec3::new((1.1 * time).sin(), (2.2 * time).sin(), (0.7 * time).cos()),
                    rotation,
                };
                let velocity =
                    Vec3::new((1.7 * time).cos(), (0.9 * time).sin(), (2.8 * time).cos());
                MovingSample {
                    pair: SamplePair {
                        controller_at: Duration::from_millis(index as u64),
                        tracker,
                        controller: Pose {
                            position: yaw.rotate(
                                tracker.position * 0.96
                                    + rotation.rotate(Vec3::new(0.02, -0.01, 0.03)),
                            ) + translation
                                + matrix * velocity,
                            rotation: yaw * rotation,
                        },
                    },
                    velocity,
                }
            })
            .collect();
        let config = FigureEightConfig {
            lever_regularization: 0.0,
            min_pivot_ratio: 1e-9,
            ..FigureEightConfig::default()
        };
        let fit = augmented_fit(&samples, AxisMap::IDENTITY, &config).unwrap();
        assert!((fit.calibration.scale - 0.96).abs() < 1e-7);
        assert!((fit.calibration.yaw_rad - 0.63).abs() < 1e-7);
        for (actual, expected) in fit
            .velocity_matrix_s
            .unwrap()
            .rows
            .into_iter()
            .flatten()
            .zip(matrix.rows.into_iter().flatten())
        {
            assert!((actual - expected).abs() < 1e-7, "{actual} != {expected}");
        }
    }

    #[test]
    fn regression_keeps_row_output_and_column_velocity_axes() {
        let expected = Mat3::new([
            [0.01, -0.02, 0.03],
            [-0.04, 0.05, -0.06],
            [0.07, -0.08, 0.09],
        ]);
        let rows: Vec<_> = [
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
        ]
        .into_iter()
        .flat_map(|velocity| [velocity, velocity * -1.0])
        .map(|velocity| (velocity, expected * velocity))
        .collect();
        let matrix = regress(&rows, 1e-6).unwrap();
        for (actual, expected) in matrix
            .rows
            .into_iter()
            .flatten()
            .zip(expected.rows.into_iter().flatten())
        {
            assert!((actual - expected).abs() < 1e-15);
        }
        assert!(regress(&[(Vec3::ZERO, Vec3::ZERO); 6], 1e-6).is_none());
    }

    #[test]
    fn six_contiguous_held_out_blocks_reveal_in_sample_overfit() {
        let mut rows = Vec::new();
        for block in 0..6 {
            for axis in [
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(0.0, 1.0, 0.0),
                Vec3::new(0.0, 0.0, 1.0),
            ] {
                for sign in [-1.0, 1.0] {
                    let velocity = axis * sign * if block == 5 { 10.0 } else { 1.0 };
                    let residual = velocity * if block == 5 { 0.001 } else { 0.0 };
                    rows.push((velocity, residual));
                }
            }
        }
        let matrix = regress(&rows, 1e-6).unwrap();
        assert!((matrix.rows[0][0] - 20.0 / 21.0 * 0.001).abs() < 1e-15);
        let explained = held_out(&rows, 1e-6).unwrap();
        assert!((explained - (-125.0 / 2704.0)).abs() < 1e-12, "{explained}");
        assert!(explained < 0.0);
        assert!(held_out(&[(Vec3::ZERO, Vec3::ZERO); 6], 1e-6).is_none());
    }
}
