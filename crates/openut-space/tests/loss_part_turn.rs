//! LE-23: the real part classifier selects one angle at each loss onset.

use openut_space::estimate::{
    EstimateOutput, Estimator, EventKind, Gate, Method, Params, Phase, Reason, Reference,
    ReferenceId, TrackerSample,
};
use openut_space::{Quat, Vec3};

#[path = "common/loss_ridge_body.rs"]
mod leg;

fn params() -> Params {
    Params {
        settle_s: 0.0,
        ready_samples: 10,
        ready_pairs: 5,
        ridge_ready_samples: 10,
        ridge_solve_s: 0.5,
        horizon_s: [0.1, 0.3],
        ridge_range_margin: 10.0,
        part_votes: 2,
        ..Params::default()
    }
}

fn scene(at_us: u64, count: usize) -> (Vec<TrackerSample>, Vec<Reference>) {
    let positions = [
        Vec3::new(0.0, 0.875, 0.0),
        Vec3::new(-0.125, 0.125, 0.0),
        Vec3::new(0.125, 0.125, 0.0),
        Vec3::new(0.25, 0.125, 0.0),
    ];
    let samples: Vec<_> = positions[..count]
        .iter()
        .enumerate()
        .map(|(index, &position)| TrackerSample {
            dev: index as u32 + 1,
            at_us,
            status: 2,
            position,
            rotation: Quat::IDENTITY,
            velocity: Vec3::ZERO,
            state: 0,
        })
        .collect();
    let mut references = vec![Reference {
        id: ReferenceId::Hmd,
        at_us,
        position: Vec3::new(0.0, 1.625, 0.0),
        rotation: Quat::IDENTITY,
        valid: true,
        worn: Some(true),
    }];
    references.extend(samples.iter().map(|s| Reference {
        id: ReferenceId::Tracker(s.dev),
        at_us,
        position: s.position,
        rotation: s.rotation,
        valid: true,
        worn: None,
    }));
    (samples, references)
}

fn configured(method: Method, gate: Gate, p: Params) -> Estimator {
    let mut e = Estimator::new(p).unwrap();
    e.set_method(method);
    e.set_gate(gate);
    e.set_calibrated(true, 0);
    e.observe_floor(0.0);
    e
}

fn trained(method: Method, gate: Gate, count: usize, p: Params) -> Estimator {
    let mut e = configured(method, gate, p);
    for tick in 0..200 {
        let (samples, references) = scene(tick * 100_000, count);
        for sample in samples {
            e.step(sample, &references);
        }
    }
    assert!(e.pair_status(1, ReferenceId::Hmd).unwrap().ready);
    e
}

fn sample(e: &mut Estimator, dev: u32, at_us: u64, status: i8, rotation: Quat) -> EstimateOutput {
    let (samples, references) = scene(at_us, 3);
    e.step(
        TrackerSample {
            status,
            rotation,
            state: u8::from(status == 4),
            ..samples[dev as usize - 1]
        },
        &references,
    )
}

fn angle(e: &Estimator, dev: u32) -> Option<f64> {
    e.diagnostics(dev).unwrap().turn_deg
}

fn assert_bits(a: &EstimateOutput, b: &EstimateOutput) {
    assert_eq!(
        [
            a.position.x,
            a.position.y,
            a.position.z,
            a.velocity.x,
            a.velocity.y,
            a.velocity.z,
            a.rotation.w,
            a.rotation.x,
            a.rotation.y,
            a.rotation.z
        ]
        .map(f64::to_bits),
        [
            b.position.x,
            b.position.y,
            b.position.z,
            b.velocity.x,
            b.velocity.y,
            b.velocity.z,
            b.rotation.w,
            b.rotation.x,
            b.rotation.y,
            b.rotation.z
        ]
        .map(f64::to_bits),
    );
    assert_eq!((a.state, a.phase, a.clamped), (b.state, b.phase, b.clamped));
    assert_eq!(a.events, b.events);
}

#[test]
fn torso_and_each_foot_resume_at_the_inclusive_selected_boundary() {
    let trained = trained(Method::Ridge, Gate::Turn, 3, params());
    let parts = trained.parts_status();
    assert_eq!(
        (parts.torso, parts.left, parts.right),
        (Some(1), Some(2), Some(3))
    );
    for (dev, threshold) in [(1, 5.0_f64), (2, 10.0), (3, 10.0)] {
        let mut e = trained.clone();
        let origin = Quat::yaw(0.71);
        let held = sample(&mut e, dev, 20_000_000, 4, origin);
        assert_eq!(held.phase, Phase::Holding);
        assert_eq!(angle(&e, dev), Some(threshold));
        let almost = sample(
            &mut e,
            dev,
            20_100_000,
            4,
            origin * Quat::yaw((threshold - 0.1).to_radians()),
        );
        assert_eq!(almost.phase, Phase::Holding);
        let resumed = sample(
            &mut e,
            dev,
            20_200_000,
            4,
            origin * Quat::yaw(threshold.to_radians()),
        );
        assert_eq!(resumed.phase, Phase::Estimating);
        assert!(
            resumed
                .events
                .iter()
                .any(|event| event.kind == EventKind::Resume)
        );
        assert_eq!(
            [resumed.position.x, resumed.position.y, resumed.position.z].map(f64::to_bits),
            [almost.position.x, almost.position.y, almost.position.z].map(f64::to_bits)
        );
        assert_eq!(
            sample(&mut e, dev, 20_300_000, 4, origin).phase,
            Phase::Estimating
        );
    }
}

#[test]
fn torso_only_classification_selects_feet_without_requiring_left_or_right() {
    let mut p = params();
    p.turn_torso_deg = 3.0;
    p.turn_foot_deg = 7.0;
    p.turn_undecided_deg = 13.0;
    p.part_side_gap_m = 1.0;
    let trained = trained(Method::Ridge, Gate::Turn, 3, p);
    assert_eq!(trained.parts_status().torso, Some(1));
    assert_eq!(
        (trained.parts_status().left, trained.parts_status().right),
        (None, None)
    );
    for (dev, expected) in [(1, 3.0), (2, 7.0), (3, 7.0)] {
        let mut e = trained.clone();
        sample(&mut e, dev, 20_000_000, 4, Quat::IDENTITY);
        assert_eq!(angle(&e, dev), Some(expected));
    }
}

#[test]
fn two_four_unclassified_and_joint_use_the_undecided_angle_for_every_tracker() {
    for (count, method, unclassified) in [
        (2, Method::Ridge, false),
        (4, Method::Ridge, false),
        (3, Method::Ridge, true),
        (3, Method::Joint, false),
    ] {
        let mut p = params();
        p.turn_torso_deg = 3.0;
        p.turn_foot_deg = 7.0;
        p.turn_undecided_deg = 13.0;
        if unclassified {
            p.part_votes = 1_000_000_000;
        }
        let trained = trained(method, Gate::Turn, count, p);
        assert_eq!(trained.parts_status().torso, None);
        for dev in 1..=count as u32 {
            let mut e = trained.clone();
            let (samples, refs) = scene(20_000_000, count);
            e.step(
                TrackerSample {
                    status: 4,
                    ..samples[dev as usize - 1]
                },
                &refs,
            );
            assert_eq!(angle(&e, dev), Some(13.0));
        }
    }
}

#[test]
fn an_ongoing_loss_keeps_its_angle_after_other_tracker_reconnect_then_next_loss_reselects() {
    let mut p = params();
    p.turn_undecided_deg = 13.0;
    let mut e = trained(Method::Ridge, Gate::Turn, 3, p);
    assert_eq!(e.parts_status().torso, Some(1));
    sample(&mut e, 1, 20_000_000, 4, Quat::IDENTITY);
    assert_eq!(angle(&e, 1), Some(5.0));
    e.reset_tracker(2, Reason::Reconnect, 20_050_000);
    assert_eq!(e.parts_status().torso, None);
    assert_eq!(angle(&e, 1), Some(5.0));
    let resumed = sample(&mut e, 1, 20_100_000, 4, Quat::yaw(5.0_f64.to_radians()));
    assert_eq!(resumed.phase, Phase::Estimating);
    sample(&mut e, 1, 20_200_000, 2, Quat::IDENTITY);
    assert_eq!(angle(&e, 1), None);
    sample(&mut e, 1, 20_300_000, 4, Quat::IDENTITY);
    assert_eq!(angle(&e, 1), Some(13.0));
}

#[test]
fn calibration_drops_the_pinned_angle_and_first_lost_pose_pins_again() {
    let mut p = params();
    p.turn_undecided_deg = 13.0;
    let mut e = trained(Method::Ridge, Gate::Turn, 3, p);
    sample(&mut e, 1, 20_000_000, 4, Quat::IDENTITY);
    assert_eq!(angle(&e, 1), Some(5.0));
    e.reset_all(Reason::Calibration, 20_050_000);
    assert_eq!(angle(&e, 1), None);
    sample(&mut e, 1, 20_100_000, 4, Quat::IDENTITY);
    assert_eq!(angle(&e, 1), Some(13.0));
}

#[test]
fn recognition_reset_on_the_onset_pose_is_applied_before_selecting_the_angle() {
    let mut p = params();
    p.turn_torso_deg = 3.0;
    p.turn_foot_deg = 7.0;
    p.turn_undecided_deg = 13.0;
    let mut e = trained(Method::Ridge, Gate::Turn, 3, p);
    assert_eq!(e.parts_status().torso, Some(1));
    // A newly connected device resets recognition on this same prepare call.
    let (samples, refs) = scene(20_000_000, 4);
    e.step(
        TrackerSample {
            status: 4,
            ..samples[3]
        },
        &refs,
    );
    assert_eq!(e.parts_status().torso, None);
    assert_eq!(angle(&e, 4), Some(13.0));
}

#[test]
fn zero_angle_starts_on_the_first_lost_pose_when_a_model_is_ready() {
    for method in [Method::Joint, Method::Ridge] {
        let mut p = params();
        p.set("turn_deg", "0").unwrap();
        let mut e = trained(method, Gate::Turn, 3, p);
        let output = sample(&mut e, 1, 20_000_000, 4, Quat::IDENTITY);
        assert_eq!(angle(&e, 1), Some(0.0));
        assert_eq!(output.phase, Phase::Estimating);
        assert!(
            output
                .events
                .iter()
                .any(|event| event.kind == EventKind::Start)
        );
    }
}

#[test]
fn score_ignores_all_angles_and_joint_ignores_torso_and_foot_angles_bit_exactly() {
    for (method, gate) in [
        (Method::Joint, Gate::Score),
        (Method::Ridge, Gate::Score),
        (Method::Joint, Gate::Turn),
    ] {
        let base = params();
        let mut altered = base.clone();
        altered.turn_torso_deg = 0.0;
        altered.turn_foot_deg = 179.0;
        if gate == Gate::Score {
            altered.turn_undecided_deg = 37.0;
        }
        let mut a = configured(method, gate, base);
        let mut b = configured(method, gate, altered);
        let mut estimated = 0;
        for tick in 0..500 {
            let frame = leg::body(20_000_000 + tick * 100_000);
            let lost = if (450..480).contains(&tick) {
                &[1, 2, 3][..]
            } else {
                &[]
            };
            for mut value in frame.samples {
                if lost.contains(&value.dev) {
                    value.status = 4;
                    value.state = 1;
                }
                let refs = frame.references_for(value.dev, lost);
                let output_a = a.step(value, &refs);
                let output_b = b.step(value, &refs);
                estimated += usize::from(output_a.phase == Phase::Estimating);
                assert_bits(&output_a, &output_b);
            }
        }
        assert!(
            estimated > 0,
            "the analytic body must exercise model output"
        );
    }
}

#[test]
fn part_angles_and_legacy_alias_accept_boundaries_decimals_and_order_atomically() {
    let names = [
        "turn_deg",
        "turn_torso_deg",
        "turn_foot_deg",
        "turn_undecided_deg",
    ];
    for name in names {
        let mut p = Params::default();
        for value in ["0", "180", "4.9", "10.0"] {
            p.set(name, value).unwrap();
        }
        for value in ["-1", "180.01", "NaN", "inf", "-inf", "invalid"] {
            let before = p.clone();
            assert!(p.set(name, value).is_err());
            assert_eq!(p, before);
        }
    }
    let mut p = Params::default();
    p.set("turn_deg", "10").unwrap();
    p.set("turn_torso_deg", "3").unwrap();
    assert_eq!(
        (p.turn_torso_deg, p.turn_foot_deg, p.turn_undecided_deg),
        (3.0, 10.0, 10.0)
    );
    p.set("turn_deg", "5").unwrap();
    assert_eq!(
        (p.turn_torso_deg, p.turn_foot_deg, p.turn_undecided_deg),
        (5.0, 5.0, 5.0)
    );
}
