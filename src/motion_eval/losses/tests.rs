use std::ffi::OsString;

use openut_space::Quat;
use serde_json::Value;

use super::super::long::tests::{Frame, Recording, reconnected, rows, space, sway, us, yawed};
use super::super::replay;
use super::super::{HELP, LOSSES_HELP, USAGE, parse_args, run_with_diagnostics};
use super::*;
use crate::motion_record as mr;

mod output;
mod summary;

fn options(paths: &[&Recording], args: &[&str]) -> Options {
    parse_args(
        paths
            .iter()
            .map(|path| path.0.clone().into_os_string())
            .chain(std::iter::once("--losses".into()))
            .chain(args.iter().map(Into::into)),
    )
    .unwrap()
    .unwrap()
}

fn evaluated(paths: &[&Recording], args: &[&str]) -> Value {
    let mut out = Vec::new();
    report::write_json(&evaluate(&options(paths, args)).unwrap(), &mut out).unwrap();
    serde_json::from_slice(&out).unwrap()
}

/// The listed losses of one recording.
fn losses(recording: &Recording, args: &[&str]) -> Vec<Value> {
    evaluated(&[recording], args)["losses"]
        .as_array()
        .unwrap()
        .clone()
}

/// A recording with a pose every 0.1 seconds only where `dense` asks for it,
/// and every half second elsewhere.
fn sparse(seconds: f64, dense: impl Fn(f64) -> bool, edit: impl Fn(f64, &mut Frame)) -> Recording {
    let mut rows = rows(seconds, 100, edit);
    rows.retain(|row| {
        row.t()
            .is_none_or(|t| t % us(0.5) == 0 || dense(t as f64 / 1e6))
    });
    Recording::new(&rows)
}

/// The orientation after turning `turn` by these angles, the tilt first.
fn turned(turn: [f32; 4], yaw_deg: f64, tilt_deg: f64) -> [f32; 4] {
    let [w, x, y, z] = turn.map(f64::from);
    let half = tilt_deg.to_radians() / 2.0;
    let tilt = Quat::new(half.cos(), half.sin() * 0.6, 0.0, half.sin() * 0.8);
    let q = Quat::yaw(yaw_deg.to_radians()) * tilt * Quat::new(w, x, y, z);
    [q.w as f32, q.x as f32, q.y as f32, q.z as f32]
}

fn number(value: &Value) -> f64 {
    value.as_f64().unwrap_or_else(|| panic!("{value}"))
}

/// The named fields of an object, as numbers.
fn numbers<const N: usize>(row: &Value, names: [&str; N]) -> [f64; N] {
    names.map(|name| number(&row[name]))
}

const RECOVERY: [&str; 5] = ["yaw_deg", "tilt_deg", "far", "next_loss_s", "hold_cm"];

#[test]
fn only_long_enough_losses_that_began_while_tracked_are_listed() {
    let lost = |t: f64| {
        (30.0..39.0).contains(&t) || (50.0..60.0).contains(&t) || (100.0..800.0).contains(&t)
    };
    let edge = |t: f64| {
        [30.0, 39.0, 50.0, 60.0, 100.0, 800.0]
            .iter()
            .any(|at| (t - at).abs() < 1.0)
    };
    let recording = sparse(830.0, edge, |t, frame| {
        frame.keep(1);
        if lost(t) {
            frame.tracker(1).st = 4;
        }
        // Never tracked again, but not lost from tracking either.
        if t >= 810.0 {
            frame.tracker(1).st = 1;
        }
    });
    let rows = losses(&recording, &[]);
    let found: Vec<_> = rows
        .iter()
        .map(|row| numbers(row, ["start_s", "length_s"]))
        .collect();
    assert_eq!(found, [[50.0, 10.0], [100.0, 700.0]]);
    for row in &rows {
        assert_eq!(row["end"], "recovered");
        assert_eq!(row["night"], 1);
        assert_eq!(row["tracker"], "A / 1");
        // Of a single tracker, nobody can tell which part it is on.
        assert_eq!(row["part"], "unknown");
    }
    for (min, count) in [("9", 3), ("9.1", 2), ("10.1", 1), ("700", 1), ("700.1", 0)] {
        let setting = format!("loss_list_min_s={min}");
        assert_eq!(
            losses(&recording, &["--set", &setting]).len(),
            count,
            "{min}"
        );
    }
}

#[test]
fn losses_that_never_return_to_tracking_name_their_end() {
    // Each of the three trackers has its own ending.
    let recording = Recording::new(&rows(60.0, 100, |t, frame| {
        for tracker in &mut frame.trackers {
            if t >= 25.0 {
                tracker.st = 4;
            }
        }
        // State 3, then lost again before tracking.
        if t >= 40.0 {
            frame.tracker(1).st = if t < 41.0 { 3 } else { 4 };
        }
        if t >= 55.0 {
            frame.tracker(1).st = 2;
        }
        // Silent for a second, and tracked right after it.
        if t > 45.0 && t < 46.0 {
            frame.drop_pose(2);
        } else if t >= 46.0 {
            frame.tracker(2).st = 2;
        }
    }));
    let rows = losses(&recording, &[]);
    let found: Vec<_> = rows
        .iter()
        .map(|row| (row["end"].as_str().unwrap(), number(&row["length_s"])))
        .collect();
    assert_eq!(found, [("state3", 15.0), ("gap", 20.0), ("end", 35.0)]);
    for row in &rows {
        for field in RECOVERY {
            assert_eq!(row[field], Value::Null, "{field}");
        }
        assert_eq!(row["variants"]["joint"]["recover_cm"], Value::Null);
        assert_eq!(number(&row["turned_deg"]), 0.0);
    }

    // A reconnection ends the loss, even between two poses 0.1 seconds apart.
    // Silence until the end of the recording is a gap, too.
    let recording = Recording::new(&rows_until_silence());
    let rows = losses(&recording, &[]);
    let found: Vec<_> = rows
        .iter()
        .map(|row| (row["end"].as_str().unwrap(), number(&row["length_s"])))
        .collect();
    assert_eq!(found, [("gap", 15.0), ("gap", 20.0)]);
}

fn rows_until_silence() -> Vec<Row> {
    rows(60.0, 100, |t, frame| {
        frame.keep(2);
        for tracker in &mut frame.trackers {
            if t >= 25.0 {
                tracker.st = 4;
            }
        }
        if t == 40.1 {
            frame.extra.push(reconnected(us(t), 1));
        }
        if t >= 50.0 {
            frame.tracker(1).st = 2;
        }
        if t > 45.0 {
            frame.drop_pose(2);
        }
    })
}

#[test]
fn a_stretch_without_state_four_is_no_loss() {
    let recording = Recording::new(&rows(60.0, 100, |t, frame| {
        frame.keep(2);
        if (25.0..45.0).contains(&t) {
            frame.tracker(1).st = 1;
            frame.tracker(2).st = 3;
        }
    }));
    assert!(losses(&recording, &["--set", "loss_list_min_s=0"]).is_empty());
}

#[test]
fn a_new_connection_that_starts_lost_was_never_tracked() {
    let lost = |reconnects: bool| {
        let recording = Recording::new(&rows(60.0, 100, |t, frame| {
            frame.keep(1);
            if reconnects && t == 30.0 {
                frame.extra.push(reconnected(us(t), 1));
            }
            if (30.0..50.0).contains(&t) {
                frame.tracker(1).st = 4;
            }
        }));
        losses(&recording, &[]).len()
    };
    assert_eq!([lost(false), lost(true)], [1, 0]);
}

/// One loss of twenty seconds. `lost` gives the orientation during the loss,
/// and `after` the one it returns with.
fn turn(lost: [f32; 4], after: [f32; 4], gap: bool, extra: &[Row]) -> Value {
    let recording = Recording::new(&rows(60.0, 100, |t, frame| {
        frame.keep(1);
        let tracker = frame.tracker(1);
        tracker.q = after;
        if (30.0..50.0).contains(&t) {
            tracker.st = 4;
            tracker.q = lost;
        }
        if gap && t == 49.9 {
            frame.drop_pose(1);
        }
        if t == 50.0 {
            frame.extra.extend_from_slice(extra);
        }
    }));
    let [row] = losses(&recording, &[]).try_into().unwrap();
    row
}

#[test]
fn the_turn_at_the_recovery_is_split_into_yaw_and_tilt() {
    let after = turned(yawed(70.0), 0.0, 35.0);
    for sign in [1.0, -1.0] {
        let lost = turned(after, 6.0 * sign, 2.0 * sign);
        for lost in [lost, lost.map(|value| -value)] {
            let row = turn(lost, after, false, &[]);
            let [yaw, tilt] = numbers(&row, ["yaw_deg", "tilt_deg"]);
            assert_eq!([yaw, tilt], [6.0, 2.0], "{lost:?}");
            // The turn at the recovery is not a turn during the loss.
            assert_eq!(number(&row["turned_deg"]), 0.0);
        }
    }
    let lost = turned(after, 6.0, 2.0);
    let row = turn(lost, after, true, &[]);
    assert_eq!(row["end"], "recovered");
    assert_eq!([&row["yaw_deg"], &row["tilt_deg"]], [&Value::Null; 2]);
    assert_ne!(row["hold_cm"], Value::Null);
}

#[test]
fn orientations_in_two_spaces_are_not_compared() {
    let turned_space = |t: f64| {
        let Row::Space(mut row) = space(us(t), mr::SpaceCause::Calibration, 0.0) else {
            unreachable!()
        };
        row.calibration.as_mut().unwrap().yaw_rad = 1.0;
        Row::Space(row)
    };
    let row = turn(yawed(0.0), yawed(0.0), false, &[turned_space(50.0)]);
    assert_eq!([&row["yaw_deg"], &row["tilt_deg"]], [&Value::Null; 2]);

    // A new calibration during the loss is no turn of the tracker.
    let recording = Recording::new(&rows(60.0, 100, |t, frame| {
        frame.keep(1);
        if (30.0..50.0).contains(&t) {
            frame.tracker(1).st = 4;
        }
        if t == 40.0 {
            frame.extra.push(turned_space(t));
        }
    }));
    let rows = losses(&recording, &[]);
    assert_eq!(
        numbers(&rows[0], ["turned_deg", "yaw_deg", "tilt_deg"]),
        [0.0; 3]
    );
}

#[test]
fn overlaps_postures_and_the_hmd_are_timed() {
    let recording = Recording::new(&rows(70.0, 100, |t, frame| {
        let lost = |from: f64, to: f64| (from..to).contains(&t);
        for (dev, from, to) in [(1, 20.0, 50.0), (2, 25.0, 40.0), (3, 30.0, 35.0)] {
            if lost(from, to) {
                frame.tracker(dev).st = 4;
            }
        }
        let hmd = frame.hmd.as_mut().unwrap();
        hmd.p[1] = match t {
            t if t < 26.0 => 1.65,
            t if t < 32.0 => 1.2,
            _ => 0.5,
        };
        if lost(36.0, 39.0) {
            frame.hmd = None;
        }
    }));
    let rows = losses(&recording, &["--set", "loss_list_min_s=1"]);
    let others = ["zero", "one", "two_or_more"];
    let postures = ["low", "sit", "stand", "unknown"];
    let expected = [
        ([15.0, 10.0, 5.0], [15.0, 6.0, 6.0, 3.0]),
        ([0.0, 10.0, 5.0], [5.0, 6.0, 1.0, 3.0]),
        ([0.0, 0.0, 5.0], [3.0, 2.0, 0.0, 0.0]),
    ];
    assert_eq!(rows.len(), expected.len());
    for (row, (others_s, posture_s)) in rows.iter().zip(expected) {
        assert_eq!(numbers(&row["others_s"], others), others_s);
        assert_eq!(numbers(&row["posture_s"], postures), posture_s);
        assert_eq!(number(&row["hmd_lost_s"]), posture_s[3]);
    }
    // The same bounds as in `--long` can move the postures.
    let args = [
        "--set",
        "posture_low_m=1.21",
        "--set",
        "posture_stand_m=1.7",
    ];
    let row = &losses(&recording, &args)[0];
    assert_eq!(numbers(&row["posture_s"], postures), [21.0, 6.0, 0.0, 3.0]);
}

#[test]
fn the_largest_turn_the_distance_and_the_next_loss_are_reported() {
    let recording = sparse(
        300.0,
        |_| true,
        |t, frame| {
            let lost = |from: f64, to: f64| (from..to).contains(&t);
            frame.keep(2);
            let far = frame.tracker(2);
            // Turns to 25 degrees and comes back before the loss is over.
            if lost(30.0, 50.0) {
                far.st = 4;
                far.q = yawed(if lost(35.0, 36.0) { -25.0 } else { 3.0 });
            }
            far.p[0] = if t < 50.0 {
                0.0
            } else if t < 60.0 {
                // The HMD is 1.65 m up, so this is 2.6 m away from it.
                2.12
            } else {
                1.5
            };
            // Even a short loss is the next one; the third is too late.
            if lost(75.0, 75.5) || lost(80.0, 95.0) || lost(155.1, 170.0) || lost(230.0, 245.0) {
                far.st = 4;
            }
            if lost(80.0, 95.0) {
                frame.hmd = None;
            }
        },
    );
    let rows = losses(&recording, &[]);
    let next: Vec<_> = rows.iter().map(|row| row["next_loss_s"].as_f64()).collect();
    assert_eq!(next, [Some(25.0), None, Some(60.0), None]);
    assert_eq!(number(&rows[0]["turned_deg"]), 28.0);
    let far: Vec<_> = rows.iter().map(|row| row["far"].as_bool()).collect();
    assert_eq!(far, [Some(true), Some(false), Some(false), Some(false)]);

    // Without a usable HMD, or without a calibration, nobody knows.
    let hidden = Recording::new(&self::rows(60.0, 100, |t, frame| {
        frame.keep(1);
        if (30.0..50.0).contains(&t) {
            frame.tracker(1).st = 4;
        }
        if t >= 45.0 {
            frame.hmd = None;
        }
    }));
    assert_eq!(losses(&hidden, &[])[0]["far"], Value::Null);
}

#[test]
fn a_loss_after_fast_movement_is_marked() {
    // The dongle's speed for one pose, `before` seconds ahead of the loss.
    let fast = |speed: f32, before: f64| {
        let mut rows = rows(60.0, 100, |t, frame| {
            frame.keep(1);
            if (30.0..45.0).contains(&t) {
                frame.tracker(1).st = 4;
            }
        });
        for row in &mut rows {
            if let Row::Pose(pose) = row
                && pose.t == us(30.0 - before)
            {
                pose.v = Some([0.0, speed, 0.0]);
            }
        }
        losses(&Recording::new(&rows), &[])[0]["fast"].clone()
    };
    assert_eq!(fast(1.1, 0.1), true);
    assert_eq!(fast(1.1, 1.0), true);
    assert_eq!(fast(1.1, 1.1), false);
    assert_eq!(fast(1.0, 0.1), false);
}

/// The body sways, turns, and loses a foot twice, so that the estimates and the
/// fixed position differ.
fn moving() -> Recording {
    Recording::new(&rows(125.0, 100, |t, frame| {
        sway(t, frame);
        for tracker in &mut frame.trackers {
            tracker.q = yawed(25.0 * (t * 0.8).sin());
        }
        // The table groups losses by their length, so use one of each.
        if (65.0..80.3).contains(&t) || (95.0..120.7).contains(&t) {
            let foot = frame.tracker(3);
            foot.st = 4;
            // The dongle repeats the position it saw last.
            foot.p = [9.0, 9.0, 9.0];
        }
    }))
}

const VARIANTS: [&str; 8] = [
    "--set",
    "ridge_ready_samples=100",
    "--variant",
    "ridge=ridge,gate=turn",
    "--variant",
    "joint=joint",
    "--variant",
    "never=joint,gate=turn,ready_samples=100000",
];

#[test]
fn recoveries_match_the_table_of_recorded_losses() {
    let recording = moving();
    let options = options(&[&recording], &VARIANTS);
    let rows = losses(&recording, &VARIANTS);
    assert_eq!(rows.len(), 2);
    for variant in &options.variants {
        let tables = replay::recorded_losses(&recording.0, &options, variant).unwrap();
        let table = &tables["C / 3"];
        for (row, group) in rows.iter().zip(["5-20s", "20-60s"]) {
            let loss = &table[&format!("<0.3m/s/{group}")];
            assert_eq!(loss.count, 1);
            let cm = |value: &super::super::report::Distribution| {
                (value.median.unwrap() * 1000.0).round() / 10.0
            };
            assert_eq!(number(&row["length_s"]), loss.duration_s.median.unwrap());
            assert_eq!(number(&row["hold_cm"]), cm(&loss.recovery_hold_m));
            assert_eq!(
                number(&row["variants"][&variant.name]["recover_cm"]),
                cm(&loss.recovery_estimate_m)
            );
        }
    }
    // The values would not tell the variants apart if they were all the same.
    let recovered = |name: &str| number(&rows[1]["variants"][name]["recover_cm"]);
    assert!(recovered("ridge") + 1.0 < number(&rows[1]["hold_cm"]));
    assert_ne!(recovered("ridge"), recovered("never"));
}

#[test]
fn the_five_sources_fill_each_loss() {
    let rows = losses(&moving(), &VARIANTS);
    let sources = ["ridge_s", "joint_s", "still_s", "ood_s", "stop_s"];
    for row in &rows {
        assert_eq!(row["part"], "foot");
        let length = number(&row["length_s"]);
        let times = |name: &str| numbers(&row["variants"][name], sources);
        for name in ["ridge", "joint", "never"] {
            let total: f64 = times(name).iter().sum();
            assert!((total - length).abs() <= 0.1, "{name}: {total} {length}");
        }
        let [ridge, _, still, ..] = times("ridge");
        assert!(ridge > 0.0 && still > 0.0, "{row}");
        assert_eq!(times("joint")[0], 0.0);
        assert!(times("joint")[1] > 0.0);
        assert_eq!(times("never")[..2], [0.0; 2]);
    }
}

#[test]
fn a_change_of_host_changes_only_how_the_position_is_found() {
    // The new host is silent, restarts through state 3, and is lost soon after
    // it is tracked again.
    let recording = Recording::new(&rows(120.0, 100, |t, frame| {
        sway(t, frame);
        if t == 80.0 {
            let host = mr::Host { t: us(t), dev: 3 };
            frame.extra.push(Row::Host(host));
        }
        match t {
            t if t <= 80.0 => {}
            t if t < 86.0 => frame.drop_pose(3),
            t if t < 87.0 => frame.tracker(3).st = 3,
            t if (89.0..110.0).contains(&t) => frame.tracker(3).st = 4,
            _ => {}
        }
    }));
    let args = [
        "--set",
        "ridge_ready_samples=100",
        "--variant",
        "kept=ridge,gate=turn",
        "--variant",
        "discarded=ridge,gate=turn,role_restart_s=0",
    ];
    // `evaluate` fails if a variant changes what the recording says.
    let [row] = losses(&recording, &args).try_into().unwrap();
    assert_eq!(numbers(&row, ["start_s", "length_s"]), [89.0, 21.0]);
    assert_eq!(row["end"], "recovered");
    let found = |name: &str| {
        let [ridge, still] = numbers(&row["variants"][name], ["ridge_s", "still_s"]);
        ridge + still
    };
    assert!(found("kept") > 20.0, "{row}");
    assert_eq!(found("discarded"), 0.0, "{row}");
}
