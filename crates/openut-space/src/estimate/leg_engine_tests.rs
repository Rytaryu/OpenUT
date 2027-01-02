use super::super::ridge::leg_body as body;
use super::*;

fn estimator(enabled: bool) -> Estimator {
    let params = Params {
        leg: f64::from(enabled),
        ood_mix: 2.0,
        fit_watch: 1.0,
        fit_gap_s: 2.0,
        part_votes: 1,
        settle_s: 0.0,
        ridge_ready_samples: 20,
        ready_samples: 20,
        ready_pairs: 1,
        ref_guard_jump_m: 10.0,
        outlier_m: 10.0,
        prior_min_samples: 20,
        turn_foot_deg: 0.0,
        turn_undecided_deg: 0.0,
        ..Params::default()
    };
    let mut e = Estimator::new(params).unwrap();
    e.set_method(Method::Ridge);
    e.set_gate(Gate::Turn);
    e.set_calibrated(true, 0);
    e
}

fn pose_loss(scene: &body::Body) -> TrackerSample {
    let mut s = scene.samples[1];
    s.status = 4;
    s.state = 1;
    s
}

fn bits(p: Vec3) -> [u64; 3] {
    [p.x, p.y, p.z].map(f64::to_bits)
}

fn same(a: &EstimateOutput, b: &EstimateOutput) {
    assert_eq!(bits(a.position), bits(b.position));
    assert_eq!(bits(a.velocity), bits(b.velocity));
    assert_eq!(a.state, b.state);
    assert_eq!(a.phase, b.phase);
    assert_eq!(a.events, b.events);
}

fn learn(e: &mut Estimator, tick: u64) -> Vec3 {
    learn_scene(e, body::leg_geometry_body(tick * 100_000))
}

fn still_scene(at_us: u64) -> body::Body {
    let mut scene = body::leg_geometry_body(0);
    for sample in &mut scene.samples {
        sample.at_us = at_us;
    }
    for reference in &mut scene.references {
        reference.at_us = at_us;
    }
    scene
}

fn learn_scene(e: &mut Estimator, b: body::Body) -> Vec3 {
    let mut left = Vec3::ZERO;
    for sample in b.samples {
        let out = e.step(sample, &b.references_for(sample.dev, &[]));
        if sample.dev == body::LEFT_ANKLE {
            left = out.position;
        }
    }
    left
}

#[test]
fn live_learning_and_replay_use_the_same_fit_without_persisting_it() {
    let mut enabled = estimator(true);
    let mut disabled = estimator(false);
    let mut previous = Vec3::ZERO;
    for tick in 0..2200 {
        previous = learn(&mut enabled, tick);
        assert_eq!(bits(previous), bits(learn(&mut disabled, tick)));
    }
    assert_eq!(enabled.known_torso(), Some(body::WAIST));
    assert!(enabled.trackers[&body::LEFT_ANKLE].mix.ready());
    assert!(enabled.leg_baselines(body::LEFT_ANKLE).is_some());
    assert!(!enabled.prior_snapshot().parts.is_empty());
    assert_eq!(enabled.prior_snapshot(), disabled.prior_snapshot());
    assert_eq!(
        enabled.binned_prior_snapshot(),
        disabled.binned_prior_snapshot()
    );

    let mut replay = enabled.clone();
    let mut saw_leg = false;
    let mut changed = false;
    for tick in 2200..2260 {
        let at_us = tick * 100_000;
        let scene = body::leg_geometry_body(at_us);
        let lost = pose_loss(&scene);
        let refs = scene.references_for(lost.dev, &[]);
        let out = enabled.step(lost, &refs);
        let rerun = replay.prepare(lost, &refs);
        same(&out, &rerun);
        assert!(replay.learn(lost, &refs).is_empty());
        if enabled
            .mix_diagnostics(lost.dev)
            .is_some_and(|diagnostics| diagnostics.leg_sigma_m.is_some())
            && !saw_leg
        {
            assert_eq!(bits(out.position), bits(previous));
            saw_leg = true;
        }
        changed |= bits(out.position) != bits(disabled.step(lost, &refs).position);
        previous = out.position;
    }
    assert!(saw_leg, "tracked learning did not provide a usable leg fit");
    assert!(changed);
}

#[test]
fn missing_baselines_or_too_few_samples_leave_loss_output_bit_identical() {
    let mut enabled = estimator(true);
    let mut disabled = estimator(false);
    for tick in 0..70 {
        assert_eq!(
            bits(learn(&mut enabled, tick)),
            bits(learn(&mut disabled, tick))
        );
    }
    assert!(enabled.leg_baselines(body::LEFT_ANKLE).is_none());
    let scene = body::leg_geometry_body(7_000_000);
    let lost = pose_loss(&scene);
    let refs = scene.references_for(lost.dev, &[]);
    same(&enabled.step(lost, &refs), &disabled.step(lost, &refs));

    for tick in 71..1000 {
        let scene = still_scene(tick * 100_000);
        assert_eq!(
            bits(learn_scene(&mut enabled, scene.clone())),
            bits(learn_scene(&mut disabled, scene))
        );
    }
    assert!(enabled.leg_baselines(body::LEFT_ANKLE).is_some());
    assert!(enabled.trackers[&body::LEFT_ANKLE].mix.ready());
    for tick in 1000..1015 {
        let scene = still_scene(tick * 100_000);
        let lost = pose_loss(&scene);
        let refs = scene.references_for(lost.dev, &[]);
        same(&enabled.step(lost, &refs), &disabled.step(lost, &refs));
    }
    assert!(
        enabled
            .mix_diagnostics(body::LEFT_ANKLE)
            .is_some_and(|diagnostics| diagnostics.leg_sigma_m.is_none())
    );
}

#[test]
fn refit_discards_only_affected_geometry() {
    let mut engine = estimator(true);
    for tick in 0..2200 {
        learn(&mut engine, tick);
    }
    let mut both = engine.clone();
    let at_us = 2200 * 100_000;
    engine.leg_refitted(Part::Left, at_us);
    both.leg_refitted(Part::Torso, at_us);
    let scene = body::leg_geometry_body(at_us);
    let mut left_sent = false;
    let mut right_sent = false;
    for lost in scene.samples.into_iter().skip(1).map(|mut sample| {
        sample.status = 4;
        sample.state = 1;
        sample
    }) {
        let refs = scene.references_for(lost.dev, &[]);
        engine.step(lost, &refs);
        both.step(lost, &refs);
        let mixed = |estimator: &Estimator| {
            estimator
                .mix_diagnostics(lost.dev)
                .and_then(|diag| diag.leg_sigma_m)
                .is_some()
        };
        if lost.dev == body::LEFT_ANKLE {
            left_sent = mixed(&engine);
        } else {
            right_sent = mixed(&engine);
        }
        assert!(!mixed(&both));
    }
    assert!(!left_sent);
    assert!(right_sent);
}

#[test]
fn legs_blend_with_ridge_and_joint_without_the_precision_mix() {
    for mode in [0.0, 1.0] {
        let mut enabled = estimator(true);
        enabled.params.ood_mix = mode;
        enabled.params.use_max_m = 10.0;
        let mut disabled = estimator(false);
        disabled.params.ood_mix = mode;
        disabled.params.use_max_m = 10.0;
        let mut previous = Vec3::ZERO;
        for tick in 0..2200 {
            previous = learn(&mut enabled, tick);
            assert_eq!(bits(previous), bits(learn(&mut disabled, tick)));
        }

        let scene = body::leg_geometry_body(220_000_000);
        let lost = pose_loss(&scene);
        let refs = scene.references_for(lost.dev, &[]);
        let out = enabled.prepare(lost, &refs);
        assert_eq!(bits(out.position), bits(previous), "mode {mode}");
        assert!(
            enabled.trackers[&lost.dev].ridge_active.is_some(),
            "mode {mode}"
        );
        assert!(
            enabled
                .mix_diagnostics(lost.dev)
                .unwrap()
                .leg_sigma_m
                .is_some()
        );

        let scene = body::leg_geometry_body(220_100_000);
        let lost = pose_loss(&scene);
        let mut refs = scene.references_for(lost.dev, &[]);
        refs.retain(|reference| reference.id != ReferenceId::Hmd);
        let joint = enabled.prepare(lost, &refs);
        assert!(enabled.trackers[&lost.dev].active.is_some(), "mode {mode}");
        assert_eq!(bits(joint.position), bits(out.position), "mode {mode}");
        assert!(
            enabled
                .mix_diagnostics(lost.dev)
                .unwrap()
                .leg_sigma_m
                .is_some()
        );

        let scene = body::leg_geometry_body(220_200_000);
        let lost = pose_loss(&scene);
        let refs = scene.references_for(lost.dev, &[]);
        let ridge = enabled.prepare(lost, &refs);
        assert!(
            enabled.trackers[&lost.dev].ridge_active.is_some(),
            "mode {mode}"
        );
        assert_eq!(bits(ridge.position), bits(joint.position), "mode {mode}");
        assert!(
            enabled
                .mix_diagnostics(lost.dev)
                .unwrap()
                .leg_sigma_m
                .is_some()
        );
    }
}
