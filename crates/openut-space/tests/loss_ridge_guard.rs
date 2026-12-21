use openut_space::estimate::{
    Estimator, EventKind, Gate, Method, Params, Phase, Reason, Reference, ReferenceId, RidgeStatus,
    TrackerSample,
};
use openut_space::{Quat, Vec3};

const Q: u32 = 9;
const TARGETS: [u32; 2] = [1, 2];
const STEP: u64 = 100_000;

// These LE-15/LE-16 regressions retain their original slot masks and model.
fn legacy_defaults() -> Params {
    Params {
        ridge_refs: 1.0,
        ridge_hip: 0.0,
        ridge_mu: 0.001,
        turn_ood: 0.0,
        ..Params::default()
    }
}

fn params() -> Params {
    Params {
        settle_s: 0.0,
        ridge_ready_samples: 10,
        ridge_solve_s: 0.1,
        ridge_range_margin: 1.0,
        ..legacy_defaults()
    }
}

fn estimator(method: Method, params: Params) -> Estimator {
    let mut e = Estimator::new(params).unwrap();
    e.set_method(method);
    e.set_gate(Gate::Turn);
    e.set_calibrated(true, 0);
    e
}

fn sample(dev: u32, at_us: u64, position: Vec3) -> TrackerSample {
    TrackerSample {
        dev,
        at_us,
        status: 2,
        position,
        rotation: Quat::IDENTITY,
        velocity: Vec3::ZERO,
        state: 0,
    }
}

fn reference(id: ReferenceId, at_us: u64, position: Vec3) -> Reference {
    Reference {
        id,
        at_us,
        position,
        rotation: Quat::IDENTITY,
        valid: true,
        worn: Some(true),
    }
}

fn refs(at_us: u64, q: Vec3) -> [Reference; 3] {
    [
        reference(ReferenceId::Hmd, at_us, Vec3::new(0.0, 1.6, 0.0)),
        reference(ReferenceId::Left, at_us, Vec3::new(-0.4, 1.3, -0.2)),
        reference(ReferenceId::Tracker(Q), at_us, q),
    ]
}

fn tick(e: &mut Estimator, at_us: u64, q: Vec3) {
    let references = refs(at_us, q);
    e.step(sample(Q, at_us, q), &references[..2]);
    for dev in TARGETS {
        let out = e.step(
            sample(dev, at_us, Vec3::new(dev as f64 * 0.1, 0.8, 0.1)),
            &references,
        );
        assert_eq!(out.phase, Phase::Tracking);
    }
}

fn trained() -> Estimator {
    trained_with_learning_guard(1.0)
}

fn trained_with_learning_guard(learn_guard: f64) -> Estimator {
    let mut e = estimator(
        Method::Ridge,
        Params {
            learn_guard,
            ..params()
        },
    );
    for i in 0..40 {
        tick(&mut e, i * STEP, Vec3::new(0.0, 1.0, 0.0));
    }
    for dev in TARGETS {
        let status = e.ridge_status(dev).unwrap();
        assert_eq!(status.slots, [ReferenceId::Left, ReferenceId::Tracker(Q)]);
        assert!(status.subsets[3].ready);
    }
    e
}

fn q_bit(status: &RidgeStatus) -> u8 {
    1 << status
        .slots
        .iter()
        .position(|id| *id == ReferenceId::Tracker(Q))
        .unwrap()
}

fn assert_q_not_learned(before: &RidgeStatus, after: &RidgeStatus) {
    let bit = q_bit(before);
    for (old, new) in before.subsets.iter().zip(&after.subsets) {
        if old.mask & bit != 0 {
            assert_eq!(new.samples, old.samples, "subset {}", old.mask);
        }
    }
    assert!(after.subsets[0].samples > before.subsets[0].samples);
}

#[test]
fn jump_excludes_q_from_every_tracker_for_exactly_five_seconds() {
    let mut e = trained();
    let before = TARGETS.map(|dev| e.ridge_status(dev).unwrap());
    for i in 40..90 {
        tick(&mut e, i * STEP, Vec3::new(0.25, 1.0, 0.0));
        for (index, dev) in TARGETS.into_iter().enumerate() {
            assert_q_not_learned(&before[index], &e.ridge_status(dev).unwrap());
        }
    }
    assert_eq!(e.statistics().guarded_references, 1);

    // The same guard is applied to prediction, not only to training. Even a
    // different Q pose cannot affect the ridge output while Q is excluded.
    let mut a = e.clone();
    let mut b = e.clone();
    for i in 0..2 {
        let at_us = 8_910_000 + i * 10_000;
        let mut lost = sample(1, at_us, Vec3::new(0.1, 0.8, 0.1));
        lost.status = 4;
        lost.state = 1;
        lost.rotation = Quat::yaw(i as f64 * 0.2);
        let first = a.step(lost, &refs(at_us, Vec3::new(0.25, 1.0, 0.0)));
        let second = b.step(lost, &refs(at_us, Vec3::new(-0.75, 1.0, 0.0)));
        assert_eq!(first, second);
        if i == 1 {
            assert_eq!(first.phase, Phase::Estimating);
            assert!(first.events.iter().any(|event| {
                event.kind == EventKind::Resume && event.reference == Some(ReferenceId::Ridge)
            }));
        }
    }

    tick(&mut e, 9_000_000, Vec3::new(0.25, 1.0, 0.0));
    for (index, dev) in TARGETS.into_iter().enumerate() {
        let after = e.ridge_status(dev).unwrap();
        assert_eq!(
            after.subsets[3].samples,
            before[index].subsets[3].samples + 1
        );
    }
}

#[test]
fn guard_distinguishes_jump_and_distance_boundaries_and_extends_exclusion() {
    let mut short = trained();
    let before = short.ridge_status(1).unwrap();
    tick(&mut short, 4_000_000, Vec3::new(0.19, 1.0, 0.0));
    assert_eq!(short.statistics().guarded_references, 0);
    assert_eq!(
        short.ridge_status(1).unwrap().subsets[3].samples,
        before.subsets[3].samples + 1
    );

    // Start with no previous 10 Hz pose, so these checks isolate distance.
    for (distance, guarded) in [(2.4, false), (2.6, true)] {
        let mut distance_test = estimator(Method::Ridge, params());
        let q = Vec3::new(distance, 1.6, 0.0);
        tick(&mut distance_test, 0, q);
        assert_eq!(distance_test.statistics().guarded_references > 0, guarded);
        let status = distance_test.ridge_status(1).unwrap();
        assert_eq!(status.slots.contains(&ReferenceId::Tracker(Q)), !guarded);
    }

    let mut repeated = trained();
    let before = repeated.ridge_status(1).unwrap();
    for i in 40..90 {
        let x = if i >= 60 { 0.5 } else { 0.25 };
        tick(&mut repeated, i * STEP, Vec3::new(x, 1.0, 0.0));
    }
    assert_eq!(repeated.statistics().guarded_references, 2);
    // The second jump was at 6 s, extending the deadline from 9 s to 11 s.
    for i in 90..110 {
        tick(&mut repeated, i * STEP, Vec3::new(0.5, 1.0, 0.0));
        assert_q_not_learned(&before, &repeated.ridge_status(1).unwrap());
    }
    tick(&mut repeated, 11_000_000, Vec3::new(0.5, 1.0, 0.0));
    assert_eq!(
        repeated.ridge_status(1).unwrap().subsets[3].samples,
        before.subsets[3].samples + 1
    );
}

#[test]
fn nonreferenceable_q_does_not_poison_the_guard() {
    for (status, state) in [(4, 1), (2, 1)] {
        let mut e = trained();
        let mut q = sample(Q, 4_000_000, Vec3::new(0.5, 1.0, 0.0));
        q.status = status;
        q.state = state;
        e.step(q, &refs(q.at_us, q.position)[..2]);
        assert_eq!(e.statistics().guarded_references, 0);
    }
}

#[test]
fn ridge_guard_parameters_cannot_change_the_joint_path_when_learning_guard_is_disabled() {
    let mut strict_params = params();
    strict_params.learn_guard = 0.0;
    strict_params.ready_samples = 10;
    strict_params.ready_pairs = 1;
    strict_params.horizon_s = [0.1, 0.2];
    strict_params.use_max_m = 1.0;
    strict_params.ref_guard_hmd_m = 0.0;
    strict_params.ref_guard_jump_m = 0.0;
    let mut relaxed_params = strict_params.clone();
    relaxed_params.ref_guard_hmd_m = 1000.0;
    relaxed_params.ref_guard_jump_m = 1000.0;
    let mut a = estimator(Method::Joint, strict_params);
    let mut b = estimator(Method::Joint, relaxed_params);
    let mut estimated = false;
    for i in 0..160 {
        let at_us = i * STEP;
        let q = Vec3::new(if i % 2 == 0 { 0.0 } else { 0.25 }, 1.0, 0.0);
        let references = refs(at_us, q);
        for dev in [Q, 1, 2] {
            let mut value = sample(dev, at_us, q);
            if dev != Q && i >= 100 {
                value.status = 4;
                value.state = 1;
                value.rotation = Quat::yaw((i - 100) as f64 * 0.02);
            }
            let strict = a.step(value, &references);
            let relaxed = b.step(value, &references);
            estimated |= strict.phase == Phase::Estimating;
            assert_eq!(strict, relaxed);
        }
    }
    assert!(
        estimated,
        "invariance must also cover actual joint estimation"
    );
    // Passive detector counters now expose the threshold differences even
    // while exclusion is disabled. Every legacy statistic remains unchanged.
    let mut strict_statistics = a.statistics().clone();
    let mut relaxed_statistics = b.statistics().clone();
    assert!(strict_statistics.learning_guard.hmd > 0);
    assert_eq!(relaxed_statistics.learning_guard.hmd, 0);
    strict_statistics.learning_guard = Default::default();
    relaxed_statistics.learning_guard = Default::default();
    assert_eq!(strict_statistics, relaxed_statistics);
}

fn assert_slot_reset(before: &RidgeStatus, after: &RidgeStatus) {
    assert_eq!(after.slots, before.slots);
    let bit = q_bit(before);
    for (old, new) in before.subsets.iter().zip(&after.subsets) {
        if old.mask & bit != 0 {
            assert_eq!(new.samples, 0);
            assert!(new.coefficients.is_empty());
            assert_eq!(new.pairs, [0, 0]);
            assert!(!new.ready);
        } else {
            assert_eq!(new, old);
        }
    }
}

#[test]
fn disconnect_preserves_learning_but_reassignment_resets_only_dependent_subsets() {
    let mut e = trained();
    let before = TARGETS.map(|dev| e.ridge_status(dev).unwrap());
    e.disconnect_reference(ReferenceId::Tracker(Q), 4_000_000);
    for (index, dev) in TARGETS.into_iter().enumerate() {
        assert_eq!(e.ridge_status(dev).unwrap(), before[index]);
    }
    // Forgetting a device after a kind/role change preserves its stable slot,
    // but none of the coefficients using its old placement survive.
    e.forget_reference(ReferenceId::Tracker(Q), 4_100_000);
    for (index, dev) in TARGETS.into_iter().enumerate() {
        assert_slot_reset(&before[index], &e.ridge_status(dev).unwrap());
    }
    tick(&mut e, 4_200_000, Vec3::new(0.0, 1.0, 0.0));
    for dev in TARGETS {
        let status = e.ridge_status(dev).unwrap();
        assert_eq!(status.slots, before[0].slots);
        assert_eq!(status.subsets[3].samples, 1);
    }
}

#[test]
fn tracker_disconnect_clears_own_model_and_reconnect_invalidates_dependents() {
    let mut e = trained();
    let before = TARGETS.map(|dev| e.ridge_status(dev).unwrap());
    e.disconnect_tracker(Q, 4_000_000);
    assert!(e.ridge_status(Q).is_none());
    for (index, dev) in TARGETS.into_iter().enumerate() {
        assert_eq!(e.ridge_status(dev).unwrap(), before[index]);
    }
    e.reset_tracker(Q, Reason::Reconnect, 4_100_000);
    assert!(e.ridge_status(Q).is_none());
    for (index, dev) in TARGETS.into_iter().enumerate() {
        assert_slot_reset(&before[index], &e.ridge_status(dev).unwrap());
    }
}

#[test]
fn reconnect_and_state3_clear_own_model_and_only_dependent_reference_subsets() {
    for state3 in [false, true] {
        let mut e = trained();
        let before = TARGETS.map(|dev| e.ridge_status(dev).unwrap());
        assert!(e.ridge_status(Q).is_some());
        if state3 {
            let mut q = sample(Q, 4_000_000, Vec3::new(0.0, 1.0, 0.0));
            q.status = 3;
            q.state = 1;
            e.step(q, &refs(q.at_us, q.position)[..2]);
        } else {
            e.reset_tracker(Q, Reason::Reconnect, 4_000_000);
        }
        let own = e.ridge_status(Q);
        assert!(own.is_none_or(|status| {
            status.slots.is_empty() && status.subsets.iter().all(|subset| subset.samples == 0)
        }));
        for (index, dev) in TARGETS.into_iter().enumerate() {
            assert_slot_reset(&before[index], &e.ridge_status(dev).unwrap());
        }
    }
}

#[test]
fn global_reset_discards_all_models_and_slot_allocations() {
    for reason in [Reason::Calibration, Reason::SpaceChange, Reason::RefLost] {
        let mut e = trained();
        e.reset_all(reason, 4_000_000);
        for dev in [Q, 1, 2] {
            assert!(e.ridge_status(dev).is_none());
        }
        tick(&mut e, 4_100_000, Vec3::new(0.0, 1.0, 0.0));
        for dev in TARGETS {
            let status = e.ridge_status(dev).unwrap();
            assert_eq!(status.subsets[3].samples, 1);
        }
    }
    let mut e = trained();
    e.set_calibrated(false, 4_000_000);
    assert!(e.ridge_status(1).is_none());
    e.set_calibrated(true, 4_100_000);
    assert!(e.ridge_status(1).is_none());
}

#[test]
fn invalid_and_backwards_samples_do_not_train_or_panic() {
    let mut e = trained();
    let before = e.ridge_status(1).unwrap();
    let mut nonfinite = sample(1, 4_000_000, Vec3::new(f64::NAN, 0.8, 0.1));
    e.step(nonfinite, &refs(nonfinite.at_us, Vec3::new(0.0, 1.0, 0.0)));
    nonfinite.position = Vec3::new(0.1, 0.8, 0.1);
    nonfinite.at_us = 3_800_000;
    e.step(nonfinite, &refs(nonfinite.at_us, Vec3::new(0.0, 1.0, 0.0)));
    assert_eq!(e.ridge_status(1).unwrap(), before);
    assert_eq!(e.statistics().nonfinite, 1);
    assert_eq!(e.statistics().backwards, 1);

    let mut values = refs(4_100_000, Vec3::new(0.0, 1.0, 0.0)).to_vec();
    values.push(reference(ReferenceId::Ridge, 4_100_000, Vec3::ZERO));
    values.push(reference(ReferenceId::Vr(u32::MAX), 4_100_000, Vec3::ZERO));
    let output = e.step(sample(1, 4_100_000, Vec3::new(0.1, 0.8, 0.1)), &values);
    assert_eq!(output.phase, Phase::Tracking);
    assert!(
        !e.ridge_status(1)
            .unwrap()
            .slots
            .contains(&ReferenceId::Ridge)
    );
}

#[test]
fn ten_seconds_of_continuous_ridge_outliers_discards_the_model() {
    let mut e = trained_with_learning_guard(0.0);
    let before = e.ridge_status(1).unwrap();
    let mut observed_outliers = false;
    for i in 40..=140 {
        let at_us = i * STEP;
        e.step(
            sample(1, at_us, Vec3::new(1.1, 0.8, 0.1)),
            &refs(at_us, Vec3::new(0.0, 1.0, 0.0)),
        );
        let status = e.ridge_status(1).unwrap();
        observed_outliers |= status.outliers > 0;
        if i < 140 {
            assert_eq!(status.subsets[3].samples, before.subsets[3].samples);
        }
    }
    assert!(observed_outliers);
    let after = e.ridge_status(1).unwrap();
    assert!(after.slots.is_empty());
    assert!(after.subsets.iter().all(|subset| subset.samples == 0));
}

#[test]
fn unused_ridge_outlier_reset_preserves_every_joint_output_and_event_bit() {
    let bits = |value: Vec3| [value.x.to_bits(), value.y.to_bits(), value.z.to_bits()];
    for gate in [Gate::Score, Gate::Turn] {
        let legacy = Params {
            learn_guard: 0.0,
            ..legacy_defaults()
        };
        let mut joint = estimator(Method::Joint, legacy.clone());
        joint.set_gate(gate);
        let mut ridge = estimator(Method::Ridge, legacy);
        ridge.set_gate(gate);
        let input = |tick: u64, x: f64| {
            let at_us = tick * STEP;
            (
                sample(1, at_us, Vec3::new(x, 0.8, 0.0)),
                reference(ReferenceId::Hmd, at_us, Vec3::new(0.0, 1.6, 0.0)),
            )
        };
        let mut compare = |sample: TrackerSample, reference: Reference| {
            let expected = joint.step(sample, &[reference]);
            let actual = ridge.step(sample, &[reference]);
            assert_eq!(bits(actual.position), bits(expected.position));
            assert_eq!(bits(actual.velocity), bits(expected.velocity));
            assert_eq!(actual.state, expected.state);
            assert_eq!(actual.phase, expected.phase);
            assert_eq!(actual.events, expected.events);
            assert_eq!(actual.clamped, expected.clamped);
            actual
        };
        // All samples are tracked: no ridge prediction can ever be selected.
        // The default 600-sample preparation and 30-second scoring horizon
        // nevertheless produce a real ready model before the outlier begins.
        for tick in 0..650 {
            let (sample, reference) = input(tick, 0.0);
            assert_eq!(compare(sample, reference).phase, Phase::Tracking);
        }
        let prepared = ridge.ridge_status(1).unwrap();
        assert!(prepared.subsets[0].ready);
        assert!(!prepared.subsets[0].coefficients.is_empty());
        assert!(joint.pair_status(1, ReferenceId::Hmd).unwrap().ready);

        let mut observed_outliers = false;
        let mut joint_reset = false;
        for tick in 650..751 {
            let (sample, reference) = input(tick, 1.0);
            let expected = joint.step(sample, &[reference]);
            let actual = ridge.step(sample, &[reference]);
            assert_eq!(bits(actual.position), bits(expected.position));
            assert_eq!(bits(actual.velocity), bits(expected.velocity));
            assert_eq!(actual.state, expected.state);
            assert_eq!(actual.phase, Phase::Tracking);
            assert_eq!(actual.phase, expected.phase);
            assert_eq!(actual.events, expected.events);
            assert_eq!(actual.clamped, expected.clamped);
            let status = ridge.ridge_status(1).unwrap();
            observed_outliers |= status.outliers > 0;
            joint_reset |= expected.events.iter().any(|event| {
                event.kind == EventKind::Reset
                    && event.reference == Some(ReferenceId::Hmd)
                    && event.reason == Some(Reason::Outlier)
            });
            if tick < 750 {
                assert_eq!(status.subsets[0].samples, prepared.subsets[0].samples);
            }
        }
        assert!(observed_outliers);
        assert!(joint_reset);
        let reset = ridge.ridge_status(1).unwrap();
        assert!(reset.subsets.iter().all(|subset| {
            subset.samples == 0 && subset.coefficients.is_empty() && !subset.ready
        }));
    }
}
