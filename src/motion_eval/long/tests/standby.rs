//! Trackers that go to standby during a loss: SB-4 (2) to (6).

use openut_space::Quat;

use super::super::masked::{Origin, Sample, Source};
use super::*;

const HOLD: &str = "v=ridge,gate=turn,standby_s=300,standby=hold";
const FOLLOW: &str = "v=ridge,gate=turn,standby_s=300,standby=follow";
const RIDGE: &str = "v=ridge,gate=turn,standby_s=300,standby=ridge";
/// Every interval starts here, and its trackers go to standby at `ASLEEP`.
const START: f64 = 110.0;
const ASLEEP: f64 = START + 300.0;

fn args(variant: &str) -> [&str; 6] {
    [
        "--set",
        "long_learn_s=110",
        "--set",
        "ridge_ready_samples=200",
        "--variant",
        variant,
    ]
}

fn rotation(q: [f32; 4]) -> Quat {
    let [w, x, y, z] = q.map(f64::from);
    Quat::new(w, x, y, z).normalized().unwrap()
}

fn degrees(a: Quat, b: Quat) -> f64 {
    let turn = a.conjugate() * b;
    2.0 * Vec3::new(turn.x, turn.y, turn.z)
        .norm()
        .atan2(turn.w.abs())
        .to_degrees()
}

/// The HMD turns, and below it the three trackers turn further as one rigid
/// body. Every tracker is then linear in the HMD and any other tracker.
fn turn(t: f64, frame: &mut Frame) {
    let head = 30.0 * (t * 0.31).sin();
    let body = head + 25.0 * (t * 0.23).sin();
    frame.hmd.as_mut().unwrap().q = yawed(head);
    for tracker in &mut frame.trackers {
        let [x, y, z] = tracker.p.map(f64::from);
        let p = Quat::yaw(body.to_radians()).rotate(Vec3::new(x, y, z + 0.1));
        tracker.p = [p.x as f32, p.y as f32, p.z as f32];
        tracker.q = yawed(body + 15.0 * f64::from(tracker.dev));
    }
    sway(t, frame);
}

/// Poses of one hidden tracker alone, before and after it went to standby.
fn split(replayed: &Replayed, dev: u8) -> (Vec<&HiddenPose>, Vec<&HiddenPose>) {
    replayed
        .poses(HiddenSet::One, dev)
        .into_iter()
        .partition(|pose| pose.at_us <= us(ASLEEP))
}

fn bits(poses: &[&HiddenPose]) -> Vec<[u64; 8]> {
    poses
        .iter()
        .map(|pose| {
            let (p, q) = (pose.position, pose.rotation);
            [p.x, p.y, p.z, q.w, q.x, q.y, q.z]
                .map(f64::to_bits)
                .iter()
                .chain([&pose.at_us])
                .copied()
                .collect::<Vec<_>>()
                .try_into()
                .unwrap()
        })
        .collect()
}

#[test]
fn poses_until_standby_are_unchanged_and_hold_repeats_the_last_one() {
    let recording = record(430.0, 500, turn);
    let foot = |run: &RunPlan| run.set == HiddenSet::One && run.hides(2);
    let plain = replayed_only(&recording, &args("v=ridge,gate=turn"), foot);
    let hold = replayed_only(&recording, &args(HOLD), foot);
    assert_eq!(hold.plan.runs[0].start_us, us(START));
    let (before, after) = split(&hold, 2);
    let (expected, moving) = split(&plain, 2);
    // The pose at exactly 300 seconds still reaches the estimator.
    assert_eq!(before.last().unwrap().at_us, us(ASLEEP));
    assert_eq!(bits(&before), bits(&expected));
    assert_eq!((after.len(), moving.len()), (39, 39));
    let last = before.last().unwrap();
    for pose in &after {
        assert_eq!(pose.position, last.position);
        assert!(degrees(pose.rotation, last.rotation) < 1e-6);
    }
    let farthest = moving
        .iter()
        .map(|pose| (pose.position - last.position).norm())
        .fold(0.0, f64::max);
    assert!(farthest > 0.1, "the estimate would have moved");
}

#[test]
fn follow_uses_the_height_of_the_hmd_only_for_the_torso() {
    let recording = record(430.0, 500, |t, frame| {
        // Turn a little while learning, so that the parts can be told apart.
        sway(t.min(400.0), frame);
        if t > ASLEEP + 5.0 {
            let hmd = frame.hmd.as_mut().unwrap();
            hmd.p[0] += 1.0;
            hmd.p[1] -= 0.4;
            hmd.q = yawed(90.0);
        }
    });
    let replayed = replayed(&recording, &args(FOLLOW));
    let hmd = {
        let mut frame = standing();
        sway(400.0, &mut frame);
        let [x, y, z] = frame.hmd.unwrap().p.map(f64::from);
        Vec3::new(x, y, z)
    };
    for (dev, part) in [(1, BodyPart::Torso), (2, BodyPart::Foot)] {
        let run = replayed
            .plan
            .runs
            .iter()
            .find(|run| run.set == HiddenSet::One && run.hides(dev.into()))
            .unwrap();
        assert_eq!(run.hidden[0].part, part);
        let (before, after) = split(&replayed, dev);
        let last = before.last().unwrap();
        let moved = Vec3::new(1.0, 0.0, 0.0);
        let quarter = Quat::yaw(90.0_f64.to_radians());
        let mut expected = hmd + moved + quarter.rotate(last.position - hmd);
        expected.y = last.position.y - if dev == 1 { 0.4 } else { 0.0 };
        for pose in after {
            let (position, rotation) = if pose.at_us > us(ASLEEP + 5.0) {
                (expected, quarter * last.rotation)
            } else {
                (last.position, last.rotation)
            };
            assert!((pose.position - position).norm() < 1e-6, "{dev}");
            assert!(degrees(pose.rotation, rotation) < 1e-3, "{dev}");
        }
    }
}

#[test]
fn ridge_finds_the_pose_without_the_trackers_own_orientation() {
    // The second recording has another orientation of the foot after standby.
    let [recording, other] = [0.0, 70.0].map(|angle| {
        record(440.0, 500, move |t, frame| {
            turn(t, frame);
            if t > ASLEEP {
                let q = Quat::yaw(f64::to_radians(angle)) * rotation(frame.tracker(2).q);
                frame.tracker(2).q = [q.w as f32, q.x as f32, q.y as f32, q.z as f32];
            }
        })
    });
    let hides = |run: &RunPlan| run.hides(2);
    let ridge = replayed_only(&recording, &args(RIDGE), hides);
    let (_, after) = split(&ridge, 2);
    let (_, turned) = {
        let other = replayed_only(&other, &args(RIDGE), hides);
        let (before, after) = split(&other, 2);
        (bits(&before), bits(&after))
    };
    assert_eq!(bits(&after), turned);
    let mut checked = 0;
    for set in [HiddenSet::One, HiddenSet::Feet, HiddenSet::All] {
        for pose in ridge.poses(set, 2) {
            // The difference at the start shrinks with a time constant of 3 s.
            if pose.at_us < us(ASLEEP + 15.0) {
                continue;
            }
            let references: &[u32] = match set {
                HiddenSet::One => &[1, 3],
                HiddenSet::Feet => &[1],
                HiddenSet::All => &[],
            };
            assert_eq!(pose.references, references);
            // The HMD alone does not know how far the body turns below it.
            if set == HiddenSet::All {
                continue;
            }
            let mut frame = standing();
            turn(pose.at_us as f64 / 1e6, &mut frame);
            let truth = frame.tracker(2);
            let [x, y, z] = truth.p.map(f64::from);
            assert!((pose.position - Vec3::new(x, y, z)).norm() < 0.01);
            assert!(degrees(pose.rotation, rotation(truth.q)) < 2.0);
            checked += 1;
        }
    }
    assert_eq!(checked, 2 * 30);
    // The same through the totals.
    for sample in &ridge.measured(HiddenSet::One, 2).samples {
        if let Origin::Standby { held, .. } = sample.origin {
            assert!(!held);
        }
    }
}

/// One tracker stays in place without a model, so it is held all the time. It
/// goes to standby at 90 seconds; its true pose leaves it afterwards.
fn left_behind() -> Recording {
    record(150.0, 100, |t, frame| {
        frame.keep(1);
        let (distance, angle) = match t {
            ..100.05 => (0.0, 0.0),
            ..110.05 => (0.08, 10.0),
            ..110.15 => (0.2, 40.0),
            ..120.05 => (0.35, 40.0),
            ..130.05 => (0.35, 40.0),
            ..130.15 => (0.5, 90.0),
            ..130.25 => (0.7, 90.0),
            ..130.35 => (0.85, 90.0),
            ..130.45 => (1.0, 90.0),
            _ => (1.15, 90.0),
        };
        let tracker = frame.tracker(1);
        tracker.p[0] = distance;
        tracker.q = yawed(angle);
        if t > 120.05 {
            frame.hmd.as_mut().unwrap().p[1] = 1.2;
        }
    })
}

#[test]
fn totals_after_standby_match_hand_counted_errors() {
    let recording = left_behind();
    let Output { json, lines, .. } = evaluated(
        &[&recording],
        &[
            "--set",
            "long_learn_s=30",
            "--set",
            "ready_samples=1000000",
            "--variant",
            "v=joint,standby_s=60",
        ],
    );
    let group = |posture: &str| {
        let groups = json["groups"].as_array().unwrap();
        groups
            .iter()
            .find(|group| {
                group["night"].is_null() && group["posture"] == posture && group["variant"] == "v"
            })
            .unwrap()
    };
    // Tenths of a second after 90.0: 100 at 0 and 0 degrees, 100 at 8 cm and 10
    // degrees, 1 at 20 cm and 99 at 35 cm and 40 degrees while standing; then
    // 100 at 35 cm and 40 degrees, 4 on the way and 195 at 1.15 m and 90
    // degrees while sitting.
    for (posture, expected) in [
        (
            "all",
            serde_json::json!({
                "intervals": 1, "counted_s": 59.9, "found": 0.0,
                "within_10": 33.4, "over_30": 66.4, "over_100": 32.6,
                "median_cm": 35.0, "p95_cm": 115.0,
                "median_deg": 40.0, "p95_deg": 90.0,
            }),
        ),
        (
            "stand",
            serde_json::json!({
                "intervals": 1, "counted_s": 30.0, "found": 0.0,
                "within_10": 66.7, "over_30": 33.0, "over_100": 0.0,
                "median_cm": 8.0, "p95_cm": 35.0,
                "median_deg": 10.0, "p95_deg": 40.0,
            }),
        ),
        (
            "sit",
            serde_json::json!({
                "intervals": 1, "counted_s": 29.9, "found": 0.0,
                "within_10": 0.0, "over_30": 100.0, "over_100": 65.2,
                "median_cm": 115.0, "p95_cm": 115.0,
                "median_deg": 90.0, "p95_deg": 90.0,
            }),
        ),
    ] {
        assert_eq!(group(posture)["standby"], expected, "{posture}");
    }
    // The estimator found the position only until standby.
    assert_eq!(group("all")["counted_s"], 120.0);
    assert_eq!(group("all")["sources"][4]["share"], 100.0);
    assert_eq!(group("sit")["sources"][4]["share"], Value::Null);
    assert_eq!(lines[0]["variants"]["v"]["stop_s"], 60.1);
    assert_eq!(lines[0]["counted_s"], 120.0);
}

#[test]
fn an_interval_that_ends_before_standby_has_empty_totals() {
    let recording = record(100.0, 100, |_, frame| frame.keep(1));
    let report = json(
        &[&recording],
        &[
            "--set",
            "long_learn_s=30",
            "--variant",
            "v=joint,standby_s=840",
        ],
    );
    let groups = report["groups"].as_array().unwrap();
    let standby = &groups.iter().find(|g| g["variant"] == "v").unwrap()["standby"];
    assert_eq!(
        (&standby["intervals"], &standby["counted_s"]),
        (&0.into(), &0.0.into())
    );
    assert_eq!(standby["within_10"], Value::Null);
    assert_eq!(standby["median_deg"], Value::Null);
}

#[test]
fn standby_time_is_apart_from_the_estimators_own_sources() {
    let recording = record(ASLEEP + 20.0, 500, turn);
    let foot = |run: &RunPlan| run.set == HiddenSet::One && run.hides(2);
    let replayed = replayed_only(&recording, &args(RIDGE), foot);
    let samples = &replayed.measured(HiddenSet::One, 2).samples;
    let (asleep, awake): (Vec<&Sample>, Vec<_>) =
        samples.iter().partition(|sample| sample.source().is_none());
    assert_eq!((awake.len(), asleep.len()), (601, 39));
    assert!(
        awake
            .iter()
            .any(|sample| sample.source() == Some(Source::Ridge))
    );
    assert!(asleep.iter().all(|sample| sample.cell > 3000));
}
