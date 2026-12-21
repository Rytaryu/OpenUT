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
