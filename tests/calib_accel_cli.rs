use std::path::Path;
use std::process::Command;

#[test]
fn default_joint_replay_ignores_the_acceleration_estimator_override() {
    for name in [
        "2026-12-01-scale-out-of-range.json",
        "2026-12-01-grip-slipped.json",
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/calib-attempts")
            .join(name);
        let plain = Command::new(env!("CARGO_BIN_EXE_openut"))
            .arg("calib-replay")
            .arg(&path)
            .output()
            .unwrap();
        let accel = Command::new(env!("CARGO_BIN_EXE_openut"))
            .arg("calib-replay")
            .arg(&path)
            .args(["--scale-estimator", "accel"])
            .output()
            .unwrap();
        assert!(
            plain.status.success(),
            "{}",
            String::from_utf8_lossy(&plain.stderr)
        );
        assert!(
            accel.status.success(),
            "{}",
            String::from_utf8_lossy(&accel.stderr)
        );
        assert_eq!(plain.stdout, accel.stdout);
        let text = String::from_utf8(plain.stdout).unwrap();
        assert!(text.contains("scale_method joint"));
        assert!(!text.contains("scale_accel"));
    }
}

#[test]
fn staged_acceleration_cli_accepts_all_settings_and_reports_both_estimators() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/calib-attempts/2026-12-01-scale-out-of-range.json");
    let output = Command::new(env!("CARGO_BIN_EXE_openut"))
        .arg("calib-replay")
        .arg(path)
        .args([
            "--scale-method",
            "staged",
            "--scale-estimator",
            "accel",
            "--accel-half-window-ms",
            "150",
            "--accel-poly-order",
            "3",
            "--accel-min-fraction",
            "0.8",
            "--accel-min-samples",
            "60",
            "--accel-beta-min",
            "-0.004",
            "--accel-beta-max",
            "0.008",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    for row in [
        "scale_estimator requested accel used accel accel_fallback -",
        "scale_static scale ",
        "scale_accel scale ",
    ] {
        assert!(text.contains(row), "missing {row}");
    }
}
