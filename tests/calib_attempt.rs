use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use openut::calib_attempt::{self, AttemptEnd, AttemptEvent};
use openut::calib_attempt_report;
use openut::calib_flow::{
    CalibrationAttempt, CalibrationFailure, CalibrationFlow, CalibrationStatus, replay_attempt,
};
use openut_space::calib::{CalibrationConfig, CalibrationStage, TimedSample};
use openut_space::fingerprint::SpaceFingerprint;
use openut_space::{AxisMap, Calibration, Pose, Quat, Vec3};

const START: Duration = Duration::from_secs(10);
const STARTED_AT_UNIX_MS: u64 = 1_795_927_800_123;
const TRACKER: u32 = 2;
const CONTROLLER: u32 = 41;
const SAMPLE_COUNT: u64 = 150;
const SYNTHETIC_UNIVERSE: u64 = 82_734_619_054_128;
const SYNTHETIC_USER_DIR: &str = "synthetic-calibration-user";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "openut-{SYNTHETIC_USER_DIR}-{}-{id}",
            std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn dir(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn flow(config: CalibrationConfig) -> CalibrationFlow {
    let mut flow = CalibrationFlow::new(config, AxisMap::IDENTITY, None);
    flow.set_fingerprint(SpaceFingerprint::new(
        SYNTHETIC_UNIVERSE,
        Pose {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        },
        Some([2.5, 3.0]),
    ));
    assert!(flow.start_at(START, STARTED_AT_UNIX_MS));
    flow
}

fn tracker_pose(ms: u64) -> Pose {
    let t = Duration::from_millis(ms).as_secs_f64();
    let phase = t * TAU / 3.2;
    let (pitch_sin, pitch_cos) =
        (0.5 * (0.83 * (2.28 * t).sin() + 0.22 * (3.4 * t).cos())).sin_cos();
    let (roll_sin, roll_cos) =
        (0.5 * (0.68 * (1.6 * t + 0.4).sin() + 0.18 * (4.85 * t).sin())).sin_cos();
    Pose {
        position: Vec3::new(
            0.42 * phase.sin(),
            1.05 + 0.16 * (1.2 * t + 0.3).sin(),
            0.35 * (2.0 * phase).sin(),
        ),
        rotation: Quat::yaw(0.66 * (1.2 * t).sin() + 0.24 * (4.3 * t).sin())
            * Quat::new(pitch_cos, pitch_sin, 0.0, 0.0)
            * Quat::new(roll_cos, 0.0, 0.0, roll_sin),
    }
}

fn feed_motion(flow: &mut CalibrationFlow, with_controller: bool) {
    let alignment = Calibration::new(37.0_f64.to_radians(), Vec3::new(-0.34, 0.42, 0.22), 0.98);
    for index in 0..SAMPLE_COUNT {
        let controller_ms = 200 + index * 32;
        let tracker_ms = controller_ms + 11;
        flow.add_tracker(
            TRACKER,
            TimedSample {
                at: START + Duration::from_millis(tracker_ms - 40),
                pose: tracker_pose(tracker_ms),
            },
        );
        if with_controller {
            let expected = alignment.apply(tracker_pose(controller_ms));
            flow.add_controller(
                CONTROLLER,
                TimedSample {
                    at: START + Duration::from_millis(controller_ms),
                    pose: Pose {
                        position: expected.position
                            + expected.rotation.rotate(Vec3::new(0.06, -0.035, 0.027))
                                * alignment.scale,
                        rotation: expected.rotation * Quat::yaw(0.38),
                    },
                },
            );
        }
    }
}

fn one_attempt(flow: &mut CalibrationFlow) -> CalibrationAttempt {
    let mut attempts = flow.take_attempts();
    assert_eq!(attempts.len(), 1);
    assert!(flow.take_attempts().is_empty());
    attempts.pop().unwrap()
}

fn render(attempt: &CalibrationAttempt) -> String {
    let mut buffer = Vec::new();
    calib_attempt_report::write_report(&mut buffer, attempt).unwrap();
    String::from_utf8(buffer).unwrap()
}

fn assert_roundtrip(attempt: &CalibrationAttempt) -> String {
    let scratch = Scratch::new();
    calib_attempt::write(scratch.dir(), &attempt.trace).unwrap();
    let mut entries = std::fs::read_dir(scratch.dir()).unwrap();
    let path = entries.next().unwrap().unwrap().path();
    assert!(entries.next().is_none());

    let loaded = calib_attempt::read(&path).unwrap();
    assert_eq!(loaded.started_at_unix_ms, STARTED_AT_UNIX_MS);
    assert_eq!(loaded.config, attempt.trace.config);
    assert_eq!(loaded.elapsed, attempt.trace.elapsed);
    assert_eq!(loaded.end, attempt.trace.end);
    assert_eq!(loaded.events.len(), attempt.trace.events.len());
    for (index, (loaded, original)) in loaded.events.iter().zip(&attempt.trace.events).enumerate() {
        assert_eq!(loaded, original, "roundtrip changed event {index}");
    }

    let replayed = replay_attempt(&loaded, loaded.config.clone()).unwrap();
    assert_eq!(replayed.trace.end, attempt.trace.end);
    let report = render(attempt);
    assert_eq!(render(&replayed), report);
    let run = Command::new(env!("CARGO_BIN_EXE_openut"))
        .arg("calib-replay")
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, report.as_bytes());

    let json = std::fs::read_to_string(&path).unwrap();
    let universe = SYNTHETIC_UNIVERSE.to_string();
    for private in [
        SYNTHETIC_USER_DIR,
        "fingerprint",
        "serial_number",
        "network_address",
        universe.as_str(),
    ] {
        assert!(!json.contains(private), "attempt contains {private}");
        assert!(!report.contains(private), "report contains {private}");
    }
    report
}

#[test]
fn a_successful_attempt_roundtrips_through_file_and_replay() {
    let mut flow = flow(CalibrationConfig::default());
    feed_motion(&mut flow, true);
    let solved = flow
        .tick(START + Duration::from_secs(8), STARTED_AT_UNIX_MS / 1_000)
        .expect("both recorded streams provide enough motion to fit");
    assert!(solved.sample_count > 100);
    flow.finish_save(true);

    let attempt = one_attempt(&mut flow);
    assert_eq!(attempt.trace.end, AttemptEnd::Completed);
    assert_eq!(attempt.trace.elapsed, Duration::from_secs(8));
    assert!(attempt.trace.events.iter().any(|event| matches!(
        event,
        AttemptEvent::Tracker { device: TRACKER, sample }
            if sample.at == Duration::from_millis(171)
    )));
    assert!(attempt.trace.events.iter().any(|event| matches!(
        event,
        AttemptEvent::Controller { device: CONTROLLER, sample }
            if sample.at == Duration::from_millis(200)
    )));
    let fit = attempt.fit.as_ref().expect("successful fit diagnostics");
    assert_eq!(fit.stage, CalibrationStage::Success);
    assert_eq!(fit.pairs.len(), 1);
    let pair = fit.pairs[0];
    assert_eq!((pair.tracker, pair.controller), (TRACKER, CONTROLLER));
    assert!(pair.correlation.is_some_and(|value| value >= 0.8));
    assert!(pair.sufficient_motion);
    assert_eq!(attempt.collection.trackers[0].sample_count, 150);
    assert_eq!(attempt.collection.controllers[0].sample_count, 150);
    let report = assert_roundtrip(&attempt);
    assert!(report.contains("終了 完了"));
    assert!(report.contains("最高相関"));
    assert!(report.contains("位置の残差"));
}

#[test]
fn a_failed_attempt_roundtrips_with_its_missing_controller_evidence() {
    let config = CalibrationConfig::default();
    let timeout = config.timeout;
    let mut flow = flow(config);
    feed_motion(&mut flow, false);
    assert!(
        flow.tick(START + timeout, STARTED_AT_UNIX_MS / 1_000)
            .is_none()
    );
    assert_eq!(
        flow.view().status,
        CalibrationStatus::Failed(CalibrationFailure::MissingControllerSamples)
    );

    let attempt = one_attempt(&mut flow);
    assert_eq!(
        attempt.trace.end,
        AttemptEnd::Failed(CalibrationFailure::MissingControllerSamples)
    );
    assert_eq!(attempt.trace.elapsed, timeout);
    assert!(
        attempt
            .trace
            .events
            .iter()
            .all(|event| !matches!(event, AttemptEvent::Controller { .. }))
    );
    assert_eq!(
        attempt.collection.pending_stage(),
        Some(CalibrationStage::MissingControllerSamples)
    );
    assert!(assert_roundtrip(&attempt).contains("最後の判定 コントローラーのサンプル不足"));
}

#[test]
fn cancelling_keeps_the_already_collected_samples() {
    let mut flow = flow(CalibrationConfig::default());
    let at = Duration::from_millis(200);
    flow.add_tracker(
        TRACKER,
        TimedSample {
            at: START + at,
            pose: tracker_pose(200),
        },
    );
    flow.cancel_at(START + Duration::from_secs(1));
    assert_eq!(flow.view().status, CalibrationStatus::Needed);

    let attempt = one_attempt(&mut flow);
    assert_eq!(attempt.trace.end, AttemptEnd::Cancelled);
    assert_eq!(attempt.trace.elapsed, Duration::from_secs(1));
    assert!(attempt.trace.events.iter().any(|event| matches!(
        event,
        AttemptEvent::Tracker { device: TRACKER, sample } if sample.at == at
    )));
    assert!(assert_roundtrip(&attempt).contains("終了 中止"));
}
