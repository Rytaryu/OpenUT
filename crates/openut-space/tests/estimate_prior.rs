//! LE-18 acceptance on the unchanged LE-10/LE-15 three-tracker corpus.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use openut_space::estimate::{
    EstimateOutput, Estimator, Gate, Method, Params, Part, PartPrior, Phase, PriorSnapshot,
    PriorState, Reference, ReferenceId, RidgeSubsetStatus, SubsetPrior, TrackerSample,
};
use openut_space::{Mat3, Quat, Vec3};

#[path = "common/loss_ridge_body.rs"]
mod leg;

const START_US: u64 = 20_000_000;
const TICK_US: u64 = 100_000;

fn params() -> Params {
    Params {
        // A ten-minute synthetic night still exercises every unchanged motion.
        prior_min_samples: 600,
        ..Params::default()
    }
}

fn configured(params: Params, prior: Option<PriorSnapshot>, reverse: bool) -> Estimator {
    let mut e = Estimator::new(params).unwrap();
    e.set_method(Method::Ridge);
    e.set_gate(Gate::Turn);
    e.set_calibrated(true, 0);
    e.observe_floor(0.0);
    if let Some(prior) = prior {
        e.set_prior(prior).unwrap();
    }
    // Slots follow first availability, independently of the reference slice's
    // order. Prepare-only calls allocate them without contributing a sample.
    let frame = leg::body(START_US);
    for sample in frame.samples {
        let mut trackers: Vec<_> = frame
            .references_for(sample.dev, &[])
            .into_iter()
            .filter(|r| matches!(r.id, ReferenceId::Tracker(_)))
            .collect();
        trackers.sort_by_key(|r| r.id);
        let first = if reverse {
            trackers.last()
        } else {
            trackers.first()
        }
        .unwrap();
        let hmd = frame.references[0];
        e.prepare(sample, &[hmd, *first]);
    }
    e
}

fn bits(v: Vec3) -> [u64; 3] {
    [v.x, v.y, v.z].map(f64::to_bits)
}

fn assert_output_bits(actual: &EstimateOutput, expected: &EstimateOutput) {
    assert_eq!(bits(actual.position), bits(expected.position));
    assert_eq!(bits(actual.velocity), bits(expected.velocity));
    assert_eq!(
        [
            actual.rotation.w,
            actual.rotation.x,
            actual.rotation.y,
            actual.rotation.z
        ]
        .map(f64::to_bits),
        [
            expected.rotation.w,
            expected.rotation.x,
            expected.rotation.y,
            expected.rotation.z
        ]
        .map(f64::to_bits)
    );
    assert_eq!(actual.state, expected.state);
    assert_eq!(actual.phase, expected.phase);
    assert_eq!(actual.events, expected.events);
    assert_eq!(actual.clamped, expected.clamped);
}

fn step(e: &mut Estimator, sample: TrackerSample, refs: &[Reference]) -> EstimateOutput {
    let before = e.ridge_status(sample.dev).map_or(0, |s| s.solves);
    let mut out = e.prepare(sample, refs);
    assert_eq!(e.ridge_status(sample.dev).map_or(0, |s| s.solves), before);
    out.events.extend(e.learn(sample, refs));
    let after = e.ridge_status(sample.dev).unwrap();
    assert!(after.solves.saturating_sub(before) <= 2);
    assert!(after.last_solves <= 2);
    out
}

fn first_night() -> &'static PriorSnapshot {
    static PRIOR: OnceLock<PriorSnapshot> = OnceLock::new();
    PRIOR.get_or_init(|| {
        let mut e = configured(params(), None, false);
        for tick in 0..6000 {
            let frame = leg::body(START_US + tick * TICK_US);
            for sample in frame.samples {
                step(&mut e, sample, &frame.references_for(sample.dev, &[]));
            }
        }
        let prior = e.prior_snapshot();
        prior.validate().unwrap();
        assert_eq!(prior.parts.len(), 3);
        assert!(prior.parts.iter().all(|p| p.samples >= 600));
        prior
    })
}

fn swap(snapshot: &PriorSnapshot, a: Part, b: Part) -> PriorSnapshot {
    let label = |part| {
        if part == a {
            b
        } else if part == b {
            a
        } else {
            part
        }
    };
    let mut result = snapshot.clone();
    for part in &mut result.parts {
        part.part = label(part.part);
        for subset in &mut part.subsets {
            let old = subset.clone();
            let mut blocks: Vec<_> = old
                .references
                .iter()
                .copied()
                .enumerate()
                .map(|(i, p)| (label(p), i))
                .collect();
            blocks.sort_by_key(|p| p.0);
            let mut order: Vec<_> = (0..20).collect();
            for &(_, index) in &blocks {
                order.extend(20 + index * 12..32 + index * 12);
            }
            order.extend(20 + old.references.len() * 12..old.rhs.len());
            subset.references = blocks.iter().map(|p| p.0).collect();
            subset.rhs = order.iter().map(|&i| old.rhs[i]).collect();
            subset.min = order.iter().map(|&i| old.min[i]).collect();
            subset.max = order.iter().map(|&i| old.max[i]).collect();
            subset.gram = (0..order.len())
                .flat_map(|i| {
                    let order = &order;
                    let gram = &old.gram;
                    (0..=i).map(move |j| gram[packed(order[i], order[j])])
                })
                .collect();
        }
    }
    result.parts.sort_by_key(|p| p.part);
    result
}

#[test]
fn correct_prior_is_checked_on_one_hundred_samples_and_prepares_early() {
    let mut e = configured(params(), Some(first_night().clone()), true);
    let mut decisions = BTreeMap::new();
    let mut saw_early_ready = false;
    for tick in 0..450 {
        let frame = leg::body(START_US + tick * TICK_US);
        for sample in frame.samples {
            step(&mut e, sample, &frame.references_for(sample.dev, &[]));
            let status = e.prior_status(sample.dev);
            if matches!(status.state, PriorState::Checking) {
                assert!(status.samples < 100, "{status:?}");
            }
            for event in e.take_prior_events() {
                assert!(event.accepted, "{event:?}");
                let checked = e.prior_status(event.dev);
                assert_eq!(checked.samples, 100);
                assert!(checked.error_m.unwrap() <= 0.10);
                assert!(decisions.insert(event.dev, event).is_none());
            }
            if status.state == PriorState::Accepted {
                let ridge = e.ridge_status(sample.dev).unwrap();
                saw_early_ready |= ridge.subsets.iter().any(|s| s.ready && s.samples < 600);
            }
        }
    }
    assert_eq!(decisions.len(), 3);
    assert!(saw_early_ready);
}

#[test]
fn swapped_priors_are_rejected_and_match_no_prior_bits() {
    for (a, b) in [(Part::Left, Part::Right), (Part::Torso, Part::Right)] {
        let mut prior = swap(first_night(), a, b);
        // A torso/ankle swap also moves H to a different semantic role. Keep
        // the ordinary subsets so this remains a valid, but wrong, record.
        if a == Part::Torso {
            for part in &mut prior.parts {
                part.subsets.retain(|s| !s.hip);
            }
        }
        prior.validate().unwrap();
        let p = if a == Part::Torso {
            Params {
                ridge_hip: 0.0,
                ..params()
            }
        } else {
            params()
        };
        let mut wrong = configured(p.clone(), Some(prior), true);
        let mut none = configured(p, None, true);
        let mut rejected = BTreeMap::new();
        let affected = [device(a), device(b)];
        for tick in 0..1100 {
            let frame = leg::body(START_US + tick * TICK_US);
            let lost: &[u32] = match tick {
                700..800 => &affected[..1],
                800..900 => &affected[1..],
                900..1000 => &affected,
                _ => &[],
            };
            for mut sample in frame.samples {
                if lost.contains(&sample.dev) {
                    sample.status = 4;
                    sample.state = 1;
                }
                let refs = frame.references_for(sample.dev, lost);
                assert_output_bits(
                    &step(&mut wrong, sample, &refs),
                    &step(&mut none, sample, &refs),
                );
                for event in wrong.take_prior_events() {
                    if event.part != a && event.part != b {
                        continue;
                    }
                    assert!(!event.accepted, "swap {a:?}/{b:?}: {event:?}");
                    assert_eq!(wrong.prior_status(event.dev).samples, 100);
                    rejected.insert(event.dev, event.error_m);
                }
            }
        }
        assert_eq!(rejected.len(), 2, "swap {a:?}/{b:?}: {rejected:?}");
    }
}

#[test]
fn default_hip_features_keep_a_torso_ankle_swap_from_being_used() {
    let mut prior = swap(first_night(), Part::Torso, Part::Right);
    for record in &mut prior.parts {
        // H requires a torso reference and cannot predict the torso. A role
        // swap can leave no saved full-A(t) combination for an ankle: §15.5
        // then deliberately counts no check sample and never mixes its prior.
        record.subsets.retain(|s| {
            !s.hip || (record.part != Part::Torso && s.references.contains(&Part::Torso))
        });
    }
    prior.validate().unwrap();
    let mut wrong = configured(params(), Some(prior), true);
    let mut none = configured(params(), None, true);
    for tick in 0..1100 {
        let frame = leg::body(START_US + tick * TICK_US);
        let lost: &[u32] = if (700..1000).contains(&tick) {
            &[leg::RIGHT_ANKLE]
        } else {
            &[]
        };
        for mut sample in frame.samples {
            if lost.contains(&sample.dev) {
                sample.status = 4;
                sample.state = 1;
            }
            let refs = frame.references_for(sample.dev, lost);
            assert_output_bits(
                &step(&mut wrong, sample, &refs),
                &step(&mut none, sample, &refs),
            );
            for dev in [leg::WAIST, leg::RIGHT_ANKLE] {
                assert_ne!(wrong.prior_status(dev).state, PriorState::Accepted);
            }
        }
    }
    assert_eq!(wrong.prior_status(leg::WAIST).state, PriorState::Rejected);
    assert_eq!(wrong.prior_status(leg::WAIST).samples, 100);
    assert_eq!(
        wrong.prior_status(leg::RIGHT_ANKLE).state,
        PriorState::Checking
    );
    assert_eq!(wrong.prior_status(leg::RIGHT_ANKLE).samples, 0);
}

#[test]
fn prior_zero_matches_an_unloaded_estimator_bit_for_bit() {
    let p = Params {
        prior: 0.0,
        ..params()
    };
    let mut loaded = configured(p.clone(), Some(first_night().clone()), true);
    let mut empty = configured(p, None, true);
    for tick in 0..1100 {
        let frame = leg::body(START_US + tick * TICK_US);
        let lost: &[u32] = if (700..1000).contains(&tick) {
            &[leg::RIGHT_ANKLE]
        } else {
            &[]
        };
        for mut sample in frame.samples {
            if lost.contains(&sample.dev) {
                sample.status = 4;
                sample.state = 1;
            }
            let refs = frame.references_for(sample.dev, lost);
            assert_output_bits(
                &step(&mut loaded, sample, &refs),
                &step(&mut empty, sample, &refs),
            );
        }
    }
    assert!(loaded.take_prior_events().is_empty());
}

#[test]
fn prior_benefit_for_thirty_second_losses_starting_at_twenty_through_eighty_seconds() {
    let mut with = configured(params(), Some(first_night().clone()), true);
    let mut without = configured(params(), None, true);
    let mut snapshots = Vec::new();
    for tick in 0..=800 {
        if tick >= 200 && tick % 100 == 0 {
            snapshots.push((tick / 10, with.clone(), without.clone()));
        }
        if tick == 800 {
            break;
        }
        let frame = leg::body(START_US + tick * TICK_US);
        for sample in frame.samples {
            let refs = frame.references_for(sample.dev, &[]);
            step(&mut with, sample, &refs);
            step(&mut without, sample, &refs);
        }
    }
    let mut sum_with = 0.0;
    let mut sum_without = 0.0;
    for (start_s, mut with, mut without) in snapshots {
        let mut errors = [0.0; 2];
        for tick in 0..300 {
            let frame = leg::body(START_US + start_s * 1_000_000 + tick * TICK_US);
            for mut sample in frame.samples {
                if sample.dev == leg::RIGHT_ANKLE {
                    sample.status = 4;
                    sample.state = 1;
                }
                let refs = frame.references_for(sample.dev, &[leg::RIGHT_ANKLE]);
                let a = step(&mut with, sample, &refs);
                let b = step(&mut without, sample, &refs);
                if sample.dev == leg::RIGHT_ANKLE {
                    errors[0] += (a.position - sample.position).norm();
                    errors[1] += (b.position - sample.position).norm();
                }
            }
        }
        errors.iter_mut().for_each(|e| *e /= 300.0);
        println!(
            "LE18 body=A ridge,gate=turn loss_start_s={start_s} duration_s=30 with_prior_mean_m={:.12} without_prior_mean_m={:.12}",
            errors[0], errors[1]
        );
        sum_with += errors[0];
        sum_without += errors[1];
    }
    let with = sum_with / 7.0;
    let without = sum_without / 7.0;
    println!(
        "LE18 body=A ridge,gate=turn seven_losses with_prior_mean_m={with:.12} without_prior_mean_m={without:.12}"
    );
    assert!(
        with < without,
        "LE18(8) requires a design addendum if the unchanged body fails: with={with}, without={without}"
    );
}

fn packed(i: usize, j: usize) -> usize {
    let (i, j) = if i >= j { (i, j) } else { (j, i) };
    i * (i + 1) / 2 + j
}

fn part(dev: u32) -> Part {
    match dev {
        leg::WAIST => Part::Torso,
        leg::LEFT_ANKLE => Part::Left,
        leg::RIGHT_ANKLE => Part::Right,
        _ => panic!("fixture has only three trackers"),
    }
}

fn device(part: Part) -> u32 {
    match part {
        Part::Torso => leg::WAIST,
        Part::Left => leg::LEFT_ANKLE,
        Part::Right => leg::RIGHT_ANKLE,
    }
}

fn combination(slots: &[ReferenceId], subset: &RidgeSubsetStatus) -> (Vec<Part>, Vec<usize>) {
    let mut blocks: Vec<_> = slots
        .iter()
        .enumerate()
        .filter(|(i, _)| subset.mask & (1 << i) != 0)
        .enumerate()
        .map(|(compact, (_, id))| {
            let ReferenceId::Tracker(dev) = id else {
                panic!("tracker-only fixture");
            };
            (part(*dev), compact)
        })
        .collect();
    blocks.sort_by_key(|b| b.0);
    let mut order: Vec<_> = (0..20).collect();
    for &(_, compact) in &blocks {
        order.extend(20 + compact * 12..32 + compact * 12);
    }
    if subset.mask & 16 != 0 {
        order.extend(20 + blocks.len() * 12..41 + blocks.len() * 12);
    }
    (blocks.into_iter().map(|b| b.0).collect(), order)
}

fn matrix_features(z: &mut Vec<f64>, matrix: Mat3) {
    z.extend(matrix.rows.into_iter().flatten());
}

// Construct the documented canonical features directly from source poses. No
// ridge feature builder, sufficient-statistic export, or Cholesky is reused.
fn canonical_features(
    frame: &leg::Body,
    sample: TrackerSample,
    references: &[Part],
    hip: bool,
) -> (Vec<f64>, [f64; 3]) {
    let hmd = frame.references[0];
    let forward = hmd
        .rotation
        .normalized()
        .unwrap()
        .rotate(Vec3::new(0.0, 0.0, -1.0));
    let heading = Vec3::new(forward.x, 0.0, forward.z);
    let heading = heading * heading.norm().recip();
    let yaw = Mat3::new([
        [-heading.z, 0.0, -heading.x],
        [0.0, 1.0, 0.0],
        [heading.x, 0.0, -heading.z],
    ]);
    let inverse = yaw.transpose();
    let rotation = sample.rotation.normalized().unwrap().to_matrix();
    let mut z = vec![1.0, hmd.position.y];
    matrix_features(
        &mut z,
        inverse * hmd.rotation.normalized().unwrap().to_matrix(),
    );
    matrix_features(&mut z, inverse * rotation);
    for &reference in references {
        let r = frame
            .samples
            .iter()
            .find(|s| part(s.dev) == reference)
            .unwrap();
        let p = inverse * (r.position - hmd.position);
        z.extend([p.x, p.y, p.z]);
        matrix_features(
            &mut z,
            inverse * r.rotation.normalized().unwrap().to_matrix(),
        );
    }
    if hip {
        let waist = frame.samples[0];
        let wr = waist.rotation.normalized().unwrap().to_matrix();
        let heading = wr * Vec3::new(1.0, 0.0, 0.0);
        let heading = Vec3::new(heading.x, 0.0, heading.z);
        let heading = heading * heading.norm().recip();
        let wy = Mat3::new([
            [-heading.z, 0.0, -heading.x],
            [0.0, 1.0, 0.0],
            [heading.x, 0.0, -heading.z],
        ]);
        let p = wy.transpose() * (hmd.position - waist.position);
        z.extend([p.x, p.y, p.z]);
        matrix_features(&mut z, wy.transpose() * rotation);
        matrix_features(&mut z, wr.transpose() * rotation);
    }
    let target = inverse * (sample.position - hmd.position);
    (z, [target.x, target.y, target.z])
}

#[derive(Default)]
struct Sums {
    gram: Vec<Vec<f64>>,
    rhs: Vec<[f64; 3]>,
    weight: f64,
    at_us: Option<u64>,
}

impl Sums {
    fn add(&mut self, z: &[f64], y: [f64; 3], at_us: u64, tau_s: f64) {
        if self.rhs.is_empty() {
            self.rhs = vec![[0.0; 3]; z.len()];
            self.gram = vec![vec![0.0; z.len()]; z.len()];
        }
        let decay = self
            .at_us
            .map_or(1.0, |t| (-((at_us - t) as f64) / 1e6 / tau_s).exp());
        self.weight = self.weight * decay + 1.0;
        for (i, &zi) in z.iter().enumerate() {
            for (j, &zj) in z.iter().enumerate() {
                self.gram[i][j] = self.gram[i][j] * decay + zi * zj;
            }
            for (k, &yk) in y.iter().enumerate() {
                self.rhs[i][k] = self.rhs[i][k] * decay + zi * yk;
            }
        }
        self.at_us = Some(at_us);
    }

    fn mixed(&self, prior: &SubsetPrior, p: &Params) -> Vec<[f64; 3]> {
        let mut matrix = self.gram.clone();
        let mut rhs = self.rhs.clone();
        for i in 0..rhs.len() {
            for j in 0..rhs.len() {
                matrix[i][j] += p.prior_weight * prior.gram[packed(i, j)];
            }
            if i != 0 {
                matrix[i][i] += p.ridge_mu * (self.weight + p.prior_weight);
            }
            for k in 0..3 {
                rhs[i][k] += p.prior_weight * prior.rhs[i][k];
            }
        }
        // Independent dense Gaussian elimination with partial pivoting.
        for column in 0..rhs.len() {
            let pivot = (column..rhs.len())
                .max_by(|&a, &b| matrix[a][column].abs().total_cmp(&matrix[b][column].abs()))
                .unwrap();
            assert!(matrix[pivot][column].abs() > 1e-12);
            matrix.swap(column, pivot);
            rhs.swap(column, pivot);
            for row in column + 1..rhs.len() {
                let factor = matrix[row][column] / matrix[column][column];
                for j in column..rhs.len() {
                    matrix[row][j] -= factor * matrix[column][j];
                }
                for k in 0..3 {
                    rhs[row][k] -= factor * rhs[column][k];
                }
            }
        }
        let mut result = vec![[0.0; 3]; rhs.len()];
        for i in (0..rhs.len()).rev() {
            for k in 0..3 {
                let sum: f64 = (i + 1..rhs.len())
                    .map(|j| matrix[i][j] * result[j][k])
                    .sum();
                result[i][k] = (rhs[i][k] - sum) / matrix[i][i];
            }
        }
        result
    }
}

#[test]
fn changed_slot_allocation_matches_direct_canonical_mixed_solver() {
    let prior = first_night();
    let p = params();
    let mut e = configured(p.clone(), Some(prior.clone()), true);
    let mut sums: BTreeMap<(u32, u8), Sums> = BTreeMap::new();
    let mut compared = BTreeMap::new();
    for tick in 0..450 {
        let frame = leg::body(START_US + tick * TICK_US);
        for sample in frame.samples {
            let before = e.ridge_status(sample.dev).unwrap();
            step(&mut e, sample, &frame.references_for(sample.dev, &[]));
            let after = e.ridge_status(sample.dev).unwrap();
            for subset in &after.subsets {
                let previous = before.subsets.iter().find(|s| s.mask == subset.mask);
                let old_samples = previous.map_or(0, |s| s.samples);
                let key = (sample.dev, subset.mask);
                if subset.samples < old_samples {
                    sums.remove(&key);
                }
                let (references, order) = combination(&after.slots, subset);
                if subset.samples > old_samples {
                    assert_eq!(subset.samples, old_samples + 1);
                    let (z, y) =
                        canonical_features(&frame, sample, &references, subset.mask & 16 != 0);
                    sums.entry(key)
                        .or_default()
                        .add(&z, y, sample.at_us, p.ridge_tau_s);
                }
                let changed = previous.is_none_or(|s| s.coefficients != subset.coefficients);
                if e.prior_status(sample.dev).state != PriorState::Accepted
                    || !subset.ready
                    || !changed
                {
                    continue;
                }
                let record = prior
                    .parts
                    .iter()
                    .find(|r| r.part == part(sample.dev))
                    .unwrap();
                let prior = record
                    .subsets
                    .iter()
                    .find(|s| s.references == references && s.hip == (subset.mask & 16 != 0))
                    .unwrap();
                let expected = sums.get(&key).unwrap().mixed(prior, &p);
                let actual: Vec<_> = order.iter().map(|&i| subset.coefficients[i]).collect();
                let difference: f64 = actual
                    .iter()
                    .flatten()
                    .zip(expected.iter().flatten())
                    .map(|(a, b)| (a - b).powi(2))
                    .sum();
                let magnitude: f64 = expected.iter().flatten().map(|b| b * b).sum();
                let relative = (difference / magnitude).sqrt();
                assert!(
                    relative <= 1e-6,
                    "dev={} mask={} relative={relative}",
                    sample.dev,
                    subset.mask
                );
                compared.insert(key, relative);
            }
        }
    }
    assert!(
        compared
            .keys()
            .any(|&(dev, mask)| dev == leg::RIGHT_ANKLE && mask == 19)
    );
    assert_eq!(
        e.ridge_status(leg::RIGHT_ANKLE).unwrap().slots,
        vec![
            ReferenceId::Tracker(leg::LEFT_ANKLE),
            ReferenceId::Tracker(leg::WAIST)
        ]
    );
    assert_eq!(
        compared.len(),
        prior.parts.iter().map(|p| p.subsets.len()).sum::<usize>(),
        "every saved combination must be checked: {compared:?}"
    );
    println!(
        "LE18 canonical_mixed_combinations={} maximum_relative_coefficient_error={:.12}",
        compared.len(),
        compared.values().copied().fold(0.0, f64::max)
    );
}

fn constant_frame(at_us: u64, torso_x: f64) -> leg::Body {
    let positions = [
        Vec3::new(torso_x, 0.875, 0.0),
        Vec3::new(-0.125, 0.125, 0.0),
        Vec3::new(0.125, 0.125, 0.0),
    ];
    let samples = std::array::from_fn(|i| TrackerSample {
        dev: i as u32 + 1,
        at_us,
        status: 2,
        position: positions[i],
        rotation: Quat::IDENTITY,
        velocity: Vec3::ZERO,
        state: 0,
    });
    let hmd = Reference {
        id: ReferenceId::Hmd,
        at_us,
        position: Vec3::new(0.0, 1.625, 0.0),
        rotation: Quat::IDENTITY,
        valid: true,
        worn: Some(true),
    };
    let mut references = vec![hmd];
    references.extend(samples.iter().map(|s| Reference {
        id: ReferenceId::Tracker(s.dev),
        position: s.position,
        worn: None,
        ..hmd
    }));
    leg::Body {
        samples,
        references,
    }
}

fn exact_torso_prior() -> PriorSnapshot {
    // A diagonal positive-definite system has an exactly known prior-only
    // solution: the unpenalized intercept predicts (0, -0.75, 0) from HMD.
    let subsets = [vec![], vec![Part::Left, Part::Right]]
        .into_iter()
        .map(|references| {
            let d = 20 + 12 * references.len();
            let mut gram = vec![0.0; d * (d + 1) / 2];
            for i in 0..d {
                gram[packed(i, i)] = 1.0;
            }
            let mut rhs = vec![[0.0; 3]; d];
            rhs[0] = [0.0, -0.75, 0.0];
            SubsetPrior {
                fit: None,
                references,
                hip: false,
                samples: 600,
                gram,
                rhs,
                min: vec![-10.0; d],
                max: vec![10.0; d],
            }
        })
        .collect();
    PriorSnapshot {
        parts: vec![PartPrior {
            part: Part::Torso,
            samples: 600,
            subsets,
        }],
    }
}

#[test]
fn one_hundredth_sample_accepts_rmse_exactly_point_ten() {
    let p = Params {
        ref_guard_jump_m: 10.0,
        ..params()
    };
    let mut e = configured(p, Some(exact_torso_prior()), false);
    let mut decision = None;
    for tick in 0..400 {
        let before = e.prior_status(leg::WAIST);
        // One unit residual followed by 99 zero residuals gives exactly
        // sqrt(1 / 100) == 0.10, avoiding accumulated decimal-rounding noise.
        let x = if before.state == PriorState::Checking && before.samples == 0 {
            1.0
        } else {
            0.0
        };
        let frame = constant_frame(START_US + tick * TICK_US, x);
        for sample in frame.samples {
            step(&mut e, sample, &frame.references_for(sample.dev, &[]));
        }
        let status = e.prior_status(leg::WAIST);
        if status.samples < 100 {
            assert_ne!(status.state, PriorState::Accepted);
        }
        for event in e.take_prior_events() {
            assert_eq!(event.dev, leg::WAIST);
            assert_eq!(status.samples, 100);
            assert_eq!(event.error_m.to_bits(), 0.10_f64.to_bits());
            assert!(event.accepted);
            decision = Some(event);
        }
    }
    assert!(decision.is_some());
}

#[test]
fn accepted_prior_extends_range_and_recognition_reset_discards_early_readiness() {
    let mut e = configured(params(), Some(exact_torso_prior()), false);
    for tick in 0..350 {
        let frame = constant_frame(START_US + tick * TICK_US, 0.0);
        for sample in frame.samples {
            step(&mut e, sample, &frame.references_for(sample.dev, &[]));
        }
    }
    assert_eq!(e.prior_status(leg::WAIST).state, PriorState::Accepted);
    let ready = e.ridge_status(leg::WAIST).unwrap();
    assert!(ready.subsets.iter().any(|s| s.ready && s.samples < 600));
    let mut frame = constant_frame(START_US + 35_000_000, 0.0);
    let mut sample = frame.samples[0];
    sample.status = 4;
    sample.state = 1;
    e.prepare(sample, &frame.references_for(sample.dev, &[leg::WAIST]));
    // The live night only saw HMD height 1.625 and identity rotation. Both
    // changes are outside that range, but inside the prior's [-10, 10].
    sample.at_us += TICK_US;
    sample.rotation = leg::rx(20.0_f64.to_radians());
    for reference in &mut frame.references {
        reference.at_us = sample.at_us;
        if reference.id == ReferenceId::Hmd {
            reference.position.y += 0.25;
        }
    }
    let out = e.prepare(sample, &frame.references_for(sample.dev, &[leg::WAIST]));
    assert_eq!(out.phase, Phase::Estimating, "{out:?}");
    assert_eq!(
        e.diagnostics(leg::WAIST).unwrap().ridge_active_mask,
        Some(3)
    );
    let before = e
        .ridge_status(leg::WAIST)
        .unwrap()
        .subsets
        .into_iter()
        .find(|s| s.mask == 0)
        .unwrap();
    assert!(before.ready && before.samples < 600);
    e.forget_reference(ReferenceId::Tracker(leg::LEFT_ANKLE), sample.at_us + 1);
    assert_ne!(e.prior_status(leg::WAIST).state, PriorState::Accepted);
    assert!(
        e.ridge_status(leg::WAIST)
            .is_none_or(|r| r.subsets.iter().all(|s| !s.ready))
    );
    let base = e
        .ridge_status(leg::WAIST)
        .unwrap()
        .subsets
        .into_iter()
        .find(|s| s.mask == 0)
        .unwrap();
    assert_eq!(
        base.samples, before.samples,
        "recognition reset must retain this night's base sums"
    );
    assert!(
        base.coefficients.is_empty(),
        "the discarded mixed coefficients must not survive"
    );
    let frame = constant_frame(sample.at_us + TICK_US, 0.0);
    for sample in frame.samples {
        step(&mut e, sample, &frame.references_for(sample.dev, &[]));
    }
    assert!(
        e.ridge_status(leg::WAIST)
            .unwrap()
            .subsets
            .iter()
            .all(|s| !s.ready && s.samples < 600)
    );
}

/// The record of a session in which the part was worn `offset` away from here,
/// in the horizontal frame of the HMD.
fn displaced(snapshot: &PriorSnapshot, part: Part, offset: [f64; 3]) -> PriorSnapshot {
    let mut result = snapshot.clone();
    for record in result.parts.iter_mut().filter(|p| p.part == part) {
        for subset in &mut record.subsets {
            for i in 0..subset.rhs.len() {
                let mean = subset.gram[packed(i, 0)];
                for (value, metres) in subset.rhs[i].iter_mut().zip(offset) {
                    *value += metres * mean;
                }
            }
        }
    }
    result.validate().unwrap();
    result
}

fn early() -> Params {
    Params {
        prior_early: 1.0,
        ..params()
    }
}

fn mixed(e: &Estimator, dev: u32) -> usize {
    let status = e.ridge_status(dev).unwrap();
    status
        .subsets
        .iter()
        .filter(|s| e.ridge_uses_prior(dev, s.mask))
        .count()
}

#[test]
fn an_early_prior_is_mixed_from_the_first_solutions_after_the_parts_are_known() {
    let mut e = configured(early(), Some(first_night().clone()), true);
    let mut calls = BTreeMap::new();
    let mut accepted = BTreeMap::new();
    for tick in 0..600 {
        let frame = leg::body(START_US + tick * TICK_US);
        for sample in frame.samples {
            let known = e.parts_status().right.is_some() && e.parts_status().left.is_some();
            let samples = |e: &Estimator| {
                e.ridge_status(sample.dev)
                    .map_or(0, |s| s.subsets[0].samples)
            };
            let before = samples(&e);
            step(&mut e, sample, &frame.references_for(sample.dev, &[]));
            if !known {
                // Deciding the parts and learning can share one call.
                assert!(mixed(&e, sample.dev) <= 2);
            } else if samples(&e) > before {
                // Two solutions per call, for six subsets of a foot and four of
                // the torso.
                let calls = calls.entry(sample.dev).or_insert(0_usize);
                *calls += 1;
                let all = if sample.dev == leg::WAIST { 4 } else { 6 };
                assert!(mixed(&e, sample.dev) >= all.min(*calls * 2), "{sample:?}");
            }
            for event in e.take_prior_events() {
                assert!(event.accepted && event.error_m <= 0.2, "{event:?}");
                assert_eq!(e.prior_status(event.dev).samples, 300);
                assert!(accepted.insert(event.dev, event).is_none());
            }
        }
    }
    assert_eq!(accepted.len(), 3);
    assert_eq!(e.learning_rule_totals().removed_priors, 0);
}

#[test]
fn an_early_prior_which_does_not_fit_is_removed_after_three_hundred_samples() {
    // 0.3 m passes for a sample, while 0.8 m makes every pose an outlier.
    for (metres, keep) in [(0.3, 0.0), (0.8, 0.0), (0.8, 1.0)] {
        let p = Params {
            outlier_keep: keep,
            ..early()
        };
        let prior = displaced(first_night(), Part::Left, [metres, 0.0, 0.0]);
        let mut e = configured(p, Some(prior), true);
        let mut removed = None;
        let mut used = false;
        for tick in 0..1500 {
            let frame = leg::body(START_US + tick * TICK_US);
            for sample in frame.samples {
                step(&mut e, sample, &frame.references_for(sample.dev, &[]));
                for event in e.take_prior_events() {
                    assert_eq!(event.accepted, event.dev != leg::LEFT_ANKLE, "{event:?}");
                    if !event.accepted {
                        assert!(removed.replace(tick).is_none());
                        assert!((event.error_m - metres).abs() < 0.05, "{event:?}");
                        assert_eq!(e.prior_status(event.dev).samples, 300);
                    }
                }
                if sample.dev == leg::LEFT_ANKLE {
                    let mixed = mixed(&e, sample.dev) > 0;
                    used |= mixed;
                    assert!(!mixed || removed.is_none(), "{metres} {tick}");
                }
            }
        }
        assert!(used);
        let tick = removed.expect("the record does not fit");
        assert!(tick < 600, "{tick}");
        assert_eq!(e.prior_status(leg::LEFT_ANKLE).state, PriorState::Rejected);
        assert_eq!(
            e.learning_rule_statistics(leg::LEFT_ANKLE).removed_priors,
            1
        );
        assert_eq!(e.learning_rule_totals().removed_priors, 1);
        // The session's own samples are enough again.
        let ridge = e.ridge_status(leg::LEFT_ANKLE).unwrap();
        assert!(ridge.subsets[0].ready && ridge.subsets[0].sigma_m < 0.3);
    }
}

#[test]
fn an_early_prior_without_the_full_subset_is_still_judged() {
    let mut prior = displaced(first_night(), Part::Left, [0.4, 0.0, 0.0]);
    for record in &mut prior.parts {
        record.subsets.retain(|s| s.references.len() < 2);
    }
    let mut e = configured(early(), Some(prior), true);
    for tick in 0..600 {
        let frame = leg::body(START_US + tick * TICK_US);
        for sample in frame.samples {
            step(&mut e, sample, &frame.references_for(sample.dev, &[]));
        }
    }
    assert_eq!(e.prior_status(leg::LEFT_ANKLE).state, PriorState::Rejected);
    assert_eq!(e.prior_status(leg::RIGHT_ANKLE).state, PriorState::Accepted);
    assert_eq!(mixed(&e, leg::LEFT_ANKLE), 0);
}

#[test]
fn an_early_prior_which_cannot_be_solved_does_not_hold_up_the_session() {
    let mut broken = first_night().clone();
    for subset in broken.parts.iter_mut().flat_map(|p| &mut p.subsets) {
        subset.gram[0] = -100.0;
    }
    broken.validate().unwrap();
    let mut e = configured(early(), Some(broken), true);
    let mut none = configured(early(), None, true);
    for tick in 0..900 {
        let frame = leg::body(START_US + tick * TICK_US);
        for sample in frame.samples {
            let refs = frame.references_for(sample.dev, &[]);
            step(&mut e, sample, &refs);
            step(&mut none, sample, &refs);
        }
    }
    for dev in [leg::WAIST, leg::LEFT_ANKLE, leg::RIGHT_ANKLE] {
        let ready = |e: &Estimator| {
            let status = e.ridge_status(dev).unwrap();
            let ready: Vec<_> = status.subsets.iter().map(|s| s.ready).collect();
            ready
        };
        assert_eq!(mixed(&e, dev), 0);
        assert!(ready(&none).contains(&true));
        assert_eq!(ready(&e), ready(&none));
    }
}
