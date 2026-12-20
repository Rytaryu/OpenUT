use super::*;

fn input(at_us: u64, status: i8) -> (TrackerSample, Reference) {
    let t = seconds(at_us);
    let hmd = Reference {
        id: ReferenceId::Hmd,
        at_us,
        position: Vec3::new(0.3 * (0.7 * t).sin(), 1.6, 0.2 * (0.3 * t).cos()),
        rotation: Quat::IDENTITY,
        valid: true,
        worn: Some(true),
    };
    let sample = TrackerSample {
        dev: 1,
        at_us,
        status,
        position: hmd.position + Vec3::new(0.1, -0.8, 0.2),
        rotation: Quat::IDENTITY,
        velocity: Vec3::ZERO,
        state: u8::from(status != 2),
    };
    (sample, hmd)
}

fn vector_bits(actual: Vec3, expected: Vec3) {
    assert_eq!(actual.x.to_bits(), expected.x.to_bits());
    assert_eq!(actual.y.to_bits(), expected.y.to_bits());
    assert_eq!(actual.z.to_bits(), expected.z.to_bits());
}

#[test]
fn rejected_ridge_candidates_preserve_the_winning_joint_connection_and_replay() {
    let params = Params {
        settle_s: 0.0,
        ready_samples: 1,
        ready_pairs: 1,
        horizon_s: [0.1, 0.2],
        ridge_ready_samples: 1,
        ridge_solve_s: 0.1,
        ..Params::default()
    };
    let mut trained = Estimator::new(params.clone()).unwrap();
    trained.set_method(Method::Ridge);
    trained.set_gate(Gate::Score);
    trained.set_calibrated(true, 0);
    for tick in 0..100 {
        let (sample, hmd) = input(tick * 100_000, 2);
        trained.step(sample, &[hmd]);
    }
    let (loss, hmd) = input(10_000_000, 4);
    let refs = BTreeMap::from([(hmd.id, hmd)]);
    let tracker = trained.trackers[&1].clone();
    let (winner, pair) = best_pair(&tracker, &refs, &params).unwrap();
    let joint_score = pair.score().unwrap();
    let joint_hold = pair.hold_score().unwrap();
    assert!(pair.ready(&params));
    assert!(joint_score > 0.0 && joint_score < joint_hold);
    assert_eq!(choose(&tracker, &refs, &params).unwrap().0, winner);

    let mut ridge = tracker.ridge.as_ref().unwrap().clone();
    let frame = ridge.frame(&loss, &refs, &params).unwrap();
    let Candidate::Available(fitted) = ridge.candidate(&frame, false, &params) else {
        panic!("the regression requires a genuinely fitted, available ridge model");
    };

    // Only scores are varied to isolate the three selector conditions. Every
    // model, coefficient, reference, and joint score comes from real training.
    for case in ["worse_than_joint", "tie_with_joint", "loses_to_own_hold"] {
        let mut model = fitted.clone();
        match case {
            "worse_than_joint" => {
                model.score = Some(joint_score * 2.0);
                model.hold_score = Some(joint_score * 3.0);
                assert!(model.score.unwrap() > joint_score);
                assert!(model.score < model.hold_score);
            }
            "tie_with_joint" => {
                model.score = Some(joint_score);
                model.hold_score = Some(joint_score * 3.0);
                assert_eq!(model.score.unwrap().to_bits(), joint_score.to_bits());
                assert!(model.score < model.hold_score);
            }
            _ => {
                model.score = Some(joint_score * 0.5);
                model.hold_score = Some(joint_score * 0.25);
                assert!(model.score.unwrap() < joint_score);
                assert!(model.score > model.hold_score);
                assert!(joint_score < joint_hold);
            }
        }
        let mut actual = tracker.clone();
        let mut expected = tracker.clone();
        let mut actual_events = Vec::new();
        let mut expected_events = Vec::new();
        connect_candidate(
            &mut actual,
            &loss,
            &refs,
            Some(&frame),
            &params,
            Gate::Score,
            EventKind::Start,
            Candidate::Available(model),
            &mut actual_events,
        );
        connect(
            &mut expected,
            &loss,
            &refs,
            &params,
            EventKind::Start,
            &mut expected_events,
        );
        assert_eq!(actual.phase, Phase::Estimating, "{case}");
        assert_eq!(actual.phase, expected.phase, "{case}");
        assert!(actual.ridge_active.is_none(), "{case}");
        let a = actual.active.as_ref().unwrap();
        let b = expected.active.as_ref().unwrap();
        assert_eq!(a.reference, winner, "{case}");
        assert_eq!(a.reference, b.reference, "{case}");
        assert_eq!(
            a.theta.map(f64::to_bits),
            b.theta.map(f64::to_bits),
            "{case}"
        );
        assert_eq!(a.at_us, b.at_us, "{case}");
        assert_eq!(a.offset.fixing, b.offset.fixing, "{case}");
        vector_bits(a.offset.initial, b.offset.initial);
        assert_eq!(actual_events, expected_events, "{case}");
        assert!(
            actual_events
                .iter()
                .all(|e| e.reference != Some(ReferenceId::Ridge))
        );

        // Follow the selected connection through an actual multi-pose loss.
        // The ridge estimator must continue from the same output position,
        // with exactly the same state, speed, limits, and events as legacy.
        let mut experimental = trained.clone();
        experimental.trackers.insert(1, actual);
        let mut legacy = trained.clone();
        legacy.set_method(Method::Joint);
        legacy.trackers.insert(1, expected);
        for tick in 1..80 {
            let (sample, reference) = input(10_000_000 + tick * 10_000, 4);
            let a = experimental.step(sample, &[reference]);
            let b = legacy.step(sample, &[reference]);
            assert_eq!(a.phase, Phase::Estimating, "{case}");
            vector_bits(a.position, b.position);
            vector_bits(a.velocity, b.velocity);
            assert_eq!(a.state, b.state, "{case}");
            assert_eq!(a.events, b.events, "{case}");
            assert_eq!(a.clamped, b.clamped, "{case}");
        }
    }
}

#[test]
fn guard_diagnostics_separate_jump_and_hmd_checks_and_survive_model_resets() {
    let mut estimator = Estimator::new(Params {
        settle_s: 0.0,
        ..Params::default()
    })
    .unwrap();
    estimator.set_method(Method::Ridge);
    estimator.set_calibrated(true, 0);
    for (at_us, position) in [
        (0, Vec3::new(0.0, 1.0, 0.0)),
        (100_000, Vec3::new(0.5, 1.0, 0.0)),
        (200_000, Vec3::new(3.0, 1.0, 0.0)),
    ] {
        let (mut sample, mut hmd) = input(at_us, 2);
        sample.position = position;
        hmd.position = Vec3::new(0.0, 1.7, 0.0);
        estimator.step(sample, &[hmd]);
    }
    assert_eq!(estimator.statistics().guarded_references, 2);
    assert_eq!(estimator.statistics().reference_guard_jump, 2);
    assert_eq!(estimator.statistics().reference_guard_hmd, 1);
    estimator.reset_all(Reason::Calibration, 300_000);
    assert_eq!(estimator.statistics().guarded_references, 2);
    assert_eq!(estimator.diagnostics(1), Some(Diagnostics::default()));
}

#[test]
fn diagnostics_report_the_exact_available_subset_and_turn_without_coordinates() {
    let mut estimator = Estimator::default();
    estimator.set_method(Method::Ridge);
    estimator.set_gate(Gate::Turn);
    estimator.set_calibrated(true, 0);
    let (sample, hmd) = input(0, 2);
    let reference = Reference {
        id: ReferenceId::Left,
        ..hmd
    };
    estimator.step(sample, &[hmd, reference]);
    assert_eq!(
        estimator.diagnostics(1).unwrap().ridge_available_mask,
        Some(1)
    );
    let (mut lost, hmd) = input(100_000, 4);
    estimator.prepare(lost, &[hmd]);
    assert_eq!(
        estimator.diagnostics(1).unwrap().ridge_available_mask,
        Some(0)
    );
    assert!(!estimator.diagnostics(1).unwrap().turned);
    lost.at_us = 200_000;
    lost.rotation = Quat::new((0.2_f64).cos(), (0.2_f64).sin(), 0.0, 0.0);
    estimator.prepare(
        lost,
        &[Reference {
            at_us: lost.at_us,
            ..hmd
        }],
    );
    assert!(estimator.diagnostics(1).unwrap().turned);
    estimator.reset_all(Reason::SpaceChange, 300_000);
    assert_eq!(estimator.diagnostics(1), Some(Diagnostics::default()));
}

#[test]
fn ignored_reference_diagnostics_count_each_overflow_once_per_model_lifetime() {
    let mut estimator = Estimator::default();
    estimator.set_method(Method::Ridge);
    estimator.set_calibrated(true, 0);
    for tick in 0..3 {
        let (sample, hmd) = input(tick * 100_000, 2);
        let references: Vec<_> = std::iter::once(hmd)
            .chain((0..5).map(|id| Reference {
                id: ReferenceId::Vr(id),
                ..hmd
            }))
            .collect();
        estimator.step(sample, &references);
        assert_eq!(estimator.statistics().ignored_ridge_references, 1);
    }
    estimator.reset_all(Reason::Calibration, 300_000);
    let (sample, hmd) = input(400_000, 2);
    let references: Vec<_> = std::iter::once(hmd)
        .chain((0..5).map(|id| Reference {
            id: ReferenceId::Vr(id),
            ..hmd
        }))
        .collect();
    estimator.step(sample, &references);
    assert_eq!(estimator.statistics().ignored_ridge_references, 2);
}
