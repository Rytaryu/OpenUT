use std::f64::consts::{PI, TAU};
use std::time::Duration;

use openut_space::calib::{
    FigureEightCollector, FigureEightConfig, FigureEightDiagnostics, FigureEightFit, FitError,
    ScaleMode, TimedSample,
};
use openut_space::{AxisMap, Pose, Quat, Vec3};

const START: Duration = Duration::from_secs(10);
const YAW: f64 = 37.0 * PI / 180.0;
const TRANSLATION: Vec3 = Vec3::new(-0.34, 0.42, 0.22);
const LEVER: Vec3 = Vec3::new(0.04, -0.025, -0.027);

fn pitch(angle: f64) -> Quat {
    let (sin, cos) = (angle * 0.5).sin_cos();
    Quat::new(cos, sin, 0.0, 0.0)
}

fn roll(angle: f64) -> Quat {
    let (sin, cos) = (angle * 0.5).sin_cos();
    Quat::new(cos, 0.0, 0.0, sin)
}

#[derive(Clone, Copy)]
struct Motion {
    scale: f64,
    white_noise_m: f64,
    slow_scale_error: f64,
    wrist_wobble_rad: f64,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            scale: 0.98,
            white_noise_m: 0.0015,
            slow_scale_error: 0.0,
            wrist_wobble_rad: 3.0_f64.to_radians(),
        }
    }
}

impl Motion {
    fn tracker(self, seconds: f64) -> Pose {
        let phase = seconds * TAU / 3.0;
        let x = 0.25 * phase.sin();
        let y = 0.15 * (2.0 * phase).sin();
        let radius = 0.55_f64;
        let position = Vec3::new(x, y, -(radius.powi(2) - x * x - y * y).sqrt());
        let pointing = position * radius.recip();
        // The forearm follows the figure eight without deliberate wrist turns.
        let forearm = Quat::new(1.0 - pointing.z, pointing.y, -pointing.x, 0.0)
            .normalized()
            .unwrap();
        let wobble = Quat::yaw(self.wrist_wobble_rad * (23.1 * seconds).sin())
            * pitch(self.wrist_wobble_rad * (31.7 * seconds + 0.4).sin())
            * roll(self.wrist_wobble_rad * (29.3 * seconds + 0.7).cos());
        Pose {
            position,
            rotation: forearm * wobble,
        }
    }

    fn controller(self, seconds: f64) -> Pose {
        let tracker = self.tracker(seconds);
        let yaw = Quat::yaw(YAW);
        // A two-second drift along the trajectory changes the apparent scale
        // locally while leaving its physical ground-truth scale unchanged.
        let slow = yaw.rotate(tracker.position - Vec3::new(0.0, 0.0, -0.55))
            * (self.slow_scale_error * (PI * seconds + 1.5).sin());
        Pose {
            position: yaw.rotate(tracker.position + tracker.rotation.rotate(LEVER)) * self.scale
                + TRANSLATION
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

    fn perturb_position(&mut self, mut pose: Pose, amplitude: f64) -> Pose {
        let vector = Vec3::new(self.value(), self.value(), self.value());
        pose.position = pose.position + vector * (amplitude / vector.norm());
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
            let pose = tracker_noise.perturb_position(
                motion.tracker(tracker_ms as f64 / 1_000.0),
                motion.white_noise_m,
            );
            assert!(collector.add_tracker(
                1,
                TimedSample {
                    at: START + Duration::from_millis(tracker_ms),
                    pose,
                },
            ));
            tracker_ms += 8;
        }
        let pose = controller_noise.perturb_position(
            motion.controller(elapsed.as_secs_f64()),
            motion.white_noise_m,
        );
        assert!(collector.add_controller(2, TimedSample { at: now, pose }));
        ready |= collector.update(now, config).ready;
    }
    assert!(
        ready,
        "synthetic trajectory must pass normal readiness gates"
    );
    assert!(collector.lock_pair());
    collector.flush_mature_fit_samples(config);
    collector
}

fn config() -> FigureEightConfig {
    FigureEightConfig {
        scale_method: openut_space::calib::ScaleMethod::Joint,
        max_offset_ms: 50,
        // Retain CA-2's bounds and discrete precision fallback as a regression.
        min_scale: 0.9,
        max_scale: 1.1,
        scale_prior_sd: 0.0,
        ..FigureEightConfig::default()
    }
}

fn successful_fit(
    collector: &FigureEightCollector,
    config: &FigureEightConfig,
) -> (FigureEightFit, FigureEightDiagnostics) {
    let (result, diagnostics) = collector.fit(config);
    let fit = result.unwrap_or_else(|error| panic!("{error:?}: {diagnostics:#?}"));
    assert_eq!(fit.axis_map, AxisMap::IDENTITY);
    (fit, diagnostics)
}

#[test]
fn white_position_noise_keeps_a_precise_scale_estimate() {
    let config = config();
    let motion = Motion::default();
    let collector = replay(motion, &config);
    let (fit, diagnostics) = successful_fit(&collector, &config);
    assert_eq!(fit.scale_mode, ScaleMode::Estimated, "{diagnostics:#?}");
    assert!((0.01..0.08).contains(&fit.off_pivot_rms_m), "{fit:#?}");
    assert!(
        (fit.calibration.scale / motion.scale - 1.0).abs() < 0.01,
        "{fit:#?}"
    );
    let standard_error = diagnostics
        .scale_se
        .expect("estimated scale has a jackknife SE");
    assert!(standard_error <= config.scale_se_max, "{diagnostics:#?}");
    assert_eq!(diagnostics.estimated_scale, None);
}

#[test]
fn a_precise_out_of_range_scale_still_fails_the_range_check() {
    let config = config();
    let motion = Motion {
        scale: 0.85,
        ..Motion::default()
    };
    let collector = replay(motion, &config);
    let (result, diagnostics) = collector.fit(&config);
    assert_eq!(result, Err(FitError::ScaleOutOfRange), "{diagnostics:#?}");
    let fit = diagnostics.fit.unwrap();
    assert_eq!(fit.scale_mode, ScaleMode::Estimated);
    assert!((fit.calibration.scale / motion.scale - 1.0).abs() < 0.01);
    assert!(diagnostics.scale_se.unwrap() <= config.scale_se_max);
    assert_eq!(diagnostics.estimated_scale, None);
}

#[test]
fn slow_position_errors_fix_an_imprecise_out_of_range_scale_instead_of_failing() {
    let config = config();
    let motion = Motion {
        scale: 0.85,
        slow_scale_error: 0.125,
        ..Motion::default()
    };
    let collector = replay(motion, &config);
    let (fit, diagnostics) = successful_fit(&collector, &config);
    assert_eq!(
        fit.scale_mode,
        ScaleMode::FixedImprecise,
        "{diagnostics:#?}"
    );
    assert_eq!(fit.calibration.scale, 1.0);
    assert!(
        diagnostics.scale_se.unwrap() > config.scale_se_max,
        "{diagnostics:#?}"
    );
    let estimate = diagnostics
        .estimated_scale
        .expect("pre-fix estimate is retained");
    assert!(estimate.is_finite() && estimate > 0.0 && estimate < config.min_scale);
    assert!(fit.position_rms_m <= config.max_position_rms_m);
}

#[test]
fn noiseless_estimates_apply_scale_in_the_forward_direction() {
    let config = config();
    for scale in [0.96, 1.04] {
        let motion = Motion {
            scale,
            white_noise_m: 0.0,
            ..Motion::default()
        };
        let collector = replay(motion, &config);
        let (fit, diagnostics) = successful_fit(&collector, &config);
        assert_eq!(fit.scale_mode, ScaleMode::Estimated, "{diagnostics:#?}");
        assert!(
            (fit.calibration.scale / scale - 1.0).abs() < 0.004,
            "{fit:#?}"
        );
        for point in [Vec3::new(-0.5, 0.2, -0.8), Vec3::new(0.4, -0.3, -1.4)] {
            let expected = Quat::yaw(YAW).rotate(point) * scale + TRANSLATION;
            let actual = fit.calibration.apply(Pose {
                position: point,
                rotation: Quat::IDENTITY,
            });
            assert!((actual.position - expected).norm() < 0.005, "{fit:#?}");
        }
    }
}

#[test]
fn configured_or_unobservable_scale_is_fixed_without_a_jackknife_estimate() {
    let config = config();
    let forced = FigureEightConfig {
        fix_scale: true,
        ..config.clone()
    };
    let collector = replay(
        Motion {
            scale: 1.0,
            ..Motion::default()
        },
        &forced,
    );
    let (fit, diagnostics) = successful_fit(&collector, &forced);
    assert_eq!(fit.scale_mode, ScaleMode::FixedByConfig);
    assert_eq!(fit.calibration.scale, 1.0);
    assert_eq!(diagnostics.scale_se, None);
    assert_eq!(diagnostics.estimated_scale, None);

    let pivot = Motion {
        white_noise_m: 0.0,
        wrist_wobble_rad: 0.0,
        ..Motion::default()
    };
    let collector = replay(pivot, &config);
    let (fit, diagnostics) = successful_fit(&collector, &config);
    assert_eq!(
        fit.scale_mode,
        ScaleMode::FixedUnobservable,
        "{diagnostics:#?}"
    );
    assert!(fit.off_pivot_rms_m < config.scale_observability_min_m);
    assert_eq!(fit.calibration.scale, 1.0);
    assert_eq!(diagnostics.scale_se, None);
    assert_eq!(diagnostics.estimated_scale, None);
}
