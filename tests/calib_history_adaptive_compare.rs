//! CA-17 keeps adaptive and frozen historical rules on the same synthetic records.
use openut::calib_attempt::{self, AttemptEnd};
use openut::calib_compare::{Method, compare_directory, compare_directory_with_history_clears};
use openut::calib_flow::{AttemptDiagnostics, replay_attempt};
use openut_space::calib::{
    FigureEightConfig, FigureEightDiagnostics, OverlapTransform, ScaleEstimator, ScaleHistory,
    ScaleHistoryEntry, ScaleHistoryMapCheck, ScaleHistoryMapReason, ScaleMethod, ScalePriorSource,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

struct Folder(PathBuf);
impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-ca17-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, at: u64, completed: bool, marker: Option<Marker>) {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/calib-synthetic/scale-107-accel.json");
        let mut raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(fixture).unwrap()).unwrap();
        raw["started_at_unix_ms"] = at.into();
        raw["end"] = if completed { "completed" } else { "incomplete" }.into();
        raw["config"]["fit"]["scale_se_max"] = 0.2.into();
        raw.as_object_mut().unwrap().remove("after");
        let path = self.0.join(name);
        std::fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();
        if let Some(marker) = marker {
            let mut trace = calib_attempt::read_with_refinement_defaults(&path)
                .unwrap()
                .0;
            trace.diagnostics = Some(AttemptDiagnostics {
                fit: Some(FigureEightDiagnostics {
                    scale_prior_source: marker.source,
                    scale_history_map_check: marker.check,
                    ..Default::default()
                }),
                ..Default::default()
            });
            // Use the product serializer rather than duplicating its diagnostic schema.
            let encoded = Folder::new();
            calib_attempt::write(&encoded.0, &trace).unwrap();
            let saved = std::fs::read_dir(&encoded.0)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            std::fs::copy(saved, path).unwrap();
        }
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Copy)]
struct Marker {
    source: Option<ScalePriorSource>,
    check: Option<ScaleHistoryMapCheck>,
}

fn transform_close(left: OverlapTransform, right: OverlapTransform) {
    assert_eq!(left.axis_map, right.axis_map);
    assert_eq!(left.position_offset_ms, right.position_offset_ms);
    assert!((left.calibration.scale - right.calibration.scale).abs() < 1e-9);
    assert!((left.calibration.yaw_rad - right.calibration.yaw_rad).abs() < 1e-9);
    assert!((left.calibration.translation - right.calibration.translation).norm() < 1e-9);
}

#[test]
fn adaptive_sequence_uses_shared_rules_and_recorded_map_changes_without_clearing_legacy() {
    let folder = Folder::new();
    let source_only = Marker {
        source: Some(ScalePriorSource::MapChanged),
        check: None,
    };
    let changed = Marker {
        source: Some(ScalePriorSource::TooFew),
        check: Some(ScaleHistoryMapCheck {
            changed: true,
            reason: Some(ScaleHistoryMapReason::Distance),
            hand_distance_m: Some(0.150),
        }),
    };
    let unchanged = Marker {
        source: None,
        check: Some(ScaleHistoryMapCheck {
            changed: false,
            reason: None,
            hand_distance_m: Some(0.050),
        }),
    };
    for (i, completed, marker) in [
        (0, true, None),
        (1, true, None),
        (2, true, None),
        (3, true, None),
        (4, true, Some(source_only)),
        (5, true, Some(changed)),
        (6, true, Some(unchanged)),
        (7, false, Some(source_only)),
        (8, true, None),
    ] {
        folder.write(&format!("{}.json", 9 - i), i, completed, marker);
    }
    let methods = [Method::Hist, Method::Hist3, Method::Accel5];
    let report = compare_directory(&folder.0, &methods, |_| {}).unwrap();
    let mut adaptive = ScaleHistory::default();
    let mut legacy = ScaleHistory::default();
    let prior_config = FigureEightConfig {
        scale_method: ScaleMethod::Staged,
        scale_prior_sd: 0.05,
        ..Default::default()
    };
    for (i, record) in report.records.iter().enumerate() {
        let h = record.history.as_ref().unwrap();
        let a = &h.adaptive;
        let map_changed = [4, 5, 7].contains(&i);
        assert_eq!(a.map_changed, map_changed);
        if map_changed {
            adaptive.clear_for_map_change(i.to_string());
        }
        assert_eq!(a.prior, adaptive.prior(true, &prior_config));
        assert_eq!(h.prior, legacy.legacy_prior(true, &prior_config));
        if i == 3 {
            assert_eq!(a.prior.source, ScalePriorSource::History);
        }
        if map_changed {
            assert_eq!(a.prior.count, 0);
            assert_eq!(a.prior.center, 1.0);
            assert_eq!(a.prior.sd, 0.05);
            assert_eq!(h.prior.source, ScalePriorSource::History);
            assert!(h.prior.count >= 3);
        }
        if !record.completed {
            assert!(a.update.is_none());
            assert_eq!(a.failure.as_deref(), Some("not_completed"));
            continue;
        }
        let trace = calib_attempt::read_with_refinement_defaults(&folder.0.join(&record.file_name))
            .unwrap()
            .0;
        assert_eq!(trace.end, AttemptEnd::Completed);
        let mut config = trace.config.clone();
        config.fit.scale_method = ScaleMethod::Staged;
        config.fit.scale_estimator = ScaleEstimator::Accel;
        config.fit.scale_prior_center = a.prior.center;
        config.fit.scale_prior_sd = a.prior.sd;
        config.fit.min_scale = 0.85;
        config.fit.max_scale = 1.15;
        let direct = replay_attempt(&trace, config).unwrap();
        let fit = direct.trace.diagnostics.unwrap().fit.unwrap().fit.unwrap();
        transform_close(
            record.methods[0].transform.unwrap(),
            OverlapTransform {
                axis_map: fit.axis_map,
                calibration: fit.calibration,
                position_offset_ms: fit.offset_ms,
            },
        );
        if a.prior.source != ScalePriorSource::History {
            transform_close(
                record.methods[0].transform.unwrap(),
                record.methods[2].transform.unwrap(),
            );
        }
        let entry = ScaleHistoryEntry {
            completed_at: trace.started_at_unix_ms.to_string(),
            attempt: record.file_name.clone(),
            scale: h.scale.unwrap(),
            se: h.se.unwrap(),
            deviation: 0,
        };
        let mut expected = adaptive.add(entry.clone());
        expected.cleared_map_change = map_changed;
        assert_eq!(a.update, Some(expected));
        assert_eq!(h.update, Some(legacy.add_legacy(entry)));
    }
    let mut text = Vec::new();
    report.write_markdown(&mut text).unwrap();
    let text = String::from_utf8(text).unwrap();
    for column in [
        "hist 中心",
        "hist 幅",
        "hist z",
        "hist 外れたか",
        "hist-3 中心",
        "地図変更の理由",
        "手の位置の距離(m)",
    ] {
        assert!(text.contains(column));
    }
    assert_eq!(
        report.records[5]
            .history
            .as_ref()
            .unwrap()
            .adaptive
            .map_check,
        changed.check
    );
    assert!(text.contains("| true | distance | 0.1500 |"));
}

#[test]
fn explicit_clear_applies_before_both_histories_and_repeated_runs_are_byte_exact() {
    let folder = Folder::new();
    for i in 0..5 {
        folder.write(&format!("{i}.json"), i, true, None);
    }
    let methods = [Method::Hist3, Method::Hist];
    let mut outputs = Vec::new();
    for _ in 0..2 {
        let report = compare_directory_with_history_clears(
            &folder.0,
            &methods,
            &[PathBuf::from("3.json")],
            |_| {},
        )
        .unwrap();
        let h = report.records[3].history.as_ref().unwrap();
        assert!(h.cleared_before);
        assert_eq!(h.prior.count, 0);
        assert_eq!(h.adaptive.prior.count, 0);
        assert_eq!(h.adaptive.prior.center, 1.0);
        assert_eq!(h.adaptive.prior.sd, 0.05);
        assert_eq!(report.records[4].history.as_ref().unwrap().prior.count, 1);
        assert_eq!(
            report.records[4]
                .history
                .as_ref()
                .unwrap()
                .adaptive
                .prior
                .count,
            1
        );
        let mut out = Vec::new();
        report.write_markdown(&mut out).unwrap();
        outputs.push(out);
    }
    assert_eq!(outputs[0], outputs[1]);
}
