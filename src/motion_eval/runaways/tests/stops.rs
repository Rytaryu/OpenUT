//! LE-29: time away from the HMD, stops which last through losses, and the
//! returns from a loss far from the body. The HMD stays at the origin unless a
//! test moves it, so the distance of a tracker is its x.

use super::*;

/// 20 poses per second.
const STEP: u64 = 50_000;
const REST: u64 = 10 * SECOND;

/// The joint model is ready after a few seconds of the turning tracker.
const QUICK_MODEL: [&str; 8] = [
    "--set",
    "ready_samples=20",
    "--set",
    "ready_pairs=10",
    "--set",
    "outlier_m=0.05",
    "--set",
    "offset_tau_s=0",
];
/// No model becomes ready, however long the body was tracked.
const NO_MODEL: [&str; 2] = ["--set", "ready_samples=1000000"];
const VARIANTS: [&str; 6] = [
    "--variant",
    "off=joint,gate=turn",
    "--variant",
    "before=joint,gate=turn,runaway=true,runaway_rule=3,runaway_return=0,runaway_back_s=0,runaway_resid_move_m=0",
    "--variant",
    "after=joint,gate=turn,runaway=true",
];

#[derive(Clone, Copy)]
struct At {
    x: f64,
    status: i8,
    speed: f64,
    hmd: Option<f64>,
}
fn tracked(x: f64) -> At {
    At {
        x,
        status: 2,
        speed: 0.0,
        hmd: Some(0.0),
    }
}
fn lost(x: f64) -> At {
    At {
        status: 4,
        ..tracked(x)
    }
}

/// `scene` gives the pose at each step, from microseconds since the start.
fn recorded(end: u64, scene: impl Fn(u64) -> At) -> Vec<Value> {
    (0..=end / STEP)
        .flat_map(|i| {
            let t = i * STEP;
            let at = scene(t);
            let mut rows = frame(t, at.x, at.status, at.speed, at.hmd.map(|_| true));
            if let Some(hmd) = at.hmd {
                rows[0]["dev"][0]["p"] = json!([hmd, 0, 0]);
            }
            rows
        })
        .collect()
}
fn night(end: u64, scene: impl Fn(u64) -> At) -> Fixture {
    Fixture::new(recorded(end, scene), true)
}

/// Scenario (a) of the plan, `t` after its start: 37 seconds away, with a loss
/// of 0.3 seconds every four seconds and one of 0.5 seconds before the return.
fn interrupted_departure(t: u64) -> At {
    let s = seconds(t);
    let x = if s <= 2.0 {
        0.65 * s * s
    } else {
        2.6 + 1.6 * (s - 2.0)
    };
    if t >= 37 * SECOND + SECOND / 2 {
        tracked(0.0)
    } else if t >= 37 * SECOND
        || (t >= 2_500_000 && (t - 2_500_000) % (4 * SECOND) < 3 * SECOND / 10)
    {
        lost(x)
    } else {
        tracked(x)
    }
}

fn entries<'a>(report: &'a RunawayReport, variant: &str) -> Vec<&'a Entry> {
    report
        .entries
        .iter()
        .filter(|entry| entry.variant == variant)
        .collect()
}
fn away<'a>(report: &'a RunawayReport, variant: Option<&str>) -> Vec<&'a AwayTime> {
    report
        .away
        .iter()
        .filter(|row| row.variant.as_deref() == variant)
        .collect()
}
fn summary<'a>(report: &'a RunawayReport, variant: &str) -> &'a Summary {
    report
        .summaries
        .iter()
        .find(|summary| summary.variant == variant)
        .unwrap()
}
fn close(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual} is not {expected}"
    );
}

/// Every total of a variant is the sum of the rows which it lists.
fn assert_totals(report: &RunawayReport) {
    for summary in &report.summaries {
        let name = summary.variant.as_str();
        let rows = away(report, Some(name));
        let stops = entries(report, name);
        for (total, time) in [
            (
                summary.over_2m_s,
                (|row| row.over_2m_s) as fn(&AwayTime) -> f64,
            ),
            (summary.over_2_5m_s, |row| row.over_2_5m_s),
            (summary.tracked_over_2m_s, |row| row.tracked_over_2m_s),
            (summary.tracked_over_2_5m_s, |row| row.tracked_over_2_5m_s),
        ] {
            close(total, rows.iter().map(|row| time(row)).sum(), 1e-9);
        }
        close(
            summary.hold_s,
            stops.iter().map(|stop| stop.hold_s).sum(),
            1e-9,
        );
        assert_eq!(
            summary.hold_max_s,
            stops.iter().map(|stop| stop.hold_s).reduce(f64::max)
        );
        let count = |matches: &dyn Fn(&Entry) -> bool| {
            stops.iter().filter(|stop| matches(stop)).count() as u64
        };
        assert_eq!(
            summary.learning_discarded,
            count(&|stop| stop.learning_discarded)
        );
        for (total, rule) in [
            (summary.false_far, "far"),
            (summary.false_residual, "residual"),
            (summary.false_return, "return"),
        ] {
            assert_eq!(
                total,
                count(&|stop| stop.label_id.is_none() && stop.rule == rule),
                "{name}, {rule}"
            );
        }
        assert_eq!(
            summary.false_positives,
            summary.false_far + summary.false_residual + summary.false_return
        );
    }
}

/// What the part itself sends: time, status, state and distance of each pose.
fn sent(fixture: &Fixture, options: &Options, index: usize) -> Vec<(u64, i8, u8, f64)> {
    let mut estimator = new_estimator(options, Some(&options.variants[index]), None).unwrap();
    let mut context = Context::default();
    let mut rows = Vec::new();
    for record in Reader::open(&fixture.0).unwrap() {
        let record = record.unwrap();
        context.before_row_resets(&record, &mut estimator);
        let Row::Pose(pose) = &record.row else {
            continue;
        };
        let value = context
            .convert(pose, record.space.as_deref(), false)
            .unwrap();
        let output = estimator.step(value.sample, &context.refs());
        rows.push((pose.t, base(pose.st), output.state, output.position.norm()));
        context.remember(Key(pose.slot, pose.dev.unwrap()), value.sample, &output);
    }
    rows
}

/// Seconds beyond `limit`, in all and while tracked, and the largest distance.
fn measured(rows: &[(u64, i8, u8, f64)], limit: f64) -> (f64, f64, f64) {
    let mut result = (0.0, 0.0, 0.0_f64);
    for pair in rows.windows(2) {
        let ((t, status, state, distance), next) = (pair[0], pair[1].0);
        assert!(state < 2 && next - t < SECOND);
        if distance > limit + 1e-6 {
            result.0 += seconds(next - t);
            result.1 += if status == 2 { seconds(next - t) } else { 0.0 };
        }
    }
    result.2 = rows.iter().map(|row| row.3).fold(0.0, f64::max);
    result
}

#[test]
fn time_away_from_the_hmd_matches_the_motion_and_what_each_variant_sent() {
    // The same departure without a usable model, and with one.
    for (rest, settings) in [(REST, &[][..]), (70 * SECOND, &QUICK_MODEL[..])] {
        let fixture = night(rest + 42 * SECOND, |t| {
            t.checked_sub(rest)
                .map_or(tracked(0.0), interrupted_departure)
        });
        let options = fixture.options(&[settings, &VARIANTS].concat());
        let report = evaluate(&options).unwrap();
        assert_totals(&report);
        assert_eq!(report.away.len(), 4, "the dongle and three variants");
        assert!(
            report
                .away
                .iter()
                .all(|row| (row.night, row.tracker.as_str()) == (1, "A / 1"))
        );

        // 0.65 t^2 passes 2.0 m at 1.754 s and 2.5 m at 1.961 s. Nine losses of
        // 0.3 s and the last one of 0.5 s are not positions from the dongle.
        let dongle = away(&report, None)[0];
        close(dongle.over_2m_s, 37.5 - 1.754 - 3.2, 0.1);
        close(dongle.over_2_5m_s, 37.5 - 1.961 - 3.2, 0.1);
        assert_eq!(dongle.tracked_over_2m_s, dongle.over_2m_s);
        assert_eq!(dongle.tracked_over_2_5m_s, dongle.over_2_5m_s);
        let farthest = (2.6 + 1.6 * 34.95) * 100.0;
        close(dongle.max_hmd_cm.unwrap(), farthest, 1.0);

        for (index, variant) in options.variants.iter().enumerate() {
            let rows = sent(&fixture, &options, index);
            let actual = away(&report, Some(&variant.name))[0];
            let (over, tracked, max) = measured(&rows, 2.0);
            close(actual.over_2m_s, over, 0.001);
            close(actual.tracked_over_2m_s, tracked, 0.001);
            close(actual.max_hmd_cm.unwrap(), max * 100.0, 0.01);
            let (over, tracked, _) = measured(&rows, 2.5);
            close(actual.over_2_5m_s, over, 0.001);
            close(actual.tracked_over_2_5m_s, tracked, 0.001);
        }
        let of = |name| away(&report, Some(name))[0];
        // Without a stop, the far positions are sent, and the return to the body
        // blends for at most a second. Without a model the losses hold them too.
        assert!(of("off").tracked_over_2_5m_s >= dongle.over_2_5m_s);
        if settings.is_empty() {
            let blend = of("off").over_2_5m_s - (37.5 - 1.961);
            assert!((0.0..=1.0).contains(&blend), "{blend}");
            let lost = of("off").over_2_5m_s - of("off").tracked_over_2_5m_s;
            close(lost, 3.2, 0.001);
        }
        close(of("off").max_hmd_cm.unwrap(), farthest, 1.0);
        assert!(of("before").over_2_5m_s > 20.0);
        assert_eq!(of("after").over_2_5m_s, 0.0);
        assert!(of("after").max_hmd_cm.unwrap() <= 250.0);
        assert!(of("after").over_2m_s < 1.0);
    }
}

#[test]
fn unknown_positions_long_gaps_and_the_exact_limit_are_not_time_away() {
    let pose =
        |ms: u64, x: f64, status: i8, hmd: Option<bool>| frame(ms * 1000, x, status, 0.0, hmd);
    let worn = Some(true);
    // Time in milliseconds, distance, status, and whether the HMD is worn.
    let rows = |calibrated: bool| {
        let rows = [
            pose(0, 1.0, 2, worn),
            pose(500, 2.5, 2, worn),          // 0.5 s beyond 2.0 m only
            pose(1_000, 4.0, 2, worn),        // 0.9 s beyond both
            pose(1_900, 6.0, 2, worn),        // the next pose is a second later
            pose(2_900, 7.0, 2, None),        // the last HMD pose is too old
            pose(3_400, 8.0, 2, Some(false)), // the HMD is not worn
            pose(3_900, 3.0, 2, worn),        // 0.5 s beyond both
            pose(4_400, 3.0, 0, worn),        // sent as an invalid pose
            pose(4_900, 3.0, 4, worn),        // held for 0.5 s, not tracked
            pose(5_400, 1.0, 2, worn),        // the blend starts at 3 m
            pose(6_300, 1.0, 2, worn),
            pose(7_200, 9.0, 2, worn), // no pose follows
        ]
        .concat();
        Fixture::new(rows, calibrated)
    };
    let options = ["--variant", "off=joint"];
    let report = evaluate(&rows(true).options(&options)).unwrap();
    assert_totals(&report);
    let dongle = away(&report, None)[0];
    close(dongle.over_2m_s, 0.5 + 0.9 + 0.5, 1e-9);
    close(dongle.over_2_5m_s, 0.9 + 0.5, 1e-9);
    close(dongle.max_hmd_cm.unwrap(), 900.0, 1e-6);
    let off = away(&report, Some("off"))[0];
    close(off.tracked_over_2m_s, dongle.over_2m_s + 0.9, 1e-9);
    close(off.tracked_over_2_5m_s, dongle.over_2_5m_s + 0.9, 1e-9);
    close(off.over_2m_s, off.tracked_over_2m_s + 0.5, 1e-9);
    close(off.over_2_5m_s, off.tracked_over_2_5m_s + 0.5, 1e-9);
    close(off.max_hmd_cm.unwrap(), 900.0, 1e-6);

    let report = evaluate(&rows(false).options(&options)).unwrap();
    assert_eq!(report.away.len(), 2);
    for row in &report.away {
        assert_eq!((row.over_2m_s, row.over_2_5m_s), (0.0, 0.0));
        assert_eq!(row.max_hmd_cm, None);
    }
}

/// The tracked poses which `variant` moved by a millimetre or more: while a stop
/// lasted, according to its events, and otherwise. Also the phases of the stop.
fn moved(fixture: &Fixture, options: &Options, variant: Option<&Variant>) -> (u64, u64, [bool; 2]) {
    let mut estimator = new_estimator(options, variant, None).unwrap();
    let mut context = Context::default();
    let (mut stopped, mut counts, mut phases) = (false, (0, 0), [false; 2]);
    for record in Reader::open(&fixture.0).unwrap() {
        let record = record.unwrap();
        context.before_row_resets(&record, &mut estimator);
        let Row::Pose(pose) = &record.row else {
            continue;
        };
        let value = context
            .convert(pose, record.space.as_deref(), false)
            .unwrap();
        let output = estimator.step(value.sample, &context.refs());
        for event in &output.events {
            match event.kind {
                EventKind::Runaway => stopped = true,
                EventKind::Recover | EventKind::Tracked => stopped = false,
                _ => {}
            }
        }
        if base(pose.st) == 2 {
            if stopped {
                phases[0] |= output.phase == Phase::Holding;
                phases[1] |= output.phase == Phase::Runaway;
            }
            if (output.position - value.truth).norm() >= 0.001 {
                let count = if stopped {
                    &mut counts.0
                } else {
                    &mut counts.1
                };
                *count += 1;
            }
        }
        context.remember(Key(pose.slot, pose.dev.unwrap()), value.sample, &output);
    }
    (counts.0, counts.1, phases)
}

#[test]
fn ordinary_tracking_counts_a_stop_as_a_stop_with_and_without_a_model() {
    use super::super::super::replay;
    for (rest, settings, model) in [
        (REST, &NO_MODEL[..], false),
        (70 * SECOND, &QUICK_MODEL[..], true),
    ] {
        let fixture = night(rest + 42 * SECOND, |t| {
            t.checked_sub(rest)
                .map_or(tracked(0.0), interrupted_departure)
        });
        let ridge = ["--variant", "ridge=ridge,gate=turn,runaway=true"];
        let options = fixture.options(&[settings, &VARIANTS, &ridge].concat());
        let plain = fixture.options(&[settings, &["--set", "runaway=true"]].concat());
        let mut reports: Vec<_> = options
            .variants
            .iter()
            .map(|variant| {
                let replayed = replay::evaluate_variant(&options, variant, false, None).unwrap();
                let report = replayed.nights.into_iter().next().unwrap().report;
                (&options, Some(variant), report)
            })
            .collect();
        reports.push((&plain, None, replay::evaluate(&plain).unwrap()));
        for (options, variant, report) in reports {
            let name = variant.map_or("plain", |variant| variant.name.as_str());
            let (stopped, blending, [held, estimated]) = moved(&fixture, options, variant);
            for tracking in [
                &report.trackers["A / 1"].tracking,
                &report.combined.tracking,
            ] {
                assert_eq!(
                    (
                        tracking.differences_runaway,
                        tracking.differences_blending,
                        tracking.differences_other,
                    ),
                    (stopped, blending, 0),
                    "{name}, model={model}"
                );
            }
            // 37 seconds away at 20 poses per second, most of them tracked.
            assert_eq!(stopped > 100, name != "off", "{name}, model={model}");
            assert_eq!(held, name != "off" && !model, "{name}, model={model}");
            assert_eq!(estimated, name != "off" && model, "{name}, model={model}");
        }
    }
}

/// `two_runaways`, with a loss of half a second at 110 s and at 120 s. The
/// tracker is near the body from `near` on, and runs away again at 130 s.
fn interrupted_twice(near: u64) -> Fixture {
    night(136 * SECOND, |t| {
        let x = match t {
            0..97_500_000 => 0.0,
            97_500_000..=105_000_000 => (seconds(t - 97_500_000) * 1.2).min(4.0),
            _ if (near..130 * SECOND).contains(&t) => 0.0,
            105_000_001..130_000_000 => 2.8,
            _ => 3.5,
        };
        match t {
            110_000_000..110_500_000 | 120_000_000..120_500_000 => lost(x),
            _ => tracked(x),
        }
    })
}

#[test]
fn a_stop_with_two_losses_is_one_row_which_covers_both_runaways() {
    let fixture = interrupted_twice(130 * SECOND);
    for settings in [&NO_MODEL[..], &QUICK_MODEL[..]] {
        let report = evaluate(&fixture.options(&[settings, &VARIANTS].concat())).unwrap();
        assert_totals(&report);
        let references: Vec<_> = report
            .labels
            .iter()
            .map(|label| label.reference_s)
            .collect();
        assert_eq!(references.len(), 2);
        close(references[0], 100.0, 0.051);
        assert_eq!(references[1], 130.0);
        let after = entries(&report, "after");
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].losses, 2);
        assert_eq!(
            (after[0].rule.as_str(), after[0].ending.as_str()),
            ("far", "other")
        );
        close(after[0].at_s + after[0].duration_s, 136.0, 1e-6);
        // Without a model the whole stop is held, the losses included.
        close(
            after[0].hold_s,
            if settings == NO_MODEL {
                after[0].duration_s
            } else {
                0.0
            },
            1e-6,
        );
        assert_eq!(after[0].return_cm, None, "the recording ends in the stop");
        assert_eq!(after[0].label_id, Some(1));
        assert_eq!(summary(&report, "after").detected, 2);
        assert_eq!(
            report.labels[1].variants["after"].entry_id,
            Some(after[0].id)
        );
        assert_eq!(summary(&report, "after").false_positives, 0);
        // `runaway_return = 0` still ends the stop at the first loss.
        let before = entries(&report, "before");
        assert_eq!((before[0].ending.as_str(), before[0].losses), ("loss", 0));
        close(before[0].at_s + before[0].duration_s, 110.0, 1e-6);
        assert!(entries(&report, "off").is_empty());
    }
}

#[test]
fn a_stop_with_a_loss_which_ends_before_the_next_runaway_does_not_cover_it() {
    // Back at the body after the second loss, so that the stop ends at 121.5 s.
    let fixture = interrupted_twice(120 * SECOND);
    let report = evaluate(&fixture.options(&[&NO_MODEL[..], &VARIANTS].concat())).unwrap();
    assert_totals(&report);
    let after = entries(&report, "after");
    assert_eq!(after.len(), 2);
    assert_eq!((after[0].losses, after[0].ending.as_str()), (2, "near"));
    close(after[0].at_s + after[0].duration_s, 121.5, 0.051);
    assert_eq!(after[0].label_id, Some(1));
    assert_eq!(after[1].label_id, Some(2));
    assert_eq!(after[1].at_s, 130.0);
    assert_eq!(
        report.labels[1].variants["after"].entry_id,
        Some(after[1].id)
    );
    assert_eq!(summary(&report, "after").detected, 2);
}

#[test]
fn a_stop_without_a_model_reports_where_it_held_and_how_it_returned() {
    // Resting 0.5 m from the HMD, then 4 m away with a loss, then at 0.8 m.
    let scene = |t: u64| match t {
        0..10_000_000 => tracked(0.5),
        12_000_000..13_000_000 => lost(4.0),
        10_000_000..15_000_000 => tracked(4.0),
        _ => tracked(0.8),
    };
    let fixture = night(20 * SECOND, scene);
    let report = evaluate(&fixture.options(&VARIANTS)).unwrap();
    assert_totals(&report);
    let after = entries(&report, "after");
    assert_eq!(after.len(), 1);
    let stop = after[0];
    // It returns to the position of four seconds earlier, which is that of the
    // rest, and follows the dongle after one second near the body.
    assert_eq!((stop.at_s, stop.ending.as_str()), (10.0, "near"));
    close(stop.duration_s, 6.0, 1e-6);
    close(stop.hold_s, 6.0, 1e-6);
    close(stop.hold_hmd_cm.unwrap(), 50.0, 0.01);
    close(stop.return_cm.unwrap(), 30.0, 0.01);
    assert_eq!((stop.losses, stop.learning_discarded), (1, false));
    let before = entries(&report, "before");
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].ending, "loss");
    close(before[0].hold_s, 2.0, 1e-6);
    close(before[0].hold_hmd_cm.unwrap(), 50.0, 0.01);
    assert_eq!(before[0].return_cm, None);

    // The end of the recording leaves no pose which resumed tracking.
    let fixture = night(14 * SECOND, scene);
    let report = evaluate(&fixture.options(&VARIANTS)).unwrap();
    let stop = entries(&report, "after")[0];
    assert_eq!((stop.ending.as_str(), stop.return_cm), ("other", None));
    close(stop.hold_s, 4.0, 1e-6);
}

#[test]
fn a_stop_with_a_model_holds_only_while_no_reference_is_usable() {
    let start = 70 * SECOND;
    for (hidden, held) in [(0, 0.0), (3 * SECOND, 2.9)] {
        // The HMD is the only reference. Its last pose stays usable for 0.1 s.
        let fixture = night(start + 10 * SECOND, |t| {
            let mut at = match t.checked_sub(start) {
                None => tracked(0.0),
                Some(0..6_000_000) => tracked(4.0),
                Some(_) => tracked(0.1),
            };
            if (start + SECOND..start + SECOND + hidden).contains(&t) {
                at.hmd = None;
            }
            at
        });
        let report = evaluate(&fixture.options(&[&QUICK_MODEL[..], &VARIANTS].concat())).unwrap();
        assert_totals(&report);
        let after = entries(&report, "after");
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].ending, "agreed");
        close(after[0].hold_s, held, 1e-6);
        // Without the HMD the distance of the held position is not known.
        assert_eq!(after[0].hold_hmd_cm, None);
        close(after[0].return_cm.unwrap(), 10.0, 1.0);
        assert!(!after[0].learning_discarded);
    }
}

#[test]
fn only_the_timeout_of_a_residual_stop_discards_learning() {
    let start = 70 * SECOND;
    let at_end = |settings: &[&str], scene: &dyn Fn(u64) -> f64| {
        let fixture = night(start + 20 * SECOND, |t| {
            tracked(t.checked_sub(start).map_or(0.0, scene))
        });
        let report = evaluate(&fixture.options(&[settings, &VARIANTS].concat())).unwrap();
        assert_totals(&report);
        report
    };
    // 0.96 m from the model within reach of the body, by the residual rule.
    let report = at_end(&QUICK_MODEL, &|t| seconds(t.min(800_000)) * 1.2);
    assert!(entries(&report, "after").is_empty());
    let stop = entries(&report, "before")[0];
    assert_eq!(
        (stop.rule.as_str(), stop.ending.as_str()),
        ("residual", "timeout")
    );
    assert!(stop.learning_discarded);
    assert_eq!(stop.hold_s, 0.0);
    assert_eq!(stop.hold_hmd_cm, None);
    close(stop.return_cm.unwrap(), 96.0, 1.0);
    let before = summary(&report, "before");
    assert_eq!((before.false_far, before.false_residual), (0, 1));
    assert_eq!(before.learning_discarded, 1);

    // 4 m away for a second, then 2.3 m from the HMD until the timeout.
    let beyond = |t: u64| if t < SECOND { 4.0 } else { 2.3 };
    for (settings, discarded) in [(&QUICK_MODEL[..], true), (&NO_MODEL[..], false)] {
        let report = at_end(settings, &beyond);
        for (name, discarded) in [("before", discarded), ("after", false)] {
            let stop = entries(&report, name)[0];
            assert_eq!(
                (stop.rule.as_str(), stop.ending.as_str()),
                ("far", "timeout")
            );
            assert_eq!(stop.learning_discarded, discarded, "{name}");
            close(stop.return_cm.unwrap(), 230.0, 1.0);
        }
    }
}

/// Scenario (b), a loss which ends 5 m away, and then (d), the user walking
/// 4 m away from a tracker which rests and is lost for two seconds.
fn far_returns(t: u64) -> At {
    match t {
        10_000_000..11_000_000 => lost(0.0),
        11_000_000..21_000_000 => tracked(5.0),
        21_000_000..21_500_000 => lost(5.0),
        _ => {
            let hmd = seconds(t.saturating_sub(40 * SECOND)).min(4.0);
            At {
                hmd: Some(hmd),
                ..if (46 * SECOND..48 * SECOND).contains(&t) {
                    lost(0.0)
                } else {
                    tracked(0.0)
                }
            }
        }
    }
}

#[test]
fn far_returns_from_a_loss_count_once_and_only_the_stopped_ones_per_variant() {
    let fixture = night(55 * SECOND, far_returns);
    let report = evaluate(&fixture.options(&VARIANTS)).unwrap();
    assert_totals(&report);
    for (variant, stopped) in [("off", 0), ("before", 0), ("after", 1)] {
        let summary = summary(&report, variant);
        assert_eq!(summary.away_returns, 2, "{variant}");
        assert_eq!(summary.away_returns_stopped, stopped, "{variant}");
    }
    let after = entries(&report, "after");
    assert_eq!(after.len(), 1, "the resting tracker is never stopped");
    assert_eq!((after[0].at_s, after[0].rule.as_str()), (11.0, "return"));
    assert_eq!((after[0].losses, after[0].ending.as_str()), (1, "near"));

    // Two nights add up, and keep their own rows.
    let mut options = fixture.options(&VARIANTS);
    options.paths.push(fixture.0.clone());
    let report = evaluate(&options).unwrap();
    assert_totals(&report);
    assert_eq!(report.away.len(), 8);
    assert_eq!(summary(&report, "after").away_returns, 4);
    assert_eq!(summary(&report, "after").away_returns_stopped, 2);

    // A return at exactly 2.5 m, or without a usable HMD, is not a far one.
    for (x, hmd) in [(2.5, Some(0.0)), (5.0, None)] {
        let fixture = night(15 * SECOND, |t| {
            let mut at = far_returns(t);
            if t >= 11 * SECOND {
                at.x = x;
            }
            if t >= 10 * SECOND {
                at.hmd = hmd;
            }
            at
        });
        let report = evaluate(&fixture.options(&VARIANTS)).unwrap();
        assert_eq!(summary(&report, "after").away_returns, 0);
    }
}

#[test]
fn a_lasting_stop_goes_on_when_a_reference_disconnects() {
    let devices = |t: u64, controller: bool| {
        let mut left = json!({"i":1,"c":"controller","hand":"left","on":false,"ok":false,"r":1});
        if controller {
            left = json!({"i":1,"c":"controller","hand":"left","on":true,"ok":true,"r":200,
                "p":[0.2,0,0],"q":[1,0,0,0]});
        }
        json!({"type":"vr","t":t,"dev":[{"i":0,"c":"hmd","on":true,"ok":true,"r":200,
            "p":[0,0,0],"q":[1,0,0,0],"worn":true}, left]})
    };
    let mut rows = Vec::new();
    for i in 0..=20 * SECOND / STEP {
        let t = i * STEP;
        let x = if (10 * SECOND..15 * SECOND).contains(&t) {
            4.0
        } else {
            0.0
        };
        rows.push(devices(t, t < 12 * SECOND));
        rows.extend(frame(t, x, 2, 0.0, None));
    }
    let fixture = Fixture::new(rows, true);
    let report = evaluate(&fixture.options(&VARIANTS)).unwrap();
    assert_totals(&report);
    let after = entries(&report, "after");
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].ending, "near");
    close(after[0].duration_s, 6.0, 1e-6);
    close(after[0].hold_s, 6.0, 1e-6);
    // The earlier values keep the earlier bookkeeping.
    let before = entries(&report, "before");
    assert_eq!(before[0].ending, "other");
    close(before[0].duration_s, 2.0, 1e-6);
    close(before[0].hold_s, 2.0, 1e-6);
}

/// State 3 ends a stop. When it follows our own change of host (SB-1), the
/// models survive it, so the next stop estimates instead of holding.
#[test]
fn a_restart_after_a_host_change_ends_the_stop_and_keeps_the_models_for_the_next() {
    let start = 70 * SECOND;
    let night = |host: bool| {
        let mut rows = recorded(start + 12 * SECOND, |t| match t.checked_sub(start) {
            None => tracked(0.0),
            Some(0..2_000_000) => tracked(4.0),
            Some(2_000_000..3_000_000) => At {
                status: 3,
                ..tracked(4.0)
            },
            Some(3_000_000..6_000_000) => tracked(5.0),
            Some(_) => tracked(0.1),
        });
        if host {
            let t = start + SECOND;
            let index = rows.iter().position(|row| row["t"] == t).unwrap();
            rows.insert(index, json!({"type":"host","t":t,"dev":1}));
        }
        Fixture::new(rows, true)
    };
    let settings = [
        &QUICK_MODEL[..],
        &VARIANTS,
        &[
            "--variant",
            "zero=joint,gate=turn,runaway=true,role_restart_s=0",
        ],
    ]
    .concat();
    for host in [true, false] {
        let report = evaluate(&night(host).options(&settings)).unwrap();
        assert_totals(&report);
        for name in ["before", "after", "zero"] {
            let stop = entries(&report, name)[0];
            assert_eq!(
                (stop.at_s, stop.rule.as_str(), stop.ending.as_str()),
                (70.0, "far", "other")
            );
            close(stop.duration_s, 2.0, 1e-6);
            assert_eq!((stop.hold_s, stop.losses), (0.0, 0));
            assert_eq!((stop.return_cm, stop.learning_discarded), (None, false));
        }
        assert_eq!(entries(&report, "before").len(), 1);
        for (name, ending, held) in [
            ("after", if host { "agreed" } else { "near" }, !host),
            ("zero", "near", true),
        ] {
            let stops = entries(&report, name);
            assert_eq!(stops.len(), 2, "{host}, {name}");
            let stop = stops[1];
            assert_eq!(
                (stop.at_s, stop.rule.as_str(), stop.ending.as_str()),
                (73.0, "return", ending),
                "{host}, {name}"
            );
            close(stop.duration_s, 4.0, 1e-6);
            close(stop.hold_s, if held { 4.0 } else { 0.0 }, 1e-6);
            assert_eq!(stop.hold_hmd_cm.is_some(), held);
        }
    }
}

/// Every scenario above in one night: a stop near the body, (a), (b), (d), and
/// a runaway which ends in a loss near the body.
fn long_night() -> Fixture {
    night(232 * SECOND, |t| match t {
        70_000_000..75_000_000 => tracked(seconds((t - 70 * SECOND).min(800_000)) * 1.2),
        95_000_000..133_000_000 => interrupted_departure(t - 95 * SECOND),
        150_000_000..205_000_000 => far_returns(t - 150 * SECOND),
        220_000_000..221_200_000 => At {
            speed: 1.6,
            ..tracked(seconds(t - 220 * SECOND) * 1.6)
        },
        221_200_000..222_200_000 => lost(1.92),
        _ => tracked(0.0),
    })
}

/// Everything in `old` is in `new` with the same value.
fn assert_contains(new: &Value, old: &Value, at: &str) {
    match (new, old) {
        (Value::Object(new), Value::Object(old)) => {
            for (key, old) in old {
                let at = format!("{at}.{key}");
                assert_contains(new.get(key).expect(&at), old, &at);
            }
        }
        (Value::Array(new), Value::Array(old)) => {
            assert_eq!(new.len(), old.len(), "{at}");
            for (index, (new, old)) in new.iter().zip(old).enumerate() {
                assert_contains(new, old, &format!("{at}[{index}]"));
            }
        }
        _ => assert_eq!(new, old, "{at}"),
    }
}

#[test]
fn earlier_values_are_unchanged_for_variants_without_a_lasting_stop() {
    let fixture = long_night();
    let variants = [
        "--variant",
        "off=joint,gate=turn",
        "--variant",
        "before=joint,gate=turn,runaway=true,runaway_rule=3,runaway_return=0,runaway_back_s=0,runaway_resid_move_m=0",
        "--variant",
        "far=joint,gate=turn,runaway=true,runaway_return=0",
        "--variant",
        "ridge=ridge,gate=turn,runaway=true,runaway_rule=3,runaway_return=0",
    ];
    let report = evaluate(&fixture.options(&[&QUICK_MODEL[..], &variants].concat())).unwrap();
    assert_totals(&report);
    // One decimal is written. Stay clear of its boundaries, where the libm of
    // another platform could round the same motion differently.
    let distances = report
        .entries
        .iter()
        .flat_map(|entry| [entry.separation_max_cm, entry.entry_hmd_cm])
        .chain(
            report
                .labels
                .iter()
                .flat_map(|label| label.variants.values())
                .flat_map(|metrics| [metrics.max_hmd_cm, metrics.entry_hmd_cm]),
        )
        .flatten();
    for distance in distances {
        let fraction = (distance * 10.0).rem_euclid(1.0);
        assert!((fraction - 0.5).abs() > 0.001, "{distance}");
    }
    // Written by the binary of d9818ff, before LE-29, from this recording.
    let old: Value = serde_json::from_str(include_str!("before_le29.json")).unwrap();
    assert!(old["labels"].as_array().unwrap().len() >= 4);
    assert!(old["entries"].as_array().unwrap().len() >= 20);
    assert_contains(&serde_json::to_value(&report).unwrap(), &old, "report");
}

#[test]
fn both_formats_list_the_same_new_values_without_coordinates() {
    // The body stands at a recognizable place, away from the origin.
    let rows = recorded(55 * SECOND, |t| match t {
        30_000_000..33_000_000 => tracked(4.0),
        _ => far_returns(t),
    })
    .into_iter()
    .map(|mut row| {
        let position = if row["type"] == "vr" {
            &mut row["dev"][0]["p"]
        } else {
            &mut row["p"]
        };
        let x = position[0].as_f64().unwrap();
        *position = json!([x + 1.234567, 1.765432, -7.654321]);
        row
    })
    .collect();
    let fixture = Fixture::new(rows, true);
    let run = |json: bool| {
        let args = std::iter::once(fixture.0.as_os_str().to_owned()).chain(
            ["--runaways"]
                .into_iter()
                .chain(VARIANTS)
                .chain(json.then_some("--json"))
                .map(std::ffi::OsString::from),
        );
        let (mut out, mut diagnostic) = (Vec::new(), Vec::new());
        super::super::super::run_with_diagnostics(args, &mut out, &mut diagnostic).unwrap();
        assert!(diagnostic.is_empty());
        String::from_utf8(out).unwrap()
    };
    let (text, json) = (run(false), run(true));
    assert_eq!((&text, &json), (&run(false), &run(true)));
    for absent in ["234567", "765432", "654321", "rotation", "\"p\"", "\"q\""] {
        assert!(!text.contains(absent) && !json.contains(absent), "{absent}");
    }

    let view: Value = serde_json::from_str(&json).unwrap();
    let cell = |value: &Value| match value {
        Value::Null => "-".to_owned(),
        Value::String(value) => value.clone(),
        Value::Number(value) if value.is_f64() => format!("{:.1}", value.as_f64().unwrap()),
        _ => value.to_string(),
    };
    for (heading, list, first, fields) in [
        (
            "止めへの入りの一覧",
            "entries",
            // The tracker's name is three words.
            15,
            &[
                "losses",
                "hold_s",
                "hold_hmd_cm",
                "return_cm",
                "learning_discarded",
            ][..],
        ),
        (
            "渡した位置がHMDから離れていた時間",
            "away",
            4,
            &[
                "variant",
                "over_2m_s",
                "over_2_5m_s",
                "tracked_over_2m_s",
                "tracked_over_2_5m_s",
                "max_hmd_cm",
            ][..],
        ),
        (
            "方式ごとのまとめ（HMDから離れた位置",
            "summaries",
            0,
            &[
                "variant",
                "over_2m_s",
                "over_2_5m_s",
                "tracked_over_2m_s",
                "tracked_over_2_5m_s",
                "away_returns",
                "away_returns_stopped",
                "hold_s",
                "hold_max_s",
                "learning_discarded",
                "false_far",
                "false_residual",
                "false_return",
            ][..],
        ),
    ] {
        let listed: Vec<Vec<_>> = text
            .lines()
            .skip_while(|line| !line.starts_with(heading))
            .skip(2)
            .take_while(|line| !line.is_empty())
            .map(|line| line.split(' ').skip(first).map(str::to_owned).collect())
            .collect();
        let rows = view[list].as_array().unwrap();
        assert!(!rows.is_empty(), "{list}");
        let expected: Vec<Vec<_>> = rows
            .iter()
            .map(|row| fields.iter().map(|field| cell(&row[field])).collect())
            .collect();
        assert_eq!(listed, expected, "{list}");
    }
}
