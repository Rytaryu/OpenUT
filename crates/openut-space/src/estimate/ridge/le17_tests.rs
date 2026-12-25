use super::*;
use crate::Quat;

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

fn rotation_x(angle: f64) -> Quat {
    let (s, c) = (angle * 0.5).sin_cos();
    Quat::new(c, s, 0.0, 0.0)
}

fn rotation_z(angle: f64) -> Quat {
    let (s, c) = (angle * 0.5).sin_cos();
    Quat::new(c, 0.0, 0.0, s)
}

fn sample(at_us: u64) -> TrackerSample {
    TrackerSample {
        dev: 9,
        at_us,
        status: 2,
        position: Vec3::new(0.1, 0.3, -0.2),
        rotation: Quat::yaw(-0.2) * rotation_x(0.4),
        velocity: Vec3::ZERO,
        state: 0,
    }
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
            Quat::IDENTITY,
        ),
        reference(
            ReferenceId::Right,
            at_us,
            Vec3::new(0.6, 1.2, -0.5),
            Quat::IDENTITY,
        ),
        reference(
            ReferenceId::Tracker(2),
            at_us,
            Vec3::new(0.2, 0.9, -0.3),
            Quat::yaw(0.5) * rotation_z(0.3) * rotation_x(0.2),
        ),
        reference(
            ReferenceId::Tracker(4),
            at_us,
            Vec3::new(-0.2, 0.1, -0.3),
            Quat::yaw(-0.4),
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

// Build the independently specified feature order using quaternion inverses
// and atan2, rather than the production matrix construction and index helper.
pub(super) fn direct_features(
    sample: &TrackerSample,
    refs: &BTreeMap<ReferenceId, Reference>,
    slots: &[ReferenceId],
    torso: u32,
) -> (Vec<f64>, Vec3) {
    let hmd = refs[&ReferenceId::Hmd];
    let hmd_rotation = hmd.rotation.normalized().unwrap();
    let forward = hmd_rotation.rotate(Vec3::new(0.0, 0.0, -1.0));
    let mut heading = Vec3::new(forward.x, 0.0, forward.z);
    if heading.norm() < 0.2 {
        let up = hmd_rotation.rotate(Vec3::new(0.0, 1.0, 0.0));
        heading = Vec3::new(up.x, 0.0, up.z) * if forward.y < 0.0 { 1.0 } else { -1.0 };
    }
    let inverse = Quat::yaw((-heading.x).atan2(-heading.z)).conjugate();
    let target_rotation = sample.rotation.normalized().unwrap();
    let mut values = vec![0.0; 89];
    values[0] = 1.0;
    values[1] = hmd.position.y;
    for (to, value) in values[2..11].iter_mut().zip(
        (inverse * hmd_rotation)
            .to_matrix()
            .rows
            .into_iter()
            .flatten(),
    ) {
        *to = value;
    }
    for (to, value) in values[11..20].iter_mut().zip(
        (inverse * target_rotation)
            .to_matrix()
            .rows
            .into_iter()
            .flatten(),
    ) {
        *to = value;
    }
    for (slot, id) in slots.iter().enumerate() {
        let Some(reference) = refs.get(id) else {
            continue;
        };
        let position = inverse.rotate(reference.position - hmd.position);
        values[20 + 12 * slot..23 + 12 * slot]
            .copy_from_slice(&[position.x, position.y, position.z]);
        for (to, value) in values[23 + 12 * slot..32 + 12 * slot].iter_mut().zip(
            (inverse * reference.rotation.normalized().unwrap())
                .to_matrix()
                .rows
                .into_iter()
                .flatten(),
        ) {
            *to = value;
        }
    }
    let waist = refs[&ReferenceId::Tracker(torso)];
    let waist_rotation = waist.rotation.normalized().unwrap();
    let forward = waist_rotation.rotate(Vec3::new(1.0, 0.0, 0.0));
    let inverse_w = Quat::yaw((-forward.x).atan2(-forward.z)).conjugate();
    let position = inverse_w.rotate(hmd.position - waist.position);
    values[68..71].copy_from_slice(&[position.x, position.y, position.z]);
    for (to, value) in values[71..80].iter_mut().zip(
        (inverse_w * target_rotation)
            .to_matrix()
            .rows
            .into_iter()
            .flatten(),
    ) {
        *to = value;
    }
    for (to, value) in values[80..89].iter_mut().zip(
        (waist_rotation.conjugate() * target_rotation)
            .to_matrix()
            .rows
            .into_iter()
            .flatten(),
    ) {
        *to = value;
    }
    (values, inverse.rotate(sample.position - hmd.position))
}

fn direct_indices(mask: u8) -> Vec<usize> {
    let mut result: Vec<_> = (0..20).collect();
    for slot in 0..4 {
        if mask & (1 << slot) != 0 {
            result.extend(20 + slot * 12..32 + slot * 12);
        }
    }
    if mask & 16 != 0 {
        result.extend(68..89);
    }
    result
}

// Independent weighted normal equations and Gauss-Jordan elimination. Neither
// production sufficient statistics nor production Cholesky is used here.
pub(super) fn direct_fit(
    rows: &[(u64, Vec<f64>, Vec3)],
    until_us: u64,
    params: &Params,
) -> Vec<[f64; 3]> {
    let dimension = rows[0].1.len();
    let mut matrix = vec![vec![0.0; dimension + 3]; dimension];
    let mut weight = 0.0;
    for (at_us, features, target) in rows.iter().filter(|(at, _, _)| *at <= until_us) {
        let w = (-((until_us - at_us) as f64) / 1e6 / params.ridge_tau_s).exp();
        weight += w;
        for i in 0..dimension {
            for j in 0..dimension {
                matrix[i][j] += w * features[i] * features[j];
            }
            for (k, value) in [target.x, target.y, target.z].into_iter().enumerate() {
                matrix[i][dimension + k] += w * features[i] * value;
            }
        }
    }
    for (i, row) in matrix.iter_mut().enumerate().skip(1) {
        row[i] += params.ridge_mu * weight;
    }
    for column in 0..dimension {
        let pivot = (column..dimension)
            .max_by(|&a, &b| matrix[a][column].abs().total_cmp(&matrix[b][column].abs()))
            .unwrap();
        matrix.swap(column, pivot);
        let diagonal = matrix[column][column];
        assert!(diagonal.abs() > 1e-12);
        for value in &mut matrix[column][column..] {
            *value /= diagonal;
        }
        for row in 0..dimension {
            if row == column {
                continue;
            }
            let factor = matrix[row][column];
            for j in column..dimension + 3 {
                matrix[row][j] -= factor * matrix[column][j];
            }
        }
    }
    matrix
        .into_iter()
        .map(|row| [row[dimension], row[dimension + 1], row[dimension + 2]])
        .collect()
}

#[test]
fn only_openut_trackers_take_slots_and_filtered_sources_are_not_ignored() {
    let params = Params {
        ridge_slots: 2,
        ..Params::default()
    };
    let sample = sample(0);
    let all = refs(0);
    let mut first = all.clone();
    first.remove(&ReferenceId::Tracker(2));
    let mut ridge = Ridge::new();
    assert_eq!(ridge.frame(&sample, &first, &params).unwrap().mask, 1);
    assert_eq!(ridge.slots, [ReferenceId::Tracker(4)]);
    assert_eq!(ridge.ignored, 0);
    assert_eq!(ridge.frame(&sample, &all, &params).unwrap().mask, 3);
    assert_eq!(
        ridge.slots,
        [ReferenceId::Tracker(4), ReferenceId::Tracker(2)]
    );
    let mut extra = all;
    extra.insert(
        ReferenceId::Tracker(1),
        reference(ReferenceId::Tracker(1), 0, Vec3::ZERO, Quat::IDENTITY),
    );
    ridge.frame(&sample, &extra, &params).unwrap();
    assert_eq!(ridge.ignored, 1);
    assert_eq!(ridge.ignored_ids, [ReferenceId::Tracker(1)].into());
}

#[test]
fn hip_features_match_direct_formula_and_world_transform_invariance() {
    let params = Params::default();
    let sample = sample(1_000_000);
    let refs = refs(sample.at_us);
    let mut ridge = Ridge::new();
    ridge.set_torso(Some(2));
    let frame = ridge.frame(&sample, &refs, &params).unwrap();
    assert_eq!(frame.mask, 3 | HIP_MASK);
    let (expected, _) = direct_features(&sample, &refs, &ridge.slots, 2);
    for (i, (actual, expected)) in frame.values.iter().zip(expected).enumerate() {
        assert!((actual - expected).abs() <= 1e-12, "feature={i}");
    }
    let world = Quat::yaw(1.3);
    let translation = Vec3::new(4.2, 0.0, -7.1);
    let moved_sample = TrackerSample {
        position: world.rotate(sample.position) + translation,
        rotation: world * sample.rotation,
        ..sample
    };
    let moved_refs = refs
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
    let mut moved_ridge = Ridge::new();
    moved_ridge.set_torso(Some(2));
    let moved = moved_ridge
        .frame(&moved_sample, &moved_refs, &params)
        .unwrap();
    for (a, b) in frame.values.iter().zip(moved.values) {
        assert!((a - b).abs() <= 1e-9);
    }
    let frozen = Frozen {
        mask: frame.mask,
        sigma: 0.0,
        score: None,
        hold_score: None,
        coefficients: Arc::new(
            (0..65)
                .map(|i| [0.01 * (i as f64).sin(), 0.02 * (i as f64).cos(), -0.01])
                .collect(),
        ),
        range: None,
    };
    let actual = frozen.predict(&frame).unwrap();
    let transformed = frozen.predict(&moved).unwrap();
    assert!((transformed - (world.rotate(actual) + translation)).norm() <= 1e-9);
}

#[test]
fn hip_requires_an_enabled_other_torso_with_an_available_slot() {
    let params = Params::default();
    let sample = sample(0);
    let refs = refs(0);
    assert_eq!(Ridge::new().frame(&sample, &refs, &params).unwrap().mask, 3);
    let mut ridge = Ridge::new();
    ridge.set_torso(Some(sample.dev));
    assert_eq!(ridge.frame(&sample, &refs, &params).unwrap().mask, 3);
    ridge.set_torso(Some(2));
    let mut disabled = params.clone();
    disabled.ridge_hip = 0.0;
    assert_eq!(ridge.frame(&sample, &refs, &disabled).unwrap().mask, 3);
    let mut absent = refs.clone();
    absent.remove(&ReferenceId::Tracker(2));
    assert_eq!(ridge.frame(&sample, &absent, &params).unwrap().mask, 2);
    let frame = ridge.frame(&sample, &refs, &params).unwrap();
    assert_eq!(frame.mask, 3 | HIP_MASK);
    assert!(!ridge.subsets.iter().any(|s| s.mask == HIP_MASK));
    assert!(!ridge.subsets.iter().any(|s| s.mask == 2 | HIP_MASK));
}

fn boundary_rotation(wanted: f64) -> Quat {
    // Search only the fixture's yaw rounding: the production cutoff remains
    // exactly 0.2. This creates a quaternion whose computed horizontal norm
    // is exactly the requested adjacent IEEE-754 value.
    for tilt_bits in (0.2f64.acos().to_bits() - 8)..=(0.2f64.acos().to_bits() + 8) {
        let tilt = f64::from_bits(tilt_bits);
        for yaw in 0..2048 {
            let q = Quat::yaw(yaw as f64 * 0.01) * rotation_z(tilt);
            let r = q.normalized().unwrap().to_matrix();
            let x = r * Vec3::new(1.0, 0.0, 0.0);
            if Vec3::new(x.x, 0.0, x.z).norm().to_bits() == wanted.to_bits() {
                return q;
            }
        }
    }
    panic!("boundary quaternion must be representable");
}

#[test]
fn hip_heading_cutoff_includes_point_two_and_excludes_its_previous_float() {
    let params = Params::default();
    let sample = sample(0);
    let mut refs = refs(0);
    let mut ridge = Ridge::new();
    ridge.set_torso(Some(2));
    for (length, expected) in [(0.2, true), (f64::from_bits(0.2f64.to_bits() - 1), false)] {
        refs.get_mut(&ReferenceId::Tracker(2)).unwrap().rotation = boundary_rotation(length);
        let frame = ridge.frame(&sample, &refs, &params).unwrap();
        assert_eq!(frame.mask & HIP_MASK != 0, expected);
    }
}

fn trained_hip_model() -> (
    Ridge,
    Params,
    TrackerSample,
    BTreeMap<ReferenceId, Reference>,
) {
    let params = Params {
        ridge_slots: 2,
        ridge_ready_samples: 40,
        outlier_m: 1e6,
        ..Params::default()
    };
    let mut ridge = Ridge::new();
    ridge.set_torso(Some(leg_body::WAIST));
    let mut previous = None;
    for i in 0..250 {
        let body = leg_body::body(i * 100_000);
        let sample = body.samples[2];
        let refs = body
            .references_for(sample.dev, &[])
            .into_iter()
            .map(|r| (r.id, r))
            .collect();
        let solves = ridge.solves;
        let frame = ridge.frame(&sample, &refs, &params).unwrap();
        assert_eq!(ridge.solves, solves);
        assert_eq!(
            ridge.observe(&frame, &sample, previous, &params),
            Observation::Accepted
        );
        assert!(ridge.last_solves <= 2);
        previous = Some(sample.position);
    }
    let body = leg_body::body(25_000_000);
    let sample = body.samples[2];
    let refs = body
        .references_for(sample.dev, &[])
        .into_iter()
        .map(|r| (r.id, r))
        .collect();
    (ridge, params, sample, refs)
}

#[test]
fn every_hip_subset_uses_only_its_own_rows_and_at_most_two_solves() {
    for (slot_count, refs_mode) in [(2, 0.0), (4, 1.0)] {
        let params = Params {
            ridge_slots: slot_count,
            ridge_refs: refs_mode,
            ridge_ready_samples: 40,
            outlier_m: 1e6,
            ..Params::default()
        };
        let slots = if slot_count == 2 {
            vec![
                ReferenceId::Tracker(leg_body::WAIST),
                ReferenceId::Tracker(leg_body::LEFT_ANKLE),
            ]
        } else {
            vec![
                ReferenceId::Left,
                ReferenceId::Tracker(leg_body::WAIST),
                ReferenceId::Tracker(leg_body::LEFT_ANKLE),
                ReferenceId::Vr(7),
            ]
        };
        let torso_slot = 1
            << slots
                .iter()
                .position(|id| *id == ReferenceId::Tracker(leg_body::WAIST))
                .unwrap();
        let missing_slot = 1
            << slots
                .iter()
                .position(|id| *id == ReferenceId::Tracker(leg_body::LEFT_ANKLE))
                .unwrap();
        let masks: Vec<u8> = (0..32)
            .filter(|mask| {
                mask & 15 < 1 << slot_count && (mask & 16 == 0 || mask & torso_slot != 0)
            })
            .collect();
        let mut ridge = Ridge::new();
        ridge.set_torso(Some(leg_body::WAIST));
        let mut histories: BTreeMap<u8, Vec<(u64, Vec<f64>, Vec3)>> = BTreeMap::new();
        let mut previous = None;
        for i in 0..250 {
            let body = leg_body::body(i * 100_000);
            let sample = body.samples[2];
            let mut refs: BTreeMap<_, _> = body
                .references_for(sample.dev, &[])
                .into_iter()
                .map(|r| (r.id, r))
                .collect();
            if slot_count == 4 {
                // Keep the same analytic controller pose, but qualify it as a
                // generic SteamVR source to exercise the maximum mixed shape.
                let controller = refs.remove(&ReferenceId::Right).unwrap();
                refs.insert(
                    ReferenceId::Vr(7),
                    Reference {
                        id: ReferenceId::Vr(7),
                        ..controller
                    },
                );
            }
            if (80..120).contains(&i) {
                refs.remove(&ReferenceId::Tracker(leg_body::LEFT_ANKLE));
            }
            let available = slots.iter().enumerate().fold(16, |mask, (slot, id)| {
                mask | if refs.contains_key(id) { 1 << slot } else { 0 }
            });
            let solves = ridge.solves;
            let frame = ridge.frame(&sample, &refs, &params).unwrap();
            assert_eq!(ridge.solves, solves, "frame preparation cannot solve");
            assert_eq!(frame.mask, available);
            if slot_count == 4 && !(80..120).contains(&i) {
                assert_eq!(frame.mask, 31);
                assert_eq!(frame.features(31).len(), 89);
            }
            let (values, target) = direct_features(&sample, &refs, &slots, leg_body::WAIST);
            for &mask in &masks {
                if mask & available == mask {
                    histories.entry(mask).or_default().push((
                        sample.at_us,
                        direct_indices(mask)
                            .into_iter()
                            .map(|i| values[i])
                            .collect(),
                        target,
                    ));
                }
            }
            assert_eq!(
                ridge.observe(&frame, &sample, previous, &params),
                Observation::Accepted
            );
            assert!(ridge.last_solves <= 2);
            previous = Some(sample.position);
        }
        assert_eq!(ridge.slots, slots);
        let status = ridge.status(&params);
        assert_eq!(status.subsets.len(), if slot_count == 2 { 6 } else { 24 });
        assert_eq!(
            status
                .subsets
                .iter()
                .map(|s| s.mask)
                .collect::<std::collections::BTreeSet<_>>(),
            masks.iter().copied().collect()
        );
        for subset in &status.subsets {
            let history = &histories[&subset.mask];
            assert_eq!(subset.samples, history.len() as u64);
            assert_eq!(
                subset.samples,
                if subset.mask & missing_slot == 0 {
                    250
                } else {
                    210
                }
            );
            assert_eq!(subset.coefficients.len(), direct_indices(subset.mask).len());
            if subset.mask == 31 {
                assert_eq!(subset.coefficients.len(), 89);
            }
            let internal = ridge
                .subsets
                .iter()
                .find(|s| s.mask == subset.mask)
                .unwrap();
            let expected = direct_fit(history, internal.solve_us.unwrap(), &params);
            let difference = subset
                .coefficients
                .iter()
                .flatten()
                .zip(expected.iter().flatten())
                .map(|(a, b)| (a - b).powi(2))
                .sum::<f64>()
                .sqrt();
            let norm = expected.iter().flatten().map(|x| x * x).sum::<f64>().sqrt();
            assert!(
                difference <= norm * 1e-6,
                "slots={slot_count} mask={} relative={}",
                subset.mask,
                difference / norm
            );
        }
    }
}

#[test]
fn candidate_ranks_slot_count_before_hip_and_hip_before_samples() {
    let (mut ridge, params, sample, refs) = trained_hip_model();
    let frame = ridge.frame(&sample, &refs, &params).unwrap();
    for subset in &mut ridge.subsets {
        if subset.mask != 3 && subset.mask != 17 {
            subset.coefficients = None;
        }
    }
    let Candidate::Available(candidate) = ridge.candidate(&frame, true, &params) else {
        panic!("two-slot candidate must be available");
    };
    assert_eq!(candidate.mask, 3);
    let hip = ridge.subsets.iter_mut().find(|s| s.mask == 19).unwrap();
    hip.coefficients = Some(Arc::new(vec![[0.0; 3]; 65]));
    hip.samples = params.ridge_ready_samples;
    let Candidate::Available(candidate) = ridge.candidate(&frame, true, &params) else {
        panic!("hip candidate must be available");
    };
    assert_eq!(candidate.mask, 19);
}

#[test]
fn assignment_change_discards_only_hip_models_and_hip_range() {
    let (mut ridge, params, sample, refs) = trained_hip_model();
    let before: Vec<_> = ridge
        .status(&params)
        .subsets
        .into_iter()
        .filter(|s| s.mask & HIP_MASK == 0)
        .collect();
    let sums = format!("{:?}", &ridge.subsets[..16]);
    let min: Vec<_> = ridge.min[..HIP_START].iter().map(|v| v.to_bits()).collect();
    let max: Vec<_> = ridge.max[..HIP_START].iter().map(|v| v.to_bits()).collect();
    ridge.set_torso(Some(leg_body::WAIST));
    assert_eq!(format!("{:?}", &ridge.subsets[..16]), sums);
    assert_eq!(
        ridge.min[..HIP_START]
            .iter()
            .map(|v| v.to_bits())
            .collect::<Vec<_>>(),
        min
    );
    assert_eq!(
        ridge.max[..HIP_START]
            .iter()
            .map(|v| v.to_bits())
            .collect::<Vec<_>>(),
        max
    );
    assert!(ridge.min[HIP_START..].iter().all(|v| *v == f64::INFINITY));
    assert!(
        ridge.max[HIP_START..]
            .iter()
            .all(|v| *v == f64::NEG_INFINITY)
    );
    let frame = ridge.frame(&sample, &refs, &params).unwrap();
    assert!(frame.mask & HIP_MASK != 0);
    for hip in ridge.subsets.iter().filter(|s| s.mask & HIP_MASK != 0) {
        assert_eq!(hip.samples, 0);
        assert!(hip.coefficients.is_none() && hip.starts.is_empty());
        assert_eq!(hip.weight, 0.0);
        assert!(hip.gram.iter().all(|x| *x == 0.0));
        assert!(hip.rhs.iter().flatten().all(|x| *x == 0.0));
        assert!(hip.model_error.iter().all(|x| x.count == 0));
        assert!(hip.errors.iter().all(Option::is_none));
    }
    let after: Vec<_> = ridge
        .status(&params)
        .subsets
        .into_iter()
        .filter(|s| s.mask & HIP_MASK == 0)
        .collect();
    assert_eq!(after, before);
}

#[test]
fn hip_features_participate_in_live_and_frozen_range_checks() {
    let (mut ridge, params, sample, refs) = trained_hip_model();
    let mut frame = ridge.frame(&sample, &refs, &params).unwrap();
    let Candidate::Available(frozen) = ridge.candidate(&frame, true, &params) else {
        panic!("trained H candidate must be available");
    };
    assert!(frozen.mask & HIP_MASK != 0);
    frame.values[HIP_START] = ridge.max[HIP_START] + params.ridge_range_margin;
    assert!(ridge.in_range(&frame, frozen.mask, &params));
    assert!(frozen.in_range(&frame, &params));
    frame.values[HIP_START] = frame.values[HIP_START].next_up();
    assert!(!ridge.in_range(&frame, frozen.mask, &params));
    assert!(!frozen.in_range(&frame, &params));
    assert!(matches!(
        ridge.candidate(&frame, true, &params),
        Candidate::OutOfRange
    ));
}

#[test]
fn assigning_parts_preserves_non_hip_outlier_timing_and_legacy_state() {
    let (mut ridge, params, _, _) = trained_hip_model();
    ridge.outlier_since = Some(1_000_000);
    ridge.observed_us = Some(2_000_000);
    ridge.outliers = 7;
    let before = (
        format!("{:?}", &ridge.subsets[..16]),
        ridge.outlier_since,
        ridge.observed_us,
        ridge.outliers,
        ridge.solves,
        ridge.last_solves,
        ridge.slots.clone(),
    );
    ridge.set_torso(Some(leg_body::WAIST));
    assert_eq!(
        before,
        (
            format!("{:?}", &ridge.subsets[..16]),
            ridge.outlier_since,
            ridge.observed_us,
            ridge.outliers,
            ridge.solves,
            ridge.last_solves,
            ridge.slots.clone(),
        )
    );
    assert_eq!(ridge.status(&params).outliers, 7);
}
