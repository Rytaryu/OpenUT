use super::*;
use crate::calib_attempt_report::{write_report, write_summary};
use crate::calib_flow::CalibrationAttempt;
use crate::paths::TestDirectory;

fn trace() -> AttemptTrace {
    AttemptTrace {
        started_at_unix_ms: 100,
        button_start: None,
        config: CalibrationFlowConfig::default(),
        elapsed: Duration::from_secs(8),
        events: Vec::new(),
        end: AttemptEnd::Completed,
        diagnostics: Some(AttemptDiagnostics {
            fit_started_at: Some(Duration::from_secs(7)),
            stage1_applied_at: Some(Duration::new(7, 123_456_789)),
            stage2_applied_at: Some(Duration::new(7, 158_456_790)),
            ..Default::default()
        }),
        steamvr: None,
        dashboard: None,
        after: None,
    }
}

#[test]
fn staged_application_times_round_trip_at_nanosecond_precision_in_version_three() {
    let input = trace();
    let bytes = to_bytes(&input).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["version"], 3);
    assert_eq!(
        json["diagnostics"]["stage1_applied_at"],
        serde_json::json!({"secs": 7, "nanos": 123_456_789})
    );
    assert_eq!(
        json["diagnostics"]["stage2_applied_at"],
        serde_json::json!({"secs": 7, "nanos": 158_456_790})
    );
    let directory = TestDirectory::new().unwrap();
    write(&directory.0, &input).unwrap();
    let path = attempt_files(&directory.0).unwrap().pop().unwrap().1;
    let decoded = read_current(&path).unwrap();
    assert_eq!(decoded, input);
    assert_eq!(to_bytes(&decoded).unwrap(), bytes);
}

#[test]
fn cancellation_after_stage_one_keeps_only_the_applied_first_stage_time() {
    let mut input = trace();
    input.end = AttemptEnd::Cancelled;
    input.diagnostics.as_mut().unwrap().stage2_applied_at = None;
    let bytes = to_bytes(&input).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert!(json["diagnostics"].get("stage1_applied_at").is_some());
    assert!(json["diagnostics"].get("stage2_applied_at").is_none());
    let directory = TestDirectory::new().unwrap();
    write(&directory.0, &input).unwrap();
    let path = attempt_files(&directory.0).unwrap().pop().unwrap().1;
    let decoded = read_current(&path).unwrap();
    assert_eq!(decoded, input);
    let mut report = Vec::new();
    write_report(&mut report, &CalibrationAttempt { trace: decoded }).unwrap();
    let report = String::from_utf8(report).unwrap();
    assert!(report.contains("stage1_applied_at_seconds 7.123457\n"));
    assert!(!report.contains("stage2_applied_at_seconds"));
}

#[test]
fn older_versions_without_application_times_default_to_none_and_omit_them_on_rewrite() {
    let directory = TestDirectory::new().unwrap();
    let path = directory.0.join("legacy-staged-times.json");
    let saved: serde_json::Value = serde_json::from_slice(&to_bytes(&trace()).unwrap()).unwrap();
    for version in [1, 2, 3] {
        let mut old = saved.clone();
        old["version"] = serde_json::json!(version);
        let diagnostics = old["diagnostics"].as_object_mut().unwrap();
        diagnostics.remove("stage1_applied_at");
        diagnostics.remove("stage2_applied_at");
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
        let diagnostics = decoded.diagnostics.as_ref().unwrap();
        assert_eq!(diagnostics.stage1_applied_at, None);
        assert_eq!(diagnostics.stage2_applied_at, None);
        assert_eq!(diagnostics.fit_started_at, Some(Duration::from_secs(7)));
        let rewritten: serde_json::Value =
            serde_json::from_slice(&to_bytes(&decoded).unwrap()).unwrap();
        assert_eq!(rewritten["version"], 3);
        assert!(rewritten["diagnostics"].get("stage1_applied_at").is_none());
        assert!(rewritten["diagnostics"].get("stage2_applied_at").is_none());
    }
}

#[test]
fn application_times_appear_only_in_detailed_reports_without_changing_live_summary() {
    let attempt = CalibrationAttempt { trace: trace() };
    let mut detailed = Vec::new();
    write_report(&mut detailed, &attempt).unwrap();
    let detailed = String::from_utf8(detailed).unwrap();
    assert!(detailed.contains("stage1_applied_at_seconds 7.123457\n"));
    assert!(detailed.contains("stage2_applied_at_seconds 7.158457\n"));

    let mut without_times = attempt.clone();
    let diagnostics = without_times.trace.diagnostics.as_mut().unwrap();
    diagnostics.stage1_applied_at = None;
    diagnostics.stage2_applied_at = None;
    let mut expected_summary = Vec::new();
    write_summary(&mut expected_summary, &without_times).unwrap();
    let mut summary = Vec::new();
    write_summary(&mut summary, &attempt).unwrap();
    assert_eq!(summary, expected_summary);

    let mut old_report = Vec::new();
    write_report(&mut old_report, &without_times).unwrap();
    let old_report = String::from_utf8(old_report).unwrap();
    assert!(!old_report.contains("stage1_applied_at_seconds"));
    assert!(!old_report.contains("stage2_applied_at_seconds"));
}
