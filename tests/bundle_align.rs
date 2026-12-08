use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Cursor;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use flate2::{Compression, write::GzEncoder};
use openut_core::time::{LogDate, LogTime, UtcOffset};
use openut_dongle::anonymize::anonymize_recording;
use openut_dongle::record::{Device, EndReason, Header, Mode, RawReport, Record, RecordWriter};
use serde_json::Value;

// Locally administered synthetic address, never used by real hardware.
const ADDRESS: [u8; 6] = [0x02, 0xe1, 0xc2, 0xd3, 0xb4, 0xa5];
const SHIFT_MS: i64 = 1_700;
const BASELINE_M: f64 = 60.123;
const PRIVATE_NOTICE: &str = "LK7_SYNTHETIC_PRIVATE_SERIAL";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "openut-align-private-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn write(&self, name: &str, data: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, data).unwrap();
        path
    }

    fn snapshot(&self) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
        fn visit(root: &Path, folder: &Path, out: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                let relative = path.strip_prefix(root).unwrap().to_path_buf();
                if path.is_dir() {
                    out.insert(relative, None);
                    visit(root, &path, out);
                } else {
                    out.insert(relative, Some(fs::read(path).unwrap()));
                }
            }
        }
        let mut out = BTreeMap::new();
        visit(&self.0, &self.0, &mut out);
        out
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Fixture {
    raw: PathBuf,
    shared: PathBuf,
    bundle: PathBuf,
    shared_bytes: Vec<u8>,
}

fn start_ms() -> i64 {
    LogTime::from_local(
        LogDate {
            year: 2026,
            month: 12,
            day: 3,
        },
        1,
        0,
        0,
        0,
        UtcOffset(0),
    )
    .unwrap()
    .0
}

fn random(state: &mut u64) -> u32 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    (*state >> 32) as u32
}

fn tracker_report(ms: i64, kind: u16, payload: &[u8]) -> Record {
    let mut bytes = vec![0x28, 0, 0];
    bytes.extend(ADDRESS);
    bytes.extend(kind.to_le_bytes());
    bytes.push(u8::try_from(payload.len()).unwrap());
    bytes.extend(payload);
    input(ms, bytes)
}

fn input(ms: i64, bytes: Vec<u8>) -> Record {
    Record::Input(RawReport {
        mono_us: u64::try_from(ms).unwrap() * 1_000,
        wall_ms: start_ms() + ms,
        bytes,
    })
}

fn pose(x: f64, half_w: u16, status: u8, tail: &[u8]) -> Vec<u8> {
    let mut payload = vec![0; 37];
    payload[2..6].copy_from_slice(&(x as f32).to_le_bytes());
    payload[20..22].copy_from_slice(&half_w.to_le_bytes());
    payload[36] = status;
    payload.extend(tail);
    payload
}

fn fixture(scratch: &Scratch, seconds: i64, with_loss: bool, correlated_tail: bool) -> Fixture {
    let header = Header {
        tool: "LK7_SYNTHETIC_PRIVATE_TOOL".to_owned(),
        mode: Mode::Record,
        started_wall_ms: start_ms(),
        device: Device {
            vid: 0x0bb4,
            pid: 0x06a3,
            interface: 0,
            usage_page: 0xff00,
            usage: 1,
        },
        server_running_at_start: true,
        anonymized: false,
    };
    let mut writer = RecordWriter::new(Vec::new(), &header).unwrap();
    let mut csv =
        "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier\n".to_owned();
    let mut motion_seed = 0x0713_0405_1607_0809;
    let mut byte_seed = 0x8817_a4b3_92e1_601f;
    let mut x = BASELINE_M;
    let mut step_m = 0.0;
    let mut reports = 0;
    for ms in (0..=seconds * 1_000).step_by(40) {
        if ms % 200 == 0 {
            let number = random(&mut motion_seed);
            step_m = (0.002 + f64::from(number % 200) / 10_000.0)
                * if number & 0x8000_0000 == 0 { -1.0 } else { 1.0 };
        }
        x += step_m;
        let lost = with_loss && (15_000..16_000).contains(&ms);
        let current_x = if with_loss && ms == 14_880 {
            BASELINE_M
        } else {
            x
        };
        let second = (ms + SHIFT_MS) / 1_000;
        let inlier = 2 * ((second * 37 + 13) % 200);
        csv.push_str(&format!(
            "{},{},{:.6},0,0,{inlier}\n",
            LogTime(start_ms() + ms + SHIFT_MS),
            if lost { 301 } else { 200 },
            current_x * 1_000.0,
        ));
        // The 40 ms fit grid cannot represent 1.7 seconds exactly. Keep normal
        // raw poses outside both loss edges so fit rounding cannot add a third.
        let loss_guard = with_loss && (14_920..16_080).contains(&ms);
        if !loss_guard || ms == 15_080 || ms == 15_160 {
            let (position, half_w) = if ms == 15_080 && with_loss {
                (-101.0, 0x3c00)
            } else if ms == 15_160 && with_loss {
                (10.0, 0x3800)
            } else {
                (current_x, 0x3c00)
            };
            let mut tail: Vec<_> = (0..13).map(|_| random(&mut byte_seed) as u8).collect();
            if correlated_tail {
                tail[40 - 37] = u8::try_from(inlier / 2).unwrap();
            }
            let status = if ms % 1_000 == 0 { 0x12 } else { 2 };
            let mut payload = pose(position, half_w, status, &tail);
            payload[0] = (ms / 40) as u8;
            writer
                .write_record(&tracker_report(ms, 0x0110, &payload))
                .unwrap();
            reports += 1;
            if ms == 0 {
                writer
                    .write_record(&tracker_report(
                        ms,
                        0x0101,
                        format!("NADS{PRIVATE_NOTICE}").as_bytes(),
                    ))
                    .unwrap();
                reports += 1;
            }
            if correlated_tail {
                let mut bytes = vec![0x29, 16, 0, 0];
                bytes.extend((0..12).map(|_| random(&mut byte_seed) as u8));
                writer.write_record(&input(ms, bytes)).unwrap();
                reports += 1;
            }
        }
    }
    writer
        .write_record(&Record::Footer {
            mono_us: u64::try_from(seconds).unwrap() * 1_000_000,
            wall_ms: Some(start_ms() + seconds * 1_000),
            reports,
            malformed: 0,
            estimated_lost: None,
            dropped_reports: Some(0),
            reason: EndReason::Duration,
            time_reversed: 0,
        })
        .unwrap();
    let raw = writer.into_inner();
    let shared = anonymize_recording(Cursor::new(&raw), None).unwrap();
    let shared_bytes = shared.as_bytes().to_vec();
    Fixture {
        raw: scratch.write("private-recording/raw.jsonl", raw),
        shared: scratch.write("private-recording/shared.jsonl", &shared_bytes),
        bundle: scratch
            .write("private-tracker/tracking_log/debug.csv", csv)
            .parent()
            .unwrap()
            .to_path_buf(),
        shared_bytes,
    }
}

fn run(
    scratch: &Scratch,
    mode: Option<&str>,
    record: &Path,
    bundle: &Path,
    extra: &[&str],
) -> Output {
    let before = scratch.snapshot();
    let mut command = Command::new(env!("CARGO_BIN_EXE_openut"));
    command.current_dir(&scratch.0).args(["bundle", "align"]);
    if let Some(mode) = mode {
        command.arg(mode);
    }
    command
        .args(["--tracker", "A"])
        .arg(record)
        .arg(bundle)
        .args(["--date", "2026-12-03", "--utc-offset", "+00:00"])
        .args(extra)
        .env("APPDATA", scratch.0.join("private-profile"))
        .env("LOCALAPPDATA", scratch.0.join("private-profile"));
    let output = command.output().unwrap();
    assert_eq!(
        scratch.snapshot(),
        before,
        "offline alignment must not write any files or directories"
    );
    output
}

fn safe_text(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let text = String::from_utf8(output.stdout).unwrap();
    for private in [
        "private-",
        "LK7_SYNTHETIC_PRIVATE",
        "02e1c2d3b4a5",
        "e1c2d3b4a5",
        "4c4b375f53594e5448455449435f50524956415445",
        "60.123",
        "60123",
        "debug.csv",
        "raw.jsonl",
    ] {
        assert!(
            !text.contains(private),
            "private fixture marker escaped: {private}"
        );
    }
    text
}

fn json_output(scratch: &Scratch, mode: Option<&str>, record: &Path, bundle: &Path) -> Value {
    json_output_extra(scratch, mode, record, bundle, &[])
}

fn json_output_extra(
    scratch: &Scratch,
    mode: Option<&str>,
    record: &Path,
    bundle: &Path,
    extra: &[&str],
) -> Value {
    let mut args = vec!["--format", "json"];
    args.extend_from_slice(extra);
    serde_json::from_str(&safe_text(run(scratch, mode, record, bundle, &args))).unwrap()
}

fn assert_only_display_times_shift(original: &Value, shifted: &Value, fields: &[&str]) {
    let mut normalized = shifted.clone();
    let before = original["rows"].as_array().unwrap();
    let after = normalized["rows"].as_array_mut().unwrap();
    assert_eq!(after.len(), before.len());
    let config = openut_bundle::TimeConfig {
        date: openut_bundle::Date::new(2026, 12, 3).unwrap(),
        utc_offset_minutes: 0,
    };
    for (before, after) in before.iter().zip(after) {
        for &field in fields {
            let first = openut_bundle::TimeParser::new(config)
                .parse(before[field].as_str().unwrap())
                .unwrap();
            let second = openut_bundle::TimeParser::new(config)
                .parse(after[field].as_str().unwrap())
                .unwrap();
            assert_eq!(second.micros - first.micros, 10_000_000);
            after[field] = before[field].clone();
        }
    }
    assert_eq!(
        &normalized, original,
        "display offsets must not change fitting or aggregate values"
    );
}

fn keys(value: &Value) -> BTreeSet<&str> {
    value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect()
}

fn assert_envelope(value: &Value, mode: &str) {
    assert_eq!(
        keys(value),
        BTreeSet::from([
            "mode",
            "offset_s",
            "paired_displacements",
            "squared_error",
            "rows"
        ])
    );
    assert_eq!(value["mode"], mode);
    assert!((value["offset_s"].as_f64().unwrap() - 1.7).abs() <= 0.040_001);
    assert!(value["paired_displacements"].as_u64().unwrap() > 20);
    assert!(value["squared_error"].as_f64().unwrap().is_finite());
}

#[test]
fn exported_recording_aligns_a_real_one_point_seven_second_shift_and_exposes_only_public_columns() {
    let scratch = Scratch::new();
    let input = fixture(&scratch, 50, false, false);
    let report = json_output(&scratch, None, &input.shared, &input.bundle);
    assert_envelope(&report, "public");
    let rows = report["rows"].as_array().unwrap();
    assert!(rows.len() > 20);
    let expected = BTreeSet::from([
        "at",
        "dongle_states",
        "dongle_last_state",
        "high_flag_poses",
        "dongle_distance_m",
        "omitted",
        "bundle_statuses",
        "imu_distance_m",
        "inlier_median",
    ]);
    for row in rows {
        assert_eq!(keys(row), expected);
        // The exported fixture has one raw 0x12 (18) per aligned second.
        // Its high bit contributes one pose, while the status stays 2.
        assert_eq!(row["dongle_states"], serde_json::json!([2]));
        assert_eq!(row["dongle_last_state"], 2);
        assert_eq!(row["high_flag_poses"], 1);
    }
    assert!(
        rows.iter()
            .any(|row| row["dongle_distance_m"].is_number() && row["imu_distance_m"].is_number())
    );
    assert!(rows.iter().any(|row| row["inlier_median"].is_number()));
    let shifted = json_output_extra(
        &scratch,
        None,
        &input.shared,
        &input.bundle,
        &["--clock-offset-s", "10"],
    );
    assert_only_display_times_shift(&report, &shifted, &["at"]);
    let default = safe_text(run(&scratch, None, &input.shared, &input.bundle, &[]));
    let explicit = safe_text(run(
        &scratch,
        None,
        &input.shared,
        &input.bundle,
        &["--format", "text"],
    ));
    assert!(!default.is_empty());
    assert_eq!(
        default, explicit,
        "the default format must be the readable table"
    );
}

#[test]
fn alignment_accepts_gzip_and_session_folders_using_the_shared_recording_reader() {
    let scratch = Scratch::new();
    let input = fixture(&scratch, 35, false, false);
    let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
    gzip.write_all(&input.shared_bytes).unwrap();
    let compressed = scratch.write("shared.jsonl.gz", gzip.finish().unwrap());
    let session = scratch.0.join("20260101-000000");
    fs::create_dir(&session).unwrap();
    scratch.write(
        "20260101-000000/20260101-000000-002.jsonl",
        &input.shared_bytes,
    );
    let expected = json_output(&scratch, None, &input.shared, &input.bundle);
    for recording in [&compressed, &session] {
        assert_eq!(
            json_output(&scratch, None, recording, &input.bundle),
            expected
        );
    }
}

#[test]
fn input_modes_are_rejected_before_reading_the_bundle_and_cannot_create_output_files() {
    let scratch = Scratch::new();
    let input = fixture(&scratch, 10, false, false);
    let absent = scratch.0.join("private-absent-bundle");
    for (mode, record, expected) in [
        (
            None,
            &input.raw,
            "通常の照合には匿名化した書き出しを指定してください。",
        ),
        (
            Some("--raw-correlate"),
            &input.shared,
            "この集計には匿名化前の元の記録を指定してください。",
        ),
        (
            Some("--raw-range"),
            &input.shared,
            "この集計には匿名化前の元の記録を指定してください。",
        ),
    ] {
        let output = run(&scratch, mode, record, &absent, &[]);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains(expected), "{error}");
        assert!(!error.contains("private-"));
    }
    for extra in [vec!["--raw-range"], vec!["--out", "private-output.json"]] {
        let output = run(
            &scratch,
            Some("--raw-correlate"),
            &input.raw,
            &input.bundle,
            &extra,
        );
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn actual_export_combines_two_check_failures_while_raw_range_separates_checks_and_uses_a_nonzero_baseline()
 {
    let scratch = Scratch::new();
    let input = fixture(&scratch, 50, true, false);
    let exported: Vec<Value> = std::str::from_utf8(&input.shared_bytes)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let omissions: Vec<_> = exported
        .iter()
        .filter(|row| row["type"] == "omitted")
        .collect();
    assert_eq!(
        omissions.len(),
        2,
        "both invalid poses must pass through the actual exporter"
    );
    for row in omissions {
        assert_eq!(row["report_type"], 0x28);
        assert_eq!(row["tracker"], "A");
        assert_eq!(row["reason"], "check_failed");
    }
    let public = json_output(&scratch, None, &input.shared, &input.bundle);
    assert_envelope(&public, "public");
    let rows = public["rows"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| row["omitted"].as_u64().unwrap())
            .sum::<u64>(),
        2
    );
    assert!(rows.iter().any(|row| row["omitted"] == 2));
    assert!(
        rows.iter()
            .all(|row| row.get("reason").is_none() && row.get("rotation").is_none())
    );
    let range = json_output(&scratch, Some("--raw-range"), &input.raw, &input.bundle);
    assert_envelope(&range, "raw_range");
    let ranges = range["rows"].as_array().unwrap();
    assert_eq!(ranges.len(), 1);
    let row = &ranges[0];
    assert_eq!(
        keys(row),
        BTreeSet::from([
            "loss",
            "session",
            "start",
            "end",
            "poses",
            "max_distance_m",
            "end_distance_m",
            "over_100m",
            "rotation",
            "other"
        ])
    );
    assert_eq!(row["poses"], 2, "offset={} range={row}", range["offset_s"]);
    assert_eq!(row["over_100m"], 1);
    assert_eq!(row["rotation"], 1);
    assert_eq!(row["other"], 0);
    assert_eq!(row["max_distance_m"], 161.1);
    assert_eq!(row["end_distance_m"], 50.1);
    let shifted = json_output_extra(
        &scratch,
        Some("--raw-range"),
        &input.raw,
        &input.bundle,
        &["--clock-offset-s", "10"],
    );
    assert_only_display_times_shift(&range, &shifted, &["start", "end"]);
    assert!(
        !safe_text(run(
            &scratch,
            Some("--raw-range"),
            &input.raw,
            &input.bundle,
            &[]
        ))
        .is_empty()
    );
}

#[test]
fn raw_correlations_find_byte_forty_without_exposing_samples_or_writing_intermediate_files() {
    let scratch = Scratch::new();
    let input = fixture(&scratch, 180, false, true);
    let report = json_output(&scratch, Some("--raw-correlate"), &input.raw, &input.bundle);
    assert_envelope(&report, "raw_correlate");
    let rows = report["rows"].as_array().unwrap();
    assert!(rows.iter().any(|row| row["source"] == "report29"));
    let signal = rows
        .iter()
        .find(|row| row["source"] == "pose" && row["offset"] == 40)
        .unwrap();
    assert!(signal["correlation"].as_f64().unwrap() >= 0.9);
    assert!(signal["pairs"].as_u64().unwrap() >= 150);
    assert!(signal["distinct_values"].as_u64().unwrap() > 100);
    for row in rows {
        assert_eq!(
            keys(row),
            BTreeSet::from([
                "source",
                "offset",
                "correlation",
                "pairs",
                "distinct_values"
            ])
        );
        if row["source"] == "pose" && row["offset"] == 40 {
            continue;
        }
        if let Some(correlation) = row["correlation"].as_f64() {
            assert!(
                correlation.abs() < 0.3,
                "independent seeded bytes must not track inlier: {row}"
            );
        }
    }
    assert!(
        !safe_text(run(
            &scratch,
            Some("--raw-correlate"),
            &input.raw,
            &input.bundle,
            &[]
        ))
        .is_empty()
    );
}
