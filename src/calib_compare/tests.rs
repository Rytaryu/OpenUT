use super::report::{markdown, mean, median};
use super::*;
use crate::calib_flow::AttemptDiagnostics;
use crate::calib_flow::CalibrationFailure;
use openut_space::calib::ScaleMethod;
use openut_space::calib::{
    FigureEightFit, FitError, RefinementDiagnostics, ScaleMode, StageOneDiagnostics,
};
use openut_space::{AxisMap, Calibration, Vec3};
use std::time::Duration;

fn identity() -> OverlapTransform {
    OverlapTransform {
        axis_map: AxisMap::IDENTITY,
        calibration: Calibration::IDENTITY,
        position_offset_ms: 0,
    }
}

fn record(methods: Vec<MethodOutcome>) -> RecordReport {
    RecordReport {
        file_name: "synthetic.json".to_owned(),
        exclusion: None,
        diagnostics: None,
        diagnostic_failure: None,
        interval: None,
        methods,
        synthetic_truth: None,
        completed: true,
        history: None,
        after_reference: None,
        after_reference_failure: None,
    }
}

#[test]
fn selected_methods_keep_order_and_reject_unknown_empty_or_repeated_names() {
    assert_eq!(
        Method::parse_list("accel-5,joint-3"),
        Some(vec![Method::Accel5, Method::Joint3])
    );
    for invalid in ["", "unknown", "accel-5,", ",saved", "saved,saved", " saved"] {
        assert_eq!(Method::parse_list(invalid), None, "{invalid}");
    }
    assert_eq!(
        Method::ALL.map(Method::name),
        [
            "saved",
            "scale1",
            "joint-3",
            "static-3",
            "static-5",
            "static-10",
            "static-none",
            "accel-3",
            "accel-5",
            "accel-10",
            "accel-none",
            "hist-2",
            "hist-3",
            "hist-5"
        ]
    );
}

#[test]
fn definitions_set_ranges_and_priors_without_changing_common_overrides() {
    let mut saved = CalibrationFlowConfig::default();
    saved.fit.scale_prior_center = 1.065;
    saved.fit.scale_prior_sd = 0.03;
    let expected_saved = saved.clone();
    Method::Saved.configure(&mut saved);
    assert_eq!(saved, expected_saved);

    for method in Method::ALL.into_iter().filter(|m| *m != Method::Saved) {
        let mut config = CalibrationFlowConfig::default();
        config.fit.accel_half_window_ms = 200;
        config.fit.scale_prior_center = 1.065;
        config.fit.fix_scale = true;
        let prior = config.fit.scale_prior_sd;
        method.configure(&mut config);
        assert_eq!(config.fit.accel_half_window_ms, 200);
        assert_eq!(config.fit.scale_prior_center, 1.0);
        assert!(config.fit.fix_scale);
        let joint = method == Method::Joint3;
        assert_eq!(
            config.fit.scale_method,
            if joint {
                ScaleMethod::Joint
            } else {
                ScaleMethod::Staged
            }
        );
        assert_eq!(
            (config.fit.min_scale, config.fit.max_scale),
            if joint { (0.9, 1.1) } else { (0.85, 1.15) }
        );
        let expected = match method {
            Method::Scale1 => prior,
            Method::Joint3 | Method::Static3 | Method::Accel3 => 0.03,
            Method::Static5 | Method::Accel5 | Method::Hist2 | Method::Hist3 | Method::Hist5 => {
                0.05
            }
            Method::Static10 | Method::Accel10 => 0.10,
            Method::StaticNone | Method::AccelNone => 1000.0,
            Method::Saved => unreachable!(),
        };
        assert_eq!(config.fit.scale_prior_sd, expected);
    }
}

#[test]
fn missing_saved_does_not_remove_a_complete_case_and_failures_do() {
    let successful = || MethodOutcome {
        transform: Some(identity()),
        failure: None,
    };
    let missing = || MethodOutcome {
        transform: None,
        failure: None,
    };
    let failed = || MethodOutcome {
        transform: None,
        failure: Some("ScaleOutOfRange".to_owned()),
    };
    let report = ComparisonReport {
        methods: vec![Method::Saved, Method::Accel5, Method::Joint3],
        records: vec![
            record(vec![missing(), successful(), successful()]),
            record(vec![successful(), successful(), failed()]),
        ],
        cells: vec![],
        diagnostics_replayed: true,
    };
    assert_eq!(report.common_cohort(), vec![0]);
    let mut text = Vec::new();
    report.write_markdown(&mut text).unwrap();
    let text = String::from_utf8(text).unwrap();
    assert!(text.contains("| saved | 1 | 0 | — | — | 0 | — | — | — | 0 |"));
    assert!(text.contains("| joint-3 | 1 | 0 | — | — | 0 | — | — | — | 1 |"));
}

fn stage1_trace() -> AttemptTrace {
    let mut trace = calib_attempt::read(Path::new(
        "tests/fixtures/calib-synthetic/scale-100-static.json",
    ))
    .unwrap();
    let fit = FigureEightFit {
        axis_map: AxisMap::IDENTITY,
        calibration: Calibration::IDENTITY,
        offset_ms: 0,
        sample_count: 100,
        position_rms_m: 0.001,
        orientation_spread_rad: 0.001,
        lever_arm_m: Vec3::ZERO,
        lever_m: 0.0,
        lever_se_m: 0.0,
        axis_residual_ratio: None,
        scale_mode: ScaleMode::Estimated,
        off_pivot_rms_m: 0.1,
    };
    let refinement = RefinementDiagnostics {
        position_offset_ms: 0,
        orientation_offset_ms: 0,
        theta_orientation_weight: 0.5,
        position_only_yaw_rad: 0.0,
    };
    trace.diagnostics = Some(AttemptDiagnostics {
        fit: Some(FigureEightDiagnostics {
            stage1: Some(StageOneDiagnostics { fit, refinement }),
            ..Default::default()
        }),
        ..Default::default()
    });
    trace
}

#[test]
fn stage1_rejects_partial_failed_fit_but_retains_applied_t1_after_stage2_failure() {
    let mut trace = stage1_trace();
    assert!(stage1_transform(&trace).is_some());
    trace.end = AttemptEnd::Failed(CalibrationFailure::GripSlipped);
    trace.diagnostics.as_mut().unwrap().fit_error = Some(FitError::GripSlipped);
    assert!(stage1_transform(&trace).is_none());
    trace.end = AttemptEnd::Failed(CalibrationFailure::ScaleOutOfRange);
    trace.diagnostics.as_mut().unwrap().stage1_applied_at = Some(Duration::from_secs(6));
    assert!(stage1_transform(&trace).is_some());
    trace.diagnostics.as_mut().unwrap().stage1_applied_at = None;
    assert!(stage1_transform(&trace).is_none());
}

#[test]
fn truth_errors_are_percentage_points_and_mean_distances_in_mm() {
    let truth = SyntheticTruth {
        scale: 1.0,
        yaw_rad: 0.0,
        translation: [0.0; 3],
        delay_s: 0.0,
        hand_map_m: [1.0, 0.0, 0.0],
    };
    let mut first = record(vec![MethodOutcome {
        transform: Some(OverlapTransform {
            calibration: Calibration::new(0.0, Vec3::ZERO, 1.02),
            ..identity()
        }),
        failure: None,
    }]);
    first.synthetic_truth = Some(truth.clone());
    let mut second = record(vec![MethodOutcome {
        transform: Some(OverlapTransform {
            calibration: Calibration::new(0.0, Vec3::ZERO, 0.98),
            ..identity()
        }),
        failure: None,
    }]);
    second.synthetic_truth = Some(truth);
    let report = ComparisonReport {
        methods: vec![Method::Accel5],
        records: vec![first, second],
        cells: vec![],
        diagnostics_replayed: true,
    };
    let mut text = Vec::new();
    report.write_markdown(&mut text).unwrap();
    assert!(
        String::from_utf8(text)
            .unwrap()
            .contains("| accel-5 | 2 | 2.0000 | 0.0000 | 20.0000 | 28.2843 |")
    );
}

#[test]
fn truth_validation_and_markdown_names_do_not_accept_nonfinite_or_inject_rows() {
    let valid = SyntheticTruth {
        scale: 1.0,
        yaw_rad: 0.0,
        translation: [0.0; 3],
        delay_s: 0.01,
        hand_map_m: [0.0; 3],
    };
    assert!(valid.valid());
    assert_eq!(valid.transform().position_offset_ms, 10);
    for invalid in [
        SyntheticTruth {
            scale: 0.0,
            ..valid.clone()
        },
        SyntheticTruth {
            yaw_rad: f64::NAN,
            ..valid.clone()
        },
        SyntheticTruth {
            delay_s: f64::MAX,
            ..valid.clone()
        },
        SyntheticTruth {
            hand_map_m: [0.0, f64::INFINITY, 0.0],
            ..valid
        },
    ] {
        assert!(!invalid.valid());
    }
    assert_eq!(
        markdown("a|b\n[link](x)<tag>`\\*.json"),
        "a&#124;b�&#91;link&#93;(x)&lt;tag&gt;&#96;&#92;&#42;.json"
    );
    assert_eq!(median(&[9.0, 1.0, 3.0, 5.0]), Some(4.0));
    assert_eq!(mean([1.0, 3.0].into_iter()), Some(2.0));
}
