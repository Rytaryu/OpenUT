use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

const HEADER: &str = "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier,IMU_Yaw,IMU_Pitch,IMU_Roll,SyntheticSerial\n";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "facing-summary-private-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir_all(&directory).unwrap();
        Self(directory)
    }

    fn bundle(&self, name: &str, csv: &str) -> PathBuf {
        let folder = self.0.join(name);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("debug.csv"), csv).unwrap();
        folder
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Csv {
    text: String,
    day: u8,
    millis: u64,
}

impl Csv {
    fn new(day: u8, millis: u64) -> Self {
        Self {
            text: HEADER.to_owned(),
            day,
            millis,
        }
    }

    fn row(&mut self, status: u32, heading: f64, elev: f64, inlier: u16) {
        let seconds = self.millis / 1000;
        writeln!(
            self.text,
            "12-{:02} {:02}:{:02}:{:02}.{:03},{status},123.456,650,654.321,{inlier},{}, {},0,synthetic-serial-marker",
            self.day,
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60,
            self.millis % 1000,
            -heading,
            elev + 90.0,
        )
        .unwrap();
    }

    fn tracked(&mut self, samples: u64, heading: f64, inlier: u16) {
        for _ in 0..samples {
            self.row(200, heading, 0.0, inlier);
            self.millis += 100;
        }
    }

    fn loss(&mut self, heading: f64, duration_s: u64) {
        self.tracked(10, heading, 100);
        for _ in 0..duration_s * 10 {
            self.row(301, heading, 0.0, 0);
            self.millis += 100;
        }
        self.row(200, heading, 0.0, 100);
        self.millis += 100;
    }
}

fn run(format: &str, inputs: &[(&Path, &str)], options: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_openut"));
    command.args([
        "bundle",
        "facing",
        "--tracker",
        "host",
        "--date",
        "2026-12-10",
        "--format",
        format,
    ]);
    command.args(options);
    for (folder, suffix) in inputs {
        let mut argument = folder.as_os_str().to_os_string();
        argument.push(suffix);
        command.arg(argument);
    }
    command.output().unwrap()
}

fn success(format: &str, inputs: &[(&Path, &str)], options: &[&str]) -> String {
    let output = run(format, inputs, options);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    String::from_utf8(output.stdout).unwrap()
}

fn report(inputs: &[(&Path, &str)]) -> Value {
    serde_json::from_str(&success("json", inputs, &[])).unwrap()
}

fn private(output: &str) {
    for marker in [
        "facing-summary-private-",
        "debug.csv",
        "slam.log",
        "synthetic-serial-marker",
        "123.456",
        "654.321",
        "77.777",
        "0-9876",
        "other-private-map",
    ] {
        assert!(!output.contains(marker), "leaked {marker}");
    }
}

#[test]
fn two_nights_aggregate_losses_and_transitive_repeats_through_the_actual_cli() {
    let scratch = Scratch::new();
    let mut first = Csv::new(7, 20 * 3600 * 1000);
    first.loss(5.0, 3);
    first.loss(17.0, 65);
    first.loss(77.777, 1);
    let first = scratch.bundle("facing-summary-private-first", &first.text);
    let mut second = Csv::new(8, 20 * 3600 * 1000);
    second.loss(29.0, 4);
    let second = scratch.bundle("facing-summary-private-second", &second.text);
    let inputs = [(&*first, ""), (&*second, "")];
    let output = success("json", &inputs, &[]);
    let result: Value = serde_json::from_str(&output).unwrap();
    let losses = result["loss_bins"].as_array().unwrap();
    assert_eq!(losses.len(), 1);
    let bin = &losses[0];
    assert_eq!(bin["heading"].as_f64(), Some(0.0));
    assert_eq!(bin["elev"].as_f64(), Some(0.0));
    assert_eq!(bin["height_m"].as_f64(), Some(0.5));
    assert_eq!(bin["losses"], 3);
    assert_eq!(bin["lost_s"].as_f64(), Some(72.0));
    assert_eq!(bin["longest_s"].as_f64(), Some(65.0));
    assert_eq!(bin["long_losses"], 1);
    assert_eq!(bin["nights"], 2);
    let repeats = result["repeats"].as_array().unwrap();
    assert_eq!(repeats.len(), 1);
    assert_eq!(repeats[0]["id"], 1);
    assert_eq!(repeats[0]["count"], 3);
    assert_eq!(repeats[0]["spread_deg"].as_f64(), Some(24.0));
    assert_eq!(repeats[0]["lost_s"].as_f64(), Some(72.0));
    assert_eq!(repeats[0]["bins"].as_array().unwrap().len(), 1);
    assert_eq!(repeats[0]["losses"][0]["night"], "2026-12-07");
    assert_eq!(repeats[0]["losses"][2]["night"], "2026-12-08");
    assert_eq!(result["nights"][0]["losses"][0]["group"], 1);
    assert_eq!(result["nights"][0]["losses"][1]["group"], 1);
    assert_eq!(result["nights"][0]["losses"][2]["counted"], false);
    assert!(result["nights"][0]["losses"][2]["group"].is_null());
    assert_eq!(result["nights"][1]["losses"][0]["group"], 1);
    for format in ["json", "text"] {
        let ordered = success(format, &inputs, &[]);
        assert_eq!(ordered, success(format, &inputs, &[]));
        assert_eq!(
            ordered,
            success(format, &[(&second, ""), (&first, "")], &[])
        );
        private(&ordered);
    }
    let text = success("text", &inputs, &[]);
    let sections = [
        "よく使う区画",
        "同じ向きの喪失の組",
        "区画ごとの喪失",
        "\n地図\n",
    ]
    .map(|section| text.find(section).unwrap());
    assert!(sections.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(text.contains("地図の違う夜の喪失も、同じ向きの組に含めます。"));
    assert!(text.contains("2026-12-07\t2026-12-08"));
    assert!(text.contains("組 1 3 回 合計 72.0 秒 最長 65.0 秒 向きの最大差 24.0°"));
    assert!(text.contains("2026-12-08 喪失 1 2026-12-08 20:00:01.000"));
    let steamvr = ",steamvr=0:0:1";
    assert!(
        !success("text", &[(&first, steamvr), (&second, steamvr)], &[]).contains("地図の違う夜")
    );

    let config = scratch.0.join("config.toml");
    fs::write(
        &config,
        "[facing]\nnear_deg = 5\nlong_loss_s = 3\ntop_bins = 1\n",
    )
    .unwrap();
    let config = config.to_str().unwrap();
    let custom: Value =
        serde_json::from_str(&success("json", &inputs, &["--config", config])).unwrap();
    assert!(custom["repeats"].as_array().unwrap().is_empty());
    assert_eq!(custom["loss_bins"][0]["long_losses"], 3);
    assert_eq!(custom["top_bins"].as_array().unwrap().len(), 1);
    assert_eq!(custom["config"]["facing.near_deg"].as_f64(), Some(5.0));
}

#[test]
fn top_ten_bins_keep_night_columns_and_zero_for_an_absent_night() {
    let scratch = Scratch::new();
    let mut first = Csv::new(7, 20 * 3600 * 1000);
    // Eleven occupied bins with 12, 11, ... 2 seconds; the last is omitted.
    for index in 0..11 {
        first.tracked((12 - index) * 10, 5.0 + index as f64 * 30.0, 100);
    }
    first.row(200, 305.0, 0.0, 100);
    let first = scratch.bundle("first", &first.text);
    let mut second = Csv::new(8, 20 * 3600 * 1000);
    second.tracked(100, 5.0, 200);
    second.row(200, 5.0, 0.0, 200);
    let second = scratch.bundle("second", &second.text);
    let result = report(&[(&first, ""), (&second, "")]);
    let bins = result["top_bins"].as_array().unwrap();
    assert_eq!(bins.len(), 10);
    assert_eq!(bins[0]["heading"].as_f64(), Some(0.0));
    assert_eq!(bins[0]["tracking_s"].as_f64(), Some(22.0));
    assert_eq!(
        bins[0]["by_night"][0]["inlier_median"].as_f64(),
        Some(100.0)
    );
    assert_eq!(
        bins[0]["by_night"][1]["inlier_median"].as_f64(),
        Some(200.0)
    );
    assert_eq!(bins[1]["heading"].as_f64(), Some(30.0));
    assert_eq!(bins[1]["by_night"][0]["tracking_s"].as_f64(), Some(11.0));
    assert_eq!(bins[1]["by_night"][1]["night"], "2026-12-08");
    assert_eq!(bins[1]["by_night"][1]["tracking_s"].as_f64(), Some(0.0));
    assert!(bins[1]["by_night"][1]["inlier_median"].is_null());
    assert!(
        bins.iter()
            .all(|bin| bin["heading"].as_f64() != Some(300.0))
    );
    let text = success("text", &[(&first, ""), (&second, "")], &[]);
    assert!(text.contains("区画\t2026-12-07\t2026-12-08"));
    assert!(text.contains("100.0 / 11.0 秒\t— / 0.0 秒"));
    assert!(!text.contains("水平 300〜330°"));
}

fn map_load(id: &str, kf: u64, at: &str) -> String {
    format!(
        "[LoadMapsInMultiMap] map id:{id}, kf:{kf}, mp:905, t:12-01 19:00:00.000, last_t:{at}\n"
    )
}

fn map_save(id: &str, kf: u64) -> String {
    format!(
        "[SaveMapsInMultiMap] id:{id}, kf:{kf}, mp:912, t:12-01 19:00:00.000, last_t:12-07 12:00:00.000, order:1\n"
    )
}

#[test]
fn slam_maps_use_shared_aliases_per_record_deltas_and_input_last_night_fallback() {
    let scratch = Scratch::new();
    let mut first = Csv::new(7, (12 * 3600 - 2) * 1000);
    first.tracked(40, 77.777, 100);
    first.row(200, 77.777, 0.0, 100);
    let first = scratch.bundle("private-hdlog/tracking_log", &first.text);
    let slam_first = format!(
        "{}{}[INFO] Saving Room Setup\n{}{}",
        map_load("0-9876", 120, "12-07 11:59:58.000"),
        map_save("0-9876", 123),
        map_load("excluded-private-map", 999, "12-07 11:59:57.000"),
        map_save("other-private-map", 9),
    );
    fs::write(first.join("slam.log.1"), &slam_first).unwrap();
    let mut second = Csv::new(8, 20 * 3600 * 1000);
    second.tracked(2, 5.0, 100);
    second.row(200, 5.0, 0.0, 100);
    let second = scratch.bundle("second", &second.text);
    let slam_second = format!(
        "{}{}",
        map_load("0-9876", 124, "12-08 20:00:00.000"),
        map_save("0-9876", 122)
    );
    fs::write(second.join("slam.log"), &slam_second).unwrap();
    let mut third = Csv::new(9, 20 * 3600 * 1000);
    third.tracked(2, 5.0, 100);
    third.row(200, 5.0, 0.0, 100);
    let third = scratch.bundle("third", &third.text);
    let hdlog = first.parent().unwrap();
    let range = ",from=2026-12-07T11:59:58";
    let inputs = [(hdlog, range), (&*second, ""), (&*third, "")];
    let result = report(&inputs);
    let nights = result["nights"].as_array().unwrap();
    assert_eq!(nights.len(), 4);
    assert_eq!(nights[0]["night"], "2026-12-06");
    assert_eq!(nights[0]["maps"].as_array().unwrap().len(), 1);
    let loaded = &nights[0]["maps"][0];
    assert_eq!(loaded["map"], "MAP-A");
    assert_eq!(loaded["kf_loaded"], 120);
    assert_eq!(loaded["kf_saved"], 123);
    assert_eq!(loaded["kf_change"], 3);
    assert_eq!(loaded["mp_loaded"], 905);
    assert_eq!(loaded["mp_saved"], 912);
    assert_eq!(nights[1]["night"], "2026-12-07");
    assert_eq!(nights[1]["maps"].as_array().unwrap().len(), 1);
    let saved = &nights[1]["maps"][0];
    assert!(saved["kf_loaded"].is_null());
    assert_eq!(saved["kf_saved"], 9);
    assert!(saved["kf_change"].is_null());
    assert_eq!(nights[2]["maps"][0]["map"], "MAP-A");
    assert_eq!(nights[2]["maps"][0]["kf_change"], -2);
    assert!(nights[3]["maps"].as_array().unwrap().is_empty());
    for format in ["json", "text"] {
        let output = success(format, &inputs, &[]);
        assert_eq!(
            output,
            success(format, &[(&third, ""), (&second, ""), (hdlog, range)], &[])
        );
        assert_eq!(output, success(format, &inputs, &[]));
        private(&output);
        assert!(!output.contains("excluded-private-map"));
        assert!(!output.contains("999"));
    }
    let text = success("text", &inputs, &[]);
    assert!(text.contains("2026-12-06 MAP-A キーフレーム 120 → 123"));
    assert!(text.contains("2026-12-08 MAP-A キーフレーム 124 → 122"));
    assert!(text.contains("2026-12-09 記録なし"));
    let corrected: Value = serde_json::from_str(&success(
        "json",
        &[(hdlog, ",from=2026-12-07T12:00:01,to=2026-12-07T12:00:08")],
        &["--clock-offset-s", "3", "--utc-offset", "+09:00"],
    ))
    .unwrap();
    assert_eq!(corrected["nights"].as_array().unwrap().len(), 1);
    assert_eq!(corrected["nights"][0]["night"], "2026-12-07");
    assert_eq!(corrected["nights"][0]["maps"].as_array().unwrap().len(), 2);
    assert_eq!(corrected["nights"][0]["maps"][0]["map"], "MAP-A");
    assert_eq!(corrected["nights"][0]["maps"][0]["kf_change"], 3);
    assert_eq!(corrected["inputs"][0]["first"], "2026-12-07 12:00:01.000");
    assert_eq!(
        fs::read_to_string(first.join("slam.log.1")).unwrap(),
        slam_first
    );
    assert_eq!(
        fs::read_to_string(second.join("slam.log")).unwrap(),
        slam_second
    );
}

#[test]
fn neighboring_bins_repeat_and_a_held_only_loss_keeps_null_height() {
    let scratch = Scratch::new();
    let make = |day, heading, elev, before| {
        let mut csv = Csv::new(day, 20 * 3600 * 1000);
        for _ in 0..before {
            csv.row(200, heading, elev, 100);
            csv.millis += 100;
        }
        for _ in 0..30 {
            csv.row(301, heading, elev, 0);
            csv.millis += 100;
        }
        csv.row(200, heading, elev, 100);
        csv.text
    };
    let first = scratch.bundle("first", &make(7, 29.9, 14.9, 10));
    let second = scratch.bundle("second", &make(8, 30.1, 15.1, 1));
    let result = report(&[(&first, ""), (&second, "")]);
    let first = &result["nights"][0]["losses"][0];
    let second = &result["nights"][1]["losses"][0];
    assert_eq!(first["pre"]["heading"].as_f64(), Some(0.0));
    assert_eq!(first["pre"]["elev"].as_f64(), Some(0.0));
    assert!(second["pre"].is_null());
    assert_eq!(second["held"]["heading"].as_f64(), Some(30.0));
    assert_eq!(second["held"]["elev"].as_f64(), Some(15.0));
    assert_eq!(second["dir_from"], "held");
    assert!(second["height_m"].is_null());
    assert_eq!(second["counted"], true);
    let bins = result["loss_bins"].as_array().unwrap();
    assert_eq!(bins.len(), 2);
    assert!(
        bins.iter()
            .any(|bin| bin["height_m"].is_null() && bin["losses"] == 1)
    );
    assert_eq!(result["repeats"].as_array().unwrap().len(), 1);
    assert_eq!(result["repeats"][0]["count"], 2);
    assert_eq!(result["repeats"][0]["spread_deg"].as_f64(), Some(0.3));
    assert_eq!(result["repeats"][0]["bins"].as_array().unwrap().len(), 2);
    assert_eq!(first["group"], 1);
    assert_eq!(second["group"], 1);
}

#[test]
fn map_keyframe_differences_are_exact_json_integer_tokens_at_u64_limits() {
    let scratch = Scratch::new();
    let mut csv = Csv::new(7, 20 * 3600 * 1000);
    csv.tracked(2, 5.0, 100);
    csv.row(200, 5.0, 0.0, 100);
    for (index, loaded, saved, expected) in [
        (0, u64::MAX, 0, "-18446744073709551615"),
        (1, 0, u64::MAX, "18446744073709551615"),
        (2, 120, 123, "3"),
        (3, 124, 122, "-2"),
    ] {
        let input = scratch.bundle(&format!("counts-{index}"), &csv.text);
        fs::write(
            input.join("slam.log"),
            format!(
                "{}{}",
                map_load("0-9876", loaded, "12-07 20:00:00.000"),
                map_save("0-9876", saved),
            ),
        )
        .unwrap();
        let output = success("json", &[(&input, "")], &[]);
        let token = output
            .lines()
            .find(|line| line.contains("\"kf_change\":"))
            .unwrap()
            .trim()
            .trim_end_matches(',');
        assert_eq!(token, format!("\"kf_change\": {expected}"));
        if let Ok(change) = expected.parse::<i64>() {
            let parsed: Value = serde_json::from_str(&output).unwrap();
            assert_eq!(
                parsed["nights"][0]["maps"],
                serde_json::json!([{
                    "map": "MAP-A",
                    "map_created": "2026-12-01 19:00:00.000",
                    "kf_loaded": loaded,
                    "kf_saved": saved,
                    "kf_change": change,
                    "mp_loaded": 905,
                    "mp_saved": 912,
                }]),
            );
        }
        private(&output);
    }
}
