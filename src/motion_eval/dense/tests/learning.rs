//! What the models had learned: LE-30 (5) and (8).

use openut_space::estimate::{Estimator, PriorSnapshot, Reference, ReferenceId, TrackerSample};
use openut_space::{Quat, Vec3};

use super::super::super::long::tests::rows;
use super::super::super::long::{BodyPart, Posture};
use super::super::super::replay::record_prior;
use super::super::masked::{Seen, replay};
use super::super::plan::Window;
use super::intervals::moving;
use super::*;
use crate::motion_record::{Host, Row};

#[path = "../../../../crates/openut-space/tests/common/loss_ridge_body.rs"]
#[allow(dead_code)] // Only the body itself is needed here.
mod leg_body;

/// When the body starts to sit down for the first time and when it is back up, in
/// seconds.
const SITS: f64 = 160.0;
const RISES: f64 = 220.0;

/// The body's own time at `t`. It stands and walks between 45 and 85 (its cycle
/// lasts 60), goes back to 35 to sit on a chair, and returns to walk again.
fn body_time(t: f64) -> f64 {
    let between = |t: f64, from: f64, length: f64| {
        let phase = t.rem_euclid(2.0 * length);
        from + phase.min(2.0 * length - phase)
    };
    if t < SITS {
        between(t, 45.0, 40.0)
    } else if t < SITS + 14.0 {
        45.0 - (t - SITS)
    } else if t < RISES - 14.0 {
        between(t - SITS - 14.0, 31.0, 8.0)
    } else if t < RISES {
        31.0 + (t - RISES + 14.0)
    } else {
        between(t - RISES, 45.0, 40.0)
    }
}

/// The body with its head and without controllers. The feet of a walking body
/// move too fast for the truth to be usable at ten poses per second.
fn chair() -> Recording {
    let narrow = |v: Vec3| [v.x as f32, v.y as f32, v.z as f32];
    let turn = |q: Quat| [q.w as f32, q.x as f32, q.y as f32, q.z as f32];
    let mut recorded = rows(300.0, 50, |t, frame| {
        let body = leg_body::body((body_time(t) * 1e6) as u64);
        let hmd = frame.hmd.as_mut().unwrap();
        hmd.p = narrow(body.references[0].position);
        for (tracker, sample) in frame.trackers.iter_mut().zip(body.samples) {
            tracker.p = narrow(sample.position);
            tracker.q = turn(sample.rotation);
        }
    });
    for row in &mut recorded {
        if let crate::motion_record::Row::Vr(vr) = row {
            let t = vr.t as f64 / 1e6;
            let body = leg_body::body((body_time(t) * 1e6) as u64);
            vr.dev[0].q = Some(turn(body.references[0].rotation));
        }
    }
    Recording::new(&recorded)
}

#[test]
fn a_chair_that_was_never_learned_is_out_and_learned_standing_is_in() {
    let recording = chair();
    let args = ["--dense", "5", "--lengths", "10"];
    let plan = planned(&recording, &args);
    let windows = |from: f64, to: f64| -> Vec<(BodyPart, Window)> {
        plan.starts
            .iter()
            .filter(|start| (us(from)..=us(to)).contains(&start.at_us))
            .flat_map(|start| start.targets.iter().map(|t| (t.part, t.windows[0])))
            .collect()
    };
    let named = |windows: &[(BodyPart, Window)], novel: Novel| {
        windows.iter().filter(|(_, w)| w.novel == novel).count()
    };
    // Each combination needs a minute of samples before it can answer.
    let first = windows(5.0, 55.0);
    assert_eq!(named(&first, Novel::None), first.len());
    // After two minutes of the same movement, standing is nothing new.
    let standing = windows(140.0, 145.0);
    assert_eq!(standing.len(), 2 * 3);
    assert_eq!(named(&standing, Novel::In), standing.len());
    assert!(standing.iter().all(|(_, w)| w.posture == Posture::Stand));
    let feet = |windows: &[(BodyPart, Window)]| -> Vec<Window> {
        let feet = windows.iter().filter(|(part, _)| *part == BodyPart::Foot);
        feet.map(|(_, window)| *window).collect()
    };
    assert_eq!(feet(&standing).len(), 2 * 2);
    // The feet's models of this start have never seen the chair.
    let sitting = feet(&windows(SITS + 10.0, SITS + 10.0));
    assert_eq!(sitting.len(), 2);
    for window in sitting {
        assert_eq!((window.novel, window.posture), (Novel::Out, Posture::Sit));
    }
    // Once the body has been standing for a while, that is learned again.
    let again = windows(RISES + 40.0, 290.0);
    assert_eq!(again.len(), 7 * 3);
    assert_eq!(named(&again, Novel::In), again.len());
    // The limit decides.
    let strict = planned(
        &recording,
        &[&args[..], &["--set", "novel_lev=0.001"]].concat(),
    );
    let late = strict
        .starts
        .iter()
        .filter(|start| (us(100.0)..us(SITS)).contains(&start.at_us));
    for target in late.flat_map(|start| &start.targets) {
        assert_eq!(target.windows[0].novel, Novel::Out);
    }
}

#[test]
fn the_division_of_an_interval_follows_its_shares_of_time() {
    use super::super::plan::Tally;
    let novel = |cells, learned, not_learned, ready| {
        Tally {
            cells,
            learned,
            not_learned,
            ..Tally::default()
        }
        .novel(ready)
    };
    assert_eq!(novel(300, 270, 30, true), Novel::In);
    assert_eq!(novel(300, 269, 31, true), Novel::Edge);
    assert_eq!(novel(300, 151, 149, true), Novel::Edge);
    assert_eq!(novel(300, 150, 150, true), Novel::Out);
    // Time without an answer counts for neither.
    assert_eq!(novel(300, 260, 0, true), Novel::Edge);
    assert_eq!(novel(300, 0, 0, true), Novel::None);
    assert_eq!(novel(300, 300, 0, false), Novel::None);
    let posture = |postures| {
        Tally {
            postures,
            ..Tally::default()
        }
        .posture()
    };
    assert_eq!(posture([10, 20, 5, 0]), Posture::Sit);
    assert_eq!(posture([20, 20, 20, 0]), Posture::Low);
    assert_eq!(posture([0, 0, 0, 7]), Posture::Unknown);
}

/// Sways, and lowers everything to 1.08 m at 30 and to 0.7 m at 40 seconds, in
/// steps too small to be a jump. It is back at 1.65 m from 50 seconds on.
fn lowered() -> Recording {
    record(60.0, 100, |t, frame| {
        sway(t, frame);
        let down = f32::from(steps((t * 10.0).round() as u64)) * 0.19;
        frame.hmd.as_mut().unwrap().p[1] -= down;
        for tracker in &mut frame.trackers {
            tracker.p[1] -= down;
        }
    })
}

/// How many times 19 cm lower the body is at this tenth of a second.
fn steps(tenth: u64) -> u8 {
    match tenth {
        300..303 => (tenth - 299) as u8,
        303..400 => 3,
        400..402 => (tenth - 396) as u8,
        402..500 => 5,
        500..505 => (504 - tenth) as u8,
        _ => 0,
    }
}

fn posture(tenth: u64) -> &'static str {
    match steps(tenth) {
        0..2 => "stand",
        2..5 => "sit",
        _ => "low",
    }
}

#[test]
fn an_unseen_posture_teaches_neither_tonight_nor_the_next_nights() {
    let recording = lowered();
    let options = options(
        &[&recording],
        &[
            "--dense",
            "30",
            "--lengths",
            "0.6",
            "--prior",
            "chain",
            "--set",
            "prior_min_samples=20",
            "--set",
            "ridge_ready_samples=1",
            "--variant",
            "none=ridge,gate=turn,unseen=none",
            "--variant",
            "low=ridge,gate=turn,unseen=low",
            "--variant",
            "sit=ridge,gate=turn,unseen=sit",
            "--variant",
            "stand=ridge,gate=turn,unseen=stand",
        ],
    );
    let learned: Vec<(Vec<u64>, PriorSnapshot)> = options
        .variants
        .iter()
        .map(|variant| {
            let mut last = None;
            replay(&recording.0, &options, variant, None, &[], &mut |seen| {
                if let Seen::Open { estimator } = seen {
                    last = Some(estimator.clone());
                }
            })
            .unwrap();
            let last: Estimator = last.unwrap();
            let samples = (1..=3).map(|dev| {
                let pair = last.pair_status(dev, ReferenceId::Hmd).unwrap();
                let ridge = last.ridge_status(dev).unwrap();
                // The combination without references learns every sample.
                assert_eq!(ridge.subsets[0].samples, pair.samples);
                pair.samples
            });
            (
                samples.collect(),
                record_prior(&recording.0, &options, variant).unwrap(),
            )
        })
        .collect();
    let (all, prior) = &learned[0];
    assert_eq!(prior.parts.len(), 3);
    for (variant, (samples, snapshot)) in options.variants.iter().zip(&learned).skip(1) {
        // Tracked poses give ten samples per second, once tracking has settled.
        let first = 601 - all[0];
        let unseen = (first..601).filter(|t| posture(*t) == variant.name).count() as u64;
        assert!(unseen > 90, "{}", variant.name);
        for (seen, all) in samples.iter().zip(all) {
            assert_eq!(all - seen, unseen, "{}", variant.name);
        }
        assert_eq!(snapshot.parts.len(), 3);
        for (part, all) in snapshot.parts.iter().zip(&prior.parts) {
            assert_eq!(all.samples - part.samples, unseen, "{}", variant.name);
        }
    }
}

/// A moving body whose second tracker loses tracking after 90 seconds and starts
/// again through state 3, as a tracker does when it becomes the host.
fn restarted(host: bool) -> Recording {
    record(131.0, 100, |t, frame| {
        moving(t, frame);
        if host && (t - 90.0).abs() < 0.01 {
            frame.extra.push(Row::Host(Host { t: us(t), dev: 2 }));
        }
        if (90.05..95.95).contains(&t) {
            frame.drop_pose(2);
        } else if (95.95..97.05).contains(&t) {
            frame.tracker(2).st = 3;
        }
    })
}

#[test]
fn a_host_change_keeps_the_models_that_divide_and_estimate_an_interval() {
    let args = [
        "--dense",
        "30",
        "--lengths",
        "10",
        "--variant",
        "keep=ridge,gate=turn",
        "--variant",
        "drop=ridge,gate=turn,role_restart_s=0",
    ];
    // Without the host row, the restart discards the models of every variant,
    // and the 23 seconds before the start are too short to learn new ones.
    for (host, novel) in [(true, "in"), (false, "none")] {
        let output = evaluated(&[&restarted(host)], &args);
        let row = of(&output.lines, "one", 2)
            .find(|row| row["start_s"] == 120.0)
            .unwrap();
        assert_eq!(row["novel"], novel);
        assert_eq!(row["variants"]["keep"]["model"], host);
        assert_eq!(row["variants"]["drop"]["model"], false);
    }
}
