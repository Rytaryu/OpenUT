use super::*;
use crate::calib_attempt_report::{write_report, write_summary};
use crate::calib_flow::{CalibrationAttempt, replay_attempt};
use crate::paths::TestDirectory;
use openut_space::calib::scale_history_candidate;

fn trace() -> AttemptTrace {
    let mut config = CalibrationFlowConfig::default();
    config.fit.scale_prior_center = 1.065;
    config.fit.scale_prior_sd = 0.03;
    AttemptTrace {
        started_at_unix_ms: 123,
        button_start: None,
        config,
        elapsed: Duration::from_secs(8),
        events: Vec::new(),
        end: AttemptEnd::Completed,
        diagnostics: Some(AttemptDiagnostics {
            fit: Some(FigureEightDiagnostics {
                scale_method: Some(ScaleMethod::Staged),
                scale_estimator_used: Some(ScaleEstimator::Accel),
                scale_mode: Some(ScaleMode::Shrunk),
                accel_scale: Some(1.049),
                scale_se_used: Some(0.042),
                scale_prior_source: Some(ScalePriorSource::History),
                scale_history_count: Some(6),
                scale_history_update: Some(ScaleHistoryUpdate {
                    added: true,
                    reason: None,
                    z: Some(-0.31),
                    deviation: 0,
                    reset: false,
                    cleared_map_change: false,
                }),
                ..Default::default()
            }),
            ..Default::default()
        }),
        steamvr: None,
        dashboard: None,
        after: None,
    }
}

#[test]
fn scale_history_configuration_and_diagnostics_round_trip_without_a_version_change() {
    let input = trace();
    let bytes = to_bytes(&input).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["version"], 3);
    assert_eq!(json["config"]["fit"]["scale_prior_center"], 1.065);
    assert_eq!(json["config"]["fit"]["scale_prior_sd"], 0.03);
    assert_eq!(json["diagnostics"]["fit"]["scale_prior_source"], "history");
    assert_eq!(json["diagnostics"]["fit"]["scale_history_count"], 6);
    assert_eq!(
        json["diagnostics"]["fit"]["scale_history_update"]["added"],
        true
    );
    let directory = TestDirectory::new().unwrap();
    write(&directory.0, &input).unwrap();
    let path = attempt_files(&directory.0).unwrap().pop().unwrap().1;
    let decoded = read_current(&path).unwrap();
    assert_eq!(decoded, input);
    assert_eq!(to_bytes(&decoded).unwrap(), bytes);
}

#[test]
fn old_recordings_default_to_center_one_and_absent_history_diagnostics_remain_absent() {
    let directory = TestDirectory::new().unwrap();
    let path = directory.0.join("old-center.json");
    let mut old: serde_json::Value = serde_json::from_slice(&to_bytes(&trace()).unwrap()).unwrap();
    old["config"]["fit"]
        .as_object_mut()
        .unwrap()
        .remove("scale_prior_center");
    for field in [
        "scale_prior_source",
        "scale_history_count",
        "scale_history_update",
    ] {
        old["diagnostics"]["fit"]
            .as_object_mut()
            .unwrap()
            .remove(field);
    }
    fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let decoded = read_current(&path).unwrap();
    assert_eq!(decoded.config.fit.scale_prior_center, 1.0);
    let fit = decoded.diagnostics.as_ref().unwrap().fit.as_ref().unwrap();
    assert_eq!(fit.scale_prior_source, None);
    assert_eq!(fit.scale_history_count, None);
    assert_eq!(fit.scale_history_update, None);
    for name in [
        "2026-12-01-scale-out-of-range.json",
        "2026-12-01-grip-slipped.json",
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/calib-attempts")
            .join(name);
        let recorded = read(&path).unwrap();
        assert_eq!(recorded.config.fit.scale_prior_center, 1.0);
        let baseline = replay_attempt(&recorded, recorded.config.clone()).unwrap();
        let mut explicit = recorded.config.clone();
        explicit.fit.scale_prior_center = 1.0;
        assert_eq!(
            replay_attempt(&recorded, explicit).unwrap().trace,
            baseline.trace
        );
    }
}

#[test]
fn all_history_sources_and_skip_reasons_keep_their_machine_readable_names() {
    let directory = TestDirectory::new().unwrap();
    let path = directory.0.join("history-enums.json");
    for (source, name) in [
        (ScalePriorSource::History, "history"),
        (ScalePriorSource::TooFew, "too_few"),
        (ScalePriorSource::Suspended, "suspended"),
        (ScalePriorSource::Disabled, "disabled"),
        (ScalePriorSource::MapChanged, "map_changed"),
    ] {
        let mut input = trace();
        input
            .diagnostics
            .as_mut()
            .unwrap()
            .fit
            .as_mut()
            .unwrap()
            .scale_prior_source = Some(source);
        let bytes = to_bytes(&input).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["diagnostics"]["fit"]["scale_prior_source"], name);
        fs::write(&path, bytes).unwrap();
        assert_eq!(read(&path).unwrap(), input);
    }
    for (reason, name) in [
        (ScaleHistorySkip::NotStaged, "not_staged"),
        (ScaleHistorySkip::Fixed, "fixed"),
        (ScaleHistorySkip::StaticFallback, "static_fallback"),
        (ScaleHistorySkip::OutOfRange, "out_of_range"),
        (ScaleHistorySkip::Imprecise, "imprecise"),
    ] {
        let mut input = trace();
        input
            .diagnostics
            .as_mut()
            .unwrap()
            .fit
            .as_mut()
            .unwrap()
            .scale_history_update = Some(ScaleHistoryUpdate {
            added: false,
            reason: Some(reason),
            z: None,
            deviation: 0,
            reset: false,
            cleared_map_change: false,
        });
        let bytes = to_bytes(&input).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            json["diagnostics"]["fit"]["scale_history_update"]["reason"],
            name
        );
        fs::write(&path, bytes).unwrap();
        assert_eq!(read(&path).unwrap(), input);
    }
    let mut unknown: serde_json::Value =
        serde_json::from_slice(&to_bytes(&trace()).unwrap()).unwrap();
    unknown["diagnostics"]["fit"]["scale_prior_source"] = serde_json::json!("unknown");
    fs::write(&path, serde_json::to_vec(&unknown).unwrap()).unwrap();
    assert_eq!(read(&path).unwrap_err().kind(), io::ErrorKind::InvalidData);
}

#[test]
fn replay_reports_the_prior_and_history_eligibility_without_adding_to_live_summary() {
    let attempt = CalibrationAttempt { trace: trace() };
    let mut out = Vec::new();
    write_report(&mut out, &attempt).unwrap();
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.contains("scale_prior center 1.065000 sd 0.030000 source history history_count 6\n")
    );
    assert!(out.contains("scale_history_candidate eligible true scale 1.049000 se 0.042000\n"));
    let mut fallback = attempt.clone();
    fallback
        .trace
        .diagnostics
        .as_mut()
        .unwrap()
        .fit
        .as_mut()
        .unwrap()
        .scale_estimator_used = Some(ScaleEstimator::Static);
    let mut out = Vec::new();
    write_report(&mut out, &fallback).unwrap();
    assert!(
        String::from_utf8(out)
            .unwrap()
            .contains("scale_history_candidate eligible false reason static_fallback\n")
    );
    let mut summary = Vec::new();
    write_summary(&mut summary, &attempt).unwrap();
    assert!(
        !String::from_utf8(summary)
            .unwrap()
            .contains("scale_prior center")
    );
}

#[test]
fn synthetic_replay_uses_the_saved_prior_center_and_candidate_ignores_after_samples() {
    for name in ["scale-107-accel.json", "scale-100-static.json"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/calib-synthetic")
            .join(name);
        let mut recorded = read(&path).unwrap();
        recorded.config.fit.scale_method = ScaleMethod::Staged;
        recorded.config.fit.scale_estimator = ScaleEstimator::Accel;
        recorded.config.fit.scale_prior_center = 1.065;
        recorded.config.fit.scale_prior_sd = 0.03;
        let baseline = replay_attempt(&recorded, recorded.config.clone()).unwrap();
        let diagnostic = baseline
            .trace
            .diagnostics
            .as_ref()
            .unwrap()
            .fit
            .as_ref()
            .unwrap();
        let (scale, se) = scale_history_candidate(&recorded.config.fit, diagnostic).unwrap();
        assert!((scale - diagnostic.accel_scale.unwrap()).abs() < 1e-12);
        assert!((se - diagnostic.scale_se_used.unwrap()).abs() < 1e-12);
        let posterior = diagnostic.fit.unwrap().calibration.scale;
        let weight = 0.03_f64.powi(2) / (0.03_f64.powi(2) + se.powi(2));
        assert!((posterior - (1.065 + weight * (scale - 1.065))).abs() < 1e-12);
        let directory = TestDirectory::new().unwrap();
        write(&directory.0, &baseline.trace).unwrap();
        let saved_path = attempt_files(&directory.0).unwrap().pop().unwrap().1;
        let saved = read_current(&saved_path).unwrap();
        let replayed = replay_attempt(&saved, saved.config.clone()).unwrap();
        assert_eq!(
            replayed
                .trace
                .diagnostics
                .as_ref()
                .unwrap()
                .fit
                .as_ref()
                .unwrap()
                .fit
                .unwrap()
                .calibration
                .scale,
            posterior
        );
        recorded.after = None;
        let without_after = replay_attempt(&recorded, recorded.config.clone()).unwrap();
        let diagnostic = without_after
            .trace
            .diagnostics
            .as_ref()
            .unwrap()
            .fit
            .as_ref()
            .unwrap();
        let (without_scale, without_se) =
            scale_history_candidate(&recorded.config.fit, diagnostic).unwrap();
        assert_eq!((without_scale, without_se), (scale, se));
    }
}

#[test]
fn nonfinite_prior_center_and_history_z_cannot_be_written_as_null() {
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut input = trace();
        input.config.fit.scale_prior_center = value;
        assert_eq!(
            to_bytes(&input).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        let mut input = trace();
        input
            .diagnostics
            .as_mut()
            .unwrap()
            .fit
            .as_mut()
            .unwrap()
            .scale_history_update
            .as_mut()
            .unwrap()
            .z = Some(value);
        assert_eq!(
            to_bytes(&input).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}

#[test]
fn early_attempt_reservation_keeps_its_actual_name_across_later_writes() {
    let directory = TestDirectory::new().unwrap();
    let input = trace();
    write(&directory.0, &input).unwrap();
    let first_name = "attempt-00000000000000000123-00000000000000000000.json";
    let first_bytes = fs::read(directory.0.join(first_name)).unwrap();
    let pending = reserve_attempt(&directory.0, 123).unwrap();
    assert_eq!(
        pending.name(),
        "attempt-00000000000000000123-00000000000000000001.json"
    );
    let reserved = reserve_attempt(&directory.0, 123).unwrap();
    let name = reserved.name().to_owned();
    assert_eq!(
        name,
        "attempt-00000000000000000123-00000000000000000002.json"
    );
    assert!(!directory.0.join(&name).exists());
    write(&directory.0, &input).unwrap();
    write_reserved_detailed(&input, reserved).unwrap();
    assert_eq!(read(&directory.0.join(&name)).unwrap(), input);
    assert_eq!(fs::read(directory.0.join(first_name)).unwrap(), first_bytes);
    assert!(!directory.0.join(format!(".{name}.tmp")).exists());
    let pending_name = pending.name().to_owned();
    drop(pending);
    assert!(!directory.0.join(format!(".{pending_name}.tmp")).exists());
}

#[test]
fn abandoned_or_mismatched_reserved_attempt_does_not_leave_a_recording_or_temp_file() {
    let directory = TestDirectory::new().unwrap();
    let reserved = reserve_attempt(&directory.0, 123).unwrap();
    let name = reserved.name().to_owned();
    let mut input = trace();
    input.started_at_unix_ms += 1;
    let error = write_reserved_detailed(&input, reserved).err().unwrap();
    assert_eq!(error.operation(), "validate_reservation");
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert!(!directory.0.join(&name).exists());
    assert!(!directory.0.join(format!(".{name}.tmp")).exists());
}

#[test]
fn map_check_and_clear_round_trip_with_old_record_defaults() {
    let directory = TestDirectory::new().unwrap();
    let path = directory.0.join("map-check.json");
    for (reason, distance, label) in [
        (Some(ScaleHistoryMapReason::AxisMap), None, "axis_map"),
        (
            Some(ScaleHistoryMapReason::Distance),
            Some(0.412),
            "distance",
        ),
        (None, Some(0.009), "null"),
    ] {
        let mut input = trace();
        let diag = input.diagnostics.as_mut().unwrap().fit.as_mut().unwrap();
        diag.scale_prior_source = Some(ScalePriorSource::MapChanged);
        diag.scale_history_map_check = Some(ScaleHistoryMapCheck {
            changed: reason.is_some(),
            reason,
            hand_distance_m: distance,
            ..ScaleHistoryMapCheck::default()
        });
        diag.scale_history_update
            .as_mut()
            .unwrap()
            .cleared_map_change = true;
        let bytes = to_bytes(&input).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let check = &json["diagnostics"]["fit"]["scale_history_map_check"];
        assert!(check.get("returned").is_none());
        assert!(check.get("returned_distance_m").is_none());
        assert!(check.get("returned_history_slot").is_none());
        if label == "null" {
            assert!(check["reason"].is_null());
        } else {
            assert_eq!(check["reason"], label);
        }
        assert_eq!(
            json["diagnostics"]["fit"]["scale_history_update"]["cleared_map_change"],
            true
        );
        fs::write(&path, bytes).unwrap();
        assert_eq!(read(&path).unwrap(), input);
        let mut report = Vec::new();
        write_report(&mut report, &CalibrationAttempt { trace: input }).unwrap();
        let report = String::from_utf8(report).unwrap();
        assert!(report.contains("source map_changed"));
        assert!(report.contains(&format!("reason {label} hand_distance_m")));
    }
    let mut old: serde_json::Value = serde_json::from_slice(&to_bytes(&trace()).unwrap()).unwrap();
    old["diagnostics"]["fit"]["scale_history_update"]
        .as_object_mut()
        .unwrap()
        .remove("cleared_map_change");
    fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let decoded = read(&path).unwrap();
    let diag = decoded.diagnostics.unwrap().fit.unwrap();
    assert_eq!(diag.scale_history_map_check, None);
    assert!(!diag.scale_history_update.unwrap().cleared_map_change);
}

#[test]
fn map_return_serializes_only_coordinate_free_match_evidence() {
    let mut input = trace();
    input
        .diagnostics
        .as_mut()
        .unwrap()
        .fit
        .as_mut()
        .unwrap()
        .scale_history_map_check = Some(ScaleHistoryMapCheck {
        changed: true,
        reason: Some(ScaleHistoryMapReason::Distance),
        hand_distance_m: Some(0.33),
        returned: Some(true),
        returned_distance_m: Some(0.011),
        returned_history_slot: Some(2),
    });
    let directory = TestDirectory::new().unwrap();
    let path = directory.0.join("returned.json");
    let bytes = to_bytes(&input).unwrap();
    let mut json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        json["diagnostics"]["fit"]["scale_history_map_check"],
        serde_json::json!({
            "changed": true, "reason": "distance", "hand_distance_m": 0.33,
            "returned": true, "returned_distance_m": 0.011, "returned_history_slot": 2
        })
    );
    fs::write(&path, bytes).unwrap();
    assert_eq!(read(&path).unwrap(), input);
    json["diagnostics"]["fit"]["scale_history_map_check"]["returned_history_slot"] =
        serde_json::json!(3);
    fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
    assert_eq!(read(&path).unwrap_err().kind(), io::ErrorKind::InvalidData);
}

#[test]
fn map_check_rejects_nonfinite_or_negative_distance_before_json_serialization() {
    for distance in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.001] {
        let mut input = trace();
        input
            .diagnostics
            .as_mut()
            .unwrap()
            .fit
            .as_mut()
            .unwrap()
            .scale_history_map_check = Some(ScaleHistoryMapCheck {
            changed: true,
            reason: Some(ScaleHistoryMapReason::Distance),
            hand_distance_m: Some(distance),
            ..ScaleHistoryMapCheck::default()
        });
        assert_eq!(
            to_bytes(&input).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    let directory = TestDirectory::new().unwrap();
    let path = directory.0.join("negative-distance.json");
    let mut bad: serde_json::Value = serde_json::from_slice(&to_bytes(&trace()).unwrap()).unwrap();
    bad["diagnostics"]["fit"]["scale_history_map_check"] =
        serde_json::json!({"changed":true,"reason":"distance","hand_distance_m":-0.001});
    fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
    assert_eq!(read(&path).unwrap_err().kind(), io::ErrorKind::InvalidData);
}
