use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use openut::calib_attempt::{self, AfterEnd, AttemptEnd, AttemptEvent, AttemptTrace};
use openut::calib_attempt_report;
use openut::calib_flow::{
    CalibrationFailure, CalibrationFlow, CalibrationFlowConfig, CalibrationStatus, SaveWriteResult,
    replay_attempt,
};
use openut_space::calib::TimedSample;
use openut_space::fingerprint::SpaceFingerprint;
use openut_space::{AxisMap, Calibration, Pose, Quat, Vec3};

const START: Duration = Duration::from_secs(10);
const STARTED_AT_UNIX_MS: u64 = 1_795_927_800_123;
const TRACKER: u32 = 17;
const CONTROLLER: u32 = 41;
const AFTER_DURATION: Duration = Duration::from_secs(60);

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-calib-after-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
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

fn sample(at: Duration, x: f64) -> TimedSample {
    TimedSample {
        at,
        pose: Pose {
            position: Vec3::new(x, 1.25, -0.5),
            rotation: Quat::IDENTITY,
        },
    }
}

fn flow() -> CalibrationFlow {
    let mut config = CalibrationFlowConfig::default();
    config.fit.max_offset_ms = 0;
    config.fit.pair.refine_window_ms = 0;
    config.fit.known_axis_group = Some(AxisMap::IDENTITY.group());
    let mut flow = CalibrationFlow::new(config, AxisMap::IDENTITY, None);
    flow.set_fingerprint(Some(fingerprint(1)));
    assert!(flow.start_at(START, STARTED_AT_UNIX_MS));
    flow
}

/// The same synthetic pivot path used for the existing attempt roundtrip tests.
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

fn fitted_flow() -> (CalibrationFlow, Duration) {
    let mut flow = flow();
    let alignment = Calibration::new(37.0_f64.to_radians(), Vec3::new(-0.34, 0.42, 0.22), 1.0);
    for frame in 0..=30 * 30 {
        let elapsed = Duration::from_nanos(frame * 1_000_000_000 / 30);
        let at = START + elapsed;
        let raw = tracker_pose(elapsed.as_secs_f64());
        let aligned = alignment.apply(raw);
        // These lower-numbered devices stay still and must retain their own
        // anonymous slots rather than being replaced by the successful pair.
        flow.add_tracker(7, sample(at, 80.0));
        flow.add_controller(5, sample(at, -80.0));
        flow.add_tracker(TRACKER, TimedSample { at, pose: raw });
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
        if flow.tick(at, STARTED_AT_UNIX_MS / 1_000).is_some() {
            assert_eq!(flow.view().status, CalibrationStatus::Saving);
            return (flow, at);
        }
    }
    panic!("synthetic pivot path did not reach the saving state");
}

fn completed_flow() -> (CalibrationFlow, Duration) {
    let (mut flow, fitted_at) = fitted_flow();
    let completed_at = fitted_at + Duration::from_millis(17);
    flow.poll_save(completed_at, true, |_| SaveWriteResult {
        finished_at: completed_at,
        result: Ok(()),
    })
    .unwrap();
    assert!(matches!(
        flow.view().status,
        CalibrationStatus::Completed { .. }
    ));
    assert_eq!(
        flow.after_window(),
        Some(completed_at..=completed_at + AFTER_DURATION)
    );
    assert!(flow.take_attempts().is_empty());
    (flow, completed_at)
}

fn take_trace(flow: &mut CalibrationFlow) -> AttemptTrace {
    let mut attempts = flow.take_attempts();
    assert_eq!(attempts.len(), 1);
    assert!(flow.take_attempts().is_empty());
    attempts.remove(0).trace
}

fn write_trace(directory: &Path, trace: &AttemptTrace) -> PathBuf {
    calib_attempt::write(directory, trace).unwrap();
    let paths = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    assert_eq!(paths.len(), 1);
    paths[0].clone()
}

#[test]
fn finish_keeps_the_after_window_and_transform_without_another_write_trial_or_replay_change() {
    let (mut flow, fitted_at) = fitted_flow();
    let completed_at = fitted_at + Duration::from_millis(17);
    let mut writes = 0;
    flow.poll_save(completed_at, true, |_| {
        writes += 1;
        SaveWriteResult {
            finished_at: completed_at,
            result: Ok(()),
        }
    })
    .unwrap();
    assert!(matches!(
        flow.view().status,
        CalibrationStatus::Completed { .. }
    ));
    flow.set_button_start_allowed(true, completed_at);
    flow.set_overlay_visible_at(true, completed_at, 1);
    let active = flow.active();
    let window = flow.after_window();
    let before = completed_at + Duration::from_millis(250);
    flow.add_tracker(TRACKER, sample(before, 0.125));
    flow.add_controller(CONTROLLER, sample(before, 0.25));

    for (pressed, released) in [(300, 400), (1300, 1400)] {
        if pressed == 1300 {
            assert!(flow.acknowledge_completed(completed_at + Duration::from_secs(1)));
            assert_eq!(flow.view().status, CalibrationStatus::Calibrated);
            assert!(!flow.acknowledge_completed(completed_at + Duration::from_millis(1001)));
        }
        flow.observe_button(
            TRACKER,
            completed_at + Duration::from_millis(pressed - 1),
            false,
        );
        flow.observe_button(TRACKER, completed_at + Duration::from_millis(pressed), true);
        flow.observe_button(
            TRACKER,
            completed_at + Duration::from_millis(released),
            false,
        );
        assert!(!flow.start_button_at(completed_at + Duration::from_millis(released), 0));
    }
    flow.set_overlay_visible_at(false, completed_at + Duration::from_millis(1500), 2);
    assert_eq!(flow.view().status, CalibrationStatus::Calibrated);
    assert_eq!(flow.active(), active);
    assert_eq!(flow.after_window(), window);
    assert!(flow.collection_window().is_none());
    assert!(flow.take_attempts().is_empty());
    assert!(!flow.retry_save(completed_at + Duration::from_secs(2)));
    assert!(
        flow.poll_save(completed_at + Duration::from_secs(2), true, |_| {
            writes += 1;
            unreachable!("finishing must not write the result again")
        })
        .is_none()
    );
    assert_eq!(writes, 1);

    let after = completed_at + Duration::from_secs(3);
    flow.add_tracker(TRACKER, sample(after, 0.375));
    flow.add_controller(CONTROLLER, sample(after, 0.5));
    flow.tick(completed_at + AFTER_DURATION, 0);
    assert!(flow.after_window().is_none());
    let trace = take_trace(&mut flow);
    assert_eq!(trace.end, AttemptEnd::Completed);
    assert_eq!(trace.diagnostics.as_ref().unwrap().save_retries, 0);
    let after = trace.after.as_ref().unwrap();
    assert_eq!(after.end, AfterEnd::Elapsed);
    assert_eq!(after.events.len(), 4);
    let replayed = replay_attempt(&trace, trace.config.clone()).unwrap();
    assert_eq!(replayed.trace.end, trace.end);
    assert_eq!(replayed.trace.events, trace.events);
    assert_eq!(replayed.trace.diagnostics, trace.diagnostics);
    assert_eq!(replayed.trace.after, trace.after);
    assert_eq!(flow.active(), active);
    assert_eq!(flow.view().status, CalibrationStatus::Calibrated);
}

#[test]
fn after_uses_the_completed_clock_and_only_the_selected_pair_without_changing_the_ui() {
    let (mut flow, completed_at) = completed_flow();
    let completed_view = flow.view();
    let accepted_at = completed_at + Duration::from_millis(8);
    let raw = sample(accepted_at, 0.125);
    let controller = sample(accepted_at, 0.25);
    flow.add_tracker(TRACKER, raw);
    flow.add_controller(CONTROLLER, controller);
    flow.add_tracker(7, sample(accepted_at, 90.0));
    flow.add_controller(5, sample(accepted_at, -90.0));
    let invalid = TimedSample {
        at: accepted_at + Duration::from_millis(1),
        pose: Pose {
            position: Vec3::new(f64::NAN, 0.0, 0.0),
            rotation: Quat::IDENTITY,
        },
    };
    flow.add_tracker(TRACKER, invalid);
    flow.add_controller(CONTROLLER, invalid);
    flow.add_controller(
        CONTROLLER,
        TimedSample {
            at: accepted_at + Duration::from_millis(2),
            pose: Pose {
                position: Vec3::ZERO,
                rotation: Quat::new(0.0, 0.0, 0.0, 0.0),
            },
        },
    );
    assert_eq!(flow.view(), completed_view);
    flow.tick(completed_at + AFTER_DURATION - Duration::from_millis(1), 0);
    assert!(flow.take_attempts().is_empty());
    flow.tick(completed_at + AFTER_DURATION, 0);
    assert!(flow.after_window().is_none());
    // A late queued sample cannot extend a recording after its clock expired.
    flow.add_tracker(TRACKER, sample(completed_at + AFTER_DURATION, 20.0));
    flow.add_controller(CONTROLLER, sample(completed_at + AFTER_DURATION, 20.0));
    let trace = take_trace(&mut flow);
    assert_eq!(trace.end, AttemptEnd::Completed);
    let after = trace.after.as_ref().unwrap();
    let pair = trace.diagnostics.as_ref().unwrap().pair.unwrap();
    assert_eq!(
        (after.tracker, after.controller),
        (pair.tracker, pair.controller)
    );
    assert_eq!((after.tracker, after.controller), (1, 1));
    assert_eq!(after.end, AfterEnd::Elapsed);
    assert_eq!(after.events.len(), 2);
    assert_eq!(
        after.events,
        vec![
            AttemptEvent::Tracker {
                device: after.tracker,
                sample: TimedSample {
                    at: accepted_at - START,
                    ..raw
                },
            },
            AttemptEvent::Controller {
                device: after.controller,
                sample: TimedSample {
                    at: accepted_at - START,
                    ..controller
                },
            },
        ]
    );
    assert_eq!(flow.view(), completed_view);
    // The existing presentation transition remains independent of recording.
    flow.set_overlay_visible(true);
    flow.set_overlay_visible(false);
    assert_eq!(flow.view().status, CalibrationStatus::Calibrated);
}

#[test]
fn a_delayed_visibility_event_cannot_move_the_completed_clock_backwards() {
    let (mut flow, fitted_at) = fitted_flow();
    flow.set_overlay_visible_at(true, fitted_at, 1);
    let written_at = fitted_at + Duration::from_millis(17);
    flow.poll_save(written_at, true, |_| SaveWriteResult {
        finished_at: written_at,
        result: Ok(()),
    })
    .unwrap();
    assert_eq!(flow.view().status, CalibrationStatus::Saving);
    assert!(flow.after_window().is_none());

    let observed_at = written_at + Duration::from_millis(100);
    flow.tick(observed_at, 0);
    assert_eq!(flow.view().status, CalibrationStatus::Saving);
    // This hide was queued before the main thread's most recent observation.
    flow.set_overlay_visible_at(false, written_at - Duration::from_millis(1), 2);
    assert!(matches!(
        flow.view().status,
        CalibrationStatus::Completed { .. }
    ));
    let window = flow.after_window().unwrap();
    let started_at = *window.start();
    assert!(started_at >= observed_at);
    assert_eq!(*window.end(), started_at + AFTER_DURATION);
    assert!(flow.take_attempts().is_empty());

    let last_at = started_at + AFTER_DURATION - Duration::from_millis(1);
    flow.add_tracker(TRACKER, sample(last_at, 0.125));
    flow.tick(last_at, 0);
    assert!(flow.take_attempts().is_empty());
    flow.tick(started_at + AFTER_DURATION, 0);
    let trace = take_trace(&mut flow);
    let after = trace.after.unwrap();
    assert_eq!(after.end, AfterEnd::Elapsed);
    assert_eq!(after.events.len(), 1);
    match after.events[0] {
        AttemptEvent::Tracker { sample, .. } => assert_eq!(sample.at, last_at - START),
        _ => panic!("the final tracker sample must be preserved"),
    }
}

#[test]
fn a_late_tracker_input_does_not_discard_an_in_window_controller_still_in_the_queue() {
    let (mut flow, completed_at) = completed_flow();
    let deadline = completed_at + AFTER_DURATION;
    // Raw tracker delivery may precede draining an older SteamVR batch. An
    // out-of-window pose must not commit the attempt before that drain.
    flow.add_tracker(TRACKER, sample(deadline + Duration::from_millis(10), 20.0));
    assert_eq!(flow.after_window(), Some(completed_at..=deadline));
    assert!(flow.take_attempts().is_empty());
    let controller_at = deadline - Duration::from_millis(10);
    let controller = sample(controller_at, 0.25);
    flow.add_controller(CONTROLLER, controller);
    flow.tick(deadline + Duration::from_millis(10), 0);

    let trace = take_trace(&mut flow);
    let after = trace.after.unwrap();
    assert_eq!(after.end, AfterEnd::Elapsed);
    assert_eq!(
        after.events,
        vec![AttemptEvent::Controller {
            device: after.controller,
            sample: TimedSample {
                at: controller_at - START,
                ..controller
            },
        }]
    );
}

#[test]
fn every_external_end_keeps_the_partial_after_and_delivers_the_old_attempt_once() {
    for reason in [
        AfterEnd::NewAttempt,
        AfterEnd::SpaceChanged,
        AfterEnd::SteamvrQuit,
        AfterEnd::Shutdown,
    ] {
        let (mut flow, completed_at) = completed_flow();
        let at = completed_at + Duration::from_secs(3);
        flow.add_tracker(TRACKER, sample(at, 0.125));
        flow.add_controller(CONTROLLER, sample(at, 0.25));
        let end_at = at + Duration::from_secs(1);
        match reason {
            AfterEnd::NewAttempt => assert!(flow.start_at(end_at, STARTED_AT_UNIX_MS + 100_000)),
            AfterEnd::SpaceChanged => flow.set_fingerprint_at(Some(fingerprint(2)), end_at),
            AfterEnd::SteamvrQuit => flow.set_fingerprint_at(None, end_at),
            AfterEnd::Shutdown => flow.shutdown_at(end_at),
            AfterEnd::Elapsed => unreachable!(),
        }
        assert!(flow.after_window().is_none());
        let trace = take_trace(&mut flow);
        assert_eq!(trace.end, AttemptEnd::Completed);
        let after = trace.after.unwrap();
        assert_eq!(after.end, reason);
        assert_eq!(after.events.len(), 2);
    }
}

#[test]
fn failed_and_cancelled_attempts_do_not_create_after_records() {
    let mut cancelled = flow();
    cancelled.cancel_at(START + Duration::from_secs(1));
    let trace = take_trace(&mut cancelled);
    assert_eq!(trace.end, AttemptEnd::Cancelled);
    assert!(trace.after.is_none());
    assert!(cancelled.after_window().is_none());

    let mut failed = flow();
    failed.set_fingerprint_at(None, START + Duration::from_secs(1));
    let trace = take_trace(&mut failed);
    assert_eq!(
        trace.end,
        AttemptEnd::Failed(CalibrationFailure::SpaceUnavailable)
    );
    assert!(trace.after.is_none());

    let (mut unsaved, fitted_at) = fitted_flow();
    unsaved.poll_save(fitted_at, false, |_| {
        panic!("unknown destination must not write")
    });
    let trace = take_trace(&mut unsaved);
    assert_eq!(
        trace.end,
        AttemptEnd::Failed(CalibrationFailure::SaveFailed)
    );
    assert!(trace.after.is_none());
    let directory = Scratch::new();
    let path = write_trace(&directory.0, &trace);
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert!(json.get("after").is_none());
}

#[test]
fn after_roundtrips_in_version_three_and_does_not_enter_the_calibration_fit_or_report() {
    let (mut flow, completed_at) = completed_flow();
    flow.add_tracker(TRACKER, sample(completed_at + Duration::from_secs(1), 30.0));
    flow.add_controller(
        CONTROLLER,
        sample(completed_at + Duration::from_secs(1), -30.0),
    );
    flow.shutdown_at(completed_at + Duration::from_secs(2));
    let trace = take_trace(&mut flow);
    let directory = Scratch::new();
    let path = write_trace(&directory.0, &trace);
    let bytes = std::fs::read(&path).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["version"], 3);
    assert_eq!(json["after"]["end"], "shutdown");
    assert_eq!(calib_attempt::read(&path).unwrap(), trace);

    let mut without_after = trace.clone();
    without_after.after = None;
    let with = replay_attempt(&trace, trace.config.clone()).unwrap();
    let without = replay_attempt(&without_after, without_after.config.clone()).unwrap();
    assert_eq!(with.trace.end, without.trace.end);
    assert_eq!(with.trace.events, without.trace.events);
    assert_eq!(with.trace.diagnostics, without.trace.diagnostics);
    let mut with_report = Vec::new();
    let mut without_report = Vec::new();
    calib_attempt_report::write_summary(&mut with_report, &with).unwrap();
    calib_attempt_report::write_summary(&mut without_report, &without).unwrap();
    assert_eq!(with_report, without_report);

    let mut invalid = trace;
    if let AttemptEvent::Tracker { sample, .. } = &mut invalid.after.as_mut().unwrap().events[0] {
        sample.pose.position.x = f64::NAN;
    }
    let rejected = Scratch::new();
    assert_eq!(
        calib_attempt::write(&rejected.0, &invalid)
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::InvalidInput
    );
    assert_eq!(std::fs::read_dir(&rejected.0).unwrap().count(), 0);
}

#[test]
fn both_existing_recordings_keep_their_frozen_replay_results_without_an_after_field() {
    for (name, scale, count) in [
        (
            "2026-12-01-scale-out-of-range.json",
            0.987_195_911_251_008_3,
            185,
        ),
        ("2026-12-01-grip-slipped.json", 1.004_002_295_392_752_8, 184),
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/calib-attempts")
            .join(name);
        let original = std::fs::read(&path).unwrap();
        let trace = calib_attempt::read(&path).unwrap();
        assert!(trace.after.is_none());
        let result = replay_attempt(&trace, trace.config.clone()).unwrap();
        assert_eq!(result.trace.end, AttemptEnd::Completed);
        let fit = result.trace.diagnostics.unwrap().fit.unwrap().fit.unwrap();
        assert!((fit.calibration.scale - scale).abs() < 1e-10, "{name}");
        assert_eq!(fit.sample_count, count, "{name}");
        assert_eq!(std::fs::read(path).unwrap(), original);
    }
}

#[test]
fn a_full_minute_at_both_live_sample_rates_fits_under_the_existing_file_limit() {
    let (mut flow, completed_at) = completed_flow();
    let mut inputs = Vec::new();
    for index in 0..7_500 {
        inputs.push((Duration::from_millis(index * 8), true));
    }
    for index in 0..1_800 {
        inputs.push((Duration::from_nanos(index * 1_000_000_000 / 30), false));
    }
    inputs.sort_by_key(|(at, tracker)| (*at, !tracker));
    for (elapsed, tracker) in inputs {
        let value = sample(completed_at + elapsed, elapsed.as_secs_f64() * 0.01);
        if tracker {
            flow.add_tracker(TRACKER, value);
        } else {
            flow.add_controller(CONTROLLER, value);
        }
    }
    assert!(flow.take_attempts().is_empty());
    flow.tick(completed_at + AFTER_DURATION, 0);
    let trace = take_trace(&mut flow);
    let after = trace.after.as_ref().unwrap();
    assert_eq!(after.end, AfterEnd::Elapsed);
    assert_eq!(after.events.len(), 9_300);
    assert_eq!(
        after
            .events
            .iter()
            .filter(|event| matches!(event, AttemptEvent::Tracker { .. }))
            .count(),
        7_500
    );
    assert_eq!(
        after
            .events
            .iter()
            .filter(|event| matches!(event, AttemptEvent::Controller { .. }))
            .count(),
        1_800
    );
    let directory = Scratch::new();
    let path = write_trace(&directory.0, &trace);
    assert!(std::fs::metadata(&path).unwrap().len() < 16 * 1024 * 1024);
    assert_eq!(calib_attempt::read(&path).unwrap(), trace);
}
