//! What an interval measures: LE-25 (2), (6) to (9) and (14).

use super::*;

/// No model ever becomes ready, so the estimate is the fixed position.
const NO_MODEL: [&str; 6] = [
    "--set",
    "long_learn_s=30",
    "--set",
    "ready_samples=1000000",
    "--variant",
    "v=joint",
];

fn with<'a>(args: &[&'a str], more: &[&'a str]) -> Vec<&'a str> {
    args.iter().chain(more).copied().collect()
}

/// The group of one tracker, over every night unless `night` says otherwise.
fn group<'a>(report: &'a Value, night: Option<u64>, posture: &str, variant: &str) -> &'a Value {
    report["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| {
            group["night"].as_u64() == night
                && group["set"] == "one"
                && group["posture"] == posture
                && group["variant"] == variant
        })
        .unwrap()
}

#[test]
fn the_first_ninety_seconds_equal_a_ninety_second_loss() {
    use super::super::super::replay::observe_artificial;
    let edit = |t: f64, frame: &mut Frame| {
        sway(t, frame);
        frame.tracker(2).q = yawed(40.0 * (t * 0.31).sin());
    };
    // Only the time up to 200 seconds is compared. After that, frames are as far
    // apart as one connection allows, and gaps keep the ninety-second grid from
    // starting more losses.
    let mut rows = rows(200.0, 100, edit);
    let sparse = super::rows(1010.0, 900, edit);
    rows.extend(
        sparse
            .into_iter()
            .filter(|row| row.t().is_some_and(|t| t > us(200.0))),
    );
    rows.extend(
        (205..1010)
            .step_by(50)
            .map(|t| Row::Gap(mr::Gap::client_queue(us(t.into()), 1))),
    );
    rows.sort_by_key(|row| row.t().unwrap_or(0));
    let recording = Recording::new(&rows);
    // The ninety-second grid also has a loss at 110 seconds.
    let args = [
        "--set",
        "long_learn_s=110",
        "--variant",
        "v=ridge,gate=turn",
    ];
    let long = replayed_only(&recording, &args, |run| {
        run.start_us == us(110.0) && run.set == HiddenSet::One && run.hides(2)
    });
    let run = &long.plan.runs[0];
    assert_eq!((run.length_us(), run.stop), (us(900.0), Stop::Full));
    let long: Vec<_> = long
        .poses(HiddenSet::One, 2)
        .iter()
        .filter(|pose| pose.at_us < us(200.0))
        .map(|pose| (pose.at_us, pose.position))
        .collect();
    let options = options(&[&recording], &args);
    let mut short = Vec::new();
    observe_artificial(
        &recording.0,
        us(90.0),
        &options,
        &options.variants[0],
        false,
        &mut |target, sample, _, output| {
            if target.1 == 2 && sample.dev == 2 {
                short.push((sample.at_us, output.position));
            }
        },
    )
    .unwrap();
    let bits = |poses: &[(u64, Vec3)]| -> Vec<_> {
        poses
            .iter()
            .map(|(t, p)| (*t, p.x.to_bits(), p.y.to_bits(), p.z.to_bits()))
            .collect()
    };
    assert_eq!(long.len(), 900);
    assert_eq!(bits(&long), bits(&short));
    assert!(long.iter().any(|(_, p)| (*p - long[0].1).norm() > 0.05));
}

/// Moves one tracker along X by the given distance after each time since the
/// start at 30 seconds. Steps of up to 0.2 m keep every pose usable as truth.
fn moved(seconds: f64, step_ms: u64, steps: &'static [(f64, f32)]) -> Recording {
    record(seconds, step_ms, move |t, frame| {
        frame.keep(1);
        let distance = steps
            .iter()
            .take_while(|(from, _)| t >= 30.0 + from)
            .last()
            .map_or(0.0, |step| step.1);
        frame.tracker(1).p[0] = distance;
    })
}

#[test]
fn shares_seconds_runs_and_medians_match_hand_counted_errors() {
    // Errors by tenths of a second: 20 s at 0, 100 s at 7 cm, 30 s at 25 cm,
    // 40 s over 30 cm (0.8 s of it over 50 cm, 0.2 s over 1 m), 10 s at 25 cm.
    let recording = moved(
        230.0,
        100,
        &[
            (20.0, 0.07),
            (120.0, 0.25),
            (150.0, 0.4),
            (160.0, 0.6),
            (160.1, 0.8),
            (160.2, 0.95),
            (160.3, 1.1),
            (160.5, 0.95),
            (160.6, 0.8),
            (160.7, 0.6),
            (160.8, 0.4),
            (190.0, 0.25),
        ],
    );
    let Output { json, lines, .. } = evaluated(&[&recording], &NO_MODEL);
    for variant in ["hold", "v"] {
        let all = group(&json, None, "all", variant);
        assert_eq!(all["counted_s"], 200.0);
        assert_eq!(all["within_5"], 10.0);
        assert_eq!(all["within_10"], 60.0);
        assert_eq!(all["within_15"], 60.0);
        assert_eq!(all["over_15"], 40.0);
        assert_eq!(all["over_30"], 20.0);
        assert_eq!(all["over_50"], 0.4);
        assert_eq!(all["over_100"], 0.1);
        assert_eq!(all["over_100_s"], 0.2);
        assert_eq!(all["over_30_run_s"], 40.0);
        assert_eq!(all["median_cm"], 7.0);
        assert_eq!(all["p95_cm"], 40.0);
        // The first minute has 20 s at 0 and 40 s at 7 cm.
        let elapsed = all["elapsed"].as_array().unwrap();
        let medians: Vec<_> = elapsed.iter().map(|row| row["median_cm"].clone()).collect();
        let [zero, one] = [7.0, 25.0].map(Value::from);
        assert_eq!(medians, [zero, one, Value::Null, Value::Null]);
        assert_eq!(all["drift_cm"], Value::Null);
    }
    let row = &lines[0];
    for errors in [&row["hold"], &row["variants"]["v"]] {
        for (field, value) in [
            ("within_10", 60.0),
            ("over_30", 20.0),
            ("over_100", 0.1),
            ("over_100_s", 0.2),
            ("over_30_run_s", 40.0),
            ("median_cm", 7.0),
            ("p95_cm", 40.0),
            ("end_cm", 25.0),
        ] {
            assert_eq!(errors[field], value, "{field}");
        }
    }
    assert_eq!(row["variants"]["v"]["stop_s"], 200.0);
}

#[test]
fn one_metre_is_counted_in_seconds_even_when_its_share_rounds_to_zero() {
    let recording = moved(
        330.0,
        100,
        &[
            (100.0, 0.2),
            (100.1, 0.4),
            (100.2, 0.6),
            (100.3, 0.8),
            (100.4, 1.0),
            (100.5, 1.1),
            (100.6, 1.0),
            (100.7, 0.8),
            (100.8, 0.6),
            (100.9, 0.4),
            (101.0, 0.2),
            (101.1, 0.0),
        ],
    );
    let report = json(&[&recording], &NO_MODEL);
    let all = group(&report, None, "all", "v");
    assert_eq!(all["counted_s"], 300.0);
    assert_eq!(all["over_100"], 0.0);
    assert_eq!(all["over_100_s"], 0.1);
}

#[test]
fn shares_add_up_time_instead_of_averaging_intervals() {
    // 60 s entirely wrong, then 240 s entirely right: 20%, not 50%.
    let wrong = moved(90.0, 100, &[(0.0, 0.0), (0.1, 0.2), (0.2, 0.4)]);
    let right = moved(270.0, 100, &[]);
    let report = json(&[&wrong, &right], &NO_MODEL);
    let over = |night| {
        group(&report, night, "all", "v")["over_30"]
            .as_f64()
            .unwrap()
    };
    assert_eq!((over(Some(1)), over(Some(2))), (99.7, 0.0));
    assert_eq!(over(None), 19.9);
    assert_eq!(group(&report, None, "all", "v")["intervals"], 2);
}

#[test]
fn a_still_foot_measures_how_far_each_output_moves() {
    // The foot follows the body while it learns, turning as it goes. From 40
    // seconds after the start it stays in place for a minute.
    let body = |lost: Option<(f64, f64)>| {
        record(140.0, 100, move |t, frame| {
            let still = (70.0..130.0).contains(&t);
            sway(t, frame);
            let foot = if still {
                let mut held = Frame {
                    hmd: None,
                    trackers: frame.trackers.clone(),
                    extra: Vec::new(),
                };
                let mut kept = held.tracker(2).clone();
                kept.p = [-0.2, 0.15, 0.0];
                kept
            } else {
                let mut moving = frame.tracker(2).clone();
                // Leave the still place quickly, but by less than 20 cm.
                moving.p[2] += 0.05 * (t * 5.0).sin() as f32;
                moving
            };
            let angle = if still { 0.0 } else { 25.0 * (t * 0.8).sin() };
            *frame.tracker(2) = Tracked {
                q: yawed(angle),
                ..foot
            };
            if let Some((from, to)) = lost
                && (from..to).contains(&t)
            {
                frame.tracker(2).st = 4;
            }
        })
    };
    let args = [
        "--set",
        "long_learn_s=30",
        "--set",
        "ridge_ready_samples=100",
        "--variant",
        "v=ridge,gate=turn",
    ];
    let farthest = |replayed: &Replayed, from: f64, to: f64| {
        let poses: Vec<_> = replayed
            .poses(HiddenSet::One, 2)
            .into_iter()
            .filter(|pose| (us(from)..us(to)).contains(&pose.at_us))
            .collect();
        poses
            .iter()
            .map(|pose| (pose.position - poses[0].position).norm())
            .fold(0.0, f64::max) as f32
    };
    let foot = |run: &RunPlan| run.set == HiddenSet::One && run.hides(2);
    let whole = replayed_only(&body(None), &args, foot);
    let stills = &whole.measured(HiddenSet::One, 2).stills;
    assert_eq!(stills.len(), 2, "{stills:?}");
    for (still, (from, to)) in stills.iter().zip([(70.0, 100.0), (100.0, 130.0)]) {
        assert_eq!(still.hold, 0.0);
        assert_eq!(still.estimate, farthest(&whole, from, to));
        assert!(still.estimate > 0.02, "{still:?}");
    }
    // A loss splits the time, together with its five seconds of guard.
    let split = replayed_only(&body(Some((80.0, 80.6))), &args, foot);
    let stills = &split.measured(HiddenSet::One, 2).stills;
    let expected = [(70.0, 80.0), (85.5, 115.5), (115.5, 130.0)];
    assert_eq!(stills.len(), expected.len(), "{stills:?}");
    for (still, (from, to)) in stills.iter().zip(expected) {
        assert_eq!(still.estimate, farthest(&split, from, to));
    }
}

#[test]
fn still_time_needs_five_seconds_and_tolerates_small_motion() {
    // Moves by 0.9 cm or turns by 2.9 degrees, which is still; then not.
    for (shift, angle, count) in [
        (0.009, 0.0, 1),
        (0.0, 2.9, 1),
        (0.011, 0.0, 0),
        (0.0, 3.1, 0),
    ] {
        let recording = record(100.0, 100, move |t, frame| {
            frame.keep(1);
            let tracker = frame.tracker(1);
            // Alternate every 2.5 seconds, but keep moving outside 50-55 s.
            let phase = (t / 2.5).floor() as i64 % 2;
            if (50.0..55.0).contains(&t) {
                tracker.p[0] = shift * phase as f32;
                tracker.q = yawed(angle * phase as f64);
            } else {
                tracker.p[0] = 0.05 * ((t * 10.0).round() as i64 % 2) as f32 + 0.05;
            }
        });
        let replayed = replayed(&recording, &NO_MODEL);
        let stills = &replayed.measured(HiddenSet::One, 1).stills;
        assert_eq!(stills.len(), count, "{shift} {angle}");
    }
}

#[test]
fn postures_follow_the_hmd_height_at_each_moment() {
    let recording = record(150.0, 100, |t, frame| {
        frame.keep(1);
        let hmd = frame.hmd.as_mut().unwrap();
        hmd.p[1] = match t {
            ..50.0 => 0.79,
            ..70.0 => 0.8,
            ..100.0 => 1.39,
            _ => 1.4,
        };
        hmd.ok = !(140.0..145.0).contains(&t);
        frame.tracker(1).p[1] = 0.6;
    });
    let Output { json, lines, .. } = evaluated(&[&recording], &NO_MODEL);
    let row = &lines[0];
    // The value from 139.9 is still usable at 140.0.
    assert_eq!(
        row["posture_s"],
        serde_json::json!({"low": 20.0, "sit": 50.0, "stand": 45.0, "unknown": 5.0})
    );
    assert_eq!(
        (&row["counted_s"], &row["hmd_lost_s"]),
        (&120.0.into(), &5.0.into())
    );
    assert_eq!(
        row["learned_min"],
        serde_json::json!({"low": 0.5, "sit": 0.0, "stand": 0.0, "unknown": 0.0})
    );
    for (posture, seconds) in [
        ("low", 20.0),
        ("sit", 50.0),
        ("stand", 45.0),
        ("unknown", 5.0),
    ] {
        let group = group(&json, None, posture, "v");
        assert_eq!(
            (&group["counted_s"], &group["intervals"]),
            (&seconds.into(), &1.into())
        );
    }
}

#[test]
fn position_sources_cover_every_counted_moment() {
    // The torso tracker leaves the learned range when the HMD goes down.
    let recording = record(170.0, 100, |t, frame| {
        sway(t, frame);
        frame.tracker(1).q = yawed(if (90.0..95.0).contains(&t) {
            0.0
        } else {
            20.0 * (t * 0.8).sin()
        });
        if t >= 120.0 {
            // Not a jump: the HMD takes three seconds to go down.
            let down = 0.7 * ((t - 120.0) / 3.0).min(1.0);
            frame.hmd.as_mut().unwrap().p[1] -= down as f32;
        }
    });
    let rows = lines(
        &[&recording],
        &[
            "--set",
            "long_learn_s=70",
            "--set",
            "ridge_ready_samples=300",
            "--variant",
            "stay=ridge,gate=turn,turn_ood=0",
            "--variant",
            "fall=ridge,gate=turn,turn_ood=2",
        ],
    );
    assert_eq!(rows.len(), 8);
    for row in &rows {
        // Only the torso turns, so the feet stay on their first position.
        let turns = row["part"] == "torso";
        let [stay, fall] = ["stay", "fall"].map(|variant| {
            ["ridge_s", "joint_s", "still_s", "ood_s", "stop_s"].map(|field| {
                let seconds = row["variants"][variant][field].as_f64().unwrap();
                (seconds * 10.0).round() as u64
            })
        });
        let counted = (row["counted_s"].as_f64().unwrap() * 10.0).round() as u64;
        for [ridge, _, still, _, _] in [stay, fall] {
            assert!(still > 0);
            assert_eq!(ridge > 0, turns);
        }
        for times in [stay, fall] {
            assert_eq!(times.iter().sum::<u64>(), counted);
        }
        if turns {
            // The HMD goes down 50 seconds after the start, for 50 seconds.
            assert!(stay[3] > 450 && stay[1] == 0, "{stay:?}");
            assert!(fall[1] > 450 && fall[3] == 0, "{fall:?}");
        }
    }
}

/// One tracker, hidden from 60 seconds for a full fifteen minutes. It moves
/// 12 cm in the tenth minute, and is lost from `lost` seconds after the start.
fn fifteen_minutes(lost: f64) -> Recording {
    record(961.0, 100, move |t, frame| {
        frame.keep(1);
        let tracker = frame.tracker(1);
        if t >= 600.0 {
            tracker.p[0] = 0.12;
        }
        if t >= 60.0 + lost {
            tracker.st = 4;
        }
    })
}

const FIFTEEN_MINUTES: [&str; 8] = [
    "--set",
    "long_learn_s=60",
    "--set",
    "long_step_s=1200",
    "--set",
    "ready_samples=1000000",
    "--variant",
    "v=joint",
];

#[test]
fn an_end_error_needs_truth_in_the_last_tenth_of_a_second() {
    let (whole, late, last) = (
        fifteen_minutes(f64::INFINITY),
        fifteen_minutes(600.0),
        fifteen_minutes(899.0),
    );
    let Output { json, lines, .. } = evaluated(&[&whole, &late, &last], &FIFTEEN_MINUTES);
    let [a, b, c] = lines.try_into().unwrap();
    for (row, counted) in [(&a, 900.0), (&b, 600.0), (&c, 899.0)] {
        assert_eq!(
            (&row["stop"], &row["length_s"]),
            (&"full".into(), &900.0.into())
        );
        assert_eq!(row["counted_s"], counted);
    }
    for output in [&a["hold"], &a["variants"]["v"]] {
        assert_eq!(output["end_cm"], 12.0);
    }
    for row in [&b, &c] {
        for output in [&row["hold"], &row["variants"]["v"]] {
            assert_eq!(output["end_cm"], Value::Null);
        }
    }
    // The 12 cm start in the tenth minute, too late to move that median.
    let first = group(&json, Some(1), "all", "v");
    let medians: Vec<_> = first["elapsed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| (row["minutes"].as_str().unwrap(), row["median_cm"].as_f64()))
        .collect();
    let zero = Some(0.0);
    assert_eq!(
        medians,
        [
            ("0-1", zero),
            ("1-5", zero),
            ("5-10", zero),
            ("10-15", Some(12.0))
        ]
    );
    assert_eq!(first["drift_cm"], 12.0);
    // The other numbers are those of the first recording's same time: 540 s
    // without an error, then 12 cm.
    assert_eq!(b["hold"]["within_10"], 90.0);
    assert_eq!(b["hold"]["median_cm"], 0.0);
    let samples = |recording: &Recording| {
        replayed(recording, &FIFTEEN_MINUTES)
            .measured(HiddenSet::One, 1)
            .samples
            .clone()
    };
    let all = samples(&whole);
    assert_eq!(samples(&late), all[..6000]);
    assert_eq!(samples(&last), all[..8990]);

    let ends = |report: &Value| {
        let ends = ["hold", "v"].map(|name| group(report, None, "all", name)["end"].clone());
        assert_eq!(ends[0], ends[1]);
        // Unmeasured ends still belong to the posture at the end.
        assert_eq!(group(report, None, "stand", "v")["end"], ends[0]);
        ends[0].clone()
    };
    assert_eq!(
        ends(&json),
        serde_json::json!({"median_cm": 12.0, "p95_cm": 12.0, "measured": 1, "unmeasured": 2})
    );
    assert_eq!(
        ends(&evaluated(&[&late, &last], &FIFTEEN_MINUTES).json),
        serde_json::json!({"median_cm": null, "p95_cm": null, "measured": 0, "unmeasured": 2})
    );
}

#[test]
fn each_hidden_foot_has_its_own_end_error() {
    let recording = record(100.0, 100, |t, frame| {
        if t >= 89.0 {
            frame.tracker(3).st = 4;
        }
    });
    let args = with(&NO_MODEL, &["--set", "long_max_s=60"]);
    let rows = lines(&[&recording], &args);
    let feet: Vec<_> = rows.iter().filter(|row| row["set"] == "feet").collect();
    assert_eq!(feet.len(), 2);
    assert_eq!(
        (&feet[0]["tracker"], &feet[1]["tracker"]),
        (&"B / 2".into(), &"C / 3".into())
    );
    assert_eq!(feet[0]["hold"]["end_cm"], 0.0);
    assert_eq!(feet[1]["hold"]["end_cm"], Value::Null);
}

#[test]
fn the_last_tenth_of_a_second_need_not_align_with_the_samples() {
    // Poses come 80 ms after each HMD row, and the interval starts on an HMD
    // row, so no pose falls into the last 50 ms.
    let mut rows = rows(100.0, 100, |_, frame| frame.keep(1));
    for row in &mut rows {
        if let Row::Pose(pose) = row {
            pose.t += 80_000;
        }
    }
    rows.retain(|row| row.t().is_none_or(|t| t <= us(100.0)));
    rows.push(Row::Clock(mr::Clock {
        t: us(100.05),
        wall_ms: 0,
    }));
    let recording = Recording::new(&rows);
    let row = &lines(&[&recording], &NO_MODEL)[0];
    assert_eq!(
        (&row["start_s"], &row["length_s"]),
        (&30.0.into(), &70.1.into())
    );
    let plan = planned(&recording, &NO_MODEL);
    assert_eq!(plan.runs[0].length_us(), us(70.05));
    let measured = replayed(&recording, &NO_MODEL);
    let samples = &measured.measured(HiddenSet::One, 1).samples;
    assert_eq!(samples.last().unwrap().cell, 699);
    assert_eq!(
        (&row["stop"], &row["hold"]["end_cm"]),
        (&"end".into(), &0.0.into())
    );
}

#[test]
fn an_interval_that_ends_in_a_gap_is_measured_up_to_its_last_pose() {
    let recording = record(110.0, 100, |t, frame| {
        frame.keep(1);
        if t > 100.0 {
            frame.drop_pose(1);
        }
    });
    let row = &lines(&[&recording], &NO_MODEL)[0];
    assert_eq!(
        (&row["stop"], &row["length_s"]),
        (&"reconnect".into(), &70.0.into())
    );
    assert_eq!(row["hold"]["end_cm"], 0.0);
}
