//! The evaluation-only variant values: LE-25 (10) and (11).

use openut_space::Quat;
use openut_space::estimate::{Estimator, PriorSnapshot, ReferenceId};

use super::super::super::replay::record_prior;
use super::*;

/// The time that `body(true)` spends below 0.8 m, in tenths of a second.
const LOW: std::ops::Range<u64> = 304..400;

/// Sways for 60 seconds. With `low`, the whole body sinks by 95 cm at 30 seconds
/// and rises at 40 seconds, in steps too small to be a jump, so that the learned
/// relations still hold. One foot does jump, at 35 seconds and back at 40.
fn body(low: bool) -> Recording {
    record(60.0, 100, move |t, frame| {
        sway(t, frame);
        if !low {
            return;
        }
        let tenths = (t * 10.0).round() as u64;
        let steps = match tenths {
            300..400 => (tenths - 299).min(5),
            400..404 => 404 - tenths,
            _ => 0,
        };
        let down = 0.19 * steps as f32;
        frame.hmd.as_mut().unwrap().p[1] -= down;
        for tracker in &mut frame.trackers {
            tracker.p[1] -= down;
        }
        if (350..400).contains(&tenths) {
            frame.tracker(3).p[2] += 0.3;
        }
    })
}

fn samples(estimator: &Estimator, dev: u32) -> u64 {
    let pair = estimator.pair_status(dev, ReferenceId::Hmd).unwrap();
    let ridge = estimator.ridge_status(dev).unwrap();
    // The subset without other references learns from every sample.
    assert_eq!(ridge.subsets[0].samples, pair.samples);
    pair.samples
}

const BASE: &str = "v=ridge,gate=turn";
const UNSEEN: &str = "v=ridge,gate=turn,unseen=low";

#[test]
fn unseen_low_leaves_out_only_samples_from_the_low_posture() {
    let recording = body(true);
    let last = |variant| {
        replayed(
            &recording,
            &["--set", "long_learn_s=50", "--variant", variant],
        )
        .last
    };
    let (base, unseen) = (last(BASE), last(UNSEEN));
    for dev in [1, 2] {
        // Tracked poses give ten samples per second.
        let left_out = samples(&base, dev) - samples(&unseen, dev);
        assert_eq!(left_out, LOW.end - LOW.start, "{dev}");
    }
    // The jump at 35 seconds already keeps the last five seconds out.
    assert_eq!(samples(&base, 3) - samples(&unseen, 3), 350 - LOW.start);
    assert_eq!(base.parts_status(), unseen.parts_status());
    assert!(base.parts_status().torso.is_some());
    for dev in 1..=3 {
        let detected = |estimator: &Estimator| {
            let guard = estimator.learning_guard_statistics(dev);
            (guard.hmd, guard.jump, guard.starts)
        };
        assert_eq!(detected(&base), detected(&unseen));
        assert_eq!(detected(&base).1 > 0, dev == 3);
    }
}

#[test]
fn unseen_low_changes_nothing_without_the_low_posture() {
    let recording = record(90.0, 100, |t, frame| {
        sway(t, frame);
        frame.tracker(2).q = yawed(25.0 * (t * 0.8).sin());
    });
    let [base, unseen] = [BASE, UNSEEN].map(|variant| {
        replayed_only(
            &recording,
            &[
                "--set",
                "long_learn_s=25",
                "--set",
                "ridge_ready_samples=100",
                "--variant",
                variant,
            ],
            |run| run.set == HiddenSet::One && run.hides(2),
        )
    });
    assert_eq!(format!("{:?}", base.last), format!("{:?}", unseen.last));
    assert_eq!(base.poses.len(), 650);
    assert_eq!(
        format!("{:?}", base.results),
        format!("{:?}", unseen.results)
    );
}

#[test]
fn unseen_low_is_also_left_out_of_the_previous_nights() {
    let snapshot = |recording: &Recording, variant| {
        let options = options(
            &[recording],
            &[
                "--prior",
                "chain",
                "--set",
                "prior_min_samples=20",
                "--set",
                "ridge_ready_samples=1",
                "--variant",
                variant,
            ],
        );
        record_prior(&recording.0, &options, &options.variants[0]).unwrap()
    };
    let torso = |snapshot: &PriorSnapshot| snapshot.parts[0].samples;
    let recording = body(true);
    let (base, unseen) = (snapshot(&recording, BASE), snapshot(&recording, UNSEEN));
    assert_eq!(base.parts.len(), 3);
    assert_eq!(torso(&base) - torso(&unseen), LOW.end - LOW.start);
    let standing = body(false);
    assert_eq!(snapshot(&standing, BASE), snapshot(&standing, UNSEEN));
}

#[test]
fn yaw_drift_turns_only_the_orientation_that_the_estimator_receives() {
    let recording = record(700.0, 900, |t, frame| {
        frame.keep(1);
        sway(t, frame);
        frame.tracker(1).q = yawed(20.0 * (t * 0.31).sin());
    });
    let args = |drift| {
        [
            "--set",
            "long_learn_s=50",
            "--set",
            "long_step_s=700",
            "--variant",
            drift,
        ]
    };
    let plain = replayed(&recording, &args("v=ridge,gate=turn"));
    let zero = replayed(&recording, &args("v=ridge,gate=turn,yaw_drift=0"));
    let one = replayed(&recording, &args("v=ridge,gate=turn,yaw_drift=1"));
    assert_eq!(
        plain.results[0].trackers[0].samples,
        zero.results[0].trackers[0].samples
    );
    let start = plain.plan.runs[0].start_us;
    let mut checked = 0;
    for ((plain, zero), one) in plain.poses.iter().zip(&zero.poses).zip(&one.poses) {
        assert_eq!(
            (plain.rotation, plain.position),
            (zero.rotation, zero.position)
        );
        assert_eq!(plain.usable, one.usable);
        // Slot 0 and tracker 0 make an even sum: the positive direction.
        let minutes = (plain.at_us - start) as f64 / 60e6;
        let expected = Quat::yaw(minutes.to_radians()) * plain.rotation;
        let error = [
            one.rotation.w - expected.w,
            one.rotation.x - expected.x,
            one.rotation.y - expected.y,
            one.rotation.z - expected.z,
        ];
        assert!(error.iter().all(|e| e.abs() < 1e-6), "{minutes}");
        checked += u64::from((9.99..10.02).contains(&minutes));
    }
    assert!(checked > 0, "ten degrees after ten minutes");
    let holds = |replayed: &Replayed| -> Vec<_> {
        let samples = &replayed.results[0].trackers[0].samples;
        samples.iter().map(|s| (s.cell, s.hold.to_bits())).collect()
    };
    assert_eq!(holds(&plain), holds(&one));
}

#[test]
fn yaw_drift_alternates_between_slots_and_trackers() {
    let replayed = replayed(
        &record(165.0, 500, |_, _| {}),
        &[
            "--set",
            "long_learn_s=30",
            "--set",
            "long_step_s=60",
            "--set",
            "long_max_s=60",
            "--variant",
            "v=joint,yaw_drift=6",
        ],
    );
    // One rotation about Y has a positive y component in its direction.
    let sign = |set, dev, start| {
        let poses = replayed.poses(set, dev);
        let last = poses.iter().rfind(|pose| pose.start_us == start).unwrap();
        last.rotation.y.signum() as i8
    };
    let (first, second) = (us(30.0), us(60.0));
    for (set, dev, order) in [
        (HiddenSet::One, 1, 0),
        (HiddenSet::One, 2, 0),
        (HiddenSet::Feet, 2, 0),
        (HiddenSet::Feet, 3, 1),
        (HiddenSet::All, 1, 0),
        (HiddenSet::All, 2, 1),
        (HiddenSet::All, 3, 2),
    ] {
        let positive = if order % 2 == 0 { 1 } else { -1 };
        assert_eq!(sign(set, dev, first), positive, "{set:?} {dev}");
        assert_eq!(sign(set, dev, second), -positive, "{set:?} {dev}");
    }
}
