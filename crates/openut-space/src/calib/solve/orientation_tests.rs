use super::*;

fn rotation(axis: Vec3, angle: f64) -> Quat {
    let (sin, cos) = (angle * 0.5).sin_cos();
    let axis = axis * (sin / axis.norm());
    Quat::new(cos, axis.x, axis.y, axis.z)
}

fn rigid_samples(noise_rad: f64) -> Vec<SamplePair> {
    let yaw = Quat::yaw(37.0_f64.to_radians());
    let local = rotation(Vec3::new(0.3, -0.5, 0.7), 0.73);
    let mut samples = Vec::new();
    for x in [-20.0_f64, -10.0, 0.0, 10.0, 20.0] {
        for z in [-20.0_f64, -10.0, 0.0, 10.0, 20.0] {
            let tracker = rotation(Vec3::new(1.0, 0.0, 0.0), x.to_radians())
                * rotation(Vec3::new(0.0, 0.0, 1.0), z.to_radians());
            let index = samples.len();
            let axis = match index % 3 {
                0 => Vec3::new(1.0, 0.0, 0.0),
                1 => Vec3::new(0.0, 1.0, 0.0),
                _ => Vec3::new(0.0, 0.0, 1.0),
            };
            let sign = if index % 2 == 0 { 1.0 } else { -1.0 };
            samples.push(SamplePair {
                controller_at: std::time::Duration::from_millis(index as u64),
                tracker: Pose {
                    position: Vec3::ZERO,
                    rotation: tracker,
                },
                controller: Pose {
                    position: Vec3::ZERO,
                    rotation: yaw * tracker * local * rotation(axis, sign * noise_rad),
                },
            });
        }
    }
    samples
}

// Construct Q independently and evaluate the original sum of matrix residuals.
// Eigenvectors are returned as rows, so each contributes u_i v_i^T.
fn proper_fit(matrix: Mat3) -> Mat3 {
    let (squared, vectors) = symmetric_eigen((matrix.transpose() * matrix).rows);
    assert!(squared[2] > 1e-12, "test fixture must be full rank");
    let sign = if matrix.determinant() < 0.0 {
        -1.0
    } else {
        1.0
    };
    let mut result = [[0.0; 3]; 3];
    for (index, (value, direction)) in squared.into_iter().zip(vectors).enumerate() {
        let right = Vec3::new(direction[0], direction[1], direction[2]);
        let left = matrix * right * value.sqrt().recip();
        let factor = if index == 2 { sign } else { 1.0 };
        for (row, component) in result.iter_mut().zip([left.x, left.y, left.z]) {
            for (entry, right) in row.iter_mut().zip(direction) {
                *entry += factor * component * right;
            }
        }
    }
    let result = Mat3::new(result);
    assert!((result.determinant() - 1.0).abs() < 1e-9, "{result:?}");
    let gram = result.transpose() * result;
    for (actual, expected) in gram
        .rows
        .into_iter()
        .flatten()
        .zip(Mat3::IDENTITY.rows.into_iter().flatten())
    {
        assert!((actual - expected).abs() < 1e-9, "{result:?}");
    }
    result
}

fn direct_cost(samples: &[SamplePair], theta: f64, local: Mat3) -> f64 {
    let yaw = Quat::yaw(theta).to_matrix();
    samples
        .iter()
        .map(|sample| {
            let predicted = yaw * sample.tracker.rotation.to_matrix() * local;
            let actual = sample.controller.rotation.to_matrix();
            predicted
                .rows
                .into_iter()
                .flatten()
                .zip(actual.rows.into_iter().flatten())
                .map(|(predicted, actual)| (predicted - actual).powi(2))
                .sum::<f64>()
        })
        .sum::<f64>()
        / (2.0 * samples.len() as f64)
}

#[test]
fn orientation_singular_values_match_direct_proper_rotation_residual() {
    let samples = rigid_samples(0.0);
    let fit = OrientationFit::prepare(&samples).unwrap();
    let theta = 37.0_f64.to_radians();
    assert!(fit.cost(theta) <= 1e-12);
    for degrees in [-90.0_f64, -37.0, 0.0, 37.0, 73.0, 179.0] {
        let theta = degrees.to_radians();
        let local = proper_fit(fit.matrix(theta));
        let direct = direct_cost(&samples, theta, local);
        assert!(
            (fit.cost(theta) - direct).abs() < 1e-9,
            "{degrees}: {} vs {direct}",
            fit.cost(theta)
        );
    }
}

#[test]
fn small_orientation_noise_matches_squared_angular_spread() {
    let samples = rigid_samples(0.5_f64.to_radians());
    let theta = 37.0_f64.to_radians();
    let fit = OrientationFit::prepare(&samples).unwrap();
    let spread = orientation_spread(&samples, Quat::yaw(theta)).unwrap();
    assert!(spread > 0.4_f64.to_radians());
    let ratio = fit.cost(theta) / spread.powi(2);
    assert!((0.9..=1.1).contains(&ratio), "{ratio}");
    let direct = direct_cost(&samples, theta, proper_fit(fit.matrix(theta)));
    assert!((fit.cost(theta) - direct).abs() < 1e-9);
}

fn next_rotation(state: &mut u64) -> Quat {
    let mut component = || {
        *state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        ((*state >> 32) as f64 / f64::from(u32::MAX)) * 2.0 - 1.0
    };
    Quat::new(component(), component(), component(), component())
        .normalized()
        .unwrap()
}

#[test]
fn negative_determinant_still_fits_a_proper_rotation() {
    let mut state = 17_u64;
    let mut checked = false;
    for _ in 0..128 {
        let samples: Vec<_> = (0..8)
            .map(|index| SamplePair {
                controller_at: std::time::Duration::from_millis(index),
                tracker: Pose {
                    position: Vec3::ZERO,
                    rotation: next_rotation(&mut state),
                },
                controller: Pose {
                    position: Vec3::ZERO,
                    rotation: next_rotation(&mut state),
                },
            })
            .collect();
        let fit = OrientationFit::prepare(&samples).unwrap();
        let theta = -0.43;
        let matrix = fit.matrix(theta);
        let eigenvalues = symmetric_eigen((matrix.transpose() * matrix).rows).0;
        if matrix.determinant() >= -1e-5 || eigenvalues[2] <= 1e-6 {
            continue;
        }
        let local = proper_fit(matrix);
        let cost = fit.cost(theta);
        assert!((0.0..=3.0).contains(&cost), "{cost}");
        assert!((cost - direct_cost(&samples, theta, local)).abs() < 1e-9);
        // Omitting the determinant correction would fit a reflection instead.
        let singular = eigenvalues.map(f64::sqrt);
        let reflection_cost = 3.0 - singular.into_iter().sum::<f64>();
        assert!(cost > reflection_cost + 1e-3);
        checked = true;
        break;
    }
    assert!(checked, "deterministic fixture did not exercise det(G) < 0");
}
