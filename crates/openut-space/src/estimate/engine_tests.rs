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

struct SelectorFixture {
    estimator: Estimator,
    sample: TrackerSample,
    refs: BTreeMap<ReferenceId, Reference>,
    frame: Frame,
    model: ridge::Frozen,
}

fn selector_fixture() -> SelectorFixture {
    let params = Params {
        settle_s: 0.0,
        ready_samples: 1,
        ready_pairs: 1,
        horizon_s: [0.1, 0.2],
        ridge_ready_samples: 1,
        ridge_solve_s: 0.1,
        ..Params::default()
    };
    let mut estimator = Estimator::new(params.clone()).unwrap();
    estimator.set_method(Method::Ridge);
    estimator.set_calibrated(true, 0);
    for tick in 0..100 {
        let (sample, hmd) = input(tick * 100_000, 2);
        estimator.step(sample, &[hmd]);
    }
    estimator.set_gate(Gate::Turn);
    let (sample, hmd) = input(10_000_000, 4);
    let refs = BTreeMap::from([(hmd.id, hmd)]);
    let mut ridge = estimator.trackers[&1].ridge.as_ref().unwrap().clone();
    let frame = ridge.frame(&sample, &refs, &params).unwrap();
    let Candidate::Available(model) = ridge.candidate(&frame, true, &params) else {
        panic!("the selector fixture must provide an in-range fitted ridge");
    };
    SelectorFixture {
        estimator,
        sample,
        refs,
        frame,
        model,
    }
}

#[test]
fn turn_selection_compares_joint_scores_at_resume_and_reselection_without_hold_scores() {
    let f = selector_fixture();
    let params = Params {
        turn_select: 1.0,
        ..f.estimator.params.clone()
    };
    let original = &f.estimator.trackers[&1];
    let (joint_id, pair) = best_pair(original, &f.refs, &params).unwrap();
    let joint_score = pair.score().unwrap();
    assert!(joint_score > 0.0);
    for kind in [EventKind::Resume, EventKind::Switch] {
        for (score, want_ridge) in [
            (Some(joint_score * 0.5), true),
            (Some(joint_score), false),
            (Some(joint_score * 2.0), false),
            (None, false),
        ] {
            let mut t = original.clone();
            t.turned = true;
            t.phase = if kind == EventKind::Resume {
                Phase::Holding
            } else {
                Phase::Estimating
            };
            // Keep a real previously selected ridge during reselection. Vary
            // only the next candidate's score, never its fitted coefficients.
            connect_ridge(
                &mut t,
                &f.sample,
                &f.frame,
                f.model.clone(),
                &params,
                EventKind::Start,
                &mut Vec::new(),
            );
            let previous = t.last_position.unwrap();
            let mut model = f.model.clone();
            model.score = score;
            model.hold_score = Some(0.0); // Neither model can beat this hold.
            let mut events = Vec::new();
            connect_candidate(
                &mut t,
                &f.sample,
                &f.refs,
                Some(&f.frame),
                &params,
                Gate::Turn,
                kind,
                Candidate::Available(model.clone()),
                &mut events,
            );
            let expected_id = if want_ridge {
                ReferenceId::Ridge
            } else {
                joint_id
            };
            assert_eq!(t.phase, Phase::Estimating);
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].kind, kind);
            assert_eq!(events[0].reference, Some(expected_id));
            let (prediction, offset) = if want_ridge {
                let active = t.ridge_active.as_ref().unwrap();
                (active.model.predict(&f.frame).unwrap(), active.offset)
            } else {
                let active = t.active.as_ref().unwrap();
                (
                    model::predict(active.theta, &f.refs[&active.reference], f.sample.rotation),
                    active.offset,
                )
            };
            vector_bits(offset.initial, previous - prediction);
            // No ready joint means ridge is the only usable model, including
            // before a ridge score exists.
            let mut alone = original.clone();
            alone.turned = true;
            alone.pairs.clear();
            let mut events = Vec::new();
            connect_candidate(
                &mut alone,
                &f.sample,
                &f.refs,
                Some(&f.frame),
                &params,
                Gate::Turn,
                kind,
                Candidate::Available(model),
                &mut events,
            );
            assert_eq!(events[0].reference, Some(ReferenceId::Ridge));
        }
    }
}

#[test]
fn turn_ood_falls_back_continuously_and_keeps_the_joint_when_ridge_is_available_again() {
    let f = selector_fixture();
    let params = Params {
        turn_ood: 1.0,
        ..f.estimator.params.clone()
    };
    let mut t = f.estimator.trackers[&1].clone();
    t.turned = true;
    t.loss_rotation = Some(f.sample.rotation);
    connect_ridge(
        &mut t,
        &f.sample,
        &f.frame,
        f.model.clone(),
        &params,
        EventKind::Start,
        &mut Vec::new(),
    );
    let previous = t.last_position.unwrap();
    let mut events = Vec::new();
    connect_candidate(
        &mut t,
        &f.sample,
        &f.refs,
        Some(&f.frame),
        &params,
        Gate::Turn,
        EventKind::Switch,
        Candidate::OutOfRange,
        &mut events,
    );
    let joint = t.active.as_ref().unwrap();
    let selected = joint.reference;
    let predicted = model::predict(joint.theta, &f.refs[&selected], f.sample.rotation);
    vector_bits(joint.offset.initial, previous - predicted);
    assert_eq!(events[0].kind, EventKind::Switch);
    assert_eq!(events[0].reference, Some(selected));
    assert!(t.ridge_active.is_none());
    // The real prepare path must retain the joint even though the original
    // fitted ridge is in range again. At the connection pose it is continuous.
    let mut estimator = f.estimator.clone();
    estimator.params = params;
    estimator.trackers.insert(1, t.clone());
    let references: Vec<_> = f.refs.values().copied().collect();
    let output = estimator.prepare(f.sample, &references);
    vector_bits(output.position, previous);
    assert!(output.events.is_empty());
    assert_eq!(
        estimator.trackers[&1].active.as_ref().unwrap().reference,
        selected
    );
    assert!(estimator.trackers[&1].ridge_active.is_none());
    for value in [0.0, 1.0] {
        let mut unavailable = t.clone();
        unavailable.pairs.clear();
        let mut params = estimator.params.clone();
        params.turn_ood = value;
        let mut events = Vec::new();
        connect_candidate(
            &mut unavailable,
            &f.sample,
            &f.refs,
            Some(&f.frame),
            &params,
            Gate::Turn,
            EventKind::Switch,
            Candidate::OutOfRange,
            &mut events,
        );
        assert_eq!(unavailable.phase, Phase::Holding);
        assert_eq!(unavailable.hold_reason, Some(Reason::Ood));
        assert_eq!(events.last().unwrap().reason, Some(Reason::Ood));
        vector_bits(unavailable.last_position.unwrap(), previous);
    }
}

#[test]
fn resume_fix_uses_constant_speed_for_every_hold_reason_and_both_model_kinds() {
    let f = selector_fixture();
    let params = Params {
        resume_fix: 1.0,
        ..f.estimator.params.clone()
    };
    for ridge in [false, true] {
        let prediction = if ridge {
            f.model.predict(&f.frame).unwrap()
        } else {
            let (id, pair) = best_pair(&f.estimator.trackers[&1], &f.refs, &params).unwrap();
            model::predict(pair.theta(), &f.refs[&id], f.sample.rotation)
        };
        for distance in [0.1, 0.8] {
            for reason in [
                Reason::Still,
                Reason::Ood,
                Reason::RefLost,
                Reason::NoModel,
                Reason::NotReady,
            ] {
                for kind in [EventKind::Resume, EventKind::Start, EventKind::Switch] {
                    let mut t = f.estimator.trackers[&1].clone();
                    t.turned = true;
                    t.phase = Phase::Holding;
                    t.hold_reason = Some(reason);
                    t.last_position = Some(prediction + Vec3::new(distance, 0.0, 0.0));
                    let previous = t.last_position.unwrap();
                    let mut events = Vec::new();
                    connect_candidate(
                        &mut t,
                        &f.sample,
                        &f.refs,
                        Some(&f.frame),
                        &params,
                        Gate::Turn,
                        kind,
                        if ridge {
                            Candidate::Available(f.model.clone())
                        } else {
                            Candidate::Unavailable
                        },
                        &mut events,
                    );
                    let offset = if ridge {
                        t.ridge_active.as_ref().unwrap().offset
                    } else {
                        t.active.as_ref().unwrap().offset
                    };
                    vector_bits(offset.initial, previous - prediction);
                    vector_bits(offset.value(0.0, &params), offset.initial);
                    assert_eq!(events[0].kind, kind);
                    let legacy = Offset::new(
                        offset.initial,
                        if ridge {
                            f.model.sigma
                        } else {
                            best_pair(&t, &f.refs, &params).unwrap().1.sigma()
                        },
                        &params,
                    );
                    if kind == EventKind::Resume {
                        assert!(offset.fixing, "ridge={ridge} reason={reason:?}");
                        for elapsed in [0.025, 0.05, 0.1, 0.4, 0.8, 1.0] {
                            let expected =
                                (offset.initial.norm() - params.fix_speed_m_s * elapsed).max(0.0);
                            assert!(
                                (offset.value(elapsed, &params).norm() - expected).abs() < 1e-14
                            );
                        }
                    } else {
                        assert_eq!(offset, legacy, "ridge={ridge} kind={kind:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn turn_experiment_flags_do_not_change_score_connections_or_pre_turn_still() {
    let f = selector_fixture();
    for gate in [Gate::Score, Gate::Turn] {
        for candidate in [
            Candidate::Available(f.model.clone()),
            Candidate::OutOfRange,
            Candidate::Unavailable,
        ] {
            let mut baseline = f.estimator.trackers[&1].clone();
            baseline.turned = false;
            baseline.phase = Phase::Holding;
            let mut expected_events = Vec::new();
            connect_candidate(
                &mut baseline,
                &f.sample,
                &f.refs,
                Some(&f.frame),
                &f.estimator.params,
                gate,
                EventKind::Resume,
                candidate.clone(),
                &mut expected_events,
            );
            for bits in 0..8 {
                let params = Params {
                    turn_select: f64::from(bits & 1 != 0),
                    turn_ood: f64::from(bits & 2 != 0),
                    resume_fix: f64::from(bits & 4 != 0),
                    ..f.estimator.params.clone()
                };
                let mut actual = f.estimator.trackers[&1].clone();
                actual.turned = false;
                actual.phase = Phase::Holding;
                let mut events = Vec::new();
                connect_candidate(
                    &mut actual,
                    &f.sample,
                    &f.refs,
                    Some(&f.frame),
                    &params,
                    gate,
                    EventKind::Resume,
                    candidate.clone(),
                    &mut events,
                );
                assert_eq!(actual.phase, baseline.phase);
                assert_eq!(actual.hold_reason, baseline.hold_reason);
                assert_eq!(events, expected_events);
                vector_bits(
                    actual.last_position.unwrap(),
                    baseline.last_position.unwrap(),
                );
                assert_eq!(
                    actual.active.as_ref().map(|a| (a.reference, a.offset)),
                    baseline.active.as_ref().map(|a| (a.reference, a.offset))
                );
                assert_eq!(
                    actual.ridge_active.as_ref().map(|a| a.offset),
                    baseline.ridge_active.as_ref().map(|a| a.offset)
                );
            }
        }
    }
}

#[test]
fn enabled_turn_experiments_handle_malformed_poses_time_reversal_and_unknown_references() {
    let f = selector_fixture();
    for method in [Method::Joint, Method::Ridge] {
        let mut trained = f.estimator.clone();
        trained.params.turn_select = 1.0;
        trained.params.turn_ood = 1.0;
        trained.params.resume_fix = 1.0;
        trained.set_method(method);
        for field in ["position", "velocity", "rotation", "backwards", "unknown"] {
            let mut estimator = trained.clone();
            let mut sample = f.sample;
            let mut refs: Vec<_> = f.refs.values().copied().collect();
            match field {
                "position" => sample.position.x = f64::NAN,
                "velocity" => sample.velocity.y = f64::INFINITY,
                "rotation" => sample.rotation = Quat::new(f64::NAN, 0.0, 0.0, 0.0),
                "backwards" => sample.at_us = 9_800_000,
                _ => {
                    refs.extend([
                        Reference {
                            id: ReferenceId::Vr(u32::MAX),
                            ..refs[0]
                        },
                        Reference {
                            id: ReferenceId::Tracker(u32::MAX),
                            ..refs[0]
                        },
                        // The reserved event name must never become a device.
                        Reference {
                            id: ReferenceId::Ridge,
                            ..refs[0]
                        },
                        Reference {
                            id: ReferenceId::Vr(u32::MAX - 1),
                            position: Vec3::new(f64::NAN, 0.0, 0.0),
                            ..refs[0]
                        },
                    ]);
                }
            }
            let output = estimator.step(sample, &refs);
            assert!(finite(output.position), "{method:?} {field}");
            assert!(finite(output.velocity), "{method:?} {field}");
            assert!(output.rotation.normalized().is_some(), "{method:?} {field}");
            assert!(output.state <= 2);
            if field == "backwards" {
                assert_eq!(estimator.statistics.backwards, 1);
            } else if field == "unknown" {
                assert_eq!(estimator.statistics.invalid_references, 1);
                assert!(
                    !estimator.trackers[&1]
                        .pairs
                        .contains_key(&ReferenceId::Ridge)
                );
            } else {
                assert_eq!(estimator.statistics.nonfinite, 1);
            }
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
    // This chapter-50 fixture checks the previous reference-slot policy.
    let mut estimator = Estimator::new(Params {
        ridge_refs: 1.0,
        ridge_hip: 0.0,
        ridge_mu: 0.001,
        turn_ood: 0.0,
        ..Params::default()
    })
    .unwrap();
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
    // This chapter-50 fixture checks the previous reference-slot policy.
    let mut estimator = Estimator::new(Params {
        ridge_refs: 1.0,
        ridge_hip: 0.0,
        ridge_mu: 0.001,
        turn_ood: 0.0,
        ..Params::default()
    })
    .unwrap();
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

#[test]
fn turn_ood_two_returns_from_out_of_range_joint_on_the_next_loss_pose_without_solving() {
    let f = selector_fixture();
    let mut estimator = f.estimator.clone();
    estimator.params.turn_ood = 2.0;
    let params = estimator.params.clone();
    let t = estimator.trackers.get_mut(&1).unwrap();
    t.turned = true;
    t.loss_rotation = Some(f.sample.rotation);
    connect_ridge(
        t,
        &f.sample,
        &f.frame,
        f.model.clone(),
        &params,
        EventKind::Start,
        &mut Vec::new(),
    );
    let previous = t.last_position.unwrap();
    let mut outside = f.refs[&ReferenceId::Hmd];
    outside.position.y += 1.0;
    let before = estimator.ridge_status(1).unwrap().solves;
    let fallback = estimator.prepare(f.sample, &[outside]);
    assert_eq!(fallback.phase, Phase::Estimating);
    assert!(
        fallback
            .events
            .iter()
            .any(|e| e.kind == EventKind::Switch && e.reference == Some(ReferenceId::Hmd))
    );
    vector_bits(fallback.position, previous);
    assert!(estimator.trackers[&1].ridge_active.is_none());
    let mut sample = f.sample;
    sample.at_us += 10_000;
    let returned = estimator.prepare(
        sample,
        &[Reference {
            at_us: sample.at_us,
            ..f.refs[&ReferenceId::Hmd]
        }],
    );
    assert!(
        returned
            .events
            .iter()
            .any(|e| e.kind == EventKind::Switch && e.reference == Some(ReferenceId::Ridge))
    );
    vector_bits(returned.position, fallback.position);
    assert!(estimator.trackers[&1].ridge_active.is_some());
    assert_eq!(estimator.ridge_status(1).unwrap().solves, before);
}

#[test]
fn turn_ood_two_returns_after_hmd_recovers_while_the_controller_pair_remains_available() {
    let f = selector_fixture();
    let mut estimator = f.estimator.clone();
    estimator.params.turn_ood = 2.0;
    let params = estimator.params.clone();
    let t = estimator.trackers.get_mut(&1).unwrap();
    t.pairs
        .insert(ReferenceId::Left, t.pairs[&ReferenceId::Hmd].clone());
    t.turned = true;
    t.loss_rotation = Some(f.sample.rotation);
    connect_ridge(
        t,
        &f.sample,
        &f.frame,
        f.model.clone(),
        &params,
        EventKind::Start,
        &mut Vec::new(),
    );
    let previous = t.last_position.unwrap();
    let left = Reference {
        id: ReferenceId::Left,
        ..f.refs[&ReferenceId::Hmd]
    };
    let fallback = estimator.prepare(f.sample, &[left]);
    assert!(
        fallback
            .events
            .iter()
            .any(|e| e.kind == EventKind::Switch && e.reference == Some(ReferenceId::Left))
    );
    vector_bits(fallback.position, previous);
    let mut sample = f.sample;
    sample.at_us += 10_000;
    let references = [
        Reference {
            at_us: sample.at_us,
            ..left
        },
        Reference {
            at_us: sample.at_us,
            ..f.refs[&ReferenceId::Hmd]
        },
    ];
    let returned = estimator.prepare(sample, &references);
    assert!(
        returned
            .events
            .iter()
            .any(|e| e.kind == EventKind::Switch && e.reference == Some(ReferenceId::Ridge))
    );
    vector_bits(returned.position, fallback.position);
}

#[test]
fn return_to_ridge_select_one_requires_a_strictly_lower_model_score() {
    let f = selector_fixture();
    let mut params = f.estimator.params.clone();
    params.turn_select = 1.0;
    let source = &f.estimator.trackers[&1];
    let score = best_pair(source, &f.refs, &params)
        .unwrap()
        .1
        .score()
        .unwrap();
    for (next, selected) in [
        (Some(score * 0.5), true),
        (Some(score), false),
        (Some(score * 2.0), false),
        (None, false),
    ] {
        let mut tracker = source.clone();
        tracker.turned = true;
        let mut events = Vec::new();
        connect_candidate(
            &mut tracker,
            &f.sample,
            &f.refs,
            None,
            &params,
            Gate::Turn,
            EventKind::Start,
            Candidate::Unavailable,
            &mut events,
        );
        assert!(tracker.active.is_some());
        events.clear();
        let mut model = f.model.clone();
        model.score = next;
        assert_eq!(
            return_to_ridge(
                &mut tracker,
                &f.sample,
                &f.refs,
                &f.frame,
                model,
                &params,
                &mut events
            ),
            selected
        );
        assert_eq!(events.len(), usize::from(selected));
        if selected {
            assert_eq!(events[0].kind, EventKind::Switch);
            assert_eq!(events[0].reference, Some(ReferenceId::Ridge));
        } else {
            assert!(tracker.active.is_some());
            assert!(tracker.ridge_active.is_none());
        }
    }
}

#[test]
fn state_three_ends_estimation_and_its_basis_never_enters_the_turn_angle() {
    // State 3 reports arrive in another basis, 175 degrees away (#1132).
    let basis = Quat::yaw(175_f64.to_radians());
    let run = |statuses: &[(i8, Quat)]| {
        let mut estimator = selector_fixture().estimator;
        let held = estimator.trackers[&1].last_position.unwrap();
        let outputs: Vec<_> = statuses
            .iter()
            .enumerate()
            .map(|(index, &(status, rotation))| {
                let (mut sample, hmd) = input(10_000_000 + index as u64 * 10_000, status);
                sample.rotation = rotation;
                let output = estimator.step(sample, &[hmd]);
                let turn = estimator.diagnostics(1).unwrap();
                (output, turn, estimator.trackers[&1].loss_rotation)
            })
            .collect();
        (held, outputs)
    };
    let connects = |output: &EstimateOutput| {
        output
            .events
            .iter()
            .any(|event| matches!(event.kind, EventKind::Start | EventKind::Resume))
    };

    // The fixture has a usable model: the same turn inside state 4 estimates.
    let (_, outputs) = run(&[(4, Quat::IDENTITY), (4, basis)]);
    assert!(!outputs[0].1.turned && outputs[1].1.turned);
    assert!(connects(&outputs[1].0));

    let turned = |degrees: f64| Quat::yaw(degrees.to_radians()) * basis;
    let (held, outputs) = run(&[
        (4, Quat::IDENTITY),
        (3, basis),
        (3, turned(1.0)),
        (4, turned(2.0)),
        (4, turned(4.0)),
        (4, turned(60.0)),
    ]);
    for (index, (output, _, _)) in outputs.iter().enumerate() {
        assert!(!connects(output), "report {index}: {:?}", output.events);
        assert_eq!(output.phase, Phase::Holding, "report {index}");
        assert_eq!(output.state, 1, "report {index}");
        vector_bits(output.position, held);
    }
    // State 3 drops the first angle reference, and the later state 4 sets its
    // own: 177 degrees from the first loss orientation is not a turn.
    let references: Vec<_> = outputs.iter().map(|(_, _, reference)| *reference).collect();
    assert_eq!(references[0], Some(Quat::IDENTITY));
    assert_eq!(references[1..3], [None, None]);
    let later = turned(2.0).normalized();
    assert_eq!(references[3..], [later, later, later]);
    let turns: Vec<_> = outputs.iter().map(|(_, turn, _)| turn.turned).collect();
    assert_eq!(turns, [false, false, false, false, false, true]);
}
