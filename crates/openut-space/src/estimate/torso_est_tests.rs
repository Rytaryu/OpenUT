use super::super::ridge::leg_body as body;
use super::*;

fn trained() -> Estimator {
    static TRAINED: std::sync::OnceLock<Estimator> = std::sync::OnceLock::new();
    TRAINED
        .get_or_init(|| {
            let params = Params {
                ood_mix: 2.0,
                torso_est: 1.0,
                part_votes: 1,
                settle_s: 0.0,
                ridge_ready_samples: 20,
                ready_samples: 20,
                ready_pairs: 1,
                fit_watch: 1.0,
                prior_min_samples: 100,
                ref_guard_jump_m: 10.0,
                outlier_m: 10.0,
                turn_torso_deg: 0.0,
                turn_foot_deg: 0.0,
                turn_undecided_deg: 0.0,
                ..Params::default()
            };
            let mut e = Estimator::new(params).unwrap();
            e.set_method(Method::Ridge);
            e.set_gate(Gate::Turn);
            e.set_calibrated(true, 0);
            for tick in 0..1100 {
                let b = body::body(tick * 100_000);
                for sample in b.samples {
                    e.step(sample, &b.references_for(sample.dev, &[]));
                }
            }
            assert_eq!(e.known_torso(), Some(body::WAIST));
            assert!(e.trackers[&body::WAIST].mix.ready());
            e
        })
        .clone()
}
fn loss(at_us: u64) -> (TrackerSample, Reference) {
    let b = body::body(at_us);
    let mut s = b.samples[0];
    s.status = 4;
    s.state = 1;
    (s, b.references[0])
}
fn foot(at_us: u64) -> TrackerSample {
    let mut s = body::body(at_us).samples[1];
    s.status = 4;
    s.state = 1;
    s
}
fn bits(p: Vec3) -> [u64; 3] {
    [p.x, p.y, p.z].map(f64::to_bits)
}
#[test]
fn three_losses_use_the_sent_torso_and_raw_rotation_in_the_same_ridge_features() {
    let mut e = trained();
    let (s, h) = loss(110_000_000);
    let output = e.step(s, &[h]);
    let estimated = e.trackers[&s.dev].estimated_torso.unwrap();
    assert_eq!(bits(estimated.position), bits(output.position));
    assert_eq!(estimated.rotation, s.rotation);
    assert!(estimated.variance.is_finite());
    for mut s in body::body(110_000_000).samples.into_iter().skip(1) {
        s.status = 4;
        s.state = 1;
        let refs = BTreeMap::from([(h.id, h)]);
        let ridge = e.trackers[&s.dev].ridge.as_ref().unwrap();
        let frame = ridge
            .estimated_frame(&s, &refs, estimated, &e.params)
            .unwrap();
        let mut manual = refs.clone();
        manual.insert(
            ReferenceId::Tracker(estimated.dev),
            Reference {
                id: ReferenceId::Tracker(estimated.dev),
                at_us: estimated.at_us,
                position: output.position,
                rotation: estimated.rotation,
                valid: true,
                worn: None,
            },
        );
        let mut ridge_copy = ridge.clone();
        let manual_frame = ridge_copy.frame(&s, &manual, &e.params).unwrap();
        let model = ridge.mix_candidate(&frame, &e.params).unwrap();
        assert_eq!(
            bits(model.predict(&frame).unwrap()),
            bits(model.predict(&manual_frame).unwrap())
        );
        e.step(s, &[h]);
        assert!(e.mix_diagnostics(s.dev).is_some());
    }
}
#[test]
fn torso_pose_age_disconnect_and_runaway_stop_independently_exclude_the_input() {
    for case in [
        "fresh",
        "boundary",
        "stale",
        "future",
        "disconnect",
        "stop",
        "missing_orientation",
        "unready",
        "missing_hmd",
        "state3",
    ] {
        let mut e = trained();
        let (mut s, h) = loss(110_000_000);
        e.step(s, &[h]);
        assert!(e.trackers[&s.dev].estimated_torso.is_some());
        let age = match case {
            "boundary" => 100_000,
            "stale" => 100_001,
            "future" => 0,
            _ => 1,
        };
        match case {
            "disconnect" => {
                e.disconnect_tracker(s.dev, s.at_us);
            }
            "stop" => {
                e.trackers.get_mut(&s.dev).unwrap().stop =
                    Some(Stop::new(Reason::Residual, s.at_us));
            }
            "missing_orientation" => {
                s.at_us += 1;
                s.rotation = Quat::new(0.0, 0.0, 0.0, 0.0);
                e.prepare(s, &[h]);
            }
            "missing_hmd" => {
                s.at_us += 1;
                e.prepare(s, &[]);
            }
            "state3" => {
                s.at_us += 1;
                s.status = 3;
                e.prepare(s, &[h]);
            }
            "unready" => {
                e.trackers.get_mut(&s.dev).unwrap().mix.pairs = 299;
                e.step(s, &[h]);
            }
            "future" => {
                e.trackers
                    .get_mut(&s.dev)
                    .unwrap()
                    .estimated_torso
                    .as_mut()
                    .unwrap()
                    .at_us += 1;
            }
            _ => {}
        }
        let sample = foot(110_000_000 + age);
        let mut h = h;
        h.at_us = sample.at_us;
        e.prepare(sample, &[h]);
        let mask = e.trackers[&sample.dev].ridge_available_mask.unwrap();
        let slots = &e.trackers[&sample.dev]
            .ridge
            .as_ref()
            .unwrap()
            .status(&e.params)
            .slots;
        let includes_torso = slots
            .iter()
            .position(|id| *id == ReferenceId::Tracker(body::WAIST))
            .is_some_and(|slot| mask & (1 << slot) != 0);
        assert_eq!(
            includes_torso,
            matches!(case, "fresh" | "boundary"),
            "{case}"
        );
    }
}
#[test]
fn a_still_torso_uses_hold_variance_before_its_turn_threshold() {
    let mut e = trained();
    e.params.turn_torso_deg = 180.0;
    let (s, h) = loss(110_000_000);
    let out = e.step(s, &[h]);
    assert_eq!(out.phase, Phase::Holding);
    let cache = e.trackers[&s.dev].estimated_torso.unwrap();
    let refs = BTreeMap::from([(h.id, h)]);
    let expected = e.trackers[&s.dev].mix.holding_variance(&s, &refs).unwrap();
    assert_eq!(cache.variance.to_bits(), expected.to_bits());
    assert_eq!(bits(cache.position), bits(out.position));
}
#[test]
fn estimated_torso_never_reaches_tracked_foot_learning_scores_parts_fit_or_saved_sums() {
    let mut actual = trained();
    let mut control = actual.clone();
    control.params.torso_est = 0.0;
    for tick in 1100..1120 {
        let b = body::body(tick * 100_000);
        for mut sample in b.samples {
            if sample.dev == body::WAIST {
                sample.status = 4;
                sample.state = 1;
            }
            let refs = b.references_for(sample.dev, &[body::WAIST]);
            let a = actual.step(sample, &refs);
            let c = control.step(sample, &refs);
            if sample.dev != body::WAIST {
                assert_output_bits(&a, &c);
                assert!(
                    format!("{:?}", actual.trackers[&sample.dev].ridge)
                        == format!("{:?}", control.trackers[&sample.dev].ridge),
                    "all learned sums and scores must match"
                );
            }
        }
        assert_eq!(actual.parts.status(), control.parts.status());
        assert_eq!(actual.take_part_events(), control.take_part_events());
        assert_eq!(actual.take_fit_events(), control.take_fit_events());
        assert_eq!(actual.take_prior_events(), control.take_prior_events());
        for dev in [body::LEFT_ANKLE, body::RIGHT_ANKLE] {
            assert!(
                format!("{:?}", actual.trackers[&dev].pairs)
                    == format!("{:?}", control.trackers[&dev].pairs),
                "joint scores must match"
            );
            assert_eq!(actual.fit_saved_counts(dev), control.fit_saved_counts(dev));
            assert_eq!(
                actual.fit_cohort_counts(dev),
                control.fit_cohort_counts(dev)
            );
        }
        assert!(
            format!("{:?}", actual.fit) == format!("{:?}", control.fit),
            "fit candidates must match"
        );
        assert!(
            format!("{:?}", actual.prior_snapshot()) == format!("{:?}", control.prior_snapshot()),
            "saved sums must match"
        );
    }
}
#[test]
fn another_estimated_foot_is_never_added_as_a_reference() {
    let mut e = trained();
    let (s, h) = loss(110_000_000);
    e.step(s, &[h]);
    let other = body::RIGHT_ANKLE;
    e.trackers.get_mut(&other).unwrap().estimated_torso = Some(ridge::EstimatedTorso {
        dev: other,
        at_us: s.at_us,
        position: Vec3::new(100.0, 100.0, 100.0),
        rotation: Quat::IDENTITY,
        variance: 0.0,
    });
    let sample = foot(s.at_us);
    e.prepare(sample, &[h]);
    let t = &e.trackers[&sample.dev];
    let status = t.ridge.as_ref().unwrap().status(&e.params);
    let other_bit = 1
        << status
            .slots
            .iter()
            .position(|id| *id == ReferenceId::Tracker(other))
            .unwrap();
    assert_eq!(t.ridge_available_mask.unwrap() & other_bit, 0);
}
#[test]
fn omitted_and_explicit_zero_do_not_cache_torso_or_change_outputs_and_saved_state() {
    let mut a = trained();
    a.params.torso_est = 0.0;
    let mut b = a.clone();
    b.params.set("torso_est", "0").unwrap();
    for tick in 1100..1110 {
        let body = body::body(tick * 100_000);
        for mut sample in body.samples {
            sample.status = 4;
            sample.state = 1;
            assert_output_bits(
                &a.step(sample, &[body.references[0]]),
                &b.step(sample, &[body.references[0]]),
            );
            assert!(a.trackers[&sample.dev].estimated_torso.is_none());
            assert!(b.trackers[&sample.dev].estimated_torso.is_none());
        }
    }
    assert!(format!("{:?}", a.prior_snapshot()) == format!("{:?}", b.prior_snapshot()));
}

fn assert_output_bits(a: &EstimateOutput, b: &EstimateOutput) {
    assert_eq!(bits(a.position), bits(b.position));
    assert_eq!(bits(a.velocity), bits(b.velocity));
    assert_eq!(a.rotation, b.rotation);
    assert_eq!(a.state, b.state);
    assert_eq!(a.phase, b.phase);
    assert_eq!(a.events, b.events);
    assert_eq!(a.clamped, b.clamped);
}

#[test]
fn score_gate_ignores_estimated_torso_including_cache_updates() {
    let mut actual = trained();
    actual.set_gate(Gate::Score);
    let mut control = actual.clone();
    control.params.torso_est = 0.0;
    for tick in 1100..1110 {
        let b = body::body(tick * 100_000);
        for mut sample in b.samples {
            sample.status = 4;
            sample.state = 1;
            assert_output_bits(
                &actual.step(sample, &[b.references[0]]),
                &control.step(sample, &[b.references[0]]),
            );
            assert!(actual.trackers[&sample.dev].estimated_torso.is_none());
        }
    }
}

#[test]
fn an_unready_foot_keeps_the_legacy_path_even_when_the_torso_is_ready() {
    let mut actual = trained();
    let (s, h) = loss(110_000_000);
    actual.step(s, &[h]);
    assert!(actual.trackers[&s.dev].estimated_torso.is_some());
    let sample = foot(s.at_us);
    actual.trackers.get_mut(&sample.dev).unwrap().mix.pairs = 299;
    let mut control = actual.clone();
    control.params.torso_est = 0.0;
    assert_output_bits(&actual.step(sample, &[h]), &control.step(sample, &[h]));
    let t = &actual.trackers[&sample.dev];
    let status = t.ridge.as_ref().unwrap().status(&actual.params);
    let slot = status
        .slots
        .iter()
        .position(|id| *id == ReferenceId::Tracker(body::WAIST))
        .unwrap();
    assert_eq!(t.ridge_available_mask.unwrap() & (1 << slot), 0);
}
#[test]
fn a_legacy_joint_fallback_is_not_given_the_holding_position_uncertainty() {
    let mut e = trained();
    e.params.ridge_ready_samples = u64::MAX;
    e.params.use_max_m = 10.0;
    let (s, h) = loss(110_000_000);
    let out = e.step(s, &[h]);
    assert_eq!(out.phase, Phase::Estimating);
    assert!(
        e.trackers[&s.dev].active.is_some(),
        "exercise the actual joint fallback"
    );
    assert!(e.trackers[&s.dev].mix.active.is_none());
    assert!(e.trackers[&s.dev].estimated_torso.is_none());
}

#[test]
fn unmixed_and_range_mixed_torsos_report_only_supported_loss_variance() {
    for mode in [0.0, 1.0] {
        let mut e = trained();
        e.params.ood_mix = mode;
        let (s, h) = loss(110_000_000);
        let mut still = e.clone();
        still.params.turn_torso_deg = 180.0;
        still.trackers.get_mut(&s.dev).unwrap().mix.pairs = 299;
        assert_eq!(still.step(s, &[h]).phase, Phase::Holding);
        assert!(still.loss_diagnostics(s.dev).is_none());
        assert!(still.trackers[&s.dev].estimated_torso.is_none());

        let out = e.step(s, &[h]);
        let torso = e.trackers[&s.dev].estimated_torso.unwrap();
        assert_eq!(bits(torso.position), bits(out.position), "mode {mode}");
        let diagnostics = e.loss_diagnostics(s.dev).unwrap();
        assert_eq!(diagnostics.sigma_m, Some(torso.variance.sqrt()));

        // Both feet are lost. Neither is supplied as a reference to the other.
        for mut s in body::body(110_000_000).samples.into_iter().skip(1) {
            s.status = 4;
            s.state = 1;
            e.step(s, &[h]);
            let tracker = &e.trackers[&s.dev];
            let slots = tracker.ridge.as_ref().unwrap().status(&e.params).slots;
            let mask = tracker.ridge_available_mask.unwrap();
            for (i, id) in slots.iter().enumerate() {
                assert_eq!(mask & (1 << i) != 0, *id == ReferenceId::Tracker(torso.dev));
            }
        }
    }
}
