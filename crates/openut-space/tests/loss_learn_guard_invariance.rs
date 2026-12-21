use openut_space::estimate::{
    EstimateOutput, Estimator, Gate, Method, PairStatus, Params, Reference, ReferenceId,
    RidgeStatus, TrackerSample,
};
use openut_space::{Quat, Vec3};

#[path = "common/loss_ridge_body.rs"]
mod leg;

fn configured(method: Method, guard: bool) -> Estimator {
    // Preserve the fixed LE-16 model while comparing only its learning guard.
    let mut params = Params {
        ridge_refs: 1.0,
        ridge_hip: 0.0,
        ridge_mu: 0.001,
        turn_ood: 0.0,
        ..Params::default()
    };
    params
        .set("learn_guard", if guard { "1" } else { "0" })
        .unwrap();
    let mut estimator = Estimator::new(params).unwrap();
    estimator.set_method(method);
    estimator.set_gate(Gate::Score);
    estimator.set_calibrated(true, 0);
    estimator.observe_floor(0.0);
    estimator
}

fn vector_bits(value: Vec3) -> [u64; 3] {
    [value.x.to_bits(), value.y.to_bits(), value.z.to_bits()]
}

fn assert_output_bits(a: &EstimateOutput, b: &EstimateOutput) {
    assert_eq!(vector_bits(a.position), vector_bits(b.position));
    assert_eq!(vector_bits(a.velocity), vector_bits(b.velocity));
    assert_eq!(
        [a.rotation.w, a.rotation.x, a.rotation.y, a.rotation.z].map(f64::to_bits),
        [b.rotation.w, b.rotation.x, b.rotation.y, b.rotation.z].map(f64::to_bits)
    );
    assert_eq!(a.state, b.state);
    assert_eq!(a.phase, b.phase);
    assert_eq!(a.events, b.events);
    assert_eq!(a.clamped, b.clamped);
}

fn optional_float(bits: &mut Vec<u64>, value: Option<f64>) {
    bits.push(u64::from(value.is_some()));
    if let Some(value) = value {
        bits.push(value.to_bits());
    }
}

fn pair_bits(pair: PairStatus) -> (ReferenceId, Vec<u64>) {
    let mut bits = vec![
        pair.samples,
        pair.pairs[0],
        pair.pairs[1],
        pair.outliers,
        u64::from(pair.ready),
        pair.sigma_m.to_bits(),
    ];
    bits.extend(pair.theta.map(f64::to_bits));
    optional_float(&mut bits, pair.score_m);
    optional_float(&mut bits, pair.hold_score_m);
    for error in pair.errors {
        bits.push(u64::from(error.is_some()));
        if let Some(error) = error {
            bits.extend([error.start_us, error.at_us]);
            bits.extend(vector_bits(error.model));
            bits.extend(vector_bits(error.hold));
            bits.extend(error.theta.map(f64::to_bits));
            bits.extend(vector_bits(error.offset.initial));
            bits.push(u64::from(error.offset.fixing));
        }
    }
    (pair.reference, bits)
}

fn ridge_bits(ridge: RidgeStatus) -> (Vec<ReferenceId>, Vec<u64>) {
    let mut bits = vec![
        ridge.ignored_references,
        ridge.outliers,
        ridge.solves,
        ridge.last_solves,
        ridge.subsets.len() as u64,
    ];
    for subset in ridge.subsets {
        bits.extend([
            u64::from(subset.mask),
            subset.samples,
            subset.pairs[0],
            subset.pairs[1],
            u64::from(subset.ready),
            subset.sigma_m.to_bits(),
            subset.coefficients.len() as u64,
        ]);
        for coefficient in subset.coefficients {
            bits.extend(coefficient.map(f64::to_bits));
        }
        optional_float(&mut bits, subset.score_m);
        optional_float(&mut bits, subset.hold_score_m);
        for error in subset.errors {
            bits.push(u64::from(error.is_some()));
            if let Some(error) = error {
                bits.extend([error.start_us, error.at_us]);
                bits.extend(vector_bits(error.model));
                bits.extend(vector_bits(error.hold));
                bits.extend(vector_bits(error.offset.initial));
                bits.push(u64::from(error.offset.fixing));
            }
        }
    }
    (ridge.slots, bits)
}

fn assert_public_state_bits(a: &Estimator, b: &Estimator) {
    let references = [
        ReferenceId::Hmd,
        ReferenceId::Left,
        ReferenceId::Right,
        ReferenceId::Tracker(leg::WAIST),
        ReferenceId::Tracker(leg::LEFT_ANKLE),
        ReferenceId::Tracker(leg::RIGHT_ANKLE),
    ];
    for dev in [leg::WAIST, leg::LEFT_ANKLE, leg::RIGHT_ANKLE] {
        for reference in references {
            assert_eq!(
                a.pair_status(dev, reference).map(pair_bits),
                b.pair_status(dev, reference).map(pair_bits)
            );
        }
        assert_eq!(
            a.ridge_status(dev).map(ridge_bits),
            b.ridge_status(dev).map(ridge_bits)
        );
        assert_eq!(a.learning_guard_statistics(dev), Default::default());
        assert_eq!(b.learning_guard_statistics(dev), Default::default());
    }
    assert_eq!(a.statistics().learning_guard, Default::default());
    assert_eq!(b.statistics().learning_guard, Default::default());
}

#[test]
fn ten_minute_body_a_without_detection_preserves_output_and_public_model_bits() {
    for (method, name) in [(Method::Joint, "joint"), (Method::Ridge, "ridge")] {
        let mut enabled = configured(method, true);
        let mut disabled = configured(method, false);
        for tick in 0..6000 {
            let frame = leg::body(20_000_000 + tick * 100_000);
            for sample in frame.samples {
                let references = frame.references_for(sample.dev, &[]);
                let on = enabled.step(sample, &references);
                let off = disabled.step(sample, &references);
                assert_output_bits(&on, &off);
            }
            assert_public_state_bits(&enabled, &disabled);
        }
        assert_public_state_bits(&enabled, &disabled);

        // This ten-minute input remains tracked throughout, so no loss gate
        // is consulted. Reuse its exact trained history to check that changing
        // the gate also preserves the next tracked output and all public state.
        // The core tests exercise both gates across actual loss transitions.
        let mut enabled_turn = enabled.clone();
        let mut disabled_turn = disabled.clone();
        enabled_turn.set_gate(Gate::Turn);
        disabled_turn.set_gate(Gate::Turn);
        let frame = leg::body(620_000_000);
        for sample in frame.samples {
            let references = frame.references_for(sample.dev, &[]);
            let on_score = enabled.step(sample, &references);
            let off_score = disabled.step(sample, &references);
            let on_turn = enabled_turn.step(sample, &references);
            let off_turn = disabled_turn.step(sample, &references);
            assert_output_bits(&on_score, &off_score);
            assert_output_bits(&on_score, &on_turn);
            assert_output_bits(&on_score, &off_turn);
        }
        assert_public_state_bits(&enabled, &enabled_turn);
        assert_public_state_bits(&disabled, &disabled_turn);
        assert_public_state_bits(&enabled_turn, &disabled_turn);
        println!(
            "LE16 invariant body=A method={name} training_s=600 sample_hz=10 guards=0/1 detections=0 output_bits=equal public_model_bits=equal tracked_gate_clone=equal"
        );
    }
}
