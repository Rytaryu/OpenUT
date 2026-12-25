//! Diagnostic-only separation of the tracker map's up direction and grip rotation.

use crate::{AxisMap, Mat3, Pose, Quat, Vec3};

use super::count::symmetric_eigen;
use super::legacy_solve::{map_samples, orientation_spread};
use super::{FigureEightConfig, SamplePair, ScaleMode, solve};

pub(super) struct TiltDiagnostics {
    pub tilt_deg: f64,
    pub tilt_up_x: f64,
    pub tilt_up_z: f64,
    pub tilt_orientation_spread_rad: f64,
    pub scale_tilt_removed: Option<f64>,
}

/// Offsets and the final yaw are already selected. Neither these samples nor
/// the accepted fit are changed by the extra unconstrained diagnostic refit.
pub(super) fn estimate(
    positions: &[SamplePair],
    orientations: &[SamplePair],
    axis: AxisMap,
    theta: f64,
    config: &FigureEightConfig,
) -> Option<TiltDiagnostics> {
    if positions.len() < 3 || orientations.len() < 3 || !theta.is_finite() {
        return None;
    }
    let mapped = map_samples(orientations, axis)?;
    let yaw = Quat::yaw(theta);
    let yaw_matrix = yaw.to_matrix();
    let pairs: Vec<_> = mapped
        .iter()
        .map(|sample| {
            (
                yaw_matrix * sample.tracker.rotation.to_matrix(),
                sample.controller.rotation.to_matrix(),
            )
        })
        .collect();
    let world = alternating_rotations(&pairs)?;
    let undo = Quat::from_matrix(world.transpose())?;
    let corrected_mapped = remove_world(&mapped, undo);
    let spread = orientation_spread(&corrected_mapped, yaw)?;
    let up = world * Vec3::new(0.0, 1.0, 0.0);
    let tilt_deg = up.x.hypot(up.z).atan2(up.y).to_degrees();
    if ![tilt_deg, up.x, up.z, spread]
        .into_iter()
        .all(f64::is_finite)
    {
        return None;
    }
    let corrected_positions = remove_world(positions, undo);
    let corrected_orientations = remove_world(orientations, undo);
    let scale_tilt_removed = solve::refine(
        &corrected_positions,
        &corrected_orientations,
        axis,
        ScaleMode::Estimated,
        config,
    )
    .ok()
    .map(|candidate| candidate.calibration.scale)
    .filter(|scale| scale.is_finite());
    Some(TiltDiagnostics {
        tilt_deg,
        tilt_up_x: up.x,
        tilt_up_z: up.z,
        tilt_orientation_spread_rad: spread,
        scale_tilt_removed,
    })
}

fn remove_world(samples: &[SamplePair], undo: Quat) -> Vec<SamplePair> {
    samples
        .iter()
        .map(|sample| SamplePair {
            controller: Pose {
                position: undo.rotate(sample.controller.position),
                rotation: undo * sample.controller.rotation,
            },
            ..*sample
        })
        .collect()
}

fn alternating_rotations(pairs: &[(Mat3, Mat3)]) -> Option<Mat3> {
    let mut grip = proper_rotation(mean_terms(pairs, |tracker, controller| {
        tracker.transpose() * controller
    }))?;
    let mut world = Mat3::IDENTITY;
    for _ in 0..1_000 {
        let next_world = proper_rotation(mean_terms(pairs, |tracker, controller| {
            controller * (tracker * grip).transpose()
        }))?;
        let next_grip = proper_rotation(mean_terms(pairs, |tracker, controller| {
            (next_world * tracker).transpose() * controller
        }))?;
        let change = matrix_change(world, next_world).max(matrix_change(grip, next_grip));
        world = next_world;
        grip = next_grip;
        if change < 1e-12 {
            return Some(world);
        }
    }
    None
}

fn mean_terms(pairs: &[(Mat3, Mat3)], term: impl Fn(Mat3, Mat3) -> Mat3) -> Mat3 {
    let mut sum = Mat3::new([[0.0; 3]; 3]);
    let factor = (pairs.len() as f64).recip();
    for &(tracker, controller) in pairs {
        let matrix = term(tracker, controller);
        for (row, values) in sum.rows.iter_mut().zip(matrix.rows) {
            for (entry, value) in row.iter_mut().zip(values) {
                *entry += factor * value;
            }
        }
    }
    sum
}

fn matrix_change(a: Mat3, b: Mat3) -> f64 {
    a.rows
        .into_iter()
        .flatten()
        .zip(b.rows.into_iter().flatten())
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f64::max)
}

/// Orthogonal Procrustes via the singular vectors of the 3x3 mean matrix.
/// Flip only the least singular direction when its polar factor is a reflection.
pub(crate) fn proper_rotation(matrix: Mat3) -> Option<Mat3> {
    if !matrix.rows.iter().flatten().all(|value| value.is_finite()) {
        return None;
    }
    let (values, right) = symmetric_eigen((matrix.transpose() * matrix).rows);
    if !values.into_iter().all(f64::is_finite) {
        return None;
    }
    let singular = values.map(|value| value.max(0.0).sqrt());
    if !singular.into_iter().all(f64::is_finite) || singular[2] <= singular[0] * 1e-12 {
        return None;
    }
    let left = std::array::from_fn::<_, 3, _>(|index| {
        matrix
            * Vec3::new(right[index][0], right[index][1], right[index][2])
            * singular[index].recip()
    });
    let correction = if matrix.determinant() < 0.0 {
        -1.0
    } else {
        1.0
    };
    let rotation = Mat3::new(std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            (0..3)
                .map(|index| {
                    let component = [left[index].x, left[index].y, left[index].z][row];
                    let sign = if index == 2 { correction } else { 1.0 };
                    sign * component * right[index][column]
                })
                .sum()
        })
    }));
    // Remove floating-point orthogonality drift before the next alternating step.
    Some(Quat::from_matrix(rotation)?.to_matrix())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn procrustes_corrects_a_reflection_in_the_least_singular_direction() {
        let reflection = Mat3::new([[2.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -0.5]]);
        let rotation = proper_rotation(reflection).unwrap();
        assert!((rotation.determinant() - 1.0).abs() < 1e-12);
        assert!(matrix_change(rotation, Mat3::IDENTITY) < 1e-12);
    }

    #[test]
    fn procrustes_fails_closed_for_nonfinite_or_singular_matrices() {
        assert!(proper_rotation(Mat3::new([[f64::NAN; 3]; 3])).is_none());
        assert!(proper_rotation(Mat3::new([[0.0; 3]; 3])).is_none());
    }

    #[test]
    fn short_samples_and_nonfinite_orientations_have_no_tilt_diagnostics() {
        let sample = SamplePair {
            controller_at: std::time::Duration::ZERO,
            tracker: Pose {
                position: Vec3::ZERO,
                rotation: Quat::IDENTITY,
            },
            controller: Pose {
                position: Vec3::ZERO,
                rotation: Quat::IDENTITY,
            },
        };
        let config = FigureEightConfig::default();
        assert!(estimate(&[sample; 2], &[sample; 2], AxisMap::IDENTITY, 0.0, &config).is_none());
        let mut samples = [sample; 3];
        samples[1].controller.rotation.w = f64::NAN;
        assert!(estimate(&[sample; 3], &samples, AxisMap::IDENTITY, 0.0, &config).is_none());
    }
}
