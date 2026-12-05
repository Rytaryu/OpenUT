use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

const HEADER: &str = "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-bundle-private-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.0.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, contents).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn command(input: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_openut"));
    command.args(["bundle", "losses"]).arg(input);
    if !args.contains(&"--date") {
        command.args(["--date", "2026-12-03"]);
    }
    command.args(args).output().unwrap()
}

fn json_output(input: &Path, args: &[&str]) -> (Value, String) {
    let mut json_args = vec!["--format", "json"];
    json_args.extend_from_slice(args);
    let output = command(input, &json_args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let text = String::from_utf8(output.stdout).unwrap();
    (serde_json::from_str(&text).unwrap(), text)
}

fn csv(rows: &[(&str, u32)]) -> String {
    let rows = rows
        .iter()
        .map(|(time, status)| format!("{time},{status},123456,2000,3000,100"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("{HEADER}\n{rows}\n")
}

#[test]
fn rotated_files_produce_a_private_read_only_json_report_and_text() {
    let scratch = Scratch::new();
    let before = csv(&[("12-03 01:00:48.674", 200)]);
    let after = csv(&[("12-03 01:00:49.734", 301), ("12-03 01:00:49.773", 200)]);
    let first = scratch.write("private-folder/debug_a.csv", &before);
    let second = scratch.write("private-folder/debug_b.csv", &after);
    let directory = first.parent().unwrap();
    let (report, text) = json_output(directory, &[]);
    assert_eq!(report["schema"], 1);
    assert_eq!(report["input"]["files"], 2);
    assert_eq!(report["input"]["rows"], 3);
    assert_eq!(report["input"]["date"], "2026-12-03");
    assert_eq!(report["losses"].as_array().unwrap().len(), 1);
    let loss = &report["losses"][0];
    assert_eq!(loss["kind"], "frame_gap");
    assert_eq!(loss["frames"], 1);
    assert!((loss["duration_s"].as_f64().unwrap() - 0.039).abs() < 1e-9);
    assert!((loss["reason"]["gap_s"].as_f64().unwrap() - 1.06).abs() < 1e-9);
    assert_eq!(loss["reason"]["rotation"], true);
    assert!(loss["checks"]["crash"].is_null());
    assert!(!loss["unchecked"]["crash"].as_str().unwrap().is_empty());
    for private in [
        "private-folder",
        "debug_a.csv",
        "debug_b.csv",
        "123.456",
        "123456",
    ] {
        assert!(!text.contains(private), "leaked {private}");
    }
    assert_eq!(fs::read_to_string(&first).unwrap(), before);
    assert_eq!(fs::read_to_string(&second).unwrap(), after);
    assert_eq!(fs::read_dir(directory).unwrap().count(), 2);

    let output = command(directory, &[]);
    assert!(output.status.success());
    let output = String::from_utf8(output.stdout).unwrap();
    assert!(output.contains("記録の途切れ"));
    assert!(output.contains("gap_s 1.060"));
    assert!(!output.contains("private-folder"));

    let (shifted, _) = json_output(
        directory,
        &["--clock-offset-s", "1.25", "--utc-offset", "+09:00"],
    );
    assert_eq!(shifted["losses"][0]["start"], "2026-12-03 01:00:50.984");
    assert_eq!(shifted["losses"][0]["kind"], loss["kind"]);
    assert_eq!(shifted["losses"][0]["duration_s"], loss["duration_s"]);
}

#[test]
fn a_file_operand_excludes_its_neighbors_and_preserves_startup_and_unfinished_loss() {
    let scratch = Scratch::new();
    let target = scratch.write(
        "debug.csv",
        &csv(&[("0", 300), ("0.1", 200), ("0.2", 301), ("0.3", 301)]),
    );
    scratch.write("debug_neighbor.csv", "private invalid neighboring input");
    let (report, _) = json_output(&target, &[]);
    assert_eq!(report["input"]["files"], 1);
    assert_eq!(report["input"]["time_base"], "relative");
    assert_eq!(report["startup"][0]["unfinished"], false);
    assert_eq!(report["startup"][0]["duration_s"], 0.1);
    assert_eq!(report["totals"]["losses"], 1);
    assert_eq!(report["losses"][0]["unfinished"], true);
    assert_eq!(report["losses"][0]["duration_s"], 0.1);
}

#[test]
fn folder_boundaries_remain_separate_boots_and_relative_multiple_files_need_one_boot() {
    let scratch = Scratch::new();
    scratch.write(
        "hdlog/tracking_log_backup/debug.csv",
        &csv(&[("12-03 01:00:00.000", 200), ("12-03 01:00:01.000", 301)]),
    );
    scratch.write(
        "hdlog/tracking_log/debug.csv",
        &csv(&[("12-03 01:00:36.000", 300), ("12-03 01:00:37.000", 200)]),
    );
    let (report, _) = json_output(&scratch.0.join("hdlog"), &[]);
    assert_eq!(report["input"]["folders"], 2);
    assert_eq!(report["input"]["sessions"], 2);
    assert_eq!(report["losses"][0]["unfinished"], true);
    assert_eq!(report["startup"][0]["unfinished"], false);

    scratch.write("relative/debug_a.csv", &csv(&[("0", 200), ("0.1", 200)]));
    scratch.write("relative/debug_b.csv", &csv(&[("0.2", 200), ("0.3", 200)]));
    let failed = command(&scratch.0.join("relative"), &["--format", "json"]);
    assert!(!failed.status.success());
    assert!(failed.stdout.is_empty());
    let (report, _) = json_output(&scratch.0.join("relative"), &["--one-boot"]);
    assert_eq!(report["input"]["sessions"], 1);
    assert_eq!(report["input"]["rows"], 4);
}

#[test]
fn settings_replace_columns_units_and_thresholds_before_reading() {
    let scratch = Scratch::new();
    let input = scratch.write("debug.csv", "t,state,x,y,z,n\n10,200,123.456,2,3,100\n10.31,301,123.456,2,3,20\n10.35,200,123.456,2,3,100\n");
    let columns = scratch.write("columns.toml", "[columns]\ntime='t'\nstatus='state'\ninlier='n'\n[columns.imu_pos]\nnames=['x','y','z']\nunit='m'\n");
    let config = scratch.write(
        "loss.toml",
        "[loss]\nframe_gap_s=0.5\n[loss.window]\nmin_rows=1\n[loss.dark]\ngain_max=100\n",
    );
    let (report, text) = json_output(
        &input,
        &[
            "--columns",
            columns.to_str().unwrap(),
            "--config",
            config.to_str().unwrap(),
        ],
    );
    assert_eq!(report["config"]["frame_gap_s"], 0.5);
    assert_eq!(report["config"]["dark.gain_max"], 100.0);
    assert_eq!(report["config"]["window.min_rows"], 1);
    assert_ne!(report["losses"][0]["kind"], "frame_gap");
    assert!(!text.contains("123.456"));
    let (default, _) = json_output(&input, &["--columns", columns.to_str().unwrap()]);
    assert_eq!(default["losses"][0]["kind"], "frame_gap");
}

fn moving_csv(moving_other: Option<bool>) -> String {
    let mut rows = Vec::new();
    for frame in 0..=60 {
        let t = frame as f64 * 0.05;
        let x = match moving_other {
            None => 0.8 * t * t,
            Some(true) => 0.5 * t,
            Some(false) => 0.0,
        };
        rows.push(format!(
            "{t:.2},200,{:.6},2000,3000,100",
            123456.0 + x * 1000.0
        ));
    }
    if moving_other.is_none() {
        rows.push("3.05,301,130656,2000,3000,100".to_owned());
        rows.push("3.10,200,130656,2000,3000,100".to_owned());
    }
    format!("{HEADER}\n{}\n", rows.join("\n"))
}

#[test]
fn with_uses_bounded_replay_queries_and_moving_other_trackers_exclude_runaway() {
    let scratch = Scratch::new();
    let target = scratch.write("target.csv", &moving_csv(None));
    let stationary = scratch.write("stationary.csv", &moving_csv(Some(false)));
    let moving = scratch.write("moving.csv", &moving_csv(Some(true)));
    let (solo, _) = json_output(&target, &[]);
    assert_eq!(solo["losses"][0]["kind"], "runaway");
    assert_eq!(solo["losses"][0]["runaway"]["others_checked"], false);
    assert!(solo["losses"][0]["runaway_nearest"].is_null());
    assert!(solo["config"]["runaway.max_turn_deg"].is_null());
    let solo_text = command(&target, &[]);
    assert!(solo_text.status.success());
    assert!(
        String::from_utf8(solo_text.stdout)
            .unwrap()
            .contains("ほかのトラッカーは見ていない")
    );
    let stationary_arg = format!("{},offset=0", stationary.display());
    let (checked, _) = json_output(&target, &["--with", &stationary_arg]);
    assert_eq!(checked["losses"][0]["kind"], "runaway");
    assert_eq!(checked["losses"][0]["runaway"]["others_checked"], true);
    assert_eq!(checked["losses"][0]["runaway"]["others_max_m"], 0.0);
    let moving_arg = format!("{},offset=0", moving.display());
    let (checked, _) = json_output(&target, &["--with", &moving_arg]);
    assert_ne!(checked["losses"][0]["kind"], "runaway");
    assert_eq!(checked["losses"][0]["checks"]["runaway"], false);
    assert_eq!(
        checked["losses"][0]["runaway_nearest"]["failed"],
        serde_json::json!(["f"])
    );
    assert_eq!(
        checked["losses"][0]["runaway_nearest"]["unchecked"],
        serde_json::json!([])
    );
    assert_eq!(
        checked["losses"][0]["runaway_nearest"]["others_checked"],
        true
    );
    let checked_text = command(&target, &["--with", &stationary_arg]);
    assert!(checked_text.status.success());
    assert!(
        !String::from_utf8(checked_text.stdout)
            .unwrap()
            .contains("ほかのトラッカーは見ていない")
    );
}

#[test]
fn nearest_run_is_aggregate_only_and_an_explicit_turn_limit_round_trips() {
    let scratch = Scratch::new();
    let mut text = moving_csv(None);
    text = text
        .lines()
        .enumerate()
        .map(|(index, line)| {
            if index == 0 {
                format!("{line},IMU_Yaw,IMU_Pitch,IMU_Roll")
            } else {
                let time = line.split(',').next().unwrap().parse::<f64>().unwrap();
                format!("{line},{:.9},0,0", (time / 3.0).min(1.0) * 67.0)
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    text.push('\n');
    let input = scratch.write("synthetic-private-nearest.csv", &text);
    let config = scratch.write("limit.toml", "[loss.runaway]\nmax_turn_deg=30\n");
    let (report, public) = json_output(&input, &["--config", config.to_str().unwrap()]);
    assert_eq!(report["config"]["runaway.max_turn_deg"], 30.0);
    let nearest = &report["losses"][0]["runaway_nearest"];
    assert!(!nearest.is_null());
    assert_eq!(nearest["failed"], serde_json::json!(["d"]));
    assert_eq!(nearest["unchecked"], serde_json::json!([]));
    for field in [
        "start",
        "end",
        "path_m",
        "net_m",
        "first_bin_m",
        "last_bin_m",
        "turn_deg",
        "inlier_first",
        "others_checked",
        "others_max_m",
        "bins",
        "min_cos",
    ] {
        assert!(nearest.get(field).is_some(), "missing aggregate {field}");
    }
    for private in [
        "synthetic-private-nearest",
        "123456",
        "123.456",
        "IMU_pose_x",
        "IMU_Yaw",
    ] {
        assert!(!public.contains(private), "leaked {private}");
    }
}

#[test]
fn relative_with_requires_an_explicit_offset_even_without_runaway_candidates() {
    let scratch = Scratch::new();
    let relative = scratch.write("relative.csv", &csv(&[("0", 200), ("0.1", 200)]));
    let absolute = scratch.write(
        "absolute.csv",
        &csv(&[("12-03 01:00:00.000", 200), ("12-03 01:00:00.100", 200)]),
    );
    for (target, other) in [
        (&relative, &relative),
        (&absolute, &relative),
        (&relative, &absolute),
    ] {
        let output = command(
            target,
            &["--format", "json", "--with", other.to_str().unwrap()],
        );
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains("offset"));
        assert!(!error.contains("private-test"));
    }
    let with = format!("{},offset=0", relative.display());
    let (report, _) = json_output(&relative, &["--with", &with]);
    assert_eq!(report["totals"]["losses"], 0);
}

#[test]
fn a_valid_cv_endpoint_is_not_invalidated_by_a_later_missing_optional_pose() {
    let scratch = Scratch::new();
    fn with_cv(text: &str) -> String {
        let mut lines = text.lines();
        let mut result = format!(
            "{},CV_pose_x (mm),CV_pose_y,CV_pose_z\n",
            lines.next().unwrap()
        );
        for line in lines {
            let fields: Vec<_> = line.split(',').collect();
            result.push_str(&format!(
                "{line},{},{},{}\n",
                fields[2], fields[3], fields[4]
            ));
        }
        result
    }
    let target = scratch.write("target.csv", &with_cv(&moving_csv(None)));
    let mut other = with_cv(&moving_csv(Some(false)));
    other.push_str("3.05,200,123456,2000,3000,100,,,\n");
    let other = scratch.write("other.csv", &other);
    let config = scratch.write("loss.toml", "[loss.runaway]\npose='cv'\n");
    let with = format!("{},offset=0", other.display());
    let (report, _) = json_output(
        &target,
        &["--with", &with, "--config", config.to_str().unwrap()],
    );
    assert_eq!(report["losses"][0]["kind"], "runaway");
    assert_eq!(report["losses"][0]["runaway"]["others_checked"], true);
    assert_eq!(report["losses"][0]["runaway"]["others_max_m"], 0.0);
}

#[test]
fn a_later_session_gap_does_not_disable_an_earlier_aligned_relative_clock() {
    let scratch = Scratch::new();
    let mut target = moving_csv(None);
    target.push_str("64.00,200,123456,2000,3000,100\n");
    let target = scratch.write("target.csv", &target);
    let other = scratch.write("other.csv", &moving_csv(Some(false)));
    let with = format!("{},offset=0", other.display());
    let (report, _) = json_output(&target, &["--with", &with]);
    assert_eq!(report["input"]["sessions"], 2);
    assert_eq!(report["losses"][0]["kind"], "runaway");
    assert_eq!(report["losses"][0]["runaway"]["others_checked"], true);
}

#[test]
fn invalid_arguments_settings_and_input_fail_without_paths_or_partial_output() {
    let scratch = Scratch::new();
    let missing = scratch.0.join("private-missing-source.csv");
    let valid = scratch.write(
        "private-valid-source.csv",
        &csv(&[("0", 200), ("0.1", 200)]),
    );
    for args in [
        vec!["--format", "yaml"],
        vec!["--clock-offset-s", "NaN"],
        vec!["--clock-offset-s", "inf"],
        vec!["--utc-offset", "+-1:00"],
        vec!["--utc-offset", "++1:00"],
        vec!["--utc-offset", "+00:+1"],
        vec!["--date", "2026-02-29"],
        vec!["--format", "json", "--format", "json"],
    ] {
        let output = command(&valid, &args);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("openut bundle losses"),
            "arguments must be rejected before input analysis"
        );
        assert!(!String::from_utf8_lossy(&output.stderr).contains("private-missing-source"));
    }
    let missing_output = command(&missing, &["--format", "json"]);
    assert!(!missing_output.status.success());
    assert!(missing_output.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&missing_output.stderr).contains("private-missing-source"));
    for contents in [
        "[loss]\nframe_gap_s=nan\n",
        "[loss]\nrunaway.bin_s=-1\n",
        "[loss.private_unknown]\n",
        "[loss]\nvisual_split='private-value'\n",
    ] {
        let config = scratch.write("private-config.toml", contents);
        let output = command(
            &missing,
            &["--config", config.to_str().unwrap(), "--format", "json"],
        );
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("設定"),
            "settings must be rejected before input I/O: {error}"
        );
        assert!(!error.contains("private-"));
        assert!(!error.contains("private_value"));
    }
    let bad = scratch.write("private-input.csv", "private header\nprivate row\n");
    let output = command(&bad, &["--format", "json"]);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("private"));
}
