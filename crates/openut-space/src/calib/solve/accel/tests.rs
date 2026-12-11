use std::time::Duration;

use super::*;
use crate::Pose;
use crate::calib::collect::pose_at;
use crate::calib::{ScaleEstimator, ScaleMode, TimedSample, accel};

fn rotation_x(angle: f64) -> Quat {
    let (sin, cos) = (angle * 0.5).sin_cos();
    Quat::new(cos, sin, 0.0, 0.0)
}

fn rotation_z(angle: f64) -> Quat {
    let (sin, cos) = (angle * 0.5).sin_cos();
    Quat::new(cos, 0.0, 0.0, sin)
}

fn hand(t: f64, period: f64) -> Pose {
    let phase = std::f64::consts::TAU * t / period;
    let arm = Quat::yaw(0.45 * phase.sin()) * rotation_x(0.28 * (2.0 * phase).sin());
    let wrist =
        arm * rotation_x(0.08 * (1.7 * t + 0.3).sin()) * rotation_z(0.07 * (2.1 * t - 0.4).sin());
    Pose {
        position: Vec3::new(0.4, 1.2, -0.6)
            + arm.rotate(Vec3::new(0.0, 0.0, 0.55))
            + wrist.rotate(Vec3::new(0.0, 0.0, 0.06)),
        rotation: wrist,
    }
}

fn hand_acceleration(t: f64, period: f64) -> Vec3 {
    // Independent central differences of the analytic, noise-free ground truth.
    let h = 0.0001;
    (hand(t + h, period).position + hand(t - h, period).position - hand(t, period).position * 2.0)
        * (1.0 / (h * h))
}

fn hand_samples(period: f64, coefficient: f64, axis: AxisMap) -> Vec<(SamplePair, Vec3)> {
    let scale = 1.07;
    let yaw = Quat::yaw(0.37);
    let translation = Vec3::new(0.2, -0.1, 0.4);
    let e = Vec3::new(0.06, -0.03, 0.11) * scale;
    let inverse = axis.inverse();
    let track: Vec<_> = (0..=1_500)
        .map(|index| {
            let at = Duration::from_millis(index * 8);
            let t = at.as_secs_f64();
            let pose = hand(t, period);
            TimedSample {
                at,
                pose: Pose {
                    position: inverse
                        .apply_position(pose.position - hand_acceleration(t, period) * coefficient),
                    rotation: inverse.apply_rotation(pose.rotation),
                },
            }
        })
        .collect();
    let config = FigureEightConfig::default();
    (0..180)
        .filter_map(|index| {
            let at = Duration::from_micros(2_000_000 + index * 46_600);
            let tracker_at = at - Duration::from_millis(9);
            let truth = hand(tracker_at.as_secs_f64(), period);
            let tracker = pose_at(&track, tracker_at, config.max_sample_gap)?;
            let acceleration =
                accel::at(&track, Duration::from_secs(12), axis, tracker_at, &config)?;
            Some((
                SamplePair {
                    controller_at: at,
                    tracker,
                    controller: Pose {
                        position: yaw.rotate(truth.position * scale + truth.rotation.rotate(e))
                            + translation,
                        rotation: yaw * truth.rotation,
                    },
                },
                acceleration,
            ))
        })
        .collect()
}

#[test]
fn acceleration_term_recovers_true_scale_where_static_model_is_biased() {
    let config = FigureEightConfig::default();
    for period in [2.2, 2.7, 3.2] {
        let samples = hand_samples(period, 0.0025, AxisMap::IDENTITY);
        assert_eq!(samples.len(), 180);
        let acceleration = fixed_yaw_accel(&samples, AxisMap::IDENTITY, 0.37, &config).unwrap();
        let positions: Vec<_> = samples.iter().map(|(sample, _)| *sample).collect();
        let static_fit = super::super::fixed_yaw(
            &positions,
            &positions,
            AxisMap::IDENTITY,
            0.37,
            ScaleMode::Estimated,
            1.0,
            &config,
        )
        .unwrap();
        assert!(
            (acceleration.scale / 1.07 - 1.0).abs() <= 0.003,
            "period {period}: {acceleration:?}"
        );
        assert!(
            (0.0024..=0.0029).contains(&acceleration.beta_s2),
            "period {period}: {acceleration:?}"
        );
        assert!(
            static_fit.calibration.scale / 1.07 < 0.98,
            "period {period}: static {static_fit:?}, acceleration {acceleration:?}"
        );
        assert!(acceleration.position_rms_m < static_fit.position_rms_m);
        assert!(acceleration.scale_se_hac.is_finite());
        assert!(acceleration.accel_rms_m_s2 > 0.1);
    }
}

#[test]
fn acceleration_term_does_not_invent_bias_without_acceleration_error() {
    let config = FigureEightConfig::default();
    let samples = hand_samples(2.7, 0.0, AxisMap::IDENTITY);
    let estimate = fixed_yaw_accel(&samples, AxisMap::IDENTITY, 0.37, &config).unwrap();
    let positions: Vec<_> = samples.iter().map(|(sample, _)| *sample).collect();
    let static_fit = super::super::fixed_yaw(
        &positions,
        &positions,
        AxisMap::IDENTITY,
        0.37,
        ScaleMode::Estimated,
        1.0,
        &config,
    )
    .unwrap();
    assert!((estimate.scale / 1.07 - 1.0).abs() <= 0.003, "{estimate:?}");
    assert!(estimate.beta_s2.abs() < 0.0002, "{estimate:?}");
    assert!((static_fit.calibration.scale / 1.07 - 1.0).abs() <= 0.003);
}

#[test]
fn raw_axis_remapping_and_input_order_preserve_estimates_and_hac() {
    let config = FigureEightConfig::default();
    let reference = hand_samples(2.7, 0.0025, AxisMap::IDENTITY);
    let expected = fixed_yaw_accel(&reference, AxisMap::IDENTITY, 0.37, &config).unwrap();
    let axis: AxisMap = "+z+y-x".parse().unwrap();
    let mut samples = hand_samples(2.7, 0.0025, axis);
    let actual = fixed_yaw_accel(&samples, axis, 0.37, &config).unwrap();
    assert!((actual.scale - expected.scale).abs() < 1e-10);
    assert!((actual.beta_s2 - expected.beta_s2).abs() < 1e-10);
    assert!((actual.scale_se_hac - expected.scale_se_hac).abs() < 1e-10);
    samples.reverse();
    let reversed = fixed_yaw_accel(&samples, axis, 0.37, &config).unwrap();
    assert!((reversed.scale - expected.scale).abs() < 1e-10);
    assert!((reversed.scale_se_hac - expected.scale_se_hac).abs() < 1e-10);
}

#[test]
fn eight_column_hac_matches_an_independent_dense_regression() {
    let yaw = Quat::yaw(0.37);
    let e = Vec3::new(0.08, -0.04, 0.12);
    let samples: Vec<_> = (0..120)
        .map(|index| {
            let at = Duration::from_millis(index * 35);
            let t = at.as_secs_f64();
            let position = Vec3::new(
                0.3 * (1.7 * t).sin(),
                0.1 * (3.4 * t).sin(),
                0.2 * (1.3 * t).cos(),
            );
            let acceleration = Vec3::new(
                -0.3 * 1.7_f64.powi(2) * (1.7 * t).sin(),
                -0.1 * 3.4_f64.powi(2) * (3.4 * t).sin(),
                -0.2 * 1.3_f64.powi(2) * (1.3 * t).cos(),
            );
            let rotation = Quat::yaw(0.4 * t.sin()) * rotation_x(0.3 * (0.7 * t).cos());
            let noise = Vec3::new(
                0.0007 * (2.9 * t).sin(),
                0.0004 * (3.1 * t).cos(),
                0.0006 * (1.3 * t).cos(),
            );
            (
                SamplePair {
                    controller_at: at,
                    tracker: Pose { position, rotation },
                    controller: Pose {
                        position: yaw
                            .rotate(position * 1.07 + rotation.rotate(e) + acceleration * 0.0025)
                            + Vec3::new(0.2, -0.1, 0.4)
                            + noise,
                        rotation: yaw * rotation,
                    },
                },
                acceleration,
            )
        })
        .collect();
    let estimate = fixed_yaw_accel(
        &samples,
        AxisMap::IDENTITY,
        0.37,
        &FigureEightConfig::default(),
    )
    .unwrap();
    // NumPy's independent dense A.T@A solve, with the three lever-ridge
    // diagonal entries and its eight-element inverse scale column, gives these
    // values. Observation influences combine all three coordinate residuals;
    // Bartlett lags 1..=10 exclude the ridge rows.
    assert!(
        (estimate.scale - 1.067_298_080_627_888_7).abs() < 2e-11,
        "{estimate:?}"
    );
    assert!((estimate.beta_s2 - 0.002_036_508_801_276_238_3).abs() < 2e-11);
    assert!((estimate.position_rms_m - 0.000_503_447_771_271_313_9).abs() < 1e-12);
    assert!((estimate.scale_se_hac - 0.000_695_273_002_289_084_8).abs() < 2e-11);
}

#[test]
fn acceleration_settings_validate_ranges_and_accept_both_beta_endpoints() {
    let config = FigureEightConfig::default();
    assert_eq!(config.scale_estimator, ScaleEstimator::Static);
    assert!(config.valid_acceleration_settings());
    for beta in [config.accel_beta_min, 0.0, config.accel_beta_max] {
        assert!(config.acceleration_beta_in_range(beta));
    }
    for beta in [-0.004_000_001, 0.008_000_001, f64::NAN, f64::INFINITY] {
        assert!(!config.acceleration_beta_in_range(beta));
    }
    let invalid: [fn(&mut FigureEightConfig); 12] = [
        |c| c.accel_half_window_ms = 49,
        |c| c.accel_half_window_ms = 501,
        |c| c.accel_poly_order = 1,
        |c| c.accel_poly_order = 4,
        |c| c.accel_min_fraction = 0.0,
        |c| c.accel_min_fraction = 1.0001,
        |c| c.accel_min_fraction = f64::NAN,
        |c| c.accel_min_samples = 0,
        |c| c.accel_beta_min = f64::NEG_INFINITY,
        |c| c.accel_beta_max = f64::INFINITY,
        |c| c.accel_beta_min = c.accel_beta_max,
        |c| c.accel_beta_min = c.accel_beta_max + 1.0,
    ];
    for invalidate in invalid {
        let mut invalid = config.clone();
        invalidate(&mut invalid);
        assert!(!invalid.valid_acceleration_settings(), "{invalid:?}");
    }
}

#[test]
fn acceleration_solver_rejects_singular_nonfinite_and_nonpositive_scale_inputs() {
    let config = FigureEightConfig::default();
    assert!(matches!(
        fixed_yaw_accel(&[], AxisMap::IDENTITY, 0.37, &config),
        Err(CandidateError::Unsolved)
    ));
    let mut samples = hand_samples(2.7, 0.0, AxisMap::IDENTITY);
    for (_, acceleration) in &mut samples {
        *acceleration = Vec3::ZERO;
    }
    assert!(matches!(
        fixed_yaw_accel(&samples, AxisMap::IDENTITY, 0.37, &config),
        Err(CandidateError::Unsolved)
    ));
    let mut samples = hand_samples(2.7, 0.0025, AxisMap::IDENTITY);
    samples[0].1.x = f64::NAN;
    assert!(matches!(
        fixed_yaw_accel(&samples, AxisMap::IDENTITY, 0.37, &config),
        Err(CandidateError::Unsolved)
    ));
    let mut samples = hand_samples(2.7, 0.0025, AxisMap::IDENTITY);
    for (sample, _) in &mut samples {
        sample.controller.position = sample.controller.position * -1.0;
    }
    assert!(matches!(
        fixed_yaw_accel(&samples, AxisMap::IDENTITY, 0.37, &config),
        Err(CandidateError::NonPositiveScale)
    ));
}
