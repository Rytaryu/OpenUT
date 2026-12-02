use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use openut::calib_attempt::{self, AttemptEnd, AttemptEvent};
use openut::calib_attempt_report;
use openut::calib_flow::{
    CalibrationAttempt, CalibrationFailure, CalibrationFlow, CalibrationFlowConfig,
    CalibrationRecord, CalibrationStatus, replay_attempt,
};
use openut_space::calib::{FitError, ScaleMode, TimedSample};
use openut_space::fingerprint::SpaceFingerprint;
use openut_space::{AxisMap, Calibration, Pose, Quat, Vec3};

const START: Duration = Duration::from_secs(10);
const STARTED_AT_UNIX_MS: u64 = 1_795_927_800_123;
const TRACKER: u32 = 2;
const CONTROLLER: u32 = 41;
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

fn flow(config: CalibrationFlowConfig) -> CalibrationFlow {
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

#[derive(Clone, Copy)]
enum PathKind {
    Flat,
    Pivot,
}

fn tracker_pose(seconds: f64, path: PathKind) -> Pose {
    let phase = seconds * TAU / 3.0;
    let x = 0.25 * phase.sin();
    let y = 0.15 * (2.0 * phase).sin();
    match path {
        PathKind::Flat => Pose {
            position: Vec3::new(x, y, -0.55),
            rotation: Quat::IDENTITY,
        },
        PathKind::Pivot => {
            let position = Vec3::new(x, y, -(0.55_f64.powi(2) - x * x - y * y).sqrt());
            let unit = position * 0.55_f64.recip();
            let rotation = Quat::new(1.0 - unit.z, unit.y, -unit.x, 0.0)
                .normalized()
                .unwrap();
            Pose { position, rotation }
        }
    }
}

fn feed_motion(
    flow: &mut CalibrationFlow,
    path: PathKind,
    with_controller: bool,
    max_seconds: u64,
) -> Option<CalibrationRecord> {
    let alignment = Calibration::new(37.0_f64.to_radians(), Vec3::new(-0.34, 0.42, 0.22), 1.0);
    for frame in 0..=max_seconds * 30 {
        let elapsed = Duration::from_nanos(frame * 1_000_000_000 / 30);
        let at = START + elapsed;
        let tracker_pose = tracker_pose(elapsed.as_secs_f64(), path);
        flow.add_tracker(
            TRACKER,
            TimedSample {
                at,
                pose: tracker_pose,
            },
        );
        if with_controller {
            let expected = alignment.apply(tracker_pose);
            flow.add_controller(
                CONTROLLER,
                TimedSample {
                    at,
                    pose: Pose {
                        position: expected.position
                            + expected.rotation.rotate(Vec3::new(0.0, 0.0, -0.08)),
                        rotation: expected.rotation * Quat::yaw(0.38),
                    },
                },
            );
        }
        let record = flow.tick(at, STARTED_AT_UNIX_MS / 1_000);
        if record.is_some() || !flow.is_collecting() {
            return record;
        }
    }
    None
}

fn config(known_group: bool) -> CalibrationFlowConfig {
    let mut config = CalibrationFlowConfig::default();
    config.fit.max_offset_ms = 0;
    config.fit.pair.refine_window_ms = 0;
    config.fit.known_axis_group = known_group.then(|| AxisMap::IDENTITY.group());
    config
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
    assert_eq!(loaded.diagnostics, attempt.trace.diagnostics);
    assert_eq!(loaded.events.len(), attempt.trace.events.len());
    for (index, (loaded, original)) in loaded.events.iter().zip(&attempt.trace.events).enumerate() {
        assert_eq!(loaded, original, "roundtrip changed event {index}");
    }

    let replayed = replay_attempt(&loaded, loaded.config.clone()).unwrap();
    assert_eq!(replayed.trace.end, attempt.trace.end);
    assert_eq!(replayed.trace.diagnostics, attempt.trace.diagnostics);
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
    let mut flow = flow(config(true));
    let solved = feed_motion(&mut flow, PathKind::Pivot, true, 20)
        .expect("both recorded streams provide enough figure-eight motion to fit");
    assert!(solved.sample_count > 100);
    flow.finish_save(true);

    let attempt = one_attempt(&mut flow);
    assert_eq!(attempt.trace.end, AttemptEnd::Completed);
    assert!(attempt.trace.events.iter().any(|event| matches!(
        event,
        AttemptEvent::Tracker { device: 0, sample } if sample.at.is_zero()
    )));
    assert!(attempt.trace.events.iter().any(|event| matches!(
        event,
        AttemptEvent::Controller { device: 0, sample } if sample.at.is_zero()
    )));
    let diagnostics = attempt.trace.diagnostics.as_ref().unwrap();
    let pair = diagnostics.pair.unwrap();
    assert_eq!((pair.tracker, pair.controller), (0, 0));
    assert!(pair.correlation >= 0.8);
    assert!(diagnostics.first_figure_eight_at.is_some());
    assert!(diagnostics.figure_eight_fraction > 0.8);
    assert!(diagnostics.fit_started_at.is_some());
    assert_eq!(
        diagnostics.fit.as_ref().unwrap().scale_mode,
        Some(ScaleMode::FixedUnobservable)
    );
    let report = assert_roundtrip(&attempt);
    for field in [
        "終了 完了",
        "時刻差",
        "位置の残差",
        "C1=1 C2=1 C3=1 C4=1",
        "組の J の比",
        "off_pivot_rms_m",
        "lever_se_m",
        "scale_mode FixedUnobservable",
        "scale_observability_min_m 0.010000 m",
    ] {
        assert!(report.contains(field), "{field}");
    }

    let forced = replay_with(&attempt, &["--scale-observability-min-m", "0"]);
    assert!(forced.contains("scale_mode Estimated"));
}

#[test]
fn a_failed_attempt_roundtrips_with_its_missing_controller_evidence() {
    let config = config(false);
    let timeout = config.fit.timeout;
    let mut flow = flow(config);
    assert!(feed_motion(&mut flow, PathKind::Flat, false, 20).is_none());
    assert_eq!(
        flow.view().status,
        CalibrationStatus::Failed(CalibrationFailure::NoMotion)
    );

    let attempt = one_attempt(&mut flow);
    assert_eq!(
        attempt.trace.end,
        AttemptEnd::Failed(CalibrationFailure::NoMotion)
    );
    assert_eq!(attempt.trace.elapsed, timeout);
    assert!(
        !attempt
            .trace
            .events
            .iter()
            .any(|event| matches!(event, AttemptEvent::Controller { .. }))
    );
    assert!(
        attempt
            .trace
            .diagnostics
            .as_ref()
            .unwrap()
            .samples
            .is_empty()
    );
    assert!(assert_roundtrip(&attempt).contains("終了 八の字の見本が不足"));
}

#[test]
fn replaying_a_flat_figure_eight_with_a_known_group_resolves_the_ambiguity() {
    let mut flow = flow(config(false));
    assert!(feed_motion(&mut flow, PathKind::Flat, true, 20).is_none());
    let attempt = one_attempt(&mut flow);
    let diagnostics = attempt.trace.diagnostics.as_ref().unwrap();
    assert_eq!(
        attempt.trace.end,
        AttemptEnd::Failed(CalibrationFailure::AxisMismatch)
    );
    assert_eq!(diagnostics.fit_error, Some(FitError::AxisMismatch));
    assert!(replay_with(&attempt, &["--known-axis-group", "none"]).contains("終了 軸の判定に失敗"));
    assert!(replay_with(&attempt, &["--known-axis-group", "+x+y+z"]).contains("終了 完了"));
    assert!(
        replay_with(&attempt, &["--known-axis-group", "+x+z+y"])
            .contains("既知の組と食い違いました")
    );
}

#[test]
fn version_two_real_attempts_migrate_and_replay_with_correct_rotations() {
    let cases = [
        // Replaying the saved event and tick boundaries gives 7.528 degrees here;
        // the 13-degree estimate in the fixture README was resampled at 30 Hz.
        ("2026-12-01-scale-out-of-range.json", 7.528, 0.951),
        ("2026-12-01-grip-slipped.json", 8.790, 1.017),
    ];

    for (file_name, expected_yaw_degrees, expected_scale) in cases {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/calib-attempts")
            .join(file_name);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["version"].as_u64(), Some(2), "{file_name}");

        let trace = calib_attempt::read(&path).unwrap();
        assert!(trace.config.fit.known_axis_group.is_none(), "{file_name}");
        let replayed = replay_attempt(&trace, trace.config.clone()).unwrap();
        assert_eq!(replayed.trace.end, AttemptEnd::Completed, "{file_name}");

        let diagnostics = replayed.trace.diagnostics.as_ref().unwrap();
        assert_eq!(diagnostics.fit_error, None, "{file_name}");
        let fit = diagnostics.fit.as_ref().unwrap().fit.unwrap();
        assert_eq!(fit.axis_map, AxisMap::IDENTITY, "{file_name}");
        assert!((0.9..=1.1).contains(&fit.calibration.scale), "{file_name}");
        assert!(
            (fit.calibration.scale - expected_scale).abs() <= 0.02,
            "{file_name}: scale {}",
            fit.calibration.scale,
        );
        assert!(
            (fit.calibration.yaw_rad.to_degrees() - expected_yaw_degrees).abs() <= 1.0,
            "{file_name}: yaw {} degrees",
            fit.calibration.yaw_rad.to_degrees(),
        );
        assert!(
            fit.position_rms_m <= 0.02,
            "{file_name}: position RMS {} m",
            fit.position_rms_m,
        );
        assert!(
            fit.orientation_spread_rad.to_degrees() <= 3.0,
            "{file_name}: orientation spread {} degrees",
            fit.orientation_spread_rad.to_degrees(),
        );
    }
}

fn replay_with(attempt: &CalibrationAttempt, flags: &[&str]) -> String {
    let scratch = Scratch::new();
    calib_attempt::write(scratch.dir(), &attempt.trace).unwrap();
    let path = std::fs::read_dir(scratch.dir())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let output = Command::new(env!("CARGO_BIN_EXE_openut"))
        .arg("calib-replay")
        .arg(path)
        .args(flags)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn cancelling_keeps_the_already_collected_samples() {
    let mut flow = flow(config(false));
    let at = Duration::from_millis(200);
    flow.add_tracker(
        TRACKER,
        TimedSample {
            at: START + at,
            pose: tracker_pose(0.2, PathKind::Flat),
        },
    );
    flow.cancel_at(START + Duration::from_secs(1));
    assert_eq!(flow.view().status, CalibrationStatus::Needed);

    let attempt = one_attempt(&mut flow);
    assert_eq!(attempt.trace.end, AttemptEnd::Cancelled);
    assert_eq!(attempt.trace.elapsed, Duration::from_secs(1));
    assert!(attempt.trace.events.iter().any(|event| matches!(
        event,
        AttemptEvent::Tracker { device: 0, sample } if sample.at == at
    )));
    assert!(assert_roundtrip(&attempt).contains("終了 中止"));
}
