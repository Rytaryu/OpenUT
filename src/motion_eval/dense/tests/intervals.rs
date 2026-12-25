//! Which intervals there are and what they hide: LE-30 (2), (3), (6) and (9).

use openut_space::estimate::{EstimateOutput, ReferenceId};

use super::super::super::long::tests::rows;
use super::super::super::long::{BodyPart, HiddenSet};
use super::super::super::replay::{Context, Key, Learning, new_estimator};
use super::super::super::select::{select, spacing_us};
use super::super::masked::{Seen, replay};
use super::super::plan::RunPlan;
use super::*;
use crate::motion_record::{Gap, Reader, Row};

/// A body that sways and turns its feet, so that every model has an answer.
pub(super) fn moving(t: f64, frame: &mut Frame) {
    sway(t, frame);
    frame.tracker(1).q = yawed(12.0 * (t * 0.23).sin());
    frame.tracker(2).q = yawed(40.0 * (t * 0.31).sin());
    frame.tracker(3).q = yawed(35.0 * (t * 0.43).cos());
}

/// Without a calibration nothing is learned, which only makes the tests that do
/// not look at the models faster.
fn uncalibrated(mut rows: Vec<Row>) -> Recording {
    for row in &mut rows {
        if let Row::Space(space) = row {
            space.calibration = None;
        }
    }
    Recording::new(&rows)
}

const READY: [&str; 6] = [
    "--set",
    "ridge_ready_samples=100",
    "--variant",
    "r=ridge,gate=turn",
    "--variant",
    "j=joint",
];

#[test]
fn a_ten_minute_recording_starts_an_interval_at_every_usable_five_seconds() {
    let recording = record(600.0, 100, |t, frame| {
        frame.keep(2);
        sway(t, frame);
        // Half a second without tracking takes away every interval that has it
        // between five seconds before the start and the end.
        if (100.0..100.5).contains(&t) {
            frame.tracker(2).st = 4;
        }
    });
    let plan = planned(&recording, &["--dense", "5"]);
    let all: Vec<_> = every(5.0, 5.0, 570.0).collect();
    assert_eq!(starts(&plan, 1, 30.0), all);
    let clear: Vec<_> = every(5.0, 5.0, 65.0)
        .chain(every(5.0, 110.0, 570.0))
        .collect();
    assert_eq!(starts(&plan, 2, 30.0), clear);
    let counts = &plan.counts[&(Key('B', 2), us(30.0))];
    // The grid has 121 starts, up to the last row at 600 seconds.
    assert_eq!((counts.starts, counts.used), (121, 106));
    assert_eq!((counts.rejected.state, counts.rejected.coverage), (8, 7));
    // The time that a length needs decides alone: ten seconds fit more often.
    let short: Vec<_> = every(5.0, 5.0, 85.0)
        .chain(every(5.0, 110.0, 590.0))
        .collect();
    assert_eq!(starts(&plan, 2, 10.0), short);
}

#[test]
fn intervals_are_usable_under_the_same_conditions_as_the_ordinary_ones() {
    let mut rows = rows(400.0, 100, |t, frame| {
        sway(t, frame);
        let near = |at: f64| (t - at).abs() < 0.01;
        if near(47.3) {
            frame.tracker(1).p[0] += 0.4;
        }
        if (120.0..121.5).contains(&t) {
            frame.drop_pose(2);
        }
        if (171.0..171.3).contains(&t) {
            frame.hmd.as_mut().unwrap().p[0] += 4.0;
        }
        if near(230.0) {
            frame.tracker(3).st = 4;
        }
        if t > 333.3 {
            frame.drop_pose(3);
        }
        if t < 71.7 {
            frame.drop_pose(2);
        }
    });
    rows.push(Row::Gap(Gap::client_queue(us(285.0), 1)));
    rows.sort_by_key(|row| row.t().unwrap_or(0));
    let recording = uncalibrated(rows);
    let options = options(&[&recording], &["--dense", "5"]);
    let mut found = 0;
    for length in super::super::super::replay::LENGTHS {
        // One length on the ordinary grid, whose windows never overlap.
        let dense = DenseSettings {
            step_us: spacing_us(length),
            lengths_us: vec![length],
            ..options.dense.clone().unwrap()
        };
        let plan = plan(&recording.0, 1, &options.long_settings, &dense).unwrap();
        let ordinary = select(&recording.0, length).unwrap();
        for (key, windows) in &ordinary.windows {
            let expected: Vec<_> = windows
                .iter()
                .map(|window| window.start_us as f64 / 1e6)
                .collect();
            found += expected.len();
            assert_eq!(starts(&plan, key.1, length as f64 / 1e6), expected);
            let counts = &plan.counts[&(*key, length)];
            assert_eq!(counts.used, windows.len() as u64);
            let slots = 1 + us(400.0) / spacing_us(length);
            assert_eq!(counts.starts, slots);
        }
    }
    assert!(found > 40, "{found}");
}

#[test]
fn a_damaged_time_ends_the_starts_instead_of_the_command() {
    let rows = rows(30.0, 100, sway);
    let usable = [5.0, 10.0, 15.0, 20.0];
    for damaged in [us(1e12), u64::MAX] {
        let mut rows = rows.clone();
        let mut late = rows.pop().unwrap();
        let Row::Pose(pose) = &mut late else {
            panic!("the last row is a pose");
        };
        pose.t = damaged;
        rows.push(late);
        let recording = Recording::new(&rows);
        let options = options(&[&recording], &["--dense", "5", "--lengths", "10"]);
        let plan = planned(&recording, &["--dense", "5", "--lengths", "10"]);
        assert_eq!(starts(&plan, 1, 10.0), usable);
        evaluate(&options, options.dense.as_ref().unwrap()).unwrap();
    }
}

/// Hides `run` alone, from a replay of the whole recording with one estimator.
fn alone(recording: &Recording, options: &Options, run: &RunPlan) -> Vec<(Key, u64, [u64; 3])> {
    let mut estimator = new_estimator(options, Some(&options.variants[0]), None).unwrap();
    let mut context = Context::default();
    let mut found = Vec::new();
    let mut started = false;
    for record in Reader::open(&recording.0).unwrap() {
        let record = record.unwrap();
        let t = record.row.t().unwrap_or(0);
        if t >= run.end_us {
            break;
        }
        if t >= run.start_us && !std::mem::replace(&mut started, true) {
            context = context.fork_hiding(|dev| run.hides(dev));
        }
        context.before_row(&record, &mut estimator);
        Learning::reconnect(&record.row, &mut estimator);
        let Row::Pose(pose) = &record.row else {
            continue;
        };
        let key = Key(pose.slot, pose.dev.unwrap());
        let hidden = started && run.hides(u32::from(key.1));
        let value = context
            .convert(pose, record.space.as_deref(), hidden)
            .unwrap();
        let output = estimator.step(value.sample, &context.refs());
        if hidden {
            found.push((key, t, bits(&output)));
        }
        context.remember(key, value.sample, &output);
    }
    found
}

fn bits(output: &EstimateOutput) -> [u64; 3] {
    let p = output.position;
    [p.x, p.y, p.z].map(f64::to_bits)
}

#[test]
fn each_copy_equals_a_replay_that_hides_only_its_interval() {
    let recording = record(66.0, 100, moving);
    let args = [
        &["--dense", "5", "--together", "--together-feet"],
        &READY[..],
    ]
    .concat();
    let options = options(&[&recording], &args);
    let plan = planned(&recording, &args);
    let runs = plan.runs(true, true);
    let mut seen = vec![Vec::new(); runs.len()];
    let variant = &options.variants[0];
    replay(&recording.0, &options, variant, None, &runs, &mut |pose| {
        let Seen::Hidden {
            run,
            key,
            sample,
            output,
            ..
        } = pose
        else {
            return;
        };
        let index = runs.iter().position(|other| std::ptr::eq(other, run));
        seen[index.unwrap()].push((key, sample.at_us, bits(output)));
    })
    .unwrap();
    // Thirty seconds long and starting well after the models became ready.
    let late = |run: &&RunPlan| run.start_us == us(35.0);
    assert_eq!(runs.iter().filter(late).count(), 5);
    for set in HiddenSet::ALL {
        let (index, run) = runs
            .iter()
            .enumerate()
            .rfind(|(_, run)| late(run) && run.set == set)
            .unwrap();
        assert_eq!(run.end_us, us(65.0));
        let expected = alone(&recording, &options, run);
        let hidden = match set {
            HiddenSet::One => 1,
            HiddenSet::Feet => 2,
            HiddenSet::All => 3,
        };
        assert_eq!(expected.len(), 300 * hidden);
        assert_eq!(seen[index], expected, "{set:?}");
        // The estimate follows the body instead of staying where it was.
        let positions: std::collections::BTreeSet<_> = expected.iter().map(|p| p.2).collect();
        assert!(positions.len() > 100);
    }
}

#[test]
fn shared_starts_measure_the_same_as_the_ordinary_intervals() {
    let recording = record(84.0, 100, moving);
    let args = |extra: &[&'static str]| [extra, &["--intervals"], &READY[..4]].concat();
    let ordinary = json_lines(&output(&[&recording], &args(&["--together"])));
    let dense = json_lines(&output(
        &[&recording],
        &args(&["--dense", "10", "--together", "--lengths", "10,0.6,3,30"]),
    ));
    let key = |row: &Value| {
        ["tracker", "length_s", "start_s", "together"].map(|column| row[column].to_string())
    };
    let mut compared = 0;
    for row in &ordinary {
        let same = dense.iter().find(|other| key(other) == key(row)).unwrap();
        for (column, value) in row.as_object().unwrap() {
            let mut other = same[column].clone();
            // The dense rows only add columns.
            let errors: Vec<_> = match column.as_str() {
                "hold" => vec![&mut other],
                "variants" => other.as_object_mut().unwrap().values_mut().collect(),
                _ => Vec::new(),
            };
            for errors in errors {
                let errors = errors.as_object_mut().unwrap();
                assert!(errors.remove("over_30").is_some());
                assert!(errors.remove("within_10").is_some());
            }
            assert_eq!(&other, value, "{column} of {:?}", key(row));
        }
        compared += 1;
    }
    // Two sets of three trackers, with every length that fits.
    assert_eq!(compared, 6 * (2 + 2 + 2 + 1));
}

#[test]
fn segments_name_the_intervals_that_are_at_least_half_inside() {
    let recording = uncalibrated(rows(200.0, 100, sway));
    let evaluated = evaluated(
        &[&recording, &recording],
        &[
            "--dense",
            "5",
            "--segment",
            "a=1:50-80",
            "--segment",
            "b_2=1:80-90.5",
            "--segment",
            "a=2:100-1000",
            "--variant",
            "v=joint",
        ],
    );
    let named = |night: u64, name: &str, length: f64| -> Vec<f64> {
        of(&evaluated.lines, "one", 1)
            .filter(|row| {
                row["night"] == night && row["length_s"] == length && row["segment"] == name
            })
            .map(|row| row["start_s"].as_f64().unwrap())
            .collect()
    };
    // At 75, half of the ten seconds is in each segment. The first one has it.
    assert_eq!(
        named(1, "a", 10.0),
        [45.0, 50.0, 55.0, 60.0, 65.0, 70.0, 75.0]
    );
    assert_eq!(named(1, "b_2", 10.0), [80.0, 85.0]);
    assert_eq!(
        named(1, "a", 30.0),
        [35.0, 40.0, 45.0, 50.0, 55.0, 60.0, 65.0]
    );
    assert!(named(1, "b_2", 30.0).is_empty());
    assert_eq!(named(2, "a", 10.0).len(), 20);
    // The tables keep the segments apart from everything outside them.
    let groups = evaluated.json["groups"].as_array().unwrap();
    let count = |night: Value, segment: Value| -> u64 {
        groups
            .iter()
            .filter(|group| {
                group["night"] == night
                    && group["segment"] == segment
                    && group["length_s"] == 10.0
                    && group["variant"] == "v"
                    && ["novel", "posture", "motion"]
                        .iter()
                        .all(|name| group[*name] == "all")
            })
            .map(|group| group["intervals"].as_u64().unwrap())
            .sum()
    };
    let outside = 38 - 7 - 2;
    assert_eq!(count(1.into(), "a".into()), 3 * 7);
    assert_eq!(count(1.into(), "b_2".into()), 3 * 2);
    assert_eq!(count(1.into(), Value::Null), 3 * outside);
    assert_eq!(count(Value::Null, "a".into()), 3 * (7 + 20));
}

#[test]
fn skipped_ranges_are_counted_and_never_measured() {
    let recording = uncalibrated(rows(200.0, 100, sway));
    let plan = |skip: &[&str]| planned(&recording, &[&["--dense", "5"], skip].concat());
    let base = plan(&[]);
    let skipped = plan(&[
        "--skip",
        "1:50-60:B",
        "--skip",
        "1:150-150.1",
        "--skip",
        "1:0-0.1",
    ]);
    // Touching the range is not overlapping it.
    let clear = |ranges: &[(f64, f64)], length: f64| -> Vec<f64> {
        every(5.0, 5.0, 200.0 - length)
            .filter(|t| ranges.iter().all(|(a, b)| *t >= *b || t + length <= *a))
            .collect()
    };
    let everywhere = [(150.0, 150.1)];
    let foot = [(50.0, 60.0), (150.0, 150.1)];
    for length in [10.0, 30.0] {
        for (dev, slot, ranges) in [
            (1, 'A', &everywhere[..]),
            (2, 'B', &foot),
            (3, 'C', &everywhere),
        ] {
            assert_eq!(starts(&skipped, dev, length), clear(ranges, length));
            let key = (Key(slot, dev), us(length));
            let (all, left) = (&base.counts[&key], &skipped.counts[&key]);
            assert_eq!(all.skipped, 0);
            assert!(left.skipped > 0);
            assert_eq!(left.used + left.skipped, all.used);
            assert_eq!(left.rejected, all.rejected);
        }
    }
    let count = |plan: &NightPlan, dev| plan.counts[&(Key('B', dev), us(10.0))].skipped;
    assert_eq!(count(&skipped, 2), 3 + 2);
    // Another night's range changes nothing.
    let options = options(
        &[&recording, &recording],
        &["--dense", "5", "--skip", "2:0-200"],
    );
    let nights = evaluate(&options, options.dense.as_ref().unwrap()).unwrap();
    let json = serde_json::to_value(nights).unwrap();
    for row in json["counts"].as_array().unwrap() {
        let used = row["used"].as_u64().unwrap();
        assert_eq!(used == 0, row["night"] == 2);
        assert_eq!(row["skipped"] == 0, row["night"] == 1);
    }
}

#[test]
fn hidden_feet_leave_the_torso_as_their_only_tracker_reference() {
    let recording = record(66.0, 100, moving);
    let args = [
        &["--dense", "5", "--lengths", "10", "--together-feet"],
        &READY[..],
    ]
    .concat();
    let options = options(&[&recording], &args);
    let plan = planned(&recording, &args);
    // Until the parts are known, the starts are only counted.
    let unknown = plan.starts.iter().filter(|start| start.torso.is_none());
    let unknown = unknown.count() as u64;
    assert!(unknown > 0 && unknown < plan.starts.len() as u64);
    assert_eq!(plan.without_torso(us(10.0)), unknown);
    let runs = plan.runs(false, true);
    let feet: Vec<_> = runs
        .iter()
        .filter(|run| run.set == HiddenSet::Feet)
        .collect();
    assert_eq!(feet.len() as u64 + unknown, plan.starts.len() as u64);
    for run in &feet {
        assert_eq!([1, 2, 3].map(|dev| run.hides(dev)), [false, true, true]);
        let targets: Vec<_> = run.targets.iter().map(|t| (t.key.1, t.part)).collect();
        assert_eq!(targets, [(2, BodyPart::Foot), (3, BodyPart::Foot)]);
    }
    let mut hidden = 0;
    let variant = &options.variants[0];
    replay(&recording.0, &options, variant, None, &runs, &mut |pose| {
        let Seen::Hidden {
            run, references, ..
        } = pose
        else {
            return;
        };
        let trackers: Vec<_> = references
            .iter()
            .filter(|reference| reference.valid)
            .filter_map(|reference| match reference.id {
                ReferenceId::Tracker(dev) => Some(dev),
                _ => None,
            })
            .collect();
        match run.set {
            HiddenSet::Feet => {
                hidden += 1;
                assert_eq!(trackers, [1]);
            }
            _ => assert_eq!(trackers.len(), 2),
        }
    })
    .unwrap();
    assert_eq!(hidden, 2 * 100 * feet.len());
    let json = evaluated(&[&recording], &args).json;
    let row = &json["feet"][0];
    assert_eq!((&row["night"], &row["length_s"]), (&1.into(), &10.0.into()));
    assert_eq!(row["without_torso"], unknown);
}

#[test]
fn every_variant_gets_the_same_intervals_whatever_it_learns() {
    let recording = record(80.0, 100, moving);
    let args = |variants: &[&'static str]| [&["--dense", "5"][..], variants].concat();
    let rows = |variants: &[&'static str]| -> Vec<Vec<String>> {
        evaluated(&[&recording], &args(variants))
            .lines
            .iter()
            .map(|row| {
                let columns = row.as_object().unwrap().iter();
                columns
                    .filter(|(name, _)| *name != "variants")
                    .map(|(name, value)| format!("{name}={value}"))
                    .collect()
            })
            .collect()
    };
    let one = rows(&["--variant", "v=joint"]);
    assert!(one.len() > 60);
    let other = rows(&[
        "--variant",
        "a=ridge,gate=turn,unseen=stand,ridge_mu=0.1,ridge_hip=0",
        "--variant",
        "b=ridge,ridge_ready_samples=50,learn_guard=0",
        "--set",
        "runaway=true",
    ]);
    assert_eq!(one, other);
}
