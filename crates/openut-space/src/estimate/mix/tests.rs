use super::*;

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} != {b}");
}
fn sample(at_us: u64) -> TrackerSample {
    let t = at_us as f64 / 1e6;
    TrackerSample {
        dev: 1,
        at_us,
        status: 2,
        position: Vec3::new(t.sin(), 0.2, t.cos()),
        rotation: Quat::yaw(t * 0.1),
        velocity: Vec3::ZERO,
        state: 0,
    }
}
#[test]
fn nnls_resolves_the_free_coefficient_instead_of_clipping() {
    // Unconstrained (-1, 2), while the nonnegative optimum is (0, 1.5).
    assert_eq!(nnls([2.0, 1.0, 2.0], [0.0, 3.0]), [0.0, 1.5]);
    assert_eq!(nnls([2.0, 1.0, 2.0], [3.0, 0.0]), [1.5, 0.0]);
    assert_eq!(nnls([0.0; 3], [0.0; 2]), [0.0; 2]);
    let x = nnls([3.0, 1.0, 4.0], [7.0, 6.0]);
    close(x[0], 2.0);
    close(x[1], 1.0);
}
#[test]
fn inverse_variance_matches_manual_two_and_three_predictor_values() {
    let r = Vec3::new(1.0, 2.0, 3.0);
    let l = Vec3::new(5.0, 6.0, 7.0);
    let j = Vec3::new(9.0, 10.0, 11.0);
    let two = precision(r, 2.0, Some((l, 4.0)), None, 3.0).unwrap();
    close(two.position.x, 7.0 / 3.0);
    close(two.variance, 4.0 / 3.0);
    close(two.diagnostics.hold_weight, 1.0 / 3.0);
    let three = precision(r, 2.0, Some((l, 4.0)), Some((j, 8.0)), 3.0).unwrap();
    close(three.position.x, 23.0 / 7.0);
    close(three.variance, 8.0 / 7.0);
    close(three.diagnostics.hold_weight, 2.0 / 7.0);
    assert!(precision(r, f64::NAN, None, None, 3.0).is_none());
}
#[test]
fn zero_joint_variance_is_the_positive_variance_limit() {
    let r = Vec3::ZERO;
    let j = Vec3::new(0.5, 1.0, 2.0);
    let exact = precision(r, 0.0001, Some((r, 0.0001)), Some((j, 0.0)), 1.0).unwrap();
    assert_eq!(exact.position, j);
    assert_eq!(exact.variance, 0.0);
    assert_eq!(exact.diagnostics.hold_weight, 0.0);
    let near = precision(r, 0.0001, Some((r, 0.0001)), Some((j, 1e-20)), 1.0).unwrap();
    assert!((near.position - exact.position).norm() < 1e-9);
}
#[test]
fn pair_ring_counts_both_horizons_and_keeps_the_thirty_second_endpoint() {
    let mut state = State::default();
    let params = Params::default();
    for half in 0..=60 {
        state.learn(&sample(half * 500_000), Vec3::new(0.0, 1.6, 0.0), &params);
    }
    assert_eq!(state.pairs, 55 + 1); // t=3..30 plus exactly the first 30s pair.
    assert_eq!(state.samples.len(), 60);
    assert!(!state.ready());
    for half in 61..=183 {
        state.learn(&sample(half * 500_000), Vec3::new(0.0, 1.6, 0.0), &params);
    }
    assert_eq!(state.pairs, 302);
    assert!(state.ready());
    let before = state.pairs;
    state.learn(&sample(91_500_001), Vec3::new(0.0, 1.6, 0.0), &params);
    assert_eq!(state.pairs, before);
}
#[test]
fn runaway_anchor_uses_one_historical_pose_for_position_rotation_and_hmd() {
    let mut state = State::default();
    let params = Params {
        runaway_back_s: 4.0,
        ..Params::default()
    };
    for tenth in 0..100 {
        let s = sample(tenth * 100_000);
        state.remember(
            &s,
            s.position,
            Some(Vec3::new(tenth as f64, 1.6, 0.0)),
            &params,
        );
    }
    state.runaway_anchor(10_000_000, &params);
    let old = state.anchor.unwrap();
    assert_eq!(old.at_us, 6_000_000);
    assert_eq!(old.position, sample(6_000_000).position);
    assert_eq!(
        old.rotation,
        sample(6_000_000).rotation.normalized().unwrap()
    );
    assert_eq!(old.hmd.x, 60.0);
    // Keep the original target even when its HMD is unavailable; never borrow
    // a later timestamp's q/HMD and pretend it belongs to the old position.
    state
        .sent
        .iter_mut()
        .find(|(at, _)| *at == 6_000_000)
        .unwrap()
        .1 = None;
    state.runaway_anchor(10_000_000, &params);
    assert!(state.anchor.is_none());
    state.sent.clear();
    state.runaway_anchor(11_000_000, &params);
    assert!(state.anchor.is_none());
}
#[test]
fn torso_mean_observes_every_learned_sample_not_only_the_kappa_ring() {
    let params = Params {
        ridge_tau_s: 1.0,
        ..Params::default()
    };
    let mut state = State::default();
    let mut s = sample(0);
    s.position = Vec3::new(1.0, 0.0, 0.0);
    s.rotation = Quat::IDENTITY;
    state.learn(&s, Vec3::ZERO, &params);
    s.at_us = 100_000;
    s.position.x = 2.0;
    state.learn(&s, Vec3::ZERO, &params);
    let decay = (-0.1_f64).exp();
    close(
        state.mean.x / state.mean_weight,
        (decay + 2.0) / (decay + 1.0),
    );
    assert_eq!(state.samples.len(), 1);
}

#[test]
fn both_mixing_modes_and_uncertainty_terms_match_the_manual_formula() {
    let lambda = range_weight(0.2, 0.1);
    close(lambda, 2.0 / 3.0);
    close((1.0 - lambda) * 1.0 + lambda * 4.0, 3.0);
    close(
        interpolated_variance(1.0, 4.0, Vec3::ZERO, Vec3::new(3.0, 0.0, 0.0), lambda),
        5.0,
    );
    let anchor = Anchor {
        at_us: 0,
        position: Vec3::new(5.0, 0.0, 0.0),
        rotation: Quat::IDENTITY,
        hmd: Vec3::ZERO,
    };
    let r = ridge_variance(0.02, 4.0, 0.3);
    let l = hold_variance(
        [0.02, 0.3],
        anchor,
        Quat::yaw(std::f64::consts::PI / 3.0),
        Vec3::new(0.1, 0.2, 0.0),
    );
    close(r, 0.00076);
    close(l, 0.0351);
    close(ridge_variance(0.0, 0.5, 100.0), 0.0001);
    let result = precision(
        Vec3::new(1.0, 0.0, 0.0),
        r,
        Some((anchor.position, l)),
        None,
        4.0,
    )
    .unwrap();
    close(
        result.position.x,
        (1.0 / 0.00076 + 5.0 / 0.0351) / (1.0 / 0.00076 + 1.0 / 0.0351),
    );
    close(result.variance, 1.0 / (1.0 / 0.00076 + 1.0 / 0.0351));
}

#[test]
fn rigid_fallback_variance_uses_centered_forgotten_offsets_and_a_floor() {
    let params = Params {
        ood_mix: 1.0,
        ridge_tau_s: 1.0,
        ..Params::default()
    };
    let mut state = State::default();
    let mut s = sample(0);
    s.rotation = Quat::IDENTITY;
    s.position = Vec3::new(0.25, 0.25, 0.25);
    state.learn(&s, Vec3::ZERO, &params);
    s.at_us = 1_000_000;
    s.position.x += 1.0;
    state.learn(&s, Vec3::new(1.0, 0.0, 0.0), &params);
    close(state.rigid_variance(), 0.0001);

    s.at_us = 2_000_000;
    s.position = s.position + Vec3::new(0.1, 0.2, 0.3);
    state.learn(&s, Vec3::new(1.0, 0.0, 0.0), &params);
    let old_weight = (-1.0_f64).exp() + (-2.0_f64).exp();
    close(
        state.rigid_variance(),
        (0.01 + 0.04 + 0.09) * old_weight / (1.0 + old_weight).powi(2),
    );
}
