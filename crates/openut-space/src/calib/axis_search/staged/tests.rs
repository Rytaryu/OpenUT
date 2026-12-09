use super::*;
use crate::calib::TimedSample;
use crate::calib::collect::{pose_at, tracker_time};
use crate::{Calibration, Pose};

const SHOULDER: Vec3 = Vec3::new(0.35, 1.2, -0.4);
const LEVER: Vec3 = Vec3::new(0.12, -0.03, 0.04);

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
        ..FigureEightConfig::default()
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
    let (outcome, diagnostics) = run(0.97, 0.5, &FigureEightConfig::default());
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
            ..FigureEightConfig::default()
        },
    );
    let pivot = diagnostics.stationary_point_m.unwrap();
    assert!((pivot - SHOULDER).norm() < 0.03, "{diagnostics:?}");
}

#[test]
fn grip_reference_holds_the_hand_and_scaled_lever() {
    let config = FigureEightConfig {
        stage2_reference: Stage2Reference::Grip,
        ..FigureEightConfig::default()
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
                ..FigureEightConfig::default()
            },
            ScaleMode::FixedByConfig,
        ),
        (
            FigureEightConfig {
                scale_observability_min_m: 10.0,
                ..FigureEightConfig::default()
            },
            ScaleMode::FixedUnobservable,
        ),
        (
            FigureEightConfig {
                scale_jackknife_blocks: 1_000,
                ..FigureEightConfig::default()
            },
            ScaleMode::FixedImprecise,
        ),
        (
            FigureEightConfig {
                scale_prior_sd: 0.0,
                scale_se_max: 0.0,
                ..FigureEightConfig::default()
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
        ..FigureEightConfig::default()
    };
    let (outcome, diagnostics) = run(0.97, 0.5, &config);
    assert_eq!(
        outcome.unwrap().scale_mode,
        ScaleMode::Estimated,
        "{diagnostics:?}"
    );
    let config = FigureEightConfig {
        scale_prior_sd: 1_000.0,
        scale_se_floor: 0.0,
        scale_se_inflation: 1.0,
        ..FigureEightConfig::default()
    };
    let (outcome, diagnostics) = run(0.85, 0.5, &config);
    assert_eq!(outcome, Err(FitError::ScaleOutOfRange), "{diagnostics:?}");
}

#[test]
fn first_stage_rejects_grip_slip_before_estimating_scale() {
    let config = FigureEightConfig::default();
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
    assert!(diagnostics.stage1.unwrap().fit.position_rms_m > 0.02);
    assert!(diagnostics.estimated_scale.is_none());
}

#[test]
fn nonpositive_fixed_yaw_scale_falls_back_and_a_singular_jackknife_block_is_unestimable() {
    let mut coarse = run(1.0, 0.5, &FigureEightConfig::default()).0.unwrap();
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
        ..FigureEightConfig::default()
    };
    let mut diagnostics = FigureEightDiagnostics::default();
    let first = refine(coarse, &|_| positions.clone(), &config, &mut diagnostics).unwrap();
    assert_eq!(first.fit, diagnostics.stage1.unwrap().fit);
    assert_eq!(first.fit.scale_mode, ScaleMode::FixedImprecise);
    assert!(diagnostics.estimated_scale.is_none());

    let mut short = first;
    short.positions.truncate(3);
    short.orientations = short.positions.clone();
    let retained = short.positions.clone();
    let config = FigureEightConfig {
        scale_jackknife_blocks: 2,
        ..config
    };
    assert!(jackknife(&short, &|_| retained.clone(), &config).is_none());
}
