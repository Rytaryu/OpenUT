use std::f64::consts::{PI, TAU};
use std::time::Duration;

use openut_space::calib::{
    FigureEightCollector, FigureEightConfig, FigureEightDiagnostics, FigureEightFit, FitError,
    ScaleMode, TimedSample,
};
use openut_space::{AxisMap, Pose, Quat, Vec3};

const START: Duration = Duration::from_secs(10);
const YAW: f64 = 0.43;
const LEVER: Vec3 = Vec3::new(0.04, -0.025, -0.027);

fn pitch(angle: f64) -> Quat {
    let (sin, cos) = (angle / 2.0).sin_cos();
    Quat::new(cos, sin, 0.0, 0.0)
}

fn roll(angle: f64) -> Quat {
    let (sin, cos) = (angle / 2.0).sin_cos();
    Quat::new(cos, 0.0, 0.0, sin)
}

#[derive(Clone, Copy)]
struct Motion {
    scale: f64,
    follows_arm: bool,
    wrist_rad: f64,
    slow_scale_error: f64,
    white_noise_m: f64,
}

impl Motion {
    fn high_information(scale: f64) -> Self {
        Self {
            scale,
            follows_arm: false,
            wrist_rad: 0.0,
            slow_scale_error: 0.0,
            white_noise_m: 0.0015,
        }
    }

    fn tracker(self, seconds: f64) -> Pose {
        let phase = seconds * TAU / 3.0;
        let x = 0.25 * phase.sin();
        let y = 0.15 * (2.0 * phase).sin();
        if !self.follows_arm {
            return Pose {
                position: Vec3::new(x, y, -0.55),
                rotation: Quat::IDENTITY,
            };
        }
        let radius = 0.55_f64;
        let position = Vec3::new(x, y, -(radius * radius - x * x - y * y).sqrt());
        let pointing = position * radius.recip();
        let forearm = Quat::new(1.0 - pointing.z, pointing.y, -pointing.x, 0.0)
            .normalized()
            .unwrap();
        let wrist = Quat::yaw(self.wrist_rad * (1.9 * seconds).sin())
            * pitch(self.wrist_rad * (4.3 * seconds + 0.4).sin())
            * roll(self.wrist_rad * (7.1 * seconds + 0.7).cos());
        Pose {
            position,
            rotation: forearm * wrist,
        }
    }

    fn controller(self, seconds: f64) -> Pose {
        let tracker = self.tracker(seconds);
        let yaw = Quat::yaw(YAW);
        let slow = yaw.rotate(tracker.position - Vec3::new(0.0, 0.0, -0.55))
            * (self.slow_scale_error * (PI * seconds + 1.5).sin());
        Pose {
            position: yaw.rotate(tracker.position + tracker.rotation.rotate(LEVER)) * self.scale
                + Vec3::new(-0.34, 0.42, 0.22)
                + slow,
            rotation: yaw * tracker.rotation * pitch(0.38) * roll(-0.27),
        }
    }
}

struct Noise(u32);

impl Noise {
    fn value(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        2.0 * f64::from(self.0) / f64::from(u32::MAX) - 1.0
    }

    fn pose(&mut self, mut pose: Pose, rms: f64) -> Pose {
        // Independent uniform axis noise with the requested per-axis RMS.
        let noise = Vec3::new(self.value(), self.value(), self.value());
        pose.position = pose.position + noise * (3.0_f64.sqrt() * rms);
        pose
    }
}

fn replay(motion: Motion, config: &FigureEightConfig) -> FigureEightCollector {
    let mut collector = FigureEightCollector::new(START);
    let mut tracker_noise = Noise(0x7134_85b9);
    let mut controller_noise = Noise(0x928a_013f);
    let mut tracker_ms = 0_u64;
    let mut ready = false;
    for frame in 0..=480_u64 {
        let elapsed = Duration::from_nanos(frame * 1_000_000_000 / 30);
        let now = START + elapsed;
        while u128::from(tracker_ms) <= elapsed.as_millis() {
            let pose = tracker_noise.pose(
                motion.tracker(tracker_ms as f64 / 1000.0),
                motion.white_noise_m,
            );
            assert!(collector.add_tracker(
                1,
                TimedSample {
                    at: START + Duration::from_millis(tracker_ms),
                    pose
                }
            ));
            tracker_ms += 8;
        }
        let pose = controller_noise.pose(
            motion.controller(elapsed.as_secs_f64()),
            motion.white_noise_m,
        );
        assert!(collector.add_controller(2, TimedSample { at: now, pose }));
        ready |= collector.update(now, config).ready;
    }
    assert!(
        ready,
        "synthetic trajectory must pass the unchanged readiness gates"
    );
    assert!(collector.lock_pair());
    collector.flush_mature_fit_samples(config);
    collector
}

fn config() -> FigureEightConfig {
    FigureEightConfig {
        // These fixtures freeze the retained joint posterior procedure.
        scale_method: openut_space::calib::ScaleMethod::Joint,
        max_offset_ms: 50,
        ..FigureEightConfig::default()
    }
}

fn successful_fit(
    collector: &FigureEightCollector,
    config: &FigureEightConfig,
) -> (FigureEightFit, FigureEightDiagnostics) {
    let (outcome, diagnostics) = collector.fit(config);
    let fit = outcome.unwrap_or_else(|error| panic!("{error:?}: {diagnostics:#?}"));
    assert_eq!(fit.axis_map, AxisMap::IDENTITY);
    (fit, diagnostics)
}

fn assert_frozen_posterior(
    fit: FigureEightFit,
    diagnostics: &FigureEightDiagnostics,
    config: &FigureEightConfig,
) {
    let estimate = diagnostics.estimated_scale.unwrap();
    let error = diagnostics
        .scale_se
        .unwrap()
        .max(diagnostics.scale_se_hac.unwrap());
    let used = (config.scale_se_inflation * error).hypot(config.scale_se_floor);
    assert!((diagnostics.scale_se_used.unwrap() - used).abs() < 1e-12);
    let tau = config.scale_prior_sd;
    let weight = tau.powi(2) / (tau.powi(2) + used.powi(2));
    assert!((diagnostics.scale_weight.unwrap() - weight).abs() < 1e-12);
    assert!((fit.calibration.scale - (1.0 + weight * (estimate - 1.0))).abs() < 1e-9);
    let post_sd = tau * used / tau.hypot(used);
    assert!((diagnostics.scale_post_sd.unwrap() - post_sd).abs() < 1e-12);
}

#[test]
fn high_information_white_noise_reaches_a_nonunit_scale() {
    let config = config();
    let collector = replay(Motion::high_information(0.95), &config);
    let (fit, diagnostics) = successful_fit(&collector, &config);
    assert_eq!(fit.scale_mode, ScaleMode::Shrunk, "{diagnostics:#?}");
    assert!(fit.off_pivot_rms_m >= 0.10, "{fit:#?}");
    assert!(
        diagnostics.scale_weight.unwrap() >= 0.85,
        "{diagnostics:#?}"
    );
    assert!((0.950..=0.960).contains(&fit.calibration.scale), "{fit:#?}");
    assert_frozen_posterior(fit, &diagnostics, &config);
}

#[test]
fn low_information_slow_errors_shrink_without_flipping_the_estimate() {
    let config = config();
    let motion = Motion {
        scale: 0.95,
        follows_arm: true,
        wrist_rad: 1.7_f64.to_radians(),
        slow_scale_error: 0.125,
        white_noise_m: 0.0015,
    };
    let collector = replay(motion, &config);
    let (fit, diagnostics) = successful_fit(&collector, &config);
    assert_eq!(fit.scale_mode, ScaleMode::Shrunk, "{diagnostics:#?}");
    assert!((0.01..=0.04).contains(&fit.off_pivot_rms_m), "{fit:#?}");
    assert!(diagnostics.scale_se.unwrap() > 0.04, "{diagnostics:#?}");
    assert!(diagnostics.scale_weight.unwrap() < 0.3, "{diagnostics:#?}");
    let initial = diagnostics.estimated_scale.unwrap() - 1.0;
    let shrunk = fit.calibration.scale - 1.0;
    assert!(
        initial.abs() > 1e-6,
        "the synthetic fixture needs a measurable scale bias"
    );
    assert_eq!(initial.signum(), shrunk.signum());
    assert!(shrunk.abs() < initial.abs() * 0.3);
    assert_frozen_posterior(fit, &diagnostics, &config);
}

#[test]
fn shrinking_does_not_rescue_a_precise_out_of_range_scale() {
    let config = config();
    let collector = replay(Motion::high_information(0.80), &config);
    let (outcome, diagnostics) = collector.fit(&config);
    assert_eq!(outcome, Err(FitError::ScaleOutOfRange), "{diagnostics:#?}");
    let fit = diagnostics.fit.unwrap();
    assert_eq!(fit.scale_mode, ScaleMode::Shrunk);
    assert!(fit.calibration.scale < config.min_scale);
    assert_frozen_posterior(fit, &diagnostics, &config);
}

#[test]
fn a_weak_initial_out_of_range_estimate_is_judged_after_shrinking() {
    let config = config();
    let motion = Motion {
        scale: 0.85,
        follows_arm: true,
        wrist_rad: 1.7_f64.to_radians(),
        // Keep enough slow error to reduce confidence without moving the free
        // estimate back inside the accepted scale range before shrinkage.
        slow_scale_error: 0.03,
        white_noise_m: 0.0015,
    };
    let collector = replay(motion, &config);
    let (fit, diagnostics) = successful_fit(&collector, &config);
    assert!(
        diagnostics.estimated_scale.unwrap() < config.min_scale,
        "{diagnostics:#?}"
    );
    assert_eq!(fit.scale_mode, ScaleMode::Shrunk);
    assert!((config.min_scale..=config.max_scale).contains(&fit.calibration.scale));
    assert_frozen_posterior(fit, &diagnostics, &config);
}

#[test]
fn configured_unobservable_and_unestimable_scales_keep_the_fixed_fallbacks() {
    let default = config();
    let forced = FigureEightConfig {
        fix_scale: true,
        ..default.clone()
    };
    let collector = replay(Motion::high_information(1.0), &forced);
    let (fit, diagnostics) = successful_fit(&collector, &forced);
    assert_eq!(fit.scale_mode, ScaleMode::FixedByConfig);
    assert_eq!(fit.calibration.scale, 1.0);
    assert_eq!(diagnostics.scale_weight, None);

    let pivot = Motion {
        follows_arm: true,
        wrist_rad: 0.0,
        white_noise_m: 0.0,
        ..Motion::high_information(1.0)
    };
    let collector = replay(pivot, &default);
    let (fit, diagnostics) = successful_fit(&collector, &default);
    assert_eq!(fit.scale_mode, ScaleMode::FixedUnobservable);
    assert!(fit.off_pivot_rms_m < 0.01);
    assert_eq!(fit.calibration.scale, 1.0);
    assert_eq!(diagnostics.scale_weight, None);

    let unestimable = FigureEightConfig {
        scale_jackknife_blocks: usize::MAX,
        ..default
    };
    let collector = replay(Motion::high_information(1.0), &unestimable);
    let (fit, diagnostics) = successful_fit(&collector, &unestimable);
    assert_eq!(fit.scale_mode, ScaleMode::FixedImprecise);
    assert_eq!(fit.calibration.scale, 1.0);
    assert_eq!(diagnostics.scale_se, None);
}
