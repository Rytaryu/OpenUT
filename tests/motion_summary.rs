use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use openut::motion_record::{ReadStats, Record, Row, command, summary};
use serde_json::{Value, json};

const SECOND: u64 = 1_000_000;

fn header() -> Value {
    json!({"type":"header","format":"openut.motion-record","version":1,
        "tool":"openut 0.2.0","session":"20261216-120000","started_wall_ms":1797422400000_u64,
        "dongle_session":"20261216-120000-2","vr_rate_hz":60,
        "settings":{"send_velocity":true,"angular_velocity":"local","extra_prediction_ms":0,"stop_horizon_ms":0}})
}

fn pose(t: u64, st: i8) -> Value {
    json!({"type":"pose","t":t,"slot":"A","dev":0,"seq":1,"st":st,"fl":0,
        "p":[1.234567,-7.654321,0.0],"q":[1.0,0.0,0.0,0.0],"v":[0.0,0.0,0.0],
        "w":[0.0,0.0,0.0],"tt":0,"out":null})
}

fn space(t: u64, cause: &str, calibrated: bool) -> Value {
    json!({"type":"space","t":t,"cause":cause,"axis_map":"+x+y+z",
        "calibration":calibrated.then(||json!({"yaw_rad":9.87654321,"translation":[1.234567,-7.654321,0.0],"scale":1.11111111})),
        "body_rotation":"+x+y+z","body_origin":"vive_hub","origin_offset":[0.0,0.0,0.0]})
}

fn record(value: Value) -> Record {
    Record {
        row: serde_json::from_value::<Row>(value).unwrap(),
        space: None,
        space_snapshot: false,
    }
}

fn summarize(rows: impl IntoIterator<Item = Value>) -> summary::Report {
    let mut s = summary::Summary::default();
    for value in rows {
        s.observe(&record(value));
    }
    s.finish(&ReadStats::default())
}

fn jsonl(rows: &[Value]) -> String {
    let mut result = String::new();
    for row in rows {
        result.push_str(&row.to_string());
        result.push('\n');
    }
    result
}

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static ID: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "openut-motion-summary-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        Self(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn completed_loss_buckets_have_half_open_boundaries_and_exclude_censoring() {
    let durations = [
        500_000,
        SECOND,
        4_990_000,
        5 * SECOND,
        20 * SECOND,
        60 * SECOND,
    ];
    let mut rows = vec![header(), pose(0, 2)];
    let mut t = 0;
    for duration in durations {
        let first = t + 100_000;
        let mut at = first;
        while at < first + duration {
            rows.push(pose(at, 4));
            at += 500_000;
        }
        t = first + duration;
        rows.push(pose(t, 2));
    }
    let report = summarize(rows);
    let l = &report.trackers[0].losses;
    assert_eq!(l.completed, 6);
    assert_eq!(
        [
            l.less_than_1s,
            l.from_1_to_5s,
            l.from_5_to_20s,
            l.from_20_to_60s,
            l.at_least_60s
        ],
        [1, 2, 1, 1, 1]
    );
    assert_eq!(l.maximum_seconds, Some(60.0));
    assert_eq!(
        (l.incomplete, l.started_not_tracking, l.right_censored),
        (0, 0, 0)
    );

    let report = summarize([
        header(),
        pose(0, 4),
        pose(500_000, 4),
        pose(600_000, 2),
        pose(700_000, 3),
    ]);
    let l = &report.trackers[0].losses;
    assert_eq!(l.completed, 0);
    assert_eq!(
        (l.incomplete, l.started_not_tracking, l.right_censored),
        (2, 1, 1)
    );
    let both = summarize([header(), pose(0, 4)]);
    let l = &both.trackers[0].losses;
    assert_eq!(
        (l.incomplete, l.started_not_tracking, l.right_censored),
        (1, 1, 1)
    );
}

#[test]
fn gaps_at_one_second_split_losses_but_099_seconds_remain_contiguous() {
    let uninterrupted = summarize([
        header(),
        pose(0, 2),
        pose(10_000, 4),
        pose(1_000_000, 4),
        pose(1_500_000, 2),
    ]);
    assert_eq!(uninterrupted.trackers[0].losses.completed, 1);
    assert_eq!(uninterrupted.trackers[0].losses.maximum_seconds, Some(1.49));
    let split = summarize([
        header(),
        pose(0, 2),
        pose(10_000, 4),
        pose(1_010_000, 4),
        pose(1_510_000, 2),
    ]);
    let l = &split.trackers[0].losses;
    assert_eq!(
        (
            l.completed,
            l.incomplete,
            l.started_not_tracking,
            l.right_censored
        ),
        (0, 2, 1, 1)
    );
    assert_eq!(split.trackers[0].unobserved_gap_us, SECOND);
}

#[test]
fn state_fractions_are_time_weighted_and_never_extrapolate_across_missing_observations() {
    let report = summarize([
        header(),
        pose(0, 2),
        pose(100_000, 3),
        pose(300_000, 4),
        pose(600_000, -1),
        pose(800_000, 2),
        pose(1_800_000, 4),
    ]);
    let t = &report.trackers[0];
    assert_eq!(t.observed_us, 800_000);
    assert_eq!(t.unobserved_gap_us, SECOND);
    let f = &t.state_time_fraction;
    assert_eq!(
        [f.state_2, f.state_3, f.state_4, f.other],
        [Some(0.125), Some(0.25), Some(0.375), Some(0.25)]
    );
    let single = summarize([header(), pose(0, 2)]);
    assert_eq!(single.trackers[0].state_time_fraction.state_2, None);
}

#[test]
fn rates_include_zero_second_bins_without_allocating_the_elapsed_duration() {
    let report = summarize([
        header(),
        pose(0, 2),
        pose(50_000, 2),
        pose(2_000_000, 2),
        pose(2_100_000, 2),
        pose(2_200_000, 2),
    ]);
    assert_eq!(report.trackers[0].median_per_second, 2.0); // bins [2,0,3]
    let huge = summarize([header(), pose(0, 2), pose(u64::MAX - 1, 2)]);
    assert_eq!(huge.trackers[0].median_per_second, 0.0);
    let even = summarize([header(), pose(0, 2), pose(SECOND, 2), pose(SECOND + 1, 2)]);
    assert_eq!(even.trackers[0].median_per_second, 1.5);
}

#[test]
fn summary_covers_identity_output_gaps_space_and_steamvr_without_coordinates() {
    let mut output_pose = pose(100_000, 2);
    output_pose["out"] = json!({"s":0,"p":[1.234567,-7.654321,0.0],"q":[1.0,0.0,0.0,0.0]});
    let mut other_device = pose(200_000, 4);
    other_device["dev"] = Value::Null;
    other_device["out"] = json!({"s":2,"p":null,"q":null});
    let rows = [
        header(),
        space(0, "start", true),
        output_pose,
        other_device,
        json!({"type":"gap","t":300000,"items":7,"reason":"queue","src":"main","space_lost":true}),
        json!({"type":"gap","t":300001,"items":3,"reason":"queue","src":"client"}),
        json!({"type":"gap","t":300002,"items":2,"reason":"limit"}),
        json!({"type":"vr","t":400000,"dev":[
            {"i":0,"c":"hmd","on":true,"ok":true,"r":200},
            {"i":1,"c":"controller","hand":"left","on":true,"ok":true,"r":200},
            {"i":2,"c":"controller","hand":"right","on":true,"ok":false,"r":1},
            {"i":3,"c":"tracker","on":true,"ok":true,"r":200}]}),
        json!({"type":"vr","t":500000,"dev":[{"i":3,"c":"tracker","on":false,"ok":false,"r":1}]}),
        json!({"type":"vr","t":600000,"dev":[]}),
        json!({"type":"steamvr","t":700000,"event":"connected"}),
        json!({"type":"steamvr","t":700001,"event":"space_changed","cause":"ChaperoneUniverseHasChanged"}),
        json!({"type":"steamvr","t":700002,"event":"disconnected"}),
        space(800_000, "calibration", false),
        json!({"type":"clock","t":900000,"wall_ms":1797422400900_u64}),
        json!({"type":"footer","t":1000000,"reason":"complete","lines":{},"gap_items":12}),
    ];
    let report = summarize(rows);
    assert_eq!(report.session.as_deref(), Some("20261216-120000"));
    assert_eq!(report.tool.as_deref(), Some("openut 0.2.0"));
    assert_eq!(report.dongle_session.as_deref(), Some("20261216-120000-2"));
    assert_eq!(report.duration_seconds, 1.0);
    assert_eq!(report.rows.values().sum::<u64>(), 16);
    assert_eq!(report.rows["pose"], 2);
    assert_eq!(report.gaps.items_by_reason["queue"], 10);
    assert_eq!(report.gaps.items_by_source["main"], 7);
    assert_eq!(report.gaps.by_reason_and_source["queue/main"].rows, 1);
    assert_eq!(report.gaps.by_reason_and_source["limit/none"].items, 2);
    assert_eq!(report.gaps.space_lost, 1);
    assert_eq!(report.trackers.len(), 2);
    assert_eq!(report.trackers[0].dev, None);
    assert_eq!(report.trackers[0].output_states[&2], 1);
    assert_eq!(report.trackers[1].output_states[&0], 1);
    assert_eq!(report.steamvr.vr_rows, 3);
    assert_eq!(report.steamvr.median_per_second, 3.0);
    assert_eq!(report.steamvr.hmd_ok_fraction, Some(1.0 / 3.0));
    assert_eq!(report.steamvr.left_ok_fraction, Some(1.0 / 3.0));
    assert_eq!(report.steamvr.right_ok_fraction, Some(0.0));
    assert_eq!(report.steamvr.other_tracker_indices, 1);
    assert_eq!(report.steamvr.events.len(), 3);
    assert_eq!(report.spaces["start"], 1);
    assert_eq!(report.spaces["calibration"], 1);
    assert_eq!(report.last_space_has_calibration, Some(false));
    let mut text = Vec::new();
    summary::write_text(&report, &mut text).unwrap();
    let mut json = Vec::new();
    summary::write_json(&report, &mut json).unwrap();
    for output in [text, json] {
        let output = String::from_utf8(output).unwrap();
        for private in [
            "1.234567",
            "-7.654321",
            "9.87654321",
            "1.11111111",
            "axis_map",
            "origin_offset",
            "Some(",
            "None",
        ] {
            assert!(!output.contains(private), "leaked {private}");
        }
    }
}

#[test]
fn arbitrary_header_text_is_redacted_in_both_formats() {
    let mut h = header();
    h["session"] = json!("SYNTHETIC-PRIVATE-PATH/1.234567");
    h["dongle_session"] = json!("SYNTHETIC-PRIVATE-PATH/-7.654321");
    h["tool"] = json!("openut 0.2.0-SYNTHETIC-PRIVATE-PATH");
    let report = summarize([h]);
    assert!(report.session.is_none() && report.tool.is_none() && report.dongle_session.is_none());
    let mut text = Vec::new();
    summary::write_text(&report, &mut text).unwrap();
    let mut json = Vec::new();
    summary::write_json(&report, &mut json).unwrap();
    assert!(
        !String::from_utf8(text)
            .unwrap()
            .contains("SYNTHETIC-PRIVATE")
    );
    assert!(
        !String::from_utf8(json)
            .unwrap()
            .contains("SYNTHETIC-PRIVATE")
    );
}

#[test]
fn actual_cli_is_deterministic_and_reports_skipped_rows_without_raw_input() {
    let temp = Temp::new();
    let file = temp.path().join("SYNTHETIC-PRIVATE-PATH.jsonl");
    let mut input = jsonl(&[header(), pose(0, 2), pose(100_000, 4), pose(600_000, 2)]);
    input.push_str("{SYNTHETIC-PRIVATE-PATH 1.234567 -7.654321}\n");
    input.push_str("{\"type\":\"future\",\"private\":\"SYNTHETIC-PRIVATE-PATH\"}\n");
    input.push_str("{\"type\":\"pose\"");
    fs::write(&file, input).unwrap();
    for json in [false, true] {
        let run = || {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_openut"));
            cmd.args(["motion", "summary"]).arg(&file);
            if json {
                cmd.arg("--json");
            }
            cmd.output().unwrap()
        };
        let a = run();
        let b = run();
        assert!(a.status.success(), "{:?}", a.stderr);
        assert_eq!(a.stdout, b.stdout);
        assert_eq!(a.stderr, b.stderr);
        assert!(a.stderr.is_empty());
        let output = String::from_utf8(a.stdout).unwrap();
        for private in ["SYNTHETIC-PRIVATE-PATH", "1.234567", "-7.654321"] {
            assert!(!output.contains(private));
        }
        if json {
            let v: Value = serde_json::from_str(&output).unwrap();
            assert_eq!(v["skipped"]["malformed_lines"], 2);
            assert_eq!(v["skipped"]["unknown_types"], 1);
            assert_eq!(v["skipped"]["unknown_transform_poses"], 3);
        }
    }
}

#[test]
fn mismatched_header_preserves_prefix_and_emits_one_safe_diagnostic_with_valid_json() {
    let temp = Temp::new();
    let dir = temp.path().join("20261216-120000");
    fs::create_dir(&dir).unwrap();
    let mut changed = header();
    changed["started_wall_ms"] = json!(1);
    for (number, rows) in [
        (1, vec![header(), pose(0, 2), pose(100_000, 2)]),
        (2, vec![changed, pose(SECOND, 4)]),
        (3, vec![header(), pose(2 * SECOND, 4)]),
    ] {
        fs::write(
            dir.join(format!("20261216-120000-{number:03}.jsonl")),
            jsonl(&rows),
        )
        .unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_openut"))
        .args(["motion", "summary"])
        .arg(dir)
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.status.success());
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["rows"]["pose"], 2);
    assert_eq!(value["skipped"]["unjoined_segments"], 2);
    let diagnostic = String::from_utf8(output.stderr).unwrap();
    assert_eq!(diagnostic.lines().count(), 1);
    assert!(!diagnostic.contains("20261216") && !diagnostic.contains(".jsonl"));
}

#[test]
fn actual_cli_counts_non_duration_footers_in_every_segment() {
    for reason in ["limit", "stopped", "complete", "duration"] {
        let temp = Temp::new();
        let dir = temp.path().join("20261216-120000");
        fs::create_dir(&dir).unwrap();
        for (number, t, reason) in [(1, 100, reason), (2, 300, "complete")] {
            let rows = [
                header(),
                json!({"type":"clock","t":t,"wall_ms":1797422400000_u64}),
                json!({"type":"footer","t":t+100,"reason":reason,"lines":{},"gap_items":0}),
            ];
            fs::write(
                dir.join(format!("20261216-120000-{number:03}.jsonl")),
                jsonl(&rows),
            )
            .unwrap();
        }
        let output = Command::new(env!("CARGO_BIN_EXE_openut"))
            .args(["motion", "summary"])
            .arg(&dir)
            .arg("--json")
            .output()
            .unwrap();
        assert!(output.status.success(), "{reason}: {:?}", output.stderr);
        assert!(output.stderr.is_empty());
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["segments"], 2);
        assert_eq!(report["rows"]["header"], 1);
        assert_eq!(report["rows"]["clock"], 2);
        assert_eq!(
            report["rows"]["footer"],
            if reason == "duration" { 1 } else { 2 },
            "{reason}"
        );
        assert_eq!(report["active_segments"], 0);
        assert_eq!(report["last_t_us"], 400);
    }
}

#[test]
fn cli_help_argument_validation_and_errors_do_not_echo_input() {
    let parse = |args: &[&str]| command::parse_args(args.iter().map(OsString::from));
    assert_eq!(
        parse(&["summary", "a", "--json"]),
        Ok(Some(command::Options {
            path: "a".into(),
            json: true
        }))
    );
    for args in [
        vec![],
        vec!["other"],
        vec!["summary"],
        vec!["summary", "--private-path"],
        vec!["summary", "a", "--json", "--json"],
        vec!["summary", "--help", "extra"],
    ] {
        assert_eq!(parse(&args), Err(command::USAGE.to_owned()));
    }
    for args in [vec!["--help"], vec!["summary", "--help"]] {
        assert_eq!(parse(&args), Ok(None));
    }
    let help = Command::new(env!("CARGO_BIN_EXE_openut"))
        .args(["motion", "summary", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    assert_eq!(
        String::from_utf8(help.stdout).unwrap(),
        format!("{}\n{}\n", command::USAGE, command::HELP)
    );
    let missing = Command::new(env!("CARGO_BIN_EXE_openut"))
        .args(["motion", "summary", "SYNTHETIC-PRIVATE-NONEXISTENT-PATH"])
        .output()
        .unwrap();
    assert!(!missing.status.success());
    assert!(missing.stdout.is_empty());
    assert_eq!(
        String::from_utf8(missing.stderr).unwrap().trim(),
        command::READ_ERROR
    );
}
