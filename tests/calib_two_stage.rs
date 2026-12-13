//! Acceptance coverage for applying staged fits at consecutive poll boundaries.

use std::path::{Path, PathBuf};
use std::time::Duration;

use openut::calib_attempt::{self, AfterEnd, AttemptEnd, AttemptEvent};
use openut::calib_flow::{
    CalibrationAttempt, CalibrationFailure, CalibrationFlow, CalibrationFlowConfig,
    CalibrationRecord, CalibrationStatus, SaveWriteResult, replay_attempt,
};
use openut_space::calib::{ScaleMethod, TimedSample};
use openut_space::fingerprint::SpaceFingerprint;
use openut_space::{AxisMap, Calibration, Pose, Quat, Vec3};

const POLL: Duration = Duration::from_millis(35);
const UNIX_S: u64 = 1_800_000_000;

fn fixtures() -> [PathBuf; 2] {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/calib-attempts");
    [
        root.join("2026-12-01-scale-out-of-range.json"),
        root.join("2026-12-01-grip-slipped.json"),
    ]
}

fn fingerprint(id: u64) -> SpaceFingerprint {
    SpaceFingerprint::new(
        id,
        Pose {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        },
        None,
    )
    .unwrap()
}

fn previous() -> CalibrationRecord {
    CalibrationRecord {
        axis_map: "+z+y-x".parse().unwrap(),
        calibration: Calibration::new(-0.4, Vec3::new(2.0, -0.5, 1.5), 1.03),
        position_rms_m: 0.003,
        sample_count: 300,
        offset_ms: 15,
        created_at_unix_s: UNIX_S - 1,
        fingerprint: fingerprint(1),
    }
}

struct Boundary {
    flow: CalibrationFlow,
    at: Duration,
    record: Option<CalibrationRecord>,
}

fn boundary(path: &Path, configure: impl FnOnce(&mut CalibrationFlowConfig)) -> Boundary {
    let trace = calib_attempt::read(path).unwrap();
    let mut config = trace.config.clone();
    config.fit.scale_method = ScaleMethod::Staged;
    configure(&mut config);
    let mut flow = CalibrationFlow::new(config, AxisMap::IDENTITY, Some(previous()));
    flow.set_fingerprint(Some(fingerprint(1)));
    assert!(flow.start_at(Duration::ZERO, trace.started_at_unix_ms));
    let prior = (previous().axis_map, previous().calibration);
    for event in trace.events {
        match event {
            AttemptEvent::TrackerMotion { .. }
            | AttemptEvent::SteamvrTracker { .. }
            | AttemptEvent::ControllerDisplay { .. }
            | AttemptEvent::SteamvrTrackerDisplay { .. } => {
                panic!("after-only sample in pre-completion fixture")
            }
            AttemptEvent::Tracker { device, sample } => flow.add_tracker(device, sample),
            AttemptEvent::Controller { device, sample } => {
                flow.add_controller(device, sample);
            }
            AttemptEvent::Tick { at } => {
                let record = flow.tick(at, UNIX_S);
                if record.is_some() || flow.active() != prior {
                    return Boundary { flow, at, record };
                }
                assert!(
                    flow.is_collecting(),
                    "unexpected terminal state: {:?}",
                    flow.view().status
                );
            }
        }
    }
    panic!("fixture did not reach a fit boundary: {path:?}");
}

fn staged_boundary(path: &Path) -> Boundary {
    let b = boundary(path, |_| {});
    assert!(b.record.is_none());
    assert_eq!(b.flow.active().1.scale, 1.0);
    assert!(matches!(
        b.flow.view().status,
        CalibrationStatus::Collecting {
            progress: 99,
            counting: false,
            hint: None,
            ..
        }
    ));
    assert!(b.flow.is_collecting());
    assert!(
        b.flow.collection_window().is_none(),
        "accepted poses must stop at T1"
    );
    b
}

fn finish_written(mut b: Boundary) -> (CalibrationAttempt, CalibrationRecord) {
    let t2_at = b.at + POLL;
    let record = b.flow.tick(t2_at, UNIX_S).expect("next poll solves T2");
    assert_eq!(b.flow.view().status, CalibrationStatus::Saving);
    assert_eq!(b.flow.active(), (record.axis_map, record.calibration));
    let mut writes = Vec::new();
    let result = b
        .flow
        .poll_save(t2_at, true, |value| {
            writes.push(*value);
            SaveWriteResult {
                finished_at: t2_at,
                result: Ok(()),
            }
        })
        .unwrap();
    assert!(result.result.is_ok());
    assert_eq!(writes, [record]);
    assert!(matches!(
        b.flow.view().status,
        CalibrationStatus::Completed { .. }
    ));
    assert_eq!(b.flow.active(), (record.axis_map, record.calibration));
    b.flow.finish_after_at(t2_at + POLL, AfterEnd::Shutdown);
    let attempt = b.flow.take_attempts().pop().unwrap();
    assert_eq!(attempt.trace.end, AttemptEnd::Completed);
    let diagnostics = attempt.trace.diagnostics.as_ref().unwrap();
    assert_eq!(diagnostics.stage1_applied_at, Some(b.at));
    assert_eq!(diagnostics.stage2_applied_at, Some(t2_at));
    assert_eq!(
        diagnostics.fit.as_ref().unwrap().fit.unwrap().calibration,
        record.calibration
    );
    (attempt, record)
}

#[test]
fn staged_fit_applies_t1_then_t2_and_persists_only_t2() {
    for path in fixtures() {
        let b = staged_boundary(&path);
        let first = b.flow.active();
        let (attempt, record) = finish_written(b);
        let diagnostics = attempt
            .trace
            .diagnostics
            .as_ref()
            .unwrap()
            .fit
            .as_ref()
            .unwrap();
        let stage1 = diagnostics.stage1.unwrap().fit;
        assert_eq!(first, (stage1.axis_map, stage1.calibration));
        assert_ne!(first.1.scale, record.calibration.scale);
        assert_eq!(stage1.calibration.yaw_rad, record.calibration.yaw_rad);
    }
}

#[test]
fn staged_trace_replays_both_transform_values_and_original_application_timestamps() {
    for path in fixtures() {
        let (attempt, _) = finish_written(staged_boundary(&path));
        let replayed = replay_attempt(&attempt.trace, attempt.trace.config.clone()).unwrap();
        assert_eq!(replayed.trace.end, AttemptEnd::Completed);
        let original = attempt.trace.diagnostics.as_ref().unwrap();
        let replayed = replayed.trace.diagnostics.as_ref().unwrap();
        assert_eq!(replayed.stage1_applied_at, original.stage1_applied_at);
        assert_eq!(replayed.stage2_applied_at, original.stage2_applied_at);
        assert_eq!(replayed.fit, original.fit);
    }
}

#[test]
fn later_samples_are_ignored_and_stage_two_runs_after_the_collection_deadline() {
    let path = &fixtures()[0];
    let (baseline, expected) = finish_written(staged_boundary(path));
    let mut b = staged_boundary(path);
    for i in 1..=5 {
        let sample = TimedSample {
            at: b.at + Duration::from_millis(i),
            pose: Pose {
                position: Vec3::new(10_000.0, -9_000.0, 8_000.0),
                rotation: Quat::IDENTITY,
            },
        };
        b.flow.add_tracker(0, sample);
        assert!(!b.flow.add_controller(0, sample));
    }
    let late = Duration::from_secs(30);
    assert!(late > b.at);
    let record = b
        .flow
        .tick(late, UNIX_S)
        .expect("ready samples survive the deadline");
    assert_eq!(record, expected);
    b.flow.finish_save(true);
    let delayed = b.flow.take_attempts().pop().unwrap();
    let delayed_diagnostics = delayed.trace.diagnostics.as_ref().unwrap();
    assert_eq!(delayed_diagnostics.stage2_applied_at, Some(late));
    assert_eq!(
        delayed_diagnostics.fit,
        baseline.trace.diagnostics.as_ref().unwrap().fit
    );
    assert_eq!(
        delayed
            .trace
            .events
            .iter()
            .filter(|event| !matches!(event, AttemptEvent::Tick { .. }))
            .count(),
        baseline
            .trace
            .events
            .iter()
            .filter(|event| !matches!(event, AttemptEvent::Tick { .. }))
            .count()
    );
}

#[derive(Clone, Copy, Debug)]
enum Interrupt {
    Cancel,
    SpaceChanged,
    SteamvrQuit,
    Shutdown,
}

#[test]
fn interruptions_restore_the_previous_axis_and_transform_from_each_provisional_stage() {
    let prior = (previous().axis_map, previous().calibration);
    for after_second in [false, true] {
        for interrupt in [
            Interrupt::Cancel,
            Interrupt::SpaceChanged,
            Interrupt::SteamvrQuit,
            Interrupt::Shutdown,
        ] {
            let mut b = staged_boundary(&fixtures()[0]);
            let now = b.at + POLL;
            if after_second {
                assert!(b.flow.tick(now, UNIX_S).is_some());
            }
            assert_ne!(b.flow.active(), prior);
            let end = match interrupt {
                Interrupt::Cancel => {
                    b.flow.cancel_at(now);
                    AttemptEnd::Cancelled
                }
                Interrupt::SpaceChanged => {
                    b.flow.set_fingerprint_at(Some(fingerprint(2)), now);
                    AttemptEnd::Failed(CalibrationFailure::SpaceChanged)
                }
                Interrupt::SteamvrQuit => {
                    b.flow.set_fingerprint_at(None, now);
                    AttemptEnd::Failed(CalibrationFailure::SpaceUnavailable)
                }
                Interrupt::Shutdown => {
                    b.flow.shutdown_at(now);
                    AttemptEnd::Cancelled
                }
            };
            assert_eq!(
                b.flow.active(),
                prior,
                "stage2={after_second}, {interrupt:?}"
            );
            assert!(!b.flow.is_collecting());
            assert!(
                b.flow
                    .poll_save(now, true, |_| panic!(
                        "interrupted provisional fit must not be written"
                    ))
                    .is_none()
            );
            let attempt = b.flow.take_attempts().pop().unwrap();
            assert_eq!(
                attempt.trace.end, end,
                "stage2={after_second}, {interrupt:?}"
            );
            assert_eq!(
                attempt
                    .trace
                    .diagnostics
                    .as_ref()
                    .unwrap()
                    .stage2_applied_at
                    .is_some(),
                after_second
            );
        }
    }
}

#[test]
fn out_of_range_second_stage_restores_the_previous_transform_without_writing() {
    let mut b = boundary(&fixtures()[0], |config| {
        config.fit.min_scale = 1.05;
        config.fit.max_scale = 1.10;
    });
    assert!(
        b.record.is_none(),
        "range checks must occur after temporary T1"
    );
    assert_eq!(b.flow.active().1.scale, 1.0);
    assert!(b.flow.tick(b.at + POLL, UNIX_S).is_none());
    assert_eq!(
        b.flow.view().status,
        CalibrationStatus::Failed(CalibrationFailure::ScaleOutOfRange)
    );
    assert_eq!(
        b.flow.active(),
        (previous().axis_map, previous().calibration)
    );
    let attempt = b.flow.take_attempts().pop().unwrap();
    assert_eq!(
        attempt.trace.end,
        AttemptEnd::Failed(CalibrationFailure::ScaleOutOfRange)
    );
    assert!(
        attempt
            .trace
            .diagnostics
            .as_ref()
            .unwrap()
            .stage1_applied_at
            .is_some()
    );
    assert!(
        attempt
            .trace
            .diagnostics
            .as_ref()
            .unwrap()
            .stage2_applied_at
            .is_none()
    );
}

#[test]
fn failed_persistence_restores_previous_and_retry_keeps_the_frozen_t2() {
    let mut b = staged_boundary(&fixtures()[0]);
    let now = b.at + POLL;
    let record = b.flow.tick(now, UNIX_S).unwrap();
    assert_eq!(b.flow.active(), (record.axis_map, record.calibration));
    assert!(
        b.flow
            .poll_save(now, false, |_| panic!("unknown destination must not write"))
            .is_none()
    );
    assert_eq!(
        b.flow.view().status,
        CalibrationStatus::Failed(CalibrationFailure::SaveFailed)
    );
    assert_eq!(
        b.flow.active(),
        (previous().axis_map, previous().calibration)
    );
    let failed = b.flow.take_attempts().pop().unwrap();
    assert_eq!(
        failed.trace.end,
        AttemptEnd::Failed(CalibrationFailure::SaveFailed)
    );
    assert!(b.flow.retry_save(now + POLL));
    let mut writes = 0;
    b.flow
        .poll_save(now + POLL, true, |saved| {
            writes += 1;
            assert_eq!(*saved, record);
            SaveWriteResult {
                finished_at: now + POLL,
                result: Ok(()),
            }
        })
        .unwrap();
    assert_eq!(writes, 1);
    assert_eq!(b.flow.active(), (record.axis_map, record.calibration));
}

#[test]
fn joint_and_unavailable_second_stages_keep_the_single_poll_save_timing() {
    for case in 0..5 {
        let mut b = boundary(&fixtures()[0], |config| match case {
            0 => config.fit.scale_method = ScaleMethod::Joint,
            1 => config.fit.fix_scale = true,
            2 => config.fit.scale_observability_min_m = 100.0,
            3 => config.fit.scale_jackknife_blocks = 10_000,
            4 => {
                config.fit.scale_prior_sd = 0.0;
                config.fit.scale_se_max = 0.0;
            }
            _ => unreachable!(),
        });
        let record = b
            .record
            .expect("fallback must save in the original fit poll");
        assert_eq!(b.flow.view().status, CalibrationStatus::Saving);
        assert_eq!(
            b.flow.active(),
            (previous().axis_map, previous().calibration)
        );
        b.flow.finish_save(true);
        assert_eq!(b.flow.active(), (record.axis_map, record.calibration));
        let attempt = b.flow.take_attempts().pop().unwrap();
        assert_eq!(attempt.trace.elapsed, b.at);
        let diagnostics = attempt.trace.diagnostics.unwrap();
        assert_eq!(diagnostics.stage1_applied_at, None);
        assert_eq!(diagnostics.stage2_applied_at, None);
    }
}

#[test]
fn exhausted_write_retries_restore_previous_after_temporary_t2() {
    let mut b = staged_boundary(&fixtures()[0]);
    let now = b.at + POLL;
    let record = b.flow.tick(now, UNIX_S).unwrap();
    let mut writes = 0;
    for elapsed_ms in [0, 500, 1_000, 1_500, 2_000] {
        let at = now + Duration::from_millis(elapsed_ms);
        let result = b.flow.poll_save(at, true, |candidate| {
            writes += 1;
            assert_eq!(*candidate, record);
            SaveWriteResult {
                finished_at: at,
                result: Err(std::io::ErrorKind::PermissionDenied),
            }
        });
        assert!(result.unwrap().result.is_err());
        if elapsed_ms < 2_000 {
            assert_eq!(b.flow.active(), (record.axis_map, record.calibration));
            assert_eq!(b.flow.view().status, CalibrationStatus::Saving);
        }
    }
    assert_eq!(writes, 5);
    assert_eq!(
        b.flow.active(),
        (previous().axis_map, previous().calibration)
    );
    assert_eq!(
        b.flow.view().status,
        CalibrationStatus::Failed(CalibrationFailure::SaveFailed)
    );
    let attempt = b.flow.take_attempts().pop().unwrap();
    assert_eq!(
        attempt.trace.end,
        AttemptEnd::Failed(CalibrationFailure::SaveFailed)
    );
    assert_eq!(attempt.trace.diagnostics.unwrap().save_retries, 4);
}
