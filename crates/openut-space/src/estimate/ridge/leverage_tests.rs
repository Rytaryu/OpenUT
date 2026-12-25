//! LE-30 (4): the leverage follows its formula and changes nothing.

use super::*;
use crate::estimate::{Estimator, Method};

/// `xᵀ A⁻¹ x` by Gauss-Jordan elimination, without the production Cholesky.
fn quadratic(mut a: Vec<Vec<f64>>, x: &[f64]) -> f64 {
    let n = x.len();
    let mut y = x.to_vec();
    for col in 0..n {
        let pivot = (col..n)
            .max_by(|&i, &j| a[i][col].abs().total_cmp(&a[j][col].abs()))
            .unwrap();
        a.swap(col, pivot);
        y.swap(col, pivot);
        let row = a[col].clone();
        for i in (0..n).filter(|&i| i != col) {
            let factor = a[i][col] / row[col];
            for (value, pivot) in a[i].iter_mut().zip(&row).skip(col) {
                *value -= factor * pivot;
            }
            y[i] -= factor * y[col];
        }
    }
    (0..n).map(|i| x[i] * y[i] / a[i][i]).sum()
}

#[test]
fn a_small_matrix_gives_the_value_of_the_formula() {
    // [[4, 1], [1, 3]] and z = (1, 2): zᵀ A⁻¹ z = (3 - 4 + 16) / 11.
    let lower = factor(&[4.0, 1.0, 3.0], 2).unwrap();
    let value = leverage(&lower, 2.0, vec![1.0, 2.0]).unwrap();
    assert!((value - 2.0 * 15.0 / 11.0 / 2.0).abs() < 1e-9);
    // Three features, two of them penalized: A = G + 0.5 * 3 * diag(0, 1, 1).
    let gram = [[3.0, 1.0, -1.0], [1.0, 2.0, 0.5], [-1.0, 0.5, 4.0]];
    let mut full: Vec<Vec<f64>> = gram.iter().map(|row| row.to_vec()).collect();
    full[1][1] += 1.5;
    full[2][2] += 1.5;
    let packed: Vec<f64> = (0..3).flat_map(|i| full[i][..=i].to_vec()).collect();
    let z = [1.0, -0.7, 2.5];
    let lower = factor(&packed, 3).unwrap();
    let value = leverage(&lower, 3.0, z.to_vec()).unwrap();
    assert!((value - 3.0 * quadratic(full, &z) / 3.0).abs() < 1e-9);
    // Nothing to answer with when the matrix has no factor.
    assert!(factor(&[0.0], 1).is_none());
    assert!(leverage(&[f64::MIN_POSITIVE], 1.0, vec![1.0]).is_none());
}

/// Trains one ridge on the walking and sitting leg, like the engine does.
fn trained(until_s: u64) -> (Ridge, Params, Vec<(u64, Frame)>) {
    let params = Params::default();
    let mut ridge = Ridge::new();
    let mut frames = Vec::new();
    for tenth in 0..until_s * 10 {
        let body = leg_body::body(tenth * 100_000);
        let (sample, refs) = input(&body, leg_body::LEFT_ANKLE);
        let frame = ridge.frame(&sample, &refs, &params).unwrap();
        let observed = ridge.observe(&frame, &sample, Some(sample.position), &params);
        assert!(matches!(observed, Observation::Accepted));
        frames.push((sample.at_us, frame));
    }
    (ridge, params, frames)
}

fn input(body: &leg_body::Body, dev: u32) -> (TrackerSample, BTreeMap<ReferenceId, Reference>) {
    let sample = body.samples.iter().find(|sample| sample.dev == dev);
    let refs = body.references_for(dev, &[]);
    (
        *sample.unwrap(),
        refs.into_iter().map(|r| (r.id, r)).collect(),
    )
}

#[test]
fn leverage_uses_the_forgotten_sums_and_averages_at_most_one_over_training() {
    let (ridge, params, frames) = trained(90);
    let learned = ridge.learned(&params).unwrap();
    // The first of the ready combinations is the one with every reference.
    let mask = learned.subsets[0].mask;
    assert_eq!(mask, frames.last().unwrap().1.mask);
    let last_us = frames.last().unwrap().0;
    let d = dimension(mask);
    let mut matrix = vec![vec![0.0; d]; d];
    let mut weight = 0.0;
    let samples: Vec<_> = frames
        .iter()
        .filter(|(_, frame)| frame.mask & mask == mask)
        .map(|(at_us, frame)| {
            let age = (last_us - at_us) as f64 / 1e6;
            let w = (-age / params.ridge_tau_s).exp();
            (w, frame.features(mask))
        })
        .collect();
    for (w, z) in &samples {
        weight += w;
        for i in 0..d {
            for j in 0..d {
                matrix[i][j] += w * z[i] * z[j];
            }
        }
    }
    for (i, row) in matrix.iter_mut().enumerate().skip(1) {
        row[i] += params.ridge_mu * weight;
    }
    let expected = |z: &[f64]| weight * quadratic(matrix.clone(), z) / d as f64;
    for tenth in [10, 333, 899] {
        let body = leg_body::body(tenth * 100_000);
        let (sample, refs) = input(&body, leg_body::LEFT_ANKLE);
        let value = learned.leverage(&sample, &refs, &params).unwrap();
        let z = frames[tenth as usize].1.features(mask);
        assert!((value - expected(&z)).abs() < 1e-9, "{tenth}: {value}");
    }
    let lower = learned.subsets[0].lower.get().unwrap().as_ref().unwrap();
    let mean = samples
        .iter()
        .map(|(w, z)| w * leverage(lower, weight, z.clone()).unwrap())
        .sum::<f64>()
        / weight;
    assert!(mean > 0.1 && mean <= 1.0, "{mean}");
}

#[test]
fn leverage_adds_a_mixed_record_and_needs_a_ready_model() {
    let (mut ridge, params, frames) = trained(65);
    let before = ridge.learned(&params).unwrap();
    let body = leg_body::body(64_000_000);
    let (sample, refs) = input(&body, leg_body::LEFT_ANKLE);
    let mask = before.subsets[0].mask;
    let d = dimension(mask);
    // A record whose mean product is the identity.
    let gram: Vec<f64> = (0..d)
        .flat_map(|i| (0..=i).map(move |j| f64::from(u8::from(i == j))))
        .collect();
    ridge.prior_models.insert(
        mask,
        PriorModel {
            gram: gram.clone(),
            rhs: vec![[0.0; 3]; d],
            min: vec![0.0; d],
            max: vec![0.0; d],
            coefficients: None,
            attempted: true,
            failed: false,
        },
    );
    // It counts only from the moment when it is mixed into the solution.
    let value = |ridge: &Ridge| {
        let learned = ridge.learned(&params).unwrap();
        learned.leverage(&sample, &refs, &params).unwrap()
    };
    let unmixed = before.leverage(&sample, &refs, &params).unwrap();
    assert_eq!(value(&ridge).to_bits(), unmixed.to_bits());
    let subset = ridge.subsets.iter_mut().find(|s| s.mask == mask).unwrap();
    subset.mixed = true;
    let weight = subset.weight + params.prior_weight;
    let mut matrix = vec![vec![0.0; d]; d];
    for i in 0..d {
        for j in 0..=i {
            let mut value = subset.gram[packed(i, j)] + params.prior_weight * gram[packed(i, j)];
            if i == j && i > 0 {
                value += params.ridge_mu * weight;
            }
            matrix[i][j] = value;
            matrix[j][i] = value;
        }
    }
    let z = frames[640].1.features(mask);
    let expected = weight * quadratic(matrix, &z) / d as f64;
    assert!((value(&ridge) - expected).abs() < 1e-9);
    assert!((expected - unmixed).abs() > 1e-3);
    // Later samples do not reach an earlier copy, and without its references
    // the combination gives way to a smaller one.
    let few = refs
        .iter()
        .filter(|(id, _)| **id == ReferenceId::Hmd)
        .map(|(id, reference)| (*id, *reference))
        .collect();
    let small = before.leverage(&sample, &few, &params).unwrap();
    assert!((small - unmixed).abs() > 1e-6);
    assert!(
        before
            .leverage(&sample, &BTreeMap::new(), &params)
            .is_none()
    );
    assert!(trained(59).0.learned(&params).is_none());
}

#[test]
fn asking_for_the_leverage_changes_neither_state_nor_output() {
    let mut asked = Estimator::new(Params::default()).unwrap();
    asked.set_method(Method::Ridge);
    asked.set_calibrated(true, 0);
    let mut plain = asked.clone();
    let mut answers = 0;
    for tenth in 0..700_u64 {
        let body = leg_body::body(tenth * 100_000);
        for sample in body.samples {
            let refs = body.references_for(sample.dev, &[]);
            if tenth % 100 == 0 || tenth > 690 {
                let learned = asked.ridge_learned(sample.dev);
                answers += u32::from(learned.is_some_and(|learned| {
                    asked.ridge_leverage(&learned, &sample, &refs).is_some()
                }));
            }
            assert_eq!(asked.step(sample, &refs), plain.step(sample, &refs));
        }
    }
    assert!(answers >= 24, "{answers}");
    assert_eq!(format!("{asked:?}"), format!("{plain:?}"));
}
