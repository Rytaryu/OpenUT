use super::super::{FitBaseline, FitSignature, PartStatus};
use super::*;

fn baseline(height: f64) -> FitBaseline {
    FitBaseline {
        height_m: height,
        hmd_height_m: 1.7,
        up: Vec3::new(0.0, 1.0, 0.0),
        forward: Vec3::new(0.0, 0.0, -1.0),
        scatter: [0.0; 3],
        samples: 5,
    }
}
fn signature(height: f64, references: &[Part]) -> FitSignature {
    FitSignature {
        target: baseline(height),
        context: [Part::Torso, Part::Left, Part::Right]
            .into_iter()
            .map(|p| (p, baseline(if p == Part::Torso { height } else { 0.1 })))
            .collect(),
        references: references.iter().map(|p| (*p, baseline(0.1))).collect(),
    }
}
fn fill(subset: &mut Subset, count: u64, value: f64) {
    for _ in 0..count {
        subset.save(vec![value; subset.rhs.len()], [value, 0.0, 0.0]);
    }
}
fn ridge(params: &Params, height: f64) -> Ridge {
    let mut ridge = Ridge::new();
    ridge.set_parts(Some(Part::Torso), BTreeMap::new(), None, false);
    fill(&mut ridge.subsets[0], params.prior_min_samples, 1.0);
    ridge.subsets[0].saved_fit = Some(signature(height, &[]));
    ridge
}

#[test]
fn uniform_weight_cap_preserves_no_prior_coefficients_and_zero_discards_old_weight() {
    for keep in [600.0, 0.0] {
        let mut subset = Subset::new(0);
        subset.weight = 18_000.0;
        for i in 0..BASE {
            subset.gram[packed(i, i)] = 18_000.0 * (i + 1) as f64;
            subset.rhs[i] = [i as f64 * 18_000.0, -1800.0, 3600.0];
        }
        let params = Params::default();
        assert!(subset.solve(0, &params, None));
        let before = subset.coefficients.clone().unwrap();
        subset.cap_weight(keep);
        assert_eq!(subset.weight, keep);
        assert!(
            subset
                .gram
                .iter()
                .chain(subset.rhs.iter().flatten())
                .all(|v| v.is_finite())
        );
        if keep == 0.0 {
            assert!(
                subset
                    .gram
                    .iter()
                    .chain(subset.rhs.iter().flatten())
                    .all(|v| *v == 0.0)
            );
        } else {
            assert!(subset.solve(1, &params, None));
            for (a, b) in subset
                .coefficients
                .as_ref()
                .unwrap()
                .iter()
                .flatten()
                .zip(before.iter().flatten())
            {
                assert!((a - b).abs() <= 1e-9);
            }
        }
    }
}

#[test]
fn pending_never_saves_and_closed_confirmed_cohort_keeps_its_original_signature() {
    let params = Params {
        fit_watch: 1.0,
        prior_min_samples: 10,
        ridge_ready_samples: 1,
        ..Params::default()
    };
    for confirmed in [false, true] {
        let mut ridge = Ridge::new();
        ridge.set_parts(Some(Part::Torso), BTreeMap::new(), None, false);
        fill(&mut ridge.subsets[0], 11, 99.0);
        ridge.subsets[0].pending_fit = Some(ridge.subsets[0].saved());
        ridge.subsets[0].clear_saved();
        assert!(ridge.prior_snapshot(&params).is_none());
        if confirmed {
            ridge.subsets[0].confirm_fit(signature(1.0, &[]));
        }
        ridge.fit_change(Part::Torso, true, &params);
        assert_eq!(ridge.fit_counts(), (0, 0));
        let old = ridge.prior_snapshot(&params);
        assert_eq!(old.is_some(), confirmed);
        if let Some(old) = &old {
            assert_eq!(old.subsets[0].fit.as_ref().unwrap().target.height_m, 1.0);
        }
        // The new cohort has a different target and never inherits even one
        // sample from the discarded pending or sealed sufficient statistics.
        fill(&mut ridge.subsets[0], 12, 2.0);
        ridge.subsets[0].pending_fit = Some(ridge.subsets[0].saved());
        ridge.subsets[0].clear_saved();
        assert_eq!(ridge.prior_snapshot(&params), old);
        ridge.subsets[0].confirm_fit(signature(0.8, &[]));
        let new = ridge.prior_snapshot(&params).unwrap();
        assert_eq!(new.samples, 12);
        assert_eq!(new.subsets[0].rhs[0][0], 4.0);
        assert_eq!(new.subsets[0].fit.as_ref().unwrap().target.height_m, 0.8);
    }
}

#[test]
fn torso_refit_changes_only_subsets_using_torso_and_assignment_change_discards_them() {
    let params = Params {
        fit_watch: 1.0,
        prior_min_samples: 10,
        ridge_ready_samples: 1,
        ..Params::default()
    };
    let mut ridge = Ridge::new();
    ridge.slots = vec![ReferenceId::Tracker(1), ReferenceId::Tracker(3)];
    ridge.set_parts(
        Some(Part::Left),
        BTreeMap::from([
            (ReferenceId::Tracker(1), Part::Torso),
            (ReferenceId::Tracker(3), Part::Right),
        ]),
        None,
        false,
    );
    for subset in &mut ridge.subsets {
        subset.weight = 1800.0;
        subset.gram.fill(4.0);
        subset.rhs.fill([2.0; 3]);
        fill(subset, 10, 1.0);
        subset.saved_fit = Some(signature(0.1, &[]));
    }
    let untouched: Vec<_> = ridge
        .subsets
        .iter()
        .filter(|s| s.mask & 1 == 0)
        .map(|s| (s.mask, s.gram.clone(), s.rhs.clone(), s.saved()))
        .collect();
    ridge.fit_change(Part::Torso, true, &params);
    for (mask, gram, rhs, saved) in &untouched {
        let actual = ridge.subsets.iter().find(|s| s.mask == *mask).unwrap();
        assert_eq!(&actual.gram, gram);
        assert_eq!(&actual.rhs, rhs);
        assert_eq!(actual.saved().samples, saved.samples);
        assert_eq!(actual.weight, 1800.0);
    }
    assert_eq!(ridge.subsets[1].weight, 600.0);
    assert_eq!(ridge.subsets[1].saved_samples, 0);
    ridge.reset_fit_assignment(Part::Torso);
    assert_eq!(ridge.subsets[1].weight, 0.0);
    assert!(ridge.subsets[1].sealed_fit.is_none());
    assert_eq!(ridge.subsets[0].weight, 1800.0);
}

fn watch(
    height: f64,
    hmd_height: f64,
    params: &Params,
    left_yaw: f64,
) -> super::super::fit::FitWatch {
    let mut watch = super::super::fit::FitWatch::default();
    let status = PartStatus {
        torso: Some(1),
        left: Some(2),
        right: Some(3),
        ..PartStatus::default()
    };
    for tick in 0..40 {
        let at_us = tick * 100_000;
        let sample = TrackerSample {
            dev: 1,
            at_us,
            status: 2,
            position: Vec3::new(0.0, height, 0.0),
            rotation: Quat::IDENTITY,
            velocity: Vec3::ZERO,
            state: 0,
        };
        let refs = [
            (ReferenceId::Hmd, Vec3::new(0.0, hmd_height, 0.0)),
            (ReferenceId::Tracker(2), Vec3::new(-0.15, 0.1, 0.0)),
            (ReferenceId::Tracker(3), Vec3::new(0.15, 0.1, 0.0)),
        ]
        .into_iter()
        .map(|(id, position)| {
            (
                id,
                Reference {
                    id,
                    at_us,
                    position,
                    rotation: if id == ReferenceId::Tracker(2) {
                        Quat::yaw(left_yaw.to_radians())
                    } else {
                        Quat::IDENTITY
                    },
                    valid: true,
                    worn: Some(true),
                },
            )
        })
        .collect();
        watch.observe(sample, &refs, status, true, params);
    }
    watch
}

#[test]
fn mismatching_startup_signature_is_rejected_even_with_zero_prediction_error_but_hmd_gap_uses_old_check()
 {
    let params = Params {
        fit_watch: 1.0,
        fit_votes: 1,
        fit_gap_s: 1.0,
        prior_min_samples: 10,
        ridge_ready_samples: 1,
        prior_check_samples: 1,
        ..Params::default()
    };
    let source = ridge(&params, 1.0).prior_snapshot(&params).unwrap();
    for (height, hmd, reject) in [(0.8, 1.7, true), (0.8, 1.9, false)] {
        let mut actual = Ridge::new();
        actual.set_parts(
            Some(Part::Torso),
            BTreeMap::new(),
            Some(source.clone()),
            false,
        );
        actual.fit_update(&watch(height, hmd, &params, 0.0), &params, true);
        if reject {
            assert_eq!(actual.prior_state, PriorState::Rejected);
            let frame = Frame {
                mask: 0,
                values: [0.0; FEATURES],
                origin: Vec3::ZERO,
                yaw: Mat3::IDENTITY,
            };
            let sample = TrackerSample {
                dev: 1,
                at_us: 4_000_000,
                status: 2,
                position: Vec3::ZERO,
                rotation: Quat::IDENTITY,
                velocity: Vec3::ZERO,
                state: 0,
            };
            actual.check_prior(&frame, &sample, &params);
            assert_eq!(actual.prior_state, PriorState::Rejected);
            actual.reset_outlying(&params);
            assert!(actual.source_prior.is_none());
            assert_eq!(actual.prior_state, PriorState::Absent);
        } else {
            assert_eq!(actual.prior_state, PriorState::Checking);
            actual.check_prior_square(0.0, &params);
            assert_eq!(actual.prior_state, PriorState::Accepted);
        }
    }
}

#[test]
fn new_qualified_target_uses_new_reference_cohort_at_subset_threshold() {
    let params = Params {
        fit_watch: 1.0,
        prior_min_samples: 10,
        ridge_ready_samples: 2,
        ..Params::default()
    };
    let mut ridge = ridge(&params, 1.0);
    ridge.slots = vec![ReferenceId::Tracker(2)];
    ridge.part_ids.insert(ReferenceId::Tracker(2), Part::Left);
    fill(&mut ridge.subsets[1], 15, 1.0);
    ridge.subsets[1].saved_fit = Some(signature(1.0, &[Part::Left]));
    // The old target cohort is longer than the new target's qualifying run.
    fill(&mut ridge.subsets[0], 10, 1.0);
    ridge.fit_change(Part::Torso, true, &params);
    fill(&mut ridge.subsets[0], 10, 2.0);
    ridge.subsets[0].saved_fit = Some(signature(0.8, &[]));
    fill(&mut ridge.subsets[1], 2, 2.0);
    ridge.subsets[1].saved_fit = Some(signature(0.8, &[Part::Left]));
    let saved = ridge.prior_snapshot(&params).unwrap();
    assert_eq!(saved.samples, 10);
    assert_eq!(
        saved
            .subsets
            .iter()
            .find(|s| !s.references.is_empty())
            .unwrap()
            .samples,
        2
    );
    super::super::PriorSnapshot { parts: vec![saved] }
        .validate()
        .unwrap();
}

#[test]
fn reference_only_prior_rejection_preserves_other_subsets_restarts_check_and_cannot_remap() {
    let params = Params {
        fit_watch: 1.0,
        fit_votes: 1,
        fit_gap_s: 1.0,
        prior_min_samples: 10,
        ridge_ready_samples: 1,
        ..Params::default()
    };
    let mut original = ridge(&params, 1.0);
    original.slots = vec![ReferenceId::Tracker(2)];
    original
        .part_ids
        .insert(ReferenceId::Tracker(2), Part::Left);
    fill(&mut original.subsets[1], 10, 1.0);
    original.subsets[1].saved_fit = Some(signature(1.0, &[Part::Left]));
    let source = original.prior_snapshot(&params).unwrap();
    let mut actual = Ridge::new();
    actual.slots = original.slots.clone();
    actual.set_parts(
        Some(Part::Torso),
        original.part_ids.clone(),
        Some(source),
        false,
    );
    actual.prior_samples = 12;
    actual.prior_square = 3.0;
    actual.prior_compensation = 0.01;
    actual.prior_errors = vec![0.2; 12];
    let rejected = actual.fit_update(&watch(1.0, 1.7, &params, 45.0), &params, true);
    assert_eq!(rejected, vec![(vec![Part::Left], false)]);
    assert_eq!(actual.prior_state, PriorState::Checking);
    assert_eq!(actual.prior_samples, 0);
    assert_eq!(actual.prior_square, 0.0);
    assert!(actual.prior_errors.is_empty());
    assert!(actual.prior_models.contains_key(&0));
    assert!(!actual.prior_models.contains_key(&1));
    actual.map_prior();
    assert!(!actual.prior_models.contains_key(&1));
    actual.check_prior_square(
        0.0,
        &Params {
            prior_check_samples: 1,
            ..params
        },
    );
    assert_eq!(actual.prior_state, PriorState::Accepted);
}

#[test]
fn known_target_mismatch_rejects_even_when_a_required_reference_has_no_baseline() {
    let params = Params {
        fit_watch: 1.0,
        fit_votes: 1,
        fit_gap_s: 1.0,
        ..Params::default()
    };
    let mut now = watch(0.8, 1.7, &params, 0.0);
    now.reset(Part::Left);
    assert!(now.mismatches(&signature(1.0, &[Part::Left]), Part::Torso, &params));
}

#[test]
fn three_stage_snapshot_policy_retains_only_latest_qualified_closed_target_record() {
    let params = Params {
        fit_watch: 1.0,
        prior_min_samples: 10,
        ridge_ready_samples: 2,
        ..Params::default()
    };
    let mut ridge = ridge(&params, 1.0);
    ridge.slots = vec![ReferenceId::Tracker(2)];
    ridge.part_ids.insert(ReferenceId::Tracker(2), Part::Left);
    fill(&mut ridge.subsets[0], 20, 1.0);
    fill(&mut ridge.subsets[1], 15, 1.0);
    ridge.subsets[1].saved_fit = Some(signature(1.0, &[Part::Left]));
    ridge.fit_change(Part::Left, true, &params);
    let current = ridge.prior_snapshot(&params).unwrap();
    assert_eq!(current.samples, 30);
    assert_eq!(
        current
            .subsets
            .iter()
            .find(|s| !s.references.is_empty())
            .unwrap()
            .samples,
        15
    );
    // A target change closes the entire qualified record, including its
    // reference-side fallback. No record from the new target is mixed in.
    ridge.fit_change(Part::Torso, true, &params);
    assert_eq!(ridge.prior_snapshot(&params), Some(current.clone()));
    fill(&mut ridge.subsets[0], 5, 2.0);
    ridge.subsets[0].saved_fit = Some(signature(0.8, &[]));
    assert_eq!(ridge.prior_snapshot(&params), Some(current.clone()));
    ridge.fit_change(Part::Torso, true, &params); // unqualified: keep last good
    assert_eq!(ridge.prior_snapshot(&params), Some(current));
    fill(&mut ridge.subsets[0], 10, 3.0);
    ridge.subsets[0].saved_fit = Some(signature(0.6, &[]));
    let next = ridge.prior_snapshot(&params).unwrap();
    assert_eq!(next.samples, 10);
    assert_eq!(next.subsets.len(), 1);
    ridge.fit_change(Part::Torso, true, &params);
    assert_eq!(ridge.prior_snapshot(&params), Some(next.clone()));
    assert_eq!(ridge.prior_snapshot(&params), Some(next)); // save does not consume
    ridge.reset_fit_assignment(Part::Torso);
    assert!(ridge.prior_snapshot(&params).is_none());
}
