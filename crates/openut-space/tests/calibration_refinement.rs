use std::f64::consts::{PI, TAU};
use std::time::Duration;

use openut_space::calib::{
    FigureEightCollector, FigureEightConfig, FigureEightDiagnostics, FigureEightFit,
};
use openut_space::{AxisMap, Pose, Quat, Vec3};

const START: Duration = Duration::from_secs(10);
const YAW: f64 = 37.0 * PI / 180.0;
const SCALE: f64 = 0.98;
const TRANSLATION: Vec3 = Vec3::new(-0.34, 0.42, 0.22);

fn pitch(angle: f64) -> Quat {
    let (sin, cos) = (angle * 0.5).sin_cos();
    Quat::new(cos, sin, 0.0, 0.0)
}

fn roll(angle: f64) -> Quat {
    let (sin, cos) = (angle * 0.5).sin_cos();
    Quat::new(cos, 0.0, 0.0, sin)
}

fn position(seconds: f64) -> Vec3 {
    let phase = seconds * TAU / 3.0;
    Vec3::new(
        0.36 * phase.sin(),
        1.0 + 0.20 * (2.0 * phase).sin(),
        -0.70 + 0.11 * (0.73 * phase + 0.4).cos(),
    )
}

fn rotation(seconds: f64, constant_orientation: bool) -> Quat {
    if constant_orientation {
        return Quat::IDENTITY;
    }
    pitch(0.35 * (1.7 * seconds).sin())
        * roll(0.35 * (2.1 * seconds + 0.4).sin())
        * Quat::yaw(0.17 * (0.9 * seconds).sin())
}

/// Samples share one clock. A positive offset means the tracker value at
/// controller_time - offset describes the controller's current physical pose.
fn replay(
    position_offset_ms: i32,
    orientation_offset_ms: i32,
    constant_orientation: bool,
    lever: Vec3,
    config: &FigureEightConfig,
) -> FigureEightCollector {
    let mut collector = FigureEightCollector::new(START);
    let mut tracker_ms = 0_u64;
    let mut ready = false;
    for frame in 0..=480_u64 {
        let elapsed = Duration::from_nanos(frame * 1_000_000_000 / 30);
        let now = START + elapsed;
        while u128::from(tracker_ms) <= elapsed.as_millis() {
            let seconds = tracker_ms as f64 / 1_000.0;
            let pose = Pose {
                position: position(seconds + f64::from(position_offset_ms) / 1_000.0),
                rotation: rotation(
                    seconds + f64::from(orientation_offset_ms) / 1_000.0,
                    constant_orientation,
                ),
            };
            assert!(collector.add_tracker(
                1,
                openut_space::calib::TimedSample {
                    at: START + Duration::from_millis(tracker_ms),
                    pose,
                },
            ));
            tracker_ms += 2;
        }

        let seconds = elapsed.as_secs_f64();
        let raw_rotation = rotation(seconds, constant_orientation);
        let yaw = Quat::yaw(YAW);
        let controller = Pose {
            position: yaw.rotate(position(seconds) + raw_rotation.rotate(lever)) * SCALE
                + TRANSLATION,
            rotation: yaw * raw_rotation * pitch(0.38) * roll(-0.27),
        };
        assert!(collector.add_controller(
            2,
            openut_space::calib::TimedSample {
                at: now,
                pose: controller,
            },
        ));
        ready |= collector.update(now, config).ready;
    }
    assert!(
        ready,
        "synthetic trajectory must reach the normal readiness gates"
    );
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

fn config() -> FigureEightConfig {
    FigureEightConfig {
        scale_method: openut_space::calib::ScaleMethod::Joint,
        max_offset_ms: 50,
        ..FigureEightConfig::default()
    }
}

#[test]
fn noiseless_yaw_is_recovered_for_position_only_and_joint_weights() {
    let mut config = config();
    let collector = replay(0, 0, false, Vec3::new(0.04, -0.025, -0.027), &config);
    for weight in [0.0, 3.0, 1_000.0] {
        config.theta_orientation_weight = weight;
        let (fit, diagnostics) = fit(&collector, &config);
        assert!(
            (fit.calibration.yaw_rad - YAW).abs() <= 0.05_f64.to_radians(),
            "weight {weight}: {fit:#?} {diagnostics:#?}",
        );
        let refinement = diagnostics.refinement.expect("successful fit was refined");
        assert_eq!(refinement.theta_orientation_weight, weight);
    }
}

#[test]
fn constant_hand_orientation_does_not_pull_the_position_yaw() {
    let mut config = config();
    let collector = replay(0, 0, true, Vec3::new(0.04, -0.025, -0.027), &config);
    config.theta_orientation_weight = 0.0;
    let (position, _) = fit(&collector, &config);
    config.theta_orientation_weight = 3.0;
    let (joint, diagnostics) = fit(&collector, &config);
    let refinement = diagnostics.refinement.unwrap();
    assert_eq!(
        refinement.orientation_offset_ms,
        refinement.position_offset_ms
    );
    assert!(
        (position.calibration.yaw_rad - joint.calibration.yaw_rad).abs() <= 0.1_f64.to_radians(),
        "position {position:#?}; joint {joint:#?}",
    );
    assert!((position.calibration.yaw_rad - YAW).abs() <= 0.05_f64.to_radians());
}

#[test]
fn position_and_orientation_offsets_are_refined_separately_between_coarse_grid_points() {
    let config = config();
    for (position_offset, orientation_offset) in [(7, 2), (12, 12), (-7, -2), (-12, -12)] {
        // Zero lever keeps this fixture's independently delayed channels exact.
        let collector = replay(
            position_offset,
            orientation_offset,
            false,
            Vec3::ZERO,
            &config,
        );
        let (fit, diagnostics) = fit(&collector, &config);
        let refinement = diagnostics.refinement.expect("successful fit was refined");
        assert!(
            (refinement.position_offset_ms - position_offset).abs() <= 1,
            "expected position {position_offset} ms: {refinement:#?}",
        );
        assert!(
            (refinement.orientation_offset_ms - orientation_offset).abs() <= 1,
            "expected orientation {orientation_offset} ms: {refinement:#?}",
        );
        assert_eq!(fit.offset_ms, refinement.position_offset_ms);
        assert!((fit.calibration.yaw_rad - YAW).abs() <= 0.05_f64.to_radians());
    }
}
