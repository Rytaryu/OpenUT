use std::f64::consts::TAU;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use openut::calib_file;
use openut::calib_flow::{
    CalibrationFailure, CalibrationFlow, CalibrationFlowConfig, CalibrationHint, CalibrationPair,
    CalibrationRecord, CalibrationStatus, ControllerHand,
};
use openut::config::RunConfig;
use openut::run::pipeline::Pipeline;
use openut_bridge::{Packet, Payload, TrackingState};
use openut_dongle::decode::{DongleEvent, PoseSample};
use openut_dongle::record::TrackerLabel;
use openut_space::calib::{FigureEightCollector, FigureEightConfig, ScaleMode, TimedSample};
use openut_space::fingerprint::SpaceFingerprint;
use openut_space::{AxisMap, BodyOrigin, BodyRotation, Calibration, Pose, Quat, Vec3};

const CONTROLLER: u32 = 41;
const TRACKER: u32 = 17;
const START: Duration = Duration::from_secs(10);
const SOLVE_DELAY: Duration = Duration::from_secs(16);
const SOLVE_AT: Duration = START.saturating_add(SOLVE_DELAY);
const TIMESTAMP: u64 = 1_795_927_800;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("openut-calib-flow-{}-{id}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn calibration(&self) -> PathBuf {
        self.0.join("calibration.json")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Copy)]
struct Rig {
    axes: AxisMap,
    transform: Calibration,
    grip: Vec3,
}

impl Rig {
    fn new(axes: AxisMap) -> Self {
        Self {
            axes: axes.group().representative(),
            transform: Calibration::new(37.0_f64.to_radians(), Vec3::new(-0.34, 0.42, 0.22), 0.98),
            grip: Vec3::new(0.04, -0.025, -0.027),
        }
    }

    fn controller_pose(self, raw: Pose, grip_shift: Vec3) -> Pose {
        let tracker = expected_pose(raw, self.axes, self.transform);
        let grip_rotation = pitch(0.38) * roll(-0.27);
        Pose {
            position: tracker.position
                + tracker.rotation.rotate(self.grip + grip_shift) * self.transform.scale,
            rotation: tracker.rotation * grip_rotation,
        }
    }
}

#[derive(Clone, Copy)]
struct FigureEight {
    width: f64,
    height: f64,
    follow: f64,
    wobble: f64,
    flat: bool,
}

impl Default for FigureEight {
    fn default() -> Self {
        Self {
            width: 0.50,
            height: 0.30,
            follow: 1.0,
            wobble: 3.0_f64.to_radians(),
            flat: false,
        }
    }
}

impl FigureEight {
    fn raw_pose(self, rig: Rig, seconds: f64) -> Pose {
        // Same shoulder motion and lift as the K3-4 samples.
        const SHOULDER: f64 = 0.55;
        let phase = (seconds - 1.0).max(0.0) * TAU / 3.0;
        let x = self.width * 0.5 * phase.sin();
        let y = if seconds < 1.0 {
            -0.30 * (1.0 - seconds).powi(2)
        } else {
            self.height * 0.5 * (2.0 * phase).sin()
        };
        let position = if self.flat {
            Vec3::new(x, y, -SHOULDER)
        } else {
            Vec3::new(x, y, -(SHOULDER.powi(2) - x * x - y * y).sqrt())
        };
        let forearm = if self.flat {
            Quat::IDENTITY
        } else {
            let pointing = position * SHOULDER.recip();
            let rotation = Quat::new(1.0 - pointing.z, pointing.y, -pointing.x, 0.0)
                .normalized()
                .unwrap();
            Quat::IDENTITY.slerp(rotation, self.follow).unwrap()
        };
        let wobble = Quat::yaw(self.wobble * (23.1 * seconds).sin())
            * pitch(self.wobble * (31.7 * seconds + 0.4).sin())
            * roll(self.wobble * (29.3 * seconds + 0.7).cos());
        let inverse = rig.axes.inverse();
        Pose {
            position: inverse.apply_position(position),
            rotation: inverse.apply_rotation(forearm * wobble),
        }
    }
}

fn pitch(angle: f64) -> Quat {
    let (sin, cos) = (angle * 0.5).sin_cos();
    Quat::new(cos, sin, 0.0, 0.0)
}

fn roll(angle: f64) -> Quat {
    let (sin, cos) = (angle * 0.5).sin_cos();
    Quat::new(cos, 0.0, 0.0, sin)
}

fn tracker_pose(t: f64) -> Pose {
    // Same figure-eight and wrist turns as the K3-1 synthetic calibration case.
    let phase = t * TAU / 3.2;
    Pose {
        position: Vec3::new(
            0.42 * phase.sin(),
            1.05 + 0.16 * (1.2 * t + 0.3).sin(),
            0.35 * (2.0 * phase).sin(),
        ),
        rotation: Quat::yaw(0.66 * (1.2 * t).sin() + 0.24 * (4.3 * t).sin())
            * pitch(0.83 * (2.28 * t).sin() + 0.22 * (3.4 * t).cos())
            * roll(0.68 * (1.6 * t + 0.4).sin() + 0.18 * (4.85 * t).sin()),
    }
}

fn expected_pose(raw: Pose, axes: AxisMap, transform: Calibration) -> Pose {
    transform.apply(Pose {
        position: axes.apply_position(raw.position),
        rotation: axes.apply_rotation(raw.rotation),
    })
}

fn pose_event(raw: Pose) -> DongleEvent {
    DongleEvent::Pose {
        tracker: TrackerLabel('A'),
        sample: PoseSample {
            sequence: u8::MAX,
            tracking_status: 2,
            position_m: [raw.position.x, raw.position.y, raw.position.z].map(|v| v as f32),
            rotation_wxyz: [
                raw.rotation.w,
                raw.rotation.x,
                raw.rotation.y,
                raw.rotation.z,
            ]
            .map(|v| v as f32),
            buttons_raw: 0,
            velocity_m_s: [0.0; 3],
            angular_velocity_rad_s: [0.0; 3],
            unknown_34_35: [0; 2],
            tracking_flags: 0,
            extra: Vec::new(),
        },
    }
}

fn at_us(at: Duration) -> u64 {
    u64::try_from(at.as_micros()).unwrap()
}

fn pipeline(settings: AxisMap) -> Pipeline {
    Pipeline::new(
        NonZeroU32::new(17).unwrap(),
        0,
        settings,
        BodyRotation::IDENTITY,
    )
}

fn apply_calibration(pipeline: &mut Pipeline, flow: &CalibrationFlow) {
    let (axis_map, calibration) = flow.active();
    pipeline.set_calibration(axis_map, calibration);
}

fn bridge_pose(pipeline: &mut Pipeline, at: Duration, raw: Pose) -> openut_bridge::Pose {
    let packets = pipeline.apply_event(at_us(at), at_us(at), &pose_event(raw));
    let packet = packets
        .iter()
        .find(|packet| matches!(&packet.payload, Payload::Pose(_)))
        .expect("tracker generates a bridge pose packet");
    let decoded: Packet = openut_bridge::decode(&openut_bridge::encode(packet).unwrap()).unwrap();
    let Payload::Pose(pose) = decoded.payload else {
        panic!("expected a pose payload");
    };
    assert_eq!(pose.state, TrackingState::Tracked);
    pose
}

fn assert_pose(actual: openut_bridge::Pose, expected: Pose) {
    let [x, y, z] = actual.position.map(f64::from);
    let position = Vec3::new(x, y, z);
    assert!(
        (position - expected.position).norm() < 0.01,
        "{position:?} vs {expected:?}"
    );

    let [w, x, y, z] = actual.rotation.map(f64::from);
    let rotation = Quat::new(w, x, y, z).normalized().unwrap();
    let relative = rotation * expected.rotation.conjugate();
    let angle = 2.0
        * Vec3::new(relative.x, relative.y, relative.z)
            .norm()
            .atan2(relative.w.abs());
    assert!(
        angle < 0.5_f64.to_radians(),
        "orientation error {}°",
        angle.to_degrees()
    );
}

fn fingerprint(universe: u64) -> SpaceFingerprint {
    SpaceFingerprint::new(
        universe,
        Pose {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        },
        Some([2.5, 3.0]),
    )
    .unwrap()
}

fn prior_record() -> CalibrationRecord {
    CalibrationRecord {
        axis_map: "-z+x+y"
            .parse::<AxisMap>()
            .unwrap()
            .group()
            .representative(),
        calibration: Calibration::new(-0.3, Vec3::new(0.7, -0.2, 0.1), 1.02),
        position_rms_m: 0.003,
        sample_count: 120,
        offset_ms: -15,
        created_at_unix_s: TIMESTAMP - 1_000,
        fingerprint: fingerprint(31),
    }
}

fn solve(
    flow: &mut CalibrationFlow,
    pipeline: &mut Pipeline,
    rig: Rig,
    start: Duration,
) -> CalibrationRecord {
    let previous = flow.active();
    flow.set_fingerprint(Some(fingerprint(31)));
    assert!(flow.start(start));
    assert!(flow.is_collecting());

    let motion = FigureEight::default();
    let mut next_tracker_ms = 0;
    let mut previous_progress = 0;
    let mut previous_counted = 0;
    for frame in 0..=480 {
        let elapsed = frame_time(frame);
        while u128::from(next_tracker_ms) <= elapsed.as_millis() {
            let received = start + Duration::from_millis(next_tracker_ms);
            let raw = motion.raw_pose(rig, (next_tracker_ms as f64 - 40.0).max(0.0) / 1_000.0);
            let (_, paired_sample) = pipeline.apply_event_with_sample(
                at_us(received),
                at_us(received),
                &pose_event(raw),
            );
            let (tracker, sample) = paired_sample.expect("valid tracked dongle sample");
            assert_eq!(sample.at, received);
            assert!((sample.pose.position - raw.position).norm() < 1e-6);
            flow.add_tracker(tracker, sample);
            next_tracker_ms += 8;
        }
        let at = start + elapsed;
        let pose = rig.controller_pose(motion.raw_pose(rig, elapsed.as_secs_f64()), Vec3::ZERO);
        assert!(flow.add_controller_with_hand(
            CONTROLLER,
            TimedSample { at, pose },
            Some(ControllerHand::Left),
        ));

        if let Some(result) = flow.tick(at, TIMESTAMP) {
            assert_eq!(flow.view().status, CalibrationStatus::Saving);
            assert!(previous_progress >= 97, "{previous_progress}");
            assert_eq!(result.axis_map, rig.axes);
            assert_eq!(flow.active(), previous);
            flow.cancel();
            assert_eq!(flow.view().status, CalibrationStatus::Saving);
            assert_eq!(flow.active(), previous);
            return result;
        }
        let CalibrationStatus::Collecting {
            progress,
            counted_ms,
            pair,
            ..
        } = flow.view().status
        else {
            panic!("unexpected status at {elapsed:?}: {:?}", flow.view().status);
        };
        assert!((previous_progress..=99).contains(&progress));
        assert!(counted_ms >= previous_counted);
        if elapsed <= Duration::from_secs(1) {
            assert_eq!(progress, 0, "the lift should not count");
        }
        if let Some(CalibrationPair { controller, .. }) = pair {
            assert_eq!(controller, Some(CONTROLLER));
        }
        previous_progress = progress;
        previous_counted = counted_ms;
    }
    panic!(
        "valid samples did not finish calibration: {:?}",
        flow.view().status
    );
}

fn frame_time(frame: u64) -> Duration {
    Duration::from_nanos(frame * 1_000_000_000 / 30)
}

fn save_calibration(flow: &mut CalibrationFlow, path: &Path, record: &CalibrationRecord) {
    calib_file::write(path, record).unwrap();
    flow.finish_save(true);
    assert_eq!(
        flow.view().status,
        CalibrationStatus::Completed {
            position_rms_m: record.position_rms_m,
            sample_count: record.sample_count,
        },
    );
    assert_eq!(flow.active(), (record.axis_map, record.calibration));
}

fn unknown_axes_config() -> CalibrationFlowConfig {
    let mut config = CalibrationFlowConfig::default();
    // These tests expect the Joint fit to keep the previous transform until save.
    config.fit.scale_method = openut_space::calib::ScaleMethod::Joint;
    // These synthetic coordinate systems intentionally differ from the known map group.
    config.fit.known_axis_group = None;
    config
}

#[test]
fn body_output_settings_preserve_fitted_records_and_calibration_json_bytes() {
    let directory = Scratch::new();
    let path = directory.calibration();
    let settings = "+x+z-y".parse::<AxisMap>().unwrap();
    let rig = Rig::new("-z+x+y".parse().unwrap());
    let mut baseline = None;
    for body_rotation in [BodyRotation::IDENTITY, BodyRotation::VIVE_HUB] {
        for body_origin in [BodyOrigin::Dongle, BodyOrigin::ViveHub] {
            let config = RunConfig {
                axis_map: settings,
                body_rotation,
                body_origin,
                ..RunConfig::default()
            };
            let mut pipeline = Pipeline::from_config(NonZeroU32::new(17).unwrap(), 0, config);
            let mut flow = CalibrationFlow::new(unknown_axes_config(), settings, None);
            let record = solve(&mut flow, &mut pipeline, rig, START);
            save_calibration(&mut flow, &path, &record);
            assert_eq!(calib_file::read(&path).unwrap(), Some(record));
            let bytes = std::fs::read(&path).unwrap();
            if let Some((previous, previous_bytes)) = &baseline {
                assert_eq!(&record, previous);
                assert_eq!(&bytes, previous_bytes);
            } else {
                baseline = Some((record, bytes));
            }
        }
    }
}

#[test]
fn recalibration_uses_raw_samples_and_applies_the_saved_pair_after_restart() {
    let settings = "+x+z-y".parse::<AxisMap>().unwrap();
    let rig = Rig::new("+z+y+x".parse().unwrap());
    let prior = prior_record();
    assert_ne!(settings, AxisMap::IDENTITY);
    assert_ne!(prior.axis_map.group(), settings.group());
    assert_ne!(rig.axes.group(), settings.group());
    assert_ne!(rig.axes.group(), prior.axis_map.group());

    let scratch = Scratch::new();
    let path = scratch.calibration();
    calib_file::write(&path, &prior).unwrap();
    let mut flow = CalibrationFlow::new(
        unknown_axes_config(),
        settings,
        calib_file::read(&path).unwrap(),
    );
    let mut before_restart = pipeline(settings);
    apply_calibration(&mut before_restart, &flow);
    let raw = tracker_pose(0.21);
    assert_pose(
        bridge_pose(&mut before_restart, START - Duration::from_millis(1), raw),
        expected_pose(raw, prior.axis_map, prior.calibration),
    );

    let result = solve(&mut flow, &mut before_restart, rig, START);
    save_calibration(&mut flow, &path, &result);
    apply_calibration(&mut before_restart, &flow);
    let saved = calib_file::read(&path)
        .unwrap()
        .expect("saved result loads");
    assert_eq!(saved.axis_map, result.axis_map);
    assert_eq!(saved.sample_count, result.sample_count);
    assert_eq!(saved.offset_ms, result.offset_ms);
    assert_eq!(saved.created_at_unix_s, result.created_at_unix_s);
    assert_eq!(saved.fingerprint, result.fingerprint);
    assert!((saved.position_rms_m - result.position_rms_m).abs() < 1e-12);
    assert!((saved.calibration.yaw_rad - result.calibration.yaw_rad).abs() < 1e-12);
    assert!((saved.calibration.translation - result.calibration.translation).norm() < 1e-12);
    assert!((saved.calibration.scale - result.calibration.scale).abs() < 1e-12);
    let saved_pair = (saved.axis_map, saved.calibration);

    let restarted = CalibrationFlow::new(CalibrationFlowConfig::default(), settings, Some(saved));
    let mut after_restart = pipeline(settings);
    apply_calibration(&mut after_restart, &restarted);
    for (index, t) in [0.35, 1.25, 3.7].into_iter().enumerate() {
        let at = SOLVE_AT + Duration::from_millis(32 * (index as u64 + 1));
        let raw = tracker_pose(t);
        let expected = expected_pose(raw, rig.axes, rig.transform);
        let sent = bridge_pose(&mut before_restart, at, raw);
        assert_pose(sent, expected);
        assert_eq!(sent, bridge_pose(&mut after_restart, at, raw));
    }

    let mut clean_flow = CalibrationFlow::new(unknown_axes_config(), AxisMap::IDENTITY, None);
    let clean = solve(
        &mut clean_flow,
        &mut pipeline(AxisMap::IDENTITY),
        rig,
        START,
    );
    save_calibration(&mut clean_flow, &path, &clean);
    let clean = calib_file::read(&path)
        .unwrap()
        .expect("saved clean result loads");
    assert_eq!(saved_pair, (clean.axis_map, clean.calibration));
}

#[test]
fn using_the_configured_axis_group_does_not_apply_the_axis_map_twice() {
    let settings = "+x+z-y".parse::<AxisMap>().unwrap();
    let rig = Rig::new(settings);
    let mut flow = CalibrationFlow::new(unknown_axes_config(), settings, None);
    let mut pipeline = pipeline(settings);
    let record = solve(&mut flow, &mut pipeline, rig, START);
    assert_eq!(record.axis_map, settings.group().representative());
    assert_ne!(record.axis_map, AxisMap::IDENTITY);
    let scratch = Scratch::new();
    save_calibration(&mut flow, &scratch.calibration(), &record);
    apply_calibration(&mut pipeline, &flow);
    for (index, t) in [0.3, 1.8].into_iter().enumerate() {
        let at = SOLVE_AT + Duration::from_millis(32 * (index as u64 + 1));
        let raw = tracker_pose(t);
        assert_pose(
            bridge_pose(&mut pipeline, at, raw),
            expected_pose(raw, rig.axes, rig.transform),
        );
    }
}

#[test]
fn save_failure_preserves_the_previous_bridge_transform_until_retry_succeeds() {
    let settings = "+x+z-y".parse::<AxisMap>().unwrap();
    let rig = Rig::new("+z+y+x".parse().unwrap());
    let scratch = Scratch::new();
    let path = scratch.calibration();
    calib_file::write(&path, &prior_record()).unwrap();
    let old_bytes = std::fs::read(&path).unwrap();
    let mut flow = CalibrationFlow::new(
        unknown_axes_config(),
        settings,
        calib_file::read(&path).unwrap(),
    );
    let previous = flow.active();
    let mut runtime_pipeline = pipeline(settings);
    apply_calibration(&mut runtime_pipeline, &flow);

    let candidate = solve(&mut flow, &mut runtime_pipeline, rig, START);
    assert_ne!(candidate.axis_map, previous.0);
    // The existing calibration file cannot serve as a directory for another file.
    let save = calib_file::write(&path.join("calibration.json"), &candidate);
    flow.finish_save(save.is_ok());
    assert!(save.is_err());
    assert_eq!(
        flow.view().status,
        CalibrationStatus::Failed(CalibrationFailure::SaveFailed),
    );
    assert!(flow.view().has_calibration);
    assert_eq!(flow.active(), previous);
    assert_eq!(std::fs::read(&path).unwrap(), old_bytes);
    let restarted = CalibrationFlow::new(
        CalibrationFlowConfig::default(),
        settings,
        calib_file::read(&path).unwrap(),
    );
    assert_eq!(restarted.active(), previous);
    apply_calibration(&mut runtime_pipeline, &flow);
    let raw = tracker_pose(0.35);
    assert_pose(
        bridge_pose(
            &mut runtime_pipeline,
            SOLVE_AT + Duration::from_millis(32),
            raw,
        ),
        expected_pose(raw, previous.0, previous.1),
    );

    let retry_at = SOLVE_AT + Duration::from_secs(1);
    assert!(flow.retry_save(retry_at));
    let retry = candidate;
    save_calibration(&mut flow, &path, &retry);
    assert_ne!(std::fs::read(&path).unwrap(), old_bytes);
    apply_calibration(&mut runtime_pipeline, &flow);
    assert_pose(
        bridge_pose(
            &mut runtime_pipeline,
            retry_at + SOLVE_DELAY + Duration::from_millis(32),
            raw,
        ),
        expected_pose(raw, rig.axes, rig.transform),
    );
}

#[test]
fn fingerprint_changes_cancellation_and_timeout_keep_the_previous_pair() {
    let settings = "+x+z-y".parse::<AxisMap>().unwrap();
    let saved = prior_record();
    let expected_pair = (saved.axis_map, saved.calibration);
    let mut flow = CalibrationFlow::new(CalibrationFlowConfig::default(), settings, Some(saved));
    flow.set_fingerprint(Some(fingerprint(32)));
    assert_eq!(flow.view().status, CalibrationStatus::NeedsRecalibration);
    assert!(flow.view().has_calibration);
    assert!(flow.view().needs_recalibration);
    assert_eq!(flow.active(), expected_pair);

    assert!(flow.start(START));
    assert_eq!(flow.active(), expected_pair);
    flow.cancel();
    assert!(!flow.is_collecting());
    assert_eq!(flow.active(), expected_pair);

    assert!(flow.start(START));
    let deadline = START + Duration::from_secs(20);
    assert!(flow.tick(deadline, TIMESTAMP).is_none());
    assert_eq!(
        flow.view().status,
        CalibrationStatus::Failed(CalibrationFailure::NoMotion),
    );
    assert_eq!(flow.active(), expected_pair);

    let mut pipeline = pipeline(settings);
    apply_calibration(&mut pipeline, &flow);
    let raw = tracker_pose(2.2);
    assert_pose(
        bridge_pose(&mut pipeline, deadline, raw),
        expected_pose(raw, expected_pair.0, expected_pair.1),
    );
}

fn start_trial(fit: FigureEightConfig) -> CalibrationFlow {
    let mut flow = CalibrationFlow::new(
        CalibrationFlowConfig {
            fit,
            ..CalibrationFlowConfig::default()
        },
        AxisMap::IDENTITY,
        None,
    );
    flow.set_fingerprint(Some(fingerprint(31)));
    assert!(flow.start(START));
    flow
}

fn flow_frame(
    flow: &mut CalibrationFlow,
    elapsed: Duration,
    controller: Pose,
    tracker: Pose,
) -> Option<CalibrationRecord> {
    let at = START + elapsed;
    flow.add_tracker(TRACKER, TimedSample { at, pose: tracker });
    assert!(flow.add_controller_with_hand(
        CONTROLLER,
        TimedSample {
            at,
            pose: controller,
        },
        Some(ControllerHand::Right),
    ));
    flow.tick(at, TIMESTAMP)
}

#[test]
fn remaining_time_rounds_up_until_the_twenty_second_deadline() {
    let mut flow = start_trial(FigureEightConfig::default());
    for (ms, remaining) in [
        (0, 20),
        (1, 20),
        (999, 20),
        (1_000, 19),
        (1_001, 19),
        (2_000, 18),
        (19_000, 1),
        (19_999, 1),
    ] {
        assert!(
            flow.tick(START + Duration::from_millis(ms), TIMESTAMP)
                .is_none()
        );
        let CalibrationStatus::Collecting { remaining_s, .. } = flow.view().status else {
            panic!("unexpected status at {ms} ms: {:?}", flow.view().status);
        };
        assert_eq!(remaining_s, remaining);
    }
    assert!(
        flow.tick(START + Duration::from_secs(20), TIMESTAMP)
            .is_none()
    );
    assert_eq!(
        flow.view().status,
        CalibrationStatus::Failed(CalibrationFailure::NoMotion)
    );
}

#[test]
fn classifies_small_separated_and_short_movements() {
    let normal = FigureEight::default();
    let small = FigureEight {
        width: 0.20,
        height: 0.12,
        ..normal
    };
    let rig = Rig::new(AxisMap::IDENTITY);
    for (motion, controller_stop, tracker_stop, failure, expected_hint) in [
        (
            small,
            20.0_f64,
            20.0_f64,
            CalibrationFailure::Small,
            Some(CalibrationHint::Small),
        ),
        (
            normal,
            20.0,
            0.0,
            CalibrationFailure::Uncorrelated,
            Some(CalibrationHint::Apart),
        ),
        (normal, 5.0, 5.0, CalibrationFailure::NoMotion, None),
    ] {
        let mut flow = start_trial(FigureEightConfig::default());
        let mut previous_progress = 0;
        let mut previous_counted = 0;
        let mut latest_hint = None;
        for frame in 0..=600 {
            let elapsed = frame_time(frame);
            let t = elapsed.as_secs_f64();
            if failure == CalibrationFailure::NoMotion && frame == 165 {
                // The last qualifying sample in this stream is at 5.000 s.
                assert!(
                    flow.tick(START + Duration::from_millis(5_499), TIMESTAMP)
                        .is_none()
                );
                assert!(matches!(
                    flow.view().status,
                    CalibrationStatus::Collecting { counting: true, .. }
                ));
            }
            let tracker = motion.raw_pose(rig, t.min(tracker_stop));
            let controller =
                rig.controller_pose(motion.raw_pose(rig, t.min(controller_stop)), Vec3::ZERO);
            assert!(flow_frame(&mut flow, elapsed, controller, tracker).is_none());
            if frame == 600 {
                break;
            }
            let CalibrationStatus::Collecting {
                progress,
                counting,
                counted_ms,
                hint,
                ..
            } = flow.view().status
            else {
                panic!(
                    "{failure:?} ended early at {elapsed:?}: {:?}",
                    flow.view().status
                );
            };
            assert!((previous_progress..=98).contains(&progress));
            assert!(counted_ms >= previous_counted);
            if failure == CalibrationFailure::NoMotion && frame >= 165 {
                assert!(!counting);
                assert_eq!(counted_ms, 3_833);
            }
            if t > controller_stop + 1.5 {
                assert!(!counting);
                assert_eq!(hint, None);
            }
            if t < 1.5 {
                assert_eq!(hint, None);
            }
            if failure == CalibrationFailure::Uncorrelated && frame == 45 {
                assert_eq!(hint, Some(CalibrationHint::Apart));
            }
            if failure == CalibrationFailure::Small {
                // Progress peaks at 9.600 s in this stream while the user keeps drawing.
                if frame == 332 {
                    assert_eq!(hint, None);
                } else if frame == 333 {
                    assert_eq!(elapsed, Duration::from_millis(11_100));
                    assert_eq!(hint, Some(CalibrationHint::Small));
                }
            }
            if hint.is_some() {
                latest_hint = hint;
            }
            previous_progress = progress;
            previous_counted = counted_ms;
        }
        if expected_hint.is_some() {
            assert_eq!(latest_hint, expected_hint);
        }
        assert_eq!(flow.view().status, CalibrationStatus::Failed(failure));
    }
}

#[test]
fn a_better_pair_waits_before_switching_and_must_rebuild_its_coverage() {
    let rig = Rig::new(AxisMap::IDENTITY);
    let motion = FigureEight::default();
    let measure_switch = |switch_after| {
        let mut config = FigureEightConfig {
            scale_method: openut_space::calib::ScaleMethod::Joint,
            ..FigureEightConfig::default()
        };
        config.pair.switch_after = switch_after;
        let mut flow = start_trial(config);
        let mut previous = (0, 0);
        let mut selected_initial_pair = false;
        let mut switched = None;
        let mut plateau = None;
        for frame in 0..480 {
            let elapsed = frame_time(frame);
            let at = START + elapsed;
            let t = elapsed.as_secs_f64();
            let raw = motion.raw_pose(rig, t);
            let jitter = Vec3::new(
                (7.0 * t).sin() * 0.012,
                (9.0 * t).cos() * 0.018,
                (6.0 * t).sin() * 0.014,
            );
            flow.add_tracker(
                TRACKER,
                TimedSample {
                    at,
                    pose: Pose {
                        position: raw.position + jitter,
                        ..raw
                    },
                },
            );
            if t >= 4.0 {
                flow.add_tracker(TRACKER + 1, TimedSample { at, pose: raw });
            }
            assert!(flow.add_controller_with_hand(
                CONTROLLER,
                TimedSample {
                    at,
                    pose: rig.controller_pose(raw, Vec3::ZERO)
                },
                Some(ControllerHand::Right),
            ));
            if let Some(record) = flow.tick(at, TIMESTAMP) {
                let switched = switched.expect("the better tracker was selected before fitting");
                assert_eq!(flow.view().status, CalibrationStatus::Saving);
                assert!(elapsed - switched >= Duration::from_secs(8));
                assert!(record.position_rms_m < 0.001);
                return switched;
            }
            let CalibrationStatus::Collecting {
                progress,
                counted_ms,
                pair,
                ..
            } = flow.view().status
            else {
                panic!("unexpected status: {:?}", flow.view().status);
            };
            assert!(progress >= previous.0 && counted_ms >= previous.1);
            if let Some(pair) = pair {
                assert_eq!(pair.controller, Some(CONTROLLER));
                if pair.tracker == TRACKER + 1 {
                    assert!(selected_initial_pair);
                    assert!((30..99).contains(&previous.0));
                    let first_switch = *switched.get_or_insert(elapsed);
                    let before_switch = *plateau.get_or_insert(previous);
                    if elapsed - first_switch < Duration::from_secs(1) {
                        assert_eq!((progress, counted_ms), before_switch);
                    }
                } else {
                    assert_eq!(pair.tracker, TRACKER);
                    assert!(switched.is_none());
                    selected_initial_pair = true;
                }
            }
            previous = (progress, counted_ms);
        }
        panic!(
            "the replacement pair did not finish fitting: {:?}",
            flow.view().status
        );
    };
    let immediate = measure_switch(Duration::ZERO);
    let default = measure_switch(FigureEightConfig::default().pair.switch_after);
    assert!(
        (Duration::from_secs(1)..Duration::from_millis(1_300)).contains(&(default - immediate))
    );
}

#[test]
fn fitting_keeps_the_selected_pair_when_a_better_pair_emerges() {
    let rig = Rig::new(AxisMap::IDENTITY);
    let motion = FigureEight {
        flat: true,
        follow: 0.0,
        wobble: 0.0,
        ..FigureEight::default()
    };
    let config = FigureEightConfig {
        known_axis_group: None,
        ..FigureEightConfig::default()
    };
    let mut unlocked = FigureEightCollector::new(START);
    let mut flow = start_trial(config.clone());
    let mut fit_started = None;
    let mut unlocked_switch = None;
    let mut failed = None;

    for frame in 0..450 {
        let elapsed = frame_time(frame);
        let at = START + elapsed;
        let t = elapsed.as_secs_f64();
        let raw = motion.raw_pose(rig, t);
        let jitter = Vec3::new((7.0 * t).sin() * 0.010, (9.0 * t).cos() * 0.014, 0.0);
        for (id, pose) in [
            (
                TRACKER,
                Pose {
                    position: raw.position + jitter,
                    ..raw
                },
            ),
            (TRACKER + 1, raw),
        ] {
            if id == TRACKER || t >= 8.1 {
                let sample = TimedSample { at, pose };
                flow.add_tracker(id, sample);
                assert!(unlocked.add_tracker(id, sample));
            }
        }
        let sample = TimedSample {
            at,
            pose: rig.controller_pose(raw, Vec3::ZERO),
        };
        assert!(flow.add_controller(CONTROLLER, sample));
        assert!(unlocked.add_controller(CONTROLLER, sample));
        unlocked.update(at, &config);
        if unlocked.pair().is_some_and(|pair| pair.tracker != TRACKER) {
            unlocked_switch.get_or_insert(elapsed);
        }

        assert!(flow.tick(at, TIMESTAMP).is_none());
        match flow.view().status {
            CalibrationStatus::Collecting {
                progress: 99,
                pair: Some(pair),
                ..
            } => {
                assert_eq!(pair.tracker, TRACKER);
                fit_started.get_or_insert(elapsed);
            }
            CalibrationStatus::Collecting { .. } if fit_started.is_none() => {}
            CalibrationStatus::Failed(CalibrationFailure::AxisMismatch) => {
                failed = Some(elapsed);
                break;
            }
            status => panic!("unexpected status at {elapsed:?}: {status:?}"),
        }
    }

    let started = fit_started.expect("fitting started");
    let switched = unlocked_switch.expect("the unfrozen control selected the better pair");
    let failed = failed.expect("flat motion without known axes exhausted the fit retries");
    assert!(started < switched);
    assert!(failed - switched >= Duration::from_secs(1));
    assert_eq!(failed - started, Duration::from_secs(3));
}

#[test]
fn rejects_grip_slip_before_t1_and_an_out_of_range_staged_scale_on_the_next_tick() {
    let normal = Rig::new(AxisMap::IDENTITY);
    let mut scaled = normal;
    scaled.transform.scale = 1.2;
    for method in [
        openut_space::calib::ScaleMethod::Staged,
        openut_space::calib::ScaleMethod::Joint,
    ] {
        for (rig, motion, expected) in [
            (
                normal,
                FigureEight::default(),
                CalibrationFailure::GripSlipped,
            ),
            (
                scaled,
                FigureEight {
                    follow: 0.0,
                    ..FigureEight::default()
                },
                CalibrationFailure::ScaleOutOfRange,
            ),
        ] {
            let inject_slip = expected == CalibrationFailure::GripSlipped;
            let mut flow = start_trial(FigureEightConfig {
                scale_method: method,
                ..FigureEightConfig::default()
            });
            let mut saw_failure = false;
            for frame in 0..480 {
                let elapsed = frame_time(frame);
                let time = elapsed.as_secs_f64();
                let tracker = motion.raw_pose(rig, time);
                let slip = if inject_slip && time >= 6.0 {
                    Vec3::new(0.05, 0.0, 0.0)
                } else {
                    Vec3::ZERO
                };
                let controller = rig.controller_pose(tracker, slip);
                let result = if flow.collection_window().is_none() {
                    assert_eq!(method, openut_space::calib::ScaleMethod::Staged);
                    assert_eq!(expected, CalibrationFailure::ScaleOutOfRange);
                    assert!(matches!(
                        flow.view().status,
                        CalibrationStatus::Collecting { progress: 99, .. }
                    ));
                    flow.tick(START + elapsed, TIMESTAMP)
                } else {
                    flow_frame(&mut flow, elapsed, controller, tracker)
                };
                assert!(result.is_none());
                if let CalibrationStatus::Failed(failure) = flow.view().status {
                    assert_eq!(failure, expected);
                    saw_failure = true;
                    break;
                }
            }
            assert!(saw_failure, "{expected:?}: {:?}", flow.view().status);
            let [attempt]: [_; 1] = flow.take_attempts().try_into().ok().unwrap();
            let diagnostics = attempt.trace.diagnostics.unwrap();
            if method == openut_space::calib::ScaleMethod::Staged
                && expected == CalibrationFailure::ScaleOutOfRange
            {
                assert_eq!(diagnostics.fit_started_at, diagnostics.stage1_applied_at);
                let first_at = diagnostics.stage1_applied_at.unwrap();
                assert!(attempt.trace.elapsed > first_at);
                assert!(attempt.trace.elapsed - first_at <= Duration::from_millis(34));
                assert_eq!(diagnostics.stage2_applied_at, None);
            } else {
                assert_eq!(diagnostics.fit_started_at, Some(attempt.trace.elapsed));
                assert_eq!(diagnostics.stage1_applied_at, None);
            }
        }
    }
}

#[test]
fn a_known_axis_group_resolves_flat_motion_and_a_pivot_fixes_the_scale() {
    let rig = Rig::new(AxisMap::IDENTITY);
    let flat = FigureEight {
        flat: true,
        follow: 0.0,
        wobble: 0.0,
        ..FigureEight::default()
    };
    let pivot = FigureEight {
        wobble: 0.0,
        ..FigureEight::default()
    };
    let mut pivot_rig = rig;
    pivot_rig.transform.scale = 1.0;
    pivot_rig.grip = Vec3::new(0.0, 0.0, -0.08);

    for (rig, motion, known, scale_mode) in [
        (rig, flat, None, None),
        (rig, flat, Some(rig.axes.group()), Some(ScaleMode::Shrunk)),
        (
            pivot_rig,
            pivot,
            Some(rig.axes.group()),
            Some(ScaleMode::FixedUnobservable),
        ),
    ] {
        let mut flow = start_trial(FigureEightConfig {
            scale_method: openut_space::calib::ScaleMethod::Joint,
            known_axis_group: known,
            ..FigureEightConfig::default()
        });
        let mut fitted = None;
        for frame in 0..480 {
            let elapsed = frame_time(frame);
            let tracker = motion.raw_pose(rig, elapsed.as_secs_f64());
            let controller = rig.controller_pose(tracker, Vec3::ZERO);
            if let Some(record) = flow_frame(&mut flow, elapsed, controller, tracker) {
                assert_eq!(flow.view().status, CalibrationStatus::Saving);
                assert_eq!(record.axis_map, rig.axes);
                fitted = Some(record);
                flow.finish_save(true);
                break;
            }
            if let CalibrationStatus::Failed(failure) = flow.view().status {
                assert_eq!(failure, CalibrationFailure::AxisMismatch);
                break;
            }
        }
        let [attempt]: [_; 1] = flow.take_attempts().try_into().ok().unwrap();
        let diagnostics = attempt.trace.diagnostics.unwrap();
        if let Some(expected) = scale_mode {
            let record = fitted.expect("known axis group fits");
            assert!(matches!(
                flow.view().status,
                CalibrationStatus::Completed { .. }
            ));
            assert_eq!(diagnostics.progress.progress, 99);
            assert_eq!(diagnostics.fit_started_at, Some(attempt.trace.elapsed));
            let diagnostics = diagnostics.fit.unwrap();
            assert_eq!(diagnostics.scale_mode, Some(expected));
            if expected == ScaleMode::FixedUnobservable {
                assert_eq!(record.calibration.scale, 1.0);
                assert!(diagnostics.off_pivot_rms_m.unwrap() < 0.0001);
            }
        } else {
            assert!(fitted.is_none());
            assert_eq!(
                flow.view().status,
                CalibrationStatus::Failed(CalibrationFailure::AxisMismatch)
            );
            assert_eq!(
                attempt.trace.elapsed - diagnostics.fit_started_at.unwrap(),
                Duration::from_secs(3)
            );
        }
    }
}

#[test]
fn chosen_controller_uses_steamvr_slot_even_for_duplicate_or_unknown_roles() {
    use openut::calib_flow::devices::{CalibrationDevices, ControllerDevice, TrackerDevice};
    let rig = Rig::new(AxisMap::IDENTITY);
    for winning in [3, 5, 9] {
        let mut flow =
            CalibrationFlow::new(CalibrationFlowConfig::default(), AxisMap::IDENTITY, None);
        flow.set_fingerprint(Some(fingerprint(1)));
        assert!(flow.start(START));
        let mut solved = false;
        for frame in 0..=600 {
            let elapsed = frame_time(frame);
            let at = START + elapsed;
            let raw = FigureEight::default().raw_pose(rig, elapsed.as_secs_f64());
            flow.add_tracker(1, TimedSample { at, pose: raw });
            for controller in [3, 5, 9] {
                let matching = rig.controller_pose(raw, Vec3::ZERO);
                let pose = if controller == winning {
                    matching
                } else {
                    Pose {
                        position: Vec3::ZERO,
                        rotation: Quat::IDENTITY,
                    }
                };
                flow.add_controller_with_hand(
                    controller,
                    TimedSample { at, pose },
                    (controller != 9).then_some(ControllerHand::Left),
                );
            }
            let devices = CalibrationDevices::build(
                &[3, 5, 9].map(|device| ControllerDevice {
                    device,
                    hand: (device != 9).then_some(ControllerHand::Left),
                    connected: true,
                    valid: true,
                    tracking_result: 200,
                    moving: device == winning,
                }),
                &[],
                &[TrackerDevice {
                    device: 1,
                    serial: None,
                    slot: None,
                    name_number: 1,
                    connected: true,
                    last_pose_at: at,
                    tracking_state: 2,
                    moving: true,
                }],
                at,
            );
            flow.set_devices(devices);
            if flow.tick(at, TIMESTAMP).is_some() {
                let view = flow.view();
                assert_eq!(
                    view.pair,
                    Some(CalibrationPair {
                        tracker: 1,
                        controller: Some(winning)
                    })
                );
                assert_eq!(view.devices.controllers[0].id, Some(3));
                assert_eq!(view.devices.controllers[1].id, None);
                assert_eq!(view.devices.trackers[0].unwrap().id, Some(1));
                assert_eq!(
                    view.devices
                        .controllers
                        .iter()
                        .any(|card| card.id == Some(winning)),
                    winning == 3
                );
                solved = true;
                break;
            }
        }
        assert!(solved, "the matching controller {winning} fits");
    }
}

#[test]
fn replay_preserves_shutdown_during_an_unwritten_save_and_external_retry_count() {
    use openut::calib_attempt::AttemptEnd;
    let mut config = CalibrationFlowConfig::default();
    config.fit.scale_method = openut_space::calib::ScaleMethod::Joint;
    let mut flow = CalibrationFlow::new(config, AxisMap::IDENTITY, None);
    let mut runtime_pipeline = pipeline(AxisMap::IDENTITY);
    solve(
        &mut flow,
        &mut runtime_pipeline,
        Rig::new(AxisMap::IDENTITY),
        START,
    );
    flow.shutdown_at(Duration::from_secs(30));
    let mut trace = flow.take_attempts().pop().unwrap().trace;
    assert_eq!(trace.end, AttemptEnd::Cancelled);
    trace.diagnostics.as_mut().unwrap().save_retries = 4;
    let replayed = openut::calib_flow::replay_attempt(&trace, trace.config.clone()).unwrap();
    assert_eq!(replayed.trace.end, AttemptEnd::Cancelled);
    assert_eq!(replayed.trace.diagnostics.unwrap().save_retries, 4);
}

#[test]
fn button_start_locks_the_tracker_while_correlation_selects_the_controller() {
    let rig = Rig::new(AxisMap::IDENTITY);
    let mut flow = CalibrationFlow::new(CalibrationFlowConfig::default(), AxisMap::IDENTITY, None);
    flow.set_fingerprint(Some(fingerprint(1)));
    flow.set_button_start_allowed(true, Duration::ZERO);
    flow.set_overlay_visible_at(true, Duration::from_secs(1), 1);
    flow.observe_button(8, Duration::from_secs(2), false);
    flow.observe_button(8, START - Duration::from_millis(100), true);
    flow.observe_button(8, START, false);
    assert!(flow.start_button_at(START, TIMESTAMP * 1_000));
    assert_eq!(
        flow.view().pair,
        Some(CalibrationPair {
            tracker: 8,
            controller: None
        })
    );
    let mut solved = false;
    for frame in 0..=600 {
        let elapsed = frame_time(frame);
        let at = START + elapsed;
        let raw = FigureEight::default().raw_pose(rig, elapsed.as_secs_f64());
        flow.add_tracker(8, TimedSample { at, pose: raw });
        // A lower-numbered tracker is a tempting identical match, but cannot replace 8.
        flow.add_tracker(1, TimedSample { at, pose: raw });
        flow.add_controller(
            5,
            TimedSample {
                at,
                pose: rig.controller_pose(raw, Vec3::ZERO),
            },
        );
        flow.add_controller(
            3,
            TimedSample {
                at,
                pose: Pose {
                    position: Vec3::ZERO,
                    rotation: Quat::IDENTITY,
                },
            },
        );
        if flow.tick(at, TIMESTAMP).is_some() {
            assert_eq!(
                flow.view().pair,
                Some(CalibrationPair {
                    tracker: 8,
                    controller: Some(5)
                })
            );
            solved = true;
            break;
        }
    }
    assert!(solved);
    flow.finish_save(true);
    let trace = flow.take_attempts().pop().unwrap().trace;
    assert_eq!(trace.button_start.unwrap().tracker, 0);
    assert!(trace.events.iter().all(|event| !matches!(event, openut::calib_attempt::AttemptEvent::Tracker { device, .. } if *device != 0)));
    let replayed = openut::calib_flow::replay_attempt(&trace, trace.config.clone()).unwrap();
    assert_eq!(replayed.trace.button_start, trace.button_start);
    assert_eq!(replayed.trace.end, trace.end);
    assert_eq!(replayed.trace.diagnostics.unwrap().pair.unwrap().tracker, 0);
}
