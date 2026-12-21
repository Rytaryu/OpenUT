use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use openut::motion_eval::run_with_diagnostics;
use openut_space::{Quat, Vec3};
use serde_json::{Value, json};

const SECOND: u64 = 1_000_000;
const VARIANTS: &[&str] = &[
    "--variant",
    "joint=joint",
    "--variant",
    "ridge=ridge",
    "--set",
    "ready_samples=20",
    "--set",
    "ready_pairs=10",
    "--set",
    "ridge_ready_samples=20",
];

fn header() -> Value {
    // Preserve the original 0.1.6/version-1 wire format: later optional
    // estimator settings and replay provenance are deliberately absent.
    json!({"type":"header","format":"openut.motion-record","version":1,
        "tool":"openut 0.1.6","session":"synthetic-session","started_wall_ms":0,
        "dongle_session":null,"vr_rate_hz":60,
        "settings":{"send_velocity":false,"angular_velocity":"off",
            "extra_prediction_ms":0,"stop_horizon_ms":0}})
}

fn space(t: u64, cause: &str, translation: f64) -> Value {
    json!({"type":"space","t":t,"cause":cause,"axis_map":"+x+y+z",
        "calibration":{"yaw_rad":0.0,"translation":[translation,0.0,0.0],"scale":1.0},
        "body_rotation":"+x+y+z","body_origin":"dongle","origin_offset":[0.0,0.0,0.0]})
}

fn rx(angle: f64) -> Quat {
    let (s, c) = (angle * 0.5).sin_cos();
    Quat::new(c, s, 0.0, 0.0)
}

fn p32(p: Vec3) -> [f32; 3] {
    [p.x as f32, p.y as f32, p.z as f32]
}

fn q32(q: Quat) -> [f32; 4] {
    [q.w as f32, q.x as f32, q.y as f32, q.z as f32]
}

fn synthetic_rows(seconds: u64, sample_us: u64) -> Vec<Value> {
    let mut rows = vec![space(0, "file", 0.0)];
    for i in 0..=seconds * SECOND / sample_us {
        let t = i * sample_us;
        let seconds = t as f64 / SECOND as f64;
        let torso = Quat::yaw(0.8 * (seconds * 0.12).sin())
            * rx(std::f64::consts::PI / 12.0 * (1.0 + (seconds * 0.23).sin()));
        let head =
            torso * Quat::yaw(0.9 * (seconds * 0.31).sin()) * rx(0.65 * (seconds * 0.19).sin());
        let hmd = Vec3::new(
            0.4 * (seconds * 0.18).sin(),
            1.65 + 0.2 * (seconds * 0.11).sin(),
            0.3 * (seconds * 0.15).sin(),
        );
        let tracker = hmd
            + head.rotate(Vec3::new(0.0, -0.10, 0.08))
            + torso.rotate(Vec3::new(0.0, -0.25, 0.10));
        rows.push(json!({"type":"vr","t":t,"dev":[{"i":0,"c":"hmd",
            "on":true,"ok":true,"r":200,"p":p32(hmd),"q":q32(head),"worn":true}]}));
        rows.push(json!({"type":"pose","t":t,"slot":"A","dev":1,
            "seq":i as u8,"st":2,"fl":0,"p":p32(tracker),"q":q32(torso),
            "v":[0.0,0.0,0.0],"w":[0.0,0.0,0.0],"tt":0,"out":null}));
    }
    rows
}

fn write_recording(path: &Path, rows: impl IntoIterator<Item = Value>) {
    let mut bytes = Vec::new();
    for row in std::iter::once(header()).chain(rows) {
        serde_json::to_writer(&mut bytes, &row).unwrap();
        bytes.push(b'\n');
    }
    fs::write(path, bytes).unwrap();
}

struct Fixture {
    root: PathBuf,
    flat: PathBuf,
    session: PathBuf,
}

impl Fixture {
    fn new(seconds: u64, reset: Option<(&str, bool)>) -> Self {
        Self::with_sample_us(seconds, reset, 100_000)
    }

    fn with_sample_us(seconds: u64, reset: Option<(&str, bool)>, sample_us: u64) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "openut-segment-replay-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let session = root.join("synthetic-session");
        fs::create_dir_all(&session).unwrap();
        let flat = root.join("flat.jsonl");
        let mut rows = synthetic_rows(seconds, sample_us);
        if let Some((cause, changed)) = reset {
            let at = rows.iter().position(|row| row["t"] == 60 * SECOND).unwrap();
            rows.insert(
                at,
                space(60 * SECOND, cause, if changed { 0.01 } else { 0.0 }),
            );
        }
        write_recording(&flat, rows.clone());
        for (index, (start, end)) in [
            (0, 60 * SECOND),
            (60 * SECOND, 90 * SECOND),
            (90 * SECOND, u64::MAX),
        ]
        .into_iter()
        .enumerate()
        {
            let mut segment = Vec::new();
            if start != 0 {
                // The writer repeats its last Space directly after each header.
                // Its cause remains `file`, as in recordings made by 0.1.6.
                let mut snapshot = rows
                    .iter()
                    .rfind(|row| row["type"] == "space" && row["t"].as_u64().unwrap() < start)
                    .unwrap()
                    .clone();
                snapshot["t"] = json!(start);
                segment.push(snapshot);
            }
            segment.extend(
                rows.iter()
                    .filter(|row| {
                        let t = row["t"].as_u64().unwrap();
                        (start..end).contains(&t)
                    })
                    .cloned(),
            );
            if end != u64::MAX {
                segment.push(
                    json!({"type":"footer","t":end,"reason":"duration","lines":{},"gap_items":0}),
                );
            }
            write_recording(
                &session.join(format!("synthetic-session-{index}.jsonl")),
                segment,
            );
        }
        Self {
            root,
            flat,
            session,
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn output(paths: &[&Path], flags: &[&str], horizon: &str) -> Vec<u8> {
    let args = paths
        .iter()
        .map(|path| path.as_os_str().to_owned())
        .chain(VARIANTS.iter().chain(flags).map(OsString::from))
        .chain([OsString::from("--set"), OsString::from(horizon)]);
    let mut output = Vec::new();
    let mut diagnostics = Vec::new();
    run_with_diagnostics(args, &mut output, &mut diagnostics).unwrap();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    output
}

fn intervals(path: &Path) -> Vec<Value> {
    String::from_utf8(output(
        &[path],
        &["--intervals", "--together"],
        "horizon_s=0.1,0.2",
    ))
    .unwrap()
    .lines()
    .map(|line| serde_json::from_str(line).unwrap())
    .collect()
}

#[test]
fn legacy_segment_snapshots_preserve_usable_models_immediately_after_each_boundary() {
    let fixture = Fixture::new(100, None);
    let expected = intervals(&fixture.flat);
    let actual = intervals(&fixture.session);
    for boundary in [60.0, 90.0] {
        for together in [false, true] {
            for variant in ["joint", "ridge"] {
                let at_boundary: Vec<_> = expected
                    .iter()
                    .filter(|row| row["start_s"] == boundary && row["together"] == together)
                    .collect();
                assert!(!at_boundary.is_empty());
                assert!(
                    at_boundary
                        .iter()
                        .any(|row| row["variants"][variant]["model"] == true
                            && row["variants"][variant]["reason"].is_null()),
                    "positive control needs a usable {variant} model at {boundary}: {at_boundary:?}"
                );
                let replayed: Vec<_> = actual
                    .iter()
                    .filter(|row| row["start_s"] == boundary && row["together"] == together)
                    .collect();
                assert_eq!(
                    replayed, at_boundary,
                    "{variant} after {boundary}, together={together}"
                );
            }
        }
    }
    assert!(
        actual == expected,
        "segmented and flat replay outputs differ"
    );
}

#[test]
fn genuine_same_valued_space_events_after_snapshots_still_restart_learning() {
    for (cause, changed) in [
        ("calibration", true),
        ("file", false),
        ("space_change", false),
    ] {
        let fixture = Fixture::new(100, Some((cause, changed)));
        let actual = intervals(&fixture.session);
        let boundary: Vec<_> = actual.iter().filter(|row| row["start_s"] == 60.0).collect();
        assert!(!boundary.is_empty());
        for row in boundary {
            assert_eq!(row["learn_min"], 0.0, "{cause}: {row}");
            for variant in ["joint", "ridge"] {
                assert_eq!(row["variants"][variant]["model"], false, "{cause}: {row}");
            }
        }
        let next_boundary: Vec<_> = actual.iter().filter(|row| row["start_s"] == 90.0).collect();
        assert!(!next_boundary.is_empty());
        assert!(
            next_boundary.iter().all(|row| row["learn_min"] == 0.5),
            "a repeated {cause} snapshot must preserve the post-reset learning epoch: {next_boundary:?}"
        );
    }
}

#[test]
fn segmented_legacy_replay_matches_flat_readiness_and_cross_validation_with_together() {
    // Two samples per second keep all selection windows covered while
    // avoiding repeated full-rate parsing for the three CV inputs.
    let fixture = Fixture::with_sample_us(205, None, 500_000);
    let expected: Value = serde_json::from_slice(&output(
        &[&fixture.flat, &fixture.flat, &fixture.flat],
        &["--set", "sample_hz=2", "--cv", "--together", "--json"],
        "horizon_s=0.5,1.0",
    ))
    .unwrap();
    let actual: Value = serde_json::from_slice(&output(
        &[&fixture.session, &fixture.session, &fixture.session],
        &["--set", "sample_hz=2", "--cv", "--together", "--json"],
        "horizon_s=0.5,1.0",
    ))
    .unwrap();
    for scenario in actual["scenarios"].as_array().unwrap() {
        assert_eq!(scenario["cv"]["complete_nights"], 3);
        let readiness = scenario["readiness"].as_array().unwrap();
        assert_eq!(
            readiness.len(),
            6,
            "one learning epoch per night and variant"
        );
        assert!(readiness.iter().all(|row| row["reset_s"] == 0.0));
        assert!(
            readiness
                .iter()
                .filter(|row| row["variant"] == "joint")
                .all(|row| !row["joint_min"].is_null())
        );
        assert!(
            readiness
                .iter()
                .filter(|row| row["variant"] == "ridge")
                .all(|row| !row["full_min"].is_null())
        );
    }
    assert!(
        actual == expected,
        "segmented and flat replay outputs differ"
    );
}
