use std::path::{Path, PathBuf};
use std::process::Command;

use openut::calib_attempt::{self, AttemptEnd};
use openut::calib_attempt_report;
use openut::calib_flow::replay_attempt;
use openut_space::calib::{FigureEightFit, ScaleMethod, Stage2Reference};
use openut_space::{Quat, Vec3};

fn fixtures() -> [PathBuf; 2] {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/calib-attempts");
    [
        root.join("2026-12-01-scale-out-of-range.json"),
        root.join("2026-12-01-grip-slipped.json"),
    ]
}

fn map(fit: FigureEightFit, p: Vec3) -> Vec3 {
    Quat::yaw(fit.calibration.yaw_rad).rotate(p * fit.calibration.scale)
        + fit.calibration.translation
}

#[test]
fn frozen_legacy_attempts_keep_joint_results_and_replay_staged_with_a_fixed_pivot() {
    for (path, expected_scale, expected_yaw) in [
        (
            fixtures()[0].clone(),
            0.9871959112510083,
            0.1390100091440984,
        ),
        (
            fixtures()[1].clone(),
            1.0040022953927528,
            0.13991110380316898,
        ),
    ] {
        let trace = calib_attempt::read(&path).unwrap();
        assert_eq!(trace.config.fit.scale_method, ScaleMethod::Joint);
        let joint = replay_attempt(&trace, trace.config.clone()).unwrap();
        let old = joint
            .trace
            .diagnostics
            .as_ref()
            .unwrap()
            .fit
            .as_ref()
            .unwrap()
            .fit
            .unwrap();
        assert!((old.calibration.scale - expected_scale).abs() < 1e-10);
        assert!((old.calibration.yaw_rad - expected_yaw).abs() < 1e-10);

        let mut config = trace.config.clone();
        config.fit.scale_method = ScaleMethod::Staged;
        let staged = replay_attempt(&trace, config).unwrap();
        assert_eq!(staged.trace.end, AttemptEnd::Completed);
        let evidence = staged
            .trace
            .diagnostics
            .as_ref()
            .unwrap()
            .fit
            .as_ref()
            .unwrap();
        let fit = evidence.fit.unwrap();
        let first = evidence.stage1.unwrap();
        assert!(
            (fit.calibration.scale / old.calibration.scale - 1.0).abs() < 0.001,
            "{path:?}: {evidence:?}"
        );
        assert_eq!(fit.calibration.yaw_rad, first.fit.calibration.yaw_rad);
        assert_eq!(fit.offset_ms, first.fit.offset_ms);
        assert_eq!(evidence.refinement, Some(first.refinement));
        let pivot = evidence.stationary_point_m.unwrap();
        assert!((map(fit, pivot) - map(first.fit, pivot)).norm() < 1e-9);

        let mut report = Vec::new();
        calib_attempt_report::write_report(&mut report, &staged).unwrap();
        let report = String::from_utf8(report).unwrap();
        for field in [
            "scale_method staged",
            "stage2_reference pivot",
            "stage1 theta_deg",
            "stage1_position_rms_m",
            "stage1_free_position_rms_m",
            "position_offset_ms",
            "orientation_offset_ms",
            "stationary_point_m",
            "grip_shift_mm",
        ] {
            assert!(report.contains(field), "missing {field}");
        }
        let mut live = Vec::new();
        calib_attempt_report::write_summary(&mut live, &staged).unwrap();
        let live = String::from_utf8(live).unwrap();
        for field in [
            "scale_method",
            "stage2_reference",
            "stage1",
            "stationary_point_m",
            "grip_shift_mm",
        ] {
            assert!(
                !live.contains(field),
                "new field leaked to application log: {field}"
            );
        }
    }
}

#[test]
fn replay_cli_selects_both_methods_and_references_and_rejects_unknown_values() {
    let path = fixtures()[0].clone();
    let default_replay = Command::new(env!("CARGO_BIN_EXE_openut"))
        .arg("calib-replay")
        .arg(&path)
        .output()
        .unwrap();
    assert!(default_replay.status.success());
    let default_text = String::from_utf8(default_replay.stdout).unwrap();
    assert!(default_text.contains("scale_method joint"));
    assert!(!default_text.contains("stage1 theta_deg"));
    for (method, reference) in [("staged", "pivot"), ("staged", "grip"), ("joint", "pivot")] {
        let output = Command::new(env!("CARGO_BIN_EXE_openut"))
            .arg("calib-replay")
            .arg(&path)
            .args(["--scale-method", method, "--stage2-reference", reference])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains(&format!("scale_method {method}")));
        assert!(text.contains(&format!("stage2_reference {reference}")));
        if method == "staged" {
            assert!(text.contains("stage1 theta_deg"));
            assert!(text.contains("stage1_position_rms_m"));
            assert!(text.contains("stage1_free_position_rms_m"));
        }
    }
    for (flag, value) in [
        ("--scale-method", "future"),
        ("--scale-method", "Staged"),
        ("--stage2-reference", "origin"),
        ("--stage2-reference", "Grip"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_openut"))
            .args(["calib-replay", "not-opened.json", flag, value])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("not-opened.json"));
    }
    let mut trace = calib_attempt::read(&path).unwrap();
    trace.config.fit.scale_method = ScaleMethod::Staged;
    trace.config.fit.stage2_reference = Stage2Reference::Grip;
    let staged = replay_attempt(&trace, trace.config.clone()).unwrap();
    let evidence = staged.trace.diagnostics.unwrap().fit.unwrap();
    let first = evidence.stage1.unwrap().fit;
    let result = evidence.fit.unwrap();
    let hand = evidence.stationary_point_m.unwrap();
    assert!((map(first, hand) - map(result, hand)).norm() < 1e-9);
}

#[test]
fn grip_quality_is_decided_at_stage_one_even_when_stage_two_residual_increases() {
    let trace = calib_attempt::read(&fixtures()[1]).unwrap();
    let mut config = trace.config.clone();
    config.fit.scale_method = ScaleMethod::Staged;
    config.fit.stage2_reference = Stage2Reference::Grip;
    config.fit.max_position_rms_m = 0.004985;
    let attempt = replay_attempt(&trace, config.clone()).unwrap();
    let evidence = attempt
        .trace
        .diagnostics
        .as_ref()
        .unwrap()
        .fit
        .as_ref()
        .unwrap();
    assert!(evidence.stage1.unwrap().fit.position_rms_m < config.fit.max_position_rms_m);
    assert!(evidence.stage1_free_position_rms_m.unwrap() < config.fit.max_position_rms_m);
    assert!(evidence.fit.unwrap().position_rms_m > config.fit.max_position_rms_m);
    assert_eq!(attempt.trace.end, AttemptEnd::Completed, "{evidence:?}");
}
