//! CA-15 acceptance tests use only published synthetic trajectories and temporary records.
use openut::calib_attempt::{self, AttemptEnd, AttemptEvent};
use openut::calib_compare::{Method, compare_directory, compare_directory_with_history_clears};
use openut::calib_flow::replay_attempt;
use openut_space::calib::{
    FigureEightConfig, ScaleEstimator, ScaleHistory, ScaleHistoryEntry, ScaleMethod,
    ScalePriorSource, fit_after_reference, scale_history_candidate,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

struct Folder(PathBuf);
impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-ca15-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn write(&self, name: &str, at: u64, completed: bool, after: bool, center: Option<f64>) {
        let mut value = fixture("scale-107-accel.json");
        value["started_at_unix_ms"] = at.into();
        value["end"] = if completed { "completed" } else { "incomplete" }.into();
        value["config"]["fit"]["scale_se_max"] = 0.2.into();
        if !after {
            value.as_object_mut().unwrap().remove("after");
        }
        if let Some(center) = center {
            value["config"]["fit"]["scale_prior_center"] = center.into();
        }
        std::fs::write(self.0.join(name), serde_json::to_vec(&value).unwrap()).unwrap();
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn fixture(name: &str) -> serde_json::Value {
    serde_json::from_slice(
        &std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/calib-synthetic")
                .join(name),
        )
        .unwrap(),
    )
    .unwrap()
}
fn close(left: f64, right: f64) {
    assert!((left - right).abs() < 1e-9, "{left} != {right}");
}
fn transform_close(
    left: openut_space::calib::OverlapTransform,
    right: openut_space::calib::OverlapTransform,
) {
    assert_eq!(left.axis_map, right.axis_map);
    assert_eq!(left.position_offset_ms, right.position_offset_ms);
    close(left.calibration.scale, right.calibration.scale);
    close(left.calibration.yaw_rad, right.calibration.yaw_rad);
    assert!((left.calibration.translation - right.calibration.translation).norm() < 1e-9);
}
const HISTORY: [Method; 3] = [Method::Hist2, Method::Hist3, Method::Hist5];

#[test]
fn chronological_history_matches_shared_rules_and_independent_replay_before_current_insert() {
    let folder = Folder::new();
    // File order reverses time order; equal timestamps use filename order.
    for (name, at, end) in [
        ("z.json", 1, true),
        ("y.json", 2, true),
        ("x.json", 3, true),
        ("w.json", 4, false),
        ("b.json", 5, true),
        ("a.json", 5, true),
    ] {
        folder.write(name, at, end, false, Some(1.11));
    }
    let report = compare_directory(&folder.0, &HISTORY, |_| {}).unwrap();
    assert_eq!(
        report
            .records
            .iter()
            .map(|r| r.file_name.as_str())
            .collect::<Vec<_>>(),
        ["z.json", "y.json", "x.json", "w.json", "a.json", "b.json"]
    );
    let mut history = ScaleHistory::default();
    let prior_config = FigureEightConfig {
        scale_method: ScaleMethod::Staged,
        scale_prior_sd: 0.05,
        ..FigureEightConfig::default()
    };
    for record in &report.records {
        let expected = history.legacy_prior(true, &prior_config);
        let h = record.history.as_ref().unwrap();
        assert_eq!(h.prior, expected);
        assert_eq!(h.recorded_center, Some(1.11));
        let trace = calib_attempt::read_with_refinement_defaults(&folder.0.join(&record.file_name))
            .unwrap()
            .0;
        let mut config = trace.config.clone();
        config.fit.scale_method = ScaleMethod::Staged;
        config.fit.scale_estimator = ScaleEstimator::Accel;
        config.fit.min_scale = 0.85;
        config.fit.max_scale = 1.15;
        config.fit.scale_prior_center = 1.0;
        config.fit.scale_prior_sd = 0.05;
        let canonical = replay_attempt(&trace, config.clone()).unwrap();
        let d = canonical
            .trace
            .diagnostics
            .as_ref()
            .unwrap()
            .fit
            .as_ref()
            .unwrap();
        close(h.scale.unwrap(), d.accel_scale.unwrap());
        close(h.se.unwrap(), d.scale_se_used.unwrap());
        if trace.end != AttemptEnd::Completed {
            assert_eq!(h.failure.as_deref(), Some("not_completed"));
            assert!(h.update.is_none());
            continue;
        }
        let (scale, se) = scale_history_candidate(&config.fit, d).unwrap();
        for (i, width) in [0.02, 0.03, 0.05].into_iter().enumerate() {
            config.fit.scale_prior_center = expected.center;
            config.fit.scale_prior_sd = if expected.source == ScalePriorSource::History {
                width
            } else {
                0.05
            };
            let direct = replay_attempt(&trace, config.clone()).unwrap();
            let fit = direct
                .trace
                .diagnostics
                .as_ref()
                .unwrap()
                .fit
                .as_ref()
                .unwrap()
                .fit
                .unwrap();
            let direct = openut_space::calib::OverlapTransform {
                axis_map: fit.axis_map,
                calibration: fit.calibration,
                position_offset_ms: fit.offset_ms,
            };
            transform_close(record.methods[i].transform.unwrap(), direct);
        }
        let update = history.add_legacy(ScaleHistoryEntry {
            completed_at: trace.started_at_unix_ms.to_string(),
            attempt: record.file_name.clone(),
            scale,
            se,
            deviation: 0,
        });
        assert_eq!(h.update, Some(update));
        assert!(update.added);
    }
    assert_eq!(
        report.records[4].history.as_ref().unwrap().prior.source,
        ScalePriorSource::History
    );
    assert_eq!(report.records[4].history.as_ref().unwrap().prior.count, 3);
}

#[test]
fn all_history_methods_share_inputs_even_when_selected_alone_and_without_after() {
    let folder = Folder::new();
    for i in 0..4 {
        folder.write(&format!("{i}.json"), i, true, true, None);
    }
    let both = compare_directory(&folder.0, &HISTORY, |_| {}).unwrap();
    for method in HISTORY {
        let one = compare_directory(&folder.0, &[method], |_| {}).unwrap();
        for (left, right) in one.records.iter().zip(&both.records) {
            assert_eq!(
                left.history.as_ref().unwrap().prior,
                right.history.as_ref().unwrap().prior
            );
            assert_eq!(
                left.history.as_ref().unwrap().update,
                right.history.as_ref().unwrap().update
            );
        }
    }
    for i in 0..4 {
        folder.write(&format!("{i}.json"), i, true, false, None);
    }
    let removed = compare_directory(&folder.0, &HISTORY, |_| {}).unwrap();
    for (before, after) in both.records.iter().zip(&removed.records) {
        assert_eq!(
            before.history.as_ref().unwrap().prior,
            after.history.as_ref().unwrap().prior
        );
        assert_eq!(
            before.history.as_ref().unwrap().update,
            after.history.as_ref().unwrap().update
        );
        assert!(after.exclusion.is_some());
        assert!(after.interval.is_none());
        for (a, b) in before.methods.iter().zip(&after.methods) {
            transform_close(a.transform.unwrap(), b.transform.unwrap());
        }
    }
    assert_eq!(
        removed.records[3].history.as_ref().unwrap().prior.source,
        ScalePriorSource::History
    );
}

#[test]
fn clear_points_take_effect_before_record_and_unknown_names_are_rejected() {
    let folder = Folder::new();
    for i in 0..6 {
        folder.write(&format!("{i}.json"), i, true, false, None);
    }
    let report = compare_directory_with_history_clears(
        &folder.0,
        &HISTORY,
        &[PathBuf::from("3.json"), folder.0.join("5.json")],
        |_| {},
    )
    .unwrap();
    for i in [3, 5] {
        let h = report.records[i].history.as_ref().unwrap();
        assert!(h.cleared_before);
        assert_eq!(h.prior.count, 0);
        close(h.prior.center, 1.0);
    }
    assert_eq!(report.records[4].history.as_ref().unwrap().prior.count, 1);
    assert_eq!(
        compare_directory_with_history_clears(
            &folder.0,
            &HISTORY,
            &[PathBuf::from("missing.json")],
            |_| {}
        )
        .unwrap_err()
        .kind(),
        std::io::ErrorKind::InvalidInput
    );
}

#[test]
fn reference_columns_match_direct_eight_parameter_fit_on_the_fixed_interval() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/calib-synthetic");
    let report = compare_directory(&directory, &HISTORY, |_| {}).unwrap();
    for record in &report.records {
        let raw = fixture(&record.file_name);
        let truth = &raw["synthetic_truth"];
        let vector = |name: &str| {
            let v = &truth[name];
            openut_space::Vec3::new(
                v[0].as_f64().unwrap(),
                v[1].as_f64().unwrap(),
                v[2].as_f64().unwrap(),
            )
        };
        let anchor = openut_space::calib::OverlapTransform {
            axis_map: openut_space::AxisMap::IDENTITY,
            calibration: openut_space::Calibration {
                scale: truth["scale"].as_f64().unwrap(),
                yaw_rad: truth["yaw_rad"].as_f64().unwrap(),
                translation: vector("translation"),
            },
            position_offset_ms: (truth["delay_s"].as_f64().unwrap() * 1000.0).round() as i32,
        };
        let trace =
            calib_attempt::read_with_refinement_defaults(&directory.join(&record.file_name))
                .unwrap()
                .0;
        let after = trace.after.unwrap();
        let mut tracker = vec![];
        let mut controller = vec![];
        for e in after.events {
            match e {
                AttemptEvent::Tracker { device, sample } if device == after.tracker => {
                    tracker.push(sample)
                }
                AttemptEvent::Controller { device, sample } if device == after.controller => {
                    controller.push(sample)
                }
                _ => {}
            }
        }
        let direct = fit_after_reference(
            &tracker,
            &controller,
            anchor,
            record.interval.as_ref().unwrap(),
        )
        .unwrap();
        let reference = record.after_reference.as_ref().unwrap().as_ref().unwrap();
        close(reference.scale, direct.scale);
        close(reference.relative_hac_se, direct.relative_hac_se);
        assert_eq!(reference.duration, direct.duration);
        assert_eq!(reference.sample_count, direct.sample_count);
        assert!(
            (reference.scale / anchor.calibration.scale - 1.0).abs() < 0.005,
            "{}",
            record.file_name
        );
    }
}

#[test]
fn report_is_byte_stable_and_distinguishes_absent_recorded_center_from_one() {
    let folder = Folder::new();
    folder.write("old.json", 1, true, false, None);
    folder.write("new.json", 2, true, false, Some(1.0));
    let mut outputs = vec![];
    for _ in 0..2 {
        let report = compare_directory(&folder.0, &HISTORY, |_| {}).unwrap();
        assert_eq!(
            report.records[0].history.as_ref().unwrap().recorded_center,
            None
        );
        assert_eq!(
            report.records[1].history.as_ref().unwrap().recorded_center,
            Some(1.0)
        );
        let mut out = vec![];
        report.write_markdown(&mut out).unwrap();
        outputs.push(out);
    }
    assert_eq!(outputs[0], outputs[1]);
    let out = String::from_utf8(outputs.pop().unwrap()).unwrap();
    for column in [
        "履歴 ŝ",
        "履歴 se",
        "履歴への追加",
        "z",
        "外れた向き",
        "hist-3 中心",
        "記録のscale_prior_center",
        "完了後の倍率（参考）",
        "HAC標準誤差/倍率",
        "完了後の秒",
        "参考値なしの理由",
    ] {
        assert!(out.contains(column), "{column}");
    }
    assert!(out.contains("afterがありません"));
}
