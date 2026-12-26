use super::*;
use crate::motion_eval::long::tests::{Frame, Recording, rows};
use crate::motion_eval::parse_args;
use std::ffi::OsString;

const ORIGIN: u64 = 7_000_000;

/// Use the shared synthetic standing body and real JSONL reader. A nonzero
/// origin distinguishes relative argument seconds from recording timestamps.
fn recording(seconds: f64, edit: impl Fn(f64, &mut Frame)) -> Recording {
    let mut rows = rows(seconds, 100, edit);
    for row in &mut rows {
        match row {
            Row::Space(row) => row.t += ORIGIN,
            Row::Vr(row) => row.t += ORIGIN,
            Row::Pose(row) => row.t += ORIGIN,
            _ => {}
        }
    }
    Recording::new(&rows)
}

fn options(paths: &[&Recording], specs: &[&str], extra: &[&str]) -> Options {
    let args = paths
        .iter()
        .map(|path| path.0.as_os_str().to_owned())
        .chain(
            specs
                .iter()
                .flat_map(|spec| [OsString::from("--refit"), OsString::from(*spec)]),
        )
        .chain(extra.iter().map(|value| OsString::from(*value)));
    parse_args(args).unwrap().unwrap()
}

#[test]
fn undecided_and_after_end_refits_are_static_errors_without_input_details() {
    let recording = recording(40.0, |_, _| {});
    for spec in ["1:0:left:1/2/3:4/5/6", "1:40.000001:left:1/2/3:4/5/6"] {
        let mut options = options(&[&recording], &[spec], &[]);
        let error = prepare(&mut options).unwrap_err();
        assert_eq!(error, arguments::ERROR);
        assert!(!error.contains(recording.0.to_str().unwrap()));
        assert!(!error.contains(spec));
    }
}

#[test]
fn default_assignment_and_relative_time_do_not_depend_on_experimental_variants() {
    let recording = recording(40.0, |_, _| {});
    let first = "first=joint,part_votes=1000,part_foot_max_m=0.01,fit_watch=1";
    let second = "second=ridge,part_votes=1,fit_watch=0";
    let variants = [
        vec![],
        vec![
            "--set",
            "part_votes=1000",
            "--set",
            "part_foot_max_m=0.01",
            "--set",
            "fit_watch=1",
        ],
        vec!["--variant", first, "--variant", second],
        vec!["--variant", second, "--variant", first],
    ];
    for extra in variants {
        let mut options = options(&[&recording], &["1:25:left:1/2/3:4/5/6"], &extra);
        prepare(&mut options).unwrap();
        let [event] = options.resolved_refits.as_slice() else {
            panic!("one event must resolve");
        };
        assert_eq!(event.key, Key('B', 2));
        assert_eq!(event.at_us, ORIGIN + 25_000_000);
        assert_eq!(event.spec.at_us, 25_000_000);
        assert_eq!(event.spec.part, Part::Left);
        assert_eq!(event.path, recording.0);
    }
}

#[test]
fn duplicate_input_paths_keep_night_specific_refits_separate() {
    let recording = recording(40.0, |_, _| {});
    let mut options = options(
        &[&recording, &recording],
        &["1:25:left:1/0/0:0/0/0", "2:30:right:0/2/0:0/10/0"],
        &[],
    );
    prepare(&mut options).unwrap();
    assert_eq!(options.resolved_refits.len(), 2);
    for (index, key, at_us) in [(0, Key('B', 2), 25_000_000), (1, Key('C', 3), 30_000_000)] {
        let one = for_night(&options, index);
        let events = events_for_path(&one, &recording.0);
        let [event] = events.as_slice() else {
            panic!("each night must get only its own transform");
        };
        assert_eq!(event.spec.night, index + 1);
        assert_eq!(event.key, key);
        assert_eq!(event.at_us, ORIGIN + at_us);
    }
    assert_eq!(options.resolved_refits.len(), 2);
}

#[test]
fn a_later_real_assignment_change_does_not_retarget_the_earlier_event() {
    let recording = recording(150.0, |t, frame| {
        if t >= 40.0 {
            let left = frame.tracker(2).p;
            let right = frame.tracker(3).p;
            frame.tracker(2).p = right;
            frame.tracker(3).p = left;
        }
    });
    let mut options = options(
        &[&recording],
        &["1:25:left:1/0/0:0/0/0", "1:140:left:0/2/0:0/0/0"],
        &[],
    );
    prepare(&mut options).unwrap();
    let [before, after] = options.resolved_refits.as_slice() else {
        panic!("both real classifier assignments must resolve");
    };
    assert_eq!(before.key, Key('B', 2));
    assert_eq!(after.key, Key('C', 3));
    assert_eq!(before.spec.part, after.spec.part);
    assert_eq!(before.at_us, ORIGIN + 25_000_000);
    assert_eq!(after.at_us, ORIGIN + 140_000_000);
}

#[test]
fn crossing_uses_inclusive_start_minus_five_seconds_and_end_boundaries() {
    let recording = recording(40.0, |_, _| {});
    let mut options = options(&[&recording], &["1:25:left:1/0/0:0/0/0"], &[]);
    prepare(&mut options).unwrap();
    let events = events_for_path(&for_night(&options, 0), &recording.0);
    let at = events[0].at_us;
    assert!(crosses(&events, at + 5_000_000, at + 10_000_000));
    assert!(!crosses(&events, at + 5_000_001, at + 10_000_000));
    assert!(crosses(&events, at - 10_000_000, at));
    assert!(!crosses(&events, at - 10_000_000, at - 1));
}

#[test]
fn zero_refit_keeps_every_eligible_real_replay_interval_value() {
    let recording = recording(100.0, |t, frame| {
        let left = frame.tracker(2);
        left.q = [0.905_324_04, 0.117_918_454, 0.226_331_01, 0.339_496_52];
        left.p[0] += (0.02 * (t * 0.15).sin()) as f32;
    });
    let flags = [
        "--set",
        "part_votes=1",
        "--set",
        "ridge_ready_samples=5",
        "--variant",
        "off=ridge,fit_watch=0",
        "--variant",
        "on=ridge,fit_watch=1",
    ];
    let plain = options(&[&recording], &[], &flags);
    let mut changed = options(&[&recording], &["1:25:left:0/0/0:0/0/0"], &flags);
    prepare(&mut changed).unwrap();
    let events = events_for_path(&changed, &recording.0);
    let mut selected_plain = super::super::replay::selections(&plain).unwrap();
    let selected_changed = super::super::replay::selections(&changed).unwrap();
    let mut removed = 0;
    for (before, after) in selected_plain[0].iter_mut().zip(&selected_changed[0]) {
        for windows in before.windows.values_mut() {
            let original = windows.len();
            windows.retain(|w| !crosses(&events, w.start_us, w.end_us));
            removed += original - windows.len();
        }
        assert_eq!(
            before
                .windows
                .iter()
                .flat_map(|(key, windows)| windows.iter().map(move |window| (key, window)))
                .collect::<Vec<_>>(),
            after
                .windows
                .iter()
                .flat_map(|(key, windows)| windows.iter().map(move |window| (key, window)))
                .collect::<Vec<_>>()
        );
    }
    assert!(removed > 0);
    for (before, after) in plain.variants.iter().zip(&changed.variants) {
        let run = |options: &Options, variant, selection: &[_]| {
            super::super::replay::evaluate_night(options, Some(variant), false, None, 0, selection)
                .unwrap()
        };
        let before = run(&plain, before, &selected_plain[0]);
        let after = run(&changed, after, &selected_changed[0]);
        assert!(!before.intervals.is_empty());
        assert!(before.intervals.iter().any(|i| {
            i.tracker.starts_with('B')
                && ORIGIN + i.start_us > events[0].at_us + 5_000_000
                && i.estimate.model
        }));
        assert_eq!(before.intervals.len(), after.intervals.len());
        for (before, after) in before.intervals.iter().zip(&after.intervals) {
            let numeric_bits = |i: &crate::motion_eval::comparison::IntervalSample| {
                [
                    i.hold.mean_m,
                    i.hold.end_m,
                    i.hold.max_m,
                    i.early_hold_max_m,
                    i.estimate.mean_m,
                    i.estimate.end_m,
                    i.estimate.max_m,
                    i.estimate.turn_deg,
                    i.estimate.ood_s,
                ]
                .map(f64::to_bits)
            };
            assert_eq!(numeric_bits(before), numeric_bits(after));
            assert_eq!(
                before.estimate.score_m.map(f64::to_bits),
                after.estimate.score_m.map(f64::to_bits)
            );
            assert_eq!(
                before.estimate.turn_s.map(f64::to_bits),
                after.estimate.turn_s.map(f64::to_bits)
            );
            assert_eq!(
                before.estimate.swap_m.map(f64::to_bits),
                after.estimate.swap_m.map(f64::to_bits)
            );
            // Include all categorical fields, counts and interval identities.
            assert_eq!(format!("{before:?}"), format!("{after:?}"));
        }
    }
}

#[test]
fn actual_replay_reports_detection_and_accepted_save_cohorts() {
    let recording = recording(50.0, |_, _| {});
    let mut options = options(
        &[&recording],
        &["1:25:left:0/4/0:0/0/0"],
        &[
            "--set",
            "sample_hz=1",
            "--set",
            "part_votes=1",
            "--set",
            "fit_gap_s=1",
            "--set",
            "prior_min_samples=5",
            "--set",
            "ridge_ready_samples=1",
            "--set",
            "outlier_m=10",
            "--set",
            "ref_guard_jump_m=10",
            "--variant",
            "off=ridge,fit_watch=0",
            "--variant",
            "on=ridge,fit_watch=1",
        ],
    );
    prepare(&mut options).unwrap();
    let selected = super::super::replay::selections(&options).unwrap();
    for (index, variant) in options.variants.iter().enumerate() {
        let replay = super::super::replay::evaluate_night(
            &options,
            Some(variant),
            false,
            None,
            0,
            &selected[0],
        )
        .unwrap();
        let fit = replay.report.fit.unwrap();
        let night = &fit.nights[0];
        assert_eq!(night.variant, variant.name);
        let request = &night.refits[0];
        assert_eq!(request.tracker, "B");
        assert_eq!(request.at_s, 25.0);
        if index == 0 {
            assert_eq!(request.delay_s, None);
            assert!(night.parts.iter().all(|part| part.detected == 0));
        } else {
            let delay = request
                .delay_s
                .expect("the fifth bad stationary sample must detect refit");
            assert!((4.0..=6.1).contains(&delay), "delay={delay}");
            assert_eq!(
                night
                    .parts
                    .iter()
                    .find(|p| p.part == "left")
                    .unwrap()
                    .detected,
                1
            );
            assert!(
                night
                    .parts
                    .iter()
                    .filter(|p| p.part != "left")
                    .all(|p| p.detected == 0)
            );
        }
        assert!(!request.candidates.is_empty());
        for candidate in &request.candidates {
            assert_eq!(candidate.unknown, 0, "{candidate:?}");
            assert_eq!(candidate.before + candidate.after, candidate.samples);
        }
        let target: Vec<_> = request
            .candidates
            .iter()
            .filter(|c| c.target == "left")
            .collect();
        assert!(!target.is_empty());
        if index == 0 {
            assert!(target.iter().any(|c| c.before > 0 && c.after > 0));
        } else {
            assert!(
                target.iter().all(|c| c.before == 0 && c.after > 0),
                "{target:?}"
            );
        }
        let json = serde_json::to_string(&fit).unwrap();
        assert!(!json.contains(recording.0.to_str().unwrap()));
        assert!(!json.contains("offset_m"));
    }
}

#[test]
fn dense_replay_reports_separate_sets_and_actual_post_detection_errors() {
    let recording = recording(50.0, |_, _| {});
    let mut options = options(
        &[&recording],
        &["1:25:left:0/4/0:0/0/0"],
        &[
            "--dense",
            "5",
            "--lengths",
            "3",
            "--together-feet",
            "--together",
            "--set",
            "part_votes=1",
            "--set",
            "fit_gap_s=1",
            "--set",
            "sample_hz=1",
            "--set",
            "prior_min_samples=5",
            "--set",
            "ridge_ready_samples=1",
            "--set",
            "outlier_m=10",
            "--set",
            "ref_guard_jump_m=10",
            "--set",
            "fit_keep_samples=0",
            "--variant",
            "on=ridge,fit_watch=1",
        ],
    );
    prepare(&mut options).unwrap();
    let report = super::super::dense::evaluate(&options, options.dense.as_ref().unwrap()).unwrap();
    let fit = report.fit.as_ref().unwrap();
    let night = &fit.nights[0];
    assert!(night.skipped_intervals > 0);
    let request = &night.refits[0];
    assert!((4.0..=6.1).contains(&request.delay_s.unwrap()));
    for set in ["one", "feet", "all"] {
        let after: Vec<_> = request
            .windows
            .iter()
            .filter(|w| w.set == set && w.period == "after_5m" && w.intervals > 0)
            .collect();
        assert!(!after.is_empty(), "missing set {set}");
        for window in after {
            assert_eq!(window.length_s, 3.0);
            assert_eq!(window.intervals, window.estimate_end_cm.count);
            assert!(window.hold_max_cm.max.0.unwrap() <= 0.000_001);
            assert!(window.estimate_max_cm.max.0.unwrap() <= 0.01);
            let twenty = request
                .windows
                .iter()
                .find(|w| w.set == set && w.period == "after_20m" && w.tracker == window.tracker)
                .unwrap();
            assert_eq!(
                serde_json::to_value(&window.estimate_end_cm).unwrap(),
                serde_json::to_value(&twenty.estimate_end_cm).unwrap()
            );
        }
    }
    let mut jsonl = Vec::new();
    super::super::dense::report::write_intervals(&report, &mut jsonl).unwrap();
    let rows: Vec<serde_json::Value> = String::from_utf8(jsonl)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let metadata: Vec<_> = rows.iter().filter(|row| row["type"] == "fit").collect();
    assert_eq!(metadata.len(), 1);
    assert_eq!(metadata[0]["fit"], serde_json::to_value(fit).unwrap());
    assert!(
        rows.iter()
            .filter(|row| row["type"] != "fit")
            .all(|row| !row.as_object().unwrap().contains_key("fit"))
    );
}

#[test]
fn fit_without_refit_reports_part_counters_in_each_mode() {
    let recording = recording(35.0, |_, _| {});
    for flags in [
        vec![],
        vec!["--variant", "on=ridge"],
        vec!["--losses", "--variant", "on=ridge"],
        vec!["--runaways", "--variant", "on=ridge"],
    ] {
        let ridge = !flags.is_empty();
        let mut flags = flags;
        flags.extend([
            "--set",
            "fit_watch=1",
            "--set",
            "fit_gap_s=1",
            "--set",
            "part_votes=1",
            "--json",
        ]);
        let args = [recording.0.as_os_str().to_owned()]
            .into_iter()
            .chain(flags.iter().map(OsString::from));
        let mut json = Vec::new();
        super::super::run_with_diagnostics(args, &mut json, &mut Vec::new()).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json).unwrap();
        let fit = value
            .get("fit")
            .unwrap_or_else(|| &value["scenarios"][0]["actual"][0]["report"]["fit"]);
        let night = &fit["nights"][0];
        assert_eq!(night["parts"].as_array().unwrap().len(), 3);
        assert!(night["refits"].as_array().unwrap().is_empty());
        assert!(
            night["parts"]
                .as_array()
                .unwrap()
                .iter()
                .all(|part| part["created"] == u64::from(ridge) && part["detected"] == 0)
        );
    }
}

#[test]
fn nested_night_scoping_does_not_erase_a_second_night_event() {
    let recording = recording(40.0, |_, _| {});
    let mut options = options(&[&recording, &recording], &["2:25:left:0/4/0:0/0/0"], &[]);
    prepare(&mut options).unwrap();
    let once = for_night(&options, 1);
    let twice = for_night(&once, 0);
    assert_eq!(twice.evaluation_night, Some(2));
    assert_eq!(events_for_path(&twice, &recording.0).len(), 1);
}

#[test]
fn prior_construction_uses_each_nights_transform_and_swap_renames_fit_context() {
    let recording = recording(50.0, |_, _| {});
    let mut options = options(
        &[&recording, &recording],
        &["2:25:left:0/4/0:0/0/0"],
        &[
            "--set",
            "part_votes=1",
            "--set",
            "fit_gap_s=1",
            "--set",
            "sample_hz=1",
            "--set",
            "prior_min_samples=5",
            "--set",
            "ridge_ready_samples=1",
            "--set",
            "outlier_m=10",
            "--set",
            "ref_guard_jump_m=10",
            "--variant",
            "on=ridge,fit_watch=1",
        ],
    );
    prepare(&mut options).unwrap();
    let mut variant = options.variants[0].clone();
    variant.params.prior = 1.0;
    let records = super::super::prior::recordings(&options, &variant).unwrap();
    let base = |snapshot: &openut_space::estimate::PriorSnapshot, part| {
        snapshot
            .parts
            .iter()
            .find(|p| p.part == part)
            .unwrap()
            .subsets[0]
            .fit
            .as_ref()
            .unwrap()
            .target
            .clone()
    };
    assert!((base(&records[0], Part::Left).height_m - 0.15).abs() < 1e-7);
    assert!((base(&records[1], Part::Left).height_m - 0.19).abs() < 1e-7);
    // The production --prior path uses the same fixed night-specific inputs.
    options.prior = Some(super::super::PriorMode::Chain);
    let planned = super::super::prior::nights(&options, &[variant]).unwrap();
    assert_eq!(planned[0].as_ref().unwrap()[1], records[0]);
    let swapped = super::super::prior::inputs(&records, super::super::PriorMode::Chain, true);
    let right = swapped[1]
        .parts
        .iter()
        .find(|p| p.part == Part::Right)
        .unwrap();
    let left = records[0]
        .parts
        .iter()
        .find(|p| p.part == Part::Left)
        .unwrap();
    for (new, old) in right.subsets.iter().zip(&left.subsets) {
        // No-reference target keeps the same descriptor while its part name
        // and every context key change sides. Reference blocks are permuted by
        // the existing prior-swap implementation and covered by its tests.
        if new.references.is_empty() && old.references.is_empty() {
            let new = new.fit.as_ref().unwrap();
            let old = old.fit.as_ref().unwrap();
            assert_eq!(new.target, old.target);
            assert_eq!(
                new.context
                    .iter()
                    .find(|(p, _)| *p == Part::Right)
                    .unwrap()
                    .1,
                old.context
                    .iter()
                    .find(|(p, _)| *p == Part::Left)
                    .unwrap()
                    .1
            );
            assert_eq!(
                new.context
                    .iter()
                    .find(|(p, _)| *p == Part::Left)
                    .unwrap()
                    .1,
                old.context
                    .iter()
                    .find(|(p, _)| *p == Part::Right)
                    .unwrap()
                    .1
            );
        }
    }
}

#[test]
fn long_replay_uses_real_post_detection_intervals_for_fit_errors() {
    let recording = recording(180.0, |_, _| {});
    let mut options = options(
        &[&recording],
        &["1:25:left:0/4/0:0/0/0"],
        &[
            "--long",
            "--set",
            "long_learn_s=1",
            "--set",
            "long_step_s=60",
            "--set",
            "long_max_s=60",
            "--set",
            "part_votes=1",
            "--set",
            "fit_gap_s=1",
            "--set",
            "sample_hz=1",
            "--set",
            "prior_min_samples=5",
            "--set",
            "ridge_ready_samples=1",
            "--set",
            "outlier_m=10",
            "--set",
            "ref_guard_jump_m=10",
            "--set",
            "fit_keep_samples=0",
            "--variant",
            "on=ridge,fit_watch=1",
        ],
    );
    prepare(&mut options).unwrap();
    let report = super::super::long::evaluate(&options).unwrap();
    let fit = report.fit.as_ref().unwrap();
    let request = &fit.nights[0].refits[0];
    assert!((4.0..=6.1).contains(&request.delay_s.unwrap()));
    assert!(
        request
            .windows
            .iter()
            .any(|w| w.period == "after_5m" && w.intervals > 0)
    );
    for window in request.windows.iter().filter(|w| w.intervals > 0) {
        assert_eq!(window.length_s, 60.0);
        assert!(window.estimate_max_cm.max.0.unwrap() <= 0.01);
        assert!(window.hold_max_cm.max.0.unwrap() < 1e-6);
    }
    let mut jsonl = Vec::new();
    super::super::long::report::write_intervals(&report, &mut jsonl).unwrap();
    let last: serde_json::Value =
        serde_json::from_str(String::from_utf8(jsonl).unwrap().lines().last().unwrap()).unwrap();
    assert_eq!(last["type"], "fit");
    assert_eq!(last["fit"], serde_json::to_value(fit).unwrap());
}
