use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use openut_bundle::{Date, TimeConfig, TimeParser};
use serde_json::{Value, json};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-synthetic-private-tombstones-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    fn input(&self, directory: &str, end: &str) -> PathBuf {
        self.write(&format!("{directory}/debug.csv"), unfinished_csv(end))
            .parent()
            .unwrap()
            .to_owned()
    }

    fn record(&self, directory: &str, name: &str, tails: &[&[&str]]) {
        self.write(&format!("{directory}/{name}"), tombstone("horusd", tails));
    }

    fn filelist(&self, directory: &str, records: &[(&str, &str)]) {
        let mut text = "total 9000\n".to_owned();
        for (name, at) in records {
            text.push_str(&format!("-rw------- 1 system system 12345 {at} {name}\n"));
        }
        self.write(&format!("{directory}/filelist.txt"), text);
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn at(text: &str) -> i64 {
    TimeParser::new(TimeConfig {
        date: Date::new(2026, 12, 3).unwrap(),
        utc_offset_minutes: 0,
    })
    .parse(text)
    .unwrap()
    .micros
}

fn unfinished_csv(end: &str) -> String {
    let end = at(end);
    format!(
        "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier\n{},200,123456,234567,345678,100\n{},301,123456,234567,345678,100\n{},301,123456,234567,345678,100\n",
        end - 1_000_000,
        end - 500_000,
        end
    )
}

fn tombstone(process: &str, tails: &[&[&str]]) -> String {
    let mut text = format!(
        "*** *** *** *** *** *** *** *** *** *** *** *** *** *** *** ***\nBuild fingerprint: 'synthetic-private-fingerprint'\nRevision: '0'\nABI: 'arm64'\npid: 424242, tid: 434343, name: SLAM_LocalMap  >>> /synthetic-private-bin/{process} <<<\nsignal 11 (SIGSEGV), code 1 (SEGV_MAPERR), fault addr 0xdeadbeef\nregisters: synthetic-private-registers\nbacktrace: synthetic-private-stack\n"
    );
    for (index, times) in tails.iter().enumerate() {
        text.push_str(&format!("--------- tail end of log system{index}\n"));
        for time in *times {
            text.push_str(&format!(
                "{time} 424242 434343 I synthetic-private-log-body 98765.4321\n"
            ));
        }
    }
    text
}

fn command(input: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_openut"));
    command.args(["bundle", "losses"]).arg(input);
    if !args.contains(&"--date") {
        command.args(["--date", "2026-12-03"]);
    }
    command.args(args).output().unwrap()
}

fn report(input: &Path, args: &[&str]) -> (Value, String) {
    let mut arguments = vec!["--format", "json"];
    arguments.extend_from_slice(args);
    let output = command(input, &arguments);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let text = String::from_utf8(output.stdout).unwrap();
    (serde_json::from_str(&text).unwrap(), text)
}

fn one_loss(report: &Value) -> &Value {
    assert_eq!(report["losses"].as_array().unwrap().len(), 1);
    assert_eq!(report["losses"][0]["unfinished"], true);
    &report["losses"][0]
}

fn assert_private(text: &str) {
    for private in [
        "synthetic-private",
        "tombstone_",
        "filelist.txt",
        "debug.csv",
        "424242",
        "434343",
        "deadbeef",
        "98765.4321",
        "123456",
        "234567",
        "345678",
    ] {
        assert!(!text.contains(private), "output leaked {private}: {text}");
    }
}

#[test]
fn minute_precision_uses_the_documented_half_open_window_boundaries() {
    for (end, expected, distance) in [
        ("2026-12-03 01:51:29.999", false, 0.0),
        ("2026-12-03 01:51:30.000", true, 30.0),
        ("2026-12-03 01:52:45.000", true, 0.0),
        ("2026-12-03 01:53:29.999", true, 29.999),
        ("2026-12-03 01:53:30.000", false, 0.0),
    ] {
        let scratch = Scratch::new();
        let input = scratch.input("hdlog/tracking_log", end);
        scratch.filelist("hdlog/tombstones", &[("tombstone_07", "2026-12-03 01:52")]);
        scratch.record("hdlog/tombstones", "tombstone_07", &[]);
        let (result, _) = report(&input, &[]);
        let loss = one_loss(&result);
        assert_eq!(loss["checks"]["crash"], expected, "{end}");
        assert_eq!(loss["kind"] == "crash", expected, "{end}");
        assert_eq!(result["tombstones"]["used"], 1);
        if expected {
            let crash = &loss["crash"];
            assert_eq!(crash["at"], "2026-12-03 01:52:00.000");
            assert_eq!(crash["precision"], "minute");
            assert_eq!(crash["source"], "filelist");
            assert!((crash["distance_s"].as_f64().unwrap() - distance).abs() < 0.000001);
            assert_eq!(result["totals"]["by_kind"]["crash"], 1);
            assert_eq!(result["chains"][0]["kind"], "crash");
        } else {
            assert!(loss["crash"].is_null());
            assert!(result["crashes"][0]["loss"].is_null());
        }
    }
}

#[test]
fn tail_fallback_combines_sections_and_includes_exact_point_boundaries() {
    for (end, expected) in [
        ("2026-12-02 22:38:06.410", false),
        ("2026-12-02 22:38:06.411", true),
        ("2026-12-02 22:39:06.411", true),
        ("2026-12-02 22:39:06.412", false),
    ] {
        let scratch = Scratch::new();
        let input = scratch.input("hdlog/tracking_log", end);
        scratch.record(
            "hdlog/tombstones",
            "tombstone_00",
            &[
                &["12-02 22:38:36.411", "12-02 22:38:30.000"],
                &["12-02 22:38:35.999"],
            ],
        );
        let (result, _) = report(&input, &[]);
        assert_eq!(one_loss(&result)["checks"]["crash"], expected, "{end}");
        assert_eq!(result["crashes"][0]["at"], "2026-12-02 22:38:36.411");
        assert_eq!(result["crashes"][0]["precision"], "ms");
        assert_eq!(result["crashes"][0]["source"], "log_tail");
    }
}

#[test]
fn invalid_listing_dates_fall_back_and_december_tails_use_the_previous_year() {
    for listing in ["1970-12-02 22:38", "2026-12-05 22:38", "2026-99-02 22:38"] {
        let scratch = Scratch::new();
        let input = scratch.input("hdlog/tracking_log", "2026-12-02 22:39:00.000");
        scratch.filelist("hdlog/tombstones", &[("tombstone_00", listing)]);
        scratch.record(
            "hdlog/tombstones",
            "tombstone_00",
            &[&["12-02 22:38:36.411"]],
        );
        let (result, _) = report(&input, &[]);
        assert_eq!(one_loss(&result)["kind"], "crash", "{listing}");
        assert_eq!(
            one_loss(&result)["crash"]["source"],
            "log_tail",
            "{listing}"
        );
    }

    let scratch = Scratch::new();
    let input = scratch.input("hdlog/tracking_log", "2026-12-31 23:59:59.000");
    scratch.record(
        "hdlog/tombstones",
        "tombstone_99",
        &[&["12-31 23:59:50.000"]],
    );
    let (result, _) = report(&input, &["--date", "2027-01-02"]);
    assert_eq!(one_loss(&result)["kind"], "crash");
    assert_eq!(result["crashes"][0]["at"], "2026-12-31 23:59:50.000");
}

#[test]
fn listing_priority_reports_tail_mismatch_without_changing_the_match() {
    for (tail, mismatch) in [
        ("12-03 01:50:59.999", true),
        ("12-03 01:51:00.000", false),
        ("12-03 01:53:59.999", false),
        ("12-03 01:54:00.000", true),
    ] {
        let scratch = Scratch::new();
        let input = scratch.input("hdlog/tracking_log", "2026-12-03 01:52:40.000");
        scratch.filelist("hdlog/tombstones", &[("tombstone_00", "2026-12-03 01:52")]);
        scratch.record("hdlog/tombstones", "tombstone_00", &[&[tail]]);
        let (result, _) = report(&input, &[]);
        assert_eq!(one_loss(&result)["kind"], "crash");
        assert_eq!(one_loss(&result)["crash"]["source"], "filelist");
        assert_eq!(result["crashes"][0]["time_mismatch"], mismatch, "{tail}");
    }
}

#[test]
fn malformed_and_other_process_records_are_counted_without_aborting() {
    let scratch = Scratch::new();
    let input = scratch.input("hdlog/tracking_log", "2026-12-03 01:52:40.000");
    scratch.write(
        "hdlog/tombstones/tombstone_00",
        tombstone("synthetic-otherd", &[]),
    );
    scratch.write(
        "hdlog/tombstones/tombstone_01",
        "one\ntwo\nthree\nfour\ninvalid fifth line\n",
    );
    scratch.write("hdlog/tombstones/tombstone_02", []);
    let mut invalid = tombstone("horusd", &[]).into_bytes();
    invalid.push(0xff);
    scratch.write("hdlog/tombstones/tombstone_03", invalid);
    scratch.write("hdlog/tombstones/logcat.txt.6", tombstone("horusd", &[]));
    scratch.write("hdlog/tombstones/tombstone_0", tombstone("horusd", &[]));
    fs::create_dir_all(scratch.0.join("hdlog/tombstones/tombstone_04")).unwrap();
    scratch.filelist(
        "hdlog/tombstones",
        &[
            ("tombstone_00", "2026-12-03 01:52"),
            ("tombstone_01", "2026-12-03 01:52"),
            ("tombstone_02", "2026-12-03 01:52"),
            ("tombstone_03", "2026-12-03 01:52"),
            ("logcat.txt.6", "2026-12-03 01:52"),
        ],
    );
    let (result, text) = report(&input, &[]);
    assert_eq!(
        result["tombstones"],
        json!({"found":true,"records":4,"used":0,"other_process":1,"unreadable":3})
    );
    assert_eq!(one_loss(&result)["checks"]["crash"], false);
    assert_ne!(one_loss(&result)["kind"], "crash");
    assert!(result["crashes"].as_array().unwrap().is_empty());
    assert_private(&text);
    assert!(!text.contains("synthetic-otherd"));
}

#[test]
fn discovery_override_none_and_file_operands_distinguish_unavailable_from_empty() {
    let scratch = Scratch::new();
    let input = scratch.input("data/hdlog/tracking_log", "2026-12-03 01:52:40.000");
    let (missing, _) = report(&input, &[]);
    assert!(one_loss(&missing)["checks"]["crash"].is_null());
    assert_eq!(
        one_loss(&missing)["unchecked"]["crash"],
        "tombstones not found"
    );
    assert_eq!(missing["tombstones"]["found"], false);

    fs::create_dir_all(scratch.0.join("data/hdlog/tombstones")).unwrap();
    let (empty, _) = report(&input, &[]);
    assert_eq!(one_loss(&empty)["checks"]["crash"], false);
    assert_eq!(empty["tombstones"]["found"], true);
    scratch.filelist(
        "data/hdlog/tombstones",
        &[("tombstone_00", "2026-12-03 01:52")],
    );
    scratch.record("data/hdlog/tombstones", "tombstone_00", &[]);
    for operand in [input.clone(), scratch.0.join("data/hdlog")] {
        let (auto, _) = report(&operand, &[]);
        assert_eq!(one_loss(&auto)["kind"], "crash");
        let (disabled, _) = report(&operand, &["--tombstones", "none"]);
        assert!(one_loss(&disabled)["checks"]["crash"].is_null());
        assert_eq!(disabled["tombstones"]["found"], false);
    }
    let file = input.join("debug.csv");
    let (single, _) = report(&file, &[]);
    assert!(one_loss(&single)["checks"]["crash"].is_null());
    let tombstones = scratch.0.join("data/hdlog/tombstones");
    let path = tombstones.to_str().unwrap();
    let (explicit, _) = report(&file, &["--tombstones", path]);
    assert_eq!(one_loss(&explicit)["kind"], "crash");
    let unrelated = scratch.input("unrelated/tracking_log_backup", "2026-12-03 01:52:40.000");
    let (overridden, _) = report(&unrelated, &["--tombstones", path]);
    assert_eq!(one_loss(&overridden)["kind"], "crash");
    scratch.filelist(
        "unrelated/tombstones",
        &[("tombstone_00", "2026-12-03 01:52")],
    );
    scratch.record("unrelated/tombstones", "tombstone_00", &[]);
    let (backup, _) = report(&unrelated, &[]);
    assert_eq!(one_loss(&backup)["kind"], "crash");
}

#[test]
fn closest_record_wins_records_are_time_sorted_and_tracking_only_crashes_stay_visible() {
    let scratch = Scratch::new();
    let input = scratch.input("hdlog/tracking_log", "2026-12-03 01:53:20.000");
    scratch.filelist(
        "hdlog/tombstones",
        &[
            ("tombstone_02", "2026-12-03 01:52"),
            ("tombstone_00", "2026-12-03 01:53"),
            ("tombstone_01", "2026-12-03 01:55"),
        ],
    );
    for name in ["tombstone_00", "tombstone_01", "tombstone_02"] {
        scratch.record("hdlog/tombstones", name, &[]);
    }
    let (result, _) = report(&input, &[]);
    let loss = one_loss(&result);
    assert_eq!(loss["crash"]["at"], "2026-12-03 01:53:00.000");
    assert_eq!(loss["crash"]["distance_s"], 0.0);
    assert_eq!(result["crashes"][0]["at"], "2026-12-03 01:52:00.000");
    assert!(result["crashes"][0]["loss"].is_null());
    assert_eq!(result["crashes"][1]["loss"], loss["id"]);
    assert!(result["crashes"][2]["loss"].is_null());

    let tracked = scratch.write(
        "tracked/debug.csv",
        "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier\n12-03 01:53:00.000,200,123456,234567,345678,100\n12-03 01:53:00.040,200,123456,234567,345678,100\n",
    );
    let tombstones = scratch.0.join("hdlog/tombstones");
    let (tracking, _) = report(&tracked, &["--tombstones", tombstones.to_str().unwrap()]);
    assert!(tracking["losses"].as_array().unwrap().is_empty());
    assert_eq!(tracking["crashes"].as_array().unwrap().len(), 3);
    assert!(
        tracking["crashes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|record| record["loss"].is_null())
    );
}

#[test]
fn equally_distant_point_records_choose_the_earlier_time() {
    let scratch = Scratch::new();
    let input = scratch.input("hdlog/tracking_log", "2026-12-03 01:52:50.000");
    scratch.record(
        "hdlog/tombstones",
        "tombstone_00",
        &[&["12-03 01:53:20.000"]],
    );
    scratch.record(
        "hdlog/tombstones",
        "tombstone_99",
        &[&["12-03 01:52:20.000"]],
    );
    let (result, _) = report(&input, &[]);
    assert_eq!(one_loss(&result)["crash"]["at"], "2026-12-03 01:52:20.000");
    assert_eq!(one_loss(&result)["crash"]["distance_s"], 30.0);
}

#[test]
fn timestamps_shift_together_and_json_and_text_disclose_only_approved_metadata() {
    let scratch = Scratch::new();
    let input = scratch.input("hdlog/tracking_log", "2026-12-03 01:52:40.000");
    scratch.write("hdlog/tracking_log/debug.csv", "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier\n12-03 01:52:39.000,200,123456,234567,345678,100\n12-03 01:52:39.500,301,123456,234567,345678,100\n12-03 01:52:40.000,301,123456,234567,345678,100\n");
    scratch.filelist("hdlog/tombstones", &[("tombstone_00", "2026-12-03 01:52")]);
    scratch.record(
        "hdlog/tombstones",
        "tombstone_00",
        &[&["12-03 01:52:36.411"]],
    );
    let record = scratch.0.join("hdlog/tombstones/tombstone_00");
    let listing = scratch.0.join("hdlog/tombstones/filelist.txt");
    let before = [fs::read(&record).unwrap(), fs::read(&listing).unwrap()];
    let (plain, plain_text) = report(&input, &[]);
    let (shifted, shifted_text) = report(
        &input,
        &["--utc-offset", "+09:00", "--clock-offset-s", "1.25"],
    );
    assert_eq!(one_loss(&shifted)["kind"], "crash");
    assert_eq!(one_loss(&shifted)["crash"]["at"], "2026-12-03 01:52:01.250");
    assert_eq!(
        one_loss(&shifted)["crash"]["distance_s"],
        one_loss(&plain)["crash"]["distance_s"]
    );
    assert_eq!(one_loss(&shifted)["crash"]["thread"], "SLAM_LocalMap");
    assert_eq!(one_loss(&shifted)["crash"]["signal"], "SIGSEGV");
    assert_private(&plain_text);
    assert_private(&shifted_text);
    let output = command(&input, &[]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("クラッシュ"));
    assert!(text.contains("01:52"));
    assert!(text.contains("分まで"));
    assert_private(&text);
    assert_eq!(fs::read(&record).unwrap(), before[0]);
    assert_eq!(fs::read(&listing).unwrap(), before[1]);
    assert_eq!(fs::read_dir(record.parent().unwrap()).unwrap().count(), 2);
}

#[test]
fn configured_process_is_selected_and_completed_losses_are_not_relabelled() {
    let scratch = Scratch::new();
    let input = scratch.input("hdlog/tracking_log", "2026-12-03 01:52:40.000");
    scratch.filelist("hdlog/tombstones", &[("tombstone_00", "2026-12-03 01:52")]);
    scratch.write(
        "hdlog/tombstones/tombstone_00",
        tombstone("synthetic-otherd", &[]),
    );
    let (default, _) = report(&input, &[]);
    assert_eq!(default["tombstones"]["other_process"], 1);
    assert_eq!(one_loss(&default)["checks"]["crash"], false);
    let config = scratch.write(
        "config.toml",
        "[loss.crash]\nprocess = 'synthetic-otherd'\nwindow_s = 5\n",
    );
    let (selected, _) = report(&input, &["--config", config.to_str().unwrap()]);
    assert_eq!(one_loss(&selected)["kind"], "crash");
    assert_eq!(selected["config"]["crash.process"], "synthetic-otherd");

    scratch.write("hdlog/tracking_log/debug.csv", "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier\n12-03 01:52:39.000,200,123456,234567,345678,100\n12-03 01:52:39.500,301,123456,234567,345678,100\n12-03 01:52:40.000,200,123456,234567,345678,100\n");
    let (completed, _) = report(&input, &["--config", config.to_str().unwrap()]);
    assert_eq!(completed["losses"][0]["unfinished"], false);
    assert_ne!(completed["losses"][0]["kind"], "crash");
    assert!(completed["losses"][0]["crash"].is_null());
    assert!(completed["crashes"][0]["loss"].is_null());
}

#[test]
fn night_discovers_tombstones_for_each_input_without_transferring_them_between_trackers() {
    let scratch = Scratch::new();
    for (date, next) in [("2026-12-02", "2026-12-03"), ("2026-12-03", "2026-12-04")] {
        scratch.write(&format!("summaries/{date}.json"), serde_json::to_vec(&json!({
            "schema":2,"date":date,"observed_until":format!("{next} 00:00:00.000"),
            "map":{"age_days":3,"intervals":[{"from":format!("{date} 00:00:00.000"),"state":"ready","created_at":"2026-11-29 22:00:00"}]},
            "trackers":[{"slots":[0],"serial":"synthetic-private-serial","tracking_s":1.0,"lost_s":1.0,"losses":1}]
        })).unwrap());
    }
    let first = scratch.input("first/hdlog/tracking_log", "2026-12-03 01:52:40.000");
    let second = scratch.input("second/hdlog/tracking_log", "2026-12-03 01:52:40.000");
    scratch.filelist(
        "first/hdlog/tombstones",
        &[("tombstone_00", "2026-12-03 01:52")],
    );
    scratch.record("first/hdlog/tombstones", "tombstone_00", &[]);
    for disabled in [false, true] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_openut"));
        command
            .args(["bundle", "night", "--night", "2026-12-02", "--summaries"])
            .arg(scratch.0.join("summaries"))
            .args(["--date", "2026-12-03"])
            .arg(&first)
            .arg(&second);
        if disabled {
            command.args(["--tombstones", "none"]);
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stderr.is_empty());
        let text = String::from_utf8(output.stdout).unwrap();
        assert_private(&text);
        let rows: Value = serde_json::from_str(&text).unwrap();
        let rows = rows.as_array().unwrap();
        let first = rows.iter().find(|row| row["device_index"] == 0).unwrap();
        let second = rows.iter().find(|row| row["device_index"] == 1).unwrap();
        if disabled {
            assert!(first["by_kind"]["crash"].is_null());
        } else {
            assert_eq!(first["by_kind"]["crash"], 1);
        }
        assert!(second["by_kind"]["crash"].is_null());
        assert_eq!(first["losses"], 1);
        assert_eq!(second["losses"], 1);
    }
}
