use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use flate2::{Compression, write::GzEncoder};
use openut_core::time::{LogDate, LogTime, UtcOffset};
use openut_dongle::anonymize::anonymize_recording;
use openut_dongle::record::{Device, EndReason, Header, Mode, RawReport, Record, RecordWriter};
use serde_json::Value;

// Locally administered synthetic address; the tests never open hardware.
const ADDRESS: [u8; 6] = [0x02, 0xe7, 0xc5, 0xa3, 0x91, 0x6f];
const DEFAULT_EULER: &str = "Y+yaw,X+pitch,Z+roll";
const PRIVATE_MARKER: &str = "BM1_SYNTHETIC_PRIVATE_MARKER";
const CSV_HEADER: &str = "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier,IMU_Yaw,IMU_Pitch,IMU_Roll\n";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "openut-orient-private-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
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

#[derive(Clone, Copy, Default)]
enum Motion {
    #[default]
    Matched,
    Fast,
    RollZero,
    Independent,
}

struct Fixture {
    raw: PathBuf,
    shared: PathBuf,
    bundle: PathBuf,
    shared_bytes: Vec<u8>,
    csv: String,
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

fn angles(seed: &mut u64) -> [f64; 3] {
    std::array::from_fn(|axis| {
        let range = if axis == 1 { 140.0 } else { 300.0 };
        range * (f64::from(random(seed)) / f64::from(u32::MAX) - 0.5)
    })
}

type Matrix = [[f64; 3]; 3];

fn multiply(a: Matrix, b: Matrix) -> Matrix {
    std::array::from_fn(|row| {
        std::array::from_fn(|column| (0..3).map(|k| a[row][k] * b[k][column]).sum())
    })
}

// The fixture uses elementary right-handed matrices and extracts a quaternion
// from the final matrix. It does not call the production Euler implementation.
fn quaternion(euler: &str, angles: [f64; 3]) -> [f64; 4] {
    let mut matrix = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for term in euler.split(',') {
        let index = match &term[2..] {
            "yaw" => 0,
            "pitch" => 1,
            "roll" => 2,
            _ => unreachable!(),
        };
        let sign = if term.as_bytes()[1] == b'+' {
            1.0
        } else {
            -1.0
        };
        let (s, c) = (sign * angles[index]).to_radians().sin_cos();
        let rotation = match term.as_bytes()[0] {
            b'X' => [[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]],
            b'Y' => [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
            b'Z' => [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]],
            _ => unreachable!(),
        };
        matrix = multiply(matrix, rotation);
    }
    let trace = matrix[0][0] + matrix[1][1] + matrix[2][2];
    if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [
            s / 4.0,
            (matrix[2][1] - matrix[1][2]) / s,
            (matrix[0][2] - matrix[2][0]) / s,
            (matrix[1][0] - matrix[0][1]) / s,
        ]
    } else {
        let i = (0..3)
            .max_by(|&a, &b| matrix[a][a].total_cmp(&matrix[b][b]))
            .unwrap();
        let j = (i + 1) % 3;
        let k = (i + 2) % 3;
        let s = (1.0 + matrix[i][i] - matrix[j][j] - matrix[k][k]).sqrt() * 2.0;
        let mut q = [0.0; 4];
        q[0] = (matrix[k][j] - matrix[j][k]) / s;
        q[i + 1] = s / 4.0;
        q[j + 1] = (matrix[j][i] + matrix[i][j]) / s;
        q[k + 1] = (matrix[k][i] + matrix[i][k]) / s;
        q
    }
}

// All fixture values are finite and no larger than one. Round to IEEE binary16
// with ties to even, including subnormal quaternion components.
fn half(value: f64) -> u16 {
    assert!(value.is_finite() && value.abs() <= 1.0);
    let sign = if value.is_sign_negative() { 0x8000 } else { 0 };
    let magnitude = value.abs();
    if magnitude < 2.0_f64.powi(-14) {
        return sign | (magnitude * 2.0_f64.powi(24)).round_ties_even() as u16;
    }
    let exponent = magnitude.log2().floor() as i32;
    let significand = (magnitude * 2.0_f64.powi(10 - exponent)).round_ties_even() as u16;
    sign | ((((exponent + 14) as u16) << 10) + significand)
}

fn tracker_report(ms: i64, kind: u16, payload: &[u8]) -> Record {
    let mut bytes = vec![0x28, 0, 0];
    bytes.extend(ADDRESS);
    bytes.extend(kind.to_le_bytes());
    bytes.push(u8::try_from(payload.len()).unwrap());
    bytes.extend(payload);
    Record::Input(RawReport {
        mono_us: u64::try_from(ms).unwrap() * 1_000,
        wall_ms: start_ms() + ms,
        bytes,
    })
}

fn pose(ms: i64, x: f64, q: [f64; 4], fast: bool) -> Vec<u8> {
    let mut payload = vec![0; 37];
    payload[0] = (ms / 40) as u8;
    payload[1] = 0x80;
    payload[2..6].copy_from_slice(&(x as f32).to_le_bytes());
    // The wire format is x, y, z, w, not the usual w, x, y, z.
    for (index, component) in [q[1], q[2], q[3], q[0]].into_iter().enumerate() {
        payload[14 + index * 2..16 + index * 2].copy_from_slice(&half(component).to_le_bytes());
    }
    if fast {
        // 1 radian/s exceeds 30 degrees/s; the source field is not degrees/s.
        payload[28..30].copy_from_slice(&half(1.0).to_le_bytes());
    }
    payload[36] = if ms % 1_000 == 0 { 0x12 } else { 2 };
    payload
}

fn fixture(scratch: &Scratch, seconds: i64, shift_ms: i64, euler: &str, motion: Motion) -> Fixture {
    let header = Header {
        tool: "BM1_SYNTHETIC_TOOL".to_owned(),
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
    let mut angle_seed = 0x0713_0405_1607_0809;
    let mut unrelated_seed = 0x8817_a4b3_92e1_601f;
    let mut motion_seed = 0x0315_0709_1123_3141;
    let mut csv_angles = [77.777, -37.25, 63.5];
    let mut recorded_angles = csv_angles;
    let mut previous_block = 0;
    let mut x = 0.123_456;
    let mut step_m = 0.0;
    let mut csv = CSV_HEADER.to_owned();
    let mut reports = 0;
    for ms in (0..=seconds * 1_000).step_by(40) {
        let block = (ms + 250) / 500;
        if block != previous_block {
            csv_angles = angles(&mut angle_seed);
            recorded_angles = angles(&mut unrelated_seed);
            previous_block = block;
        }
        if matches!(motion, Motion::RollZero) {
            csv_angles[2] = 0.0;
        }
        if ms > 0 {
            x += step_m;
        }
        if ms % 200 == 0 {
            let number = random(&mut motion_seed);
            step_m = (0.002 + f64::from(number % 200) / 10_000.0)
                * if number & 0x8000_0000 == 0 { -1.0 } else { 1.0 };
        }
        csv.push_str(&format!(
            "{},200,{:.6},0,0,100,{:.6},{:.6},{:.6}\n",
            LogTime(start_ms() + ms + shift_ms),
            x * 1_000.0,
            csv_angles[0],
            csv_angles[1],
            csv_angles[2],
        ));
        let q = quaternion(
            euler,
            if matches!(motion, Motion::Independent) {
                recorded_angles
            } else {
                csv_angles
            },
        );
        writer
            .write_record(&tracker_report(
                ms,
                0x0110,
                &pose(ms, x, q, matches!(motion, Motion::Fast) && ms < 20_000),
            ))
            .unwrap();
        reports += 1;
        if ms == 0 {
            writer
                .write_record(&tracker_report(
                    ms,
                    0x0101,
                    format!("NADN{PRIVATE_MARKER}").as_bytes(),
                ))
                .unwrap();
            reports += 1;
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
            .write("private-tracker/tracking_log/debug.csv", &csv)
            .parent()
            .unwrap()
            .to_path_buf(),
        shared_bytes,
        csv,
    }
}

fn run(scratch: &Scratch, recording: &Path, bundle: &Path, extra: &[&str]) -> Output {
    let before = scratch.snapshot();
    let output = Command::new(env!("CARGO_BIN_EXE_openut"))
        .current_dir(&scratch.0)
        .args(["bundle", "orient", "--tracker", "A"])
        .arg(recording)
        .arg(bundle)
        .args(["--date", "2026-12-03", "--utc-offset", "+00:00"])
        .args(extra)
        .env("APPDATA", scratch.0.join("private-profile"))
        .env("LOCALAPPDATA", scratch.0.join("private-profile"))
        .output()
        .unwrap();
    assert_eq!(
        scratch.snapshot(),
        before,
        "offline orientation must not write files"
    );
    output
}

fn assert_private_absent(output: &Output) {
    for bytes in [&output.stdout, &output.stderr] {
        let text = String::from_utf8_lossy(bytes);
        for private in [
            "77.777",
            "123.456",
            PRIVATE_MARKER,
            "private-",
            "debug.csv",
            "raw.jsonl",
            "shared.jsonl",
            "02e7c5a3916f",
            "e7c5a3916f",
        ] {
            assert!(!text.contains(private), "private marker escaped: {private}");
        }
    }
}

fn safe_text(output: Output) -> String {
    assert_private_absent(&output);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    String::from_utf8(output.stdout).unwrap()
}

fn json_text(scratch: &Scratch, recording: &Path, bundle: &Path, extra: &[&str]) -> String {
    let mut args = vec!["--format", "json"];
    args.extend_from_slice(extra);
    safe_text(run(scratch, recording, bundle, &args))
}

fn report(scratch: &Scratch, recording: &Path, bundle: &Path, extra: &[&str]) -> Value {
    serde_json::from_str(&json_text(scratch, recording, bundle, extra)).unwrap()
}

fn keys(value: &Value) -> BTreeSet<&str> {
    value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect()
}

fn assert_envelope(value: &Value, shift_s: f64) {
    assert_eq!(
        keys(value),
        BTreeSet::from([
            "schema",
            "tool",
            "tracker",
            "offset_s",
            "pairs",
            "skipped",
            "determined",
            "failed",
            "candidates",
            "config",
        ])
    );
    assert_eq!(value["schema"], 1);
    assert_eq!(value["tool"], "openut bundle orient");
    assert_eq!(value["tracker"], "A");
    assert!((value["offset_s"].as_f64().unwrap() - shift_s).abs() <= 0.040_001);
    assert!(value["pairs"].as_u64().is_some());
    assert_eq!(keys(&value["skipped"]), BTreeSet::from(["fast", "no_pose"]));
    let candidates = value["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 5);
    assert_eq!(
        candidates
            .iter()
            .map(|c| c["euler"].as_str().unwrap())
            .collect::<BTreeSet<_>>()
            .len(),
        5
    );
    for candidate in candidates {
        assert_eq!(
            keys(candidate),
            BTreeSet::from(["euler", "median_deg", "p95_deg", "camera_median_deg"])
        );
        for field in ["median_deg", "p95_deg", "camera_median_deg"] {
            let degrees = candidate[field].as_f64().unwrap();
            assert!(degrees.is_finite() && (0.0..=180.000_001).contains(&degrees));
        }
        assert!(
            candidate["p95_deg"].as_f64().unwrap() >= candidate["median_deg"].as_f64().unwrap()
        );
    }
    for pair in candidates.windows(2) {
        assert!(pair[0]["median_deg"].as_f64().unwrap() <= pair[1]["median_deg"].as_f64().unwrap());
    }
    assert_eq!(
        keys(&value["config"]),
        BTreeSet::from([
            "max_dt_s",
            "step_s",
            "max_rate_dps",
            "min_pairs",
            "max_deg",
            "margin_deg",
            "camera_axis"
        ])
    );
    assert!(
        value["config"]
            .as_object()
            .unwrap()
            .values()
            .all(|v| v.is_number() || v.is_string())
    );
}

fn assert_determined(value: &Value, expected: &str) {
    assert_eq!(value["determined"], true, "{value}");
    assert_eq!(value["failed"], serde_json::json!([]));
    assert_eq!(value["candidates"][0]["euler"], expected);
    for field in ["median_deg", "p95_deg", "camera_median_deg"] {
        assert!(
            value["candidates"][0][field].as_f64().unwrap() <= 0.5,
            "{value}"
        );
    }
}

fn assert_failed(value: &Value, failure: &str) {
    assert_eq!(value["determined"], false);
    assert!(
        value["failed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == failure),
        "{value}"
    );
}

#[test]
fn three_seeded_euler_interpretations_survive_binary16_recording_and_clock_shift() {
    for euler in [
        DEFAULT_EULER,
        "Z-roll,X+pitch,Y-yaw",
        "X+pitch,Y+yaw,Z+roll",
    ] {
        for shift_ms in [0, 1_700] {
            let scratch = Scratch::new();
            let input = fixture(&scratch, 330, shift_ms, euler, Motion::Matched);
            let value = report(&scratch, &input.shared, &input.bundle, &[]);
            assert_envelope(&value, shift_ms as f64 / 1_000.0);
            assert_determined(&value, euler);
            assert!(value["pairs"].as_u64().unwrap() >= 600);
            assert_eq!(value["skipped"]["fast"], 0);
            assert_eq!(
                value["config"],
                serde_json::json!({
                    "max_dt_s": 0.02, "step_s": 0.5, "max_rate_dps": 30.0,
                    "min_pairs": 600, "max_deg": 3.0, "margin_deg": 5.0, "camera_axis": "-Y",
                })
            );
        }
    }
}

#[test]
fn fast_radian_per_second_samples_are_skipped_before_pair_thinning() {
    let scratch = Scratch::new();
    let input = fixture(&scratch, 330, 0, DEFAULT_EULER, Motion::Fast);
    let value = report(&scratch, &input.raw, &input.bundle, &[]);
    assert_envelope(&value, 0.0);
    assert_determined(&value, DEFAULT_EULER);
    assert_eq!(value["skipped"]["fast"], 500);
    assert!(value["pairs"].as_u64().unwrap() >= 600);
}

#[test]
fn insufficient_pairs_do_not_claim_to_determine_the_interpretation() {
    let scratch = Scratch::new();
    let input = fixture(&scratch, 45, 1_700, DEFAULT_EULER, Motion::Matched);
    let value = report(&scratch, &input.shared, &input.bundle, &[]);
    assert_envelope(&value, 1.7);
    assert!(value["pairs"].as_u64().unwrap() < 600);
    assert_failed(&value, "few_pairs");
    assert_eq!(value["candidates"][0]["euler"], DEFAULT_EULER);
}

#[test]
fn zero_roll_preserves_a_genuine_candidate_ambiguity() {
    let scratch = Scratch::new();
    let input = fixture(&scratch, 330, 1_700, DEFAULT_EULER, Motion::RollZero);
    let value = report(&scratch, &input.shared, &input.bundle, &[]);
    assert_envelope(&value, 1.7);
    assert!(value["pairs"].as_u64().unwrap() >= 600);
    assert_failed(&value, "ambiguous");
    assert!(
        !value["failed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "few_pairs" || v == "no_match")
    );
    assert!(value["candidates"][0]["median_deg"].as_f64().unwrap() <= 0.5);
    assert!(value["candidates"][1]["median_deg"].as_f64().unwrap() <= 0.5);
}

#[test]
fn independent_seeded_rotations_cannot_match_any_euler_interpretation() {
    let scratch = Scratch::new();
    let input = fixture(&scratch, 330, 1_700, DEFAULT_EULER, Motion::Independent);
    let value = report(&scratch, &input.shared, &input.bundle, &[]);
    assert_envelope(&value, 1.7);
    assert!(value["pairs"].as_u64().unwrap() >= 600);
    assert_failed(&value, "no_match");
    assert!(value["candidates"][0]["median_deg"].as_f64().unwrap() > 3.0);
}

#[test]
fn original_export_gzip_and_gzipped_session_segments_produce_identical_aggregates() {
    let scratch = Scratch::new();
    let input = fixture(&scratch, 45, 1_700, DEFAULT_EULER, Motion::Matched);
    let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
    gzip.write_all(&input.shared_bytes).unwrap();
    let compressed = scratch.write("private-recording/shared.jsonl.gz", gzip.finish().unwrap());
    let session = scratch.0.join("20261203-010000");
    let segment = "20261203-010000/20261203-010000-002.jsonl.gz";
    scratch.write(segment, fs::read(&compressed).unwrap());
    let expected = json_text(&scratch, &input.shared, &input.bundle, &[]);
    for recording in [&input.raw, &compressed, &session] {
        assert_eq!(json_text(&scratch, recording, &input.bundle, &[]), expected);
    }
}

#[test]
fn json_is_repeatable_and_independent_of_bundle_file_order_and_text_is_safe() {
    let scratch = Scratch::new();
    let input = fixture(&scratch, 45, 1_700, DEFAULT_EULER, Motion::Matched);
    let expected = json_text(&scratch, &input.shared, &input.bundle, &[]);
    assert_eq!(
        json_text(&scratch, &input.shared, &input.bundle, &[]),
        expected
    );
    let lines: Vec<_> = input.csv.lines().skip(1).collect();
    let middle = lines.len() / 2;
    let directory = scratch.0.join("private-permuted/tracking_log");
    // Put the later time range first in lexical file order, and create it first.
    scratch.write(
        "private-permuted/tracking_log/debug_000.csv",
        format!("{CSV_HEADER}{}\n", lines[middle..].join("\n")),
    );
    scratch.write(
        "private-permuted/tracking_log/debug_999.csv",
        format!("{CSV_HEADER}{}\n", lines[..middle].join("\n")),
    );
    assert_eq!(
        json_text(&scratch, &input.shared, &directory, &["--one-boot"]),
        expected
    );
    let default = safe_text(run(&scratch, &input.shared, &input.bundle, &[]));
    assert_eq!(
        safe_text(run(
            &scratch,
            &input.shared,
            &input.bundle,
            &["--format", "text"]
        )),
        default
    );
    let value: Value = serde_json::from_str(&expected).unwrap();
    for candidate in value["candidates"].as_array().unwrap() {
        assert!(default.contains(candidate["euler"].as_str().unwrap()));
    }
}

#[test]
fn resolved_scalar_config_changes_pair_thinning_and_acceptance_requirements() {
    let scratch = Scratch::new();
    let input = fixture(&scratch, 45, 1_700, DEFAULT_EULER, Motion::Matched);
    let config = scratch.write("private-config/settings.toml", "[orient]\nmax_dt_s = 0.03\nstep_s = 1.0\nmax_rate_dps = 25.0\nmin_pairs = 30\nmax_deg = 1.0\nmargin_deg = 6.0\n[facing]\ncamera_axis = \"+Z\"\n");
    let value = report(
        &scratch,
        &input.shared,
        &input.bundle,
        &["--config", config.to_str().unwrap()],
    );
    assert_envelope(&value, 1.7);
    assert_determined(&value, DEFAULT_EULER);
    assert!((30..=46).contains(&value["pairs"].as_u64().unwrap()));
    assert_eq!(
        value["config"],
        serde_json::json!({
            "max_dt_s": 0.03, "step_s": 1.0, "max_rate_dps": 25.0,
            "min_pairs": 30, "max_deg": 1.0, "margin_deg": 6.0, "camera_axis": "+Z",
        })
    );

    let columns = scratch.write(
        "private-config/columns.toml",
        "[columns]\nimu_rot = { names = [\"synthetic_yaw\", \"synthetic_pitch\", \"synthetic_roll\"], unit = \"rad\" }\n",
    );
    let mut radians = CSV_HEADER.replace(
        "IMU_Yaw,IMU_Pitch,IMU_Roll",
        "synthetic_yaw,synthetic_pitch,synthetic_roll",
    );
    for line in input.csv.lines().skip(1) {
        let mut fields: Vec<_> = line.split(',').map(str::to_owned).collect();
        for field in &mut fields[6..9] {
            *field = field.parse::<f64>().unwrap().to_radians().to_string();
        }
        radians.push_str(&fields.join(","));
        radians.push('\n');
    }
    let radians_csv = scratch.write("private-radians/tracking_log/debug.csv", radians);
    let converted = report(
        &scratch,
        &input.shared,
        radians_csv.parent().unwrap(),
        &[
            "--config",
            config.to_str().unwrap(),
            "--columns",
            columns.to_str().unwrap(),
        ],
    );
    assert_envelope(&converted, 1.7);
    assert_determined(&converted, DEFAULT_EULER);
    assert_eq!(converted["pairs"], value["pairs"]);
    assert_eq!(converted["config"], value["config"]);
}

#[test]
fn undetermined_clock_is_an_error_without_emitting_raw_input_or_writing_files() {
    let scratch = Scratch::new();
    let input = fixture(&scratch, 45, 1_700, DEFAULT_EULER, Motion::Matched);
    let mut stationary = CSV_HEADER.to_owned();
    for line in input.csv.lines().skip(1) {
        let mut fields: Vec<_> = line.split(',').collect();
        fields[2] = "123.456";
        stationary.push_str(&fields.join(","));
        stationary.push('\n');
    }
    let csv = scratch.write("private-stationary/tracking_log/debug.csv", stationary);
    let output = run(
        &scratch,
        &input.shared,
        csv.parent().unwrap(),
        &["--format", "json"],
    );
    assert_private_absent(&output);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
}
