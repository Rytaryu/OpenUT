use super::*;

fn rotation(axis: Vec3, angle: f64) -> Quat {
    let (sin, cos) = (angle * 0.5).sin_cos();
    let v = axis * (sin / axis.norm());
    Quat::new(cos, v.x, v.y, v.z)
}

fn samples(axis: AxisMap, theta: f64, scale: f64) -> Vec<SamplePair> {
    let inverse = axis.inverse();
    let translation = Vec3::new(0.4, -0.2, 0.7);
    let lever = Vec3::new(0.07, -0.04, 0.09);
    let local = rotation(Vec3::new(0.3, 1.0, -0.4), 0.35);
    let yaw = Quat::yaw(theta);
    (0..180)
        .map(|index| {
            let t = f64::from(index) * 0.04;
            let tracker = Pose {
                position: Vec3::new(
                    1.1 + 0.3 * (1.2 * t).sin(),
                    0.8 + 0.15 * (2.1 * t).cos(),
                    -0.3 + 0.2 * (0.7 * t).sin(),
                ),
                rotation: rotation(Vec3::new(1.0, 0.2, -0.3), 0.4 * t.sin())
                    * rotation(Vec3::new(0.1, 1.0, 0.5), 0.5 * (1.7 * t).cos()),
            };
            SamplePair {
                controller_at: std::time::Duration::from_millis(index as u64 * 40),
                tracker: Pose {
                    position: inverse.apply_position(tracker.position),
                    rotation: inverse.apply_rotation(tracker.rotation),
                },
                controller: Pose {
                    position: yaw
                        .rotate(tracker.position * scale + tracker.rotation.rotate(lever * scale))
                        + translation,
                    rotation: yaw * tracker.rotation * local,
                },
            }
        })
        .collect()
}

fn assert_vec(actual: Vec3, expected: Vec3, tolerance: f64) {
    assert!(
        (actual - expected).norm() < tolerance,
        "{actual:?} != {expected:?}"
    );
}

fn point(candidate: Candidate, position: Vec3) -> Vec3 {
    candidate
        .calibration
        .apply(Pose {
            position,
            rotation: Quat::IDENTITY,
        })
        .position
}

// Independent uncentered six-variable equations, in yaw-removed coordinates.
fn direct_fixed_scale(
    samples: &[SamplePair],
    axis: AxisMap,
    theta: f64,
    scale: f64,
    config: &FigureEightConfig,
) -> (Vec3, Vec3) {
    let mut equations = NormalEquations::<6>::new();
    for sample in samples {
        let p = axis.apply_position(sample.tracker.position);
        let r = axis.apply_rotation(sample.tracker.rotation);
        let target = Quat::yaw(-theta).rotate(sample.controller.position) - p * scale;
        for (i, row) in r.to_matrix().rows.into_iter().enumerate() {
            let mut design = [0.0; 6];
            design[i] = 1.0;
            design[3..6].copy_from_slice(&row);
            equations.add_row(design, [target.x, target.y, target.z][i]);
        }
    }
    for i in 3..6 {
        let mut row = [0.0; 6];
        row[i] = config.lever_regularization.sqrt();
        equations.add_row(row, 0.0);
    }
    let result = equations.solve(config.min_pivot_ratio).unwrap();
    (
        Quat::yaw(theta).rotate(Vec3::new(result[0], result[1], result[2])),
        Vec3::new(result[3], result[4], result[5]) * scale.recip(),
    )
}

#[test]
fn fixed_yaw_free_scale_recovers_known_values_and_never_searches_yaw() {
    let axis: AxisMap = "+y+x+z".parse().unwrap();
    let theta = 40.0_f64.to_radians();
    let samples = samples(axis, theta, 0.97);
    let config = FigureEightConfig {
        lever_regularization: 0.0,
        ..FigureEightConfig::default()
    };
    let fitted = fixed_yaw(
        &samples,
        &samples,
        axis,
        theta,
        ScaleMode::Estimated,
        1.0,
        &config,
    )
    .unwrap();
    assert_eq!(fitted.calibration.yaw_rad, theta);
    assert!((fitted.calibration.scale - 0.97).abs() < 1e-9);
    assert_vec(
        fitted.calibration.translation,
        Vec3::new(0.4, -0.2, 0.7),
        1e-9,
    );
    assert_vec(fitted.lever_arm_m, Vec3::new(0.07, -0.04, 0.09), 1e-9);
    assert!(fitted.position_rms_m < 1e-9);
    for weight in [0.0, 3.0, 1e6] {
        let config = FigureEightConfig {
            theta_orientation_weight: weight,
            ..config.clone()
        };
        let wrong_theta = theta + 0.01;
        let fitted = fixed_yaw(
            &samples,
            &samples,
            axis,
            wrong_theta,
            ScaleMode::Estimated,
            1.0,
            &config,
        )
        .unwrap();
        assert_eq!(fitted.calibration.yaw_rad, wrong_theta);
    }
}

#[test]
fn fixed_yaw_translation_and_lever_match_independent_six_variable_equations() {
    let axis: AxisMap = "+y+x+z".parse().unwrap();
    let theta = 40.0_f64.to_radians();
    let samples = samples(axis, theta, 0.97);
    let config = FigureEightConfig::default();
    for scale in [0.97, 1.0, 2.0] {
        let fitted = fixed_yaw(
            &samples,
            &samples,
            axis,
            theta,
            ScaleMode::Shrunk,
            scale,
            &config,
        )
        .unwrap();
        let (translation, lever) = direct_fixed_scale(&samples, axis, theta, scale, &config);
        assert_vec(fitted.calibration.translation, translation, 1e-9);
        assert_vec(fitted.lever_arm_m, lever, 1e-9);
        assert_eq!(fitted.calibration.yaw_rad, theta);
        assert_eq!(fitted.calibration.scale, scale);
    }
}

#[test]
fn affine_translation_slope_gives_a_stationary_point_even_when_scale_is_nearly_one() {
    let axis = AxisMap::IDENTITY;
    let theta = 40.0_f64.to_radians();
    let samples = samples(axis, theta, 0.97);
    let config = FigureEightConfig::default();
    let at = |scale| {
        fixed_yaw(
            &samples,
            &samples,
            axis,
            theta,
            ScaleMode::Shrunk,
            scale,
            &config,
        )
        .unwrap()
    };
    let first = at(1.0);
    let kappa = at(2.0).calibration.translation - first.calibration.translation;
    let pivot = Quat::yaw(-theta).rotate(kappa * -1.0);
    for scale in [0.97, 1.0, 1.0 + 1e-12, 1.04] {
        assert_vec(point(at(scale), pivot), point(first, pivot), 1e-9);
    }
}

#[test]
fn fixed_grip_preserves_scaled_lever_and_the_mapped_tracker_mean() {
    let axis: AxisMap = "+y+x+z".parse().unwrap();
    let theta = 40.0_f64.to_radians();
    let samples = samples(axis, theta, 0.97);
    let config = FigureEightConfig::default();
    let first = fixed_yaw(
        &samples,
        &samples,
        axis,
        theta,
        ScaleMode::FixedImprecise,
        1.0,
        &config,
    )
    .unwrap();
    let grip_e = first.lever_arm_m;
    let mean = samples
        .iter()
        .map(|sample| axis.apply_position(sample.tracker.position))
        .fold(Vec3::ZERO, |a, b| a + b)
        * (samples.len() as f64).recip();
    for scale in [0.97, 1.0, 1.04] {
        let fitted =
            fixed_yaw_grip(&samples, &samples, axis, theta, scale, grip_e, &config).unwrap();
        assert_vec(point(fitted, mean), point(first, mean), 1e-9);
        assert_vec(fitted.lever_arm_m * scale, grip_e, 1e-12);
        assert_eq!(fitted.calibration.yaw_rad, theta);
        assert_eq!(fitted.lever_se_m, 0.0);
    }
}

#[test]
fn fixed_yaw_rejects_nonpositive_free_scale_and_invalid_inputs() {
    let axis = AxisMap::IDENTITY;
    let theta = 40.0_f64.to_radians();
    let negative = samples(axis, theta, -1.0);
    let config = FigureEightConfig {
        lever_regularization: 0.0,
        ..FigureEightConfig::default()
    };
    assert!(matches!(
        fixed_yaw(
            &negative,
            &negative,
            axis,
            theta,
            ScaleMode::Estimated,
            1.0,
            &config
        ),
        Err(CandidateError::NonPositiveScale)
    ));
    let samples = samples(axis, theta, 0.97);
    for angle in [f64::NAN, f64::INFINITY] {
        assert!(
            fixed_yaw(
                &samples,
                &samples,
                axis,
                angle,
                ScaleMode::Shrunk,
                1.0,
                &config
            )
            .is_err()
        );
        assert!(fixed_yaw_grip(&samples, &samples, axis, angle, 1.0, Vec3::ZERO, &config).is_err());
    }
    for scale in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(
            fixed_yaw(
                &samples,
                &samples,
                axis,
                theta,
                ScaleMode::Shrunk,
                scale,
                &config
            )
            .is_err()
        );
        assert!(
            fixed_yaw_grip(&samples, &samples, axis, theta, scale, Vec3::ZERO, &config).is_err()
        );
    }
    assert!(
        fixed_yaw(
            &[],
            &samples,
            axis,
            theta,
            ScaleMode::Estimated,
            1.0,
            &config
        )
        .is_err()
    );
    assert!(
        fixed_yaw_grip(
            &samples,
            &samples,
            axis,
            theta,
            1.0,
            Vec3::new(f64::NAN, 0.0, 0.0),
            &config,
        )
        .is_err()
    );
}
