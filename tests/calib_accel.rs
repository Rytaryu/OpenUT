//! CA-11 acceptance checks through saved attempts and the public collector API.

use std::path::{Path, PathBuf};
use std::time::Duration;

use openut::calib_attempt::{self, AttemptEnd, AttemptEvent};
use openut::calib_flow::{CalibrationAttempt, CalibrationFlowConfig, replay_attempt};
use openut_space::calib::{
    FigureEightCollector, FigureEightConfig, FigureEightDiagnostics, FigureEightFit,
    ScaleEstimator, ScaleMethod, TimedSample,
};
use openut_space::{Pose, Quat, Vec3};

fn fixtures() -> [(PathBuf, f64, f64, f64); 2] {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/calib-attempts");
    [
        (
            root.join("2026-12-01-scale-out-of-range.json"),
            0.9871959112510083,
            0.1390100091440984,
            1.0506,
        ),
        (
            root.join("2026-12-01-grip-slipped.json"),
            1.0040022953927528,
            0.13991110380316898,
            1.0427,
        ),
    ]
}

fn evidence(attempt: &CalibrationAttempt) -> &FigureEightDiagnostics {
    attempt
        .trace
        .diagnostics
        .as_ref()
        .unwrap()
        .fit
        .as_ref()
        .unwrap()
}

fn map(fit: FigureEightFit, point: Vec3) -> Vec3 {
    Quat::yaw(fit.calibration.yaw_rad).rotate(point * fit.calibration.scale)
        + fit.calibration.translation
}

fn assert_selected_uncertainty(
    fit: &FigureEightDiagnostics,
    config: &CalibrationFlowConfig,
    estimator: ScaleEstimator,
) {
    assert_eq!(fit.scale_estimator, Some(estimator));
    assert_eq!(fit.scale_estimator_used, Some(estimator), "{fit:?}");
    assert_eq!(fit.accel_fallback, None, "{fit:?}");
    let (scale, jackknife, hac) = match estimator {
        ScaleEstimator::Static => (
            fit.static_scale,
            fit.static_scale_se,
            fit.static_scale_se_hac,
        ),
        ScaleEstimator::Accel => (fit.accel_scale, fit.accel_scale_se, fit.accel_scale_se_hac),
    };
    assert_eq!(fit.estimated_scale, scale);
    assert_eq!(fit.scale_se, jackknife);
    assert_eq!(fit.scale_se_hac, hac);
    let error = (config.fit.scale_se_inflation * jackknife.unwrap().max(hac.unwrap()))
        .hypot(config.fit.scale_se_floor);
    assert!((fit.scale_se_used.unwrap() - error).abs() < 1e-12);
    let prior = config.fit.scale_prior_sd;
    let weight = prior.powi(2) / (prior.powi(2) + error.powi(2));
    assert!((fit.scale_weight.unwrap() - weight).abs() < 1e-12);
    let posterior = 1.0 + weight * (scale.unwrap() - 1.0);
    assert!((fit.fit.unwrap().calibration.scale - posterior).abs() < 1e-12);
}

#[test]
fn staged_defaults_preserve_legacy_joint_goldens() {
    let defaults = CalibrationFlowConfig::default().fit;
    assert_eq!(defaults.scale_method, ScaleMethod::Staged);
    assert_eq!(defaults.scale_estimator, ScaleEstimator::Accel);
    assert_eq!(defaults.scale_prior_sd, 0.05);
    assert_eq!((defaults.min_scale, defaults.max_scale), (0.85, 1.15));
    for (path, expected_scale, expected_yaw, _) in fixtures() {
        let trace = calib_attempt::read(&path).unwrap();
        assert_eq!(trace.config.fit.scale_method, ScaleMethod::Joint);
        assert_eq!(trace.config.fit.scale_estimator, ScaleEstimator::Static);
        let attempt = replay_attempt(&trace, trace.config.clone()).unwrap();
        assert_eq!(attempt.trace.end, AttemptEnd::Completed);
        let fit = evidence(&attempt).fit.unwrap();
        assert!((fit.calibration.scale - expected_scale).abs() < 1e-10);
        assert!((fit.calibration.yaw_rad - expected_yaw).abs() < 1e-10);
        assert!(evidence(&attempt).stage1.is_none());
        let timing = attempt.trace.diagnostics.unwrap();
        assert_eq!(timing.stage1_applied_at, None);
        assert_eq!(timing.stage2_applied_at, None);
    }
}

#[test]
fn saved_attempts_compute_both_estimators_and_use_the_selected_uncertainty() {
    for (path, _, _, reference) in fixtures() {
        let trace = calib_attempt::read(&path).unwrap();
        let mut results = Vec::new();
        for estimator in [ScaleEstimator::Static, ScaleEstimator::Accel] {
            let mut config = trace.config.clone();
            config.fit.scale_method = ScaleMethod::Staged;
            config.fit.scale_estimator = estimator;
            let attempt = replay_attempt(&trace, config.clone()).unwrap();
            assert_eq!(attempt.trace.end, AttemptEnd::Completed, "{path:?}");
            let fit = evidence(&attempt);
            assert!(fit.static_scale.unwrap() > 0.0);
            assert!(fit.static_scale_se.unwrap() >= 0.0);
            assert!(fit.static_scale_se_hac.unwrap() >= 0.0);
            let acceleration_scale = fit.accel_scale.unwrap();
            assert!(
                (acceleration_scale / reference - 1.0).abs() <= 0.015,
                "{path:?}, {estimator:?}: reference={reference}, actual={acceleration_scale}, {fit:?}"
            );
            assert!(fit.accel_beta_s2.unwrap() > 0.0, "{path:?}: {fit:?}");
            assert!(fit.accel_scale_se.unwrap() >= 0.0);
            assert!(fit.accel_scale_se_hac.unwrap() >= 0.0);
            assert!(fit.accel_sample_count.unwrap() >= config.fit.accel_min_samples);
            assert!(fit.accel_sample_count.unwrap() <= fit.static_sample_count.unwrap());
            assert!(fit.accel_rms_m_s2.unwrap() > 0.0);
            assert!(fit.accel_position_rms_m.unwrap() >= 0.0);
            assert_selected_uncertainty(fit, &config, estimator);

            // Acceleration changes only the scale evidence. T2 still uses the
            // ordinary pose transform, first-stage yaw/offsets, and fixed pivot.
            let first = fit.stage1.unwrap();
            let final_fit = fit.fit.unwrap();
            assert_eq!(final_fit.calibration.yaw_rad, first.fit.calibration.yaw_rad);
            assert_eq!(final_fit.offset_ms, first.fit.offset_ms);
            assert_eq!(fit.refinement, Some(first.refinement));
            let pivot = fit.stationary_point_m.unwrap();
            assert!((map(first.fit, pivot) - map(final_fit, pivot)).norm() < 1e-9);
            let timing = attempt.trace.diagnostics.as_ref().unwrap();
            assert!(timing.stage1_applied_at.unwrap() < timing.stage2_applied_at.unwrap());
            results.push(fit.clone());
        }
        let [static_fit, accel_fit]: [_; 2] = results.try_into().unwrap();
        assert_eq!(static_fit.stage1, accel_fit.stage1);
        assert_eq!(static_fit.static_scale, accel_fit.static_scale);
        assert_eq!(static_fit.static_scale_se, accel_fit.static_scale_se);
        assert_eq!(
            static_fit.static_scale_se_hac,
            accel_fit.static_scale_se_hac
        );
        assert_eq!(static_fit.accel_scale, accel_fit.accel_scale);
        assert_eq!(static_fit.accel_scale_se, accel_fit.accel_scale_se);
        assert_eq!(static_fit.accel_scale_se_hac, accel_fit.accel_scale_se_hac);
        assert_eq!(static_fit.accel_beta_s2, accel_fit.accel_beta_s2);
    }
}

fn synchronous_fit_at_stage_one(
    attempt: &CalibrationAttempt,
) -> (FigureEightFit, FigureEightDiagnostics) {
    let trace = &attempt.trace;
    let config = &trace.config;
    let first_at = trace
        .diagnostics
        .as_ref()
        .unwrap()
        .stage1_applied_at
        .unwrap();
    let mut collector = FigureEightCollector::new(Duration::ZERO);
    let mut fit_started_at = None;
    for event in &trace.events {
        match *event {
            AttemptEvent::TrackerMotion { .. }
            | AttemptEvent::SteamvrTracker { .. }
            | AttemptEvent::ControllerDisplay { .. }
            | AttemptEvent::SteamvrTrackerDisplay { .. } => {
                panic!("after-only sample in pre-completion fixture")
            }
            AttemptEvent::Tracker { device, sample } => {
                assert!(sample.at <= first_at);
                collector.add_tracker(device, sample);
            }
            AttemptEvent::Controller { device, sample } => {
                assert!(sample.at <= first_at);
                collector.add_controller(device, sample);
            }
            AttemptEvent::Tick { at } => {
                let progress = collector.update(at, &config.fit);
                if fit_started_at.is_none() && progress.ready && collector.lock_pair() {
                    fit_started_at = Some(at);
                }
                if at == first_at {
                    if at >= config.fit.timeout
                        || at.saturating_sub(fit_started_at.unwrap()) >= config.fit_grace
                    {
                        collector.flush_mature_fit_samples(&config.fit);
                    }
                    let (outcome, diagnostics) = collector.fit(&config.fit);
                    return (outcome.unwrap(), diagnostics);
                }
                assert!(at < first_at);
            }
        }
    }
    panic!("no recorded first-stage tick");
}

#[test]
fn synchronous_acceleration_fit_and_native_two_tick_replay_use_the_same_frozen_input() {
    let trace = calib_attempt::read(&fixtures()[0].0).unwrap();
    let mut config = trace.config.clone();
    config.fit.scale_method = ScaleMethod::Staged;
    config.fit.scale_estimator = ScaleEstimator::Accel;
    let native = replay_attempt(&trace, config.clone()).unwrap();
    assert_eq!(native.trace.end, AttemptEnd::Completed);
    let (synchronous, diagnostics) = synchronous_fit_at_stage_one(&native);
    assert_eq!(Some(synchronous), evidence(&native).fit);
    assert_eq!(diagnostics, *evidence(&native));

    // This trace now contains both native ticks; replay must not invent another
    // poll or change either transform's original application timestamp.
    let repeated = replay_attempt(&native.trace, config).unwrap();
    assert_eq!(repeated.trace.end, native.trace.end);
    assert_eq!(evidence(&repeated), evidence(&native));
    let expected = native.trace.diagnostics.unwrap();
    let actual = repeated.trace.diagnostics.unwrap();
    assert_eq!(actual.stage1_applied_at, expected.stage1_applied_at);
    assert_eq!(actual.stage2_applied_at, expected.stage2_applied_at);
}

fn rotation_x(angle: f64) -> Quat {
    let (sin, cos) = (angle * 0.5).sin_cos();
    Quat::new(cos, sin, 0.0, 0.0)
}

fn rotation_z(angle: f64) -> Quat {
    let (sin, cos) = (angle * 0.5).sin_cos();
    Quat::new(cos, 0.0, 0.0, sin)
}

fn hand_pose(t: f64, period: f64) -> Pose {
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
    // The imposed error comes from ground truth, independently of the product's
    // local-polynomial acceleration estimate on the reported raw positions.
    let step = 0.0001;
    (hand_pose(t + step, period).position + hand_pose(t - step, period).position
        - hand_pose(t, period).position * 2.0)
        * (1.0 / (step * step))
}

#[test]
fn acceleration_estimator_recovers_true_scale_after_full_collection_and_stage_one() {
    let scale = 1.07;
    let yaw = Quat::yaw(0.37);
    let translation = Vec3::new(0.2, -0.1, 0.4);
    let scaled_lever = Vec3::new(0.06, -0.03, 0.11) * scale;
    let config = FigureEightConfig {
        scale_method: ScaleMethod::Staged,
        scale_estimator: ScaleEstimator::Accel,
        scale_prior_sd: 1_000.0,
        scale_se_floor: 0.0,
        scale_se_inflation: 1.0,
        ..FigureEightConfig::default()
    };
    for period in [2.2, 2.7, 3.2] {
        let mut collector = FigureEightCollector::new(Duration::ZERO);
        let mut controller_us = 2_000_000;
        let mut locked = false;
        for step in 0..=2_000 {
            let now = Duration::from_millis(step * 8);
            let seconds = now.as_secs_f64();
            let truth = hand_pose(seconds, period);
            assert!(collector.add_tracker(
                1,
                TimedSample {
                    at: now,
                    pose: Pose {
                        position: truth.position - hand_acceleration(seconds, period) * 0.0025,
                        rotation: truth.rotation,
                    },
                },
            ));
            while Duration::from_micros(controller_us) <= now {
                let at = Duration::from_micros(controller_us);
                let truth = hand_pose((at - Duration::from_millis(9)).as_secs_f64(), period);
                assert!(collector.add_controller(
                    2,
                    TimedSample {
                        at,
                        pose: Pose {
                            position: yaw.rotate(
                                truth.position * scale + truth.rotation.rotate(scaled_lever),
                            ) + translation,
                            rotation: yaw * truth.rotation,
                        },
                    },
                ));
                controller_us += 46_600;
            }
            let progress = collector.update(now, &config);
            if progress.ready {
                locked |= collector.lock_pair();
            }
        }
        assert!(locked, "period {period}: full collection must become ready");
        collector.flush_mature_fit_samples(&config);
        let (outcome, diagnostics) = collector.fit(&config);
        let fit =
            outcome.unwrap_or_else(|error| panic!("period {period}: {error:?}, {diagnostics:?}"));
        assert_eq!(
            diagnostics.scale_estimator_used,
            Some(ScaleEstimator::Accel)
        );
        assert_eq!(diagnostics.accel_fallback, None);
        assert!(
            (fit.calibration.scale / scale - 1.0).abs() <= 0.015,
            "period {period}: {diagnostics:?}"
        );
        assert!(
            (0.0020..=0.0029).contains(&diagnostics.accel_beta_s2.unwrap()),
            "period {period}: {diagnostics:?}"
        );
    }
}
