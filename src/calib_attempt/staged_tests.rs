use super::*;
use crate::paths::TestDirectory;

fn stage_fit() -> FigureEightFit {
    FigureEightFit {
        axis_map: AxisMap::IDENTITY,
        calibration: Calibration::new(0.4, Vec3::new(0.1, -0.2, 0.3), 1.0),
        offset_ms: 3,
        sample_count: 120,
        position_rms_m: 0.005,
        orientation_spread_rad: 0.01,
        lever_arm_m: Vec3::new(0.06, -0.04, 0.09),
        lever_m: 0.13,
        lever_se_m: 0.002,
        axis_residual_ratio: Some(4.0),
        scale_mode: ScaleMode::FixedImprecise,
        off_pivot_rms_m: 0.03,
    }
}

fn staged_trace() -> AttemptTrace {
    let mut config = CalibrationFlowConfig::default();
    config.fit.scale_method = ScaleMethod::Staged;
    config.fit.stage2_reference = Stage2Reference::Grip;
    AttemptTrace {
        started_at_unix_ms: 400,
        button_start: None,
        config,
        elapsed: Duration::from_secs(2),
        events: Vec::new(),
        end: AttemptEnd::Cancelled,
        diagnostics: Some(AttemptDiagnostics {
            fit: Some(FigureEightDiagnostics {
                scale_method: Some(ScaleMethod::Staged),
                stage2_reference: Some(Stage2Reference::Grip),
                stage1: Some(StageOneDiagnostics {
                    fit: stage_fit(),
                    refinement: RefinementDiagnostics {
                        position_offset_ms: 3,
                        orientation_offset_ms: -4,
                        theta_orientation_weight: 3.0,
                        position_only_yaw_rad: 0.399,
                    },
                }),
                stage1_position_rms_m: Some(0.005),
                stage1_free_position_rms_m: Some(0.004),
                stationary_point_m: Some(Vec3::new(0.4, 0.7, -0.2)),
                stage2_grip_shift_mm: Some(0.125),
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
fn new_staged_configuration_and_evidence_round_trip_without_a_format_version_change() {
    assert_eq!(
        FigureEightConfig::default().scale_method,
        ScaleMethod::Staged
    );
    assert_eq!(
        FigureEightConfig::default().stage2_reference,
        Stage2Reference::Pivot
    );
    let directory = TestDirectory::new().unwrap();
    let input = staged_trace();
    let bytes = to_bytes(&input).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["version"], 3);
    assert_eq!(json["config"]["fit"]["scale_method"], "staged");
    assert_eq!(json["config"]["fit"]["stage2_reference"], "grip");
    let fit = &json["diagnostics"]["fit"];
    assert_eq!(fit["scale_method"], "staged");
    assert_eq!(fit["stage2_reference"], "grip");
    assert_eq!(fit["stage1"]["fit"]["calibration"]["yaw_rad"], 0.4);
    assert_eq!(fit["stage1"]["refinement"]["position_offset_ms"], 3);
    assert_eq!(fit["stage1"]["refinement"]["orientation_offset_ms"], -4);
    assert_eq!(fit["stage1_position_rms_m"], 0.005);
    assert_eq!(fit["stage1_free_position_rms_m"], 0.004);
    assert_eq!(fit["stage2_grip_shift_mm"], 0.125);
    write(&directory.0, &input).unwrap();
    let path = attempt_files(&directory.0).unwrap().pop().unwrap().1;
    let (decoded, used_defaults) = read_with_refinement_defaults(&path).unwrap();
    assert!(!used_defaults);
    assert_eq!(decoded, input);
    assert_eq!(read_current(&path).unwrap(), input);
    assert_eq!(to_bytes(&decoded).unwrap(), bytes);
}

#[test]
fn absent_stage_one_residual_fields_preserve_older_staged_recordings() {
    let directory = TestDirectory::new().unwrap();
    let path = directory.0.join("legacy-stage-residuals.json");
    let input = staged_trace();
    let saved: serde_json::Value = serde_json::from_slice(&to_bytes(&input).unwrap()).unwrap();
    for missing in 1..4 {
        let mut old = saved.clone();
        let mut expected = input.clone();
        let expected_fit = expected.diagnostics.as_mut().unwrap().fit.as_mut().unwrap();
        let old_fit = old["diagnostics"]["fit"].as_object_mut().unwrap();
        if missing & 1 != 0 {
            old_fit.remove("stage1_position_rms_m");
            expected_fit.stage1_position_rms_m = None;
        }
        if missing & 2 != 0 {
            old_fit.remove("stage1_free_position_rms_m");
            expected_fit.stage1_free_position_rms_m = None;
        }
        fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let decoded = read_current(&path).unwrap();
        assert_eq!(decoded, expected);
        let round_trip: serde_json::Value =
            serde_json::from_slice(&to_bytes(&decoded).unwrap()).unwrap();
        let fit = &round_trip["diagnostics"]["fit"];
        if missing & 1 != 0 {
            assert!(fit.get("stage1_position_rms_m").is_none());
        }
        if missing & 2 != 0 {
            assert!(fit.get("stage1_free_position_rms_m").is_none());
        }
        assert_eq!(fit["stage1"], saved["diagnostics"]["fit"]["stage1"]);
    }
}

#[test]
fn traces_without_method_fields_keep_joint_and_pivot_for_versions_one_through_three() {
    let directory = TestDirectory::new().unwrap();
    let path = directory.0.join("legacy-methods.json");
    let mut trace = staged_trace();
    trace.diagnostics = None;
    let saved: serde_json::Value = serde_json::from_slice(&to_bytes(&trace).unwrap()).unwrap();
    for version in [1, 2, 3] {
        let mut old = saved.clone();
        old["version"] = serde_json::json!(version);
        let fit = old["config"]["fit"].as_object_mut().unwrap();
        fit.remove("scale_method");
        fit.remove("stage2_reference");
        if version == 1 {
            // Version one stored only the original fit settings, without a flow wrapper.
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
        assert_eq!(decoded.config.fit.scale_method, ScaleMethod::Joint);
        assert_eq!(decoded.config.fit.stage2_reference, Stage2Reference::Pivot);
        assert_eq!(
            decoded.config.fit.min_correlation,
            trace.config.fit.min_correlation
        );
        assert_eq!(decoded.end, AttemptEnd::Cancelled);
    }
    for name in [
        "2026-12-01-scale-out-of-range.json",
        "2026-12-01-grip-slipped.json",
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/calib-attempts")
            .join(name);
        let decoded = read(&path).unwrap();
        assert_eq!(decoded.config.fit.scale_method, ScaleMethod::Joint);
        assert_eq!(decoded.config.fit.stage2_reference, Stage2Reference::Pivot);
        if let Some(fit) = decoded.diagnostics.and_then(|diagnostics| diagnostics.fit) {
            assert!(fit.stage1.is_none());
            assert!(fit.stage1_position_rms_m.is_none());
            assert!(fit.stage1_free_position_rms_m.is_none());
            assert!(fit.stationary_point_m.is_none());
            assert!(fit.stage2_grip_shift_mm.is_none());
        }
    }
}

#[test]
fn unknown_methods_and_references_are_rejected_in_settings_and_optional_evidence() {
    let directory = TestDirectory::new().unwrap();
    let path = directory.0.join("unknown-method.json");
    let saved: serde_json::Value =
        serde_json::from_slice(&to_bytes(&staged_trace()).unwrap()).unwrap();
    for (section, field) in [
        ("config", "scale_method"),
        ("config", "stage2_reference"),
        ("diagnostics", "scale_method"),
        ("diagnostics", "stage2_reference"),
    ] {
        let mut invalid = saved.clone();
        invalid[section]["fit"][field] = serde_json::json!("unknown");
        fs::write(&path, serde_json::to_vec(&invalid).unwrap()).unwrap();
        assert_eq!(read(&path).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
}

#[test]
fn new_optional_staged_evidence_cannot_write_nonfinite_values() {
    let directory = TestDirectory::new().unwrap();
    let changes: [fn(&mut FigureEightDiagnostics); 11] = [
        |fit| fit.stage1.as_mut().unwrap().fit.calibration.translation.z = f64::NAN,
        |fit| fit.stage1.as_mut().unwrap().fit.calibration.yaw_rad = f64::INFINITY,
        |fit| fit.stage1.as_mut().unwrap().fit.lever_arm_m.y = f64::NAN,
        |fit| fit.stage1.as_mut().unwrap().fit.position_rms_m = f64::INFINITY,
        |fit| fit.stage1.as_mut().unwrap().fit.axis_residual_ratio = Some(f64::NAN),
        |fit| fit.stage1_position_rms_m = Some(f64::INFINITY),
        |fit| fit.stage1_free_position_rms_m = Some(f64::NAN),
        |fit| {
            fit.stage1
                .as_mut()
                .unwrap()
                .refinement
                .theta_orientation_weight = f64::NAN
        },
        |fit| {
            fit.stage1
                .as_mut()
                .unwrap()
                .refinement
                .position_only_yaw_rad = f64::INFINITY
        },
        |fit| fit.stationary_point_m.as_mut().unwrap().z = f64::NAN,
        |fit| fit.stage2_grip_shift_mm = Some(f64::INFINITY),
    ];
    for change in changes {
        let mut input = staged_trace();
        change(input.diagnostics.as_mut().unwrap().fit.as_mut().unwrap());
        assert_eq!(
            to_bytes(&input).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            write(&directory.0, &input).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(attempt_files(&directory.0).unwrap().is_empty());
    }
}
