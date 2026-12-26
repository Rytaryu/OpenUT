use super::*;

fn estimator(enabled: bool) -> Estimator {
    let params = Params {
        fit_watch: f64::from(enabled),
        settle_s: 0.0,
        outlier_m: 10.0,
        ref_guard_jump_m: 10.0,
        prior_min_samples: 100,
        ridge_ready_samples: 10,
        ..Params::default()
    };
    let mut estimator = Estimator::new(params).unwrap();
    estimator.set_method(Method::Ridge);
    estimator.set_calibrated(true, 0);
    estimator
}
fn body(
    tick: u64,
    seated: bool,
    changed: Option<Part>,
    swapped: bool,
) -> (Vec<TrackerSample>, Vec<Reference>) {
    let at_us = tick * 100_000;
    let mut positions = [
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(-0.15, 0.1, 0.0),
        Vec3::new(0.15, 0.1, 0.0),
    ];
    if seated {
        positions[0].y = 0.65;
        positions[0].z = 0.5;
    }
    if let Some(part) = changed {
        positions[if part == Part::Torso { 0 } else { 1 }].y -=
            if part == Part::Torso { 0.2 } else { 0.05 };
    }
    if swapped {
        positions.swap(1, 2);
    }
    let samples: Vec<_> = positions
        .into_iter()
        .enumerate()
        .map(|(i, position)| TrackerSample {
            dev: i as u32 + 1,
            at_us,
            status: 2,
            position,
            rotation: Quat::IDENTITY,
            velocity: Vec3::ZERO,
            state: 0,
        })
        .collect();
    let mut refs = vec![Reference {
        id: ReferenceId::Hmd,
        at_us,
        position: Vec3::new(0.0, if seated { 1.1 } else { 1.7 }, 0.0),
        rotation: Quat::IDENTITY,
        valid: true,
        worn: Some(true),
    }];
    refs.extend(samples.iter().map(|s| Reference {
        id: ReferenceId::Tracker(s.dev),
        at_us,
        position: s.position,
        rotation: s.rotation,
        valid: true,
        worn: None,
    }));
    (samples, refs)
}
fn same_output(a: &EstimateOutput, b: &EstimateOutput) {
    let bits = |p: Vec3| [p.x, p.y, p.z].map(f64::to_bits);
    assert_eq!(bits(a.position), bits(b.position));
    assert_eq!(bits(a.velocity), bits(b.velocity));
    assert_eq!(a.state, b.state);
    assert_eq!(a.events, b.events);
    assert_eq!(a.rotation, b.rotation);
}

#[test]
fn chest_and_ankle_refits_after_five_minutes_seated_only_change_learning_after_fifth_standing_sample()
 {
    for changed in [Part::Torso, Part::Left] {
        let mut actual = estimator(true);
        let mut legacy = estimator(false);
        let mut detected = None;
        for tick in 0..4000 {
            let seated = (600..3600).contains(&tick);
            let (samples, refs) = body(tick, seated, (tick >= 600).then_some(changed), false);
            for sample in samples {
                let a = actual.step(sample, &refs);
                let b = legacy.step(sample, &refs);
                if detected.is_none() {
                    same_output(&a, &b);
                }
                let events = actual.take_fit_events();
                for event in events
                    .into_iter()
                    .filter(|e| e.kind == super::super::FitEventKind::Refit)
                {
                    assert_eq!(event.part, changed);
                    assert!(tick >= 3800, "must await five standing candidates");
                    detected = Some(event.at_us);
                }
                if let Some(status) = actual.ridge_status(sample.dev) {
                    assert!(status.last_solves <= 2);
                }
            }
            if tick == 3599 {
                assert_eq!(actual.fit_status(changed).refits, 0);
            }
        }
        assert!(detected.is_some());
        assert_eq!(actual.fit_status(changed).refits, 1);
        assert_eq!(
            actual
                .fit_status(if changed == Part::Torso {
                    Part::Left
                } else {
                    Part::Torso
                })
                .refits,
            0
        );
    }
}

#[test]
fn assignment_vote_disagreement_prevents_refit_then_54_of_60_swap_discards_both_feet() {
    let mut actual = estimator(true);
    for tick in 0..600 {
        let (samples, refs) = body(tick, false, None, false);
        for sample in samples {
            actual.step(sample, &refs);
        }
    }
    let original = actual.parts_status();
    assert_eq!((original.left, original.right), (Some(2), Some(3)));
    assert_eq!(actual.fit_status(Part::Left).created, 1);
    assert!(
        actual.trackers[&2]
            .ridge
            .as_ref()
            .unwrap()
            .status(&actual.params)
            .subsets
            .iter()
            .any(|s| s.samples > 100)
    );
    for tick in 600..1130 {
        let (samples, refs) = body(tick, false, None, true);
        for sample in samples {
            actual.step(sample, &refs);
        }
    }
    assert_eq!(actual.parts_status().left, Some(2));
    assert_eq!(actual.fit_status(Part::Left).refits, 0);
    let (samples, refs) = body(1130, false, None, true);
    actual.step(samples[0], &refs);
    assert_eq!(
        (actual.parts_status().left, actual.parts_status().right),
        (Some(3), Some(2))
    );
    for dev in [2, 3] {
        assert!(actual.trackers[&dev].pairs.is_empty());
        assert!(
            actual.trackers[&dev]
                .ridge
                .as_ref()
                .unwrap()
                .status(&actual.params)
                .subsets
                .iter()
                .all(|s| s.samples == 0)
        );
    }
    assert_eq!(actual.fit_status(Part::Left).created, 0);
    assert_eq!(actual.fit_status(Part::Right).created, 0);
    assert_eq!(actual.fit_status(Part::Torso).created, 1);
}

#[test]
fn four_refit_timelines_never_save_pre_and_post_fit_samples_in_the_same_record() {
    for timeline in [
        "seated_start",
        "low_baseline",
        "lying",
        "initial_candidates",
    ] {
        let mut actual = estimator(true);
        actual.params.sample_hz = 1.0;
        actual.params.part_votes = 1;
        actual.params.fit_gap_s = 1.0;
        actual.params.prior_min_samples = 5;
        actual.params.ridge_ready_samples = 1;
        let mut saved = 0;
        for tick in 0..800 {
            let seated = (timeline == "seated_start" && tick < 200)
                || (timeline == "lying" && (200..400).contains(&tick));
            let changed = match timeline {
                "initial_candidates" => tick >= 30,
                "seated_start" => tick >= 100,
                _ => tick >= 200,
            };
            let (mut samples, mut refs) = body(tick, seated, changed.then_some(Part::Torso), false);
            if timeline == "low_baseline" && tick < 400 {
                samples[0].position.y = if changed { 0.6 } else { 0.8 };
                refs[0].position.y = 1.3;
                refs[1].position = samples[0].position;
            }
            for sample in samples {
                actual.step(sample, &refs);
            }
            if tick % 10 != 0 {
                continue;
            }
            let snapshot = actual.prior_snapshot();
            snapshot.validate().unwrap();
            for part in snapshot.parts {
                for subset in part.subsets {
                    let fit = subset.fit.unwrap();
                    // Only the torso is refitted. Unchanged feet may correctly
                    // learn lying poses; the torso target and each torso input
                    // must instead belong wholly to one verified fit.
                    if part.part == Part::Torso {
                        assert!(
                            (subset.rhs[0][1] - (fit.target.height_m - fit.target.hmd_height_m))
                                .abs()
                                < 1e-10,
                            "{timeline} torso target"
                        );
                    }
                    if let Some(index) = subset.references.iter().position(|p| *p == Part::Torso) {
                        let torso = &fit
                            .references
                            .iter()
                            .find(|(p, _)| *p == Part::Torso)
                            .unwrap()
                            .1;
                        let feature = 20 + 12 * index + 1;
                        assert!(
                            (subset.gram[feature * (feature + 1) / 2]
                                - (torso.height_m - torso.hmd_height_m))
                                .abs()
                                < 1e-10,
                            "{timeline} torso reference"
                        );
                    }
                    assert!(subset.samples >= 1);
                    saved += 1;
                }
            }
            if timeline == "seated_start" && tick < 200 {
                assert_eq!(saved, 0);
            }
        }
        assert!(saved > 0, "{timeline}");
    }
}

#[test]
fn baseline_rejection_survives_model_recreation_and_only_classifier_reset_restores_startup_input() {
    let configure = || {
        let mut e = estimator(true);
        e.params.sample_hz = 1.0;
        e.params.part_votes = 1;
        e.params.fit_gap_s = 1.0;
        e.params.fit_votes = 1;
        e.params.prior_min_samples = 5;
        e.params.ridge_ready_samples = 1;
        e.params.prior_check_samples = 1;
        e.params.prior_check_m = 10.0;
        e
    };
    let mut first = configure();
    for tick in 0..200 {
        let (samples, refs) = body(tick, false, None, false);
        for sample in samples {
            first.step(sample, &refs);
        }
    }
    let source = first.prior_snapshot();
    source.validate().unwrap();
    assert_eq!(source.parts.len(), 3);
    let mut current = configure();
    current.params.fit_votes = 5;
    current.set_prior(source.clone()).unwrap();
    let mut accepted_before_baseline = false;
    for tick in 0..200 {
        let (samples, refs) = body(tick, false, Some(Part::Torso), false);
        for sample in samples {
            current.step(sample, &refs);
            accepted_before_baseline |=
                current.prior_status(1).state == super::super::PriorState::Accepted;
        }
    }
    assert!(accepted_before_baseline);
    assert!(!current.prior.parts.iter().any(|p| p.part == Part::Torso));
    assert!(
        current
            .prior
            .parts
            .iter()
            .flat_map(|p| &p.subsets)
            .all(|s| !s.references.contains(&Part::Torso))
    );
    // Exercise lazy model recreation without a classifier reset. The public
    // reset_tracker also resets the classifier, which intentionally permits
    // the original startup input again.
    reset(
        current.trackers.get_mut(&1).unwrap(),
        1,
        Reason::Outlier,
        20_000_000,
    );
    let (samples, refs) = body(201, false, Some(Part::Torso), false);
    current.step(samples[0], &refs);
    assert_eq!(
        current.prior_status(1).state,
        super::super::PriorState::Absent
    );
    current.reset_parts(20_200_000);
    assert_eq!(current.prior, source);
}
