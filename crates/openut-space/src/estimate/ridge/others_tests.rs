//! The model without the tracker's own rotation: SB-4 (5).

use super::le17_tests::{direct_features, direct_fit};
use super::leg_body::{LEFT_ANKLE, RIGHT_ANKLE, WAIST, body};
use super::*;

const SLOTS: [ReferenceId; 2] = [
    ReferenceId::Tracker(WAIST),
    ReferenceId::Tracker(LEFT_ANKLE),
];

type Rows = Vec<(u64, Vec<f64>, Vec3)>;

/// The feature list without the nine own values (11 to 19) and without the 18
/// hip values that contain the own rotation (71 to 88).
fn kept(mask: u8) -> Vec<usize> {
    let mut kept: Vec<_> = (0..11).collect();
    for slot in 0..2 {
        if mask & (1 << slot) != 0 {
            kept.extend(20 + 12 * slot..32 + 12 * slot);
        }
    }
    if mask & HIP_MASK != 0 {
        kept.extend(68..71);
    }
    kept
}

/// Four separate fits of three targets: the position and each rotation row.
fn direct(rows: &Rows, until_us: u64, mask: u8, params: &Params) -> Vec<[f64; 12]> {
    let fits: Vec<_> = (0..4)
        .map(|target| {
            let rows: Rows = rows
                .iter()
                .map(|(at_us, values, position)| {
                    let target = match target {
                        0 => *position,
                        row => {
                            let start = 11 + 3 * (row - 1);
                            Vec3::new(values[start], values[start + 1], values[start + 2])
                        }
                    };
                    let values = kept(mask).into_iter().map(|i| values[i]).collect();
                    (*at_us, values, target)
                })
                .collect();
            direct_fit(&rows, until_us, params)
        })
        .collect();
    (0..kept(mask).len())
        .map(|i| std::array::from_fn(|k| fits[k / 3][i][k % 3]))
        .collect()
}

/// One sample of the right ankle every 0.1 seconds.
fn learn(ridge: &mut Ridge, from_us: u64, count: u64, params: &Params) -> Rows {
    (0..count)
        .map(|i| {
            let at_us = from_us + i * 100_000;
            let body = body(at_us);
            let sample = body.samples[2];
            let refs = body
                .references_for(RIGHT_ANKLE, &[])
                .into_iter()
                .map(|r| (r.id, r))
                .collect();
            let frame = ridge.frame(&sample, &refs, params).unwrap();
            assert_eq!(ridge.slots, SLOTS);
            assert_eq!(
                ridge.observe(&frame, &sample, None, params),
                Observation::Accepted
            );
            let (values, target) = direct_features(&sample, &refs, &SLOTS, WAIST);
            (at_us, values, target)
        })
        .collect()
}

fn assert_close(actual: &[[f64; 12]], expected: &[[f64; 12]], mask: u8) {
    assert_eq!(actual.len(), expected.len());
    for (i, (actual, expected)) in actual.iter().zip(expected).enumerate() {
        for (k, (actual, expected)) in actual.iter().zip(expected).enumerate() {
            assert!(
                (actual - expected).abs() < 1e-6,
                "mask={mask} input={i} target={k}: {actual} {expected}"
            );
        }
    }
}

fn ridge() -> (Ridge, Params) {
    let params = Params {
        outlier_m: 1e6,
        ..Params::default()
    };
    let mut ridge = Ridge::new();
    ridge.set_torso(Some(WAIST));
    (ridge, params)
}

#[test]
fn every_subset_matches_a_separate_fit_without_the_own_rotation() {
    let (mut ridge, params) = ridge();
    let rows = learn(&mut ridge, 0, 900, &params);
    let until_us = rows.last().unwrap().0;
    for mask in [0, 1, 2, 3, 1 | HIP_MASK, 3 | HIP_MASK] {
        let model = ridge.others_model(mask, &params).unwrap();
        assert_close(
            &model.coefficients,
            &direct(&rows, until_us, mask, &params),
            mask,
        );
    }
    assert!(ridge.others_model(2 | HIP_MASK, &params).is_none());
}

#[test]
fn an_accepted_prior_has_the_same_share_as_in_the_ordinary_fit() {
    let (mut before, params) = ridge();
    let params = Params {
        prior_weight: 60.0,
        ..params
    };
    let old = learn(&mut before, 0, 600, &params);
    let (mut ridge, _) = super::others_tests::ridge();
    let from_us = 20_000_000_000;
    let new = learn(&mut ridge, from_us, 300, &params);
    let until_us = new.last().unwrap().0;
    let mask = 3 | HIP_MASK;
    let saved = before.subsets.iter().find(|s| s.mask == mask).unwrap();
    ridge.prior_models.insert(
        mask,
        PriorModel {
            gram: saved.saved_gram.iter().map(|v| v / 600.0).collect(),
            rhs: saved
                .saved_rhs
                .iter()
                .map(|v| v.map(|v| v / 600.0))
                .collect(),
            min: saved.saved_min.clone(),
            max: saved.saved_max.clone(),
            coefficients: None,
            attempted: true,
            failed: false,
        },
    );
    let alone = ridge.others_model(mask, &params).unwrap();
    assert_close(
        &alone.coefficients,
        &direct(&new, until_us, mask, &params),
        mask,
    );
    // `prior_early` mixes before the prior is judged, here as well.
    let early = Params {
        prior_early: 1.0,
        ..params.clone()
    };
    ridge.prior_state = PriorState::Checking;
    let unjudged = ridge.others_model(mask, &params).unwrap();
    assert_eq!(unjudged.coefficients, alone.coefficients);
    let watched = ridge.others_model(mask, &early).unwrap();
    ridge.prior_state = PriorState::Accepted;
    let mixed = ridge.others_model(mask, &params).unwrap();
    assert_eq!(watched.coefficients, mixed.coefficients);
    assert_eq!(watched.range, mixed.range);
    // Each old sample weighs 60 / 600. Give it the age that has this weight.
    let age_us = (10.0_f64.ln() * params.ridge_tau_s * 1e6).round() as u64;
    let rows: Rows = old
        .into_iter()
        .map(|(_, values, target)| (until_us - age_us, values, target))
        .chain(new)
        .collect();
    assert_close(
        &mixed.coefficients,
        &direct(&rows, until_us, mask, &params),
        mask,
    );
}
