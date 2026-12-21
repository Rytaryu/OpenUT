use super::*;
use crate::Quat;

// Preserve the pre-LE-17 fixtures and assertions with their original values.
fn legacy_params() -> Params {
    Params {
        ridge_refs: 1.0,
        ridge_hip: 0.0,
        ridge_mu: 0.001,
        turn_ood: 0.0,
        ..Params::default()
    }
}

fn reference(id: ReferenceId, at_us: u64, position: Vec3, rotation: Quat) -> Reference {
    Reference {
        id,
        at_us,
        position,
        rotation,
        valid: true,
        worn: Some(true),
    }
}

fn sample(at_us: u64) -> TrackerSample {
    TrackerSample {
        dev: 9,
        at_us,
        status: 2,
        position: Vec3::new(0.1, 0.3, -0.2),
        rotation: Quat::IDENTITY,
        velocity: Vec3::ZERO,
        state: 0,
    }
}

fn rotation_x(angle: f64) -> Quat {
    let (s, c) = (angle * 0.5).sin_cos();
    Quat::new(c, s, 0.0, 0.0)
}

fn refs(at_us: u64) -> BTreeMap<ReferenceId, Reference> {
    [
        reference(
            ReferenceId::Hmd,
            at_us,
            Vec3::new(0.2, 1.7, -0.4),
            Quat::yaw(0.3) * rotation_x(0.2),
        ),
        reference(
            ReferenceId::Left,
            at_us,
            Vec3::new(-0.4, 1.0, -0.6),
            Quat::yaw(-0.4),
        ),
        reference(
            ReferenceId::Right,
            at_us,
            Vec3::new(0.6, 1.2, -0.5),
            rotation_x(-0.3),
        ),
        reference(
            ReferenceId::Tracker(2),
            at_us,
            Vec3::new(0.2, 0.9, -0.3),
            Quat::yaw(0.5),
        ),
        reference(
            ReferenceId::Vr(3),
            at_us,
            Vec3::new(0.0, 0.2, -0.1),
            rotation_x(0.4),
        ),
    ]
    .into_iter()
    .map(|r| (r.id, r))
    .collect()
}

/// Independent Gauss-Jordan elimination with partial pivoting. This reference
/// intentionally does not call production Cholesky or use production sums.
fn direct_fit(rows: &[(u64, Vec<f64>, Vec3)], until_us: u64, params: &Params) -> Vec<[f64; 3]> {
    let n = rows.first().unwrap().1.len();
    let mut augmented = vec![vec![0.0; n + 3]; n];
    let mut weight = 0.0;
    for (at_us, z, target) in rows.iter().filter(|(at, _, _)| *at <= until_us) {
        let w = (-((until_us - at_us) as f64) / 1e6 / params.ridge_tau_s).exp();
        weight += w;
        for i in 0..n {
            for j in 0..n {
                augmented[i][j] += w * z[i] * z[j];
            }
            for (k, y) in [target.x, target.y, target.z].into_iter().enumerate() {
                augmented[i][n + k] += w * z[i] * y;
            }
        }
    }
    for (i, row) in augmented.iter_mut().enumerate().skip(1) {
        row[i] += params.ridge_mu * weight;
    }
    for col in 0..n {
        let pivot = (col..n)
            .max_by(|&a, &b| augmented[a][col].abs().total_cmp(&augmented[b][col].abs()))
            .unwrap();
        augmented.swap(col, pivot);
        let diagonal = augmented[col][col];
        assert!(diagonal.abs() > 1e-12);
        for value in &mut augmented[col][col..] {
            *value /= diagonal;
        }
        for row in 0..n {
            if row == col {
                continue;
            }
            let factor = augmented[row][col];
            for j in col..n + 3 {
                augmented[row][j] -= factor * augmented[col][j];
            }
        }
    }
    augmented
        .into_iter()
        .map(|row| [row[n], row[n + 1], row[n + 2]])
        .collect()
}

fn feature_indices(mask: u8) -> Vec<usize> {
    let mut indices: Vec<_> = (0..20).collect();
    for slot in 0..4 {
        if mask & (1 << slot) != 0 {
            indices.extend(20 + 12 * slot..32 + 12 * slot);
        }
    }
    indices
}

fn direct_features(
    s: &TrackerSample,
    refs: &BTreeMap<ReferenceId, Reference>,
    slots: &[ReferenceId],
) -> (Vec<f64>, Vec3) {
    let hmd = refs[&ReferenceId::Hmd];
    let qh = hmd.rotation.normalized().unwrap();
    let f = qh.rotate(Vec3::new(0.0, 0.0, -1.0));
    let mut heading = Vec3::new(f.x, 0.0, f.z);
    if heading.norm() < 0.2 {
        let up = qh.rotate(Vec3::new(0.0, 1.0, 0.0));
        heading = Vec3::new(up.x, 0.0, up.z) * if f.y < 0.0 { 1.0 } else { -1.0 };
    }
    let yaw = Quat::yaw((-heading.x).atan2(-heading.z));
    let inv = yaw.conjugate();
    let mut full = vec![0.0; 68];
    full[0] = 1.0;
    full[1] = hmd.position.y;
    let rh = (inv * qh).to_matrix().rows;
    let rt = (inv * s.rotation.normalized().unwrap()).to_matrix().rows;
    for (target, value) in full[2..11].iter_mut().zip(rh.into_iter().flatten()) {
        *target = value;
    }
    for (target, value) in full[11..20].iter_mut().zip(rt.into_iter().flatten()) {
        *target = value;
    }
    for (slot, id) in slots.iter().enumerate() {
        if let Some(r) = refs.get(id) {
            let p = inv.rotate(r.position - hmd.position);
            full[20 + slot * 12..23 + slot * 12].copy_from_slice(&[p.x, p.y, p.z]);
            let matrix = (inv * r.rotation.normalized().unwrap()).to_matrix().rows;
            for (target, value) in full[23 + slot * 12..32 + slot * 12]
                .iter_mut()
                .zip(matrix.into_iter().flatten())
            {
                *target = value;
            }
        }
    }
    (full, inv.rotate(s.position - hmd.position))
}

#[test]
fn feature_frame_is_invariant_to_world_yaw_and_horizontal_translation() {
    let params = legacy_params();
    let mut ridge = Ridge::new();
    let mut s = sample(1_000_000);
    s.rotation = Quat::yaw(-0.2) * rotation_x(0.4);
    let rs = refs(s.at_us);
    let frame = ridge.frame(&s, &rs, &params).unwrap();
    let world = Quat::yaw(1.3);
    let translation = Vec3::new(4.2, 0.0, -7.1);
    let moved_sample = TrackerSample {
        position: world.rotate(s.position) + translation,
        rotation: world * s.rotation,
        ..s
    };
    let moved_refs: BTreeMap<_, _> = rs
        .iter()
        .map(|(id, r)| {
            (
                *id,
                Reference {
                    position: world.rotate(r.position) + translation,
                    rotation: world * r.rotation,
                    ..*r
                },
            )
        })
        .collect();
    let moved = Ridge::new()
        .frame(&moved_sample, &moved_refs, &params)
        .unwrap();
    for (a, b) in frame.values.iter().zip(&moved.values) {
        assert!((a - b).abs() < 1e-9);
    }
    let frozen = Frozen {
        mask: 15,
        sigma: 0.0,
        score: None,
        hold_score: None,
        coefficients: Arc::new(
            (0..68)
                .map(|i| [0.01 * (i as f64).sin(), 0.02 * (i as f64).cos(), -0.01])
                .collect(),
        ),
        range: None,
    };
    let original_output = frozen.predict(&frame).unwrap();
    let moved_output = frozen.predict(&moved).unwrap();
    assert!((moved_output - (world.rotate(original_output) + translation)).norm() < 1e-9);
    let (expected, _) = direct_features(
        &s,
        &rs,
        &[
            ReferenceId::Left,
            ReferenceId::Right,
            ReferenceId::Tracker(2),
            ReferenceId::Vr(3),
        ],
    );
    for (a, b) in frame.values.iter().zip(&expected) {
        assert!((a - b).abs() < 1e-12);
    }
}

#[test]
fn vertical_hmd_uses_signed_up_vector_and_missing_hmd_has_no_frame() {
    let params = legacy_params();
    let s = sample(1_000_000);
    for pitch in [-std::f64::consts::FRAC_PI_2, std::f64::consts::FRAC_PI_2] {
        let mut rs = refs(s.at_us);
        rs.get_mut(&ReferenceId::Hmd).unwrap().rotation = Quat::yaw(0.7) * rotation_x(pitch);
        let frame = Ridge::new().frame(&s, &rs, &params).unwrap();
        let (expected, _) = direct_features(
            &s,
            &rs,
            &[
                ReferenceId::Left,
                ReferenceId::Right,
                ReferenceId::Tracker(2),
                ReferenceId::Vr(3),
            ],
        );
        for (a, b) in frame.values.iter().zip(expected) {
            assert!((a - b).abs() < 1e-12);
        }
        // A vertical look must retain the same horizontal heading as the yaw.
        let relative = (Quat::yaw(0.7).conjugate() * s.rotation).to_matrix().rows;
        for (a, b) in frame.values[11..20]
            .iter()
            .zip(relative.into_iter().flatten())
        {
            assert!((a - b).abs() < 1e-12);
        }
    }
    let mut rs = refs(s.at_us);
    rs.remove(&ReferenceId::Hmd);
    assert!(Ridge::new().frame(&s, &rs, &params).is_none());
}

#[test]
fn slots_are_stable_ordered_and_do_not_recycle_when_full() {
    let params = legacy_params();
    let s = sample(1_000_000);
    let mut rs = refs(s.at_us);
    rs.insert(
        ReferenceId::Tracker(1),
        reference(
            ReferenceId::Tracker(1),
            s.at_us,
            Vec3::new(0.3, 0.8, -0.2),
            Quat::IDENTITY,
        ),
    );
    // Simultaneous arrivals are sorted by stable ReferenceId, not insertion.
    let chosen = [
        ReferenceId::Left,
        ReferenceId::Right,
        ReferenceId::Tracker(1),
        ReferenceId::Tracker(2),
    ];
    let mut ridge = Ridge::new();
    let frame = ridge.frame(&s, &rs, &params).unwrap();
    assert_eq!(frame.mask, 15);
    assert_eq!(ridge.status(&params).ignored_references, 1);
    let (expected, _) = direct_features(&s, &rs, &chosen);
    for (a, b) in frame.values.iter().zip(expected) {
        assert!((a - b).abs() < 1e-12);
    }
    let fifth = rs[&ReferenceId::Vr(3)];
    let reduced = [(ReferenceId::Hmd, rs[&ReferenceId::Hmd]), (fifth.id, fifth)]
        .into_iter()
        .collect();
    assert_eq!(ridge.frame(&s, &reduced, &params).unwrap().mask, 0);
    // Returning old references recover the same assignment.
    assert_eq!(ridge.frame(&s, &rs, &params).unwrap().mask, 15);
}

#[test]
fn every_subset_matches_independent_weighted_fit_with_a_missing_controller() {
    let params = Params {
        outlier_m: 1e6,
        ..legacy_params()
    };
    let mut ridge = Ridge::new();
    let mut rows: Vec<Vec<(u64, Vec<f64>, Vec3)>> = vec![Vec::new(); 16];
    let slots = [
        ReferenceId::Left,
        ReferenceId::Right,
        ReferenceId::Tracker(leg_body::WAIST),
        ReferenceId::Tracker(leg_body::LEFT_ANKLE),
    ];
    let mut previous = None;
    for i in 0..6000 {
        let at_us = i * 100_000;
        let body = leg_body::body(at_us);
        let s = body.samples[2];
        let mut references: BTreeMap<_, _> = body
            .references_for(leg_body::RIGHT_ANKLE, &[])
            .into_iter()
            .map(|r| (r.id, r))
            .collect();
        if (250..450).contains(&i) {
            references.remove(&ReferenceId::Right);
        }
        let frame = ridge.frame(&s, &references, &params).unwrap();
        let (features, target) = direct_features(&s, &references, &slots);
        for (mask, history) in rows.iter_mut().enumerate() {
            if mask as u8 & frame.mask == mask as u8 {
                history.push((
                    at_us,
                    feature_indices(mask as u8)
                        .into_iter()
                        .map(|k| features[k])
                        .collect(),
                    target,
                ));
            }
        }
        let previous_solves: Vec<_> = ridge.subsets.iter().map(|s| s.solve_us).collect();
        assert_eq!(
            ridge.observe(&frame, &s, previous, &params),
            Observation::Accepted
        );
        assert!(ridge.last_solves <= 2);
        for (old, subset) in previous_solves.into_iter().zip(&ridge.subsets) {
            if let (Some(old), Some(new)) = (old, subset.solve_us) {
                assert!(old == new || new - old >= 10_000_000);
            }
        }
        previous = Some(s.position);
    }
    assert_eq!(ridge.slots, slots);
    for (mask, history) in rows.iter().enumerate() {
        let subset = &ridge.subsets[mask];
        assert_eq!(subset.samples, history.len() as u64);
        assert_eq!(subset.samples, if mask & 2 == 0 { 6000 } else { 5800 });
        assert!(subset.ready(&params));
        let expected = direct_fit(history, subset.solve_us.unwrap(), &params);
        let actual = subset.coefficients.as_ref().unwrap();
        let error = actual
            .iter()
            .flatten()
            .zip(expected.iter().flatten())
            .map(|(a, b)| (a - b).powi(2))
            .sum::<f64>()
            .sqrt();
        let norm = expected.iter().flatten().map(|v| v * v).sum::<f64>().sqrt();
        assert!(
            error <= norm * 1e-6,
            "subset={mask} relative_error={}",
            error / norm
        );
    }
}

#[test]
fn score_pairs_start_before_readiness_and_use_pre_observation_coefficients() {
    let params = Params {
        outlier_m: 1e6,
        ..legacy_params()
    };
    let mut ridge = Ridge::new();
    let mut previous = None;
    let mut snapshots = Vec::new();
    for i in 0..=900 {
        let at_us = i * 100_000;
        let body = leg_body::body(at_us);
        let s = body.samples[2];
        let references = body
            .references_for(leg_body::RIGHT_ANKLE, &[])
            .into_iter()
            .map(|r| (r.id, r))
            .collect();
        let frame = ridge.frame(&s, &references, &params).unwrap();
        if i == 450 {
            assert!(ridge.subsets[0].model_error[1].count > 0);
            assert!(!ridge.subsets[0].ready(&params));
            assert!(matches!(
                ridge.candidate(&frame, true, &params),
                Candidate::Unavailable
            ));
        }
        if i == 599 {
            assert!(
                ridge
                    .subsets
                    .iter()
                    .all(|subset| subset.samples == 599 && !subset.ready(&params))
            );
        }
        if i == 600 || i == 870 {
            snapshots.push((at_us, ridge.clone(), previous));
        }
        assert_eq!(
            ridge.observe(&frame, &s, previous, &params),
            Observation::Accepted
        );
        if i == 599 {
            assert!(
                ridge
                    .subsets
                    .iter()
                    .all(|subset| subset.samples == 600 && subset.ready(&params))
            );
        }
        if i == 900 {
            let mut offset_params = params.clone();
            offset_params.offset_tau_s = params.ridge_offset_tau_s;
            for (horizon, start_index) in [(0, 1), (1, 0)] {
                let (start_us, old, previous) = &snapshots[start_index];
                let start_body = leg_body::body(*start_us);
                let start_sample = start_body.samples[2];
                let mut old = old.clone();
                let start_refs = start_body
                    .references_for(leg_body::RIGHT_ANKLE, &[])
                    .into_iter()
                    .map(|r| (r.id, r))
                    .collect();
                let start_frame = old.frame(&start_sample, &start_refs, &params).unwrap();
                for mask in [0, 3, 15] {
                    let old_subset = &old.subsets[mask];
                    let frozen = old_subset.frozen().unwrap();
                    let offset = Offset::new(
                        previous.unwrap() - frozen.predict(&start_frame).unwrap(),
                        old_subset.sigma(),
                        &params,
                    );
                    let replay = frozen.predict(&frame).unwrap()
                        + offset.value(seconds(at_us - start_us), &offset_params)
                        - s.position;
                    let error = ridge.subsets[mask].errors[horizon].as_ref().unwrap();
                    assert_eq!(error.start_us, *start_us);
                    assert!((error.model - replay).norm() <= 1e-9);
                    assert_eq!(error.offset, offset);
                }
            }
        }
        previous = Some(s.position);
    }
}

fn small_model() -> (
    Ridge,
    Params,
    TrackerSample,
    BTreeMap<ReferenceId, Reference>,
) {
    let params = Params {
        ridge_ready_samples: 2,
        ridge_slots: 1,
        ..legacy_params()
    };
    let mut ridge = Ridge::new();
    for i in 0..20 {
        let s = sample(i * 100_000);
        let rs = refs(s.at_us);
        let frame = ridge.frame(&s, &rs, &params).unwrap();
        assert_eq!(
            ridge.observe(&frame, &s, Some(s.position), &params),
            Observation::Accepted
        );
    }
    let s = sample(2_000_000);
    let rs = refs(s.at_us);
    (ridge, params, s, rs)
}

#[test]
fn slot_reset_preserves_all_other_statistics_and_keeps_assignment() {
    let (mut ridge, params, s, rs) = small_model();
    let before = ridge.status(&params);
    let old_slots = ridge.slots.clone();
    assert_eq!(ridge.invalidate_reference(ReferenceId::Vr(1000)), None);
    assert_eq!(ridge.status(&params), before);
    assert_eq!(ridge.invalidate_reference(ReferenceId::Left), Some(1));
    assert_eq!(ridge.slots, old_slots);
    assert_eq!(ridge.status(&params).subsets[0], before.subsets[0]);
    assert_eq!(ridge.subsets[1].samples, 0);
    assert!(ridge.subsets[1].coefficients.is_none());
    assert!(ridge.subsets[1].starts.is_empty());
    assert!(ridge.min[20..32].iter().all(|v| *v == f64::INFINITY));
    assert!(ridge.max[20..32].iter().all(|v| *v == f64::NEG_INFINITY));
    let solves = ridge.solves;
    let frame = ridge.frame(&s, &rs, &params).unwrap();
    assert_eq!(frame.mask, 1);
    assert_eq!(
        ridge.solves, solves,
        "preparing a feature frame must not factorize"
    );
}

#[test]
fn outliers_are_rejected_before_all_subsets_and_ten_seconds_reset_everything() {
    let (mut ridge, params, mut s, _) = small_model();
    let before = ridge.subsets[0].samples;
    s.position = s.position + Vec3::new(10.0, 0.0, 0.0);
    for i in 0..=100 {
        s.at_us = 2_000_000 + i * 100_000;
        let rs = refs(s.at_us);
        let frame = ridge.frame(&s, &rs, &params).unwrap();
        let observation = ridge.observe(&frame, &s, None, &params);
        if i < 100 {
            assert_eq!(observation, Observation::Outlier);
            assert_eq!(ridge.subsets[0].samples, before);
        } else {
            assert_eq!(observation, Observation::Reset);
        }
    }
    assert_eq!(ridge.outliers, 101);
    assert!(ridge.slots.is_empty());
    assert!(
        ridge
            .subsets
            .iter()
            .all(|s| s.samples == 0 && s.coefficients.is_none() && s.starts.is_empty())
    );
}

#[test]
fn malformed_samples_and_failed_solve_preserve_previous_coefficients() {
    let (mut ridge, params, s, rs) = small_model();
    let frame = ridge.frame(&s, &rs, &params).unwrap();
    let before = ridge.status(&params);
    let bad = TrackerSample {
        position: Vec3::new(f64::NAN, 0.0, 0.0),
        ..s
    };
    assert_eq!(
        ridge.observe(&frame, &bad, None, &params),
        Observation::Invalid
    );
    let backwards = TrackerSample {
        at_us: 1_000_000,
        ..s
    };
    assert_eq!(
        ridge.observe(&frame, &backwards, None, &params),
        Observation::Invalid
    );
    assert_eq!(ridge.status(&params), before);
    let mut subset = ridge.subsets[0].clone();
    let coefficients = subset.coefficients.clone();
    subset.gram.fill(0.0);
    subset.rhs.fill([0.0; 3]);
    subset.weight = 0.0;
    assert!(!subset.solve(3_000_000, &params, None));
    assert_eq!(subset.coefficients, coefficients);
    let mut bad_refs = rs;
    bad_refs.get_mut(&ReferenceId::Hmd).unwrap().rotation = Quat::new(0.0, 0.0, 0.0, 0.0);
    assert!(ridge.frame(&s, &bad_refs, &params).is_none());
}

#[test]
fn input_range_margin_includes_its_boundary_and_excludes_the_next_float() {
    let (mut ridge, params, s, rs) = small_model();
    let mut frame = ridge.frame(&s, &rs, &params).unwrap();
    let Candidate::Available(frozen) = ridge.candidate(&frame, true, &params) else {
        panic!("trained fixture must be available")
    };
    let edge = ridge.max[1] + params.ridge_range_margin;
    frame.values[1] = edge;
    assert!(ridge.in_range(&frame, frozen.mask, &params));
    assert!(frozen.in_range(&frame, &params));
    frame.values[1] = f64::from_bits(edge.to_bits() + 1);
    assert!(!ridge.in_range(&frame, frozen.mask, &params));
    assert!(!frozen.in_range(&frame, &params));
}
