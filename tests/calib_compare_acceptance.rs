use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

const METHODS: [&str; 11] = [
    "saved",
    "joint-3",
    "static-3",
    "static-5",
    "static-10",
    "static-none",
    "accel-3",
    "accel-5",
    "accel-10",
    "accel-none",
    "scale1",
];

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let directory = std::env::temp_dir().join(format!(
            "openut-calib-compare-acceptance-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&directory).unwrap();
        Self(directory)
    }

    fn run(&self, folder: &Path, arguments: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_openut"))
            .arg("calib-compare")
            .arg(folder)
            .args(arguments)
            .current_dir(&self.0)
            .env("APPDATA", self.0.join("app-data"))
            .env("LOCALAPPDATA", self.0.join("local-data"))
            .output()
            .unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/calib-synthetic")
        .join(name)
}

fn contents(directory: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn collect(root: &Path, directory: &Path, found: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect(root, &path, found);
            } else {
                found.insert(
                    path.strip_prefix(root).unwrap().to_path_buf(),
                    std::fs::read(path).unwrap(),
                );
            }
        }
    }
    let mut found = BTreeMap::new();
    collect(directory, directory, &mut found);
    found
}

fn report(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    String::from_utf8(output.stdout).unwrap()
}

fn method_rows(report: &str) -> Vec<&str> {
    report
        .lines()
        .filter_map(|line| line.strip_prefix('|'))
        .filter_map(|line| line.split('|').next())
        .map(|cell| cell.trim().trim_matches('`'))
        .filter(|cell| METHODS.contains(cell))
        .collect()
}

#[test]
fn default_report_is_repeatable_and_leaves_all_inputs_and_calibration_files_unchanged() {
    let scratch = Scratch::new();
    let input = scratch.0.join("private-parent-sentinel");
    std::fs::create_dir(&input).unwrap();
    // Deliberately create files in reverse order; only their leaf names may be printed.
    std::fs::copy(fixture("scale-107-accel.json"), input.join("b-accel.json")).unwrap();
    std::fs::copy(
        fixture("scale-100-static.json"),
        input.join("a-static.json"),
    )
    .unwrap();
    std::fs::write(input.join("c-invalid.json"), b"{not json").unwrap();
    let mut cancelled: serde_json::Value =
        serde_json::from_slice(&std::fs::read(fixture("scale-100-static.json")).unwrap()).unwrap();
    cancelled["end"] = serde_json::json!("cancelled");
    std::fs::write(
        input.join("d-cancelled.json"),
        serde_json::to_vec(&cancelled).unwrap(),
    )
    .unwrap();
    std::fs::write(input.join("ignored.txt"), b"not a recording").unwrap();
    for parent in [
        &scratch.0,
        &scratch.0.join("app-data/OpenUT"),
        &scratch.0.join("local-data/OpenUT"),
    ] {
        std::fs::create_dir_all(parent).unwrap();
        std::fs::write(
            parent.join("calibration.json"),
            b"{\"compare_read_only\":true}\n",
        )
        .unwrap();
    }
    let before = contents(&scratch.0);
    let first = report(scratch.run(&input, &[]));
    let second = report(scratch.run(&input, &[]));
    assert_eq!(first.as_bytes(), second.as_bytes());
    assert_eq!(contents(&scratch.0), before);
    for name in METHODS {
        assert!(
            method_rows(&first).contains(&name),
            "missing method {name}: {first}"
        );
    }
    let rows = summary_rows(&first);
    assert_eq!(rows.len(), 11);
    let mut actual_methods: Vec<_> = rows.iter().map(|row| row[0]).collect();
    let mut expected_methods = METHODS;
    actual_methods.sort_unstable();
    expected_methods.sort_unstable();
    assert_eq!(actual_methods, expected_methods);
    assert!(rows.iter().all(|row| row[5] == "0"));
    assert!(first.contains("## 真の値との差（合成）"));
    assert!(first.contains("off_pivot_rms_m"));
    assert!(first.contains("scale_se_used"));
    assert!(first.find("a-static.json").unwrap() < first.find("b-accel.json").unwrap());
    assert!(first.contains("c-invalid.json"));
    assert!(first.contains("d-cancelled.json"));
    assert!(!first.contains("ignored.txt"));
    assert!(!first.contains("private-parent-sentinel"));
    assert!(!first.contains(scratch.0.to_str().unwrap()));
    assert!(!first.contains("1796860800000"));
    assert!(!first.contains("started_at_unix_ms"));
}

fn summary_rows(report: &str) -> Vec<Vec<&str>> {
    report
        .split("## 方式の平均")
        .nth(1)
        .unwrap()
        .split("## 真の値との差")
        .next()
        .unwrap()
        .lines()
        .filter(|line| line.starts_with('|'))
        .map(|line| {
            line.trim_matches('|')
                .split('|')
                .map(str::trim)
                .collect::<Vec<_>>()
        })
        .filter(|cells| METHODS.contains(&cells[0]))
        .collect()
}

#[test]
fn common_counts_exclude_replay_failures_but_missing_saved_and_synthetic_crosses_are_explicit() {
    let scratch = Scratch::new();
    let input = scratch.0.join("records");
    std::fs::create_dir(&input).unwrap();
    std::fs::copy(
        fixture("scale-100-static.json"),
        input.join("a-complete.json"),
    )
    .unwrap();
    let mut incomplete: serde_json::Value =
        serde_json::from_slice(&std::fs::read(fixture("scale-100-static.json")).unwrap()).unwrap();
    incomplete["events"] = serde_json::json!([]);
    std::fs::write(
        input.join("b-no-motion.json"),
        serde_json::to_vec(&incomplete).unwrap(),
    )
    .unwrap();
    let output = report(scratch.run(&input, &["--methods", "saved,accel-5"]));
    assert!(output.contains("Incomplete"), "{output}");
    let rows = summary_rows(&output);
    assert_eq!(rows.len(), 2, "{output}");
    for row in &rows {
        assert_eq!(
            row[1], "1",
            "a missing saved fit must not narrow the cohort"
        );
        assert_eq!(row[5], "0", "synthetic recordings cannot form cross trials");
    }
    assert_eq!(rows[0][0], "saved");
    assert_eq!(rows[0][2], "0");
    assert_eq!(rows[0][9], "0");
    assert_eq!(rows[1][0], "accel-5");
    assert_eq!(rows[1][2], "1");
    assert_eq!(rows[1][9], "1");
}

#[test]
fn a_completed_source_without_after_still_evaluates_another_records_interval() {
    use openut::calib_attempt::{self, AttemptEnd};
    use openut::calib_compare::{Method, compare_directory};
    use openut::calib_flow::replay_attempt;

    let scratch = Scratch::new();
    let (trace, _) =
        calib_attempt::read_with_refinement_defaults(&fixture("scale-100-static.json")).unwrap();
    let mut completed = replay_attempt(&trace, trace.config.clone()).unwrap().trace;
    assert_eq!(completed.end, AttemptEnd::Completed);
    let saved_target = Scratch::new();
    calib_attempt::write(&saved_target.0, &completed).unwrap();
    let written = std::fs::read_dir(&saved_target.0)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::copy(written, scratch.0.join("b-target.json")).unwrap();
    completed.after = None;
    let saved_source = Scratch::new();
    calib_attempt::write(&saved_source.0, &completed).unwrap();
    let written = std::fs::read_dir(&saved_source.0)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::copy(written, scratch.0.join("a-source.json")).unwrap();
    let compared = compare_directory(&scratch.0, &[Method::Saved], |_| {}).unwrap();
    assert_eq!(compared.common_cohort(), vec![0, 1]);
    assert!(compared.records[0].interval.is_none());
    assert!(compared.records[1].interval.is_some());
    let source_to_target = compared
        .cells
        .iter()
        .find(|cell| cell.source == 0 && cell.target == 1)
        .expect("after-less completed sources still provide a transform");
    assert!(source_to_target.statistics[0].is_some());
    assert!(source_to_target.failure.is_none());
    assert!(
        compared.cells.iter().all(|cell| cell.target == 1),
        "a recording without after cannot be an evaluation target"
    );
}

#[test]
fn every_replay_method_matches_an_independent_replay_on_the_same_fixed_samples() {
    use openut::calib_attempt::{self, AttemptEvent};
    use openut::calib_compare::{Method, compare_directory};
    use openut::calib_flow::replay_attempt;
    use openut_space::calib::{
        OverlapTransform, ScaleEstimator, ScaleMethod, evaluate_overlap_on_times,
        select_overlap_interval,
    };
    use openut_space::{AxisMap, Calibration, Vec3};

    let directory = fixture("scale-100-static.json")
        .parent()
        .unwrap()
        .to_path_buf();
    let compared = compare_directory(&directory, &Method::ALL, |_| {}).unwrap();
    assert_eq!(compared.records.len(), 2);
    let mut checked = 0;
    for (record_index, record) in compared.records.iter().enumerate() {
        let path = directory.join(&record.file_name);
        let (trace, _) = calib_attempt::read_with_refinement_defaults(&path).unwrap();
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let truth = &raw["synthetic_truth"];
        let vector = |name: &str| {
            let value = &truth[name];
            Vec3::new(
                value[0].as_f64().unwrap(),
                value[1].as_f64().unwrap(),
                value[2].as_f64().unwrap(),
            )
        };
        let anchor = OverlapTransform {
            axis_map: AxisMap::IDENTITY,
            calibration: Calibration {
                scale: truth["scale"].as_f64().unwrap(),
                yaw_rad: truth["yaw_rad"].as_f64().unwrap(),
                translation: vector("translation"),
            },
            position_offset_ms: (truth["delay_s"].as_f64().unwrap() * 1000.0).round() as i32,
        };
        let after = trace.after.as_ref().unwrap();
        let mut tracker = Vec::new();
        let mut controller = Vec::new();
        for event in &after.events {
            match *event {
                AttemptEvent::Tracker { device, sample } if device == after.tracker => {
                    tracker.push(sample);
                }
                AttemptEvent::Controller { device, sample } if device == after.controller => {
                    controller.push(sample);
                }
                _ => {}
            }
        }
        let interval = select_overlap_interval(&tracker, &controller, anchor).unwrap();
        let selected = record.interval.as_ref().unwrap();
        assert_eq!(selected.start, interval.start);
        assert_eq!(selected.end, interval.end);
        assert_eq!(selected.controller_times, interval.controller_times);
        let cell = compared
            .cells
            .iter()
            .find(|cell| cell.source == record_index && cell.target == record_index)
            .unwrap();
        assert!(cell.failure.is_none());
        assert!(
            cell.controller_times
                .iter()
                .all(|at| interval.controller_times.contains(at))
        );

        for (method_index, method) in compared.methods.iter().enumerate() {
            if *method == Method::Saved {
                assert!(record.methods[method_index].transform.is_none());
                continue;
            }
            // Specify the published recipes here rather than calling Method::configure.
            let mut config = trace.config.clone();
            config.fit.scale_method = ScaleMethod::Staged;
            config.fit.min_scale = 0.85;
            config.fit.max_scale = 1.15;
            match method {
                Method::Joint3 => {
                    config.fit.scale_method = ScaleMethod::Joint;
                    config.fit.scale_estimator = ScaleEstimator::Static;
                    config.fit.scale_prior_sd = 0.03;
                    config.fit.min_scale = 0.9;
                    config.fit.max_scale = 1.1;
                }
                Method::Scale1 => {}
                Method::Static3 | Method::Static5 | Method::Static10 | Method::StaticNone => {
                    config.fit.scale_estimator = ScaleEstimator::Static;
                    config.fit.scale_prior_sd = match method {
                        Method::Static3 => 0.03,
                        Method::Static5 => 0.05,
                        Method::Static10 => 0.10,
                        _ => 1000.0,
                    };
                }
                Method::Accel3 | Method::Accel5 | Method::Accel10 | Method::AccelNone => {
                    config.fit.scale_estimator = ScaleEstimator::Accel;
                    config.fit.scale_prior_sd = match method {
                        Method::Accel3 => 0.03,
                        Method::Accel5 => 0.05,
                        Method::Accel10 => 0.10,
                        _ => 1000.0,
                    };
                }
                Method::Hist2 | Method::Hist3 | Method::Hist5 => {
                    config.fit.scale_estimator = ScaleEstimator::Accel;
                    let prior = record.history.as_ref().unwrap().prior;
                    config.fit.scale_prior_center = prior.center;
                    config.fit.scale_prior_sd =
                        if prior.source == openut_space::calib::ScalePriorSource::History {
                            method.history_sd().unwrap()
                        } else {
                            0.05
                        };
                }
                Method::Hist => {
                    config.fit.scale_estimator = ScaleEstimator::Accel;
                    let prior = record.history.as_ref().unwrap().adaptive.prior;
                    config.fit.scale_prior_center = prior.center;
                    config.fit.scale_prior_sd = prior.sd;
                }
                Method::Saved => unreachable!(),
            }
            let replayed = replay_attempt(&trace, config).unwrap();
            let diagnostics = replayed.trace.diagnostics.as_ref().unwrap();
            let fit_diagnostics = diagnostics.fit.as_ref().unwrap();
            let fitted = if *method == Method::Scale1 {
                fit_diagnostics.stage1.as_ref().unwrap().fit
            } else {
                fit_diagnostics.fit.unwrap()
            };
            let expected = OverlapTransform {
                axis_map: fitted.axis_map,
                calibration: fitted.calibration,
                position_offset_ms: fitted.offset_ms,
            };
            let actual = record.methods[method_index].transform.unwrap();
            assert_eq!(actual.axis_map, expected.axis_map);
            assert_eq!(actual.position_offset_ms, expected.position_offset_ms);
            assert!((actual.calibration.scale - expected.calibration.scale).abs() < 1e-9);
            assert!((actual.calibration.yaw_rad - expected.calibration.yaw_rad).abs() < 1e-9);
            assert!(
                (actual.calibration.translation - expected.calibration.translation).norm() < 1e-9
            );
            let expected_statistics =
                evaluate_overlap_on_times(&tracker, &controller, expected, &cell.controller_times)
                    .unwrap();
            let actual_statistics = cell.statistics[method_index].as_ref().unwrap();
            assert_eq!(actual_statistics.sample_count, cell.controller_times.len());
            assert_eq!(
                actual_statistics.sample_count,
                expected_statistics.sample_count
            );
            assert!((actual_statistics.rms_m - expected_statistics.rms_m).abs() < 1e-9);
            assert!((actual_statistics.median_m - expected_statistics.median_m).abs() < 1e-9);
            assert!((actual_statistics.grip_m - expected_statistics.grip_m).norm() < 1e-9);
            checked += 1;
        }
    }
    // The original 26 cases plus hist on both published synthetic records.
    assert_eq!(checked, 28);
    assert!(compared.cells.iter().all(|cell| cell.source == cell.target));
}

#[test]
fn selected_method_order_is_preserved_and_method_defining_overrides_are_rejected() {
    let scratch = Scratch::new();
    let input = scratch.0.join("records");
    std::fs::create_dir(&input).unwrap();
    std::fs::copy(fixture("scale-107-accel.json"), input.join("attempt.json")).unwrap();
    let selected = report(scratch.run(&input, &["--methods", "accel-5,joint-3"]));
    let rows = method_rows(&selected);
    assert!(rows.len() >= 2, "{selected}");
    assert_eq!(&rows[..2], &["accel-5", "joint-3"]);
    assert!(
        rows.iter()
            .all(|name| ["accel-5", "joint-3"].contains(name))
    );
    for arguments in [
        ["--scale-method", "joint"],
        ["--scale-estimator", "accel"],
        ["--scale-prior-sd", "0.03"],
        ["--min-scale", "0.9"],
        ["--max-scale", "1.1"],
        ["--methods", "unknown-method"],
    ] {
        let output = scratch.run(&input, &arguments);
        assert!(!output.status.success(), "accepted {arguments:?}");
        assert!(!output.stderr.is_empty(), "no reason for {arguments:?}");
    }
}
