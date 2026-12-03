use std::f64::consts::TAU;
use std::time::Duration;

use openut_space::calib::{
    FigureEightCollector, FigureEightConfig, FigureEightDiagnostics, FigureEightFit, ScaleMode,
    TimedSample,
};
use openut_space::{AxisMap, Pose, Quat, Vec3};

const START: Duration = Duration::from_secs(10);
const YAW: f64 = 0.43;
const TRANSLATION: Vec3 = Vec3::new(-0.34, 0.42, 0.22);

fn rotation_about(axis: Vec3, angle: f64) -> Quat {
    let (sin, cos) = (angle * 0.5).sin_cos();
    Quat::new(cos, axis.x * sin, axis.y * sin, axis.z * sin)
}

fn pitch(angle: f64) -> Quat {
    rotation_about(Vec3::new(1.0, 0.0, 0.0), angle)
}

fn roll(angle: f64) -> Quat {
    rotation_about(Vec3::new(0.0, 0.0, 1.0), angle)
}

#[derive(Clone, Copy, Debug)]
enum Motion {
    TwoAxes,
    OneAxis,
    Static,
}

impl Motion {
    fn rotation(self, seconds: f64) -> Quat {
        let amplitude = 20.0_f64.to_radians();
        match self {
            Self::TwoAxes => {
                pitch(amplitude * (1.7 * seconds).sin())
                    * roll(amplitude * (2.3 * seconds + 0.4).sin())
            }
            Self::OneAxis => pitch(amplitude * (1.7 * seconds).sin()),
            Self::Static => Quat::IDENTITY,
        }
    }
}

fn position(seconds: f64) -> Vec3 {
    let phase = seconds * TAU / 3.0;
    Vec3::new(
        0.36 * phase.sin(),
        1.0 + 0.20 * (2.0 * phase).sin(),
        -0.70 + 0.11 * (0.73 * phase + 0.4).cos(),
    )
}

fn config() -> FigureEightConfig {
    FigureEightConfig {
        max_offset_ms: 0,
        fine_offset_ms: 0,
        orientation_offset_ms: 0,
        ..FigureEightConfig::default()
    }
}

fn replay(
    motion: Motion,
    tilt: Quat,
    tilt_positions: bool,
    config: &FigureEightConfig,
) -> FigureEightCollector {
    let mut collector = FigureEightCollector::new(START);
    let yaw = Quat::yaw(YAW);
    let body = pitch(0.38) * roll(-0.27);
    let mut ready = false;
    for frame in 0..=480_u64 {
        let elapsed = Duration::from_nanos(frame * 1_000_000_000 / 30);
        let at = START + elapsed;
        let seconds = elapsed.as_secs_f64();
        let rotation = motion.rotation(seconds);
        let raw_position = position(seconds);
        assert!(collector.add_tracker(
            1,
            TimedSample {
                at,
                pose: Pose {
                    position: raw_position,
                    rotation,
                },
            },
        ));
        let mapped_position = yaw.rotate(raw_position);
        assert!(collector.add_controller(
            2,
            TimedSample {
                at,
                pose: Pose {
                    position: if tilt_positions {
                        tilt.rotate(mapped_position) + TRANSLATION
                    } else {
                        mapped_position + TRANSLATION
                    },
                    rotation: tilt * yaw * rotation * body,
                },
            },
        ));
        ready |= collector.update(at, config).ready;
    }
    assert!(ready, "{motion:?}: the unchanged readiness rules must pass");
    assert!(collector.lock_pair());
    collector.flush_mature_fit_samples(config);
    collector
}

fn fit(
    collector: &FigureEightCollector,
    config: &FigureEightConfig,
) -> (FigureEightFit, FigureEightDiagnostics) {
    let (result, diagnostics) = collector.fit(config);
    let result = result.unwrap_or_else(|error| panic!("{error:?}: {diagnostics:#?}"));
    assert_eq!(result.axis_map, AxisMap::IDENTITY);
    (result, diagnostics)
}

fn assert_finite_or_absent(diagnostics: &FigureEightDiagnostics) {
    for value in [
        diagnostics.tilt_deg,
        diagnostics.tilt_up_x,
        diagnostics.tilt_up_z,
        diagnostics.tilt_orientation_spread_rad,
        diagnostics.scale_tilt_removed,
    ] {
        assert!(value.is_none_or(f64::is_finite), "{diagnostics:#?}");
    }
}

#[test]
fn two_horizontal_axes_recover_the_known_one_degree_tilt_and_up_direction() {
    let config = config();
    // The unit axis has x and z components, so both reported up components
    // distinguish W from its inverse and from a transposed frame convention.
    let tilt = rotation_about(Vec3::new(0.6, 0.0, 0.8), 1.0_f64.to_radians());
    let collector = replay(Motion::TwoAxes, tilt, true, &config);
    let (_, diagnostics) = fit(&collector, &config);
    let expected_up = tilt.rotate(Vec3::new(0.0, 1.0, 0.0));
    assert!((diagnostics.tilt_deg.unwrap() - 1.0).abs() <= 0.01);
    assert!((diagnostics.tilt_up_x.unwrap() - expected_up.x).abs() <= 1e-6);
    assert!((diagnostics.tilt_up_z.unwrap() - expected_up.z).abs() <= 1e-6);
    assert!(diagnostics.tilt_orientation_spread_rad.unwrap() < 1e-5);
    assert!((diagnostics.scale_tilt_removed.unwrap() - 1.0).abs() < 1e-6);
    assert_finite_or_absent(&diagnostics);
}

#[test]
fn an_untilted_frame_reports_no_tilt_without_changing_the_known_transform_or_mode() {
    let config = config();
    let collector = replay(Motion::TwoAxes, Quat::IDENTITY, true, &config);
    let (result, diagnostics) = fit(&collector, &config);
    assert!(diagnostics.tilt_deg.unwrap() <= 0.01);
    assert!(diagnostics.tilt_up_x.unwrap().abs() <= 1e-6);
    assert!(diagnostics.tilt_up_z.unwrap().abs() <= 1e-6);
    assert!((diagnostics.scale_tilt_removed.unwrap() - 1.0).abs() < 1e-6);
    assert_eq!(result.scale_mode, ScaleMode::Shrunk);
    assert_eq!(diagnostics.scale_mode, Some(ScaleMode::Shrunk));
    assert_eq!(result.offset_ms, 0);
    assert!((result.calibration.yaw_rad - YAW).abs() < 1e-7);
    assert!((result.calibration.scale - 1.0).abs() < 1e-9);
    assert!((result.calibration.translation - TRANSLATION).norm() < 1e-7);
    assert_finite_or_absent(&diagnostics);
}

#[test]
fn a_diagnostic_tilt_does_not_change_a_position_only_calibration() {
    let mut config = config();
    config.theta_orientation_weight = 0.0;
    let flat = replay(Motion::TwoAxes, Quat::IDENTITY, false, &config);
    let tilt = rotation_about(Vec3::new(0.6, 0.0, 0.8), 1.0_f64.to_radians());
    let tilted = replay(Motion::TwoAxes, tilt, false, &config);
    let (baseline, _) = fit(&flat, &config);
    let (result, diagnostics) = fit(&tilted, &config);
    // Only controller orientation changes. Position-only fitting must retain
    // the same public calibration even though the new tilt evidence is nonzero.
    assert_eq!(result.calibration, baseline.calibration);
    assert_eq!(result.scale_mode, baseline.scale_mode);
    assert_eq!(result.axis_map, baseline.axis_map);
    assert_eq!(result.offset_ms, baseline.offset_ms);
    assert_eq!(result.sample_count, baseline.sample_count);
    assert_eq!(result.position_rms_m, baseline.position_rms_m);
    assert_eq!(result.lever_arm_m, baseline.lever_arm_m);
    assert!((diagnostics.tilt_deg.unwrap() - 1.0).abs() <= 0.01);
    assert_finite_or_absent(&diagnostics);
}

#[test]
fn one_axis_and_static_orientations_never_emit_nonfinite_tilt_evidence() {
    let config = config();
    let tilt = rotation_about(Vec3::new(0.6, 0.0, 0.8), 1.0_f64.to_radians());
    for motion in [Motion::OneAxis, Motion::Static] {
        let collector = replay(motion, tilt, true, &config);
        let (_, diagnostics) = fit(&collector, &config);
        assert_finite_or_absent(&diagnostics);
    }
}

#[test]
fn an_incomplete_collection_keeps_all_tilt_fields_absent() {
    let config = config();
    let mut collector = FigureEightCollector::new(START);
    for frame in 0..2 {
        let at = START + Duration::from_millis(frame * 33);
        let sample = TimedSample {
            at,
            pose: Pose {
                position: position(frame as f64 * 0.033),
                rotation: Motion::TwoAxes.rotation(frame as f64 * 0.033),
            },
        };
        assert!(collector.add_tracker(1, sample));
        assert!(collector.add_controller(2, sample));
        collector.update(at, &config);
    }
    let (result, diagnostics) = collector.fit(&config);
    assert!(result.is_err());
    assert_eq!(diagnostics.tilt_deg, None);
    assert_eq!(diagnostics.tilt_up_x, None);
    assert_eq!(diagnostics.tilt_up_z, None);
    assert_eq!(diagnostics.tilt_orientation_spread_rad, None);
    assert_eq!(diagnostics.scale_tilt_removed, None);
}
