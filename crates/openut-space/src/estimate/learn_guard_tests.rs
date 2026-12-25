use super::*;

fn frame(at_us: u64) -> (TrackerSample, Reference) {
    let t = seconds(at_us);
    let reference = Reference {
        id: ReferenceId::Hmd,
        at_us,
        position: Vec3::new(0.1 * (t * 0.2).sin(), 1.6, 0.1 * (t * 0.3).cos()),
        rotation: Quat::IDENTITY,
        valid: true,
        worn: Some(true),
    };
    let sample = TrackerSample {
        dev: 1,
        at_us,
        status: 2,
        position: reference.position + Vec3::new(0.1, -0.8, 0.2),
        rotation: Quat::IDENTITY,
        velocity: Vec3::ZERO,
        state: 0,
    };
    (sample, reference)
}

fn estimator(method: Method, gate: Gate, enabled: bool) -> Estimator {
    let mut e = Estimator::new(Params {
        learn_guard: f64::from(enabled),
        settle_s: 0.0,
        ready_samples: 1,
        ready_pairs: 1,
        horizon_s: [0.1, 0.2],
        ridge_ready_samples: 1,
        ridge_solve_s: 0.1,
        ..Params::default()
    })
    .unwrap();
    e.set_method(method);
    e.set_gate(gate);
    e.set_calibrated(true, 0);
    e
}

fn train(e: &mut Estimator) {
    for i in 0..100 {
        let (sample, reference) = frame(i * 100_000);
        e.step(sample, &[reference]);
    }
}

fn model_state(e: &Estimator) -> String {
    let t = &e.trackers[&1];
    // Debug's finite-float representation round-trips, including signed zero.
    // Capture all private fit sums, sigma, score starts/errors and ridge ranges.
    format!("{:?}\n{:?}", t.pairs, t.ridge)
}

fn assert_output_bits(a: &EstimateOutput, b: &EstimateOutput) {
    for (a, b) in [
        (a.position, b.position),
        (a.velocity, b.velocity),
        (
            Vec3::new(a.rotation.x, a.rotation.y, a.rotation.z),
            Vec3::new(b.rotation.x, b.rotation.y, b.rotation.z),
        ),
    ] {
        assert_eq!(a.x.to_bits(), b.x.to_bits());
        assert_eq!(a.y.to_bits(), b.y.to_bits());
        assert_eq!(a.z.to_bits(), b.z.to_bits());
    }
    assert_eq!(a.rotation.w.to_bits(), b.rotation.w.to_bits());
    assert_eq!(a.state, b.state);
    assert_eq!(a.phase, b.phase);
    assert_eq!(a.events, b.events);
    assert_eq!(a.clamped, b.clamped);
}

#[test]
fn detector_uses_strict_distance_jump_and_gap_boundaries() {
    let p = Params::default();
    let (mut sample, mut hmd) = frame(0);
    hmd.position = Vec3::ZERO;
    sample.position = Vec3::new(2.5, 0.0, 0.0);
    assert_eq!(
        ReferenceGuard::default().observe(&sample, Some(&hmd), &p),
        (false, false)
    );
    sample.position.x = f64::from_bits(2.5f64.to_bits() + 1);
    assert_eq!(
        ReferenceGuard::default().observe(&sample, Some(&hmd), &p),
        (false, true)
    );
    assert_eq!(
        ReferenceGuard::default().observe(&sample, None, &p),
        (false, false)
    );

    for (gap, distance, expected) in [
        (100_000, 0.2, false),
        (100_000, f64::from_bits(0.2f64.to_bits() + 1), true),
        (200_000, 0.3, true),
        (200_001, 0.3, false),
        (10_000, 0.3, false),
    ] {
        let mut guard = ReferenceGuard::default();
        sample.at_us = 0;
        sample.position = Vec3::ZERO;
        guard.observe(&sample, None, &p);
        sample.at_us = gap;
        sample.position.x = distance;
        assert_eq!(
            guard.observe(&sample, None, &p).0,
            expected,
            "{gap} {distance}"
        );
    }
}

#[test]
fn exclusion_freezes_every_model_and_consumes_the_bucket_until_exact_expiry() {
    for method in [Method::Joint, Method::Ridge] {
        for gate in [Gate::Score, Gate::Turn] {
            let mut e = estimator(method, gate, true);
            train(&mut e);
            let before = model_state(&e);
            let samples = e.pair_status(1, ReferenceId::Hmd).unwrap().samples;
            let (sample, mut hmd) = frame(10_000_000);
            // A distant HMD triggers exclusion without introducing a target
            // jump when the ordinary reference returns in the same bucket.
            hmd.position = sample.position + Vec3::new(3.0, 0.0, 0.0);
            let out = e.step(sample, &[hmd]);
            assert_eq!(out.position, sample.position);
            assert_eq!(out.state, sample.state);
            assert_eq!(model_state(&e), before);
            for at_us in [10_010_000, 14_900_000] {
                let (sample, hmd) = frame(at_us);
                e.step(sample, &[hmd]);
                assert_eq!(model_state(&e), before);
            }
            assert_eq!(
                e.learning_guard_statistics(1),
                LearningGuardStatistics {
                    hmd: 1,
                    jump: 0,
                    starts: 1,
                    samples: 2,
                }
            );
            let (sample, hmd) = frame(15_000_000);
            e.step(sample, &[hmd]);
            assert_eq!(
                e.pair_status(1, ReferenceId::Hmd).unwrap().samples,
                samples + 1
            );
            assert_ne!(model_state(&e), before);
        }
    }
}

#[test]
fn repeated_detection_extends_the_window_without_starting_another_period() {
    let mut e = estimator(Method::Joint, Gate::Score, true);
    train(&mut e);
    let samples = e.pair_status(1, ReferenceId::Hmd).unwrap().samples;
    for at_us in [10_000_000, 14_000_000] {
        let (sample, mut hmd) = frame(at_us);
        hmd.position = sample.position + Vec3::new(3.0, 0.0, 0.0);
        e.step(sample, &[hmd]);
    }
    let (sample, hmd) = frame(18_900_000);
    e.step(sample, &[hmd]);
    assert_eq!(e.pair_status(1, ReferenceId::Hmd).unwrap().samples, samples);
    let (sample, hmd) = frame(19_000_000);
    e.step(sample, &[hmd]);
    assert_eq!(
        e.pair_status(1, ReferenceId::Hmd).unwrap().samples,
        samples + 1
    );
    assert_eq!(e.learning_guard_statistics(1).starts, 1);
    let (sample, mut hmd) = frame(20_000_000);
    hmd.position = sample.position + Vec3::new(3.0, 0.0, 0.0);
    e.step(sample, &[hmd]);
    assert_eq!(e.learning_guard_statistics(1).starts, 2);
    assert_eq!(e.learning_guard_statistics(1).hmd, 3);
}

#[test]
fn no_detection_preserves_outputs_and_complete_models_for_every_method_and_gate() {
    for method in [Method::Joint, Method::Ridge] {
        for gate in [Gate::Score, Gate::Turn] {
            let mut off = estimator(method, gate, false);
            let mut on = estimator(method, gate, true);
            for i in 0..500 {
                let (mut sample, hmd) = frame(i * 100_000);
                if (150..180).contains(&i) {
                    sample.status = 4;
                }
                assert_output_bits(&off.step(sample, &[hmd]), &on.step(sample, &[hmd]));
                assert_eq!(model_state(&off), model_state(&on));
            }
            assert_eq!(
                on.statistics().learning_guard,
                LearningGuardStatistics::default()
            );
            assert_eq!(
                off.statistics().learning_guard,
                LearningGuardStatistics::default()
            );
        }
    }
}

#[test]
fn disabled_guard_counts_hits_without_changing_models_or_method_switch_outputs() {
    let mut actual = estimator(Method::Joint, Gate::Score, false);
    let mut control = actual.clone();
    for i in 0..80 {
        let (sample, mut hmd) = frame(i * 100_000);
        if (10..20).contains(&i) {
            hmd.position = sample.position + Vec3::new(3.0, 0.0, 0.0);
        }
        if i == 20 {
            actual.set_method(Method::Ridge);
            control.set_method(Method::Ridge);
        } else if i == 40 {
            actual.set_method(Method::Joint);
            control.set_method(Method::Joint);
        } else if i == 60 {
            actual.set_method(Method::Ridge);
            control.set_method(Method::Ridge);
        }
        // The control has no persistent passive detector state, as before
        // LE-16. Neither its presence nor absence may affect legacy learning.
        control.learning_guards.clear();
        assert_output_bits(&actual.step(sample, &[hmd]), &control.step(sample, &[hmd]));
        assert_eq!(model_state(&actual), model_state(&control));
        assert_eq!(
            format!("{:?}", actual.guards),
            format!("{:?}", control.guards)
        );
    }
    assert_eq!(actual.learning_guard_statistics(1).hmd, 10);
    assert_eq!(actual.learning_guard_statistics(1).starts, 0);
    assert_eq!(actual.learning_guard_statistics(1).samples, 0);
}

#[test]
fn ineligible_or_invalid_prepared_poses_do_not_trigger_detection() {
    for (status, state) in [(4, 1), (3, 0), (1, 0), (2, 1)] {
        let mut e = estimator(Method::Joint, Gate::Score, true);
        let (mut sample, mut hmd) = frame(0);
        sample.status = status;
        sample.state = state;
        hmd.position = sample.position + Vec3::new(3.0, 0.0, 0.0);
        e.step(sample, &[hmd]);
        assert_eq!(
            e.statistics().learning_guard,
            LearningGuardStatistics::default()
        );
    }
    for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut e = estimator(Method::Joint, Gate::Score, true);
        let (mut sample, hmd) = frame(0);
        sample.position.x = invalid;
        e.step(sample, &[hmd]);
        assert_eq!(
            e.statistics().learning_guard,
            LearningGuardStatistics::default()
        );
    }
    let mut e = estimator(Method::Joint, Gate::Score, true);
    let (sample, hmd) = frame(1_000_000);
    e.step(sample, &[hmd]);
    let (mut sample, hmd) = frame(500_000);
    sample.position.x = 100.0;
    e.step(sample, &[hmd]);
    assert_eq!(
        e.statistics().learning_guard,
        LearningGuardStatistics::default()
    );
}

#[test]
fn learning_resets_clear_detector_history_but_retain_cumulative_counters() {
    for reset_kind in 0..4 {
        let mut e = estimator(Method::Ridge, Gate::Score, true);
        let (sample, mut hmd) = frame(0);
        hmd.position = sample.position + Vec3::new(3.0, 0.0, 0.0);
        e.step(sample, &[hmd]);
        match reset_kind {
            0 => {
                e.reset_all(Reason::Calibration, 100_000);
            }
            1 => {
                e.reset_tracker(1, Reason::Reconnect, 100_000);
            }
            2 => {
                e.disconnect_tracker(1, 100_000);
            }
            _ => {
                let (mut sample, hmd) = frame(100_000);
                sample.status = 3;
                e.step(sample, &[hmd]);
            }
        }
        assert!(!e.learning_guards.contains_key(&1));
        let (sample, hmd) = frame(100_000);
        e.step(sample, &[hmd]);
        assert_eq!(
            e.learning_guard_statistics(1),
            LearningGuardStatistics {
                hmd: 1,
                jump: 0,
                starts: 1,
                samples: 1,
            }
        );
        assert_eq!(
            e.statistics().learning_guard,
            e.learning_guard_statistics(1)
        );
    }
}

#[test]
fn excluded_samples_interrupt_both_continuous_outlier_streaks() {
    for method in [Method::Joint, Method::Ridge] {
        let mut e = estimator(method, Gate::Score, true);
        e.params.outlier_m = 0.05;
        e.params.outlier_sigma = 0.0;
        e.params.outlier_reset_s = 0.3;
        train(&mut e);
        let count = e.pair_status(1, ReferenceId::Hmd).unwrap().samples;
        for at_us in [10_000_000, 10_100_000] {
            let (mut sample, hmd) = frame(at_us);
            sample.position.x += 0.1;
            e.step(sample, &[hmd]);
        }
        assert_eq!(e.pair_status(1, ReferenceId::Hmd).unwrap().outliers, 2);
        if method == Method::Ridge {
            assert_eq!(e.ridge_status(1).unwrap().outliers, 2);
        }
        let (mut sample, mut hmd) = frame(10_200_000);
        sample.position.x += 0.1;
        hmd.position = sample.position + Vec3::new(3.0, 0.0, 0.0);
        e.step(sample, &[hmd]);
        for at_us in [15_200_000, 15_400_000] {
            let (mut sample, hmd) = frame(at_us);
            sample.position.x += 0.1;
            let out = e.step(sample, &[hmd]);
            assert!(
                out.events
                    .iter()
                    .all(|event| event.kind != EventKind::Reset)
            );
            assert_eq!(e.pair_status(1, ReferenceId::Hmd).unwrap().samples, count);
            if method == Method::Ridge {
                assert_eq!(e.ridge_status(1).unwrap().subsets[0].samples, count);
            }
        }
        let (mut sample, hmd) = frame(15_500_000);
        sample.position.x += 0.1;
        let out = e.step(sample, &[hmd]);
        assert!(
            out.events
                .iter()
                .any(|event| event.kind == EventKind::Reset)
        );
        assert_eq!(e.pair_status(1, ReferenceId::Hmd).unwrap().samples, 0);
        if method == Method::Ridge {
            assert_eq!(e.ridge_status(1).unwrap().subsets[0].samples, 0);
        }
    }
}

#[test]
fn another_trackers_joint_reference_learning_keeps_the_detected_tracker() {
    let mut off = estimator(Method::Joint, Gate::Score, false);
    let mut on = estimator(Method::Joint, Gate::Score, true);
    for i in 0..100 {
        let (mut other, hmd) = frame(i * 100_000);
        other.dev = 9;
        if i >= 20 {
            other.position.x += 0.4;
        }
        off.step(other, &[hmd]);
        on.step(other, &[hmd]);
        let reference = Reference {
            id: ReferenceId::Tracker(9),
            at_us: other.at_us,
            position: other.position,
            rotation: other.rotation,
            valid: true,
            worn: None,
        };
        let (sample, _) = frame(other.at_us);
        assert_output_bits(
            &off.step(sample, &[hmd, reference]),
            &on.step(sample, &[hmd, reference]),
        );
        assert_eq!(model_state(&off), model_state(&on));
    }
    assert_eq!(on.learning_guard_statistics(9).jump, 1);
    assert!(on.learning_guard_statistics(9).samples > 0);
    assert_eq!(
        on.learning_guard_statistics(1),
        LearningGuardStatistics::default()
    );
    assert_eq!(
        on.pair_status(1, ReferenceId::Tracker(9)),
        off.pair_status(1, ReferenceId::Tracker(9))
    );
}

#[test]
fn guarded_tracking_packets_remain_bit_identical_to_the_disabled_path() {
    for method in [Method::Joint, Method::Ridge] {
        for gate in [Gate::Score, Gate::Turn] {
            let mut off = estimator(method, gate, false);
            let mut on = estimator(method, gate, true);
            train(&mut off);
            train(&mut on);
            for i in 100..170 {
                let (mut sample, hmd) = frame(i * 100_000);
                if i < 130 {
                    sample.position.x += 0.3 + (i - 100) as f64 * 0.1;
                }
                assert_output_bits(&off.step(sample, &[hmd]), &on.step(sample, &[hmd]));
            }
            assert!(on.learning_guard_statistics(1).samples > 0);
            assert_eq!(off.learning_guard_statistics(1).samples, 0);
        }
    }
}

#[test]
fn learn_if_teaching_is_learn_bit_for_bit() {
    for method in [Method::Joint, Method::Ridge] {
        let mut plain = estimator(method, Gate::Turn, true);
        let mut asked = estimator(method, Gate::Turn, true);
        for i in 0..260 {
            let (mut sample, hmd) = frame(i * 100_000);
            // Include a loss, its recovery and a guarded jump.
            if (120..150).contains(&i) {
                sample.status = 4;
                sample.rotation = Quat::yaw(0.4);
            }
            if i == 200 {
                sample.position.x += 0.3;
            }
            assert_output_bits(
                &plain.prepare(sample, &[hmd]),
                &asked.prepare(sample, &[hmd]),
            );
            assert_eq!(
                plain.learn(sample, &[hmd]),
                asked.learn_if(sample, &[hmd], true)
            );
            // Every private field, with floats printed so that they round-trip.
            assert_eq!(format!("{plain:?}"), format!("{asked:?}"));
        }
    }
}

#[test]
fn an_untaught_sample_is_an_ineligible_pose_that_detection_still_observes() {
    for method in [Method::Joint, Method::Ridge] {
        let mut untaught = estimator(method, Gate::Turn, true);
        let mut ineligible = estimator(method, Gate::Turn, true);
        let mut taught = estimator(method, Gate::Turn, true);
        for e in [&mut untaught, &mut ineligible, &mut taught] {
            train(e);
        }
        let samples = |e: &Estimator| e.pair_status(1, ReferenceId::Hmd).unwrap().samples;
        let before = samples(&untaught);
        for i in 100..160 {
            let (mut sample, hmd) = frame(i * 100_000);
            if i == 130 {
                sample.position.x += 0.3;
            }
            untaught.step_if(sample, &[hmd], false);
            taught.step(sample, &[hmd]);
            // Learning from any other sample only interrupts the current run.
            ineligible.prepare(sample, &[hmd]);
            let other = TrackerSample {
                at_us: sample.at_us + 1,
                ..sample
            };
            assert!(ineligible.learn(other, &[hmd]).is_empty());
            assert_eq!(model_state(&untaught), model_state(&ineligible));
        }
        assert_eq!(samples(&untaught), before);
        assert!(samples(&taught) > before);
        let counts = |e: &Estimator| {
            let guard = e.learning_guard_statistics(1);
            (guard.hmd, guard.jump, guard.starts)
        };
        assert_eq!(counts(&untaught), counts(&taught));
        assert_eq!(counts(&untaught), (0, 2, 1));
        assert_eq!(untaught.parts_status(), taught.parts_status());
    }
}

#[test]
fn diagnostics_name_the_current_hold_reason_only_while_holding() {
    let mut e = estimator(Method::Ridge, Gate::Turn, true);
    train(&mut e);
    let reason = |e: &Estimator| e.diagnostics(1).unwrap().hold_reason;
    assert_eq!(reason(&e), None);
    let mut lose = |at: u64, turned: bool, visible: bool| {
        let (mut sample, mut hmd) = frame(at);
        sample.status = 4;
        hmd.valid = visible;
        if turned {
            sample.rotation = Quat::yaw(0.4);
        }
        let output = e.step(sample, &[hmd]);
        (output.phase, reason(&e))
    };
    assert_eq!(
        lose(10_000_000, false, true),
        (Phase::Holding, Some(Reason::Still))
    );
    // Without a reference the reason changes, although no event repeats.
    assert_eq!(
        lose(10_100_000, false, false),
        (Phase::Holding, Some(Reason::NoModel))
    );
    assert_eq!(lose(10_200_000, true, true), (Phase::Estimating, None));
}
