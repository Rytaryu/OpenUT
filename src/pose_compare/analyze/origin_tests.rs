//! Deterministic synthetic acceptance cases, independent of devices or files.
use super::*;
use crate::pose_compare::analyze::{rotation_angle, similarity_fit};

const A: Vec3 = Vec3::new(0.30, 0.12, -0.08);
const D: Vec3 = Vec3::new(-0.017, -0.010, -0.0155);

fn axis(axis: usize, radians: f64) -> Quat {
    let (s, c) = (radians * 0.5).sin_cos();
    match axis {
        0 => Quat::new(c, s, 0.0, 0.0),
        1 => Quat::new(c, 0.0, s, 0.0),
        _ => Quat::new(c, 0.0, 0.0, s),
    }
}

fn orientation(t: f64) -> Quat {
    axis(2, 0.2 * (0.91 * t).cos())
        * axis(1, 0.7 * (0.73 * t + 0.4).sin())
        * axis(0, 0.7 * (1.3 * t).sin())
}

fn center(t: f64) -> Vec3 {
    Vec3::new(
        0.3 * (0.37 * t).sin(),
        0.15 * (0.53 * t + 1.0).sin(),
        0.3 * (0.29 * t).cos(),
    )
}

struct Noise(u64);
impl Noise {
    fn normal(&mut self) -> f64 {
        let mut sum = 0.0;
        // Twelve independent uniforms give a deterministic unit-variance
        // Gaussian approximation without an external random dependency.
        for _ in 0..12 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            sum += (self.0 >> 11) as f64 / ((1_u64 << 53) as f64);
        }
        (sum - 6.0) * 0.0005
    }
}

fn synthetic(
    offset: Vec3,
    noise: bool,
    fixed_center: bool,
    single_axis: bool,
    model: bool,
) -> Vec<(Vec3, Vec3, Quat)> {
    let r = if model {
        Quat::yaw((-0.9_f64).to_radians())
    } else {
        Quat::IDENTITY
    };
    let scale = if model { 1.004 } else { 1.0 };
    let body = if model {
        axis(0, std::f64::consts::PI)
    } else {
        Quat::IDENTITY
    };
    let mut rng = Noise(0x46b0_2000_0000_0001);
    (0..20_000)
        .map(|ms| {
            let t = ms as f64 / 1_000.0;
            let q = if single_axis {
                axis(1, 0.7 * (1.3 * t).sin())
            } else {
                orientation(t)
            };
            let x = q.rotate(A) + if fixed_center { Vec3::ZERO } else { center(t) };
            let qh = r * q * body;
            let mut y = r.rotate(x) * scale + Vec3::new(0.3, 0.0, -0.2) + qh.rotate(offset);
            if noise {
                y = y + Vec3::new(rng.normal(), rng.normal(), rng.normal());
            }
            (x, y, qh)
        })
        .collect()
}

fn information(points: &[(Vec3, Vec3, Quat)], rotation: Quat, scale: f64, offset: Vec3) -> Moments {
    let n = points.len() as f64;
    let mx = points.iter().fold(Vec3::ZERO, |sum, p| sum + p.0) * n.recip();
    let my = points.iter().fold(Vec3::ZERO, |sum, p| sum + p.1) * n.recip();
    let mean_q: Matrix = std::array::from_fn(|i| {
        std::array::from_fn(|j| {
            points
                .iter()
                .map(|p| p.2.to_matrix().rows[i][j])
                .sum::<f64>()
                / n
        })
    });
    let centered: Vec<_> = points
        .iter()
        .map(|&(x, y, q)| Centered {
            x: x - mx,
            y: y - my,
            q: std::array::from_fn(|i| {
                std::array::from_fn(|j| q.to_matrix().rows[i][j] - mean_q[i][j])
            }),
        })
        .collect();
    moments(&centered, rotation, scale, offset).unwrap()
}

#[test]
fn noisy_twenty_second_body_offset_and_similarity_are_recovered_with_monotonic_convergence() {
    let points = synthetic(D, true, false, false, true);
    let initial = similarity_fit(&points).unwrap();
    let fitted = fit(&points, &initial, 20).unwrap();
    assert!((fitted.offset - D).norm() < 0.001, "{:?}", fitted.offset);
    assert!(
        rotation_angle(fitted.rotation, Quat::yaw((-0.9_f64).to_radians()))
            .unwrap()
            .to_degrees()
            < 0.1
    );
    assert!((fitted.scale - 1.004).abs() < 0.001);
    assert!(fitted.residual <= 0.0015, "{}", fitted.residual);
    assert!(fitted.error.is_finite() && fitted.error > 0.0);
    let info = information(&points, fitted.rotation, fitted.scale, fitted.offset);
    assert!(info.lambda_s >= 0.02 && info.lambda_s <= info.lambda_g + 1e-12);
    assert!((fitted.error - fitted.residual / info.lambda_s.sqrt()).abs() < 1e-12);
    assert!(fitted.iterations <= 10, "{}", fitted.iterations);
    assert!(fitted.squares.windows(2).all(|pair| pair[1] <= pair[0]));
    assert_eq!(fitted.squares.len(), fitted.iterations + 1);
    assert_eq!(
        fit(&points, &initial, 1).err(),
        Some(OriginFailure::Nonconvergent)
    );
}

#[test]
fn zero_offset_remains_compatible_with_the_previous_similarity_fit() {
    let points = synthetic(Vec3::ZERO, true, false, false, true);
    let initial = similarity_fit(&points).unwrap();
    let fitted = fit(&points, &initial, 20).unwrap();
    assert!(fitted.offset.norm() < 0.001);
    assert!(
        rotation_angle(fitted.rotation, initial.rotation)
            .unwrap()
            .to_degrees()
            < 0.05
    );
    assert!((fitted.scale - initial.scale).abs() < 0.001);
    let rms_difference = (points
        .iter()
        .map(|&(x, _, q)| {
            let correction = fitted.rotation.rotate(x) * fitted.scale
                + fitted.translation
                + q.rotate(fitted.offset)
                - initial.apply(x);
            correction.dot(correction)
        })
        .sum::<f64>()
        / points.len() as f64)
        .sqrt();
    assert!(rms_difference < 0.0005, "{rms_difference}");
}

#[test]
fn one_axis_orientation_and_one_direction_translation_have_distinct_failures() {
    let points = synthetic(D, false, false, true, true);
    let initial = similarity_fit(&points).unwrap();
    assert_eq!(
        fit(&points, &initial, 20).err(),
        Some(OriginFailure::InsufficientOrientation)
    );
    let points: Vec<_> = (0..3_000)
        .map(|i| {
            let x = Vec3::new(i as f64 / 1_000.0, 0.0, 0.0);
            (x, x, orientation(i as f64 / 1_000.0))
        })
        .collect();
    let initial = similarity_fit(&points).unwrap();
    assert_eq!(
        fit(&points, &initial, 20).err(),
        Some(OriginFailure::OneDirection)
    );
}

#[test]
fn a_fixed_rotation_center_cannot_separate_scale_from_body_offset_but_a_moving_center_can() {
    let d = A * 0.075;
    let fixed = synthetic(d, false, true, false, false);
    let initial = similarity_fit(&fixed).unwrap();
    assert!(initial.stats.rotation_deg.is_some());
    assert!((initial.scale - 1.075).abs() < 1e-12);
    let info = information(&fixed, initial.rotation, initial.scale, Vec3::ZERO);
    assert!(info.lambda_g >= 0.02, "{}", info.lambda_g);
    assert!(info.lambda_s.abs() < 1e-10, "{}", info.lambda_s);
    assert_eq!(
        fit(&fixed, &initial, 20).err(),
        Some(OriginFailure::CoupledMotion)
    );
    let moving = synthetic(d, false, false, false, false);
    let initial = similarity_fit(&moving).unwrap();
    let fitted = fit(&moving, &initial, 20).unwrap();
    assert!((fitted.offset - d).norm() < 0.001);
    assert!(fitted.iterations <= 20);
    assert!(fitted.squares.windows(2).all(|pair| pair[1] <= pair[0]));
}

#[test]
fn an_exact_zero_origin_keeps_an_identified_zero_with_no_noise() {
    let points = synthetic(Vec3::ZERO, false, false, false, true);
    let initial = similarity_fit(&points).unwrap();
    let fitted = fit(&points, &initial, 20).unwrap();
    assert!(fitted.offset.norm() < 1e-10);
    assert!(fitted.residual < 1e-10);
    assert!(fitted.squares.windows(2).all(|pair| pair[1] <= pair[0]));
}
