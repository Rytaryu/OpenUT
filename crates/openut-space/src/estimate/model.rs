//! Weighted joint fitting and frozen-model, simulated-loss scoring.

use std::collections::VecDeque;

use crate::{Quat, Vec3};

use super::{Offset, Params, Reference, TrackerSample};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Observation {
    Accepted,
    Outlier,
    /// An outlier learned with `outlier_keep`, after `outlier_reset_s` of
    /// them. `first` marks the pose at which the model would be discarded.
    Kept {
        first: bool,
    },
    Reset,
    Invalid,
}

impl Observation {
    /// The model now contains the pose.
    pub(super) fn learned(self) -> bool {
        matches!(self, Self::Accepted | Self::Kept { .. })
    }

    /// Outliers have just lasted `outlier_reset_s`, whether or not the model
    /// survives that.
    pub(super) fn reached_long_run(self) -> bool {
        matches!(self, Self::Reset | Self::Kept { first: true })
    }
}

#[derive(Clone, Copy, Debug)]
struct Mean {
    sum: f64,
    weight: f64,
    last_us: Option<u64>,
    count: u64,
}

impl Default for Mean {
    fn default() -> Self {
        Self {
            sum: 0.0,
            weight: 0.0,
            last_us: None,
            count: 0,
        }
    }
}

impl Mean {
    fn add(&mut self, square: f64, at_us: u64, tau_s: f64) {
        let decay = self
            .last_us
            .map_or(1.0, |last| forgetting(at_us.saturating_sub(last), tau_s));
        self.sum = self.sum * decay + square;
        self.weight = self.weight * decay + 1.0;
        self.last_us = Some(at_us);
        self.count = self.count.saturating_add(1);
    }

    fn value(self) -> Option<f64> {
        (self.weight > 0.0).then(|| self.sum / self.weight)
    }
}

#[derive(Clone, Copy, Debug)]
struct Start {
    at_us: u64,
    position: Vec3,
    theta: [f64; 8],
    offset: Offset,
}

/// The most recent horizon comparison, useful to the evaluation adapter.
/// These vectors stay in memory; event records expose only aggregate errors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ScoreError {
    pub(super) start_us: u64,
    pub(super) at_us: u64,
    pub(super) model: Vec3,
    pub(super) hold: Vec3,
    pub(super) theta: [f64; 8],
    pub(super) offset: Offset,
}

/// A pair of tracker and reference. Its history covers only the longest
/// scoring horizon plus one second; no recording or IO is involved.
#[derive(Clone, Debug)]
pub(super) struct Pair {
    gram: [[f64; 8]; 8],
    rhs: [f64; 8],
    squared_target: f64,
    weight: f64,
    theta: [f64; 8],
    factor: Option<([[f64; 8]; 8], f64)>,
    samples: u64,
    outliers: u64,
    last_observed_us: Option<u64>,
    last_fit_us: Option<u64>,
    last_solve_us: Option<u64>,
    outlier_since_us: Option<u64>,
    /// The current run of outliers is being learned.
    keeping: bool,
    residual: Mean,
    model_error: [Mean; 2],
    hold_error: [Mean; 2],
    starts: VecDeque<Start>,
    last_errors: [Option<ScoreError>; 2],
}

impl Default for Pair {
    fn default() -> Self {
        Self::new()
    }
}

impl Pair {
    pub(super) fn new() -> Self {
        Self {
            gram: [[0.0; 8]; 8],
            rhs: [0.0; 8],
            squared_target: 0.0,
            weight: 0.0,
            theta: [0.0; 8],
            factor: None,
            samples: 0,
            outliers: 0,
            last_observed_us: None,
            last_fit_us: None,
            last_solve_us: None,
            outlier_since_us: None,
            keeping: false,
            residual: Mean::default(),
            model_error: [Mean::default(); 2],
            hold_error: [Mean::default(); 2],
            starts: VecDeque::new(),
            last_errors: [None; 2],
        }
    }

    pub(super) fn clear(&mut self) {
        *self = Self::new();
    }

    /// Unavailable references break a continuous outlier interval. They do
    /// not erase an otherwise useful model (temporary occlusion is expected).
    pub(super) fn interrupt(&mut self) {
        self.outlier_since_us = None;
        self.keeping = false;
    }

    pub(super) fn samples(&self) -> u64 {
        self.samples
    }

    pub(super) fn outliers(&self) -> u64 {
        self.outliers
    }

    pub(super) fn pairs(&self) -> [u64; 2] {
        self.model_error.map(|mean| mean.count)
    }

    pub(super) fn theta(&self) -> [f64; 8] {
        self.theta
    }

    pub(super) fn mixture(&self) -> Option<JointMix> {
        let (lower, weight) = self.factor?;
        Some(JointMix {
            theta: self.theta,
            sigma: self.sigma(),
            lower,
            weight,
        })
    }

    pub(super) fn last_errors(&self) -> [Option<ScoreError>; 2] {
        self.last_errors
    }

    pub(super) fn sigma(&self) -> f64 {
        self.residual.value().unwrap_or(0.0).sqrt()
    }

    pub(super) fn score(&self) -> Option<f64> {
        score(self.model_error)
    }

    pub(super) fn hold_score(&self) -> Option<f64> {
        score(self.hold_error)
    }

    pub(super) fn ready(&self, params: &Params) -> bool {
        self.samples >= params.ready_samples
            && self.model_error[1].count >= params.ready_pairs
            && self.score().is_some_and(|score| score <= params.use_max_m)
    }

    /// Called only for downsampled, settled, tracked samples. A start captures
    /// the PRE-observation theta and sigma, so later refits cannot improve a
    /// simulated loss retroactively. `previous_position` is the output of the
    /// immediately preceding pose, and is absent unless it too was tracked.
    pub(super) fn observe(
        &mut self,
        sample: &TrackerSample,
        reference: &Reference,
        previous_position: Option<Vec3>,
        params: &Params,
    ) -> Observation {
        if self
            .last_observed_us
            .is_some_and(|last| sample.at_us <= last)
            || !finite(sample.position)
            || !finite(reference.position)
            || sample.rotation.normalized().is_none()
            || reference.rotation.normalized().is_none()
        {
            self.interrupt();
            return Observation::Invalid;
        }
        self.last_observed_us = Some(sample.at_us);
        self.last_errors = [None; 2];
        let predicted = predict(self.theta, reference, sample.rotation);
        let residual = sample.position - predicted;
        let square = residual.dot(residual);
        if !square.is_finite() {
            self.interrupt();
            return Observation::Invalid;
        }
        let sigma = self.sigma();
        let mut kept = None;
        if self.ready(params) && square.sqrt() > params.outlier_m.max(params.outlier_sigma * sigma)
        {
            self.outliers = self.outliers.saturating_add(1);
            let since = *self.outlier_since_us.get_or_insert(sample.at_us);
            if !long_run(sample.at_us.saturating_sub(since), params) {
                return Observation::Outlier;
            }
            if params.outlier_keep == 0.0 {
                let outliers = self.outliers;
                self.clear();
                self.outliers = outliers;
                return Observation::Reset;
            }
            let first = !std::mem::replace(&mut self.keeping, true);
            kept = Some(Observation::Kept { first });
        } else {
            self.interrupt();
        }

        // Compute bounded, finite candidate sums before changing the model.
        let rows = design(reference, sample.rotation);
        let target = sample.position - reference.position;
        let target = [target.x, target.y, target.z];
        let decay = self.last_fit_us.map_or(1.0, |last| {
            forgetting(sample.at_us.saturating_sub(last), params.fit_tau_s)
        });
        let gram = std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                self.gram[i][j] * decay + rows.iter().map(|row| row[i] * row[j]).sum::<f64>()
            })
        });
        let rhs = std::array::from_fn(|i| {
            self.rhs[i] * decay
                + rows
                    .iter()
                    .zip(target)
                    .map(|(row, y)| row[i] * y)
                    .sum::<f64>()
        });
        let squared_target =
            self.squared_target * decay + target.iter().map(|y| y * y).sum::<f64>();
        let weight = self.weight * decay + 1.0;
        if !gram.iter().flatten().all(|v| v.is_finite())
            || !rhs.iter().all(|v| v.is_finite())
            || !squared_target.is_finite()
            || !weight.is_finite()
        {
            return Observation::Invalid;
        }

        // A kept outlier trains the model, but says nothing about its quality.
        if kept.is_none()
            && let Some(position) = previous_position.filter(|position| finite(*position))
        {
            self.starts.push_back(Start {
                at_us: sample.at_us,
                position,
                theta: self.theta,
                offset: Offset::new(position - predicted, sigma, params),
            });
        }
        let retained_us = micros(params.horizon_s.into_iter().fold(0.0_f64, f64::max) + 1.0);
        while self
            .starts
            .front()
            .is_some_and(|start| sample.at_us.saturating_sub(start.at_us) > retained_us)
        {
            self.starts.pop_front();
        }
        let horizons = params.horizon_s.into_iter().enumerate();
        for (index, horizon_s) in horizons.filter(|_| kept.is_none()) {
            let Some(target_us) = sample.at_us.checked_sub(micros(horizon_s)) else {
                continue;
            };
            let Some(start) = self
                .starts
                .iter()
                .rev()
                .find(|start| start.at_us <= target_us)
            else {
                continue;
            };
            let elapsed = seconds(sample.at_us.saturating_sub(start.at_us));
            if elapsed > horizon_s + 0.2 {
                continue;
            }
            let modeled = predict(start.theta, reference, sample.rotation)
                + start.offset.value(elapsed, params);
            let e_model = modeled - sample.position;
            let e_hold = start.position - sample.position;
            let model_square = e_model.dot(e_model);
            let hold_square = e_hold.dot(e_hold);
            if model_square.is_finite() && hold_square.is_finite() {
                self.last_errors[index] = Some(ScoreError {
                    start_us: start.at_us,
                    at_us: sample.at_us,
                    model: e_model,
                    hold: e_hold,
                    theta: start.theta,
                    offset: start.offset,
                });
                self.model_error[index].add(model_square, sample.at_us, params.score_tau_s);
                self.hold_error[index].add(hold_square, sample.at_us, params.score_tau_s);
            }
        }

        self.gram = gram;
        self.rhs = rhs;
        self.squared_target = squared_target;
        self.weight = weight;
        self.samples = self.samples.saturating_add(1);
        self.last_fit_us = Some(sample.at_us);
        if kept.is_none() {
            self.residual.add(square, sample.at_us, params.score_tau_s);
        }
        if self
            .last_solve_us
            .is_none_or(|last| sample.at_us.saturating_sub(last) >= 1_000_000)
        {
            let mut matrix = gram;
            for (i, row) in matrix.iter_mut().enumerate() {
                row[i] += params.ridge * weight;
            }
            if let Some((theta, lower)) = solve_factored(matrix, rhs) {
                self.theta = theta;
                self.factor = params.uses_loss_variance().then_some((lower, weight));
            }
            self.last_solve_us = Some(sample.at_us);
        }
        kept.unwrap_or(Observation::Accepted)
    }
}

/// Whether outliers have continued long enough to discard the model, or to
/// learn them with `outlier_keep`.
pub(super) fn long_run(elapsed_us: u64, params: &Params) -> bool {
    let elapsed_s = seconds(elapsed_us);
    if params.outlier_keep == 1.0 {
        elapsed_s > params.outlier_reset_s
    } else {
        elapsed_s >= params.outlier_reset_s
    }
}

fn score(means: [Mean; 2]) -> Option<f64> {
    let value = ((means[0].value()? + means[1].value()?) * 0.5).sqrt();
    value.is_finite().then_some(value)
}

fn forgetting(elapsed_us: u64, tau_s: f64) -> f64 {
    if tau_s.is_infinite() && tau_s.is_sign_positive() {
        1.0
    } else if tau_s > 0.0 {
        (-seconds(elapsed_us) / tau_s).exp()
    } else {
        0.0
    }
}

fn seconds(elapsed_us: u64) -> f64 {
    elapsed_us as f64 / 1_000_000.0
}

fn micros(seconds: f64) -> u64 {
    (seconds * 1_000_000.0) as u64
}

fn finite(vector: Vec3) -> bool {
    [vector.x, vector.y, vector.z]
        .into_iter()
        .all(f64::is_finite)
}

fn design(reference: &Reference, rotation: Quat) -> [[f64; 8]; 3] {
    let r = reference.rotation.to_matrix().rows;
    let s = rotation.to_matrix().rows;
    std::array::from_fn(|i| {
        [
            r[i][0],
            r[i][1],
            r[i][2],
            s[i][0],
            s[i][1],
            s[i][2],
            f64::from(i == 1),
            if i == 1 { reference.position.y } else { 0.0 },
        ]
    })
}

pub(super) fn predict(theta: [f64; 8], reference: &Reference, rotation: Quat) -> Vec3 {
    let rows = design(reference, rotation);
    let [x, y, z] = rows.map(|row| row.into_iter().zip(theta).map(|(a, x)| a * x).sum::<f64>());
    reference.position + Vec3::new(x, y, z)
}

/// Cholesky factorization, forward substitution, then back substitution.
/// Singular, indefinite and non-finite systems leave the previous fit intact.
/// A fixed joint fit and the factor retained by that exact coefficient solve.
#[derive(Clone, Debug)]
pub(super) struct JointMix {
    pub(super) theta: [f64; 8],
    pub(super) sigma: f64,
    lower: [[f64; 8]; 8],
    weight: f64,
}
impl JointMix {
    pub(super) fn leverage(&self, reference: &Reference, rotation: Quat) -> Option<f64> {
        let mut sum = 0.0;
        for mut row in design(reference, rotation) {
            for i in 0..8 {
                row[i] = (row[i] - (0..i).map(|j| self.lower[i][j] * row[j]).sum::<f64>())
                    / self.lower[i][i];
            }
            sum += row.iter().map(|x| x * x).sum::<f64>();
        }
        let value = self.weight * sum / 8.0;
        value.is_finite().then_some(value)
    }

    pub(super) fn variance(
        &self,
        reference: &Reference,
        rotation: Quat,
        params: &Params,
    ) -> Option<f64> {
        self.variance_at_leverage(self.leverage(reference, rotation)?, params)
    }

    pub(super) fn variance_at_leverage(&self, leverage: f64, params: &Params) -> Option<f64> {
        let variance =
            self.sigma.max(0.01).powi(2) * (1.0 + params.mix_gain * (leverage - 1.0).max(0.0));
        variance.is_finite().then_some(variance)
    }
}

#[cfg(test)]
fn solve(matrix: [[f64; 8]; 8], rhs: [f64; 8]) -> Option<[f64; 8]> {
    solve_factored(matrix, rhs).map(|(solution, _)| solution)
}
fn solve_factored(matrix: [[f64; 8]; 8], rhs: [f64; 8]) -> Option<([f64; 8], [[f64; 8]; 8])> {
    let mut lower = [[0.0; 8]; 8];
    for i in 0..8 {
        for j in 0..=i {
            let remainder = matrix[i][j] - (0..j).map(|k| lower[i][k] * lower[j][k]).sum::<f64>();
            lower[i][j] = if i == j {
                if !remainder.is_finite() || remainder <= 0.0 {
                    return None;
                }
                remainder.sqrt()
            } else {
                remainder / lower[j][j]
            };
            if !lower[i][j].is_finite() {
                return None;
            }
        }
    }
    let mut forward = [0.0; 8];
    for i in 0..8 {
        forward[i] = (rhs[i] - (0..i).map(|j| lower[i][j] * forward[j]).sum::<f64>()) / lower[i][i];
    }
    let mut solution = [0.0; 8];
    for i in (0..8).rev() {
        solution[i] =
            (forward[i] - (i + 1..8).map(|j| lower[j][i] * solution[j]).sum::<f64>()) / lower[i][i];
    }
    solution
        .into_iter()
        .all(f64::is_finite)
        .then_some((solution, lower))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::estimate::ReferenceId;

    fn input(at_us: u64, x: f64) -> (TrackerSample, Reference) {
        (
            TrackerSample {
                dev: 1,
                at_us,
                status: 2,
                position: Vec3::new(x, 1.0, 0.0),
                rotation: Quat::IDENTITY,
                velocity: Vec3::ZERO,
                state: 0,
            },
            Reference {
                id: ReferenceId::Hmd,
                at_us,
                position: Vec3::new(x, 1.0, 0.0),
                rotation: Quat::IDENTITY,
                valid: true,
                worn: None,
            },
        )
    }

    #[test]
    fn cholesky_solves_dense_positive_definite_system() {
        let basis: [[f64; 8]; 8] = std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                if i == j {
                    2.0
                } else {
                    ((i + j + 1) as f64).sin() * 0.1
                }
            })
        });
        let matrix: [[f64; 8]; 8] = std::array::from_fn(|i| {
            std::array::from_fn(|j| (0..8).map(|k| basis[k][i] * basis[k][j]).sum())
        });
        let expected = [0.03, -0.1, 0.08, 0.05, -0.25, 0.10, 0.02, -0.1];
        let rhs = matrix.map(|row| row.into_iter().zip(expected).map(|(a, x)| a * x).sum());
        let actual = solve(matrix, rhs).unwrap();
        for (actual, expected) in actual.into_iter().zip(expected) {
            assert!((actual - expected).abs() < 1e-12);
        }
    }

    #[test]
    fn singular_indefinite_and_nonfinite_systems_are_rejected() {
        assert_eq!(solve([[0.0; 8]; 8], [0.0; 8]), None);
        let mut identity: [[f64; 8]; 8] =
            std::array::from_fn(|i| std::array::from_fn(|j| f64::from(i == j)));
        identity[4][4] = -1.0;
        assert_eq!(solve(identity, [0.0; 8]), None);
        identity[4][4] = f64::INFINITY;
        assert_eq!(solve(identity, [0.0; 8]), None);
    }

    #[test]
    fn forgetting_mean_matches_hand_calculation_at_irregular_intervals() {
        let mut mean = Mean::default();
        mean.add(1.0, 1_000_000, 2.0);
        mean.add(9.0, 2_000_000, 2.0);
        mean.add(4.0, 5_000_000, 2.0);
        let first = (-2.0_f64).exp();
        let second = (-1.5_f64).exp();
        let expected = (first + 9.0 * second + 4.0) / (first + second + 1.0);
        assert!((mean.value().unwrap() - expected).abs() < 1e-12);
        assert_eq!(mean.count, 3);
        assert_eq!(forgetting(1_000_000, f64::INFINITY), 1.0);
        assert_eq!(forgetting(1_000_000, 0.0), 0.0);
    }

    #[test]
    fn scores_capture_the_starting_fit_and_preceding_output() {
        let params = Params::default();
        let mut pair = Pair::new();
        let (sample, reference) = input(1_000_000, 0.0);
        let previous = Vec3::new(0.07, 1.0, 0.0);
        assert_eq!(
            pair.observe(&sample, &reference, Some(previous), &params),
            Observation::Accepted
        );
        // A later fit must not alter the theta stored with the 1-second start.
        pair.theta[0] = 0.23;
        let (sample, reference) = input(4_000_000, 0.5);
        pair.observe(&sample, &reference, Some(sample.position), &params);
        let error = pair.last_errors()[0].unwrap();
        assert_eq!(error.start_us, 1_000_000);
        assert_eq!(error.theta, [0.0; 8]);
        assert!((error.model.x - 0.07 * (-0.3_f64).exp()).abs() < 1e-12);
        assert!((error.hold.x - (0.07 - 0.5)).abs() < 1e-12);
        assert_eq!(error.offset.initial, Vec3::new(0.07, 0.0, 0.0));
        assert!(!error.offset.fixing);
    }

    #[test]
    fn frozen_scoring_preserves_the_linear_correction_branch() {
        let params = Params::default();
        let mut pair = Pair::new();
        let (sample, reference) = input(1_000_000, 0.0);
        pair.observe(&sample, &reference, Some(Vec3::new(4.0, 1.0, 0.0)), &params);
        let (sample, reference) = input(4_000_000, 0.5);
        pair.observe(&sample, &reference, Some(sample.position), &params);
        let error = pair.last_errors()[0].unwrap();
        assert!(error.offset.fixing);
        assert!((error.model.x - 1.0).abs() < 1e-12);
    }

    #[test]
    fn horizon_boundary_is_inclusive_and_old_starts_are_bounded() {
        let params = Params::default();
        let mut pair = Pair::new();
        for i in 0..1_000 {
            let (sample, reference) = input(i * 100_000, (i as f64 * 0.01).sin());
            pair.observe(&sample, &reference, Some(sample.position), &params);
            assert!(pair.starts.len() <= 311);
            if i == 29 {
                assert!(pair.last_errors()[0].is_none());
            }
            if i == 30 {
                assert_eq!(pair.last_errors()[0].unwrap().start_us, 0);
            }
            if i == 300 {
                assert_eq!(pair.last_errors()[1].unwrap().start_us, 0);
            }
        }
        assert_eq!(pair.pairs(), [970, 700]);
        assert_eq!(pair.samples(), 1_000);
    }

    #[test]
    fn invalid_and_backwards_inputs_do_not_change_fitted_values() {
        let params = Params::default();
        let mut pair = Pair::new();
        let (sample, reference) = input(1_000_000, 0.0);
        pair.observe(&sample, &reference, Some(sample.position), &params);
        let theta = pair.theta();
        let (sample, reference) = input(999_999, 0.1);
        assert_eq!(
            pair.observe(&sample, &reference, None, &params),
            Observation::Invalid
        );
        let (mut sample, reference) = input(2_000_000, 0.1);
        sample.position.x = f64::INFINITY;
        assert_eq!(
            pair.observe(&sample, &reference, None, &params),
            Observation::Invalid
        );
        let (mut sample, reference) = input(2_000_000, 0.1);
        sample.position.x = f64::MAX;
        assert_eq!(
            pair.observe(&sample, &reference, None, &params),
            Observation::Invalid
        );
        assert_eq!(pair.theta(), theta);
        assert_eq!(pair.samples(), 1);
    }

    #[test]
    fn outliers_are_excluded_and_reset_only_after_continuous_available_time() {
        let params = Params::default();
        let mut pair = Pair::new();
        for i in 0..610 {
            let (sample, reference) = input(i * 100_000, (i as f64 * 0.01).sin());
            pair.observe(&sample, &reference, Some(sample.position), &params);
        }
        assert!(pair.ready(&params));
        let fitted = pair.theta();
        let count = pair.samples();
        let (mut sample, reference) = input(62_000_000, 0.0);
        sample.position.x = 1.0;
        assert_eq!(
            pair.observe(&sample, &reference, Some(sample.position), &params),
            Observation::Outlier
        );
        assert_eq!(pair.samples(), count);
        assert_eq!(pair.theta(), fitted);
        pair.interrupt();
        let (mut sample, reference) = input(73_000_000, 0.0);
        sample.position.x = 1.0;
        assert_eq!(
            pair.observe(&sample, &reference, Some(sample.position), &params),
            Observation::Outlier
        );
        assert_eq!(pair.samples(), count);
        let (mut sample, reference) = input(83_000_000, 0.0);
        sample.position.x = 1.0;
        assert_eq!(
            pair.observe(&sample, &reference, Some(sample.position), &params),
            Observation::Reset
        );
        assert_eq!(pair.samples(), 0);
        assert_eq!(pair.pairs(), [0, 0]);
        assert_eq!(pair.score(), None);
        assert_eq!(pair.hold_score(), None);
        assert_eq!(pair.outliers(), 3);
        for i in 0..600 {
            let (sample, reference) = input(83_100_000 + i * 100_000, (i as f64 * 0.01).sin());
            pair.observe(&sample, &reference, Some(sample.position), &params);
            if i == 598 {
                assert!(!pair.ready(&params));
            }
        }
        assert_eq!(pair.samples(), 600);
        assert_eq!(pair.pairs()[1], 300);
        assert!(pair.ready(&params));
    }

    #[test]
    fn refitted_live_score_matches_a_fork_with_learning_frozen_at_loss() {
        use crate::estimate::{Estimator, Phase};
        use crate::{HeldPose, Pose, PoseHold};

        fn frame(i: u64) -> (TrackerSample, Reference) {
            let seconds = i as f64 / 10.0;
            let x = 0.5 * (seconds * std::f64::consts::PI / 10.0).cos();
            let (mut sample, reference) = input(i * 100_000, x);
            sample.position.x += ((seconds - 100.0) / 0.3).clamp(0.0, 1.0) * 0.23;
            (sample, reference)
        }

        let mut live = Estimator::default();
        live.set_calibrated(true, 0);
        let mut hold = PoseHold::default();
        let mut previous = Vec3::ZERO;
        for i in 0..1_000 {
            let (sample, reference) = frame(i);
            previous = live.step(sample, &[reference]).position;
            hold.apply(
                2,
                Pose {
                    position: sample.position,
                    rotation: sample.rotation,
                },
            );
        }
        assert!(live.pair_status(1, ReferenceId::Hmd).unwrap().ready);
        let mut frozen = live.clone();
        let mut final_output = None;
        let mut final_hold = None;
        for i in 1_000..=1_300 {
            let (sample, reference) = frame(i);
            live.step(sample, &[reference]);
            let loss = TrackerSample {
                status: 4,
                position: previous,
                state: 1,
                ..sample
            };
            let output = frozen.step(loss, &[reference]);
            assert_eq!(output.phase, Phase::Estimating);
            assert!(!output.clamped);
            final_output = Some(output.position);
            final_hold = match hold.apply(
                4,
                Pose {
                    position: loss.position,
                    rotation: loss.rotation,
                },
            ) {
                HeldPose::RotationOnly(pose) => Some(pose.position),
                _ => None,
            };
        }
        let status = live.pair_status(1, ReferenceId::Hmd).unwrap();
        let error = status.errors[1].unwrap();
        assert_eq!(error.start_us, 100_000_000);
        assert_ne!(error.theta, status.theta);
        let truth = frame(1_300).0.position;
        assert!((error.model - (final_output.unwrap() - truth)).norm() < 1e-9);
        assert!((error.hold - (final_hold.unwrap() - truth)).norm() < 1e-9);
        assert!((error.model.norm() - 0.23).abs() < 0.001);
    }

    #[test]
    fn correction_branch_scores_match_actual_frozen_loss_and_hold_replays() {
        use crate::estimate::{Estimator, Phase};
        use crate::{HeldPose, Pose, PoseHold};

        fn frame(i: u64) -> (TrackerSample, Reference) {
            let x = 0.5 * (i as f64 * std::f64::consts::PI / 100.0).cos();
            input(i * 100_000, x)
        }

        // This pre-LE-16 fixture deliberately scores an outlier predecessor.
        // Keep its legacy learning path; guarded exclusion is tested separately.
        let mut live = Estimator::new(Params {
            learn_guard: 0.0,
            ..Params::default()
        })
        .unwrap();
        live.set_calibrated(true, 0);
        let mut hold = PoseHold::default();
        for i in 0..999 {
            let (sample, reference) = frame(i);
            live.step(sample, &[reference]);
            hold.apply(
                2,
                Pose {
                    position: sample.position,
                    rotation: sample.rotation,
                },
            );
        }
        assert!(live.pair_status(1, ReferenceId::Hmd).unwrap().ready);
        let before = live.pair_status(1, ReferenceId::Hmd).unwrap();
        let (mut predecessor, reference) = frame(999);
        predecessor.position.x += 1.5;
        live.step(predecessor, &[reference]);
        hold.apply(
            2,
            Pose {
                position: predecessor.position,
                rotation: predecessor.rotation,
            },
        );
        let after = live.pair_status(1, ReferenceId::Hmd).unwrap();
        assert_eq!(after.outliers, before.outliers + 1);
        assert_eq!(after.samples, before.samples);
        assert_eq!(after.theta, before.theta);

        // The starting sample is back on the learned model and therefore
        // eligible. Its preceding OUTPUT, however, is the outlying position.
        let mut frozen = live.clone();
        let previous = predecessor.position;
        for i in 1_000..=1_300 {
            let (sample, reference) = frame(i);
            live.step(sample, &[reference]);
            let loss = TrackerSample {
                status: 4,
                position: previous,
                state: 1,
                ..sample
            };
            let output = frozen.step(loss, &[reference]);
            assert_eq!(output.phase, Phase::Estimating);
            assert!(!output.clamped);
            let held = match hold.apply(
                4,
                Pose {
                    position: loss.position,
                    rotation: loss.rotation,
                },
            ) {
                HeldPose::RotationOnly(pose) => pose.position,
                other => panic!("expected held replay, got {other:?}"),
            };
            let horizon = match i {
                1_030 => Some(0),
                1_300 => Some(1),
                _ => None,
            };
            if let Some(horizon) = horizon {
                let status = live.pair_status(1, ReferenceId::Hmd).unwrap();
                let error = status.errors[horizon].unwrap();
                assert_eq!(error.start_us, 100_000_000);
                assert!(error.offset.fixing);
                assert!(error.offset.initial.norm() > 1.49);
                assert!((error.model - (output.position - sample.position)).norm() < 1e-9);
                assert!((error.hold - (held - sample.position)).norm() < 1e-9);
            }
        }
    }
}

#[cfg(test)]
mod mix_tests {
    use super::*;
    #[test]
    fn joint_leverage_adds_the_three_axis_quadratics_and_divides_by_eight() {
        let lower =
            std::array::from_fn(|i| std::array::from_fn(|j| if i == j { 2.0 } else { 0.0 }));
        let joint = JointMix {
            theta: [0.0; 8],
            sigma: 0.0,
            lower,
            weight: 3.0,
        };
        let reference = Reference {
            id: super::super::ReferenceId::Hmd,
            at_us: 0,
            position: Vec3::new(0.0, 1.6, 0.0),
            rotation: Quat::IDENTITY,
            valid: true,
            worn: Some(true),
        };
        let rows = design(&reference, Quat::IDENTITY);
        let manual = 3.0 * rows.iter().flatten().map(|x| x * x / 4.0).sum::<f64>() / 8.0;
        assert!((joint.leverage(&reference, Quat::IDENTITY).unwrap() - manual).abs() < 1e-9);
        assert_ne!(manual, manual / 3.0);
    }
}
