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
            "facing-private-{}-{}",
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

fn csv(rows: &[(&str, u32, f64)]) -> String {
    let mut csv = HEADER.to_owned();
    for (time, status, yaw) in rows {
        writeln!(
            csv,
            "12-07 {time},{status},123.456,450,654.321,100,{yaw},110,0,synthetic-serial-marker"
        )
        .unwrap();
    }
    csv
}

fn run(format: &str, inputs: &[(&Path, &str)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_openut"));
    command.args([
        "bundle",
        "facing",
        "--tracker",
        "host",
        "--date",
        "2026-12-07",
        "--format",
        format,
    ]);
    for (folder, suffix) in inputs {
        let mut argument = folder.as_os_str().to_os_string();
        argument.push(suffix);
        command.arg(argument);
    }
    command.output().unwrap()
}

fn success(format: &str, inputs: &[(&Path, &str)]) -> String {
    let output = run(format, inputs);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    String::from_utf8(output.stdout).unwrap()
}

fn report(inputs: &[(&Path, &str)]) -> Value {
    serde_json::from_str(&success("json", inputs)).unwrap()
}

fn error(inputs: &[(&Path, &str)]) -> String {
    let output = run("json", inputs);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let message = String::from_utf8(output.stderr).unwrap();
    assert!(!message.is_empty());
    assert!(!message.contains("facing-private-"));
    message
}

#[test]
fn steamvr_rotates_through_zero_and_transforms_height() {
    let scratch = Scratch::new();
    let map_csv = csv(&[
        ("20:00:00.000", 200, -5.0),
        ("20:00:00.200", 200, -5.0),
    ]);
    let other_csv = csv(&[
        ("21:00:00.000", 200, -5.0),
        ("21:00:00.200", 200, -5.0),
    ]);
    let map = scratch.bundle("facing-private-map", &map_csv);
    let other = scratch.bundle("facing-private-other", &other_csv);
    let map_report = report(&[(&map, "")]);
    assert_eq!(map_report["reference"]["frame"], "map");
    assert_eq!(map_report["reference"]["euler_verified"], false);
    let before = &map_report["nights"][0]["bins"][0];
    assert_eq!(before["heading"].as_f64(), Some(0.0));
    assert_eq!(before["elev"].as_f64(), Some(15.0));
    assert_eq!(before["height_m"].as_f64(), Some(0.0));

    let steamvr = ",steamvr=8:0.1:0.98";
    let steamvr_report = report(&[(&map, steamvr), (&other, steamvr)]);
    assert_eq!(steamvr_report["reference"]["frame"], "steamvr");
    let after = &steamvr_report["nights"][0]["bins"][0];
    assert_eq!(after["heading"].as_f64(), Some(330.0));
    assert_eq!(after["elev"], before["elev"]);
    assert_eq!(after["height_m"].as_f64(), Some(0.5));
    error(&[(&map, steamvr), (&other, "")]);
}

#[test]
fn noon_splits_tracking_time_but_keeps_rows_and_loss_starts_in_their_nights() {
    let scratch = Scratch::new();
    let cross_noon = scratch.bundle(
        "facing-private-noon",
        &csv(&[
            ("11:59:59.900", 200, -5.0),
            ("12:00:00.100", 301, -5.0),
            ("12:00:03.100", 200, -65.0),
        ]),
    );
    let result = report(&[(&cross_noon, "")]);
    let nights = result["nights"].as_array().unwrap();
    assert_eq!(nights.len(), 2);
    assert_eq!(nights[0]["night"], "2026-12-06");
    assert_eq!(nights[1]["night"], "2026-12-07");
    for (night, rows) in nights.iter().zip([1, 0]) {
        assert_eq!(night["tracking_s"].as_f64(), Some(0.1));
        assert_eq!(night["binned_s"].as_f64(), Some(0.1));
        let bin = &night["bins"][0];
        assert_eq!(bin["heading"].as_f64(), Some(0.0));
        assert_eq!(bin["rows"].as_u64(), Some(rows));
        assert_eq!(bin["tracking_s"].as_f64(), Some(0.1));
        assert!(bin["inlier_median"].is_null());
        assert!(bin["inlier_p10"].is_null());
    }

    let noon_loss = scratch.bundle(
        "facing-private-loss-noon",
        &csv(&[
            ("11:59:58.000", 200, -5.0),
            ("11:59:59.000", 301, -5.0),
            ("12:00:02.000", 200, -65.0),
        ]),
    );
    let result = report(&[(&noon_loss, "")]);
    let nights = result["nights"].as_array().unwrap();
    assert_eq!(nights[0]["night"], "2026-12-06");
    let losses = nights[0]["losses"].as_array().unwrap();
    assert_eq!(losses.len(), 1);
    assert_eq!(losses[0]["start"], "2026-12-07 11:59:59.000");
    assert_eq!(nights[1]["night"], "2026-12-07");
    assert!(nights[1]["losses"].as_array().unwrap().is_empty());
}

#[test]
fn limits_clip_durations_and_exclude_loss_starts_and_overlaps() {
    let scratch = Scratch::new();
    let path = scratch.bundle(
        "facing-private-limits",
        &csv(&[
            ("20:00:02.900", 200, -5.0),
            ("20:00:03.000", 301, -5.0),
            ("20:00:05.100", 200, -5.0),
            ("20:00:05.300", 200, -5.0),
            ("20:00:09.900", 200, -5.0),
            ("20:00:10.100", 200, -5.0),
            ("20:00:10.300", 200, -5.0),
        ]),
    );
    let limits = ",from=2026-12-07T20:00:05,to=2026-12-07T20:00:10";
    let result = report(&[(&path, limits)]);
    let night = &result["nights"][0];
    assert_eq!(night["tracking_s"].as_f64(), Some(0.6));
    assert_eq!(night["bins"][0]["tracking_s"].as_f64(), Some(0.6));
    assert_eq!(night["bins"][0]["rows"].as_u64(), Some(3));
    assert!(night["losses"].as_array().unwrap().is_empty());

    let later = ",from=2026-12-07T20:00:10";
    let disjoint = report(&[(&path, limits), (&path, later)]);
    assert_eq!(disjoint["nights"][0]["bins"][0]["rows"].as_u64(), Some(5));
    error(&[(&path, limits), (&path, limits)]);
}

#[test]
fn reports_are_private_repeatable_and_leave_the_bundle_unchanged() {
    let scratch = Scratch::new();
    let input = csv(&[
        ("21:00:00.000", 200, -77.777),
        ("21:00:00.200", 200, -77.777),
    ]);
    let path = scratch.bundle("facing-private-input", &input);
    for format in ["json", "text"] {
        let output = success(format, &[(&path, "")]);
        assert!(!output.trim().is_empty());
        assert_eq!(output, success(format, &[(&path, "")]));
        for private in [
            "facing-private-",
            "debug.csv",
            "synthetic-serial-marker",
            "123.456",
            "654.321",
            "77.777",
        ] {
            assert!(!output.contains(private), "leaked {private}");
        }
    }
    assert_eq!(fs::read_to_string(path.join("debug.csv")).unwrap(), input);
    assert_eq!(fs::read_dir(path).unwrap().count(), 1);
}

#[test]
fn missing_rotation_columns_fail_without_revealing_the_bundle_path() {
    let scratch = Scratch::new();
    let content = csv(&[("21:00:00.000", 200, -5.0)]).replace("IMU_Roll", "Other");
    let path = scratch.bundle("facing-private-header", &content);
    error(&[(&path, "")]);
}
