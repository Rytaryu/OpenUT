use super::*;
use openut_space::estimate::{Event, Gate, Method, Params};
use openut_space::{Quat, Vec3};

fn sample(at_us: u64, dev: u32, status: i8) -> TrackerSample {
    TrackerSample {
        dev,
        at_us,
        status,
        position: Vec3::new(0.1, 0.8, 0.0),
        rotation: Quat::IDENTITY,
        velocity: Vec3::ZERO,
        state: u8::from(status != 2),
    }
}

fn reference(at_us: u64, id: ReferenceId) -> Reference {
    Reference {
        id,
        at_us,
        position: if id == ReferenceId::Hmd {
            Vec3::new(0.0, 1.6, 0.0)
        } else {
            Vec3::new(0.2, 1.0, 0.0)
        },
        rotation: Quat::IDENTITY,
        valid: true,
        worn: None,
    }
}

fn converted(at_us: u64, distance: f64) -> Converted {
    Converted {
        sample: sample(at_us, 1, 4),
        truth: Vec3::new(distance, 0.0, 0.0),
        hold: Vec3::ZERO,
        raw_velocity: Vec3::ZERO,
    }
}

fn output(at_us: u64, kind: Option<EventKind>, reason: Option<Reason>) -> EstimateOutput {
    EstimateOutput {
        position: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        velocity: Vec3::ZERO,
        state: 1,
        phase: if kind == Some(EventKind::Resume) {
            Phase::Estimating
        } else {
            Phase::Holding
        },
        events: kind
            .map(|kind| Event {
                at_us,
                dev: 1,
                kind,
                reference: (kind == EventKind::Resume).then_some(ReferenceId::Hmd),
                score_mm: None,
                offset_mm: 0,
                reason,
            })
            .into_iter()
            .collect(),
        clamped: false,
    }
}

#[test]
fn ood_seconds_integrate_the_previous_phase_and_the_final_tail() {
    let estimator = Estimator::default();
    let mut details = IntervalDetails::new(SECOND, 4 * SECOND, 0, 0, 0);
    for (t, kind, reason) in [
        (SECOND, Some(EventKind::Hold), Some(Reason::Ood)),
        (2 * SECOND, None, None),
        (3 * SECOND, Some(EventKind::Resume), None),
        (4 * SECOND, Some(EventKind::Hold), Some(Reason::Ood)),
    ] {
        details.add(&output(t, kind, reason), &converted(t, 0.02), &estimator);
    }
    details.finish(&estimator);
    assert_eq!(details.ood_us, 3 * SECOND);
    assert_eq!(details.reason.as_deref(), Some("ood"));
    assert_eq!(details.used.as_deref(), Some("hmd"));
    assert_eq!(details.early_hold_max_m, 0.02);
}

#[test]
fn turn_diagnostics_measure_the_same_threshold_for_both_gate_choices() {
    for gate in [Gate::Score, Gate::Turn] {
        let mut estimator = Estimator::default();
        estimator.set_gate(gate);
        let mut details = IntervalDetails::new(SECOND, 4 * SECOND, 0, 0, 0);
        for (tick, angle) in [0.0_f64, 9.9, 10.0, 11.0].into_iter().enumerate() {
            let t = SECOND + tick as u64 * 100_000;
            let mut value = converted(t, 0.0);
            value.sample.rotation = Quat::yaw(angle.to_radians());
            let result = estimator.step(value.sample, &[]);
            details.add(&result, &value, &estimator);
        }
        assert_eq!(details.turn_s, Some(0.2));
    }
}

#[test]
fn fixing_includes_a_later_connection_without_replacing_the_first_reference() {
    let mut estimator = Estimator::default();
    estimator.set_calibrated(true, 0);
    for tick in 0..40 {
        let t = tick * 100_000;
        estimator.step(
            sample(t, 1, 2),
            &[
                reference(t, ReferenceId::Hmd),
                reference(t, ReferenceId::Left),
            ],
        );
    }
    let start = 4 * SECOND;
    let mut details = IntervalDetails::new(start, SECOND, 0, 0, 0);
    details.add(
        &output(start, Some(EventKind::Resume), None),
        &converted(start, 0.0),
        &estimator,
    );
    assert!(!details.fixing);
    assert_eq!(details.used.as_deref(), Some("hmd"));
    let mut later = output(start + 100_000, Some(EventKind::Switch), None);
    later.phase = Phase::Estimating;
    later.events[0].reference = Some(ReferenceId::Left);
    later.events[0].offset_mm = 5_000;
    details.add(&later, &converted(start + 100_000, 0.0), &estimator);
    assert!(details.fixing);
    assert_eq!(details.used.as_deref(), Some("hmd"));
}

#[test]
fn interval_metadata_uses_the_first_actual_ridge_subset_and_turn_time() {
    let params = Params {
        ridge_refs: 1.0,
        ridge_hip: 0.0,
        ridge_mu: 0.001,
        turn_ood: 0.0,
        settle_s: 0.0,
        ready_samples: 1,
        ready_pairs: 1,
        horizon_s: [0.1, 0.2],
        ridge_ready_samples: 1,
        ridge_solve_s: 0.1,
        ridge_range_margin: 0.5,
        ..Params::default()
    };
    let mut estimator = Estimator::new(params).unwrap();
    estimator.set_method(Method::Ridge);
    estimator.set_gate(Gate::Turn);
    estimator.set_calibrated(true, 0);
    for tick in 0..40 {
        let t = tick * 100_000;
        estimator.step(
            sample(t, 1, 2),
            &[
                reference(t, ReferenceId::Hmd),
                reference(t, ReferenceId::Left),
            ],
        );
    }
    let start = 4 * SECOND;
    let mut details = IntervalDetails::new(start, SECOND, 0, 0, 0);
    for tick in 0..2 {
        let t = start + tick * 100_000;
        let mut value = converted(t, 0.0);
        if tick == 1 {
            value.sample.rotation = Quat::yaw(15_f64.to_radians());
        }
        let output = estimator.step(
            value.sample,
            &[
                reference(t, ReferenceId::Hmd),
                reference(t, ReferenceId::Left),
            ],
        );
        details.add(&output, &value, &estimator);
    }
    assert_eq!(details.reason.as_deref(), Some("still"));
    assert_eq!(details.turn_s, Some(0.1));
    assert_eq!(details.used.as_deref(), Some("ridge"));
    assert_eq!(details.refs, Some(vec!["left".to_owned()]));
    assert!(details.score_m.is_some());
}

fn prior_references(at_us: u64) -> Vec<Reference> {
    let mut refs = vec![reference(at_us, ReferenceId::Hmd)];
    for (dev, position) in [
        (1, Vec3::new(0.0, 1.0, 0.0)),
        (2, Vec3::new(-0.2, 0.2, 0.0)),
        (3, Vec3::new(0.2, 0.2, 0.0)),
    ] {
        let mut value = reference(at_us, ReferenceId::Tracker(dev));
        value.position = position;
        refs.push(value);
    }
    refs
}

fn train_prior_estimator(estimator: &mut Estimator) {
    for tick in 0..80 {
        let t = tick * 100_000;
        let refs = prior_references(t);
        for dev in 1..=3 {
            let mut value = sample(t, dev, 2);
            value.position = refs[dev as usize].position;
            estimator.step(value, &refs);
        }
    }
}

#[test]
fn interval_prior_flags_match_the_first_selected_model_after_turning() {
    let params = Params {
        settle_s: 0.0,
        ready_samples: 1,
        ready_pairs: 1,
        ridge_ready_samples: 1,
        ridge_solve_s: 1.0,
        ridge_range_margin: 10.0,
        prior_min_samples: 1,
        prior_check_samples: 1,
        part_votes: 1,
        turn_select: 0.0,
        turn_ood: 0.0,
        ..Params::default()
    };
    let make = |params| {
        let mut estimator = Estimator::new(params).unwrap();
        estimator.set_method(Method::Ridge);
        estimator.set_gate(Gate::Turn);
        estimator.set_calibrated(true, 0);
        estimator
    };
    let mut source_params = params.clone();
    source_params.prior = 0.0;
    let mut source = make(source_params);
    train_prior_estimator(&mut source);
    let snapshot = source.prior_snapshot();
    assert_eq!(snapshot.parts.len(), 3);
    let mut estimator = make(params);
    estimator.set_prior(snapshot).unwrap();
    train_prior_estimator(&mut estimator);
    assert_eq!(estimator.parts_status().left, Some(2));
    assert_eq!(
        estimator.prior_status(2).state,
        openut_space::estimate::PriorState::Accepted
    );

    let start = 9 * SECOND;
    let mut value = converted(start, 0.0);
    value.sample.dev = 2;
    value.sample.position = Vec3::new(-0.2, 0.2, 0.0);
    let output = estimator.step(value.sample, &prior_references(start));
    assert_eq!(output.phase, Phase::Holding);
    let mut held = IntervalDetails::new(start, SECOND, 0, 0, 0);
    held.prior_enabled(true);
    held.add(&output, &value, &estimator);
    assert_eq!(held.part.as_deref(), Some("left"));
    assert!(!held.prior);
    assert!(!held.hip);

    let mut fallback = IntervalDetails::new(start, SECOND, 0, 0, 0);
    fallback.prior_enabled(true);
    let mut joint = output.clone();
    joint.phase = Phase::Estimating;
    joint.events[0].kind = EventKind::Resume;
    joint.events[0].reference = Some(ReferenceId::Hmd);
    fallback.add(&joint, &value, &estimator);
    assert_eq!(fallback.used.as_deref(), Some("hmd"));
    assert!(!fallback.prior);
    assert!(!fallback.hip);

    value.sample.at_us += 100_000;
    value.sample.rotation = Quat::yaw(15_f64.to_radians());
    let output = estimator.step(value.sample, &prior_references(value.sample.at_us));
    assert_eq!(output.phase, Phase::Estimating);
    let mask = estimator.diagnostics(2).unwrap().ridge_active_mask.unwrap();
    assert_ne!(
        mask & (1 << 4),
        0,
        "the selected subset must include hip features"
    );
    assert!(estimator.ridge_uses_prior(2, mask));
    let mut estimating = IntervalDetails::new(value.sample.at_us, SECOND, 0, 0, 0);
    estimating.prior_enabled(true);
    estimating.add(&output, &value, &estimator);
    assert_eq!(estimating.part.as_deref(), Some("left"));
    assert!(estimating.prior);
    assert!(estimating.hip);
    let mut ongoing = output.clone();
    ongoing.events.clear();
    held.add(&ongoing, &value, &estimator);
    assert!(held.ridge);
    assert_eq!(held.used, None);
    assert!(!held.prior, "an active mask alone must not select a model");
    assert!(!held.hip);
    held.add(&output, &value, &estimator);
    assert_eq!(held.used.as_deref(), Some("ridge"));
    assert_eq!(held.refs, estimating.refs);
    assert!(held.prior);
    assert!(held.hip);
    let mut switched = output.clone();
    switched.events[0].kind = EventKind::Switch;
    fallback.add(&switched, &value, &estimator);
    assert_eq!(fallback.used.as_deref(), Some("hmd"));
    assert_eq!(fallback.refs, None);
    assert!(
        fallback.ridge,
        "ridge still reports any use in the interval"
    );
    assert!(!fallback.prior);
    assert!(!fallback.hip);

    let mut next = IntervalDetails::new(value.sample.at_us, SECOND, 0, 0, 0);
    next.prior_enabled(true);
    ongoing.phase = Phase::Holding;
    next.add(&ongoing, &value, &estimator);
    assert!(
        !next.prior,
        "holding must ignore an active ridge diagnostic"
    );
    assert!(!next.hip);

    let empty = Estimator::default();
    held.add(&output, &value, &empty);
    assert!(
        held.prior,
        "later samples must not replace the first subset"
    );
    assert!(held.hip);
    let mut unknown = IntervalDetails::new(start, SECOND, 0, 0, 0);
    unknown.prior_enabled(true);
    unknown.add(&output, &value, &empty);
    assert_eq!(unknown.part, None);
    assert!(!unknown.prior);
    assert!(!unknown.hip);
}

#[test]
fn learning_epochs_follow_only_global_resets_and_the_matching_physical_reconnect() {
    use crate::motion_record::Est;
    let mut estimator = Estimator::new(Params {
        settle_s: 0.0,
        ..Params::default()
    })
    .unwrap();
    estimator.set_calibrated(true, 0);
    let mut learning = Learning::default();
    learning.origin(Some(2 * SECOND));
    for dev in [1, 2] {
        let value = sample(3 * SECOND, dev, 2);
        let output = estimator.step(value, &[reference(value.at_us, ReferenceId::Hmd)]);
        learning.reset_events(Key('A', dev as u8), &value, &output);
        assert!(estimator.pair_status(dev, ReferenceId::Hmd).is_some());
    }
    let lifecycle = |dev, event: &str, reason: &str| {
        Row::Est(Est {
            t: 4 * SECOND,
            dev,
            event: event.to_owned(),
            reference: None,
            score_mm: None,
            offset_mm: 0,
            reason: Some(reason.to_owned()),
        })
    };
    learning.before_row(&lifecycle(1, "hold", "ood"), false, &mut estimator);
    learning.before_row(&lifecycle(1, "reset", "outlier"), false, &mut estimator);
    assert_eq!(learning.start(Key('A', 1)), 2 * SECOND);
    assert!(estimator.pair_status(1, ReferenceId::Hmd).is_some());
    learning.before_row(&lifecycle(2, "reset", "reconnect"), false, &mut estimator);
    assert_eq!(learning.start(Key('A', 1)), 2 * SECOND);
    assert_eq!(learning.start(Key('A', 2)), 4 * SECOND);
    assert!(estimator.pair_status(1, ReferenceId::Hmd).is_some());
    assert!(estimator.pair_status(2, ReferenceId::Hmd).is_none());
    learning.before_row(&lifecycle(1, "hold", "still"), true, &mut estimator);
    assert_eq!(learning.start(Key('A', 1)), 4 * SECOND);
    let records = learning.finish();
    assert_eq!(
        records.iter().filter(|row| row.tracker == "A / 1").count(),
        2
    );
    assert_eq!(
        records.iter().filter(|row| row.tracker == "A / 2").count(),
        3
    );
}

#[test]
fn readiness_reports_full_empty_and_joint_again_after_calibration_epoch() {
    let params = Params {
        settle_s: 0.0,
        ready_samples: 1,
        ready_pairs: 1,
        horizon_s: [0.1, 0.2],
        ridge_ready_samples: 1,
        ridge_solve_s: 0.1,
        ..Params::default()
    };
    let mut estimator = Estimator::new(params).unwrap();
    estimator.set_method(Method::Ridge);
    estimator.set_calibrated(true, 0);
    let mut learning = Learning::default();
    learning.origin(Some(0));
    for tick in 0..40 {
        let t = tick * 100_000;
        if tick == 20 {
            estimator.reset_all(Reason::Calibration, t);
            let row = Row::SteamVr(crate::motion_record::SteamVr {
                t,
                event: crate::motion_record::SteamVrEvent::SpaceChanged,
                cause: None,
            });
            learning.before_row(&row, true, &mut estimator);
        }
        let refs = [
            reference(t, ReferenceId::Hmd),
            reference(t, ReferenceId::Left),
        ];
        let sample = sample(t, 1, 2);
        let output = estimator.step(sample, &refs);
        learning.after_pose(Key('A', 1), &sample, &output, &estimator, &refs);
    }
    let ready = learning.finish();
    assert_eq!(ready.len(), 2);
    assert_eq!(ready[0].reset_us, 0);
    assert_eq!(ready[1].reset_us, 2 * SECOND);
    for row in ready {
        for minutes in [row.full_min, row.empty_min, row.joint_min] {
            assert!(
                minutes.is_some_and(|value| (0.0..2.0 / 60.0).contains(&value)),
                "{row:?}"
            );
        }
    }
}

fn warmed_learning() -> (Estimator, Learning) {
    let params = Params {
        settle_s: 0.0,
        ready_samples: 1,
        ready_pairs: 1,
        horizon_s: [0.1, 0.2],
        ridge_ready_samples: 1,
        ridge_solve_s: 0.1,
        ..Params::default()
    };
    let mut estimator = Estimator::new(params).unwrap();
    estimator.set_method(Method::Ridge);
    estimator.set_calibrated(true, 0);
    let mut learning = Learning::default();
    learning.origin(Some(0));
    for tick in 0..40 {
        let t = tick * 100_000;
        let refs = [
            reference(t, ReferenceId::Hmd),
            reference(t, ReferenceId::Left),
        ];
        let sample = sample(t, 1, 2);
        let output = estimator.step(sample, &refs);
        learning.after_pose(Key('A', 1), &sample, &output, &estimator, &refs);
    }
    (estimator, learning)
}

#[test]
fn model_outlier_reset_starts_warmup_but_keeps_the_physical_learning_age() {
    let (estimator, mut learning) = warmed_learning();
    let t = 4 * SECOND;
    let refs = [
        reference(t, ReferenceId::Hmd),
        reference(t, ReferenceId::Left),
    ];
    let mut reset = output(t, Some(EventKind::Reset), Some(Reason::Outlier));
    reset.events[0].reference = Some(ReferenceId::Ridge);
    reset.phase = Phase::Tracking;
    learning.after_pose(Key('A', 1), &sample(t, 1, 2), &reset, &estimator, &refs);
    assert_eq!(learning.start(Key('A', 1)), 0);
    let details = IntervalDetails::new(5 * SECOND, SECOND, learning.start(Key('A', 1)), 0, 0);
    assert_eq!(details.learn_us, 5 * SECOND);
    let rows = learning.finish();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].reset_us, t);
    assert_eq!(rows[1].joint_min, Some(0.0));
    assert_eq!(rows[1].empty_min, Some(0.0));
    assert_eq!(rows[1].full_min, Some(0.0));
}

#[test]
fn silent_ridge_discard_is_observed_without_requiring_a_recorded_reset_event() {
    let (mut estimator, mut learning) = warmed_learning();
    // The public method switch discards only ridge learning and emits no
    // event, providing the same observable counter drop as a preselection
    // ridge outlier reset whose event is deliberately suppressed by LE-10.
    estimator.set_method(Method::Joint);
    estimator.set_method(Method::Ridge);
    let t = 4 * SECOND;
    let refs = [
        reference(t, ReferenceId::Hmd),
        reference(t, ReferenceId::Left),
    ];
    let sample = sample(t, 1, 2);
    let result = estimator.step(sample, &refs);
    assert!(
        !result
            .events
            .iter()
            .any(|event| event.kind == EventKind::Reset)
    );
    learning.after_pose(Key('A', 1), &sample, &result, &estimator, &refs);
    assert_eq!(learning.start(Key('A', 1)), 0);
    let rows = learning.finish();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].reset_us, t);
    assert_eq!(rows[1].joint_min, Some(0.0));
}

#[test]
fn another_trackers_reconnect_restarts_only_the_dependent_models_warmup() {
    let (mut estimator, mut learning) = warmed_learning();
    for tick in 40..43 {
        let t = tick * 100_000;
        let refs = [
            reference(t, ReferenceId::Hmd),
            reference(t, ReferenceId::Tracker(2)),
        ];
        let sample = sample(t, 1, 2);
        let result = estimator.step(sample, &refs);
        learning.after_pose(Key('A', 1), &sample, &result, &estimator, &refs);
    }
    assert!(estimator.pair_status(1, ReferenceId::Tracker(2)).is_some());
    let t = 5 * SECOND;
    learning.before_row(
        &Row::Est(crate::motion_record::Est {
            t,
            dev: 2,
            event: "reset".to_owned(),
            reference: None,
            score_mm: None,
            offset_mm: 0,
            reason: Some("reconnect".to_owned()),
        }),
        false,
        &mut estimator,
    );
    assert!(estimator.pair_status(1, ReferenceId::Tracker(2)).is_none());
    assert_eq!(learning.start(Key('A', 1)), 0);
    let rows = learning.finish();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].tracker, "A / 1");
    assert_eq!(rows[1].reset_us, t);
}
