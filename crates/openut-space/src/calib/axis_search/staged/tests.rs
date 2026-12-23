use super::*;
use crate::calib::TimedSample;
use crate::calib::collect::{pose_at, tracker_time};
use crate::{Calibration, Pose};

const SHOULDER: Vec3 = Vec3::new(0.35, 1.2, -0.4);
const LEVER: Vec3 = Vec3::new(0.12, -0.03, 0.04);

fn staged_config() -> FigureEightConfig {
    FigureEightConfig {
        scale_method: crate::calib::ScaleMethod::Staged,
        ..FigureEightConfig::default()
    }
}

fn pitch(angle: f64) -> Quat {
    Quat::new((angle * 0.5).cos(), (angle * 0.5).sin(), 0.0, 0.0)
}

fn tracker_pose(t: f64, following: f64) -> Pose {
    let yaw = 0.5 * (t * 3.1).sin();
    let elevation = 0.3 * (t * 6.2).sin();
    let arm = Quat::yaw(yaw) * pitch(elevation);
    let wrist = |phase: f64| {
        0.03 * ((t * 2.1 + phase).sin()
            + (t * 4.7 + phase * 1.7).sin()
            + (t * 8.3 + phase * 2.3).sin())
    };
    let roll = wrist(2.1);
    Pose {
        position: SHOULDER + arm.rotate(Vec3::new(0.0, 0.0, -0.55)),
        rotation: Quat::yaw(yaw * following + wrist(0.2))
            * pitch(elevation * following + wrist(1.0))
            * Quat::new((roll * 0.5).cos(), 0.0, 0.0, (roll * 0.5).sin()),
    }
}

fn samples(scale: f64, following: f64) -> (Vec<TimedSample>, Vec<TimedSample>) {
    let calibration = Calibration::new(40.0_f64.to_radians(), Vec3::new(-0.2, 0.15, 0.4), scale);
    let tracker = (0..=1_000)
        .map(|step| {
            let t = step as f64 * 0.008;
            TimedSample {
                at: std::time::Duration::from_millis(step * 8),
                pose: tracker_pose(t, following),
            }
        })
        .collect();
    let controller = (1..171)
        .map(|step| {
            let t = step as f64 * 0.0466;
            let raw = tracker_pose(t, following);
            let mapped = calibration.apply(raw);
            TimedSample {
                at: std::time::Duration::from_secs_f64(t),
                pose: Pose {
                    position: mapped.position + mapped.rotation.rotate(LEVER * scale),
                    rotation: mapped.rotation * Quat::yaw(0.2),
                },
            }
        })
        .collect();
    (tracker, controller)
}

fn run(
    scale: f64,
    following: f64,
    config: &FigureEightConfig,
) -> (Result<FigureEightFit, FitError>, FigureEightDiagnostics) {
    let (tracker, controller) = samples(scale, following);
    let aligned = |offset| {
        controller
            .iter()
            .filter_map(|sample| {
                let at = tracker_time(sample.at, offset)?;
                Some(SamplePair {
                    controller_at: sample.at,
                    tracker: pose_at(&tracker, at, std::time::Duration::from_millis(50))?,
                    controller: sample.pose,
                })
            })
            .collect::<Vec<_>>()
    };
    let center = aligned(0);
    figure_eight_refined(&center, [(0, center.clone())], aligned, config)
}

fn map(fit: FigureEightFit, point: Vec3) -> Vec3 {
    Quat::yaw(fit.calibration.yaw_rad).rotate(point * fit.calibration.scale)
        + fit.calibration.translation
}

#[test]
fn noise_free_asynchronous_staged_fit_recovers_scale_and_hand_position() {
    let config = FigureEightConfig {
        scale_prior_sd: 1_000.0,
        scale_se_floor: 0.0,
        scale_se_inflation: 1.0,
        ..staged_config()
    };
    for (scale, tolerance) in [(0.97, 0.01), (1.0, 0.003)] {
        let (outcome, diagnostics) = run(scale, 0.5, &config);
        let fit = outcome.unwrap_or_else(|error| panic!("{scale} {error:?} {diagnostics:?}"));
        assert!(
            (fit.calibration.scale / scale - 1.0).abs() <= 0.005,
            "{diagnostics:?}"
        );
        let (_, controller) = samples(scale, 0.5);
        let hand = controller
            .iter()
            .map(|sample| tracker_pose(sample.at.as_secs_f64(), 0.5).position)
            .fold(Vec3::ZERO, |a, b| a + b)
            * (controller.len() as f64).recip();
        let truth = FigureEightFit {
            calibration: Calibration::new(40.0_f64.to_radians(), Vec3::new(-0.2, 0.15, 0.4), scale),
            ..fit
        };
        assert!(
            (map(fit, hand) - map(truth, hand)).norm() <= tolerance,
            "{diagnostics:?}"
        );
    }
}

#[test]
fn posterior_holds_the_first_yaw_offsets_and_the_pivot_exactly() {
    let (outcome, diagnostics) = run(0.97, 0.5, &staged_config());
    let fit = outcome.unwrap();
    let first = diagnostics.stage1.unwrap();
    assert_eq!(fit.calibration.yaw_rad, first.fit.calibration.yaw_rad);
    assert_eq!(fit.offset_ms, first.fit.offset_ms);
    assert_eq!(diagnostics.refinement, Some(first.refinement));
    let pivot = diagnostics.stationary_point_m.unwrap();
    assert!((map(fit, pivot) - map(first.fit, pivot)).norm() < 1e-9);
    assert_eq!(fit.scale_mode, ScaleMode::Shrunk);

    let (_, diagnostics) = run(
        0.97,
        1.0,
        &FigureEightConfig {
            scale_observability_min_m: 0.0,
            ..staged_config()
        },
    );
    let pivot = diagnostics.stationary_point_m.unwrap();
    assert!((pivot - SHOULDER).norm() < 0.03, "{diagnostics:?}");
}

#[test]
fn grip_reference_holds_the_hand_and_scaled_lever() {
    let config = FigureEightConfig {
        stage2_reference: Stage2Reference::Grip,
        ..staged_config()
    };
    let (outcome, diagnostics) = run(0.97, 0.5, &config);
    let fit = outcome.unwrap();
    let first = diagnostics.stage1.unwrap().fit;
    let hand = diagnostics.stationary_point_m.unwrap();
    assert!((map(fit, hand) - map(first, hand)).norm() < 1e-9);
    assert!((fit.lever_arm_m * fit.calibration.scale - first.lever_arm_m).norm() < 1e-12);
    assert!(diagnostics.stage2_grip_shift_mm.unwrap() < 1e-6);
    assert!((fit.lever_se_m - first.lever_se_m / fit.calibration.scale).abs() < 1e-12);
}

#[test]
fn disabled_unobservable_and_unestimable_second_stages_keep_the_first_fit() {
    for (config, expected) in [
        (
            FigureEightConfig {
                fix_scale: true,
                ..staged_config()
            },
            ScaleMode::FixedByConfig,
        ),
        (
            FigureEightConfig {
                scale_observability_min_m: 10.0,
                ..staged_config()
            },
            ScaleMode::FixedUnobservable,
        ),
        (
            FigureEightConfig {
                scale_jackknife_blocks: 1_000,
                ..staged_config()
            },
            ScaleMode::FixedImprecise,
        ),
        (
            FigureEightConfig {
                scale_prior_sd: 0.0,
                scale_se_max: 0.0,
                ..staged_config()
            },
            ScaleMode::FixedImprecise,
        ),
    ] {
        let (outcome, diagnostics) = run(0.97, 0.5, &config);
        let fit = outcome.unwrap();
        assert_eq!(fit, diagnostics.stage1.unwrap().fit, "{diagnostics:?}");
        assert_eq!(fit.scale_mode, expected);
        assert_eq!(fit.calibration.scale, 1.0);
    }
    let config = FigureEightConfig {
        scale_prior_sd: 0.0,
        scale_se_max: 1.0,
        ..staged_config()
    };
    let (outcome, diagnostics) = run(0.97, 0.5, &config);
    assert_eq!(
        outcome.unwrap().scale_mode,
        ScaleMode::Estimated,
        "{diagnostics:?}"
    );
    let config = FigureEightConfig {
        scale_prior_sd: 1_000.0,
        min_scale: 0.9,
        scale_se_floor: 0.0,
        scale_se_inflation: 1.0,
        ..staged_config()
    };
    let (outcome, diagnostics) = run(0.85, 0.5, &config);
    assert_eq!(outcome, Err(FitError::ScaleOutOfRange), "{diagnostics:?}");
}

#[test]
fn first_stage_rejects_grip_slip_before_estimating_scale() {
    let config = staged_config();
    let (tracker, mut controller) = samples(0.97, 0.5);
    for sample in &mut controller {
        let t = sample.at.as_secs_f64();
        sample.pose.position =
            sample.pose.position + Vec3::new(0.07 * (t * 17.0).sin(), 0.05 * (t * 11.0).cos(), 0.0);
    }
    let aligned = |offset| {
        controller
            .iter()
            .filter_map(|sample| {
                Some(SamplePair {
                    controller_at: sample.at,
                    tracker: pose_at(
                        &tracker,
                        tracker_time(sample.at, offset)?,
                        std::time::Duration::from_millis(50),
                    )?,
                    controller: sample.pose,
                })
            })
            .collect::<Vec<_>>()
    };
    let center = aligned(0);
    let (outcome, diagnostics) =
        figure_eight_refined(&center, [(0, center.clone())], aligned, &config);
    assert_eq!(outcome, Err(FitError::GripSlipped));
    assert!(diagnostics.stage1_position_rms_m.unwrap() > 0.02);
    assert!(diagnostics.stage1_free_position_rms_m.unwrap() > 0.02);
    assert!(diagnostics.estimated_scale.is_none());
}

#[test]
fn nonpositive_fixed_yaw_scale_falls_back_and_a_singular_jackknife_block_is_unestimable() {
    let mut coarse = run(1.0, 0.5, &staged_config()).0.unwrap();
    coarse.scale_mode = ScaleMode::Estimated;
    let (tracker, controller) = samples(1.0, 0.5);
    let yaw = Quat::yaw(40.0_f64.to_radians());
    let positions: Vec<_> = controller
        .iter()
        .map(|sample| {
            let raw = pose_at(&tracker, sample.at, std::time::Duration::from_millis(50)).unwrap();
            SamplePair {
                controller_at: sample.at,
                tracker: raw,
                controller: Pose {
                    position: yaw.rotate(raw.position * -1.0) + (yaw * raw.rotation).rotate(LEVER),
                    rotation: sample.pose.rotation,
                },
            }
        })
        .collect();
    let config = FigureEightConfig {
        theta_orientation_weight: 1e9,
        max_position_rms_m: 10.0,
        fine_offset_ms: 0,
        orientation_offset_ms: 0,
        ..staged_config()
    };
    let mut diagnostics = FigureEightDiagnostics::default();
    let first = refine(coarse, &|_| positions.clone(), &config, &mut diagnostics).unwrap();
    assert_eq!(first.fit, diagnostics.stage1.unwrap().fit);
    assert_eq!(first.fit.scale_mode, ScaleMode::FixedImprecise);
    assert!(diagnostics.estimated_scale.is_none());

    assert!(diagnostics.stage1_free_position_rms_m.is_none());
    let mut rejected = FigureEightDiagnostics::default();
    let strict = FigureEightConfig {
        max_position_rms_m: 0.02,
        ..config.clone()
    };
    assert_eq!(
        refine(coarse, &|_| positions.clone(), &strict, &mut rejected).map(|fit| fit.fit),
        Err(FitError::GripSlipped)
    );
    assert!(rejected.stage1_position_rms_m.unwrap() > strict.max_position_rms_m);
    assert!(rejected.stage1_free_position_rms_m.is_none());

    let mut short = first;
    short.positions.truncate(3);
    short.orientations = short.positions.clone();
    let retained = short.positions.clone();
    let config = FigureEightConfig {
        scale_jackknife_blocks: 2,
        ..config
    };
    assert!(
        jackknife(&short, &|_| retained.clone(), &|_, _| None, &config)
            .static_se
            .is_none()
    );
}

fn wide_fixed_orientation_samples(scale: f64) -> Vec<SamplePair> {
    let calibration = Calibration::new(40.0_f64.to_radians(), Vec3::new(-0.2, 0.15, 0.4), scale);
    (0..360)
        .map(|step| {
            let phase = std::f64::consts::TAU * step as f64 / 60.0;
            let tracker = Pose {
                position: SHOULDER + Vec3::new(0.6 * phase.sin(), 0.3 * (2.0 * phase).sin(), 0.0),
                rotation: Quat::IDENTITY,
            };
            let mapped = calibration.apply(tracker);
            SamplePair {
                controller_at: std::time::Duration::from_millis(step * 40),
                tracker,
                controller: Pose {
                    position: mapped.position + mapped.rotation.rotate(LEVER * scale),
                    rotation: mapped.rotation * Quat::yaw(0.2),
                },
            }
        })
        .collect()
}

fn wide_config() -> FigureEightConfig {
    FigureEightConfig {
        known_axis_group: Some(crate::AxisMap::IDENTITY.group()),
        fine_offset_ms: 0,
        orientation_offset_ms: 0,
        ..staged_config()
    }
}

fn wide_run(
    config: &FigureEightConfig,
) -> (Result<FigureEightFit, FitError>, FigureEightDiagnostics) {
    let pairs = wide_fixed_orientation_samples(1.07);
    figure_eight_refined(&pairs, [(0, pairs.clone())], |_| pairs.clone(), config)
}

#[test]
fn pending_stage_exposes_only_t1_and_defers_t2_geometry_and_range_failure() {
    let config = FigureEightConfig {
        max_scale: 1.01,
        ..wide_config()
    };
    let pairs = wide_fixed_orientation_samples(1.07);
    let (step, first_diagnostics) =
        figure_eight_stage_one(&pairs, [(0, pairs.clone())], |_| pairs.clone(), &config);
    let FigureEightFitStep::Pending(pending) = step.unwrap() else {
        panic!("an eligible scale estimate must have a second stage");
    };
    assert_eq!(pending.first_fit(), first_diagnostics.stage1.unwrap().fit);
    assert_eq!(pending.first_fit().calibration.scale, 1.0);
    assert_eq!(first_diagnostics.fit, Some(pending.first_fit()));
    assert!(first_diagnostics.stationary_point_m.is_none());
    assert_eq!(first_diagnostics.stage2_grip_shift_mm, Some(0.0));
    let (result, final_diagnostics) = pending.finish();
    assert_eq!(result, Err(FitError::ScaleOutOfRange));
    assert!(final_diagnostics.fit.unwrap().calibration.scale > config.max_scale);
    assert!(final_diagnostics.stationary_point_m.is_some());
}

#[test]
fn replacing_the_prior_reuses_frozen_t1_evidence_and_matches_a_fresh_default_fit() {
    let config = FigureEightConfig {
        scale_prior_center: 1.10,
        scale_prior_sd: 0.01,
        ..wide_config()
    };
    let pairs = wide_fixed_orientation_samples(1.07);
    for sd in [0.05, 0.08, 0.0] {
        let (step, before) =
            figure_eight_stage_one(&pairs, [(0, pairs.clone())], |_| pairs.clone(), &config);
        let FigureEightFitStep::Pending(mut pending) = step.unwrap() else {
            panic!("the synthetic fixture must support T2");
        };
        let first = pending.first_fit();
        let mean = pending.first_tracker_mean().unwrap();
        let expected_mean = pairs.iter().fold(Vec3::ZERO, |sum, pair| {
            sum + first.axis_map.apply_position(pair.tracker.position)
        }) * (1.0 / pairs.len() as f64);
        assert!((mean - expected_mean).norm() < 1e-12);
        assert!(pending.replace_scale_prior(1.0, f64::NAN).is_err());
        assert_eq!(pending.diagnostics(), &before);
        pending.replace_scale_prior(1.0, sd).unwrap();
        assert_eq!(pending.first_fit(), first);
        assert_eq!(pending.first_tracker_mean(), Some(mean));
        assert_eq!(
            pending.diagnostics().estimated_scale,
            before.estimated_scale
        );
        assert_eq!(pending.diagnostics().scale_se, before.scale_se);
        assert_eq!(pending.diagnostics().scale_se_hac, before.scale_se_hac);
        let actual = pending.finish();
        let expected = wide_run(&FigureEightConfig {
            scale_prior_center: 1.0,
            scale_prior_sd: sd,
            ..config.clone()
        });
        assert_eq!(actual, expected);
    }
}

#[test]
fn replacing_the_prior_with_zero_preserves_the_imprecise_t1_fallback() {
    let config = FigureEightConfig {
        scale_se_max: 0.0,
        ..wide_config()
    };
    let pairs = wide_fixed_orientation_samples(1.07);
    let (step, _) =
        figure_eight_stage_one(&pairs, [(0, pairs.clone())], |_| pairs.clone(), &config);
    let FigureEightFitStep::Pending(mut pending) = step.unwrap() else {
        panic!("a positive prior must support T2 despite imprecise raw scale");
    };
    let first = pending.first_fit();
    pending.replace_scale_prior(1.0, 0.0).unwrap();
    let actual = pending.finish();
    assert_eq!(actual.0, Ok(first));
    assert_eq!(actual.1.scale_weight, None);
    assert_eq!(actual.1.scale_post_sd, None);
    assert_eq!(
        actual,
        wide_run(&FigureEightConfig {
            scale_prior_sd: 0.0,
            ..config
        })
    );
}

#[test]
fn pending_tracker_mean_uses_the_selected_time_offset_and_exactly_one_axis_map() {
    let axis: AxisMap = "+x+z+y".parse().unwrap();
    let config = FigureEightConfig {
        known_axis_group: Some(axis.group()),
        ..wide_config()
    };
    let mut pairs = wide_fixed_orientation_samples(1.07);
    for pair in &mut pairs {
        pair.tracker.position = axis.apply_position(pair.tracker.position);
    }
    let aligned = |offset: i32| {
        let delta = Vec3::new(offset as f64 * 0.01, 0.2, -0.1);
        pairs
            .iter()
            .map(|pair| SamplePair {
                tracker: Pose {
                    position: pair.tracker.position + delta,
                    ..pair.tracker
                },
                ..*pair
            })
            .collect::<Vec<_>>()
    };
    let selected = aligned(37);
    let (step, _) = figure_eight_stage_one(&pairs, [(37, selected.clone())], aligned, &config);
    let FigureEightFitStep::Pending(pending) = step.unwrap() else {
        panic!("the remapped synthetic fixture must support T2");
    };
    assert_eq!(pending.first_fit().offset_ms, 37);
    assert_eq!(pending.first_fit().axis_map, axis);
    let expected = selected.iter().fold(Vec3::ZERO, |sum, pair| {
        sum + axis.apply_position(pair.tracker.position)
    }) * (1.0 / selected.len() as f64);
    let actual = pending.first_tracker_mean().unwrap();
    assert!((actual - expected).norm() < 1e-12);
    assert!((actual - axis.apply_position(expected)).norm() > 0.1);
}

#[test]
fn complete_fallbacks_do_not_expose_a_provisional_transform() {
    for config in [
        FigureEightConfig {
            scale_method: crate::calib::ScaleMethod::Joint,
            ..staged_config()
        },
        FigureEightConfig {
            fix_scale: true,
            ..staged_config()
        },
        FigureEightConfig {
            scale_observability_min_m: 1.0,
            ..staged_config()
        },
        FigureEightConfig {
            scale_jackknife_blocks: 1_000,
            ..staged_config()
        },
        FigureEightConfig {
            scale_prior_sd: 0.0,
            scale_se_max: 0.0,
            ..staged_config()
        },
    ] {
        let (tracker, controller) = samples(0.97, 0.5);
        let aligned = |offset| {
            controller
                .iter()
                .filter_map(|sample| {
                    Some(SamplePair {
                        controller_at: sample.at,
                        tracker: pose_at(
                            &tracker,
                            tracker_time(sample.at, offset)?,
                            config.max_sample_gap,
                        )?,
                        controller: sample.pose,
                    })
                })
                .collect::<Vec<_>>()
        };
        let center = aligned(0);
        let (step, diagnostics) =
            figure_eight_stage_one(&center, [(0, center.clone())], aligned, &config);
        let FigureEightFitStep::Complete(fit) = step.unwrap() else {
            panic!("a fallback must stay in the synchronous path: {config:?}");
        };
        assert_eq!(Some(fit), diagnostics.fit);
        assert_eq!((Ok(fit), diagnostics), run(0.97, 0.5, &config));
    }
}

#[test]
fn a_large_scale_mismatch_is_not_grip_slip_when_the_free_residual_is_small() {
    let config = wide_config();
    let (outcome, diagnostics) = wide_run(&config);
    let fit = outcome.unwrap_or_else(|error| panic!("{error:?} {diagnostics:?}"));
    let first = diagnostics.stage1.unwrap();
    // Fixed orientations and six full cycles give a scale-one RMS of about 33.2 mm.
    assert!(
        diagnostics.stage1_position_rms_m.unwrap() > config.max_position_rms_m,
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.stage1_free_position_rms_m.unwrap() < 1e-6,
        "{diagnostics:?}"
    );
    assert_eq!(
        diagnostics.stage1_position_rms_m,
        Some(first.fit.position_rms_m)
    );
    assert_eq!(first.fit.calibration.scale, 1.0);
    assert_eq!(fit.scale_mode, ScaleMode::Shrunk);
    assert!(
        fit.calibration.scale > 1.06 && fit.calibration.scale < 1.07,
        "{diagnostics:?}"
    );
    assert_eq!(fit.calibration.yaw_rad, first.fit.calibration.yaw_rad);
    assert_eq!(fit.offset_ms, first.fit.offset_ms);
    assert_eq!(diagnostics.refinement, Some(first.refinement));
    let pivot = diagnostics.stationary_point_m.unwrap();
    assert!((map(fit, pivot) - map(first.fit, pivot)).norm() < 1e-9);
}

#[test]
fn fixed_and_unobservable_scale_still_use_the_scale_one_grip_residual() {
    for (config, mode) in [
        (
            FigureEightConfig {
                fix_scale: true,
                ..wide_config()
            },
            ScaleMode::FixedByConfig,
        ),
        (
            FigureEightConfig {
                scale_observability_min_m: 1.0,
                ..wide_config()
            },
            ScaleMode::FixedUnobservable,
        ),
    ] {
        let (outcome, diagnostics) = wide_run(&config);
        assert_eq!(outcome, Err(FitError::GripSlipped), "{diagnostics:?}");
        assert_eq!(diagnostics.scale_mode, Some(mode));
        assert!(diagnostics.stage1_position_rms_m.unwrap() > config.max_position_rms_m);
        assert!(diagnostics.stage1_free_position_rms_m.is_none());
    }
}

#[test]
fn a_singular_free_fit_keeps_the_fixed_residual_quality_check() {
    let mut coarse = run(1.0, 0.5, &staged_config()).0.unwrap();
    coarse.scale_mode = ScaleMode::Estimated;
    let mut pairs = wide_fixed_orientation_samples(1.0);
    for pair in &mut pairs {
        pair.tracker.position = Vec3::ZERO;
    }
    for (limit, fails) in [(10.0, false), (0.02, true)] {
        let config = FigureEightConfig {
            max_position_rms_m: limit,
            ..wide_config()
        };
        let mut diagnostics = FigureEightDiagnostics::default();
        let outcome = refine(coarse, &|_| pairs.clone(), &config, &mut diagnostics);
        assert!(diagnostics.stage1_free_position_rms_m.is_none());
        assert!(diagnostics.stage1_position_rms_m.unwrap() > 0.02);
        if fails {
            assert_eq!(
                outcome.map(|fit| fit.fit),
                Err(FitError::GripSlipped),
                "{diagnostics:?}"
            );
        } else {
            assert_eq!(outcome.unwrap().fit, diagnostics.stage1.unwrap().fit);
            assert!(diagnostics.estimated_scale.is_none());
        }
    }
}
