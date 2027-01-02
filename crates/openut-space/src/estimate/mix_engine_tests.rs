use super::*;

fn input(at_us: u64, status: i8) -> (TrackerSample, Reference) {
    let t = seconds(at_us);
    let hmd = Reference {
        id: ReferenceId::Hmd,
        at_us,
        position: Vec3::new(
            0.1 * (t * 0.2).sin(),
            1.6 + 0.05 * (t * 0.13).sin(),
            0.1 * (t * 0.17).cos(),
        ),
        rotation: Quat::IDENTITY,
        valid: true,
        worn: Some(true),
    };
    let rotation = Quat::yaw(0.4 * (t * 0.3).sin());
    (
        TrackerSample {
            dev: 1,
            at_us,
            status,
            position: hmd.position + rotation.rotate(Vec3::new(0.15, -0.8, 0.2)),
            rotation,
            velocity: Vec3::ZERO,
            state: u8::from(status != 2),
        },
        hmd,
    )
}
fn params(mode: f64) -> Params {
    Params {
        ood_mix: mode,
        settle_s: 0.0,
        ridge_ready_samples: 20,
        ready_samples: 20,
        ready_pairs: 1,
        horizon_s: [0.2, 0.4],
        use_max_m: 10.0,
        ..Params::default()
    }
}
fn trained(mode: f64, gate: Gate, seconds: u64) -> Estimator {
    let mut p = params(mode);
    p.turn_torso_deg = 0.0;
    p.turn_foot_deg = 0.0;
    p.turn_undecided_deg = 0.0;
    let mut e = Estimator::new(p).unwrap();
    e.set_method(Method::Ridge);
    e.set_gate(gate);
    e.set_calibrated(true, 0);
    for tenth in 0..seconds * 10 {
        let (s, h) = input(tenth * 100_000, 2);
        e.step(s, &[h]);
    }
    e
}
fn assert_output_bits(a: &EstimateOutput, b: &EstimateOutput) {
    for (a, b) in [a.position, a.velocity]
        .into_iter()
        .zip([b.position, b.velocity])
    {
        assert_eq!(
            [a.x.to_bits(), a.y.to_bits(), a.z.to_bits()],
            [b.x.to_bits(), b.y.to_bits(), b.z.to_bits()]
        );
    }
    assert_eq!(a.rotation, b.rotation);
    assert_eq!(a.state, b.state);
    assert_eq!(a.phase, b.phase);
    assert_eq!(a.events, b.events);
    assert_eq!(a.clamped, b.clamped);
}
#[test]
fn insufficient_kappa_pairs_and_missing_hmd_preserve_the_legacy_outputs() {
    for mode in [1.0, 2.0] {
        let mut old = trained(0.0, Gate::Turn, 10);
        let mut new = trained(mode, Gate::Turn, 10);
        assert!(!new.trackers[&1].mix.ready());
        for tick in 100..130 {
            let (s, h) = input(tick * 100_000, 4);
            let refs = if tick < 120 { vec![h] } else { vec![] };
            assert_output_bits(&old.step(s, &refs), &new.step(s, &refs));
            assert!(new.mix_diagnostics(1).is_none());
        }
    }
}
#[test]
fn score_gate_ignores_all_new_parameters_including_runaway() {
    for (mode, joint) in [(1.0, 0.0), (2.0, 0.0), (2.0, 1.0)] {
        let mut old = trained(0.0, Gate::Score, 110);
        let mut new = trained(mode, Gate::Score, 110);
        new.params.mix_joint = joint;
        new.params.mix_gain = 100.0;
        new.params.mix_range = 0.001;
        new.params.mix_offset_tau_s = 0.0;
        old.set_runaway(true);
        new.set_runaway(true);
        for tick in 1100..1140 {
            let (mut s, h) = input(tick * 100_000, if tick < 1120 { 4 } else { 2 });
            if tick >= 1120 {
                s.position.x += 5.0;
            }
            assert_output_bits(&old.step(s, &[h]), &new.step(s, &[h]));
            assert!(new.mix_diagnostics(1).is_none());
        }
        assert_eq!(
            format!("{:?}", old.prior_snapshot()),
            format!("{:?}", new.prior_snapshot())
        );
    }
}
#[test]
fn ready_mixtures_reconnect_once_then_cross_the_range_without_model_swaps() {
    for mode in [1.0, 2.0] {
        let mut e = trained(mode, Gate::Turn, 110);
        assert!(e.trackers[&1].mix.ready());
        let previous = e.trackers[&1].last_position.unwrap();
        let mut counter = super::super::ModelSwapCounter::default();
        let mut saw_outside = false;
        let mut first = true;
        let mut last = previous;
        for tick in 1100..1140 {
            let (mut s, h) = input(tick * 100_000, 4);
            s.rotation = Quat::yaw(if tick % 2 == 0 { 2.0 } else { 0.0 });
            let output = e.step(s, &[h]);
            if first {
                assert_eq!(output.position, previous);
                first = false;
            }
            assert_eq!(output.phase, Phase::Estimating);
            assert!((output.position - last).norm() <= e.params.max_speed_m_s * 0.1 + 1e-9);
            last = output.position;
            assert!(e.mix_diagnostics(1).is_some());
            for event in &output.events {
                counter.observe(event);
            }
            assert!(output.events.iter().all(|v| v.reason != Some(Reason::Ood)));
            if tick > 1100 {
                assert!(
                    output
                        .events
                        .iter()
                        .all(|v| v.kind != EventKind::Switch && v.kind != EventKind::Hold)
                );
            }
            let t = &e.trackers[&1];
            let model = &t.ridge_active.as_ref().unwrap().model;
            let refs = BTreeMap::from([(h.id, h)]);
            let frame = t
                .ridge
                .clone()
                .unwrap()
                .frame(&s, &refs, &e.params)
                .unwrap();
            saw_outside |= !model.in_range(&frame, &e.params);
        }
        assert!(saw_outside);
        assert_eq!(counter.loss(1).model_swaps, 0);
    }
}
#[test]
fn mixed_prediction_is_bounded_after_the_single_composite_offset() {
    let mut e = trained(2.0, Gate::Turn, 110);
    let (s, h) = input(110_000_000, 4);
    e.step(s, &[h]);
    let previous = e.trackers[&1].last_position.unwrap();
    let (mut s, mut h) = input(110_100_000, 4);
    h.position = Vec3::new(20.0, -10.0, 20.0);
    s.rotation = Quat::yaw(2.0);
    let before = e.trackers[&1].clone();
    let frame = before
        .ridge
        .clone()
        .unwrap()
        .frame(&s, &BTreeMap::from([(h.id, h)]), &e.params)
        .unwrap();
    let active = before.ridge_active.as_ref().unwrap();
    let p = before
        .mix
        .predict(
            before.mix.active.as_ref().unwrap(),
            &active.model,
            &frame,
            &s,
            &BTreeMap::from([(h.id, h)]),
            &e.params,
        )
        .unwrap();
    let mut offset_params = e.params.clone();
    offset_params.offset_tau_s = e.params.mix_offset_tau_s;
    let raw = p.position + active.offset.value(0.1, &offset_params);
    let expected = bounded(
        raw,
        Some(h.position),
        e.floor_for(1),
        Some(previous),
        0.1,
        &e.params,
    );
    let output = e.prepare(s, &[h]);
    assert_eq!(output.position, expected.0);
    assert_eq!(output.clamped, expected.1);
}
#[test]
fn unchanged_turn_threshold_holds_before_the_first_mixed_pose() {
    let mut e = trained(2.0, Gate::Turn, 110);
    e.params.turn_undecided_deg = 10.0;
    let (s, h) = input(110_000_000, 4);
    let out = e.step(s, &[h]);
    assert_eq!(out.phase, Phase::Holding);
    assert!(e.mix_diagnostics(1).is_none());
    let (mut s, h) = input(110_100_000, 4);
    s.rotation = Quat::yaw(2.0);
    assert_eq!(e.step(s, &[h]).phase, Phase::Estimating);
    assert!(e.mix_diagnostics(1).is_some());
}

#[test]
fn runaway_return_reanchors_all_hold_inputs_and_missing_history_excludes_hold() {
    for has_history in [true, false] {
        let mut e = trained(2.0, Gate::Turn, 110);
        e.set_runaway(true);
        for tick in 1100..1102 {
            let (s, h) = input(tick * 100_000, 4);
            e.step(s, &[h]);
        }
        if !has_history {
            e.trackers.get_mut(&1).unwrap().mix.sent.clear();
        }
        let (mut s, h) = input(110_200_000, 2);
        s.position.x += 5.0;
        let expected = e.trackers[&1]
            .mix
            .sent
            .iter()
            .find(|(at, _)| s.at_us.saturating_sub(*at) <= 4_000_000)
            .and_then(|(_, a)| *a);
        e.prepare(s, &[h]);
        let t = &e.trackers[&1];
        assert!(t.stop.is_some());
        let anchor = t.mix.active.as_ref().unwrap().anchor;
        assert_eq!(
            anchor.map(|a| (a.at_us, a.position, a.rotation, a.hmd)),
            expected.map(|a| (a.at_us, a.position, a.rotation, a.hmd))
        );
        if !has_history {
            assert_eq!(e.mix_diagnostics(1).unwrap().hold_weight, 0.0);
        }
    }
}

#[test]
fn optional_joint_is_used_only_when_enabled_and_usable() {
    let mut e = trained(2.0, Gate::Turn, 110);
    e.params.mix_joint = 1.0;
    let (s, h) = input(110_000_000, 4);
    e.prepare(s, &[h]);
    let t = &e.trackers[&1];
    let active = t.mix.active.as_ref().unwrap();
    assert!(active.joint.is_some());
    let refs = BTreeMap::from([(h.id, h)]);
    let frame = t
        .ridge
        .clone()
        .unwrap()
        .frame(&s, &refs, &e.params)
        .unwrap();
    let model = &t.ridge_active.as_ref().unwrap().model;
    let three = t
        .mix
        .predict(active, model, &frame, &s, &refs, &e.params)
        .unwrap();
    let mut no_joint = active.clone();
    no_joint.joint = None;
    let unavailable = t
        .mix
        .predict(&no_joint, model, &frame, &s, &refs, &e.params)
        .unwrap();
    let mut disabled = e.params.clone();
    disabled.mix_joint = 0.0;
    let two = t
        .mix
        .predict(active, model, &frame, &s, &refs, &disabled)
        .unwrap();
    assert_eq!(unavailable.position, two.position);
    assert_eq!(unavailable.variance.to_bits(), two.variance.to_bits());
    assert!(three.variance <= two.variance);
    assert!(three.diagnostics.hold_weight <= two.diagnostics.hold_weight);

    let mut joint_only = e.params.clone();
    joint_only.mix_hold = 0.0;
    let no_hold = t
        .mix
        .predict(active, model, &frame, &s, &refs, &joint_only)
        .unwrap();
    let (id, joint) = active.joint.as_ref().unwrap();
    let reference = &refs[id];
    let rotation = s.rotation.normalized().unwrap();
    let variance_r = model.prediction_variance(&frame, &e.params).unwrap();
    let leverage_j = joint.leverage(reference, rotation).unwrap();
    let variance_j =
        joint.sigma * joint.sigma * (1.0 + e.params.mix_gain * (leverage_j - 1.0).max(0.0));
    let p_r = model.predict(&frame).unwrap();
    let p_j = model::predict(joint.theta, reference, rotation);
    let expected = if variance_j == 0.0 {
        p_j
    } else {
        let weight_j = variance_r / (variance_r + variance_j);
        p_r * (1.0 - weight_j) + p_j * weight_j
    };
    assert!((no_hold.position - expected).norm() < 1e-9);
    assert_eq!(no_hold.diagnostics.hold_weight.to_bits(), 0.0_f64.to_bits());
    let fallback = t
        .mix
        .predict(&no_joint, model, &frame, &s, &refs, &joint_only)
        .unwrap();
    assert_eq!(fallback.position, unavailable.position);
    assert_eq!(fallback.variance.to_bits(), unavailable.variance.to_bits());
    assert_eq!(fallback.diagnostics, unavailable.diagnostics);
}

#[test]
fn ready_mixture_without_hmd_uses_the_original_fallback() {
    let mut mixed = trained(2.0, Gate::Turn, 110);
    assert!(mixed.trackers[&1].mix.ready());
    let mut unready = mixed.clone();
    unready.params.ridge_ready_samples = u64::MAX;
    let mut old_unready = unready.clone();
    old_unready.params.ood_mix = 0.0;
    for tick in 1100..1103 {
        let (s, h) = input(tick * 100_000, 4);
        assert_output_bits(&unready.step(s, &[h]), &old_unready.step(s, &[h]));
        assert!(unready.mix_diagnostics(1).is_none());
    }
    let mut old = mixed.clone();
    old.params.ood_mix = 0.0;
    let (s, _) = input(110_000_000, 4);
    assert_output_bits(&mixed.step(s, &[]), &old.step(s, &[]));
    assert!(mixed.mix_diagnostics(1).is_none());
}

#[test]
fn removing_and_restoring_a_reference_reconnects_the_composite_once() {
    let mut p = params(2.0);
    p.turn_undecided_deg = 0.0;
    p.ridge_refs = 1.0;
    p.ridge_slots = 1;
    let mut e = Estimator::new(p).unwrap();
    e.set_method(Method::Ridge);
    e.set_gate(Gate::Turn);
    e.set_calibrated(true, 0);
    let refs_for = |h: Reference| {
        [
            h,
            Reference {
                id: ReferenceId::Left,
                position: h.position + Vec3::new(0.2, -0.3, 0.1),
                ..h
            },
        ]
    };
    for tick in 0..1100 {
        let (s, h) = input(tick * 100_000, 2);
        e.step(s, &refs_for(h));
    }
    let mut swaps = super::super::ModelSwapCounter::default();
    for (tick, both) in [(1100, true), (1101, false), (1102, true)] {
        let previous = e.trackers[&1].last_position.unwrap();
        let (s, h) = input(tick * 100_000, 4);
        let refs = if both { refs_for(h).to_vec() } else { vec![h] };
        let out = e.step(s, &refs);
        assert!(e.mix_diagnostics(1).is_some());
        assert_eq!(out.position, previous);
        assert_eq!(
            out.events
                .iter()
                .filter(|v| v.kind == EventKind::Switch)
                .count(),
            usize::from(tick != 1100)
        );
        for event in &out.events {
            swaps.observe(event);
        }
        assert_eq!(
            e.trackers[&1].ridge_active.as_ref().unwrap().model.mask & 1 != 0,
            both
        );
    }
    assert_eq!(swaps.loss(1).model_swaps, 0);
}

#[test]
fn ready_mixtures_ignore_both_legacy_turn_selector_options() {
    for mode in [1.0, 2.0] {
        let base = trained(mode, Gate::Turn, 110);
        for ood in [0.0, 1.0, 2.0] {
            for select in [0.0, 1.0] {
                let mut expected = base.clone();
                let mut actual = base.clone();
                actual.params.turn_ood = ood;
                actual.params.turn_select = select;
                for tick in 1100..1110 {
                    let (mut s, h) = input(tick * 100_000, 4);
                    s.rotation = Quat::yaw(2.0);
                    assert_output_bits(&expected.step(s, &[h]), &actual.step(s, &[h]));
                    assert!(actual.mix_diagnostics(1).is_some());
                }
            }
        }
    }
}
