use std::f64::consts::TAU;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use openut::calib_attempt::{self, AfterEnd, AttemptEvent, AttemptTrace};
use openut::calib_attempt_report::write_overlap_report;
use openut::calib_flow::{
    CalibrationFlow, CalibrationFlowConfig, CalibrationStatus, SaveWriteResult, replay_attempt,
};
use openut::config::AngularVelocity;
use openut::run::pipeline::Pipeline;
use openut::tracker_names::TrackerNames;
use openut_bridge::Payload;
use openut_dongle::decode::{DongleEvent, PoseSample};
use openut_dongle::record::{RawReport, TrackerLabel};
use openut_space::calib::TimedSample;
use openut_space::fingerprint::SpaceFingerprint;
use openut_space::{AxisMap, BodyRotation, Calibration, Pose, Quat, Vec3};
use serde::Deserialize;
use serde_json::Value;

const START: Duration = Duration::from_secs(10);
const AFTER: Duration = Duration::from_secs(60);
const TRACKER: u32 = 17;
const CONTROLLER: u32 = 41;
const VELOCITY: Vec3 = Vec3::new(1.25, -2.5, 3.75);
const ANGULAR: Vec3 = Vec3::new(-0.625, 0.25, 4.5);

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "calib-steamvr-private-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn roundtrip(&self, trace: &AttemptTrace) -> Vec<u8> {
        calib_attempt::write(&self.0, trace).unwrap();
        let paths = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        assert_eq!(paths.len(), 1);
        assert_eq!(calib_attempt::read(&paths[0]).unwrap(), *trace);
        std::fs::read(&paths[0]).unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sample(at: Duration, x: f64) -> TimedSample {
    TimedSample {
        at,
        pose: Pose {
            position: Vec3::new(x, 1.25, -0.5),
            rotation: Quat::yaw(0.37),
        },
    }
}

fn tracker_pose(seconds: f64) -> Pose {
    let phase = seconds * TAU / 3.0;
    let x = 0.25 * phase.sin();
    let y = 0.15 * (2.0 * phase).sin();
    let position = Vec3::new(x, y, -(0.55_f64.powi(2) - x * x - y * y).sqrt());
    let unit = position * 0.55_f64.recip();
    Pose {
        position,
        rotation: Quat::new(1.0 - unit.z, unit.y, -unit.x, 0.0)
            .normalized()
            .unwrap(),
    }
}

fn add_steamvr(flow: &mut CalibrationFlow, tracker: u32, controller: u32, value: TimedSample) {
    flow.add_steamvr_tracker(tracker, value, VELOCITY, ANGULAR);
    flow.add_controller_display(controller, value, 0.02);
    flow.add_steamvr_tracker_display(tracker, value, 0.02);
}

/// Real fit and save transitions are driven by the established synthetic pivot path.
fn completed_flow() -> (CalibrationFlow, Duration) {
    let mut config = CalibrationFlowConfig::default();
    config.fit.max_offset_ms = 0;
    config.fit.pair.refine_window_ms = 0;
    config.fit.known_axis_group = Some(AxisMap::IDENTITY.group());
    let mut flow = CalibrationFlow::new(config, AxisMap::IDENTITY, None);
    let fingerprint = SpaceFingerprint::new(
        1,
        Pose {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        },
        Some([2.5, 3.0]),
    )
    .unwrap();
    flow.set_fingerprint(Some(fingerprint));
    assert!(flow.start_at(START, 1_795_927_800_123));
    add_steamvr(&mut flow, TRACKER, CONTROLLER, sample(START, 9.0));
    let alignment = Calibration::new(37.0_f64.to_radians(), Vec3::new(-0.34, 0.42, 0.22), 1.0);
    for frame in 0..=30 * 30 {
        let elapsed = Duration::from_nanos(frame * 1_000_000_000 / 30);
        let at = START + elapsed;
        let raw = tracker_pose(elapsed.as_secs_f64());
        let aligned = alignment.apply(raw);
        flow.add_tracker(7, sample(at, 80.0));
        flow.add_controller(5, sample(at, -80.0));
        // Motion is available before completion too, but must not change fit events.
        flow.add_tracker_with_motion(TRACKER, TimedSample { at, pose: raw }, VELOCITY, ANGULAR);
        flow.add_controller(
            CONTROLLER,
            TimedSample {
                at,
                pose: Pose {
                    position: aligned.position
                        + aligned.rotation.rotate(Vec3::new(0.0, 0.0, -0.08)),
                    rotation: aligned.rotation * Quat::yaw(0.38),
                },
            },
        );
        if flow.tick(at, 1_795_927_800).is_some() {
            assert_eq!(flow.view().status, CalibrationStatus::Saving);
            let completed = at + Duration::from_millis(17);
            add_steamvr(&mut flow, TRACKER, CONTROLLER, sample(at, 9.0));
            flow.poll_save(completed, true, |_| SaveWriteResult {
                finished_at: completed,
                result: Ok(()),
            })
            .unwrap();
            assert!(matches!(
                flow.view().status,
                CalibrationStatus::Completed { .. }
            ));
            assert_eq!(flow.after_window(), Some(completed..=completed + AFTER));
            return (flow, completed);
        }
    }
    panic!("synthetic pivot path did not complete");
}

fn take_trace(flow: &mut CalibrationFlow) -> AttemptTrace {
    let mut attempts = flow.take_attempts();
    assert_eq!(attempts.len(), 1);
    assert!(flow.take_attempts().is_empty());
    attempts.remove(0).trace
}

fn recorded_frame() -> AttemptTrace {
    let (mut flow, completed) = completed_flow();
    let at = completed + Duration::from_millis(8);
    let value = sample(at, 0.125);
    flow.add_tracker_with_motion(TRACKER, value, VELOCITY, ANGULAR);
    flow.add_controller(CONTROLLER, value);
    add_steamvr(&mut flow, TRACKER, CONTROLLER, value);
    flow.shutdown_at(at + Duration::from_millis(1));
    take_trace(&mut flow)
}

fn legacy_after(trace: &AttemptTrace) -> AttemptTrace {
    let mut old = trace.clone();
    old.after.as_mut().unwrap().events = old
        .after
        .as_ref()
        .unwrap()
        .events
        .iter()
        .filter_map(|event| match *event {
            AttemptEvent::TrackerMotion { device, sample, .. } => {
                Some(AttemptEvent::Tracker { device, sample })
            }
            AttemptEvent::Tracker { .. }
            | AttemptEvent::Controller { .. }
            | AttemptEvent::Tick { .. } => Some(*event),
            _ => None,
        })
        .collect();
    old
}

#[test]
fn only_the_selected_pair_and_valid_after_times_enter_the_new_record_streams() {
    let (mut flow, completed) = completed_flow();
    let active = flow.active();
    let at = completed + Duration::from_millis(8);
    let value = sample(at, 0.125);
    flow.add_tracker_with_motion(TRACKER, value, VELOCITY, ANGULAR);
    flow.add_controller(CONTROLLER, value);
    add_steamvr(&mut flow, TRACKER, CONTROLLER, value);
    add_steamvr(&mut flow, 7, 5, value);
    flow.add_tracker_with_motion(7, value, VELOCITY, ANGULAR);
    add_steamvr(
        &mut flow,
        TRACKER,
        CONTROLLER,
        sample(completed - Duration::from_nanos(1), 9.0),
    );
    add_steamvr(
        &mut flow,
        TRACKER,
        CONTROLLER,
        sample(completed + AFTER, 9.0),
    );
    add_steamvr(
        &mut flow,
        TRACKER,
        CONTROLLER,
        sample(completed + AFTER + Duration::from_nanos(1), 9.0),
    );
    let invalid = TimedSample {
        pose: Pose {
            position: Vec3::new(f64::NAN, 0.0, 0.0),
            ..value.pose
        },
        ..value
    };
    add_steamvr(&mut flow, TRACKER, CONTROLLER, invalid);
    for horizon in [-0.001, 0.200_001, f64::NAN] {
        flow.add_controller_display(CONTROLLER, value, horizon);
        flow.add_steamvr_tracker_display(TRACKER, value, horizon);
    }
    for horizon in [0.0, 0.2] {
        flow.add_controller_display(CONTROLLER, value, horizon);
        flow.add_steamvr_tracker_display(TRACKER, value, horizon);
    }
    let last = sample(completed + AFTER - Duration::from_nanos(1), 0.25);
    flow.add_steamvr_tracker(TRACKER, last, VELOCITY, ANGULAR);
    assert_eq!(flow.active(), active);
    flow.tick(completed + AFTER, 0);
    let trace = take_trace(&mut flow);
    assert!(trace.events.iter().all(|event| matches!(
        event,
        AttemptEvent::Tracker { .. } | AttemptEvent::Controller { .. } | AttemptEvent::Tick { .. }
    )));
    let after = trace.after.as_ref().unwrap();
    assert_eq!(after.end, AfterEnd::Elapsed);
    assert_eq!((after.tracker, after.controller), (1, 1));
    assert_eq!(after.events.len(), 10);
    assert_eq!(
        after.events[0],
        AttemptEvent::TrackerMotion {
            device: after.tracker,
            sample: TimedSample {
                at: at - START,
                ..value
            },
            velocity_mps: Some(VELOCITY),
            angular_velocity_rps: Some(ANGULAR),
        }
    );
    assert_eq!(
        after.events[2],
        AttemptEvent::SteamvrTracker {
            device: after.tracker,
            sample: TimedSample {
                at: at - START,
                ..value
            },
            velocity_mps: VELOCITY,
            angular_velocity_rps: ANGULAR,
        }
    );
    let horizons = after
        .events
        .iter()
        .filter_map(|event| match event {
            AttemptEvent::ControllerDisplay { horizon_s, .. }
            | AttemptEvent::SteamvrTrackerDisplay { horizon_s, .. } => Some(*horizon_s),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(horizons, [0.02, 0.02, 0.0, 0.0, 0.2, 0.2]);
    assert!(
        matches!(after.events.last(), Some(AttemptEvent::SteamvrTracker { sample, .. }) if sample.at == last.at - START)
    );
}

// Frozen version-three reader from before LT-4: unknown kinds are ignored, and
// additional fields on the existing tracker kind do not change its old sample.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum OldEvent {
    Tracker {
        device: u32,
        #[serde(flatten)]
        sample: OldSample,
    },
    Controller {
        device: u32,
        #[serde(flatten)]
        sample: OldSample,
    },
    Tick {
        at: Duration,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Deserialize, PartialEq)]
struct OldSample {
    at: Duration,
    position_m: [f64; 3],
    rotation_wxyz: [f64; 4],
}

#[test]
fn new_samples_roundtrip_and_the_frozen_old_reader_preserves_every_old_sample() {
    let trace = recorded_frame();
    let folder = Scratch::new();
    let bytes = folder.roundtrip(&trace);
    assert_eq!(bytes, calib_attempt::to_bytes(&trace).unwrap());
    let mut saved: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(saved["version"], 3);
    let events = saved["after"]["events"].as_array().unwrap();
    assert_eq!(events.len(), 5);
    assert_eq!(events[0]["kind"], "tracker");
    assert_eq!(
        events[0]["velocity_mps"],
        serde_json::json!([1.25, -2.5, 3.75])
    );
    assert_eq!(
        events[0]["angular_velocity_rps"],
        serde_json::json!([-0.625, 0.25, 4.5])
    );
    for event in saved["events"].as_array().unwrap() {
        assert!(event.get("velocity_mps").is_none());
        assert!(event.get("angular_velocity_rps").is_none());
    }
    let decoded: Vec<OldEvent> = serde_json::from_value(saved["after"]["events"].clone()).unwrap();
    assert_eq!(
        decoded
            .iter()
            .filter(|event| matches!(event, OldEvent::Unknown))
            .count(),
        3
    );
    let old_trace = legacy_after(&trace);
    let old_saved: Value =
        serde_json::from_slice(&calib_attempt::to_bytes(&old_trace).unwrap()).unwrap();
    let expected: Vec<OldEvent> =
        serde_json::from_value(old_saved["after"]["events"].clone()).unwrap();
    assert_eq!(
        decoded
            .into_iter()
            .filter(|event| !matches!(event, OldEvent::Unknown))
            .collect::<Vec<_>>(),
        expected
    );
    // Read an actual old-shaped record through the new production reader too.
    saved["after"]["events"] = old_saved["after"]["events"].clone();
    let path = folder.0.join("legacy-compatible.json");
    std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    assert_eq!(calib_attempt::read(&path).unwrap(), old_trace);
    let text = std::str::from_utf8(&bytes).unwrap();
    for identity in [
        "OpenUT-tracker-17",
        "SYNTHETIC-SERIAL",
        "synthetic-other-driver",
        "tracking_system",
        "serial_number",
    ] {
        assert!(!text.contains(identity));
    }
    assert!(!text.contains(folder.0.to_str().unwrap()));
}

#[test]
fn a_full_minute_preserves_all_five_streams_and_stays_below_six_megabytes() {
    let (mut flow, completed) = completed_flow();
    let mut schedule = Vec::new();
    for index in 0..7_500 {
        schedule.push((Duration::from_millis(index * 8), true));
    }
    for index in 0..1_800 {
        schedule.push((Duration::from_nanos(index * 1_000_000_000 / 30), false));
    }
    schedule.sort_by_key(|(at, tracker)| (*at, !tracker));
    for (elapsed, tracker) in schedule {
        let value = sample(completed + elapsed, elapsed.as_secs_f64() * 0.01);
        if tracker {
            flow.add_tracker_with_motion(TRACKER, value, VELOCITY, ANGULAR);
        } else {
            flow.add_controller(CONTROLLER, value);
            add_steamvr(&mut flow, TRACKER, CONTROLLER, value);
        }
    }
    flow.tick(completed + AFTER, 0);
    let trace = take_trace(&mut flow);
    let after = trace.after.as_ref().unwrap();
    assert_eq!(after.events.len(), 14_700);
    let mut counts = [0; 5];
    for event in &after.events {
        match event {
            AttemptEvent::TrackerMotion {
                velocity_mps,
                angular_velocity_rps,
                ..
            } => {
                counts[0] += 1;
                assert_eq!(*velocity_mps, Some(VELOCITY));
                assert_eq!(*angular_velocity_rps, Some(ANGULAR));
            }
            AttemptEvent::Controller { .. } => counts[1] += 1,
            AttemptEvent::SteamvrTracker {
                velocity_mps,
                angular_velocity_rps,
                ..
            } => {
                counts[2] += 1;
                assert_eq!(*velocity_mps, VELOCITY);
                assert_eq!(*angular_velocity_rps, ANGULAR);
            }
            AttemptEvent::ControllerDisplay { horizon_s, .. } => {
                counts[3] += 1;
                assert_eq!(*horizon_s, 0.02);
            }
            AttemptEvent::SteamvrTrackerDisplay { horizon_s, .. } => {
                counts[4] += 1;
                assert_eq!(*horizon_s, 0.02);
            }
            _ => panic!("unexpected sample in the full-minute recording"),
        }
    }
    assert_eq!(counts, [7_500, 1_800, 1_800, 1_800, 1_800]);
    let bytes = calib_attempt::to_bytes(&trace).unwrap();
    eprintln!(
        "full-minute synthetic calibration record: {} bytes",
        bytes.len()
    );
    assert!(bytes.len() <= 6 * 1024 * 1024, "{} bytes", bytes.len());
    let folder = Scratch::new();
    assert_eq!(folder.roundtrip(&trace), bytes);
}

#[test]
fn recorded_motion_and_steamvr_samples_do_not_change_fit_replay_or_existing_overlap_metrics() {
    let (mut flow, completed) = completed_flow();
    let (_, alignment) = flow.active();
    for frame in 0..=100 {
        let elapsed = Duration::from_nanos(frame * 1_000_000_000 / 30);
        let at = completed + elapsed;
        let raw = tracker_pose(elapsed.as_secs_f64());
        let aligned = alignment.apply(raw);
        flow.add_tracker_with_motion(TRACKER, TimedSample { at, pose: raw }, VELOCITY, ANGULAR);
        flow.add_controller(
            CONTROLLER,
            TimedSample {
                at,
                pose: Pose {
                    position: aligned.position
                        + aligned.rotation.rotate(Vec3::new(0.0, 0.0, -0.08)),
                    rotation: aligned.rotation,
                },
            },
        );
        add_steamvr(&mut flow, TRACKER, CONTROLLER, sample(at, 0.25));
    }
    flow.shutdown_at(completed + Duration::from_secs(4));
    let trace = take_trace(&mut flow);
    let old = legacy_after(&trace);
    let replayed = replay_attempt(&trace, trace.config.clone()).unwrap();
    let baseline = replay_attempt(&old, old.config.clone()).unwrap();
    assert_eq!(replayed.trace.events, baseline.trace.events);
    assert_eq!(replayed.trace.diagnostics, baseline.trace.diagnostics);
    assert_eq!(replayed.trace.after, trace.after);
    let mut actual = Vec::new();
    let mut expected = Vec::new();
    write_overlap_report(&mut actual, &trace, &replayed, &trace, &replayed).unwrap();
    write_overlap_report(&mut expected, &old, &baseline, &old, &baseline).unwrap();
    let actual = String::from_utf8(actual).unwrap();
    let expected = String::from_utf8(expected).unwrap();
    let (actual_overlap, actual_discrepancy) = actual.split_once("ずれの切り分け\n").unwrap();
    let (expected_overlap, expected_discrepancy) = expected.split_once("ずれの切り分け\n").unwrap();
    assert_eq!(actual_overlap.as_bytes(), expected_overlap.as_bytes());
    assert!(actual_overlap.contains("overlap duration_s"));
    assert!(actual_discrepancy.contains("vr_timing zero"));
    assert!(expected_discrepancy.contains("記録に SteamVR の中の姿勢がない"));
    assert!(!actual_discrepancy.contains("記録に SteamVR の中の姿勢がない"));
    assert!(actual_discrepancy.lines().any(|line| {
        line.starts_with("residual_bin steamvr_zero ") && !line.ends_with("median_mm −")
    }));
    assert!(!expected_discrepancy.contains("residual_bin steamvr_zero "));
}

#[test]
fn malformed_added_numbers_are_rejected_by_the_actual_record_writer() {
    let original = recorded_frame();
    for changed in 0..6 {
        let mut trace = original.clone();
        for event in &mut trace.after.as_mut().unwrap().events {
            match (changed, event) {
                (0, AttemptEvent::TrackerMotion { velocity_mps, .. }) => {
                    *velocity_mps = Some(Vec3::new(f64::NAN, 0.0, 0.0))
                }
                (
                    1,
                    AttemptEvent::TrackerMotion {
                        angular_velocity_rps,
                        ..
                    },
                ) => *angular_velocity_rps = Some(Vec3::new(f64::INFINITY, 0.0, 0.0)),
                (2, AttemptEvent::SteamvrTracker { velocity_mps, .. }) => {
                    *velocity_mps = Vec3::new(f64::NAN, 0.0, 0.0)
                }
                (
                    3,
                    AttemptEvent::SteamvrTracker {
                        angular_velocity_rps,
                        ..
                    },
                ) => *angular_velocity_rps = Vec3::new(f64::INFINITY, 0.0, 0.0),
                (4, AttemptEvent::ControllerDisplay { horizon_s, .. }) => *horizon_s = f64::NAN,
                (5, AttemptEvent::SteamvrTrackerDisplay { horizon_s, .. }) => {
                    *horizon_s = f64::INFINITY
                }
                _ => {}
            }
        }
        assert_eq!(
            calib_attempt::to_bytes(&trace).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
        let folder = Scratch::new();
        assert_eq!(
            calib_attempt::write(&folder.0, &trace).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
        assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 0);
    }
}

#[test]
fn pipeline_motion_keeps_received_vectors_before_mapping_and_outbound_velocity_gates() {
    let velocity = [12.125, -2.25, 0.1_f32];
    let angular = [24.625, 0.25, -0.3_f32];
    let [vx, vy, vz] = velocity.map(f64::from);
    let [gx, gy, gz] = angular.map(f64::from);
    for enabled in [false, true] {
        let mut pipeline = Pipeline::new(
            NonZeroU32::new(17).unwrap(),
            0,
            "-z+x+y".parse().unwrap(),
            "+z+y-x".parse::<BodyRotation>().unwrap(),
        )
        .with_prediction(enabled, 0)
        .with_angular_velocity(if enabled {
            AngularVelocity::Body
        } else {
            AngularVelocity::Off
        });
        pipeline.set_calibration(
            "+x+z-y".parse().unwrap(),
            Calibration::new(37.0_f64.to_radians(), Vec3::new(1.0, 2.0, 3.0), 1.05),
        );
        for at in [1, 2] {
            let packets = pipeline.apply_event(
                at,
                at + 7,
                &DongleEvent::Pose {
                    tracker: TrackerLabel('A'),
                    sample: PoseSample {
                        sequence: at as u8,
                        buttons_raw: 0,
                        position_m: [0.125, -0.25, 0.5],
                        rotation_wxyz: [0.5; 4],
                        velocity_m_s: velocity,
                        angular_velocity_rad_s: angular,
                        unknown_34_35: [0; 2],
                        tracking_status: 2,
                        tracking_flags: 0,
                        extra: Vec::new(),
                    },
                },
            );
            let motion = pipeline.take_tracker_motion().unwrap();
            assert_eq!(motion.velocity_mps, Vec3::new(vx, vy, vz));
            assert_eq!(motion.angular_velocity_rps, Vec3::new(gx, gy, gz));
            assert_eq!(
                motion.sample,
                Some(TimedSample {
                    at: Duration::from_micros(at),
                    pose: Pose {
                        position: Vec3::new(0.125, -0.25, 0.5),
                        rotation: Quat::new(0.5, 0.5, 0.5, 0.5),
                    },
                })
            );
            assert!(pipeline.take_tracker_motion().is_none());
            let Payload::Pose(output) = &packets.last().unwrap().payload else {
                panic!("expected the emitted pose");
            };
            assert_eq!(output.velocity, [0.0; 3]);
            assert_eq!(output.angular_velocity, [0.0; 3]);
        }
        assert_eq!(pipeline.stats().zeroed_velocity_samples, u64::from(enabled));
        assert_eq!(
            pipeline.stats().zeroed_angular_velocity_samples,
            2 * u64::from(enabled)
        );
    }
}

#[test]
fn pipeline_name_mapping_uses_the_actual_name_and_omits_letter_fallback() {
    let names = TrackerNames::from_json(
        &serde_json::to_vec(&serde_json::json!({
            "schema": 2,
            "next": 8,
            "rows": [{
                "id": "a000000001",
                "number": 7,
                "last_seen_utc": "1970-01-01"
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    // This endpoint and its private table row are entirely synthetic.
    let mut bytes = vec![0x28, 0xa0, 0, 0, 0xa0, 0, 0, 0, 1, 0x10, 1, 37];
    let mut pose = [0; 37];
    pose[14..16].copy_from_slice(&0x3c00_u16.to_le_bytes());
    pose[36] = 2;
    bytes.extend(pose);
    let report = RawReport {
        mono_us: 8_000,
        wall_ms: 0,
        bytes,
    };
    for (names, expected) in [(None, Vec::new()), (Some(names), vec![(0, 7)])] {
        let mut pipeline = Pipeline::new(
            NonZeroU32::new(17).unwrap(),
            0,
            AxisMap::IDENTITY,
            BodyRotation::IDENTITY,
        )
        .with_identify_wait_ms(0);
        if let Some(names) = names {
            pipeline = pipeline.with_tracker_names(names, |_| Ok(()));
        }
        assert!(pipeline.tracker_name_numbers().is_empty());
        let packets = pipeline.report(&report, report.mono_us);
        assert!(matches!(
            packets.last().map(|packet| &packet.payload),
            Some(Payload::Pose(output)) if output.device == 0
        ));
        assert_eq!(pipeline.tracker_name_numbers(), expected);
    }
}
