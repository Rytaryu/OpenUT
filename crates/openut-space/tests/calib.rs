use std::collections::BTreeSet;
use std::f64::consts::{PI, TAU};
use std::time::Duration;

use openut_space::calib::{
    CalibrationConfig, CalibrationError, CalibrationResult, CalibrationStage, Collector,
    TimedSample,
};
use openut_space::{AxisMap, Mat3, Pose, Quat, Vec3};

const TRACKER: u32 = 7;
const CONTROLLER: u32 = 41;
const START: Duration = Duration::from_secs(10);
const NOW: Duration = Duration::from_secs(18);
const SAMPLE_COUNT: u32 = 150;
const SAMPLE_STEP_MS: u32 = 32;
const FIRST_CONTROLLER_MS: u32 = 200;
const TRACKER_SAMPLE_PHASE_MS: u32 = 11;
const SEED: u32 = 0x3f25_b831;

#[derive(Clone, Copy)]
struct Rig {
    axes: AxisMap,
    yaw: f64,
    translation: Vec3,
    scale: f64,
    offset_ms: i32,
    grip_position: Vec3,
    grip_rotation: Quat,
}

impl Rig {
    fn new(axes: AxisMap) -> Self {
        Self {
            axes,
            yaw: 37.0_f64.to_radians(),
            translation: Vec3::new(-0.34, 0.42, 0.22),
            scale: 0.98,
            offset_ms: 45,
            grip_position: Vec3::new(0.06, -0.035, 0.027),
            grip_rotation: pitch(0.38) * roll(-0.27),
        }
    }

    fn controller(self, raw_tracker: Pose, grip_shift: Vec3) -> Pose {
        let mapped_position = self.axes.apply_position(raw_tracker.position);
        let mapped_rotation = self.axes.apply_rotation(raw_tracker.rotation);
        let yaw = Quat::yaw(self.yaw);
        let grip_position = mapped_rotation.rotate(self.grip_position + grip_shift);
        Pose {
            position: yaw.rotate(mapped_position + grip_position) * self.scale + self.translation,
            rotation: yaw * mapped_rotation * self.grip_rotation,
        }
    }

    fn with_equivalent_axes(self, axes: AxisMap) -> Self {
        let relative = axes.matrix() * self.axes.matrix().transpose();
        let turn = relative.rows[0][2].atan2(relative.rows[0][0]);
        let rotation = Quat::yaw(turn);
        Self {
            axes,
            yaw: self.yaw - turn,
            grip_position: rotation.rotate(self.grip_position),
            grip_rotation: rotation * self.grip_rotation,
            ..self
        }
    }

    fn effective_axes(self) -> Mat3 {
        Quat::yaw(self.yaw).to_matrix() * self.axes.matrix()
    }
}

#[derive(Clone, Copy)]
enum Motion {
    WristTurns,
    TranslationOnly,
    OneAxis,
    RotationOnly,
    Independent,
    GripSlip,
}

fn pitch(angle: f64) -> Quat {
    let (sin, cos) = (angle * 0.5).sin_cos();
    Quat::new(cos, sin, 0.0, 0.0)
}

fn roll(angle: f64) -> Quat {
    let (sin, cos) = (angle * 0.5).sin_cos();
    Quat::new(cos, 0.0, 0.0, sin)
}

fn tracker_pose(t: f64, motion: Motion) -> Pose {
    let figure_eight = t * TAU / 3.2;
    let position = if matches!(motion, Motion::RotationOnly) {
        Vec3::ZERO
    } else {
        Vec3::new(
            0.42 * figure_eight.sin(),
            1.05 + 0.16 * (1.2 * t + 0.3).sin(),
            0.35 * (2.0 * figure_eight).sin(),
        )
    };
    let yaw = Quat::yaw(0.66 * (1.2 * t).sin() + 0.24 * (4.3 * t).sin());
    let rotation = match motion {
        Motion::TranslationOnly => Quat::IDENTITY,
        Motion::OneAxis => yaw,
        _ => {
            yaw * pitch(0.83 * (2.28 * t).sin() + 0.22 * (3.4 * t).cos())
                * roll(0.68 * (1.6 * t + 0.4).sin() + 0.18 * (4.85 * t).sin())
        }
    };
    Pose { position, rotation }
}

fn independent_pose(t: f64, rate: f64) -> Pose {
    let phase = t * rate;
    Pose {
        position: Vec3::new(
            0.3 * phase.sin(),
            1.3 + 0.1 * (0.41 * phase).sin(),
            0.24 * phase.cos(),
        ),
        rotation: pitch(0.78 * phase.sin()) * roll(0.57 * (phase * 1.7 + 0.5).sin()),
    }
}

struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        2.0 * f64::from(self.0) / f64::from(u32::MAX) - 1.0
    }

    fn unit_vector(&mut self) -> Vec3 {
        let vector = Vec3::new(self.next(), self.next(), self.next());
        vector * vector.norm().recip()
    }

    fn apply(&mut self, pose: Pose) -> Pose {
        let position = pose.position + self.unit_vector() * 0.001;
        let axis = self.unit_vector();
        let (sin, cos) = (0.2_f64.to_radians() * 0.5).sin_cos();
        let perturbation = Quat::new(cos, axis.x * sin, axis.y * sin, axis.z * sin);
        Pose {
            position,
            rotation: perturbation * pose.rotation,
        }
    }
}

fn collect(rig: Rig, motion: Motion, seed: Option<u32>, include_distractors: bool) -> Collector {
    let mut collector = Collector::new(START);
    let mut noise = seed.map(Noise);
    for index in 0..SAMPLE_COUNT {
        let controller_ms = FIRST_CONTROLLER_MS + index * SAMPLE_STEP_MS;
        // Sample the tracker on a different part of the cadence to require interpolation.
        let tracker_ms = controller_ms + TRACKER_SAMPLE_PHASE_MS;
        let controller_at = START + Duration::from_millis(u64::from(controller_ms));
        let tracker_at = START
            + Duration::from_millis(
                u64::try_from(i64::from(tracker_ms) - i64::from(rig.offset_ms)).unwrap(),
            );
        let controller_t = f64::from(controller_ms) / 1_000.0;
        let tracker_t = f64::from(tracker_ms) / 1_000.0;
        let mut raw = tracker_pose(tracker_t, motion);
        let mut controller = if matches!(motion, Motion::Independent) {
            independent_pose(controller_t, 6.2)
        } else {
            let grip_shift = if matches!(motion, Motion::GripSlip) && index >= SAMPLE_COUNT / 2 {
                Vec3::new(0.05, 0.0, 0.0)
            } else {
                Vec3::ZERO
            };
            rig.controller(tracker_pose(controller_t, motion), grip_shift)
        };
        if let Some(noise) = &mut noise {
            raw = noise.apply(raw);
            controller = noise.apply(controller);
        }
        collector.add_tracker(
            TRACKER,
            TimedSample {
                at: tracker_at,
                pose: raw,
            },
        );
        collector.add_controller(
            CONTROLLER,
            TimedSample {
                at: controller_at,
                pose: controller,
            },
        );

        if include_distractors {
            for (id, rate) in [(1, 4.4), (3, 7.1)] {
                collector.add_tracker(
                    id,
                    TimedSample {
                        at: tracker_at,
                        pose: independent_pose(tracker_t, rate),
                    },
                );
            }
            collector.add_controller(
                12,
                TimedSample {
                    at: controller_at,
                    pose: independent_pose(controller_t, 5.5),
                },
            );
        }
    }
    collector
}

fn angle_between(actual: Mat3, expected: Mat3) -> f64 {
    let difference = actual * expected.transpose();
    let rows = difference.rows;
    let trace = rows[0][0] + rows[1][1] + rows[2][2];
    ((trace - 1.0) * 0.5).clamp(-1.0, 1.0).acos()
}

fn assert_recovers_rig(result: &CalibrationResult, rig: Rig) {
    assert_eq!(
        result.axis_map,
        rig.axes.group().representative(),
        "{result:#?}"
    );
    let fitted = result.calibration;
    assert!(fitted.yaw_rad > -PI && fitted.yaw_rad <= PI, "{result:#?}");
    let actual = Quat::yaw(fitted.yaw_rad).to_matrix() * result.axis_map.matrix();
    assert!(
        angle_between(actual, rig.effective_axes()) <= 0.5_f64.to_radians(),
        "{result:#?}"
    );
    assert!(
        (fitted.translation - rig.translation).norm() <= 0.01,
        "{result:#?}"
    );
    assert!(
        (fitted.scale / rig.scale - 1.0).abs() <= 0.005,
        "{result:#?}"
    );
    assert!(
        (result.offset_ms - rig.offset_ms).abs() <= 10,
        "{result:#?}"
    );
    assert!(
        result.axis_residual_ratio.is_some_and(|ratio| ratio >= 1.5),
        "{result:#?}"
    );
}

#[test]
fn solves_the_rigid_transform_from_noisy_raw_axes() {
    let rig = Rig::new("-y+z+x".parse().unwrap());
    let collector = collect(rig, Motion::WristTurns, Some(SEED), false);
    let result = collector
        .calibrate(NOW, &CalibrationConfig::default())
        .unwrap();
    assert_recovers_rig(&result, rig);
}

#[test]
fn equivalent_quarter_turn_maps_recover_the_same_canonical_transform() {
    let rig = Rig::new("+x+z+y".parse().unwrap());
    let group = rig.axes.group();
    assert_eq!(rig.axes, group.representative());
    let reference = collect(rig, Motion::WristTurns, Some(SEED), false)
        .calibrate(NOW, &CalibrationConfig::default())
        .unwrap();
    let mut count = 0;
    for axes in AxisMap::all().filter(|axes| axes.group() == group) {
        let equivalent = rig.with_equivalent_axes(axes);
        let result = collect(equivalent, Motion::WristTurns, Some(SEED ^ count), false)
            .calibrate(NOW, &CalibrationConfig::default())
            .unwrap();
        assert_recovers_rig(&result, equivalent);
        let expected = reference.calibration;
        let actual = result.calibration;
        assert_eq!(result.axis_map, reference.axis_map);
        assert!(
            (actual.yaw_rad - expected.yaw_rad).abs() <= 0.5_f64.to_radians(),
            "{axes}"
        );
        assert!(
            (actual.translation - expected.translation).norm() <= 0.01,
            "{axes}"
        );
        assert!(
            (actual.scale / expected.scale - 1.0).abs() <= 0.005,
            "{axes}"
        );
        count += 1;
    }
    assert_eq!(count, 4);
}

#[test]
fn finds_the_correct_group_among_all_twelve_representatives() {
    let groups: BTreeSet<_> = AxisMap::all().map(AxisMap::group).collect();
    assert_eq!(groups.len(), 12);
    for group in groups {
        let rig = Rig::new(group.representative());
        let result = collect(rig, Motion::WristTurns, Some(SEED), false)
            .calibrate(NOW, &CalibrationConfig::default())
            .unwrap_or_else(|error| panic!("axis group {group:?}: {error:?}"));
        assert_eq!(result.axis_map, group.representative());
        assert!(result.calibration.scale > 0.0);
        assert_recovers_rig(&result, rig);
    }
}

#[test]
fn selects_the_one_rigid_pair_among_three_trackers_and_two_controllers() {
    let rig = Rig::new("+z+x+y".parse().unwrap());
    let collector = collect(rig, Motion::WristTurns, Some(SEED), true);
    let config = CalibrationConfig::default();
    let (result, diagnostics) = collector.calibrate_detailed(NOW, &config);
    assert_eq!(result, collector.calibrate(NOW, &config));
    let result = result.unwrap();
    assert_eq!((result.tracker, result.controller), (TRACKER, CONTROLLER));
    assert!(result.correlation >= 0.8);
    assert_recovers_rig(&result, rig);
    assert_eq!(diagnostics.stage, CalibrationStage::Success);
    assert_eq!(diagnostics.pairs.len(), 6);
    let selected = diagnostics
        .pairs
        .iter()
        .find(|pair| (pair.tracker, pair.controller) == (TRACKER, CONTROLLER))
        .unwrap();
    assert_eq!(selected.correlation, Some(result.correlation));
    assert_eq!(selected.offset_ms, Some(result.offset_ms));
    assert_eq!(selected.sample_count, result.sample_count);
    assert!(selected.sufficient_motion);
    let fit = diagnostics.fit.unwrap();
    assert_eq!(fit.axis_map, result.axis_map);
    assert_eq!(fit.position_rms_m, result.position_rms_m);
    assert_eq!(fit.orientation_spread_rad, result.orientation_spread_rad);
    assert_eq!(fit.vertical_axis_error, result.vertical_axis_error);
    assert_eq!(fit.scale, result.calibration.scale);
    assert_eq!(fit.axis_residual_ratio, result.axis_residual_ratio);
}

#[test]
fn selects_the_rigid_pair_over_four_highly_correlated_single_axis_samples() {
    let rig = Rig::new("-y+z+x".parse().unwrap());
    let config = CalibrationConfig::default();
    let mut collector = collect(rig, Motion::WristTurns, None, false);
    let reference = collector.calibrate(NOW, &config).unwrap();
    assert_eq!(
        (reference.tracker, reference.controller),
        (TRACKER, CONTROLLER)
    );
    assert!(reference.correlation < 1.0);

    let mut previous = None;
    let mut yaw = 0.0;
    for index in 0..4 {
        let millis = FIRST_CONTROLLER_MS + TRACKER_SAMPLE_PHASE_MS + index * SAMPLE_STEP_MS;
        let raw = tracker_pose(f64::from(millis) / 1_000.0, Motion::WristTurns);
        let rotation = raw.rotation.to_matrix();
        if let Some(previous) = previous {
            // Reproduce the raw tracker's angular speeds exactly, but around one axis.
            yaw += angle_between(rotation, previous);
        }
        collector.add_controller(
            99,
            TimedSample {
                at: START + Duration::from_millis(u64::from(millis)),
                pose: Pose {
                    position: Vec3::ZERO,
                    rotation: Quat::yaw(yaw),
                },
            },
        );
        previous = Some(rotation);
    }

    let selected = collector.calibrate(NOW, &config).unwrap();
    assert_eq!(selected, reference);
}

#[test]
fn rejects_translation_without_rotation_and_rotation_about_one_axis() {
    let rig = Rig::new(AxisMap::IDENTITY);
    for motion in [Motion::TranslationOnly, Motion::OneAxis] {
        let collector = collect(rig, motion, None, false);
        assert_eq!(
            collector
                .calibrate(NOW, &CalibrationConfig::default())
                .unwrap_err(),
            CalibrationError::MoreRotation
        );
        let (_, diagnostics) = collector.calibrate_detailed(NOW, &CalibrationConfig::default());
        assert_eq!(
            diagnostics.stage,
            CalibrationStage::InsufficientTrackerMotion
        );
        assert!(diagnostics.fit.is_none());
        let pairs = collector.pair_diagnostics(NOW, &CalibrationConfig::default());
        let [pair] = pairs.as_slice() else {
            panic!("expected one tracker–controller pair");
        };
        assert_eq!((pair.tracker, pair.controller), (TRACKER, CONTROLLER));
        assert!(!pair.sufficient_motion);
        if matches!(motion, Motion::OneAxis) {
            assert!(pair.correlation.is_some());
            assert!(pair.offset_ms.is_some());
            assert!(pair.sample_count > 0);
        }
    }
}

#[test]
fn distinguishes_independent_motion_grip_slip_and_out_of_range_scale() {
    let rig = Rig::new(AxisMap::IDENTITY);
    for (settings, motion, expected, stage) in [
        (
            rig,
            Motion::Independent,
            CalibrationError::Uncorrelated,
            CalibrationStage::Uncorrelated,
        ),
        (
            rig,
            Motion::GripSlip,
            CalibrationError::GripSlipped,
            CalibrationStage::GripSlipped,
        ),
        (
            Rig { scale: 1.2, ..rig },
            Motion::WristTurns,
            CalibrationError::ScaleOutOfRange,
            CalibrationStage::ScaleOutOfRange,
        ),
    ] {
        let collector = collect(settings, motion, None, false);
        let config = CalibrationConfig::default();
        let (result, diagnostics) = collector.calibrate_detailed(NOW, &config);
        assert_eq!(result, Err(expected));
        assert_eq!(diagnostics.stage, stage);
        let [pair] = diagnostics.pairs.as_slice() else {
            panic!("expected one tracker–controller pair");
        };
        assert_eq!((pair.tracker, pair.controller), (TRACKER, CONTROLLER));
        assert!(pair.sample_count > 0);
        assert!(pair.offset_ms.is_some());
        if stage == CalibrationStage::Uncorrelated {
            assert!(
                pair.correlation
                    .is_some_and(|score| score < config.min_correlation)
            );
            assert!(diagnostics.fit.is_none());
        } else {
            let fit = diagnostics.fit.unwrap();
            assert!(pair.sufficient_motion);
            if stage == CalibrationStage::GripSlipped {
                assert!(
                    fit.position_rms_m > config.max_position_rms_m
                        || fit.orientation_spread_rad > config.max_orientation_spread_rad
                );
            } else {
                assert!(fit.scale > config.max_scale);
            }
        }
    }
}

#[test]
fn distinguishes_an_unsolved_fit_from_a_rejected_axis() {
    let rig = Rig::new(AxisMap::IDENTITY);
    // If the tracker never translates, the free-scale fit has a zero scale column.
    let collector = collect(rig, Motion::RotationOnly, None, false);
    let (result, diagnostics) = collector.calibrate_detailed(NOW, &CalibrationConfig::default());
    assert_eq!(result, Err(CalibrationError::MoreRotation));
    assert_eq!(diagnostics.stage, CalibrationStage::AxisSolveFailed);
    assert!(diagnostics.pairs[0].sufficient_motion);
    assert!(diagnostics.fit.is_none());

    let rejected = CalibrationConfig {
        min_axis_residual_ratio: f64::MAX,
        ..CalibrationConfig::default()
    };
    let collector = collect(rig, Motion::WristTurns, Some(SEED), false);
    let (result, diagnostics) = collector.calibrate_detailed(NOW, &rejected);
    assert_eq!(result, Err(CalibrationError::AxisMismatch));
    assert_eq!(diagnostics.stage, CalibrationStage::AxisMismatch);
    assert!(diagnostics.pairs[0].sufficient_motion);
    assert!(
        diagnostics
            .fit
            .unwrap()
            .axis_residual_ratio
            .is_some_and(|ratio| ratio < rejected.min_axis_residual_ratio)
    );
}

#[test]
fn reports_a_correlated_overlap_that_does_not_cover_both_axes() {
    let mut collector = Collector::new(START);
    for (millis, rotation) in [
        (0, Quat::IDENTITY),
        (20, Quat::yaw(0.05)),
        (40, Quat::yaw(0.2)),
        (60, Quat::yaw(0.5)),
        (80, Quat::yaw(0.8)),
        (100, pitch(0.8)),
    ] {
        let sample = TimedSample {
            at: START + Duration::from_millis(millis),
            pose: Pose {
                position: Vec3::ZERO,
                rotation,
            },
        };
        collector.add_tracker(TRACKER, sample);
        if millis <= 60 {
            collector.add_controller(CONTROLLER, sample);
        }
    }
    let config = CalibrationConfig {
        max_offset_ms: 0,
        ..CalibrationConfig::default()
    };
    let (result, diagnostics) = collector.calibrate_detailed(NOW, &config);
    assert_eq!(result, Err(CalibrationError::MoreRotation));
    assert_eq!(
        diagnostics.stage,
        CalibrationStage::InsufficientPairedMotion
    );
    let [pair] = diagnostics.pairs.as_slice() else {
        panic!("expected one tracker–controller pair");
    };
    assert!(pair.correlation.is_some_and(|score| score > 0.99));
    assert_eq!(pair.offset_ms, Some(0));
    assert_eq!(pair.sample_count, 4);
    assert!(!pair.sufficient_motion);
    assert!(diagnostics.fit.is_none());
}

#[test]
fn reports_collection_counts_gaps_and_first_motion_milestones_at_the_cutoff() {
    let mut collector = Collector::new(START);
    let sample = |millis, rotation| TimedSample {
        at: START + Duration::from_millis(millis),
        pose: Pose {
            position: Vec3::ZERO,
            rotation,
        },
    };
    for (millis, rotation) in [
        (1, Quat::IDENTITY),
        (34, Quat::yaw(0.8)),
        (85, pitch(0.8)),
        (145, roll(0.8)),
    ] {
        collector.add_tracker(TRACKER, sample(millis, rotation));
    }
    for millis in [10, 60, 111, 127, 163] {
        collector.add_controller(CONTROLLER, sample(millis, Quat::IDENTITY));
    }

    let config = CalibrationConfig::default();
    let cutoff = START + Duration::from_millis(120);
    let diagnostics = collector.collection_diagnostics(cutoff, &config);
    let [tracker] = diagnostics.trackers.as_slice() else {
        panic!("expected one tracker stream");
    };
    assert_eq!(tracker.device, TRACKER);
    assert_eq!((tracker.sample_count, tracker.excessive_gaps), (3, 1));
    assert_eq!(tracker.one_axis_at, Some(Duration::from_millis(34)));
    assert_eq!(tracker.ready_at, Some(Duration::from_millis(85)));
    let [controller] = diagnostics.controllers.as_slice() else {
        panic!("expected one controller stream");
    };
    assert_eq!(controller.device, CONTROLLER);
    assert_eq!((controller.sample_count, controller.excessive_gaps), (3, 1));
    let (_, diagnostics) = collector.calibrate_detailed(cutoff, &config);
    assert_eq!(
        diagnostics.stage,
        CalibrationStage::MissingControllerSamples
    );
}

#[test]
fn insufficient_motion_times_out_at_twenty_seconds_of_supplied_time() {
    let rig = Rig::new(AxisMap::IDENTITY);
    let mut collector = Collector::new(START);
    for millis in (0_u32..20_000).step_by(SAMPLE_STEP_MS as usize) {
        let at = START + Duration::from_millis(u64::from(millis));
        let raw = tracker_pose(f64::from(millis) / 1000.0, Motion::TranslationOnly);
        collector.add_tracker(TRACKER, TimedSample { at, pose: raw });
        collector.add_controller(
            CONTROLLER,
            TimedSample {
                at,
                pose: rig.controller(raw, Vec3::ZERO),
            },
        );
    }
    let deadline = START + Duration::from_secs(20);
    let config = CalibrationConfig::default();
    let before = deadline - Duration::from_millis(1);
    assert_eq!(
        collector.calibrate(before, &config).unwrap_err(),
        CalibrationError::MoreRotation
    );
    assert_eq!(
        collector.calibrate(deadline, &config).unwrap_err(),
        CalibrationError::TimedOut
    );
}

#[test]
fn fixed_scale_is_exactly_one_and_identical_input_is_deterministic() {
    let rig = Rig {
        scale: 1.01,
        ..Rig::new("+y-z+x".parse().unwrap())
    };
    let config = CalibrationConfig {
        fix_scale: true,
        ..CalibrationConfig::default()
    };
    let collector = collect(rig, Motion::WristTurns, Some(SEED), false);
    let result = collector.calibrate(NOW, &config).unwrap();
    assert_eq!(result.calibration.scale, 1.0);
    assert_eq!(result.axis_map, rig.axes.group().representative());
    let repeated = collect(rig, Motion::WristTurns, Some(SEED), false);
    assert_eq!(repeated.calibrate(NOW, &config).unwrap(), result);
}

mod figure_eight {
    use super::*;
    use openut_space::calib::{
        CountProgress, FigureEightCollector, FigureEightConfig, FigureEightFit, FitError, ScaleMode,
    };

    const SHOULDER_M: f64 = 0.55;
    const LIFT_S: f64 = 1.0;
    const END_MS: u64 = 15_000;

    #[derive(Clone, Copy, Debug)]
    enum Path {
        Sphere,
        Vertical,
        Horizontal,
        Straight,
        Still,
    }

    #[derive(Clone, Copy)]
    struct Motion {
        path: Path,
        width: f64,
        height: f64,
        follow: f64,
        wobble: f64,
        slip: bool,
        tracker_stops: bool,
        white_position_noise: bool,
    }

    impl Default for Motion {
        fn default() -> Self {
            Self {
                path: Path::Sphere,
                width: 0.50,
                height: 0.30,
                follow: 1.0,
                wobble: 3.0_f64.to_radians(),
                slip: false,
                tracker_stops: false,
                white_position_noise: false,
            }
        }
    }

    impl Motion {
        fn mapped_pose(self, seconds: f64) -> Pose {
            let phase = (seconds - LIFT_S).max(0.0) * TAU / 3.0;
            let x = self.width * 0.5 * phase.sin();
            let y = if seconds < LIFT_S {
                -0.30 * (1.0 - seconds / LIFT_S).powi(2)
            } else {
                self.height * 0.5 * (2.0 * phase).sin()
            };
            let position = match self.path {
                Path::Sphere => Vec3::new(x, y, -(SHOULDER_M.powi(2) - x * x - y * y).sqrt()),
                Path::Vertical => Vec3::new(x, y, -SHOULDER_M),
                Path::Horizontal => Vec3::new(x, 0.0, -SHOULDER_M + y),
                Path::Straight => Vec3::new(0.2 * phase.sin(), 0.0, -SHOULDER_M),
                Path::Still => Vec3::new(0.0, 0.0, -SHOULDER_M),
            };
            let forearm = if matches!(self.path, Path::Sphere) {
                let pointing = position * SHOULDER_M.recip();
                // Shortest rotation from -Z to the shoulder-to-hand direction.
                let rotation = Quat::new(1.0 - pointing.z, pointing.y, -pointing.x, 0.0)
                    .normalized()
                    .unwrap();
                Quat::IDENTITY.slerp(rotation, self.follow).unwrap()
            } else {
                Quat::IDENTITY
            };
            let wobble = Quat::yaw(self.wobble * (23.1 * seconds).sin())
                * pitch(self.wobble * (31.7 * seconds + 0.4).sin())
                * roll(self.wobble * (29.3 * seconds + 0.7).cos());
            Pose {
                position,
                rotation: forearm * wobble,
            }
        }

        fn raw_pose(self, rig: Rig, seconds: f64) -> Pose {
            let mapped = self.mapped_pose(seconds);
            let inverse = rig.axes.inverse();
            Pose {
                position: inverse.apply_position(mapped.position),
                rotation: inverse.apply_rotation(mapped.rotation),
            }
        }
    }

    struct Replay {
        collector: FigureEightCollector,
        progress: CountProgress,
        first_figure_eight: Option<Duration>,
        ready_at: Option<Duration>,
        figure_eight_samples: usize,
        evaluated_samples: usize,
    }

    fn noise(pose: Pose, time: f64, phase: f64, seed: &mut Noise, white_position: bool) -> Pose {
        if white_position {
            return Pose {
                position: pose.position + seed.unit_vector() * 0.0015,
                ..pose
            };
        }
        let slow = Vec3::new(
            (2.1 * time + phase).sin(),
            (1.7 * time + phase).cos(),
            (1.9 * time + phase).sin(),
        );
        let angular_slow = 0.2_f64.to_radians() * (2.3 * time + phase).sin();
        let angular_fast = 0.03_f64.to_radians() * seed.next();
        Pose {
            position: pose.position + slow * 0.0015 + seed.unit_vector() * 0.0003,
            rotation: Quat::yaw(angular_slow) * roll(angular_fast) * pose.rotation,
        }
    }

    fn replay(
        rig: Rig,
        motion: Motion,
        config: &FigureEightConfig,
        seed: Option<u32>,
        distractors: bool,
        end_ms: u64,
    ) -> Replay {
        let mut collector = FigureEightCollector::new(START);
        let mut tracker_noise = seed.map(|value| Noise(value ^ 0xd234_0dc4));
        let mut controller_noise = seed.map(Noise);
        let mut raw_ms = 0;
        let mut progress = collector.update(START, config);
        let mut first_figure_eight = None;
        let mut ready_at = None;
        let mut last_sample = None;
        let mut figure_eight_samples = 0;
        let mut evaluated_samples = 0;

        for controller_frame in 0..=(end_ms * 30 / 1_000) {
            let elapsed = Duration::from_nanos(controller_frame * 1_000_000_000 / 30);
            let now = START + elapsed;
            let seconds = elapsed.as_secs_f64();
            while raw_ms <= elapsed.as_millis() as u64 {
                let at = START + Duration::from_millis(raw_ms);
                // The arrival timestamp is 40 ms later than the same motion.
                let observed_ms = i64::try_from(raw_ms).unwrap() + i64::from(rig.offset_ms);
                if observed_ms >= 0 {
                    let time = observed_ms as f64 / 1_000.0;
                    let mut raw =
                        motion.raw_pose(rig, if motion.tracker_stops { 0.0 } else { time });
                    if let Some(seed) = &mut tracker_noise {
                        raw = noise(raw, time, 0.6, seed, motion.white_position_noise);
                    }
                    assert!(collector.add_tracker(TRACKER, TimedSample { at, pose: raw }));
                    if distractors {
                        for (id, rate) in [(1, 4.4), (3, 7.1)] {
                            let pose = independent_pose(time, rate);
                            assert!(collector.add_tracker(id, TimedSample { at, pose }));
                        }
                    }
                }
                raw_ms += 8;
            }

            let slip = if motion.slip && seconds >= 6.0 {
                Vec3::new(0.05, 0.0, 0.0)
            } else {
                Vec3::ZERO
            };
            let mut controller = rig.controller(motion.raw_pose(rig, seconds), slip);
            if let Some(seed) = &mut controller_noise {
                controller = noise(controller, seconds, 1.9, seed, motion.white_position_noise);
            }
            assert!(collector.add_controller(
                CONTROLLER,
                TimedSample {
                    at: now,
                    pose: controller,
                }
            ));
            if distractors {
                assert!(collector.add_controller(
                    12,
                    TimedSample {
                        at: now,
                        pose: independent_pose(seconds, 5.5),
                    }
                ));
            }

            let next = collector.update(now, config);
            assert!(next.peak >= progress.peak);
            assert!(next.progress >= progress.progress);
            assert!(next.counted_ms >= progress.counted_ms);
            progress = next;
            if progress.ready {
                ready_at.get_or_insert(elapsed);
            }
            if let Some((at, conditions)) = collector.last_sample()
                && last_sample != Some(at)
            {
                last_sample = Some(at);
                if conditions.figure_eight() {
                    first_figure_eight.get_or_insert(at - START);
                }
                if at - START >= Duration::from_millis(2_500) {
                    evaluated_samples += 1;
                    figure_eight_samples += usize::from(conditions.figure_eight());
                }
            }
        }

        Replay {
            collector,
            progress,
            first_figure_eight,
            ready_at,
            figure_eight_samples,
            evaluated_samples,
        }
    }

    fn rig(axes: AxisMap) -> Rig {
        Rig {
            offset_ms: -40,
            grip_position: Vec3::new(0.04, -0.025, -0.027),
            ..Rig::new(axes)
        }
    }

    fn position_error(fit: FigureEightFit, rig: Rig, raw_position: Vec3) -> f64 {
        let expected = Quat::yaw(rig.yaw).rotate(rig.axes.apply_position(raw_position)) * rig.scale
            + rig.translation;
        let actual = Quat::yaw(fit.calibration.yaw_rad)
            .rotate(fit.axis_map.apply_position(raw_position))
            * fit.calibration.scale
            + fit.calibration.translation;
        (expected - actual).norm()
    }

    fn worst_position_error(fit: FigureEightFit, rig: Rig, motion: Motion) -> f64 {
        (0..=30).fold(0.0_f64, |error, i| {
            let time = LIFT_S + f64::from(i) / 10.0;
            error.max(position_error(
                fit,
                rig,
                motion.raw_pose(rig, time).position,
            ))
        })
    }

    fn fit(replay: &mut Replay, config: &FigureEightConfig) -> FigureEightFit {
        assert!(replay.progress.ready, "{:?}", replay.progress);
        assert!(replay.collector.lock_pair());
        let (result, diagnostics) = replay.collector.fit(config);
        result.unwrap_or_else(|error| panic!("{error:?}: {diagnostics:#?}"))
    }

    #[test]
    fn recognizes_figure_eight_motion_and_ignores_straights_stillness_and_unpaired_motion() {
        let config = FigureEightConfig::default();
        let rig = rig(AxisMap::IDENTITY);
        let replay = replay(rig, Motion::default(), &config, None, true, END_MS);
        let first = replay.first_figure_eight.expect("figure-eight samples");
        assert!(first >= Duration::from_secs(1));
        assert!(first <= Duration::from_millis(2_500), "{first:?}");
        assert!(replay.figure_eight_samples * 5 >= replay.evaluated_samples * 4);
        assert!(replay.ready_at.unwrap() <= Duration::from_millis(11_500));
        let chosen = replay.collector.pair().unwrap();
        assert_eq!((chosen.tracker, chosen.controller), (TRACKER, CONTROLLER));
        assert!((chosen.offset_ms + 40).abs() <= 10);

        for motion in [
            Motion {
                path: Path::Straight,
                ..Motion::default()
            },
            Motion {
                path: Path::Still,
                ..Motion::default()
            },
            Motion {
                tracker_stops: true,
                ..Motion::default()
            },
        ] {
            let excluded = self::replay(rig, motion, &config, None, false, END_MS);
            assert_eq!(excluded.first_figure_eight, None);
            assert_eq!(excluded.progress.peak, 0.0);
            assert!(!excluded.progress.ready);
        }

        let small = Motion {
            width: 0.20,
            height: 0.12,
            ..Motion::default()
        };
        let small = self::replay(rig, small, &config, None, false, END_MS);
        assert!(!small.progress.ready);
        assert!(small.progress.progress <= 98);
    }

    #[test]
    fn fits_noisy_horizontal_and_vertical_figure_eights_and_recovers_the_delay() {
        let config = FigureEightConfig {
            scale_prior_sd: 0.0,
            known_axis_group: None,
            ..FigureEightConfig::default()
        };
        for (axis, follow, width, height) in [
            ("+x+y+z", 0.0, 0.50, 0.30),
            ("+x-z+y", 0.5, 0.50, 0.30),
            ("-z+y+x", 1.0, 0.50, 0.30),
            ("+y+x+z", 1.0, 0.30, 0.50),
        ] {
            let rig = rig(axis.parse().unwrap());
            let motion = Motion {
                follow,
                width,
                height,
                ..Motion::default()
            };
            let mut replay = replay(rig, motion, &config, Some(SEED), false, END_MS);
            let result = fit(&mut replay, &config);
            assert_eq!(
                result.axis_map,
                rig.axes.group().representative(),
                "{axis}: {result:#?}"
            );
            assert_eq!(
                result.scale_mode,
                ScaleMode::Estimated,
                "{axis}: {result:#?}"
            );
            assert!((result.offset_ms + 40).abs() <= 5, "{axis}: {result:#?}");
            assert!(
                (result.calibration.scale / rig.scale - 1.0).abs() <= 0.02,
                "{axis}: {result:#?}"
            );
            assert!(
                worst_position_error(result, rig, motion) <= 0.02,
                "{axis}: {result:#?}"
            );
            assert!(
                result.axis_residual_ratio.is_some_and(|ratio| ratio >= 3.0),
                "{axis}: {result:#?}"
            );
        }
    }

    #[test]
    fn fits_yaw_across_the_half_turn_boundary_without_a_rotation_requirement() {
        let config = FigureEightConfig {
            scale_prior_sd: 0.0,
            ..FigureEightConfig::default()
        };
        let motion = Motion {
            follow: 0.5,
            ..Motion::default()
        };
        for degrees in [179.5_f64, -179.5] {
            let rig = Rig {
                yaw: degrees.to_radians(),
                ..rig(AxisMap::IDENTITY)
            };
            let mut replay = replay(rig, motion, &config, None, false, END_MS);
            let result = fit(&mut replay, &config);
            let estimated =
                Quat::yaw(result.calibration.yaw_rad).to_matrix() * result.axis_map.matrix();
            assert!(
                angle_between(estimated, rig.effective_axes()) < 0.1_f64.to_radians(),
                "{degrees}: {result:#?}"
            );
            assert!(
                (result.calibration.scale / rig.scale - 1.0).abs() <= 0.001,
                "{degrees}: {result:#?}"
            );
            assert!(
                worst_position_error(result, rig, motion) <= 0.001,
                "{degrees}: {result:#?}"
            );
        }
    }

    #[test]
    fn equivalent_axis_maps_recover_one_representative_and_the_same_yaw() {
        let config = FigureEightConfig::default();
        let rig = rig(AxisMap::IDENTITY);
        let motion = Motion {
            follow: 0.5,
            ..Motion::default()
        };
        for axes in AxisMap::all().filter(|axes| axes.group() == rig.axes.group()) {
            let equivalent = rig.with_equivalent_axes(axes);
            let mut replay = replay(equivalent, motion, &config, None, false, END_MS);
            let result = fit(&mut replay, &config);
            assert_eq!(result.axis_map, rig.axes);
            assert!((result.calibration.yaw_rad - rig.yaw).abs() < 0.1_f64.to_radians());
        }
    }

    #[test]
    fn translation_without_orientation_changes_can_determine_the_scale() {
        let rig = rig(AxisMap::IDENTITY);
        let motion = Motion {
            follow: 0.0,
            wobble: 0.0,
            ..Motion::default()
        };
        let config = FigureEightConfig {
            scale_prior_sd: 0.0,
            ..FigureEightConfig::default()
        };
        let mut replay = replay(rig, motion, &config, None, false, END_MS);
        let result = fit(&mut replay, &config);
        assert_eq!(result.scale_mode, ScaleMode::Estimated);
        assert!(result.off_pivot_rms_m >= config.scale_observability_min_m);
        assert!(worst_position_error(result, rig, motion) <= rig.grip_position.norm() + 0.01);
    }

    #[test]
    fn flattened_motion_uses_a_known_axis_group_and_rejects_a_conflicting_one() {
        let rig = rig(AxisMap::IDENTITY);
        for path in [Path::Vertical, Path::Horizontal] {
            let motion = Motion {
                path,
                follow: 0.0,
                wobble: 0.0,
                ..Motion::default()
            };
            let config = FigureEightConfig {
                known_axis_group: None,
                ..FigureEightConfig::default()
            };
            let mut replay = replay(rig, motion, &config, None, false, END_MS);
            assert!(replay.collector.lock_pair());
            let (unidentified, _) = replay.collector.fit(&config);
            assert_eq!(unidentified, Err(FitError::AxisMismatch), "{path:?}");

            let valid = FigureEightConfig {
                known_axis_group: Some(rig.axes.group()),
                ..config.clone()
            };
            let result = replay.collector.fit(&valid).0.unwrap();
            assert_eq!(result.axis_map, rig.axes);
            assert_eq!(result.axis_residual_ratio, Some(1.0));
            let point = motion.raw_pose(rig, 2.0).position
                + match path {
                    Path::Vertical => Vec3::new(0.0, 0.0, 0.10),
                    _ => Vec3::new(0.0, 0.10, 0.0),
                };
            assert!(position_error(result, rig, point) <= rig.grip_position.norm() + 0.01);

            let wrong = FigureEightConfig {
                known_axis_group: Some("+x+z+y".parse::<AxisMap>().unwrap().group()),
                max_orientation_spread_rad: 0.0,
                max_scale: 0.0,
                ..config
            };
            let (conflict, diagnostics) = replay.collector.fit(&wrong);
            assert_eq!(
                conflict,
                Err(FitError::AxisConflict),
                "{path:?}: {diagnostics:#?}"
            );
            assert!(diagnostics.known_axis_mismatch);
        }
    }

    #[test]
    fn rejects_a_slipping_grip_and_scale_outside_the_range() {
        // Keep the Joint final-fit quality and scale-range checks explicit.
        let config = FigureEightConfig {
            scale_method: openut_space::calib::ScaleMethod::Joint,
            ..FigureEightConfig::default()
        };
        let rig = rig(AxisMap::IDENTITY);
        let slip = Motion {
            slip: true,
            ..Motion::default()
        };
        let mut slipping = replay(rig, slip, &config, None, false, END_MS);
        assert!(slipping.collector.lock_pair());
        assert_eq!(
            slipping.collector.fit(&config).0,
            Err(FitError::GripSlipped)
        );

        let too_large = Rig { scale: 1.2, ..rig };
        let motion = Motion {
            follow: 0.0,
            ..Motion::default()
        };
        let mut scaled = replay(too_large, motion, &config, None, false, END_MS);
        assert!(scaled.collector.lock_pair());
        assert_eq!(
            scaled.collector.fit(&config).0,
            Err(FitError::ScaleOutOfRange)
        );
    }

    #[test]
    fn fixes_scale_for_a_motion_around_one_pivot_and_keeps_configured_scale_reproducible() {
        // Exercise the historical Joint limit independently of the live defaults.
        let config = FigureEightConfig {
            scale_method: openut_space::calib::ScaleMethod::Joint,
            max_scale: 1.1,
            scale_prior_sd: 0.0,
            known_axis_group: None,
            ..FigureEightConfig::default()
        };
        let motion = Motion {
            wobble: 0.0,
            ..Motion::default()
        };
        for (lever, expected_fit) in [(0.04, Ok(())), (0.08, Err(FitError::ScaleOutOfRange))] {
            let rig = Rig {
                scale: 1.0,
                grip_position: Vec3::new(0.0, 0.0, -lever),
                ..rig(AxisMap::IDENTITY)
            };
            let mut replay = replay(rig, motion, &config, None, false, END_MS);
            assert!(replay.collector.lock_pair());
            let (unknown_axis, diagnostics) = replay.collector.fit(&config);
            assert_eq!(unknown_axis, Err(FitError::AxisMismatch));
            assert_eq!(diagnostics.residual_ratio, Some(1.0));

            // At a pure pivot, -M can absorb the opposite radial position into the lever arm.
            // Fix the coordinate group to isolate whether this motion determines the scale.
            let known = FigureEightConfig {
                known_axis_group: Some(rig.axes.group()),
                ..config.clone()
            };
            let result = replay.collector.fit(&known).0.unwrap();
            assert_eq!(result.scale_mode, ScaleMode::FixedUnobservable);
            assert_eq!(result.calibration.scale, 1.0);
            assert!(result.off_pivot_rms_m < 0.0001, "{result:#?}");
            assert!(
                worst_position_error(result, rig, motion) < 0.0005,
                "{result:#?}"
            );
            assert!(position_error(result, rig, Vec3::new(0.0, 0.0, -1.0)) < 0.0005);

            let noisy = Motion {
                white_position_noise: true,
                ..motion
            };
            let mut noisy = self::replay(rig, noisy, &known, Some(SEED), false, END_MS);
            let estimate = fit(&mut noisy, &known);
            assert_eq!(estimate.scale_mode, ScaleMode::FixedUnobservable);
            assert!(worst_position_error(estimate, rig, motion) < 0.015);

            let forced = FigureEightConfig {
                scale_observability_min_m: 0.0,
                ..known
            };
            let (forced_result, forced_diagnostics) = replay.collector.fit(&forced);
            let estimate = forced_diagnostics.fit.unwrap();
            assert_eq!(estimate.scale_mode, ScaleMode::Estimated);
            assert!((estimate.calibration.scale - (1.0 + lever / SHOULDER_M)).abs() < 0.001);
            assert_eq!(forced_result.map(|_| ()), expected_fit);
        }

        let mismatched = Rig {
            scale: 0.95,
            grip_position: Vec3::new(0.0, 0.0, -0.04),
            ..rig(AxisMap::IDENTITY)
        };
        let known = FigureEightConfig {
            known_axis_group: Some(mismatched.axes.group()),
            ..config.clone()
        };
        let mut motion_only = replay(mismatched, motion, &known, None, false, END_MS);
        let result = fit(&mut motion_only, &known);
        assert_eq!(result.scale_mode, ScaleMode::FixedUnobservable);
        for radius in [0.55, 1.0] {
            let error = position_error(result, mismatched, Vec3::new(0.0, 0.0, -radius));
            assert!((error - 0.05 * radius).abs() < 0.001);
        }

        let mut wrist_wobble = replay(mismatched, Motion::default(), &known, None, false, END_MS);
        let result = fit(&mut wrist_wobble, &known);
        assert_eq!(result.scale_mode, ScaleMode::Estimated);
        assert!(result.off_pivot_rms_m >= 0.01);
        assert!((result.calibration.scale / 0.95 - 1.0).abs() < 0.01);

        let config = FigureEightConfig {
            fix_scale: true,
            ..config
        };
        let rig = Rig {
            scale: 1.0,
            ..rig(AxisMap::IDENTITY)
        };
        let motion = Motion::default();
        let mut first = replay(rig, motion, &config, Some(SEED), false, END_MS);
        let mut second = replay(rig, motion, &config, Some(SEED), false, END_MS);
        let result = fit(&mut first, &config);
        assert_eq!(result, fit(&mut second, &config));
        assert_eq!(result.scale_mode, ScaleMode::FixedByConfig);
        assert_eq!(result.calibration.scale, 1.0);
        assert!(result.off_pivot_rms_m >= 0.01, "{result:#?}");
    }
}
