//! Where intervals start and end, and what they hide: LE-25 (3) to (5).

use super::*;

const SHORT_LEARNING: [&str; 2] = ["--set", "long_learn_s=30"];

fn seconds(us: u64) -> f64 {
    us as f64 / 1e6
}

fn starts(plan: &NightPlan) -> Vec<f64> {
    let mut starts: Vec<_> = plan.runs.iter().map(|run| seconds(run.start_us)).collect();
    starts.dedup();
    starts
}

#[test]
fn a_forty_minute_recording_starts_an_interval_in_every_ten_minutes() {
    let plan = planned(&record(2400.0, 500, |_, _| {}), &[]);
    // The first slot waits for five minutes of learning.
    assert_eq!(starts(&plan), [300.0, 600.0, 1200.0, 1800.0]);
    assert_eq!((plan.slots, plan.starts), (4, 4));
    for run in &plan.runs {
        let expected = if run.start_us == us(1800.0) {
            (600.0, Stop::End)
        } else {
            (900.0, Stop::Full)
        };
        assert_eq!((seconds(run.length_us()), run.stop), expected);
    }
}

#[test]
fn a_loss_at_the_slot_delays_the_start_until_ten_seconds_after_recovery() {
    let plan = planned(
        &record(700.0, 200, |t, frame| {
            if (600.0..600.6).contains(&t) {
                frame.tracker(2).st = 4;
            }
        }),
        &[],
    );
    // The last lost pose is at 600.4: five seconds of guard, five of truth.
    assert_eq!(starts(&plan), [300.0, 610.4]);
}

#[test]
fn no_interval_starts_within_five_minutes_of_a_discarded_model() {
    for event in [
        space(us(650.0), mr::SpaceCause::Calibration, 0.1),
        reconnected(us(650.0), 3),
        Row::SteamVr(mr::SteamVr {
            t: us(650.0),
            event: mr::SteamVrEvent::SpaceChanged,
            cause: None,
        }),
    ] {
        let recording = record(1300.0, 500, |t, frame| {
            if t == 650.0 {
                frame.extra.push(event.clone());
            }
            // Without a usable HMD, the second slot can only start late.
            if (600.0..651.0).contains(&t) {
                frame.hmd.as_mut().unwrap().ok = false;
            }
        });
        assert_eq!(starts(&planned(&recording, &[])), [300.0, 950.0, 1200.0]);
    }
    // State 3 discards the tracker's learning as well.
    let recording = record(1300.0, 500, |t, frame| {
        if (600.0..=650.0).contains(&t) {
            frame.tracker(1).st = 3;
        }
    });
    assert_eq!(starts(&planned(&recording, &[])), [300.0, 950.0, 1200.0]);
}

#[test]
fn a_slot_without_a_start_is_counted() {
    let plan = planned(
        &record(1500.0, 500, |t, frame| {
            if (600.0..1200.0).contains(&t) {
                frame.hmd.as_mut().unwrap().ok = false;
            }
        }),
        &[],
    );
    assert_eq!(starts(&plan), [300.0, 1200.0]);
    assert_eq!((plan.slots, plan.starts), (3, 2));
}

type Edit = Box<dyn Fn(f64, &mut Frame)>;

/// Learns for 30 seconds, then changes something 70 seconds later.
fn ending(edit: impl Fn(f64, &mut Frame)) -> NightPlan {
    planned(&record(140.0, 500, edit), &SHORT_LEARNING)
}

#[test]
fn every_ending_is_named_and_placed() {
    fn at(t: f64, row: Row) -> Edit {
        Box::new(move |now, frame| {
            if now == t {
                frame.extra.push(row.clone());
            }
        })
    }
    /// Edits the frames in `[from, to)`.
    fn during(from: f64, to: f64, edit: fn(&mut Frame)) -> Edit {
        Box::new(move |now, frame| {
            if (from..to).contains(&now) {
                edit(frame);
            }
        })
    }
    let steamvr = |event| {
        at(
            100.0,
            Row::SteamVr(mr::SteamVr {
                t: us(100.0),
                event,
                cause: None,
            }),
        )
    };
    let calibration = space(us(100.0), mr::SpaceCause::Calibration, 0.1);
    let state_3 = |frame: &mut Frame| frame.tracker(2).st = 3;
    let silent = |frame: &mut Frame| frame.drop_pose(2);
    let not_worn = |frame: &mut Frame| frame.hmd.as_mut().unwrap().worn = false;
    let not_valid = |frame: &mut Frame| frame.hmd.as_mut().unwrap().ok = false;
    let absent = |frame: &mut Frame| frame.hmd = None;
    // HMD rows are 0.5 seconds apart here, longer than a value stays usable, so
    // the last value marks when the HMD was taken off.
    for (name, edit, end, stop) in [
        ("nothing", during(0.0, 0.0, silent), 140.0, Stop::End),
        ("calibration", at(100.0, calibration), 100.0, Stop::Reset),
        (
            "space change",
            steamvr(mr::SteamVrEvent::SpaceChanged),
            100.0,
            Stop::Reset,
        ),
        (
            "SteamVR exit",
            steamvr(mr::SteamVrEvent::Disconnected),
            100.0,
            Stop::Reset,
        ),
        (
            "reconnect",
            at(100.0, reconnected(us(100.0), 2)),
            100.0,
            Stop::Reconnect,
        ),
        (
            "state 3",
            during(100.0, 999.0, state_3),
            100.0,
            Stop::Reconnect,
        ),
        (
            "one second without a pose",
            during(100.5, 101.0, silent),
            100.0,
            Stop::Reconnect,
        ),
        (
            "poses that never return",
            during(100.5, 999.0, silent),
            100.0,
            Stop::Reconnect,
        ),
        (
            "HMD taken off",
            during(100.0, 110.5, not_worn),
            99.5,
            Stop::Idle,
        ),
        (
            "no HMD in the recording",
            during(100.0, 110.0, absent),
            99.5,
            Stop::Idle,
        ),
        (
            "HMD off for less than ten seconds",
            during(100.0, 109.0, not_worn),
            140.0,
            Stop::End,
        ),
        (
            "HMD position lost",
            during(100.0, 130.0, not_valid),
            140.0,
            Stop::End,
        ),
    ] {
        let plan = ending(edit);
        assert_eq!(starts(&plan), [30.0], "{name}");
        for run in &plan.runs {
            // Only the hidden trackers' own gaps end an interval.
            let expected = if stop == Stop::Reconnect && !run.hides(2) {
                (140.0, Stop::End)
            } else {
                (end, stop)
            };
            assert_eq!((seconds(run.end_us), run.stop), expected, "{name}");
        }
    }
}

#[test]
fn taking_the_hmd_off_ends_the_interval_at_the_first_row_that_says_so() {
    let recording = record(120.0, 100, |t, frame| {
        frame.keep(1);
        if t >= 100.0 {
            frame.hmd.as_mut().unwrap().worn = false;
        }
    });
    let plan = planned(&recording, &SHORT_LEARNING);
    assert_eq!(
        (plan.runs[0].end_us, plan.runs[0].stop),
        (us(100.0), Stop::Idle)
    );
}

#[test]
fn intervals_under_a_minute_are_only_counted() {
    for (at, intervals, short, rows) in [(89.5, 0, 3, 0), (90.0, 3, 0, 8)] {
        let recording = record(140.0, 500, |t, frame| {
            if t == at {
                frame
                    .extra
                    .push(space(us(at), mr::SpaceCause::Calibration, 0.1));
            }
        });
        let Output { json, lines, .. } = evaluated(&[&recording], &SHORT_LEARNING);
        let one = &json["sets"][0];
        assert_eq!(one["set"], "one");
        assert_eq!(one["intervals"], intervals, "{at}");
        assert_eq!(one["shorter_than_60_s"], short, "{at}");
        assert_eq!(one["reset"], intervals, "{at}");
        assert_eq!(lines.len(), rows);
    }
}

#[test]
fn every_variant_is_measured_over_the_same_intervals() {
    let recording = record(140.0, 500, sway);
    let rows = lines(
        &[&recording],
        &[
            "--set",
            "long_learn_s=30",
            "--variant",
            "a=joint",
            "--variant",
            "b=ridge,gate=turn,part_votes=60,turn_deg=1",
        ],
    );
    assert_eq!(rows.len(), 8);
    for row in rows {
        assert_eq!(row["variants"].as_object().unwrap().len(), 2);
        assert_eq!(row["length_s"], 110.0);
        // Neither variant had settled the parts by the start.
        assert_ne!(row["part"], "unknown");
    }
}

fn sets(plan: &NightPlan) -> Vec<(HiddenSet, Vec<(u8, BodyPart)>)> {
    plan.runs
        .iter()
        .map(|run| {
            let hidden = run.hidden.iter().map(|t| (t.key.1, t.part)).collect();
            (run.set, hidden)
        })
        .collect()
}

#[test]
fn hidden_sets_follow_the_trackers_connected_at_the_start() {
    use BodyPart::{Foot, Torso, Unknown};
    use HiddenSet::{All, Feet, One};
    assert_eq!(
        sets(&ending(|_, _| {})),
        [
            (One, vec![(1, Torso)]),
            (One, vec![(2, Foot)]),
            (One, vec![(3, Foot)]),
            (Feet, vec![(2, Foot), (3, Foot)]),
            (All, vec![(1, Torso), (2, Foot), (3, Foot)]),
        ]
    );
    // Three trackers at one height never settle which is the torso.
    assert_eq!(
        sets(&ending(|_, frame| {
            for tracker in &mut frame.trackers {
                tracker.p[1] = 0.8;
            }
        })),
        [
            (One, vec![(1, Unknown)]),
            (One, vec![(2, Unknown)]),
            (One, vec![(3, Unknown)]),
            (All, vec![(1, Unknown), (2, Unknown), (3, Unknown)]),
        ]
    );
    assert_eq!(
        sets(&ending(|_, frame| frame.keep(2))),
        [
            (One, vec![(1, Unknown)]),
            (One, vec![(2, Unknown)]),
            (All, vec![(1, Unknown), (2, Unknown)]),
        ]
    );
    assert_eq!(
        sets(&ending(|_, frame| frame.keep(1))),
        [(One, vec![(1, Unknown)])]
    );
    // A foot that went silent before the start is not hidden with the others.
    assert_eq!(
        sets(&ending(|t, frame| {
            if t > 25.0 {
                frame.drop_pose(3);
            }
        })),
        [
            (One, vec![(1, Torso)]),
            (One, vec![(2, Foot)]),
            (All, vec![(1, Torso), (2, Foot)]),
        ]
    );
}

#[test]
fn hidden_trackers_are_never_references_and_the_others_stay() {
    let replayed = replayed(&record(100.0, 200, sway), &SHORT_LEARNING);
    for (set, dev, expected) in [
        (HiddenSet::One, 1, vec![2, 3]),
        (HiddenSet::One, 2, vec![1, 3]),
        (HiddenSet::Feet, 2, vec![1]),
        (HiddenSet::Feet, 3, vec![1]),
        (HiddenSet::All, 1, vec![]),
        (HiddenSet::All, 3, vec![]),
    ] {
        let poses = replayed.poses(set, dev);
        assert_eq!(poses.len(), 350, "{set:?} {dev}");
        assert_eq!(poses[0].at_us, us(30.0));
        for pose in poses {
            assert_eq!(pose.references, expected, "{set:?} {dev} {}", pose.at_us);
        }
    }
}

#[test]
fn bad_truth_only_removes_its_own_time() {
    let turning = |t: f64, frame: &mut Frame| {
        sway(t, frame);
        // Turning starts the estimate, so that the output keeps moving.
        frame.tracker(2).q = yawed(30.0 * (t * 0.7).sin());
    };
    let args = [
        "--set",
        "long_learn_s=30",
        "--set",
        "ridge_ready_samples=100",
        "--variant",
        "v=ridge,gate=turn",
    ];
    let foot = |run: &RunPlan| run.set == HiddenSet::One && run.hides(2);
    let clean = replayed_only(&record(100.0, 100, turning), &args, foot);
    let dirty = replayed_only(
        &record(100.0, 100, |t, frame| {
            turning(t, frame);
            let foot = frame.tracker(2);
            if (50.0..50.6).contains(&t) {
                foot.st = 4;
            }
            if t >= 70.0 {
                foot.p[2] += 0.3;
            }
        }),
        &args,
        foot,
    );
    for run in &dirty.plan.runs {
        assert_eq!((run.end_us, run.stop), (us(100.0), Stop::End));
    }
    let a = clean.poses(HiddenSet::One, 2);
    let b = dirty.poses(HiddenSet::One, 2);
    assert_eq!((a.len(), b.len()), (700, 700));
    let mut moved = 0.0_f64;
    for (clean, dirty) in a.iter().zip(&b) {
        assert_eq!(clean.at_us, dirty.at_us);
        assert_eq!(clean.position, dirty.position);
        moved = moved.max((clean.position - a[0].position).norm());
        assert!(clean.usable);
        // The last lost pose is at 50.5, and the jump is one pose.
        let excluded = (us(50.0)..us(55.5)).contains(&dirty.at_us)
            || (us(70.0)..us(75.0)).contains(&dirty.at_us);
        assert_eq!(dirty.usable, !excluded, "{}", dirty.at_us);
    }
    assert!(moved > 0.1, "{moved}");
    let counted = |replayed: &Replayed| replayed.measured(HiddenSet::One, 2).samples.len();
    assert_eq!((counted(&clean), counted(&dirty)), (700, 700 - 55 - 50));
}
