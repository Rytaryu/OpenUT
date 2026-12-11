use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use openut::calib_attempt::{self, AttemptEnd};
use openut::calib_attempt_report;
use openut::calib_flow::replay_attempt;
use openut_space::Vec3;
use openut_space::calib::{FigureEightConfig, ScaleEstimator, ScaleMethod, ScaleMode};

const CASES: [(&str, f64, f64, f64, f64, f64); 2] = [
    (
        "2026-12-01-scale-out-of-range.json",
        0.987,
        0.21,
        0.0307,
        0.045509,
        7.94,
    ),
    (
        "2026-12-01-grip-slipped.json",
        1.004,
        0.24,
        0.0191,
        0.042148,
        8.01,
    ),
];

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/calib-attempts")
        .join(name)
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "openut-shrunk-replay-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn frozen_real_attempts_shrink_once_and_tau_zero_preserves_the_previous_solution() {
    let mut yaws = Vec::new();
    for (name, expected_scale, expected_weight, expected_hac, expected_se, old_yaw) in CASES {
        let path = fixture(name);
        let original = std::fs::read(&path).unwrap();
        let (trace, used_defaults) = calib_attempt::read_with_refinement_defaults(&path).unwrap();
        assert!(used_defaults);
        let config = trace.config.clone();
        assert_eq!(config.fit.scale_method, ScaleMethod::Joint);
        assert_eq!(config.fit.scale_estimator, ScaleEstimator::Static);
        assert_eq!(config.fit.min_scale, 0.9);
        assert_eq!(config.fit.max_scale, 1.1);
        assert_eq!(config.fit.scale_prior_sd, 0.03);
        assert_eq!(config.fit.scale_se_inflation, 1.25);
        assert_eq!(config.fit.scale_se_floor, 0.01);
        assert_eq!(config.fit.scale_hac_lag, 10);
        let replayed = replay_attempt(&trace, config.clone()).unwrap();
        assert_eq!(replayed.trace.end, AttemptEnd::Completed, "{name}");
        let evidence = replayed
            .trace
            .diagnostics
            .as_ref()
            .unwrap()
            .fit
            .as_ref()
            .unwrap();
        let fit = evidence.fit.unwrap();
        assert_eq!(fit.scale_mode, ScaleMode::Shrunk, "{name}: {evidence:#?}");
        assert_eq!(evidence.scale_mode, Some(ScaleMode::Shrunk));
        // Frozen before CA-4 from main f604355 with the same original samples.
        // These are the transform and quality values saved to calibration.json.
        let (yaw, translation, scale, rms, offset, count) = if name == CASES[0].0 {
            (
                0.1390100091440984,
                Vec3::new(
                    -0.19078878963293408,
                    1.1994486785193235,
                    -0.12443419489215352,
                ),
                0.9871959112510083,
                0.006741998870435739,
                9,
                185,
            )
        } else {
            (
                0.13991110380316898,
                Vec3::new(
                    -0.18757326057235052,
                    1.1937471562427504,
                    -0.12318286039788096,
                ),
                1.0040022953927528,
                0.004966109592874968,
                -2,
                184,
            )
        };
        assert!((fit.calibration.yaw_rad - yaw).abs() < 1e-10, "{name}");
        assert!(
            (fit.calibration.translation - translation).norm() < 1e-10,
            "{name}"
        );
        assert!((fit.calibration.scale - scale).abs() < 1e-10, "{name}");
        assert!((fit.position_rms_m - rms).abs() < 1e-10, "{name}");
        assert_eq!(fit.offset_ms, offset, "{name}");
        assert_eq!(fit.sample_count, count, "{name}");
        assert!(
            (fit.calibration.scale - expected_scale).abs() <= 0.003,
            "{name}: {evidence:#?}"
        );
        assert!(
            (evidence.scale_weight.unwrap() - expected_weight).abs() <= 0.03,
            "{name}: {evidence:#?}"
        );
        assert!(
            (evidence.scale_se_hac.unwrap() - expected_hac).abs() <= 0.003,
            "{name}: {evidence:#?}"
        );
        assert!(
            (evidence.scale_se.unwrap() - expected_se).abs() <= 0.00001,
            "{name}: {evidence:#?}"
        );

        let initial = evidence.estimated_scale.unwrap();
        let used = (config.fit.scale_se_inflation
            * evidence
                .scale_se
                .unwrap()
                .max(evidence.scale_se_hac.unwrap()))
        .hypot(config.fit.scale_se_floor);
        let tau = config.fit.scale_prior_sd;
        let weight = tau.powi(2) / (tau.powi(2) + used.powi(2));
        assert!((evidence.scale_se_used.unwrap() - used).abs() < 1e-12);
        assert!((evidence.scale_weight.unwrap() - weight).abs() < 1e-12);
        assert!(
            (fit.calibration.scale - (1.0 + weight * (initial - 1.0))).abs() <= 1e-9,
            "the fixed-scale redo must retain the posterior computed from the original estimate"
        );
        assert!((evidence.scale_post_sd.unwrap() - tau * used / tau.hypot(used)).abs() < 1e-12);
        let (expected_tilt, expected_up_x, expected_corrected_scale) = if name == CASES[0].0 {
            (0.44, -0.0076, 0.957)
        } else {
            (0.70, -0.0122, 1.020)
        };
        assert!(
            (evidence.tilt_deg.unwrap() - expected_tilt).abs() <= 0.05,
            "{name}: {evidence:#?}"
        );
        assert!(
            (evidence.tilt_up_x.unwrap() - expected_up_x).abs() <= 0.001,
            "{name}: {evidence:#?}"
        );
        assert!(evidence.tilt_up_z.unwrap().is_finite());
        assert!(evidence.tilt_orientation_spread_rad.unwrap().is_finite());
        assert!(
            (evidence.scale_tilt_removed.unwrap() - expected_corrected_scale).abs() <= 0.005,
            "{name}: {evidence:#?}"
        );
        yaws.push(fit.calibration.yaw_rad.to_degrees());

        let mut legacy = config;
        legacy.fit.scale_prior_sd = 0.0;
        let previous = replay_attempt(&trace, legacy).unwrap();
        assert_eq!(previous.trace.end, AttemptEnd::Completed);
        let old = previous
            .trace
            .diagnostics
            .as_ref()
            .unwrap()
            .fit
            .as_ref()
            .unwrap();
        let old_fit = old.fit.unwrap();
        assert_eq!(old_fit.scale_mode, ScaleMode::FixedImprecise);
        assert_eq!(old_fit.calibration.scale, 1.0);
        assert!((old_fit.calibration.yaw_rad.to_degrees() - old_yaw).abs() <= 0.02);
        assert!((old.scale_se.unwrap() - evidence.scale_se.unwrap()).abs() < 1e-10);
        assert!((old.estimated_scale.unwrap() - initial).abs() < 1e-10);

        let scratch = Scratch::new();
        calib_attempt::write(&scratch.0, &replayed.trace).unwrap();
        let saved_path = std::fs::read_dir(&scratch.0)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let (saved, defaults) = calib_attempt::read_with_refinement_defaults(&saved_path).unwrap();
        assert!(!defaults);
        assert_eq!(saved.config, replayed.trace.config);
        assert_eq!(saved.diagnostics, replayed.trace.diagnostics);
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(saved_path).unwrap()).unwrap();
        assert_eq!(json["version"], 3);
        assert_eq!(json["diagnostics"]["fit"]["scale_mode"], "shrunk");
        for field in [
            "scale_se_hac",
            "scale_se_used",
            "scale_weight",
            "scale_post_sd",
            "tilt_deg",
            "tilt_up_x",
            "tilt_up_z",
            "tilt_orientation_spread_rad",
            "scale_tilt_removed",
        ] {
            assert!(
                json["diagnostics"]["fit"][field].is_number(),
                "{name}: {field}"
            );
        }
        let mut text = Vec::new();
        calib_attempt_report::write_report(&mut text, &replayed).unwrap();
        let text = String::from_utf8(text).unwrap();
        for field in [
            "scale_mode Shrunk",
            "estimated_scale",
            "scale_se",
            "scale_se_hac",
            "scale_se_used",
            "scale_weight",
            "scale_post_sd",
            "scale_prior_sd",
            "scale_se_inflation",
            "scale_se_floor",
            "scale_hac_lag",
            "tilt_deg",
            "tilt_up_x",
            "tilt_up_z",
            "tilt_orientation_spread_rad",
            "scale_tilt_removed",
        ] {
            assert!(text.contains(field), "{name}: missing report field {field}");
        }
        assert!(
            std::fs::read(path).unwrap() == original,
            "replaying must not rewrite an input fixture"
        );
    }
    assert!(
        (yaws[0] - yaws[1]).abs() <= 0.5,
        "shrunk yaw values: {yaws:?}"
    );
}

#[test]
fn replay_cli_exposes_posterior_evidence_and_rejects_invalid_settings() {
    let path = fixture(CASES[0].0);
    let default = Command::new(env!("CARGO_BIN_EXE_openut"))
        .arg("calib-replay")
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        default.status.success(),
        "{}",
        String::from_utf8_lossy(&default.stderr)
    );
    let text = String::from_utf8(default.stdout).unwrap();
    for field in [
        "scale_mode Shrunk",
        "scale_se_hac",
        "scale_se_used",
        "scale_weight",
        "scale_post_sd",
        "tilt_deg",
        "tilt_up_x",
        "tilt_up_z",
        "tilt_orientation_spread_rad",
        "scale_tilt_removed",
    ] {
        assert!(text.contains(field), "missing CLI field {field}");
    }
    for (flag, invalid) in [
        ("--scale-prior-sd", vec!["-0.01", "NaN", "inf", "-inf"]),
        ("--scale-se-floor", vec!["-0.01", "NaN", "inf", "-inf"]),
        ("--scale-se-inflation", vec!["0.999", "NaN", "inf", "-inf"]),
        ("--scale-hac-lag", vec!["-1"]),
    ] {
        for value in invalid {
            let output = Command::new(env!("CARGO_BIN_EXE_openut"))
                .arg("calib-replay")
                .arg(&path)
                .arg(flag)
                .arg(value)
                .output()
                .unwrap();
            assert!(!output.status.success(), "accepted {flag} {value}");
            assert!(
                !output.stderr.is_empty(),
                "missing error for {flag} {value}"
            );
        }
    }
}

#[test]
fn saved_calibration_defaults_match_explicit_accel_replay() {
    let defaults = FigureEightConfig::default();
    assert_eq!(defaults.scale_method, ScaleMethod::Staged);
    assert_eq!(defaults.scale_estimator, ScaleEstimator::Accel);
    assert_eq!(defaults.scale_prior_sd, 0.05);
    assert_eq!(defaults.min_scale, 0.85);
    assert_eq!(defaults.max_scale, 1.15);

    for (name, ..) in CASES {
        let path = fixture(name);
        let explicit = Command::new(env!("CARGO_BIN_EXE_openut"))
            .arg("calib-replay")
            .arg(&path)
            .args([
                "--scale-method",
                "staged",
                "--scale-estimator",
                "accel",
                "--scale-prior-sd",
                "0.05",
                "--min-scale",
                "0.85",
                "--max-scale",
                "1.15",
            ])
            .output()
            .unwrap();
        assert!(
            explicit.status.success(),
            "{}",
            String::from_utf8_lossy(&explicit.stderr)
        );

        let (mut trace, _) = calib_attempt::read_with_refinement_defaults(&path).unwrap();
        let fit = &mut trace.config.fit;
        fit.scale_method = defaults.scale_method;
        fit.scale_estimator = defaults.scale_estimator;
        fit.scale_prior_sd = defaults.scale_prior_sd;
        fit.min_scale = defaults.min_scale;
        fit.max_scale = defaults.max_scale;
        let scratch = Scratch::new();
        calib_attempt::write(&scratch.0, &trace).unwrap();
        let saved = std::fs::read_dir(&scratch.0)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let replay = Command::new(env!("CARGO_BIN_EXE_openut"))
            .arg("calib-replay")
            .arg(saved)
            .output()
            .unwrap();
        assert!(
            replay.status.success(),
            "{}",
            String::from_utf8_lossy(&replay.stderr)
        );
        let explicit = String::from_utf8(explicit.stdout).unwrap();
        let replay = String::from_utf8(replay.stdout).unwrap();
        let mut expected = explicit.lines();
        assert!(expected.next().unwrap().contains("仕上げの設定が未記録"));
        assert_eq!(
            replay.lines().collect::<Vec<_>>(),
            expected.collect::<Vec<_>>(),
            "{name}"
        );
    }
}
