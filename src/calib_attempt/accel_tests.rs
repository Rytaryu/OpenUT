use super::*;
use crate::calib_attempt_report::{write_report, write_summary};
use crate::calib_flow::CalibrationAttempt;
use crate::paths::TestDirectory;

const CONFIG_FIELDS: [&str; 7] = [
    "scale_estimator",
    "accel_half_window_ms",
    "accel_poly_order",
    "accel_min_fraction",
    "accel_min_samples",
    "accel_beta_min",
    "accel_beta_max",
];
const DIAGNOSTIC_FIELDS: [&str; 14] = [
    "scale_estimator",
    "scale_estimator_used",
    "accel_fallback",
    "static_scale",
    "static_scale_se",
    "static_scale_se_hac",
    "static_sample_count",
    "accel_scale",
    "accel_beta_s2",
    "accel_scale_se",
    "accel_scale_se_hac",
    "accel_sample_count",
    "accel_rms_m_s2",
    "accel_position_rms_m",
];

fn trace() -> AttemptTrace {
    let mut config = CalibrationFlowConfig::default();
    config.fit.scale_method = ScaleMethod::Staged;
    config.fit.scale_estimator = ScaleEstimator::Accel;
    config.fit.accel_half_window_ms = 200;
    config.fit.accel_poly_order = 2;
    config.fit.accel_min_fraction = 0.9;
    config.fit.accel_min_samples = 75;
    config.fit.accel_beta_min = -0.003;
    config.fit.accel_beta_max = 0.007;
    AttemptTrace {
        started_at_unix_ms: 500,
        button_start: None,
        config,
        elapsed: Duration::from_secs(8),
        events: Vec::new(),
        end: AttemptEnd::Cancelled,
        diagnostics: Some(AttemptDiagnostics {
            fit: Some(FigureEightDiagnostics {
                scale_estimator: Some(ScaleEstimator::Accel),
                scale_estimator_used: Some(ScaleEstimator::Static),
                accel_fallback: Some(AccelFallback::JackknifeFailed),
                static_scale: Some(1.01),
                static_scale_se: Some(0.03),
                static_scale_se_hac: Some(0.025),
                static_sample_count: Some(130),
                accel_scale: Some(1.05),
                accel_beta_s2: Some(0.0026),
                accel_scale_se: Some(0.04),
                accel_scale_se_hac: Some(0.032),
                accel_sample_count: Some(120),
                accel_rms_m_s2: Some(2.5),
                accel_position_rms_m: Some(0.006),
                ..Default::default()
            }),
            ..Default::default()
        }),
        steamvr: None,
        dashboard: None,
        after: None,
    }
}

fn assert_legacy_defaults(config: &FigureEightConfig) {
    assert_eq!(config.scale_method, ScaleMethod::Joint);
    assert_eq!(config.scale_estimator, ScaleEstimator::Static);
    assert_eq!(config.accel_half_window_ms, 150);
    assert_eq!(config.accel_poly_order, 3);
    assert_eq!(config.accel_min_fraction, 0.8);
    assert_eq!(config.accel_min_samples, 60);
    assert_eq!(config.accel_beta_min, -0.004);
    assert_eq!(config.accel_beta_max, 0.008);
}

#[test]
fn acceleration_settings_and_all_optional_evidence_round_trip_in_version_three() {
    let directory = TestDirectory::new().unwrap();
    let input = trace();
    let bytes = to_bytes(&input).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["version"], 3);
    assert_eq!(json["config"]["fit"]["scale_estimator"], "accel");
    assert_eq!(
        json["diagnostics"]["fit"]["accel_fallback"],
        "jackknife_failed"
    );
    for field in CONFIG_FIELDS {
        assert!(json["config"]["fit"].get(field).is_some());
    }
    for field in DIAGNOSTIC_FIELDS {
        assert!(json["diagnostics"]["fit"].get(field).is_some());
    }
    write(&directory.0, &input).unwrap();
    let path = attempt_files(&directory.0).unwrap().pop().unwrap().1;
    let decoded = read_current(&path).unwrap();
    assert_eq!(decoded, input);
    assert_eq!(to_bytes(&decoded).unwrap(), bytes);
}

#[test]
fn absent_acceleration_fields_use_historical_defaults_for_versions_one_through_three() {
    let directory = TestDirectory::new().unwrap();
    let path = directory.0.join("legacy-acceleration.json");
    let mut input = trace();
    input.diagnostics = None;
    let saved: serde_json::Value = serde_json::from_slice(&to_bytes(&input).unwrap()).unwrap();
    for version in [1, 2, 3] {
        let mut old = saved.clone();
        old["version"] = serde_json::json!(version);
        let fit = old["config"]["fit"].as_object_mut().unwrap();
        fit.remove("scale_method");
        fit.remove("stage2_reference");
        for field in CONFIG_FIELDS {
            fit.remove(field);
        }
        if version == 1 {
            old["config"] = old["config"]["fit"].take();
            let keys = [
                "sample_hz",
                "timeout",
                "max_offset_ms",
                "offset_step_ms",
                "min_correlation",
                "max_sample_gap",
                "min_pivot_ratio",
                "max_position_rms_m",
                "max_orientation_spread_rad",
                "min_axis_residual_ratio",
                "min_scale",
                "max_scale",
                "fix_scale",
            ];
            old["config"]
                .as_object_mut()
                .unwrap()
                .retain(|key, _| keys.contains(&key.as_str()));
        }
        fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let decoded = read(&path).unwrap();
        assert_legacy_defaults(&decoded.config.fit);
    }
    for name in [
        "2026-12-01-scale-out-of-range.json",
        "2026-12-01-grip-slipped.json",
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/calib-attempts")
            .join(name);
        assert_legacy_defaults(&read(&path).unwrap().config.fit);
    }
}

#[test]
fn missing_diagnostics_stay_none_and_unknown_estimator_or_reason_is_rejected() {
    let directory = TestDirectory::new().unwrap();
    let path = directory.0.join("acceleration-evidence.json");
    let saved: serde_json::Value = serde_json::from_slice(&to_bytes(&trace()).unwrap()).unwrap();
    let mut old = saved.clone();
    for field in DIAGNOSTIC_FIELDS {
        old["diagnostics"]["fit"]
            .as_object_mut()
            .unwrap()
            .remove(field);
    }
    fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let decoded = read_current(&path).unwrap();
    let rewritten: serde_json::Value =
        serde_json::from_slice(&to_bytes(&decoded).unwrap()).unwrap();
    for field in DIAGNOSTIC_FIELDS {
        assert!(rewritten["diagnostics"]["fit"].get(field).is_none());
    }
    for (section, field) in [
        ("config", "scale_estimator"),
        ("diagnostics", "scale_estimator"),
        ("diagnostics", "scale_estimator_used"),
        ("diagnostics", "accel_fallback"),
    ] {
        let mut invalid = saved.clone();
        invalid[section]["fit"][field] = serde_json::json!("unknown");
        fs::write(&path, serde_json::to_vec(&invalid).unwrap()).unwrap();
        assert_eq!(read(&path).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
    for reason in [
        AccelFallback::TooFewSamples,
        AccelFallback::Unsolved,
        AccelFallback::BetaOutOfRange,
        AccelFallback::JackknifeFailed,
    ] {
        let mut input = trace();
        input
            .diagnostics
            .as_mut()
            .unwrap()
            .fit
            .as_mut()
            .unwrap()
            .accel_fallback = Some(reason);
        fs::write(&path, to_bytes(&input).unwrap()).unwrap();
        assert_eq!(read_current(&path).unwrap(), input);
    }
}

#[test]
fn new_configuration_and_diagnostics_reject_nonfinite_floats_before_serialization() {
    let config_fields: [fn(&mut FigureEightConfig) -> &mut f64; 3] = [
        |fit| &mut fit.accel_min_fraction,
        |fit| &mut fit.accel_beta_min,
        |fit| &mut fit.accel_beta_max,
    ];
    let diagnostic_fields: [fn(&mut FigureEightDiagnostics) -> &mut Option<f64>; 9] = [
        |fit| &mut fit.static_scale,
        |fit| &mut fit.static_scale_se,
        |fit| &mut fit.static_scale_se_hac,
        |fit| &mut fit.accel_scale,
        |fit| &mut fit.accel_beta_s2,
        |fit| &mut fit.accel_scale_se,
        |fit| &mut fit.accel_scale_se_hac,
        |fit| &mut fit.accel_rms_m_s2,
        |fit| &mut fit.accel_position_rms_m,
    ];
    for nonfinite in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for field in config_fields {
            let mut input = trace();
            *field(&mut input.config.fit) = nonfinite;
            assert_eq!(
                to_bytes(&input).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
        for field in diagnostic_fields {
            let mut input = trace();
            *field(input.diagnostics.as_mut().unwrap().fit.as_mut().unwrap()) = Some(nonfinite);
            assert_eq!(
                to_bytes(&input).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }
}

#[test]
fn acceleration_comparison_rows_are_replay_only_and_leave_the_live_summary_identical() {
    let attempt = CalibrationAttempt { trace: trace() };
    let mut detailed = Vec::new();
    write_report(&mut detailed, &attempt).unwrap();
    let detailed = String::from_utf8(detailed).unwrap();
    assert!(
        detailed.contains(
            "scale_estimator requested accel used static accel_fallback jackknife_failed\n"
        )
    );
    assert!(detailed.contains(
        "scale_static scale 1.010000 scale_se 0.030000 scale_se_hac 0.025000 sample_count 130\n"
    ));
    assert!(detailed.contains("scale_accel scale 1.050000 beta_s2 0.002600 scale_se 0.040000 scale_se_hac 0.032000 sample_count 120 accel_rms_m_s2 2.500000 position_rms_m 0.006000\n"));
    let mut baseline = attempt.clone();
    baseline.trace.diagnostics.as_mut().unwrap().fit = Some(FigureEightDiagnostics::default());
    let mut live = Vec::new();
    let mut expected = Vec::new();
    write_summary(&mut live, &attempt).unwrap();
    write_summary(&mut expected, &baseline).unwrap();
    assert_eq!(live, expected);
}
