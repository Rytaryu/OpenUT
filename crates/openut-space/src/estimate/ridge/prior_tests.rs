use super::*;

#[test]
fn prior_check_decides_on_sample_one_hundred_and_includes_exact_threshold() {
    let params = Params::default();
    let mut ridge = Ridge::new();
    ridge.prior_state = PriorState::Checking;
    let square = params.prior_check_m * params.prior_check_m;
    for sample in 1..100 {
        ridge.check_prior_square(square, &params);
        assert_eq!(ridge.prior_samples, sample);
        assert_eq!(ridge.prior_state, PriorState::Checking);
        assert!(ridge.take_prior_result().is_none());
    }
    ridge.check_prior_square(square, &params);
    assert_eq!(ridge.prior_samples, 100);
    assert_eq!(ridge.prior_state, PriorState::Accepted);
    assert_eq!(
        ridge.take_prior_result(),
        Some((true, params.prior_check_m))
    );
    assert!(ridge.take_prior_result().is_none());

    let mut ridge = Ridge::new();
    ridge.prior_state = PriorState::Checking;
    let above = f64::from_bits(params.prior_check_m.to_bits() + 1);
    for _ in 0..100 {
        ridge.check_prior_square(above * above, &params);
    }
    assert_eq!(ridge.prior_state, PriorState::Rejected);
    assert_eq!(ridge.take_prior_result(), Some((false, above)));
}

fn populate_saved(subset: &mut Subset, count: u64) {
    subset.saved_samples = count;
    let weight = count as f64;
    for i in 0..subset.saved_rhs.len() {
        for j in 0..=i {
            subset.saved_gram[packed(i, j)] = (10_000 * i + 100 * j + 1) as f64 * weight;
        }
        subset.saved_rhs[i] = [
            (3 * i + 1) as f64 * weight,
            (3 * i + 2) as f64 * weight,
            (3 * i + 3) as f64 * weight,
        ];
        subset.saved_min[i] = i as f64 - 100.0;
        subset.saved_max[i] = i as f64 + 100.0;
    }
}

#[test]
fn canonical_snapshot_and_slot_import_permute_both_gram_axes_and_all_feature_vectors() {
    let params = Params {
        prior_min_samples: 1024,
        ..Params::default()
    };
    let torso = ReferenceId::Tracker(41);
    let right = ReferenceId::Tracker(83);
    let ids = BTreeMap::from([(torso, Part::Torso), (right, Part::Right)]);
    let mask = 3 | HIP_MASK;
    let mut ridge = Ridge::new();
    ridge.slots = vec![right, torso];
    ridge.set_torso(Some(41));
    ridge.ensure_hip_subsets();
    ridge.set_parts(Some(Part::Left), ids.clone(), None, false);
    populate_saved(&mut ridge.subsets[0], 1024);
    let subset = ridge.subsets.iter_mut().find(|s| s.mask == mask).unwrap();
    populate_saved(subset, 1024);
    let original = subset.clone();

    let saved = ridge.prior_snapshot(&params).unwrap();
    assert_eq!(saved.part, Part::Left);
    assert_eq!(saved.samples, 1024);
    let canonical = saved.subsets.iter().find(|s| s.hip).unwrap();
    assert_eq!(canonical.references, vec![Part::Torso, Part::Right]);
    let canonical_to_original: Vec<_> = (0..20).chain(32..44).chain(20..32).chain(44..65).collect();
    assert_eq!(canonical.dimension(), canonical_to_original.len());
    for (i, &a) in canonical_to_original.iter().enumerate() {
        assert_eq!(canonical.rhs[i], original.saved_rhs[a].map(|v| v / 1024.0));
        assert_eq!(canonical.min[i], original.saved_min[a]);
        assert_eq!(canonical.max[i], original.saved_max[a]);
        for (j, &b) in canonical_to_original[..=i].iter().enumerate() {
            assert_eq!(
                canonical.gram[packed(i, j)],
                original.saved_gram[packed(a.max(b), a.min(b))] / 1024.0
            );
        }
    }
    assert!(
        super::super::PriorSnapshot {
            parts: vec![saved.clone()]
        }
        .validate()
        .is_ok()
    );

    for slots in [vec![torso, right], vec![right, torso]] {
        let mut next = Ridge::new();
        next.slots = slots.clone();
        next.set_torso(Some(41));
        next.set_parts(Some(Part::Left), ids.clone(), Some(saved.clone()), false);
        let imported = next.prior_models.get(&mask).unwrap();
        let expected_indices: Vec<_> = if slots[0] == torso {
            canonical_to_original.clone()
        } else {
            (0..65).collect()
        };
        for (i, &a) in expected_indices.iter().enumerate() {
            assert_eq!(imported.rhs[i], original.saved_rhs[a].map(|v| v / 1024.0));
            assert_eq!(imported.min[i], original.saved_min[a]);
            assert_eq!(imported.max[i], original.saved_max[a]);
            for (j, &b) in expected_indices[..=i].iter().enumerate() {
                assert_eq!(
                    imported.gram[packed(i, j)],
                    original.saved_gram[packed(a.max(b), a.min(b))] / 1024.0
                );
            }
        }
    }
}

#[test]
fn reassignment_clears_all_saved_sums_and_only_discards_mixed_coefficients() {
    let params = Params::default();
    let mut ridge = Ridge::new();
    for subset in &mut ridge.subsets {
        populate_saved(subset, 1024);
        subset.samples = 599;
        subset.weight = 550.0;
        subset.coefficients = Some(Arc::new(vec![[0.25; 3]; dimension(subset.mask)]));
        subset.solve_us = Some(5);
        subset.residual.add(0.04, 1, 600.0);
        subset.model_error[0].add(0.16, 1, 600.0);
        subset.model_error[1].add(0.09, 1, 600.0);
    }
    ridge.subsets[1].mixed = true;
    assert!(ridge.subsets[1].ready(&params));
    let unchanged = ridge.subsets[0].clone();
    let discarded = ridge.subsets[1].clone();
    ridge.set_parts(None, BTreeMap::new(), None, true);
    for subset in &ridge.subsets {
        assert_eq!(subset.saved_samples, 0);
        assert!(subset.saved_gram.iter().all(|&v| v == 0.0));
        assert!(subset.saved_rhs.iter().flatten().all(|&v| v == 0.0));
        assert!(subset.saved_min.iter().all(|&v| v == f64::INFINITY));
        assert!(subset.saved_max.iter().all(|&v| v == f64::NEG_INFINITY));
    }
    assert_eq!(ridge.subsets[0].coefficients, unchanged.coefficients);
    assert_eq!(ridge.subsets[0].solve_us, unchanged.solve_us);
    assert_eq!(ridge.subsets[0].samples, unchanged.samples);
    assert_eq!(ridge.subsets[0].weight, unchanged.weight);
    assert_eq!(ridge.subsets[0].sigma(), unchanged.sigma());
    assert_eq!(ridge.subsets[0].score(), unchanged.score());
    assert!(ridge.subsets[1].coefficients.is_none());
    assert!(ridge.subsets[1].solve_us.is_none());
    assert!(!ridge.subsets[1].mixed);
    assert!(!ridge.subsets[1].ready(&params));
    assert_eq!(ridge.subsets[1].samples, discarded.samples);
    assert_eq!(ridge.subsets[1].weight, discarded.weight);
    assert_eq!(ridge.subsets[1].gram, discarded.gram);
    assert_eq!(ridge.subsets[1].rhs, discarded.rhs);
    assert_eq!(ridge.subsets[1].sigma(), discarded.sigma());
    assert_eq!(ridge.subsets[1].score(), discarded.score());
}

fn early() -> Params {
    Params {
        prior_early: 1.0,
        ..Params::default()
    }
}

#[test]
fn an_early_prior_is_judged_by_the_median_of_three_hundred_errors() {
    let params = early();
    let above = f64::from_bits(0.20_f64.to_bits() + 1);
    // The error of one half decides, whatever the other half is.
    for (errors, accepted, median) in [
        ([0.20, 0.20], true, 0.20),
        ([above, above], false, above),
        ([0.125, 0.25], true, 0.1875),
        ([0.0, 0.5], false, 0.25),
    ] {
        let mut ridge = Ridge::new();
        ridge.prior_state = PriorState::Checking;
        ridge.subsets[1].mixed = true;
        ridge.subsets[1].coefficients = Some(Arc::new(vec![[0.0; 3]; dimension(1)]));
        for sample in 0..300 {
            assert_eq!(ridge.prior_state, PriorState::Checking);
            assert_eq!(ridge.prior_status().error_m, None);
            assert_eq!(ridge.prior_samples, sample);
            ridge.watch_prior_error(errors[sample as usize % 2], &params);
        }
        let state = if accepted {
            PriorState::Accepted
        } else {
            PriorState::Rejected
        };
        assert_eq!(ridge.prior_state, state);
        assert_eq!(ridge.prior_status().error_m, Some(median));
        assert_eq!(ridge.take_prior_result(), Some((accepted, median)));
        assert_eq!(ridge.subsets[1].mixed, accepted);
        assert_eq!(ridge.subsets[1].coefficients.is_some(), accepted);
    }
    // An outlying minority does not remove a good prior.
    let mut ridge = Ridge::new();
    ridge.prior_state = PriorState::Checking;
    for sample in 0..300 {
        ridge.watch_prior_error(if sample < 149 { 5.0 } else { 0.05 }, &params);
    }
    assert_eq!(ridge.prior_state, PriorState::Accepted);
}

/// One tracker which moves with the HMD, and its record of an earlier session
/// where it was worn `metres` away.
fn rigid(at_us: u64) -> (TrackerSample, BTreeMap<ReferenceId, Reference>) {
    let t = at_us as f64 / 1e6;
    let hmd = Reference {
        id: ReferenceId::Hmd,
        at_us,
        position: Vec3::new((t * 0.2).sin(), 1.5 + 0.1 * (t * 0.7).sin(), 0.0),
        rotation: Quat::yaw(0.5 * (t * 0.3).sin()),
        valid: true,
        worn: Some(true),
    };
    let sample = TrackerSample {
        dev: 1,
        at_us,
        status: 2,
        position: hmd.position + hmd.rotation.rotate(Vec3::new(0.1, -0.8, 0.0)),
        rotation: hmd.rotation,
        velocity: Vec3::ZERO,
        state: 0,
    };
    (sample, BTreeMap::from([(hmd.id, hmd)]))
}

fn record(metres: f64) -> PartPrior {
    let params = Params {
        prior_min_samples: 600,
        ..Params::default()
    };
    let mut ridge = Ridge::new();
    ridge.set_parts(Some(Part::Torso), BTreeMap::new(), None, false);
    for tick in 0..900 {
        let (mut sample, refs) = rigid(tick * 100_000);
        sample.position = sample.position
            + refs[&ReferenceId::Hmd]
                .rotation
                .rotate(Vec3::new(metres, 0.0, 0.0));
        let frame = ridge.frame(&sample, &refs, &params).unwrap();
        ridge.observe(&frame, &sample, None, &params);
    }
    ridge.prior_snapshot(&params).unwrap()
}

fn with_record(source: Option<PartPrior>) -> Ridge {
    let mut ridge = Ridge::new();
    ridge.set_parts(Some(Part::Torso), BTreeMap::new(), source, false);
    ridge
}

fn feed(ridge: &mut Ridge, tick: u64, params: &Params) -> Observation {
    let (sample, refs) = rigid(1_000_000_000 + tick * 100_000);
    let frame = ridge.frame(&sample, &refs, params).unwrap();
    ridge.observe(&frame, &sample, None, params)
}

#[test]
fn an_early_prior_is_used_at_once_and_removed_like_an_unusable_one() {
    // 0.3 m is learned as usual, and 0.8 m makes every pose an outlier.
    for (metres, keep) in [(0.05, 0.0), (0.3, 0.0), (0.8, 0.0), (0.8, 1.0)] {
        let params = Params {
            outlier_keep: keep,
            ..early()
        };
        let mut ridge = with_record(Some(record(metres)));
        feed(&mut ridge, 0, &params);
        assert!(ridge.uses_prior(0) && ridge.subsets[0].ready(&params));
        // The first pose solves the record alone, and the next ones judge it.
        for tick in 1..300 {
            feed(&mut ridge, tick, &params);
            assert_eq!(ridge.prior_state, PriorState::Checking, "{metres} {tick}");
        }
        let mut forgotten = ridge.clone();
        if metres == 0.05 {
            feed(&mut ridge, 300, &params);
            assert_eq!(ridge.prior_state, PriorState::Accepted);
            assert!(ridge.uses_prior(0));
            continue;
        }
        let mut last = 0;
        for tick in 300..400 {
            if ridge.prior_state == PriorState::Checking {
                forgotten = ridge.clone();
                feed(&mut ridge, tick, &params);
                last = tick;
            }
        }
        assert_eq!(ridge.prior_state, PriorState::Rejected);
        assert_eq!(ridge.prior_samples, 300);
        let median = ridge.prior_median.unwrap();
        assert!((median - metres).abs() < 0.01, "{median}");
        // The same as losing the parts before this pose.
        forgotten.set_parts(Some(Part::Torso), BTreeMap::new(), None, false);
        feed(&mut forgotten, last, &params);
        assert_eq!(
            format!("{:?}", ridge.subsets),
            format!("{:?}", forgotten.subsets)
        );
        assert_eq!((ridge.min, ridge.max), (forgotten.min, forgotten.max));
        assert!(!ridge.uses_prior(0));
        // It stays away even when a run of outliers discards the models.
        for tick in 400..1100 {
            feed(&mut ridge, tick, &params);
        }
        ridge.reset_outlying(&params);
        for tick in 1100..1800 {
            feed(&mut ridge, tick, &params);
            assert!(!ridge.uses_prior(0));
            assert_eq!(ridge.prior_state, PriorState::Rejected);
        }
        assert!(ridge.subsets[0].ready(&params));
    }
}

#[test]
fn an_early_prior_which_cannot_be_solved_leaves_the_session_alone() {
    let mut broken = record(0.05);
    for subset in &mut broken.subsets {
        for (i, value) in subset.gram.iter_mut().enumerate() {
            *value = if i == 0 { -4.0 } else { 0.0 };
        }
    }
    let params = early();
    let (mut ridge, mut none) = (with_record(Some(broken)), with_record(None));
    for tick in 0..900 {
        feed(&mut ridge, tick, &params);
        feed(&mut none, tick, &params);
        assert!(!ridge.uses_prior(0));
    }
    assert!(ridge.subsets[0].ready(&params));
    assert_eq!(ridge.subsets[0].samples, none.subsets[0].samples);
    assert_eq!(ridge.prior_state, PriorState::Checking);
}
