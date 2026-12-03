use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use openut::calib_attempt::{self, AttemptEnd, AttemptEvent, ButtonStart};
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

fn assert_cli_preserves_normal_report(stdout: &[u8], expected: &str) {
    let text = std::str::from_utf8(stdout).unwrap();
    let (normal, motion) = text
        .split_once("速さの診断（再生のみ。推定の結果には使いません）\n")
        .expect("the CLI appends replay-only motion analysis");
    assert_eq!(normal, expected);
    assert!(!motion.is_empty());
}

fn assert_roundtrip(attempt: &CalibrationAttempt) -> String {
    let scratch = Scratch::new();
    calib_attempt::write(scratch.dir(), &attempt.trace).unwrap();
    let mut entries = std::fs::read_dir(scratch.dir()).unwrap();
    let path = entries.next().unwrap().unwrap().path();
    assert!(entries.next().is_none());

    let loaded = calib_attempt::read(&path).unwrap();
    assert_eq!(loaded.started_at_unix_ms, STARTED_AT_UNIX_MS);
    assert_eq!(loaded.button_start, attempt.trace.button_start);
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
    assert_cli_preserves_normal_report(&run.stdout, &report);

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

    let forced = replay_with(
        &attempt,
        &["--scale-observability-min-m", "0", "--scale-prior-sd", "0"],
    );
    assert!(forced.contains("scale_mode Estimated"));
}

#[test]
fn new_attempts_save_and_reload_the_runtime_default_known_axis_group() {
    let config = CalibrationFlowConfig::default();
    assert_eq!(config.fit.known_axis_group, Some(AxisMap::IDENTITY.group()));
    let mut flow = flow(config.clone());
    flow.cancel_at(START + Duration::from_secs(1));
    let attempt = one_attempt(&mut flow);
    assert_eq!(attempt.trace.config, config);
    assert_eq!(
        attempt.trace.config.fit.known_axis_group,
        Some(AxisMap::IDENTITY.group()),
    );
    // The helper compares the entire saved/reloaded config and replays it through the CLI.
    assert!(assert_roundtrip(&attempt).contains("終了 中止"));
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
            .contains("終了 既知の組と食い違う")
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
        let original_bytes = std::fs::read(&path).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&original_bytes).unwrap();
        assert_eq!(saved["version"].as_u64(), Some(2), "{file_name}");

        let trace = calib_attempt::read(&path).unwrap();
        assert_eq!(trace.button_start, None, "{file_name}");
        assert!(trace.config.fit.known_axis_group.is_none(), "{file_name}");
        for known in [None, Some(AxisMap::IDENTITY.group())] {
            let mut config = trace.config.clone();
            config.fit.known_axis_group = known;
            // This migration regression preserves the pre-CA-2 estimated fit.
            config.fit.scale_se_max = f64::MAX;
            config.fit.scale_prior_sd = 0.0;
            let replayed = replay_attempt(&trace, config).unwrap();
            assert_eq!(replayed.trace.end, AttemptEnd::Completed, "{file_name}");

            let diagnostics = replayed.trace.diagnostics.as_ref().unwrap();
            assert_eq!(diagnostics.fit_error, None, "{file_name}");
            let fit_diagnostics = diagnostics.fit.as_ref().unwrap();
            let fit = fit_diagnostics.fit.unwrap();
            assert_eq!(fit.axis_map, AxisMap::IDENTITY, "{file_name}");
            assert!((0.9..=1.1).contains(&fit.calibration.scale), "{file_name}");
            if known.is_none() {
                assert!(
                    fit_diagnostics.residual_ratio.unwrap() >= 3.0,
                    "{file_name}"
                );
            }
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
        assert!(trace.config.fit.known_axis_group.is_none(), "{file_name}");
        assert_eq!(std::fs::read(&path).unwrap(), original_bytes, "{file_name}");
    }
}

#[test]
fn refined_real_attempts_agree_and_keep_position_and_orientation_offsets_separate() {
    let mut yaws = Vec::new();
    let mut position_yaws = Vec::new();
    for file_name in [
        "2026-12-01-scale-out-of-range.json",
        "2026-12-01-grip-slipped.json",
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/calib-attempts")
            .join(file_name);
        let (trace, used_defaults) = calib_attempt::read_with_refinement_defaults(&path).unwrap();
        assert!(used_defaults);
        // Keep CA-1's offset/yaw evidence separate from later scale decisions.
        let mut refinement_config = trace.config.clone();
        refinement_config.fit.scale_se_max = f64::MAX;
        refinement_config.fit.scale_prior_sd = 0.0;
        let refined = replay_attempt(&trace, refinement_config).unwrap();
        assert_eq!(refined.trace.end, AttemptEnd::Completed, "{file_name}");
        let fit_diagnostics = refined
            .trace
            .diagnostics
            .as_ref()
            .unwrap()
            .fit
            .as_ref()
            .unwrap();
        let fit = fit_diagnostics.fit.unwrap();
        assert_eq!(fit.axis_map, AxisMap::IDENTITY);
        let refinement = fit_diagnostics.refinement.unwrap();
        assert_eq!(fit.offset_ms, refinement.position_offset_ms);
        assert!(
            refinement.orientation_offset_ms < refinement.position_offset_ms,
            "{file_name}"
        );
        assert_eq!(refinement.theta_orientation_weight, 3.0);

        let mut position_only = trace.config.clone();
        position_only.fit.theta_orientation_weight = 0.0;
        position_only.fit.scale_se_max = f64::MAX;
        position_only.fit.scale_prior_sd = 0.0;
        let position_only = replay_attempt(&trace, position_only).unwrap();
        let position_fit = position_only
            .trace
            .diagnostics
            .as_ref()
            .unwrap()
            .fit
            .as_ref()
            .unwrap()
            .fit
            .unwrap();
        if file_name.contains("scale-out-of-range") {
            // #335: the selected pair retains 185 samples after discarding four
            // samples from the previous controller. Reusing those four timestamps
            // with the final controller yields the design's different 9.01° value.
            assert_eq!(fit.sample_count, 185);
            assert!((position_fit.calibration.yaw_rad.to_degrees() - 7.734258).abs() < 0.001);
        } else {
            assert_eq!(fit.sample_count, 184);
            assert!(
                position_fit.calibration.yaw_rad > fit.calibration.yaw_rad,
                "{file_name}"
            );
        }
        assert!((refinement.position_only_yaw_rad - position_fit.calibration.yaw_rad).abs() < 1e-7);
        yaws.push(fit.calibration.yaw_rad.to_degrees());
        position_yaws.push(position_fit.calibration.yaw_rad.to_degrees());

        let report = render(&refined);
        for field in [
            "δ_p",
            "δ_o",
            "theta_orientation_weight",
            "位置だけの θ",
            "仕上げの θ",
            "仕上げの J",
        ] {
            assert!(report.contains(field), "{file_name}: {field}");
        }
        let scratch = Scratch::new();
        calib_attempt::write(scratch.dir(), &refined.trace).unwrap();
        let saved_path = std::fs::read_dir(scratch.dir())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let (saved, defaults) = calib_attempt::read_with_refinement_defaults(&saved_path).unwrap();
        assert!(!defaults);
        assert_eq!(saved.config, refined.trace.config);
        assert_eq!(saved.diagnostics, refined.trace.diagnostics);
        let saved_json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(saved_path).unwrap()).unwrap();
        assert_eq!(saved_json["version"], 3);

        let output = Command::new(env!("CARGO_BIN_EXE_openut"))
            .arg("calib-replay")
            .arg(&path)
            .output()
            .unwrap();
        assert!(output.status.success());
        let output = String::from_utf8(output.stdout).unwrap();
        assert_eq!(output.matches("仕上げの設定が未記録").count(), 1);
        assert!(output.contains("終了 完了"));
    }
    assert!((yaws[0] - yaws[1]).abs() <= 0.5, "theta values: {yaws:?}");
    assert!((yaws[0] - yaws[1]).abs() < (position_yaws[0] - position_yaws[1]).abs());
}

#[test]
fn real_attempts_roundtrip_the_shrunk_scale_and_its_original_precision_evidence() {
    let mut yaws = Vec::new();
    for (file_name, expected_samples) in [
        ("2026-12-01-scale-out-of-range.json", 185),
        ("2026-12-01-grip-slipped.json", 184),
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/calib-attempts")
            .join(file_name);
        let original = std::fs::read(&path).unwrap();
        let (trace, used_defaults) = calib_attempt::read_with_refinement_defaults(&path).unwrap();
        assert!(used_defaults);
        assert_eq!(trace.config.fit.scale_se_max, 0.015);
        assert_eq!(trace.config.fit.scale_jackknife_blocks, 6);
        assert_eq!(trace.config.fit.scale_prior_sd, 0.03);
        assert_eq!(trace.config.fit.scale_se_inflation, 1.25);
        assert_eq!(trace.config.fit.scale_se_floor, 0.01);
        assert_eq!(trace.config.fit.scale_hac_lag, 10);
        let replayed = replay_attempt(&trace, trace.config.clone()).unwrap();
        assert_eq!(replayed.trace.end, AttemptEnd::Completed, "{file_name}");
        let diagnostics = replayed.trace.diagnostics.as_ref().unwrap();
        assert_eq!(diagnostics.fit_error, None);
        let evidence = diagnostics.fit.as_ref().unwrap();
        let fit = evidence.fit.unwrap();
        assert_eq!(fit.sample_count, expected_samples, "{file_name}");
        assert_eq!(fit.scale_mode, ScaleMode::Shrunk);
        assert_eq!(evidence.scale_mode, Some(ScaleMode::Shrunk));
        assert_eq!(fit.axis_map, AxisMap::IDENTITY);
        let scale_se = evidence
            .scale_se
            .expect("the real-attempt folds are solvable");
        assert!(
            scale_se.is_finite() && scale_se > 0.015,
            "{file_name}: scale_se={scale_se}"
        );
        let estimated_scale = evidence
            .estimated_scale
            .expect("keep the estimated scale before shrinking");
        assert!(estimated_scale.is_finite() && estimated_scale > 0.0);
        let hac = evidence.scale_se_hac.expect("HAC is retained");
        let used_se = evidence.scale_se_used.expect("the used SE is retained");
        let weight = evidence
            .scale_weight
            .expect("the shrinkage weight is retained");
        let post_sd = evidence
            .scale_post_sd
            .expect("the posterior SD is retained");
        assert!(hac.is_finite() && hac >= 0.0);
        assert!(used_se.is_finite() && used_se >= scale_se);
        assert!(weight.is_finite() && (0.0..1.0).contains(&weight));
        assert!(post_sd.is_finite() && post_sd > 0.0);
        assert!((fit.calibration.scale - (1.0 + weight * (estimated_scale - 1.0))).abs() < 1e-9);
        let mut unfixed_config = trace.config.clone();
        unfixed_config.fit.scale_se_max = f64::MAX;
        unfixed_config.fit.scale_prior_sd = 0.0;
        let unfixed = replay_attempt(&trace, unfixed_config).unwrap();
        let unfixed_fit = unfixed
            .trace
            .diagnostics
            .as_ref()
            .unwrap()
            .fit
            .as_ref()
            .unwrap()
            .fit
            .unwrap();
        assert_eq!(unfixed_fit.scale_mode, ScaleMode::Estimated);
        assert_eq!(
            estimated_scale, unfixed_fit.calibration.scale,
            "the saved estimate must be the initial free fit before shrinking"
        );
        yaws.push(fit.calibration.yaw_rad.to_degrees());

        let scratch = Scratch::new();
        calib_attempt::write(scratch.dir(), &replayed.trace).unwrap();
        let saved_path = std::fs::read_dir(scratch.dir())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let (saved, defaults) = calib_attempt::read_with_refinement_defaults(&saved_path).unwrap();
        assert!(!defaults);
        assert_eq!(saved.config, replayed.trace.config);
        assert_eq!(saved.diagnostics, replayed.trace.diagnostics);
        let saved_json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&saved_path).unwrap()).unwrap();
        assert_eq!(saved_json["version"], 3);
        assert_eq!(saved_json["config"]["fit"]["scale_se_max"], 0.015);
        assert_eq!(saved_json["config"]["fit"]["scale_jackknife_blocks"], 6);
        assert_eq!(saved_json["config"]["fit"]["scale_prior_sd"], 0.03);
        assert_eq!(saved_json["config"]["fit"]["scale_se_inflation"], 1.25);
        assert_eq!(saved_json["config"]["fit"]["scale_se_floor"], 0.01);
        assert_eq!(saved_json["config"]["fit"]["scale_hac_lag"], 10);
        assert_eq!(saved_json["diagnostics"]["fit"]["scale_mode"], "shrunk");
        assert_eq!(saved_json["diagnostics"]["fit"]["scale_se"], scale_se);
        assert_eq!(
            saved_json["diagnostics"]["fit"]["estimated_scale"],
            estimated_scale
        );
        assert_eq!(saved_json["diagnostics"]["fit"]["scale_se_hac"], hac);
        assert_eq!(saved_json["diagnostics"]["fit"]["scale_se_used"], used_se);
        assert_eq!(saved_json["diagnostics"]["fit"]["scale_weight"], weight);
        assert_eq!(saved_json["diagnostics"]["fit"]["scale_post_sd"], post_sd);
        let report = render(&replayed);
        for field in [
            "scale_mode Shrunk",
            "scale_se ",
            "estimated_scale ",
            "scale_se_hac ",
            "scale_se_used ",
            "scale_weight ",
            "scale_post_sd ",
            "scale_prior_sd 0.030000",
            "scale_se_inflation 1.250000",
            "scale_se_floor 0.010000",
            "scale_hac_lag 10",
            "scale_se_max 0.015000",
            "scale_jackknife_blocks 6",
        ] {
            assert!(report.contains(field), "{file_name}: {field}");
        }
        let from_saved = replay_attempt(&saved, saved.config.clone()).unwrap();
        assert_eq!(from_saved.trace.end, replayed.trace.end);
        assert_eq!(from_saved.trace.diagnostics, replayed.trace.diagnostics);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            original,
            "input fixture is never rewritten"
        );
    }
    assert!(
        (yaws[0] - yaws[1]).abs() <= 0.5,
        "shrunk yaw values: {yaws:?}"
    );
}

#[test]
fn partially_saved_refinement_settings_keep_explicit_values_and_default_only_missing_fields() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/calib-attempts/2026-12-01-scale-out-of-range.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    saved["config"]["fit"]["theta_orientation_weight"] = 0.0.into();
    saved["config"]["fit"]["fine_offset_ms"] = 2.into();
    let scratch = Scratch::new();
    let path = scratch.dir().join("partial.json");
    std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    let (trace, used_defaults) = calib_attempt::read_with_refinement_defaults(&path).unwrap();
    assert!(used_defaults);
    assert_eq!(trace.config.fit.theta_orientation_weight, 0.0);
    assert_eq!(trace.config.fit.fine_offset_ms, 2);
    assert_eq!(trace.config.fit.orientation_offset_ms, 15);
}

#[test]
fn inverse_legacy_rotation_order_reports_and_roundtrips_axis_conflicts() {
    for file_name in [
        "2026-12-01-scale-out-of-range.json",
        "2026-12-01-grip-slipped.json",
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/calib-attempts")
            .join(file_name);
        let original_bytes = std::fs::read(&path).unwrap();
        let mut trace = calib_attempt::read(&path).unwrap();
        assert!(trace.config.fit.known_axis_group.is_none());
        for event in &mut trace.events {
            if let AttemptEvent::Tracker { sample, .. } = event {
                // Invert D-101's v2 correction [a,b,c,d] -> [b,a,d,c] in memory only.
                let Quat { w, x, y, z } = sample.pose.rotation;
                sample.pose.rotation = Quat::new(x, w, z, y);
            }
        }
        let mut config = trace.config.clone();
        config.fit.known_axis_group = Some(AxisMap::IDENTITY.group());
        let conflict = replay_attempt(&trace, config.clone()).unwrap();
        assert_eq!(
            conflict.trace.end,
            AttemptEnd::Failed(CalibrationFailure::AxisConflict),
            "{file_name}",
        );
        let diagnostics = conflict.trace.diagnostics.as_ref().unwrap();
        assert_eq!(diagnostics.fit_error, Some(FitError::AxisConflict));
        let fit = diagnostics.fit.as_ref().unwrap();
        assert!(fit.known_axis_mismatch);
        let rejected_fit = fit.fit.expect("the known group's rejected fit is retained");
        assert_eq!(rejected_fit.axis_map.group(), AxisMap::IDENTITY.group());
        assert!(
            rejected_fit.orientation_spread_rad > config.fit.max_orientation_spread_rad,
            "{file_name}: axis conflict takes precedence over the excessive orientation spread",
        );
        let known = fit
            .axis_scores
            .iter()
            .find(|score| score.axis_map.group() == AxisMap::IDENTITY.group())
            .expect("the rejected known group's score is retained");
        let alternative = fit
            .axis_scores
            .iter()
            .filter(|score| score.axis_map.group() != AxisMap::IDENTITY.group())
            .min_by(|left, right| left.residual.total_cmp(&right.residual))
            .expect("an alternative group's score is retained");
        assert!(
            alternative.residual.max(config.fit.axis_residual_floor)
                * config.fit.min_axis_residual_ratio
                <= known.residual.max(config.fit.axis_residual_floor),
            "{file_name}",
        );

        let scratch = Scratch::new();
        calib_attempt::write(scratch.dir(), &conflict.trace).unwrap();
        let saved = std::fs::read_dir(scratch.dir())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let loaded = calib_attempt::read(&saved).unwrap();
        assert_eq!(loaded.config, conflict.trace.config);
        assert_eq!(loaded.end, conflict.trace.end);
        assert_eq!(loaded.diagnostics, conflict.trace.diagnostics);
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&saved).unwrap()).unwrap();
        assert_eq!(json["version"], 3);
        assert_eq!(json["end"]["failed"], "axis_conflict");
        assert_eq!(json["diagnostics"]["fit_error"], "axis_conflict");
        let output = Command::new(env!("CARGO_BIN_EXE_openut"))
            .arg("calib-replay")
            .arg(&saved)
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        let report = render(&conflict);
        assert_cli_preserves_normal_report(&output.stdout, &report);
        assert!(report.contains("終了 既知の組と食い違う"));
        let conflict_line = report
            .lines()
            .find(|line| line.starts_with("既知の組と食い違う　既知の組 +x+y+z　J "))
            .expect("the application log retains the known group and both residuals on one line");
        assert!(conflict_line.contains(&format!("J {:.6}", known.residual)));
        assert!(conflict_line.contains(&format!(
            "ほかの組 {}　J {:.6}",
            alternative.axis_map, alternative.residual,
        )));
        for private_label in ["トラッカー", "コントローラー", "device", "serial", "識別子"]
        {
            assert!(!conflict_line.contains(private_label));
        }
        for score in [known, alternative] {
            assert!(report.contains(&format!("軸 {}　J {:.6}", score.axis_map, score.residual)));
        }
        assert_eq!(std::fs::read(&path).unwrap(), original_bytes, "{file_name}");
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

#[test]
fn button_start_roundtrips_original_monotonic_times_before_the_attempt_origin() {
    let mut flow = flow(config(false));
    flow.cancel_at(START + Duration::from_secs(1));
    let mut trace = one_attempt(&mut flow).trace;
    trace.button_start = Some(ButtonStart {
        tracker: TRACKER,
        pressed_at: START - Duration::from_millis(500),
        released_at: START,
    });
    let scratch = Scratch::new();
    calib_attempt::write(scratch.dir(), &trace).unwrap();
    let path = std::fs::read_dir(scratch.dir())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let loaded = calib_attempt::read(&path).unwrap();
    assert_eq!(loaded, trace);
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(json["version"], 3);
    assert_eq!(
        json["button_start"],
        serde_json::json!({
            "tracker": TRACKER,
            "pressed_at": { "secs": 9, "nanos": 500_000_000 },
            "released_at": { "secs": 10, "nanos": 0 },
        })
    );
    assert_eq!(json["button_start"].as_object().unwrap().len(), 3);
}

#[test]
fn traces_without_button_start_keep_the_version_two_and_three_file_contract() {
    let mut flow = flow(config(false));
    flow.cancel_at(START + Duration::from_secs(1));
    let trace = one_attempt(&mut flow).trace;
    assert_eq!(trace.button_start, None);
    let scratch = Scratch::new();
    calib_attempt::write(scratch.dir(), &trace).unwrap();
    let path = std::fs::read_dir(scratch.dir())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(json["version"], 3);
    assert!(json.get("button_start").is_none());
    for version in [2, 3] {
        json["version"] = serde_json::json!(version);
        std::fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
        assert_eq!(calib_attempt::read(&path).unwrap(), trace);
    }
}
