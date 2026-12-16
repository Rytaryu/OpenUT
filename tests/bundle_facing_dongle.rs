use std::collections::BTreeMap;
use std::fmt::Write as _;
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

// Locally administered synthetic addresses, never used to open hardware.
const ADDRESSES: [[u8; 6]; 2] = [
    [0x02, 0xe7, 0xc5, 0xa3, 0x91, 0x6f],
    [0x02, 0xe7, 0xc5, 0xa3, 0x91, 0x70],
];
const PRIVATE_MARKER: &str = "BM4_SYNTHETIC_PRIVATE_MARKER";
const CSV_HEADER: &str = "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier,IMU_Yaw,IMU_Pitch,IMU_Roll\n";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "bm4-private-test-{}-{}",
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
        fn visit(root: &Path, folder: &Path, output: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                let relative = path.strip_prefix(root).unwrap().to_path_buf();
                if path.is_dir() {
                    output.insert(relative, None);
                    visit(root, &path, output);
                } else {
                    output.insert(relative, Some(fs::read(path).unwrap()));
                }
            }
        }
        let mut output = BTreeMap::new();
        visit(&self.0, &self.0, &mut output);
        output
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Copy)]
struct Pose {
    ms: i64,
    tracker: usize,
    state: u8,
    yaw: f64,
    invalid_rotation: bool,
}

impl Pose {
    fn new(ms: i64, state: u8) -> Self {
        Self {
            ms,
            tracker: 0,
            state,
            yaw: -5.0,
            invalid_rotation: false,
        }
    }
}

fn start_ms() -> i64 {
    LogTime::from_local(
        LogDate {
            year: 2026,
            month: 12,
            day: 7,
        },
        20,
        0,
        0,
        0,
        UtcOffset(0),
    )
    .unwrap()
    .0
}

fn header() -> Header {
    Header {
        tool: "BM4_SYNTHETIC_TOOL".to_owned(),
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
    }
}

// Round the fixture's finite quaternion components to binary16, ties to even.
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

fn report(ms: i64, tracker: usize, kind: u16, payload: &[u8]) -> Record {
    let mut bytes = vec![0x28, 0, 0];
    bytes.extend(ADDRESSES[tracker]);
    bytes.extend(kind.to_le_bytes());
    bytes.push(u8::try_from(payload.len()).unwrap());
    bytes.extend(payload);
    Record::Input(RawReport {
        mono_us: u64::try_from(ms).unwrap() * 1_000,
        wall_ms: start_ms() + ms,
        bytes,
    })
}

fn pose_report(pose: Pose) -> Record {
    let mut payload = vec![0; 37];
    payload[0] = (pose.ms / 40) as u8;
    payload[1] = 0x80;
    for (axis, value) in [0.123_456_f32, 0.45, 0.654_321].into_iter().enumerate() {
        payload[2 + axis * 4..6 + axis * 4].copy_from_slice(&value.to_le_bytes());
    }
    // Independent closed form for R_Y(yaw) * R_X(110 degrees). The camera's
    // -Y axis points at heading 5, elevation 20 for yaw -5 (away from bin edges).
    let (sy, cy) = (pose.yaw.to_radians() / 2.0).sin_cos();
    let (sx, cx) = (110.0_f64.to_radians() / 2.0).sin_cos();
    let q = if pose.invalid_rotation {
        [0.0; 4]
    } else {
        [cy * cx, cy * sx, sy * cx, -sy * sx]
    };
    // Wire order is x,y,z,w; the decoder's public projection is w,x,y,z.
    for (index, component) in [q[1], q[2], q[3], q[0]].into_iter().enumerate() {
        payload[14 + index * 2..16 + index * 2].copy_from_slice(&half(component).to_le_bytes());
    }
    payload[36] = pose.state;
    report(pose.ms, pose.tracker, 0x0110, &payload)
}

fn raw_bytes(poses: &[Pose], footer_ms: Option<i64>) -> Vec<u8> {
    let mut writer = RecordWriter::new(Vec::new(), &header()).unwrap();
    let mut poses = poses.to_vec();
    poses.sort_by_key(|pose| (pose.ms, pose.tracker));
    let mut reports = 0;
    for pose in poses {
        writer.write_record(&pose_report(pose)).unwrap();
        reports += 1;
        if reports == 1 {
            writer
                .write_record(&report(
                    pose.ms,
                    pose.tracker,
                    0x0101,
                    format!("NADN{PRIVATE_MARKER}").as_bytes(),
                ))
                .unwrap();
            reports += 1;
        }
    }
    if let Some(ms) = footer_ms {
        writer
            .write_record(&Record::Footer {
                mono_us: u64::try_from(ms).unwrap() * 1_000,
                wall_ms: Some(start_ms() + ms),
                reports,
                malformed: 0,
                estimated_lost: None,
                dropped_reports: Some(0),
                reason: EndReason::Duration,
                time_reversed: 0,
            })
            .unwrap();
    }
    writer.into_inner()
}

fn recording(scratch: &Scratch, name: &str, poses: &[Pose]) -> PathBuf {
    scratch.write(
        name,
        raw_bytes(poses, poses.last().map(|pose| pose.ms + 1_000)),
    )
}

fn run(
    scratch: &Scratch,
    tracker: &str,
    dongle: bool,
    inputs: &[(&Path, &str)],
    extra: &[&str],
) -> Output {
    let before = scratch.snapshot();
    let mut command = Command::new(env!("CARGO_BIN_EXE_openut"));
    command
        .current_dir(&scratch.0)
        .args(["bundle", "facing", "--tracker", tracker])
        .args(["--date", "2026-12-07", "--utc-offset", "+00:00"])
        .env("APPDATA", scratch.0.join("private-profile"))
        .env("LOCALAPPDATA", scratch.0.join("private-profile"));
    if dongle {
        command.arg("--dongle");
    }
    for (input, suffix) in inputs {
        let mut argument = input.as_os_str().to_os_string();
        argument.push(suffix);
        command.arg(argument);
    }
    let output = command.args(extra).output().unwrap();
    assert_eq!(
        scratch.snapshot(),
        before,
        "offline analysis must not write files"
    );
    for bytes in [&output.stdout, &output.stderr] {
        let text = String::from_utf8_lossy(bytes);
        for private in [
            PRIVATE_MARKER,
            "bm4-private-",
            "private-profile",
            "debug.csv",
            "raw.jsonl",
            "shared.jsonl",
            "02e7c5a3916f",
            "02e7c5a39170",
            "123.456",
            "654.321",
        ] {
            assert!(!text.contains(private), "private marker escaped: {private}");
        }
    }
    output
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    String::from_utf8(output.stdout).unwrap()
}

fn json_text(scratch: &Scratch, tracker: &str, inputs: &[(&Path, &str)]) -> String {
    success(run(scratch, tracker, true, inputs, &["--format", "json"]))
}

fn facing(scratch: &Scratch, path: &Path) -> Value {
    serde_json::from_str(&json_text(scratch, "A", &[(path, "")])).unwrap()
}

fn assert_failed(output: Output) {
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("panicked"));
}

fn assert_dongle_fields(value: &Value) {
    assert_eq!(value["schema"], 1);
    assert_eq!(value["source"], "dongle");
    assert_eq!(value["config"]["facing.dongle_gap_s"], 5.0);
    for night in value["nights"].as_array().unwrap() {
        assert_eq!(night["maps"], serde_json::json!([]));
        for bin in night["bins"].as_array().unwrap() {
            assert_eq!(bin.get("inlier_median"), Some(&Value::Null));
            assert_eq!(bin.get("inlier_p10"), Some(&Value::Null));
        }
        for loss in night["losses"].as_array().unwrap() {
            assert_eq!(loss.get("kind"), Some(&Value::Null));
            assert_eq!(loss.get("reloc"), Some(&Value::Null));
            assert!(loss["ended"].is_string());
        }
    }
    for bin in value["top_bins"].as_array().unwrap() {
        for night in bin["by_night"].as_array().unwrap() {
            assert_eq!(night.get("inlier_median"), Some(&Value::Null));
        }
    }
}

fn pre(poses: &mut Vec<Pose>, loss_ms: i64) {
    poses.extend(
        (loss_ms - 1_000..loss_ms)
            .step_by(200)
            .map(|ms| Pose::new(ms, 2)),
    );
}

fn timeline() -> Vec<Pose> {
    let mut poses = vec![Pose::new(0, 3), Pose::new(200, 3)];
    pre(&mut poses, 2_000);
    poses.extend((2_000..32_000).step_by(1_000).map(|ms| Pose::new(ms, 3)));
    poses.push(Pose::new(32_000, 2));
    pre(&mut poses, 40_000);
    poses.extend((40_000..41_000).step_by(200).map(|ms| Pose::new(ms, 3)));
    poses.extend([41_000, 41_200, 41_400, 41_600, 41_800].map(|ms| Pose {
        yaw: 95.0,
        ..Pose::new(ms, 4)
    }));
    poses.extend([Pose::new(42_000, 3), Pose::new(43_000, 2)]);
    pre(&mut poses, 50_000);
    poses.extend([
        Pose::new(50_000, 3),
        Pose::new(51_000, 3),
        Pose::new(52_000, 1),
    ]);
    pre(&mut poses, 60_000);
    poses.extend([60_000, 61_000, 62_000].map(|ms| Pose::new(ms, 3)));
    poses.push(Pose::new(68_000, 2));
    pre(&mut poses, 70_000);
    poses.extend([Pose::new(70_000, 3), Pose::new(70_550, 2)]);
    pre(&mut poses, 75_000);
    poses.extend((75_000..78_000).step_by(200).map(|ms| Pose::new(ms, 4)));
    poses.push(Pose::new(78_000, 2));
    pre(&mut poses, 80_000);
    poses.extend([80_000, 81_000, 82_000].map(|ms| Pose::new(ms, 3)));
    poses
}

#[test]
fn raw_and_actual_export_select_only_the_named_tracker() {
    let scratch = Scratch::new();
    let mut poses = vec![Pose::new(0, 2), Pose::new(1_000, 2)];
    poses.extend((100..=3_600).step_by(100).map(|ms| Pose {
        tracker: 1,
        yaw: 95.0,
        ..Pose::new(ms, if ms < 600 || ms == 3_600 { 2 } else { 3 })
    }));
    let raw = raw_bytes(&poses, Some(4_600));
    let shared = anonymize_recording(Cursor::new(&raw), None).unwrap();
    assert!(!String::from_utf8_lossy(shared.as_bytes()).contains(PRIVATE_MARKER));
    let original = scratch.write("private-input/raw.jsonl", &raw);
    let exported = scratch.write("private-input/shared.jsonl", shared.as_bytes());
    for tracker in ["A", "B"] {
        let expected = json_text(&scratch, tracker, &[(&original, "")]);
        assert_eq!(json_text(&scratch, tracker, &[(&exported, "")]), expected);
        let value: Value = serde_json::from_str(&expected).unwrap();
        assert_eq!(value["tracker"], tracker);
        assert_dongle_fields(&value);
        let night = &value["nights"][0];
        if tracker == "A" {
            assert_eq!(value["inputs"][0]["rows"], 2);
            assert_eq!(night["tracking_s"], 0.3);
            assert!(night["losses"].as_array().unwrap().is_empty());
            assert_eq!(night["bins"][0]["heading"], 0.0);
        } else {
            assert_eq!(value["inputs"][0]["rows"], 36);
            assert_eq!(night["tracking_s"], 0.5);
            assert_eq!(night["losses"].as_array().unwrap().len(), 1);
            assert_eq!(night["losses"][0]["duration_s"], 3.0);
            assert_eq!(night["bins"][0]["heading"], 240.0);
        }
    }
}

#[test]
fn loss_boundaries_held_samples_and_short_losses_follow_the_recorded_states() {
    let scratch = Scratch::new();
    // The footer is deliberately later than the last selected pose. No time
    // after the last pose is invented when the recording ends.
    let path = scratch.write(
        "private-timeline/raw.jsonl",
        raw_bytes(&timeline(), Some(100_000)),
    );
    let value = facing(&scratch, &path);
    assert_dongle_fields(&value);
    let losses = value["nights"][0]["losses"].as_array().unwrap();
    assert_eq!(losses.len(), 7);
    for (index, (loss, (second, duration, ended, unfinished))) in losses
        .iter()
        .zip([
            (2, 30.0, "tracking", false),
            (40, 3.0, "tracking", false),
            (50, 2.0, "other_state", false),
            (60, 2.0, "gap", false),
            (70, 0.6, "tracking", false),
            (75, 3.0, "tracking", false),
            (80, 2.0, "record_end", true),
        ])
        .enumerate()
    {
        assert_eq!(loss["id"], index + 1);
        assert_eq!(
            loss["start"],
            LogTime(start_ms() + second * 1_000).to_string()
        );
        assert_eq!(loss["duration_s"], duration);
        assert_eq!(loss["ended"], ended);
        assert_eq!(loss["unfinished"], unfinished);
        assert_eq!(loss["counted"], index != 4);
        assert_eq!(
            loss["pre"],
            serde_json::json!({"heading": 0.0, "elev": 15.0})
        );
    }
    assert_eq!(losses[1]["held"], losses[1]["pre"]);
    assert_eq!(losses[1]["turn_deg"], 0.0);
    assert!(
        losses[5]["held"].is_null(),
        "state 4 orientation is not evidence for held"
    );
    assert_eq!(value["loss_bins"][0]["losses"], 6);
    assert_eq!(value["loss_bins"][0]["lost_s"], 42.0);
    assert_eq!(value["repeats"][0]["count"], 6);
}

#[test]
fn held_supplies_direction_only_when_state_three_has_enough_samples() {
    let scratch = Scratch::new();
    let mut poses = vec![Pose::new(0, 2)];
    poses.extend((1_000..2_000).step_by(200).map(|ms| Pose::new(ms, 3)));
    poses.extend((2_000..3_000).step_by(200).map(|ms| Pose {
        yaw: 95.0,
        ..Pose::new(ms, 4)
    }));
    poses.push(Pose::new(4_000, 2));
    let path = recording(&scratch, "private-held/raw.jsonl", &poses);
    let value = facing(&scratch, &path);
    let loss = &value["nights"][0]["losses"][0];
    assert!(loss["pre"].is_null());
    assert_eq!(
        loss["held"],
        serde_json::json!({"heading": 0.0, "elev": 15.0})
    );
    assert_eq!(loss["dir_from"], "held");
    assert!(loss["height_m"].is_null());
    assert_eq!(loss["counted"], true);
}

#[test]
fn tracking_time_stops_at_every_next_selected_pose_even_if_it_is_unusable() {
    let scratch = Scratch::new();
    let mut poses = Vec::new();
    for cycle in 0..40 {
        let ms = cycle * 4_000;
        poses.push(Pose::new(ms, 2));
        // Other trackers must not shorten A's interval.
        poses.push(Pose {
            tracker: 1,
            ..Pose::new(ms + 1, 2)
        });
        poses.push(Pose {
            invalid_rotation: cycle % 2 == 0,
            ..Pose::new(ms + 40, if cycle % 2 == 0 { 3 } else { 4 })
        });
    }
    let path = recording(&scratch, "private-interval/raw.jsonl", &poses);
    let value = facing(&scratch, &path);
    assert_eq!(value["nights"][0]["tracking_s"], 1.6);
    assert_eq!(value["nights"][0]["binned_s"], 1.6);
    assert_eq!(value["nights"][0]["bins"][0]["rows"], 40);
    assert_dongle_fields(&value);

    // Unknown states and invalid rotations still provide timestamps and end
    // loss episodes. Only evidence that requires the orientation is omitted.
    let poses = [
        Pose::new(0, 2),
        Pose::new(100, 9),
        Pose::new(1_000, 2),
        Pose::new(2_000, 3),
        Pose::new(4_000, 9),
        Pose::new(4_100, 3),
        Pose {
            invalid_rotation: true,
            ..Pose::new(6_100, 2)
        },
        Pose::new(6_200, 1),
        Pose::new(7_000, 2),
        Pose::new(8_000, 2),
    ];
    let path = recording(&scratch, "private-unusable/raw.jsonl", &poses);
    let value = facing(&scratch, &path);
    let night = &value["nights"][0];
    assert_eq!(night["tracking_s"], 0.8);
    assert_eq!(night["binned_s"], 0.7);
    let losses = night["losses"].as_array().unwrap();
    assert_eq!(losses.len(), 2);
    assert_eq!(losses[0]["duration_s"], 2.0);
    assert_eq!(losses[0]["ended"], "other_state");
    assert_eq!(losses[1]["duration_s"], 2.0);
    assert_eq!(losses[1]["ended"], "tracking");
}

#[test]
fn raw_export_gzip_and_numbered_session_segments_are_equivalent_and_read_only() {
    let scratch = Scratch::new();
    let poses = timeline();
    let raw = raw_bytes(&poses, Some(100_000));
    let shared = anonymize_recording(Cursor::new(&raw), None).unwrap();
    let original = scratch.write("private-formats/raw.jsonl", &raw);
    let exported = scratch.write("private-formats/shared.jsonl", shared.as_bytes());
    let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
    gzip.write_all(shared.as_bytes()).unwrap();
    // The existing reader detects gzip by magic, not by extension.
    let compressed = scratch.write("private-formats/compressed.data", gzip.finish().unwrap());

    let lines: Vec<_> = String::from_utf8(raw)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    let body = &lines[1..lines.len() - 1];
    let split = body.len() / 2;
    let session = scratch.0.join("20261207-200000");
    for (number, rows) in [(10, &body[..split]), (20, &body[split..])] {
        let mut segment = format!("{}\n{}\n", lines[0], rows.join("\n"));
        if number == 20 {
            writeln!(segment, "{}", lines.last().unwrap()).unwrap();
        }
        let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
        gzip.write_all(segment.as_bytes()).unwrap();
        scratch.write(
            &format!("20261207-200000/20261207-200000-{number}.jsonl.gz"),
            gzip.finish().unwrap(),
        );
    }
    // Unrelated files are not segments; reading must not parse or change them.
    scratch.write("20261207-200000/private-unrelated.txt", PRIVATE_MARKER);
    let expected = json_text(&scratch, "A", &[(&original, "")]);
    for input in [&exported, &compressed, &session] {
        assert_eq!(json_text(&scratch, "A", &[(input, "")]), expected);
    }
    assert_eq!(json_text(&scratch, "A", &[(&original, "")]), expected);
    let text = success(run(&scratch, "A", true, &[(&exported, "")], &[]));
    assert!(!text.trim().is_empty());
    assert_eq!(
        text,
        success(run(
            &scratch,
            "A",
            true,
            &[(&exported, "")],
            &["--format", "text"]
        ))
    );
}

#[test]
fn steamvr_transform_matches_bundle_and_bundle_loss_shape_stays_compatible() {
    let scratch = Scratch::new();
    let poses = [
        Pose::new(0, 2),
        Pose::new(200, 2),
        Pose::new(400, 3),
        Pose::new(3_400, 2),
    ];
    let recording = recording(&scratch, "private-transform/raw.jsonl", &poses);
    let mut csv = CSV_HEADER.to_owned();
    for pose in poses {
        writeln!(
            csv,
            "{},{},123.456,450,654.321,100,-5,110,0",
            LogTime(start_ms() + pose.ms),
            if pose.state == 2 { 200 } else { 301 }
        )
        .unwrap();
    }
    let bundle = scratch
        .write("private-transform/tracking_log/debug.csv", csv)
        .parent()
        .unwrap()
        .to_path_buf();
    for suffix in ["", ",steamvr=8:0.1:0.98"] {
        let dongle: Value =
            serde_json::from_str(&json_text(&scratch, "A", &[(&recording, suffix)])).unwrap();
        let bundled: Value = serde_json::from_str(&success(run(
            &scratch,
            "A",
            false,
            &[(&bundle, suffix)],
            &["--format", "json"],
        )))
        .unwrap();
        assert_eq!(dongle["reference"]["frame"], bundled["reference"]["frame"]);
        let a = &dongle["nights"][0]["bins"][0];
        let b = &bundled["nights"][0]["bins"][0];
        for key in ["heading", "elev", "height_m", "tracking_s", "rows"] {
            assert_eq!(a[key], b[key], "transform mismatch: {key}");
        }
        assert_eq!(a["heading"], if suffix.is_empty() { 0.0 } else { 330.0 });
        assert_eq!(a["height_m"], if suffix.is_empty() { 0.0 } else { 0.5 });
        assert_eq!(bundled["source"], "bundle");
        assert!(bundled["nights"][0]["losses"][0].get("ended").is_none());
        assert!(bundled["nights"][0]["losses"][0]["kind"].is_string());
    }
    for dongle in [true, false] {
        let output = run(
            &scratch,
            "A",
            dongle,
            &[(&recording, ""), (&bundle, "")],
            &["--format", "json"],
        );
        assert!(
            !output.status.success(),
            "mixed recording and bundle accepted with dongle={dongle}"
        );
        assert_failed(output);
    }
}

#[test]
fn disjoint_inputs_are_deterministic_under_permutation_and_overlap_is_rejected() {
    let scratch = Scratch::new();
    let early = recording(
        &scratch,
        "private-permute/early.jsonl",
        &[Pose::new(0, 2), Pose::new(200, 2)],
    );
    let late = recording(
        &scratch,
        "private-permute/late.jsonl",
        &[Pose::new(10_000, 2), Pose::new(10_200, 2)],
    );
    let expected = json_text(&scratch, "A", &[(&early, ""), (&late, "")]);
    let reversed = json_text(&scratch, "A", &[(&late, ""), (&early, "")]);
    assert_eq!(expected, reversed);
    assert_failed(run(
        &scratch,
        "A",
        true,
        &[(&early, ""), (&early, "")],
        &["--format", "json"],
    ));
    for tracker in ["host", "a", "AA"] {
        assert_failed(run(
            &scratch,
            tracker,
            true,
            &[(&early, "")],
            &["--format", "json"],
        ));
    }
    assert_failed(run(
        &scratch,
        "A",
        true,
        &[(&early, "")],
        &["--dongle", "--format", "json"],
    ));
}

#[test]
fn overflowing_wall_time_is_rejected_without_a_panic_or_partial_report() {
    let scratch = Scratch::new();
    let bytes = raw_bytes(&[Pose::new(0, 2), Pose::new(200, 2)], Some(1_000));
    let text = String::from_utf8(bytes).unwrap();
    let broken = text.replace(
        &format!("\"wall_ms\":{}", start_ms()),
        &format!("\"wall_ms\":{}", i64::MAX),
    );
    assert_ne!(text, broken);
    let path = scratch.write("private-time/raw.jsonl", broken);
    assert_failed(run(
        &scratch,
        "A",
        true,
        &[(&path, "")],
        &["--format", "json"],
    ));
}
