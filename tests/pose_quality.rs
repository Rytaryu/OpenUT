//! Independent process acceptance cases for LT-6, using generated reports only.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use flate2::{Compression, write::GzEncoder};
use openut_dongle::record::{Device, Header, Mode, RawReport, Record, RecordWriter};
use serde_json::Value;

const STEP_US: u64 = 8_000;
const ADDRESS: [u8; 6] = [0x02, 0xd3, 0xe5, 0xa7, 0xb9, 0xc1];
const PRIVATE_SERIAL: &str = "LT6_SYNTHETIC_PRIVATE_SERIAL";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "lt6-private-folder-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        for directory in ["app-data/OpenUT", "local-data/OpenUT"] {
            fs::create_dir_all(path.join(directory)).unwrap();
            fs::write(
                path.join(directory).join("calibration.json"),
                b"PRIVATE_CONFIG\n",
            )
            .unwrap();
        }
        Self(path)
    }

    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    fn run(&self, input: &Path, options: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_openut"))
            .arg("pose-quality")
            .arg(input)
            .args(options)
            .current_dir(&self.0)
            .env("APPDATA", self.0.join("app-data"))
            .env("LOCALAPPDATA", self.0.join("local-data"))
            .output()
            .unwrap()
    }

    fn snapshot(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn visit(root: &Path, directory: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    visit(root, &path, files);
                } else {
                    files.insert(
                        path.strip_prefix(root).unwrap().to_owned(),
                        fs::read(path).unwrap(),
                    );
                }
            }
        }
        let mut files = BTreeMap::new();
        visit(&self.0, &self.0, &mut files);
        files
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Copy)]
struct Pose {
    at_us: u64,
    state: u8,
    position: [f64; 3],
    quaternion: [f64; 4],
    velocity: [f64; 3],
    gyro_body: [f64; 3],
}

impl Pose {
    fn still(at_us: u64) -> Self {
        Self {
            at_us,
            state: 2,
            position: [1.25, 0.5, -0.75],
            quaternion: [1.0, 0.0, 0.0, 0.0],
            velocity: [0.0; 3],
            gyro_body: [0.0; 3],
        }
    }
}

fn header() -> Header {
    Header {
        tool: "LT6_SYNTHETIC_PRIVATE_HOST".to_owned(),
        mode: Mode::Record,
        started_wall_ms: 1_790_000_000_000,
        device: Device {
            vid: 0x0bb4,
            pid: 0x06a3,
            interface: 0,
            usage_page: 0xff00,
            usage: 1,
        },
        server_running_at_start: false,
        anonymized: false,
    }
}

// Encode finite fixture components as binary16 independently of the product decoder.
fn half(value: f64) -> u16 {
    assert!(value.is_finite() && value.abs() <= 65_504.0);
    let sign = if value.is_sign_negative() { 0x8000 } else { 0 };
    let magnitude = value.abs();
    if magnitude < 2.0_f64.powi(-14) {
        return sign | (magnitude * 2.0_f64.powi(24)).round_ties_even() as u16;
    }
    let exponent = magnitude.log2().floor() as i32;
    let significand = (magnitude * 2.0_f64.powi(10 - exponent)).round_ties_even() as u16;
    sign | ((((exponent + 14) as u16) << 10) + significand)
}

fn raw_report(at_us: u64, kind: u16, payload: &[u8]) -> Record {
    let mut bytes = vec![0x28, 0, 0];
    bytes.extend(ADDRESS);
    bytes.extend(kind.to_le_bytes());
    bytes.push(u8::try_from(payload.len()).unwrap());
    bytes.extend(payload);
    Record::Input(RawReport {
        mono_us: at_us,
        wall_ms: header().started_wall_ms + i64::try_from(at_us / 1_000).unwrap(),
        bytes,
    })
}

fn pose_report(pose: Pose) -> Record {
    let mut payload = vec![0_u8; 37];
    payload[0] = (pose.at_us / STEP_US) as u8;
    for (i, value) in pose.position.into_iter().enumerate() {
        payload[2 + i * 4..6 + i * 4].copy_from_slice(&(value as f32).to_le_bytes());
    }
    let q = pose.quaternion;
    for (offset, values) in [
        (14, vec![q[1], q[2], q[3], q[0]]),
        (22, pose.velocity.to_vec()),
        (28, pose.gyro_body.to_vec()),
    ] {
        for (i, value) in values.into_iter().enumerate() {
            payload[offset + i * 2..offset + i * 2 + 2].copy_from_slice(&half(value).to_le_bytes());
        }
    }
    payload[36] = pose.state;
    raw_report(pose.at_us, 0x0110, &payload)
}

fn recording(poses: &[Pose]) -> Vec<u8> {
    let mut writer = RecordWriter::new(Vec::new(), &header()).unwrap();
    writer
        .write_record(&raw_report(
            poses.first().map_or(0, |p| p.at_us),
            0x0101,
            format!("NADN{PRIVATE_SERIAL}").as_bytes(),
        ))
        .unwrap();
    for pose in poses {
        writer.write_record(&pose_report(*pose)).unwrap();
    }
    // No footer: a currently running recording is a supported snapshot.
    writer.into_inner()
}

fn success(output: Output) -> (Vec<u8>, Value) {
    assert!(
        output.status.success(),
        "pose-quality failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let value = serde_json::from_slice(&output.stdout).unwrap();
    (output.stdout, value)
}

fn overall(report: &Value) -> &Value {
    let trackers = report["trackers"].as_array().unwrap();
    assert_eq!(trackers.len(), 1);
    assert_eq!(trackers[0]["tracker"], "A");
    &trackers[0]["overall"]
}

fn number(value: &Value, name: &str) -> f64 {
    value[name]
        .as_f64()
        .unwrap_or_else(|| panic!("missing numeric {name}: {value}"))
}

fn count(value: &Value, name: &str) -> u64 {
    value[name]
        .as_u64()
        .unwrap_or_else(|| panic!("missing count {name}: {value}"))
}

fn prediction<'a>(metrics: &'a Value, delta_ms: u64, kind: &str, lower: f64) -> &'a Value {
    let prediction = metrics["predictions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["delta_ms"].as_u64() == Some(delta_ms))
        .unwrap();
    prediction[kind]
        .as_array()
        .unwrap()
        .iter()
        .find(|bin| bin["lower"].as_f64() == Some(lower))
        .unwrap()
}

#[test]
fn stationary_noise_and_receipt_gaps_match_the_injected_values() {
    let scratch = Scratch::new();
    let mut random = 0x7265_706c_6179_0001_u64;
    let mut poses = Vec::new();
    for i in 0..1_000 {
        let mut next_sign = || {
            random = random
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            if random >> 63 == 0 { -1.0 } else { 1.0 }
        };
        let mut pose = Pose::still(i * STEP_US);
        pose.position[0] += next_sign() * 0.000_3;
        let angle = next_sign() * 0.1_f64.to_radians() / 2.0;
        pose.quaternion = [angle.cos(), 0.0, 0.0, angle.sin()];
        poses.push(pose);
    }
    let input = scratch.write("jitter-private.jsonl", recording(&poses));
    let (_, report) = success(scratch.run(&input, &[]));
    let m = overall(&report);
    assert_eq!(count(m, "samples"), 1_000);
    assert!((number(m, "position_jitter_rms_mm") - 0.3).abs() <= 0.05);
    assert!((number(m, "orientation_jitter_rms_deg") - 0.1).abs() <= 0.02);
    assert!(count(m, "stationary_samples") > 500);

    let mut shift = 0;
    let gaps: Vec<_> = (0..600)
        .map(|i| {
            if [125, 250, 375].contains(&i) {
                shift += 16_000;
            }
            Pose::still(i * STEP_US + shift)
        })
        .collect();
    let input = scratch.write("gaps-private.jsonl", recording(&gaps));
    let (_, report) = success(scratch.run(&input, &[]));
    let m = overall(&report);
    assert_eq!(count(m, "receive_gaps"), 3);
    assert!((number(m, "receive_interval_median_ms") - 8.0).abs() < 1e-9);
    assert!((number(m, "receive_interval_p95_ms") - 8.0).abs() < 1e-9);
}

#[test]
fn ten_position_steps_are_ten_jumps_without_counting_normal_motion() {
    let scratch = Scratch::new();
    let moving = |jump: bool| {
        (0..1_501)
            .map(|i| {
                let mut pose = Pose::still(i * STEP_US);
                let steps = (i / 125).min(10) as f64;
                pose.position[0] += 0.4 * i as f64 * 0.008;
                if jump {
                    pose.position[0] += steps * 0.005;
                }
                pose.velocity = [0.4, 0.0, 0.0];
                pose
            })
            .collect::<Vec<_>>()
    };
    for (injected, expected) in [(false, 0), (true, 10)] {
        let input = scratch.write("position-steps.jsonl", recording(&moving(injected)));
        let (_, report) = success(scratch.run(&input, &[]));
        let m = overall(&report);
        assert_eq!(count(m, "position_jumps"), expected);
        assert_eq!(count(m, "orientation_jumps"), 0);
        if injected {
            assert!((number(m, "position_jump_p95_mm") - 5.0).abs() < 0.02);
            assert!((number(m, "position_jump_max_mm") - 5.0).abs() < 0.02);
            assert!(number(m, "position_jumps_per_min") > 0.0);
        }
    }
}

#[test]
fn reported_motion_matches_finite_differences_and_a_sixteen_ms_delay_is_detected() {
    let scratch = Scratch::new();
    let smooth = |delay_s: f64| {
        (0..1_001)
            .map(|i| {
                let t = i as f64 * 0.008;
                let mut pose = Pose::still(i * STEP_US);
                pose.position[0] += 0.8 * t + 0.05 * (8.0 * t).sin();
                pose.velocity = [0.8 + 0.4 * (8.0 * (t - delay_s)).cos(), 0.0, 0.0];
                let angle = (3.0 * t + 0.2 * (6.0 * t).sin()) / 2.0;
                // Ry(pi) * Rx(angle), independent of the product quaternion helpers.
                pose.quaternion = [0.0, 0.0, angle.cos(), -angle.sin()];
                pose.gyro_body = [3.0 + 1.2 * (6.0 * t).cos(), 0.0, 0.0];
                pose
            })
            .collect::<Vec<_>>()
    };
    let good = scratch.write("correct-motion.jsonl", recording(&smooth(0.0)));
    let delayed = scratch.write("delayed-motion.jsonl", recording(&smooth(0.016)));
    let (_, good) = success(scratch.run(&good, &[]));
    let (_, delayed) = success(scratch.run(&delayed, &[]));
    let m = overall(&good);
    let velocity_error = number(m, "velocity_rms_mps");
    assert!(velocity_error <= 0.02, "{m}");
    assert!(number(m, "angular_velocity_rms_rps") <= 0.05, "{m}");
    let delayed_error = number(overall(&delayed), "velocity_rms_mps");
    assert!(delayed_error > 0.02 && delayed_error > velocity_error * 4.0);
}

#[test]
fn body_gyro_predicts_the_noncommuting_rotation_and_wrong_world_gyro_does_not() {
    let scratch = Scratch::new();
    let turn = |wrong_world: bool| {
        (0..1_001)
            .map(|i| {
                let t = i as f64 * 0.008;
                let half_angle = 4.0 * t / 2.0;
                let mut pose = Pose::still(i * STEP_US);
                pose.position[0] += 0.5 * t;
                pose.velocity = [0.5, 0.0, 0.0];
                // Initial Ry(pi) makes the body +X axis world -X, not world +X.
                pose.quaternion = [0.0, 0.0, half_angle.cos(), -half_angle.sin()];
                pose.gyro_body = [if wrong_world { -4.0 } else { 4.0 }, 0.0, 0.0];
                pose
            })
            .collect::<Vec<_>>()
    };
    let correct = scratch.write("body-motion.jsonl", recording(&turn(false)));
    let wrong = scratch.write("world-motion.jsonl", recording(&turn(true)));
    let (_, correct) = success(scratch.run(&correct, &[]));
    let (_, wrong) = success(scratch.run(&wrong, &[]));
    for delta in [20, 40] {
        let orientation = prediction(overall(&correct), delta, "orientation", 180.0);
        assert!(count(orientation, "samples") > 500);
        assert!(number(orientation, "ratio") <= 0.2, "{orientation}");
        let incorrect = prediction(overall(&wrong), delta, "orientation", 180.0);
        assert!(number(incorrect, "ratio") > 1.0, "{incorrect}");
        let position = prediction(overall(&correct), delta, "position", 0.3);
        assert!(count(position, "samples") > 500);
        assert!(number(position, "ratio") <= 0.2, "{position}");
    }
}

#[test]
fn nontracking_poses_break_adjacency_instead_of_becoming_jumps_or_motion() {
    let scratch = Scratch::new();
    let states = [2, 2, 1, 3, 4, 0xff, 2, 2];
    let poses: Vec<_> = states
        .into_iter()
        .enumerate()
        .map(|(i, state)| {
            let mut pose = Pose::still(i as u64 * STEP_US);
            pose.state = state;
            pose.position[0] = if i < 2 { 0.0 } else { 50.0 };
            pose
        })
        .collect();
    let input = scratch.write("state-transitions.jsonl", recording(&poses));
    let (_, report) = success(scratch.run(&input, &[]));
    let m = overall(&report);
    assert_eq!(count(m, "samples"), 4);
    assert_eq!(count(m, "position_jumps"), 0);
    assert_eq!(count(m, "orientation_jumps"), 0);
    assert_eq!(count(m, "receive_gaps"), 0);
    assert!(m["velocity_rms_mps"].is_null());
    assert!(m["angular_velocity_rms_rps"].is_null());
}

#[test]
fn gzip_and_in_progress_session_replays_are_repeatable_private_and_read_only() {
    let scratch = Scratch::new();
    let mut poses: Vec<_> = (0..501)
        .map(|i| {
            let mut pose = Pose::still(i * STEP_US);
            pose.position[0] += 0.5 * i as f64 * 0.008;
            pose.velocity[0] = 0.5;
            pose
        })
        .collect();
    let mut private_position = Pose::still(0);
    private_position.state = 1;
    private_position.position[0] = 123.456;
    poses.insert(0, private_position);
    let mut bytes = recording(&poses);
    // The reader must tolerate a currently written final line, without a footer.
    bytes.extend_from_slice(b"{\"type\":\"in\",\"mono_us\":");
    let raw = scratch.write("private-source/raw-private.jsonl", &bytes);
    let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
    gzip.write_all(&bytes).unwrap();
    let compressed = scratch.write("private-source/compressed.bin", gzip.finish().unwrap());

    let lines: Vec<_> = String::from_utf8(recording(&poses))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    let split = (lines.len() - 1) / 2;
    let session_name = "synthetic-private-session";
    let first = format!("{}\n{}\n", lines[0], lines[1..=split].join("\n"));
    let second = format!("{}\n{}\n", lines[0], lines[split + 1..].join("\n"));
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(first.as_bytes()).unwrap();
    scratch.write(
        &format!("{session_name}/{session_name}-00001.jsonl.gz"),
        gz.finish().unwrap(),
    );
    scratch.write(
        &format!("{session_name}/{session_name}-00002.jsonl"),
        second,
    );
    scratch.write(
        &format!("{session_name}/unrelated-private.txt"),
        PRIVATE_SERIAL,
    );
    let session = scratch.0.join(session_name);
    let before = scratch.snapshot();
    let (expected, report) = success(scratch.run(&raw, &[]));
    assert_eq!(count(overall(&report), "samples"), 501);
    assert_eq!(success(scratch.run(&raw, &[])).0, expected);
    assert_eq!(success(scratch.run(&compressed, &[])).0, expected);
    assert_eq!(success(scratch.run(&session, &[])).0, expected);
    assert_eq!(scratch.snapshot(), before);
    let output = String::from_utf8(expected).unwrap();
    for private in [
        PRIVATE_SERIAL,
        "LT6_SYNTHETIC_PRIVATE_HOST",
        "raw-private.jsonl",
        "private-source",
        session_name,
        "02d3e5a7b9c1",
        "02:d3:e5:a7:b9:c1",
        "123.456",
    ] {
        assert!(!output.contains(private), "private value leaked: {private}");
    }
    assert!(!output.contains(scratch.0.to_str().unwrap()));
}

#[test]
fn window_boundaries_defaults_and_argument_failures_are_explicit_and_path_safe() {
    let scratch = Scratch::new();
    let poses: Vec<_> = (0..7_502).map(|i| Pose::still(i * STEP_US)).collect();
    let path = scratch.write("window-source.jsonl", recording(&poses));
    let (_, default) = success(scratch.run(&path, &[]));
    assert_eq!(default["window_min"], 10);
    assert_eq!(
        default["trackers"][0]["windows"].as_array().unwrap().len(),
        1
    );
    let (_, short) = success(scratch.run(&path, &["--window-min", "1"]));
    let windows = short["trackers"][0]["windows"].as_array().unwrap();
    assert_eq!(windows.len(), 2);
    assert_eq!(windows[0]["index"], 0);
    assert_eq!(windows[1]["index"], 1);
    assert_eq!(count(&windows[0]["metrics"], "samples"), 7_500);
    assert_eq!(count(&windows[1]["metrics"], "samples"), 2);
    assert_eq!(count(overall(&short), "samples"), 7_502);
    let (_, longest) = success(scratch.run(&path, &["--window-min", "60"]));
    assert_eq!(longest["window_min"], 60);
    for bad in ["0", "61", "1.5", "-1", "nan", "999999999999999999999"] {
        let output = scratch.run(&path, &["--window-min", bad]);
        assert!(!output.status.success(), "accepted window {bad}");
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&output.stderr).contains(path.to_str().unwrap()));
    }
    let bad = scratch.write("private-unreadable-source.jsonl", b"not a recording\n");
    let output = scratch.run(&bad, &[]);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ドングルの記録を読めませんでした"));
    assert!(!stderr.contains("private-unreadable-source"));
    assert!(!stderr.contains(scratch.0.to_str().unwrap()));
}
