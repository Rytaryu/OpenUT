use openut_space::{AxisMap, BodyRotation, Calibration, Mat3, Quat, Vec3, body_angular_velocity};

const DT: f64 = 0.01;
const MATRIX_TOLERANCE: f64 = 1e-6;

fn exp(rotation_vector: Vec3) -> Quat {
    let angle = rotation_vector.norm();
    assert!(angle.is_finite());
    if angle == 0.0 {
        return Quat::IDENTITY;
    }
    let (sin, cos) = (angle * 0.5).sin_cos();
    let imaginary = rotation_vector * (sin / angle);
    Quat::new(cos, imaginary.x, imaginary.y, imaginary.z)
}

fn matrix_error(actual: Mat3, expected: Mat3) -> f64 {
    actual
        .rows
        .into_iter()
        .flatten()
        .zip(expected.rows.into_iter().flatten())
        .map(|(actual, expected)| {
            assert!(actual.is_finite() && expected.is_finite());
            (actual - expected).abs()
        })
        .fold(0.0, f64::max)
}

#[test]
fn body_rates_advance_the_mapped_pose_by_left_integration_in_driver_world_space() {
    let calibration = Calibration::new(30_f64.to_radians(), Vec3::new(1.0, 2.0, 3.0), 1.05);
    let yaw = Quat::yaw(calibration.yaw_rad).to_matrix();
    let rotations = [
        exp(Vec3::new(0.4, -0.7, 0.2)),
        exp(Vec3::new(-0.8, 0.3, 0.6)),
        (Quat::yaw(0.9) * exp(Vec3::new(0.2, 0.6, -0.5)))
            .normalized()
            .unwrap(),
    ];
    let rates = [
        Vec3::new(0.7, -0.4, 1.1),
        Vec3::new(-0.8, 1.2, 0.3),
        Vec3::new(1.4, 0.2, -0.6),
    ];
    for axes in ["+x+z-y", "-z+x-y", "+x+y-z", "+y-x-z"] {
        let map: AxisMap = axes.parse().unwrap();
        let basis = map.matrix();
        for rotation in rotations {
            for omega in rates {
                let advanced_raw = (rotation * exp(omega * DT)).to_matrix();
                let transformed = body_angular_velocity(map, calibration, rotation, omega);
                for body_axes in ["+z+y-x", "+y-x+z"] {
                    let body: BodyRotation = body_axes.parse().unwrap();
                    let old_sent =
                        yaw * basis * rotation.to_matrix() * basis.transpose() * body.matrix();
                    let advanced_sent =
                        yaw * basis * advanced_raw * basis.transpose() * body.matrix();
                    let predicted = exp(transformed * DT).to_matrix() * old_sent;
                    assert!(
                        matrix_error(predicted, advanced_sent) <= MATRIX_TOLERANCE,
                        "map={axes}, body={body_axes}, rotation={rotation:?}, omega={omega:?}",
                    );

                    // These inputs distinguish a wrong frame or a missing reflection sign.
                    let body_misread_as_world = (yaw * basis * omega) * basis.determinant();
                    assert!(
                        matrix_error(
                            exp(body_misread_as_world * DT).to_matrix() * old_sent,
                            advanced_sent,
                        ) > MATRIX_TOLERANCE,
                        "nonidentity raw rotation must distinguish a body rate from a world rate",
                    );
                    if basis.determinant() < 0.0 {
                        let missing_reflection_sign = yaw * basis * rotation.to_matrix() * omega;
                        assert!(
                            matrix_error(
                                exp(missing_reflection_sign * DT).to_matrix() * old_sent,
                                advanced_sent,
                            ) > MATRIX_TOLERANCE,
                            "a reflection must distinguish angular velocity from a polar vector",
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn body_rate_mapping_preserves_speed_and_ignores_calibration_scale_and_translation() {
    let yaw = 30_f64.to_radians();
    let rotation = exp(Vec3::new(0.5, -0.3, 0.8));
    for axes in ["+x+z-y", "+x+y-z"] {
        let map = axes.parse().unwrap();
        for omega in [Vec3::ZERO, Vec3::new(0.7, -0.4, 1.1)] {
            let baseline =
                body_angular_velocity(map, Calibration::new(yaw, Vec3::ZERO, 1.0), rotation, omega);
            assert!((baseline.norm() - omega.norm()).abs() <= 1e-12);
            for calibration in [
                Calibration::new(yaw, Vec3::new(1.0, 2.0, 3.0), 1.05),
                Calibration::new(yaw, Vec3::new(-40.0, 20.0, 5.0), 0.3),
            ] {
                let transformed = body_angular_velocity(map, calibration, rotation, omega);
                assert!((transformed - baseline).norm() <= 1e-12);
            }
        }
    }
}
