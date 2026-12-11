use std::cell::Cell;
use std::time::Duration;

use super::*;
use crate::Pose;
use crate::calib::{AccelFallback, ScaleEstimator, ScaleMethod};

const THETA: f64 = 0.37;
const COUNT: usize = 180;

fn config(estimator: ScaleEstimator) -> FigureEightConfig {
    FigureEightConfig {
        scale_method: ScaleMethod::Staged,
        scale_estimator: estimator,
        theta_orientation_weight: 10_000.0,
        fine_offset_ms: 0,
        orientation_offset_ms: 0,
        max_position_rms_m: 0.1,
        ..Default::default()
    }
}

fn acceleration(at: Duration, _axis: AxisMap) -> Option<Vec3> {
    let t = at.as_secs_f64() - 1.0;
    Some(Vec3::new(
        -0.3 * 1.7_f64.powi(2) * (1.7 * t).sin(),
        -0.1 * 3.4_f64.powi(2) * (3.4 * t).sin(),
        -0.2 * 1.3_f64.powi(2) * (1.3 * t).cos(),
    ))
}

fn samples() -> Vec<SamplePair> {
    let yaw = Quat::yaw(THETA);
    let lever_e = Vec3::new(0.08, -0.04, 0.12);
    (0..COUNT)
        .map(|index| {
            let at = Duration::from_millis(1_000 + index as u64 * 35);
            let t = at.as_secs_f64() - 1.0;
            let position = Vec3::new(
                0.3 * (1.7 * t).sin(),
                0.1 * (3.4 * t).sin(),
                0.2 * (1.3 * t).cos(),
            );
            let pitch = 0.3 * (0.7 * t).cos();
            let rotation = Quat::yaw(0.4 * t.sin())
                * Quat::new((pitch * 0.5).cos(), (pitch * 0.5).sin(), 0.0, 0.0);
            let a = acceleration(at, AxisMap::IDENTITY).unwrap();
            let noise = Vec3::new(
                0.0007 * (2.9 * t).sin(),
                0.0004 * (3.1 * t).cos(),
                0.0006 * (1.3 * t).cos(),
            );
            SamplePair {
                controller_at: at,
                tracker: Pose { position, rotation },
                controller: Pose {
                    position: yaw.rotate(position * 1.07 + rotation.rotate(lever_e) + a * 0.0025)
                        + Vec3::new(0.2, -0.1, 0.4)
                        + noise,
                    rotation: yaw * rotation,
                },
            }
        })
        .collect()
}

fn coarse(samples: &[SamplePair], config: &FigureEightConfig) -> FigureEightFit {
    let candidate = solve::fixed_yaw(
        samples,
        samples,
        AxisMap::IDENTITY,
        THETA,
        ScaleMode::Estimated,
        1.0,
        config,
    )
    .unwrap();
    FigureEightFit {
        axis_map: AxisMap::IDENTITY,
        calibration: candidate.calibration,
        offset_ms: 0,
        sample_count: samples.len(),
        position_rms_m: candidate.position_rms_m,
        orientation_spread_rad: candidate.orientation_spread_rad,
        lever_arm_m: candidate.lever_arm_m,
        lever_m: candidate.lever_arm_m.norm(),
        lever_se_m: candidate.lever_se_m,
        axis_residual_ratio: Some(10.0),
        scale_mode: ScaleMode::Estimated,
        off_pivot_rms_m: 0.2,
    }
}

fn run(
    samples: &[SamplePair],
    config: &FigureEightConfig,
    acceleration: &impl Fn(Duration, AxisMap) -> Option<Vec3>,
) -> (FigureEightFit, FigureEightDiagnostics) {
    // Offset-insensitive alignment isolates the estimator choice from the
    // independent time-offset search. Jackknife still reselects each block.
    let aligned = |_| samples.to_vec();
    let mut diagnostics = FigureEightDiagnostics::default();
    let first = begin(
        coarse(samples, config),
        &aligned,
        acceleration,
        config,
        &mut diagnostics,
    )
    .unwrap();
    let refined = match first {
        StageOneFit::Complete(first) => first,
        StageOneFit::Pending(pending) => finish(pending, config, &mut diagnostics).unwrap(),
    };
    let (outcome, diagnostics) = finish_refined(refined, config, diagnostics);
    (outcome.unwrap(), diagnostics)
}

fn assert_static_fallback(
    acceleration: &impl Fn(Duration, AxisMap) -> Option<Vec3>,
    configured: &FigureEightConfig,
    reason: AccelFallback,
) -> FigureEightDiagnostics {
    let samples = samples();
    let (actual, diagnostics) = run(&samples, configured, acceleration);
    let static_config = FigureEightConfig {
        scale_estimator: ScaleEstimator::Static,
        ..configured.clone()
    };
    let (expected, static_diagnostics) = run(&samples, &static_config, acceleration);
    assert_eq!(actual, expected);
    assert_eq!(diagnostics.scale_estimator, Some(ScaleEstimator::Accel));
    assert_eq!(
        diagnostics.scale_estimator_used,
        Some(ScaleEstimator::Static)
    );
    assert_eq!(diagnostics.accel_fallback, Some(reason));
    assert_eq!(diagnostics.estimated_scale, diagnostics.static_scale);
    assert_eq!(diagnostics.scale_se, diagnostics.static_scale_se);
    assert_eq!(diagnostics.scale_se_hac, diagnostics.static_scale_se_hac);
    assert_eq!(diagnostics.scale_weight, static_diagnostics.scale_weight);
    assert_eq!(static_diagnostics.accel_fallback, None);
    assert_eq!(actual.scale_mode, ScaleMode::Shrunk);
    diagnostics
}

#[test]
fn missing_or_insufficient_acceleration_fraction_uses_static_evidence() {
    let config = config(ScaleEstimator::Accel);
    let diagnostics = assert_static_fallback(&|_, _| None, &config, AccelFallback::TooFewSamples);
    assert_eq!(diagnostics.accel_sample_count, Some(0));
    let every_other = |at: Duration, axis| {
        let index = (at.as_millis() - 1_000) / 35;
        index
            .is_multiple_of(2)
            .then(|| acceleration(at, axis))
            .flatten()
    };
    let diagnostics = assert_static_fallback(&every_other, &config, AccelFallback::TooFewSamples);
    // Count exceeds the minimum; the 80% fraction alone rejects this estimate.
    assert_eq!(diagnostics.accel_sample_count, Some(COUNT / 2));
    assert!(COUNT / 2 >= config.accel_min_samples);
}

#[test]
fn rank_deficient_acceleration_column_falls_back_after_sample_coverage_succeeds() {
    let diagnostics = assert_static_fallback(
        &|_, _| Some(Vec3::ZERO),
        &config(ScaleEstimator::Accel),
        AccelFallback::Unsolved,
    );
    assert_eq!(diagnostics.accel_sample_count, Some(COUNT));
    assert_eq!(diagnostics.accel_scale, None);
}

#[test]
fn beta_limits_include_both_fitted_endpoints_and_outside_values_use_static() {
    let samples = samples();
    let initial = config(ScaleEstimator::Accel);
    let (_, evidence) = run(&samples, &initial, &acceleration);
    let beta = evidence.accel_beta_s2.unwrap();
    assert_eq!(evidence.scale_estimator_used, Some(ScaleEstimator::Accel));
    for bound in [
        FigureEightConfig {
            accel_beta_min: beta,
            ..initial.clone()
        },
        FigureEightConfig {
            accel_beta_max: beta,
            ..initial.clone()
        },
    ] {
        let (_, evidence) = run(&samples, &bound, &acceleration);
        assert_eq!(evidence.accel_beta_s2, Some(beta));
        assert_eq!(evidence.scale_estimator_used, Some(ScaleEstimator::Accel));
        assert_eq!(evidence.accel_fallback, None);
    }
    for bound in [
        FigureEightConfig {
            accel_beta_min: beta + 1e-8,
            ..initial.clone()
        },
        FigureEightConfig {
            accel_beta_max: beta - 1e-8,
            ..initial.clone()
        },
    ] {
        let diagnostics =
            assert_static_fallback(&acceleration, &bound, AccelFallback::BetaOutOfRange);
        assert!(diagnostics.accel_scale.is_some());
        assert!(diagnostics.accel_beta_s2.is_some());
    }
}

#[test]
fn a_valid_full_acceleration_fit_with_insufficient_retained_blocks_uses_static() {
    let config = config(ScaleEstimator::Accel);
    let until = Duration::from_millis(1_000 + 144 * 35);
    let incomplete_track = |at, axis| (at <= until).then(|| acceleration(at, axis)).flatten();
    let diagnostics =
        assert_static_fallback(&incomplete_track, &config, AccelFallback::JackknifeFailed);
    // The full fit uses 145/180 samples (>80%); dropping a covered block
    // leaves 115/150 (<80%). Dropping the final uncovered block still passes.
    assert_eq!(diagnostics.accel_sample_count, Some(145));
    assert!(diagnostics.accel_scale.is_some());
    assert!(diagnostics.accel_scale_se_hac.is_some());
    assert_eq!(diagnostics.accel_scale_se, None);
    assert!(diagnostics.static_scale_se.is_some());
}

#[test]
fn beta_range_failure_precedes_jackknife_failure_when_both_apply() {
    let config = FigureEightConfig {
        accel_beta_min: 0.02,
        accel_beta_max: 0.03,
        ..config(ScaleEstimator::Accel)
    };
    let until = Duration::from_millis(1_000 + 144 * 35);
    let incomplete_track = |at, axis| (at <= until).then(|| acceleration(at, axis)).flatten();
    let diagnostics =
        assert_static_fallback(&incomplete_track, &config, AccelFallback::BetaOutOfRange);
    assert!(diagnostics.accel_beta_s2.unwrap() < config.accel_beta_min);
    assert_eq!(diagnostics.accel_scale_se, None);
}

#[test]
fn static_and_acceleration_share_exactly_six_block_reselections() {
    let samples = samples();
    let config = config(ScaleEstimator::Accel);
    let full = refine_selected(coarse(&samples, &config), &|_| samples.clone(), &config).unwrap();
    let calls = Cell::new(0);
    let aligned = |_| {
        calls.set(calls.get() + 1);
        samples.clone()
    };
    let errors = jackknife(&full, &aligned, &acceleration, &config);
    assert!(errors.static_se.is_some());
    assert!(errors.accel_se.is_some());
    // Every block searches its five offsets once, shared by both models.
    assert_eq!(calls.get(), 6 * 5);
}

#[test]
fn both_estimators_are_recorded_and_only_the_selected_scale_reaches_the_transform() {
    let samples = samples();
    for estimator in [ScaleEstimator::Static, ScaleEstimator::Accel] {
        let config = config(estimator);
        let (fit, diagnostics) = run(&samples, &config, &acceleration);
        assert_eq!(diagnostics.scale_estimator, Some(estimator));
        assert_eq!(diagnostics.scale_estimator_used, Some(estimator));
        assert_eq!(diagnostics.accel_fallback, None);
        assert_eq!(diagnostics.static_sample_count, Some(COUNT));
        assert_eq!(diagnostics.accel_sample_count, Some(COUNT));
        assert!(diagnostics.accel_beta_s2.unwrap() > 0.0);
        assert!(diagnostics.accel_rms_m_s2.unwrap() > 0.1);
        let (scale, se, hac) = match estimator {
            ScaleEstimator::Static => (
                diagnostics.static_scale,
                diagnostics.static_scale_se,
                diagnostics.static_scale_se_hac,
            ),
            ScaleEstimator::Accel => (
                diagnostics.accel_scale,
                diagnostics.accel_scale_se,
                diagnostics.accel_scale_se_hac,
            ),
        };
        assert!(diagnostics.static_scale_se.is_some());
        assert!(diagnostics.static_scale_se_hac.is_some());
        assert!(diagnostics.accel_scale_se.is_some());
        assert!(diagnostics.accel_scale_se_hac.is_some());
        assert_eq!(diagnostics.estimated_scale, scale);
        assert_eq!(diagnostics.scale_se, se);
        assert_eq!(diagnostics.scale_se_hac, hac);
        let posterior = shrink_scale(scale.unwrap(), se.unwrap(), hac.unwrap(), &config).unwrap();
        assert_eq!(fit.calibration.scale, posterior.scale);
        assert_eq!(diagnostics.scale_weight, Some(posterior.weight));
        assert_eq!(fit.scale_mode, ScaleMode::Shrunk);
        let first = diagnostics.stage1.unwrap().fit;
        let expected = solve::fixed_yaw(
            &samples,
            &samples,
            AxisMap::IDENTITY,
            first.calibration.yaw_rad,
            ScaleMode::Shrunk,
            posterior.scale,
            &config,
        )
        .unwrap();
        // T2 is the original six-variable geometry; beta is estimation-only.
        assert_eq!(fit.calibration, expected.calibration);
        assert_eq!(fit.lever_arm_m, expected.lever_arm_m);
        assert_eq!(fit.position_rms_m, expected.position_rms_m);
    }
}
