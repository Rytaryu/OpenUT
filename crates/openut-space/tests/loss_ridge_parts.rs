//! LE-17 integration with the unchanged analytic three-tracker body.

use openut_space::estimate::{
    EstimateOutput, Estimator, Gate, Method, Params, PartEventKind, Phase, Reason, Reference,
    ReferenceId, TrackerSample,
};
use openut_space::{Quat, Vec3};

#[path = "common/loss_ridge_body.rs"]
mod leg;

fn configured(method: Method, gate: Gate, params: Params) -> Estimator {
    let mut e = Estimator::new(params).unwrap();
    e.set_method(method);
    e.set_gate(gate);
    e.set_calibrated(true, 0);
    e.observe_floor(0.0);
    drop(e.take_part_events());
    e
}

fn vector_bits(value: Vec3) -> [u64; 3] {
    [value.x, value.y, value.z].map(f64::to_bits)
}

fn assert_output_bits(actual: &EstimateOutput, expected: &EstimateOutput) {
    assert_eq!(vector_bits(actual.position), vector_bits(expected.position));
    assert_eq!(vector_bits(actual.velocity), vector_bits(expected.velocity));
    assert_eq!(
        [
            actual.rotation.w,
            actual.rotation.x,
            actual.rotation.y,
            actual.rotation.z
        ]
        .map(f64::to_bits),
        [
            expected.rotation.w,
            expected.rotation.x,
            expected.rotation.y,
            expected.rotation.z
        ]
        .map(f64::to_bits)
    );
    assert_eq!(actual.state, expected.state);
    assert_eq!(actual.phase, expected.phase);
    assert_eq!(actual.events, expected.events);
    assert_eq!(actual.clamped, expected.clamped);
}

fn assert_assignment(e: &Estimator) {
    let parts = e.parts_status();
    assert_eq!(parts.torso, Some(leg::WAIST));
    assert_eq!(parts.left, Some(leg::LEFT_ANKLE));
    assert_eq!(parts.right, Some(leg::RIGHT_ANKLE));
}

fn assert_no_votes(e: &Estimator) {
    let parts = e.parts_status();
    assert_eq!(parts.torso, None);
    assert_eq!(parts.left, None);
    assert_eq!(parts.right, None);
    assert_eq!(parts.torso_votes, 0);
    assert_eq!(parts.side_votes, 0);
}

#[test]
fn body_a_parts_are_decided_within_twenty_seconds_and_stable_for_ten_minutes() {
    let mut e = configured(Method::Ridge, Gate::Turn, Params::default());
    let mut decided = None;
    let mut changes = 0;
    for tick in 0..6000 {
        let frame = leg::body(20_000_000 + tick * 100_000);
        for sample in frame.samples {
            let refs = frame.references_for(sample.dev, &[]);
            let before_solves = e.ridge_status(sample.dev).map_or(0, |s| s.solves);
            let before_parts = e.parts_status();
            let output = e.prepare(sample, &refs);
            assert_eq!(vector_bits(output.position), vector_bits(sample.position));
            assert_eq!(vector_bits(output.velocity), vector_bits(sample.velocity));
            assert_eq!(output.state, sample.state);
            assert_eq!(output.phase, Phase::Tracking);
            assert_eq!(e.parts_status(), before_parts, "prepare must not vote");
            let prepared = e.ridge_status(sample.dev).map_or(0, |s| s.solves);
            assert_eq!(prepared, before_solves, "prepare must not solve");
            e.learn(sample, &refs);
            let status = e.ridge_status(sample.dev).unwrap();
            assert!(status.solves.saturating_sub(prepared) <= 2);
            assert!(status.last_solves <= 2);
            for event in e.take_part_events() {
                changes += u64::from(event.kind == PartEventKind::Changed);
            }
            let parts = e.parts_status();
            if parts.left.is_some() && parts.right.is_some() {
                decided.get_or_insert(tick * 100_000);
                assert_assignment(&e);
            }
            if decided.is_some() {
                assert_assignment(&e);
                assert_eq!(parts.changes, 0);
            }
        }
    }
    let decided_us = decided.expect("the fixed three-tracker body must classify");
    assert!(decided_us <= 20_000_000, "decision took {decided_us} us");
    assert_eq!(changes, 0);
    let parts = e.parts_status();
    println!(
        "LE17 parts body=A training_s=600 sample_hz=10 decided_us={decided_us} torso={} left={} right={} torso_votes={} side_votes={} changes={changes}",
        parts.torso.unwrap(),
        parts.left.unwrap(),
        parts.right.unwrap(),
        parts.torso_votes,
        parts.side_votes
    );
}

fn joint_params() -> Vec<Params> {
    let common = Params {
        settle_s: 0.0,
        ready_samples: 10,
        ready_pairs: 5,
        ridge_ready_samples: 10,
        ridge_solve_s: 0.5,
        horizon_s: [0.1, 0.3],
        ..Params::default()
    };
    vec![
        Params {
            ridge_refs: 1.0,
            ridge_hip: 0.0,
            ridge_mu: 0.001,
            turn_ood: 0.0,
            ..common.clone()
        },
        common.clone(),
        Params {
            ridge_refs: 1.0,
            ridge_hip: 1.0,
            ridge_mu: 0.00003,
            turn_ood: 2.0,
            part_torso_gap_m: 0.1,
            part_torso_below_m: 0.05,
            part_foot_max_m: 0.6,
            part_side_hmd_m: 0.7,
            part_side_gap_m: 0.05,
            part_side_level_m: 0.2,
            part_votes: 2,
            part_agree: 1.0,
            part_window: 2,
            ..common.clone()
        },
        Params {
            ridge_refs: 0.0,
            ridge_hip: 0.0,
            ridge_mu: 0.0003,
            turn_ood: 1.0,
            ..common
        },
    ]
}

#[test]
fn joint_ignores_every_new_parameter_and_never_collects_parts_votes() {
    for gate in [Gate::Score, Gate::Turn] {
        let mut variants: Vec<_> = joint_params()
            .into_iter()
            .map(|params| configured(Method::Joint, gate, params))
            .collect();
        for tick in 0..500 {
            let frame = leg::body(20_000_000 + tick * 100_000);
            let lost: &[u32] = if (250..270).contains(&tick) {
                &[leg::LEFT_ANKLE, leg::RIGHT_ANKLE]
            } else if (200..230).contains(&tick) {
                &[leg::RIGHT_ANKLE]
            } else {
                &[]
            };
            for mut sample in frame.samples {
                if lost.contains(&sample.dev) {
                    sample.status = 4;
                    sample.state = 1;
                }
                let references: Vec<_> = frame
                    .references_for(sample.dev, lost)
                    .into_iter()
                    .filter(|r| !((260..275).contains(&tick) && r.id == ReferenceId::Hmd))
                    .collect();
                let expected = variants[0].step(sample, &references);
                for actual in variants.iter_mut().skip(1) {
                    assert_output_bits(&actual.step(sample, &references), &expected);
                }
                for variant in &mut variants {
                    assert_no_votes(variant);
                    assert!(variant.take_part_events().is_empty());
                }
            }
        }
    }
}

#[test]
fn parts_do_not_vote_without_three_connected_usable_trackers_and_hmd() {
    for (count, without_hmd, guarded_waist) in [
        (2, false, false),
        (4, false, false),
        (3, true, false),
        (3, false, true),
    ] {
        let mut e = configured(Method::Ridge, Gate::Score, Params::default());
        for tick in 0..200 {
            let mut frame = leg::body(tick * 100_000);
            if guarded_waist {
                frame.samples[0].position.x += 3.0;
                for r in &mut frame.references {
                    if r.id == ReferenceId::Tracker(leg::WAIST) {
                        r.position = frame.samples[0].position;
                    }
                }
            }
            let mut samples = frame.samples.to_vec();
            if count == 2 {
                samples.truncate(2);
            } else if count == 4 {
                let fourth = TrackerSample {
                    dev: 4,
                    position: frame.samples[1].position + Vec3::new(0.25, 0.0, 0.0),
                    ..frame.samples[1]
                };
                samples.push(fourth);
                frame.references.push(Reference {
                    id: ReferenceId::Tracker(4),
                    at_us: fourth.at_us,
                    position: fourth.position,
                    rotation: fourth.rotation,
                    valid: true,
                    worn: None,
                });
            }
            for sample in samples {
                let refs: Vec<_> = frame
                    .references_for(sample.dev, &[])
                    .into_iter()
                    .filter(|r| !(without_hmd && r.id == ReferenceId::Hmd))
                    .filter(|r| !(count == 2 && r.id == ReferenceId::Tracker(leg::RIGHT_ANKLE)))
                    .collect();
                e.step(sample, &refs);
            }
            assert_no_votes(&e);
        }
        assert!(e.take_part_events().iter().all(|event| {
            !matches!(event.kind, PartEventKind::Decided | PartEventKind::Changed)
        }));
        if guarded_waist {
            assert!(e.learning_guard_statistics(leg::WAIST).hmd > 0);
        }
    }
}

fn classified() -> (Estimator, u64) {
    let mut e = configured(Method::Ridge, Gate::Score, Params::default());
    for tick in 0..=200 {
        let frame = leg::body(tick * 100_000);
        for sample in frame.samples {
            e.step(sample, &frame.references_for(sample.dev, &[]));
        }
        if e.parts_status().left.is_some() && e.parts_status().right.is_some() {
            assert_assignment(&e);
            drop(e.take_part_events());
            return (e, (tick + 1) * 100_000);
        }
    }
    panic!("the unchanged body must classify within twenty seconds");
}

#[test]
fn connection_state_three_calibration_and_space_changes_reset_recognition() {
    for reset in 0..5 {
        let (mut e, at_us) = classified();
        match reset {
            0 => {
                e.disconnect_tracker(leg::LEFT_ANKLE, at_us);
            }
            1 => {
                e.reset_tracker(leg::LEFT_ANKLE, Reason::Reconnect, at_us);
            }
            2 => {
                e.set_calibrated(false, at_us);
            }
            3 => {
                e.reset_all(Reason::SpaceChange, at_us);
            }
            _ => {
                let frame = leg::body(at_us);
                let mut sample = frame.samples[1];
                sample.status = 3;
                e.step(sample, &frame.references_for(sample.dev, &[]));
            }
        }
        assert_no_votes(&e);
        let events = e.take_part_events();
        assert!(
            events
                .iter()
                .any(|event| event.kind == PartEventKind::Reset)
        );
    }
}
