use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-night-private-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn write(&self, name: &str, contents: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, contents).unwrap();
        path
    }
    fn summary(
        &self,
        date: &str,
        until: &str,
        intervals: &[(&str, &str, Option<&str>)],
    ) -> PathBuf {
        self.write(&format!("summaries/{date}.json"), serde_json::to_vec(&json!({
            "schema": 2, "date": date, "observed_until": until,
            "map": {"age_days": 3, "intervals": intervals.iter().map(|(from,state,created)| json!({"from":from,"state":state,"created_at":created})).collect::<Vec<_>>()},
            "trackers": [{"slots":[0], "serial":"private-serial", "tracking_s":3600.0,"lost_s":20.0,"losses":2}],
            "private-extra":"private-PC-name"
        })).unwrap())
    }
    fn ready_days(&self) {
        for (date, next) in [
            ("2026-11-27", "2026-11-28"),
            ("2026-11-28", "2026-11-29"),
            ("2026-11-29", "2026-11-30"),
        ] {
            self.summary(
                date,
                &format!("{next} 00:00:00.000"),
                &[(
                    &format!("{date} 00:00:00.000"),
                    "ready",
                    Some("2026-11-25 22:00:05"),
                )],
            );
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn csv(rows: &[(&str, u32)]) -> String {
    let mut text =
        "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier\n".to_owned();
    for (time, status) in rows {
        text.push_str(&format!("{time},{status},123456,234567,345678,100\n"));
    }
    text
}

fn run(scratch: &Scratch, mode: &str, date: &str, inputs: &[&Path], extra: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_openut"));
    command
        .args(["bundle", "night", mode, date, "--summaries"])
        .arg(scratch.0.join("summaries"));
    if !extra.contains(&"--date") {
        command.args(["--date", "2026-11-30"]);
    }
    for input in inputs {
        command.arg(input);
    }
    command.args(extra).output().unwrap()
}

fn output(scratch: &Scratch, mode: &str, date: &str, inputs: &[&Path], extra: &[&str]) -> Value {
    let output = run(scratch, mode, date, inputs, extra);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let text = String::from_utf8(output.stdout).unwrap();
    for private in [
        "private-",
        "123456",
        "234567",
        "345678",
        "debug.csv",
        "slam.log",
    ] {
        assert!(!text.contains(private), "{text}");
    }
    serde_json::from_str(&text).unwrap()
}

#[test]
fn ready_night_has_exact_fields_and_aggregates_tracking_loss_and_map_evidence() {
    let scratch = Scratch::new();
    scratch.ready_days();
    let content = csv(&[
        ("11-28 22:59:50.000", 200),
        ("11-28 23:00:00.000", 301),
        ("11-28 23:00:10.000", 200),
        ("11-28 23:00:30.000", 200),
    ]);
    let csv_path = scratch.write("private-tracker/debug.csv", &content);
    let slam = "[PrepareLoadMap] Has received host map UUID.\n[LoadMapsInMultiMap] map id:private-map, kf:110, mp:865, t:11-25 21:55:05.000, last_t:11-28 22:59:50.000\n[MapInfo]: FOV: 65 % isNew: 0 matched: 10101010101010\n[MapInfo]: FOV: 72 % isNew: 0 matched: 11111111111111\n[INFO] Saving Room Setup\n[SaveMapsInMultiMap] id:private-map, kf:112, mp:854, t:11-25 21:55:05.000, last_t:11-28 22:59:50.000, order:1\n";
    let slam_path = scratch.write("private-tracker/slam.log", slam);
    let rows = output(
        &scratch,
        "--night",
        "2026-11-28",
        &[csv_path.parent().unwrap()],
        &[],
    );
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row["basis"], "night");
    assert_eq!(row["night"], "2026-11-28");
    assert_eq!(row["from"], "2026-11-28 12:00:00");
    assert_eq!(row["to"], "2026-11-29 12:00:00");
    assert_eq!(row["device_index"], 0);
    assert!(row.get("slots").is_none());
    assert_eq!(row["map_state"], "ready");
    assert_eq!(row["map_created_hub"], "2026-11-25 22:00:05");
    assert_eq!(row["map_age_days"], 3);
    assert_eq!(row["map_check"], "matched");
    assert_eq!(row["comparable"], true);
    assert!(row["excluded"].is_null());
    assert_eq!(row["map_created_tracker"], "2026-11-25 21:55:05");
    assert_eq!(row["role"], "client");
    assert_eq!(row["kf_loaded"], 110);
    assert_eq!(row["mp_loaded"], 865);
    assert_eq!(row["kf_saved"], 112);
    assert_eq!(row["mp_saved"], 854);
    assert_eq!(row["fov_first"], 65.0);
    assert_eq!(row["fov_last"], 72.0);
    assert_eq!(row["tracking_s"], 30.0);
    assert_eq!(row["lost_s"], 10.0);
    assert_eq!(row["lost_per_hour_s"], 1200.0);
    assert_eq!(row["losses"], 1);
    assert_eq!(row["by_kind"]["frame_gap"], 1);
    assert_eq!(row["longest_chain_s"], 10.0);
    assert_eq!(fs::read(csv_path).unwrap(), content.as_bytes());
    assert_eq!(fs::read(slam_path).unwrap(), slam.as_bytes());
}

#[test]
fn noon_clips_durations_and_counts_start_once_and_clock_offset_applies_once() {
    let scratch = Scratch::new();
    scratch.ready_days();
    let path = scratch.write(
        "tracker/debug.csv",
        csv(&[
            ("11-28 11:59:40.000", 200),
            ("11-28 11:59:50.000", 301),
            ("11-28 12:00:20.000", 200),
            ("11-28 12:00:40.000", 200),
        ]),
    );
    let dir = path.parent().unwrap();
    let before = output(&scratch, "--night", "2026-11-27", &[dir], &[]);
    let after = output(&scratch, "--night", "2026-11-28", &[dir], &[]);
    assert_eq!(before[0]["lost_s"], 10.0);
    assert_eq!(before[0]["longest_chain_s"], 10.0);
    assert_eq!(before[0]["losses"], 1);
    assert_eq!(after[0]["lost_s"], 20.0);
    assert_eq!(after[0]["longest_chain_s"], 20.0);
    assert_eq!(after[0]["losses"], 0);
    let shifted = output(
        &scratch,
        "--night",
        "2026-11-28",
        &[dir],
        &["--clock-offset-s", "20", "--utc-offset", "+09:00"],
    );
    assert_eq!(shifted[0]["lost_s"], 30.0);
    assert_eq!(shifted[0]["losses"], 1);
    assert_eq!(shifted[0]["tracking_s"], 30.0);
    assert_eq!(shifted[0]["from"], "2026-11-28 12:00:00");
}

#[test]
fn one_loss_crossing_map_recreation_is_split_without_recounting() {
    let scratch = Scratch::new();
    scratch.summary(
        "2026-11-28",
        "2026-11-29 00:00:00.000",
        &[(
            "2026-11-28 00:00:00.000",
            "ready",
            Some("2026-11-25 22:00:05"),
        )],
    );
    scratch.summary(
        "2026-11-29",
        "2026-11-30 00:00:00.000",
        &[
            (
                "2026-11-29 00:00:00.000",
                "building",
                Some("2026-11-25 22:00:05"),
            ),
            (
                "2026-11-29 00:05:00.000",
                "ready",
                Some("2026-11-29 00:05:00"),
            ),
        ],
    );
    let path = scratch.write(
        "tracker/debug.csv",
        csv(&[
            ("11-28 23:59:40.000", 200),
            ("11-28 23:59:50.000", 301),
            ("11-29 00:05:10.000", 200),
            ("11-29 00:05:20.000", 200),
        ]),
    );
    let config = scratch.write("settings.toml", "[loss.session]\ngap_s=1000\n");
    let rows = output(
        &scratch,
        "--night",
        "2026-11-28",
        &[path.parent().unwrap()],
        &["--config", config.to_str().unwrap()],
    );
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for (row, seconds, count) in [
        (&rows[0], 10.0, 1),
        (&rows[1], 300.0, 0),
        (&rows[2], 10.0, 0),
    ] {
        assert_eq!(row["lost_s"], seconds);
        assert_eq!(row["longest_chain_s"], seconds);
        assert_eq!(row["losses"], count);
    }
    assert_eq!(rows[0]["excluded"], "unverified");
    assert_eq!(rows[0]["map_age_days"], 3);
    assert_eq!(rows[1]["excluded"], "building");
    assert!(rows[1]["map_created_hub"].is_null());
    assert!(rows[1]["lost_per_hour_s"].is_null());
    assert_eq!(rows[2]["excluded"], "unverified");
    assert_eq!(rows[2]["map_age_days"], 0);
    scratch.write("tracker/slam.log", "[PrepareLoadMap] Has received host map UUID.\n[LoadMapsInMultiMap] map id:private-same-map, kf:17, mp:31, t:11-25 21:55:05.000, last_t:11-28 23:59:40.000\n[INFO] Saving Room Setup\n[SaveMapsInMultiMap] id:private-same-map, kf:19, mp:37, t:11-29 00:00:00.000, last_t:11-28 23:59:40.000, order:1\n");
    let matched = output(
        &scratch,
        "--night",
        "2026-11-28",
        &[path.parent().unwrap()],
        &["--config", config.to_str().unwrap()],
    );
    for index in [0, 2] {
        assert_eq!(matched[index]["map_check"], "matched");
        assert_eq!(matched[index]["comparable"], true);
        assert!(matched[index]["excluded"].is_null());
    }
    assert_eq!(matched[0]["kf_loaded"], 17);
    assert_eq!(matched[2]["kf_saved"], 19);
}

#[test]
fn cancellation_and_missing_summary_coverage_do_not_reuse_stale_map_dates() {
    let scratch = Scratch::new();
    scratch.summary(
        "2026-11-28",
        "2026-11-29 00:00:00.000",
        &[
            (
                "2026-11-28 00:00:00.000",
                "ready",
                Some("2026-11-25 22:00:05"),
            ),
            (
                "2026-11-28 23:35:08.000",
                "building",
                Some("2026-11-25 22:00:05"),
            ),
            (
                "2026-11-28 23:35:17.000",
                "none",
                Some("2026-11-25 22:00:05"),
            ),
        ],
    );
    let path = scratch.write(
        "tracker/debug.csv",
        csv(&[("11-28 23:35:00.000", 200), ("11-28 23:35:30.000", 200)]),
    );
    let rows = output(
        &scratch,
        "--night",
        "2026-11-28",
        &[path.parent().unwrap()],
        &[],
    );
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[1]["excluded"], "building");
    assert_eq!(rows[2]["excluded"], "no_map");
    assert_eq!(rows[3]["excluded"], "no_summary");
    for row in &rows[1..] {
        assert!(row["map_created_hub"].is_null());
        assert!(row["map_age_days"].is_null());
        assert_eq!(row["comparable"], false);
    }
    assert_eq!(rows[3]["from"], "2026-11-29 00:00:00");
    assert_eq!(rows[3]["to"], "2026-11-29 12:00:00");
}

#[test]
fn day_mode_uses_slots_daily_totals_and_map_changed_exclusion() {
    let scratch = Scratch::new();
    scratch.ready_days();
    let rows = output(&scratch, "--day", "2026-11-28", &[], &[]);
    assert_eq!(rows.as_array().unwrap().len(), 1);
    let row = &rows[0];
    assert_eq!(row["basis"], "day");
    assert_eq!(row["day"], "2026-11-28");
    assert!(row.get("night").is_none());
    assert!(row.get("device_index").is_none());
    assert_eq!(row["slots"], json!([0]));
    assert_eq!(row["from"], "2026-11-28 00:00:00");
    assert_eq!(row["to"], "2026-11-29 00:00:00");
    assert_eq!(row["tracking_s"], 3600.0);
    assert_eq!(row["lost_s"], 20.0);
    assert_eq!(row["losses"], 2);
    assert_eq!(row["lost_per_hour_s"], 20.0);
    assert_eq!(row["map_check"], "hub_only");
    assert_eq!(row["comparable"], true);
    assert!(row["by_kind"].is_null());
    assert!(row["longest_chain_s"].is_null());
    scratch.summary(
        "2026-11-28",
        "2026-11-28 23:00:00.000",
        &[
            (
                "2026-11-28 00:00:00.000",
                "ready",
                Some("2026-11-25 22:00:05"),
            ),
            (
                "2026-11-28 22:00:00.000",
                "building",
                Some("2026-11-25 22:00:05"),
            ),
        ],
    );
    let rows = output(&scratch, "--day", "2026-11-28", &[], &[]);
    assert_eq!(rows[0]["excluded"], "map_changed");
    assert_eq!(rows[0]["comparable"], false);
}

#[test]
fn multiple_bundles_use_default_or_explicit_device_indices_and_map_match_setting() {
    let scratch = Scratch::new();
    scratch.ready_days();
    let a = scratch.write(
        "private-A/debug.csv",
        csv(&[("11-28 22:00:00.000", 200), ("11-28 22:00:10.000", 200)]),
    );
    let b = scratch.write(
        "private-B/debug.csv",
        csv(&[("11-28 22:00:00.000", 200), ("11-28 22:00:20.000", 200)]),
    );
    scratch.write("private-A/slam.log","[LoadMapsInMultiMap] map id:private-map, kf:12, mp:34, t:11-25 21:55:05.000, last_t:11-28 22:00:00.000\n");
    let config = scratch.write("settings.toml", "[loss.night]\nmap_match_s=200\n");
    let indexed = PathBuf::from(format!("{},device_index=7", a.parent().unwrap().display()));
    let rows = output(
        &scratch,
        "--night",
        "2026-11-28",
        &[&indexed, b.parent().unwrap()],
        &["--config", config.to_str().unwrap()],
    );
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let seven = rows.iter().find(|row| row["device_index"] == 7).unwrap();
    let one = rows.iter().find(|row| row["device_index"] == 1).unwrap();
    assert_eq!(seven["excluded"], "map_mismatch");
    assert_eq!(seven["map_check"], "mismatch");
    assert_eq!(seven["tracking_s"], 10.0);
    assert_eq!(one["map_check"], "hub_only");
    assert_eq!(one["tracking_s"], 20.0);
    assert_eq!(one["comparable"], true);
}

#[test]
fn one_saved_map_cannot_verify_two_distinct_hub_maps_with_overlapping_windows() {
    let scratch = Scratch::new();
    let path = scratch.write(
        "tracker/debug.csv",
        csv(&[("11-28 22:00:00.000", 200), ("11-28 22:10:00.000", 200)]),
    );
    scratch.write("tracker/slam.log", "[SaveMapsInMultiMap] id:private-map, kf:42, mp:4242, t:11-28 21:55:00.000, last_t:11-28 22:08:00.000, order:1\n");
    for same_created in [false, true] {
        let created = if same_created {
            "2026-11-28 22:00:00"
        } else {
            "2026-11-28 22:06:00"
        };
        scratch.summary(
            "2026-11-28",
            "2026-11-29 00:00:00.000",
            &[
                (
                    "2026-11-28 00:00:00.000",
                    "ready",
                    Some("2026-11-28 22:00:00"),
                ),
                ("2026-11-28 22:03:00.000", "building", None),
                ("2026-11-28 22:06:00.000", "ready", Some(created)),
            ],
        );
        scratch.summary(
            "2026-11-29",
            "2026-11-30 00:00:00.000",
            &[("2026-11-29 00:00:00.000", "ready", Some(created))],
        );
        let output = output(
            &scratch,
            "--night",
            "2026-11-28",
            &[path.parent().unwrap()],
            &[],
        );
        let rows = output.as_array().unwrap();
        assert_eq!(rows.len(), 3);
        for row in [&rows[0], &rows[2]] {
            assert_eq!(
                row["map_check"],
                if same_created { "matched" } else { "hub_only" }
            );
            assert_eq!(row["comparable"], same_created);
            assert_eq!(
                row["excluded"],
                if same_created {
                    Value::Null
                } else {
                    json!("unverified")
                }
            );
            if same_created {
                assert_eq!(row["map_created_tracker"], "2026-11-28 21:55:00");
                assert_eq!(row["kf_saved"], 42);
                assert_eq!(row["mp_saved"], 4242);
            } else {
                for field in [
                    "map_created_tracker",
                    "kf_loaded",
                    "mp_loaded",
                    "kf_saved",
                    "mp_saved",
                    "fov_first",
                    "fov_last",
                ] {
                    assert!(row[field].is_null(), "{field}: {row}");
                }
            }
        }
    }
}

#[test]
fn invalid_arguments_summary_and_relative_input_fail_privately_before_output() {
    let scratch = Scratch::new();
    scratch.ready_days();
    let path = scratch.write(
        "private-input/debug.csv",
        csv(&[("11-28 22:00:00.000", 200), ("11-28 22:00:10.000", 200)]),
    );
    let directory = path.parent().unwrap();
    for extra in [
        vec!["--night", "2026-11-28"],
        vec!["--day", "2026-11-28"],
        vec!["--clock-offset-s", "NaN"],
        vec!["--utc-offset", "++1:00"],
        vec!["--format", "text"],
        vec!["--date", "2026-02-30"],
    ] {
        let result = run(&scratch, "--night", "2026-11-28", &[directory], &extra);
        assert!(!result.status.success(), "{extra:?}");
        assert!(result.stdout.is_empty());
        let error = String::from_utf8(result.stderr).unwrap();
        assert!(error.contains("openut bundle night"), "{error}");
        assert!(!error.contains("private-"));
    }
    let result = run(
        &scratch,
        "--night",
        "2026-11-28",
        &[directory],
        &["private-extra"],
    );
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&result.stderr).contains("private-"));
    let indexed = PathBuf::from(format!("{},device_index=0", directory.display()));
    let result = run(
        &scratch,
        "--night",
        "2026-11-28",
        &[directory, &indexed],
        &[],
    );
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    fs::write(&path, csv(&[("0", 200), ("1", 200)])).unwrap();
    let result = run(&scratch, "--night", "2026-11-28", &[directory], &[]);
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("絶対時刻"));
    let summary = scratch.0.join("summaries/2026-11-28.json");
    for invalid in [
        "{private-error",
        "{\"schema\":1,\"private\":\"private-value\"}",
        "{\"schema\":2,\"date\":\"private-date\"}",
    ] {
        fs::write(&summary, invalid).unwrap();
        let result = run(&scratch, "--day", "2026-11-28", &[], &[]);
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&result.stderr).contains("private-"));
    }
}
