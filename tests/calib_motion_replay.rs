use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use openut::calib_attempt;
use openut::calib_attempt_report;
use openut::calib_flow::{replay_attempt, replay_attempt_with_motion};
use openut_space::calib::{MotionComparison, MotionDiagnostics, MotionFit};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-motion-replay-{}-{}",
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

fn number(value: &str) -> f64 {
    let value: f64 = value.parse().unwrap();
    assert!(value.is_finite());
    value
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() <= 1e-6, "{actual} != {expected}");
}

fn line<'a>(text: &'a str, prefix: &str) -> Vec<&'a str> {
    let rows: Vec<_> = text.lines().filter(|row| row.starts_with(prefix)).collect();
    assert_eq!(rows.len(), 1, "{prefix}");
    rows[0].split_whitespace().collect()
}

fn check_fit(text: &str, window: &str, model: &str, fit: Option<&MotionFit>) {
    let row = line(text, &format!("motion_fit {window} {model} "));
    if let Some(fit) = fit {
        assert_eq!(
            (row[3], row[5], row[9], row[11], row[13]),
            (
                "theta_deg",
                "translation_m",
                "scale",
                "position_rms_m",
                "sample_count"
            )
        );
        close(number(row[4]), fit.calibration.yaw_rad.to_degrees());
        close(number(row[6]), fit.calibration.translation.x);
        close(number(row[7]), fit.calibration.translation.y);
        close(number(row[8]), fit.calibration.translation.z);
        close(number(row[10]), fit.calibration.scale);
        close(number(row[12]), fit.position_rms_m);
        assert_eq!(row[14].parse::<usize>().unwrap(), fit.sample_count);
    } else {
        assert_eq!(row[3], "算出できず");
    }
}

fn check_comparison(text: &str, name: &str, comparison: &MotionComparison) {
    let row = line(text, &format!("motion_comparison {name} "));
    assert_eq!(
        (row[2], row[4]),
        ("counted_seconds", "admitted_sample_count")
    );
    close(number(row[3]), comparison.counted_seconds);
    assert_eq!(
        row[5].parse::<usize>().unwrap(),
        comparison.admitted_sample_count
    );
    assert_eq!(row[6], "velocity_sample_count");
    assert_eq!(
        row[7].parse::<usize>().unwrap(),
        comparison.velocity_sample_count
    );
    check_fit(
        text,
        name,
        "without_velocity",
        comparison.without_velocity.as_ref(),
    );
    check_fit(
        text,
        name,
        "with_velocity",
        comparison.with_velocity.as_ref(),
    );
    if let (Some(plain), Some(joint)) = (&comparison.without_velocity, &comparison.with_velocity) {
        assert_eq!(
            plain.sample_count, joint.sample_count,
            "models need the same held identities"
        );
        assert_eq!(plain.sample_count, comparison.velocity_sample_count);
        assert!(plain.sample_count <= comparison.admitted_sample_count);
    }
    if let Some(fit) = comparison.with_velocity.as_ref() {
        let matrix = fit.velocity_matrix_s.unwrap();
        for (axis, expected) in ["x", "y", "z"].into_iter().zip(matrix.rows) {
            let row = line(
                text,
                &format!("joint_velocity_matrix_mm_per_m_s {name} row_{axis} "),
            );
            for (value, expected) in row[3..].iter().zip(expected) {
                close(number(value), expected * 1000.0);
            }
        }
    }
}

fn within(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual} != {expected} ± {tolerance}"
    );
}

fn design392(motion: &MotionDiagnostics, second: bool) {
    // Design answer #392, section 3, independently recomputed from the frozen
    // main samples. These tolerances are the designer's stated tolerances.
    let (n, prefixes, plain, joint, residual_yz, joint_yz, r2, rms_v, deltas) = if second {
        (
            184,
            [91, 136],
            [9.328, 1.0189, 4.88],
            [8.863, 1.0375, 2.93],
            -20.17,
            -30.43,
            0.506,
            [0.401, 0.487, 0.104],
            [
                [-1.03, -1.24, 4.2],
                [-0.54, -3.18, 6.9],
                [-0.42, -0.75, 2.7],
                [-0.34, -1.39, 3.9],
            ],
        )
    } else {
        (
            185,
            [92, 138],
            [7.734, 0.9384, 6.68],
            [8.289, 0.9985, 3.29],
            -27.70,
            -41.66,
            0.594,
            [0.494, 0.553, 0.135],
            [
                [-1.56, -6.96, 13.6],
                [-0.38, -1.68, 2.5],
                [-1.16, -4.32, 9.0],
                [-0.28, -2.41, 6.4],
            ],
        )
    };
    assert_eq!(motion.full.admitted_sample_count, n);
    assert_eq!(motion.full.velocity_sample_count, n);
    let full_plain = motion.full.without_velocity.as_ref().unwrap();
    let full_joint = motion.full.with_velocity.as_ref().unwrap();
    for (fit, expected) in [(full_plain, plain), (full_joint, joint)] {
        assert_eq!(fit.sample_count, n);
        within(fit.calibration.yaw_rad.to_degrees(), expected[0], 0.02);
        within(fit.calibration.scale, expected[1], 0.001);
        within(fit.position_rms_m * 1000.0, expected[2], 0.05);
    }
    within(
        motion.residual_velocity_matrix_s.unwrap().rows[1][2] * 1000.0,
        residual_yz,
        0.3,
    );
    within(motion.held_out_r_squared.unwrap(), r2, 0.005);
    let matrix = full_joint.velocity_matrix_s.unwrap();
    within(matrix.rows[1][2] * 1000.0, joint_yz, 0.3);
    let max = matrix
        .rows
        .into_iter()
        .flatten()
        .map(f64::abs)
        .fold(0.0, f64::max);
    assert_eq!(
        matrix.rows[1][2].abs(),
        max,
        "the dominant joint term is y <- z"
    );
    within(
        matrix.rows[1][2] * 1000.0,
        if second { -30.0 } else { -42.0 },
        3.0,
    );
    within(
        full_joint.calibration.scale,
        if second { 1.036 } else { 0.996 },
        0.010,
    );
    let rms = motion.controller_rms_velocity_m_s.unwrap();
    for (actual, expected) in [rms.x, rms.y, rms.z].into_iter().zip(rms_v) {
        within(actual, expected, 0.002);
    }
    for (window_index, (comparison, seconds)) in [
        (&motion.first_four_seconds, 4.0),
        (&motion.first_six_seconds, 6.0),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(comparison.admitted_sample_count, prefixes[window_index]);
        assert_eq!(comparison.velocity_sample_count, prefixes[window_index]);
        assert!(
            comparison.counted_seconds <= seconds && comparison.counted_seconds > seconds - 0.1
        );
        for (model_index, (fit, full)) in [
            (comparison.without_velocity.as_ref().unwrap(), full_plain),
            (comparison.with_velocity.as_ref().unwrap(), full_joint),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(fit.sample_count, prefixes[window_index]);
            let expected = deltas[window_index * 2 + model_index];
            within(
                (fit.calibration.yaw_rad - full.calibration.yaw_rad).to_degrees(),
                expected[0],
                0.05,
            );
            within(
                (fit.calibration.scale / full.calibration.scale - 1.0) * 100.0,
                expected[1],
                0.1,
            );
            within(
                (fit.calibration.translation - full.calibration.translation).norm() * 1000.0,
                expected[2],
                0.3,
            );
        }
    }
}

#[test]
fn old_real_records_get_finite_motion_diagnostics_through_the_actual_cli_without_changing_normal_results()
 {
    for name in [
        "2026-12-01-scale-out-of-range.json",
        "2026-12-01-grip-slipped.json",
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/calib-attempts")
            .join(name);
        let original = std::fs::read(&path).unwrap();
        let old_json: serde_json::Value = serde_json::from_slice(&original).unwrap();
        assert_eq!(old_json["version"], 2);
        let trace = calib_attempt::read(&path).unwrap();
        let baseline = replay_attempt(&trace, trace.config.clone()).unwrap();
        let (analyzed, motion) = replay_attempt_with_motion(&trace, trace.config.clone()).unwrap();
        assert_eq!(
            analyzed.trace, baseline.trace,
            "diagnostics cannot change outcome, transform, mode, samples, or record fields"
        );
        let motion = motion.expect("the old real fixture supplies counted samples");
        design392(&motion, name.contains("grip-slipped"));
        let scratch = Scratch::new();
        let output = Command::new(env!("CARGO_BIN_EXE_openut"))
            .arg("calib-replay")
            .arg(&path)
            .env("APPDATA", &scratch.0)
            .env("LOCALAPPDATA", &scratch.0)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(!text.contains(name));
        assert!(!text.contains(&path.to_string_lossy().to_string()));
        let mut normal = Vec::new();
        calib_attempt_report::write_report(&mut normal, &baseline).unwrap();
        let normal = String::from_utf8(normal).unwrap();
        let start = text
            .find(&normal)
            .expect("normal replay output remains unchanged");
        let extra = &text[start + normal.len()..];
        assert!(extra.starts_with("速さの診断（再生のみ。推定の結果には使いません）\n"));
        assert!(!normal.contains("residual_velocity_matrix"));
        assert!(extra.contains(
            "rows=SteamVR_position_residual_xyz columns=SteamVR_controller_velocity_xyz"
        ));
        let matrix = motion
            .residual_velocity_matrix_s
            .expect("full-rank real velocity samples");
        for (axis, expected) in ["x", "y", "z"].into_iter().zip(matrix.rows) {
            let row = line(
                extra,
                &format!("residual_velocity_matrix_mm_per_m_s row_{axis} "),
            );
            for (value, expected) in row[2..].iter().zip(expected) {
                close(number(value), expected * 1000.0);
            }
        }
        close(
            number(line(extra, "held_out_r_squared ")[1]),
            motion.held_out_r_squared.unwrap(),
        );
        let expected = motion.controller_rms_velocity_m_s.unwrap();
        let row = line(extra, "controller_rms_velocity_m_s ");
        close(number(row[2]), expected.x);
        close(number(row[4]), expected.y);
        close(number(row[6]), expected.z);
        close(
            number(line(extra, "controller_rms_speed_m_s ")[1]),
            expected.norm(),
        );
        check_comparison(extra, "full", &motion.full);
        check_comparison(extra, "first_four_seconds", &motion.first_four_seconds);
        check_comparison(extra, "first_six_seconds", &motion.first_six_seconds);
        assert!(
            motion.first_four_seconds.counted_seconds <= 4.0
                && motion.first_four_seconds.counted_seconds > 3.9
        );
        assert!(
            motion.first_six_seconds.counted_seconds <= 6.0
                && motion.first_six_seconds.counted_seconds > 5.9
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(
            std::fs::read_dir(&scratch.0).unwrap().count(),
            0,
            "CLI writes no profile or trace"
        );

        // New analysis is report-only: saving the replay keeps the established
        // attempt version and never serializes an offline motion-analysis field.
        calib_attempt::write(&scratch.0, &analyzed.trace).unwrap();
        let saved = std::fs::read_dir(&scratch.0)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let json = std::fs::read_to_string(saved).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&json).unwrap()["version"],
            3
        );
        for field in [
            "residual_velocity_matrix",
            "held_out_r_squared",
            "controller_rms_velocity",
            "motion_comparison",
        ] {
            assert!(
                !json.contains(field),
                "replay-only field {field} must not change the schema"
            );
        }
    }
}
