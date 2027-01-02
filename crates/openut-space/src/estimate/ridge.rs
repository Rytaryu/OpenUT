//! Multi-reference ridge fitting in the HMD's horizontal frame.
//!
//! Every subset keeps its own sufficient statistics: missing references never
//! become zero-valued observations, and resetting a slot leaves other subsets
//! intact. Coefficients used for scoring and losses are immutable snapshots.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, OnceLock};

use super::learning::LearnedHeight;
use super::model::{Observation, long_run};
use super::prior::{height_bin, record_binned_prior, record_subset_bins};
use super::{
    BinnedPrior, Offset, Params, Part, PartPrior, PriorState, PriorStatus, Reference, ReferenceId,
    SubsetPrior, TrackerSample, finite, seconds,
};
#[cfg(test)]
use crate::Quat;
use crate::calib::proper_rotation;
use crate::{Mat3, Vec3};

const BASE: usize = 20;
/// Where the features hold the tracker's own rotation in the HMD frame.
const OWN: std::ops::Range<usize> = 11..BASE;
const SLOT: usize = 12;
const MAX_SLOTS: usize = 4;
pub(super) const HIP_MASK: u8 = 1 << MAX_SLOTS;
const SLOT_MASK: u8 = HIP_MASK - 1;
const HIP: usize = 21;
const HIP_START: usize = BASE + MAX_SLOTS * SLOT;
/// The hip features from here on contain the tracker's own rotation as well.
const HIP_OWN: usize = HIP_START + 3;
const FEATURES: usize = HIP_START + HIP;

/// A sent torso pose, never a training observation or a replacement raw pose.
#[derive(Clone, Copy, Debug)]
pub(super) struct EstimatedTorso {
    pub(super) dev: u32,
    pub(super) at_us: u64,
    pub(super) position: Vec3,
    pub(super) rotation: crate::Quat,
    pub(super) variance: f64,
}

#[derive(Clone, Copy, Debug)]
struct TorsoError {
    slot: u8,
    variance: f64,
    yaw: Mat3,
}

/// The most recent frozen-model score comparison. Coordinates stay in memory.
#[derive(Clone, Debug, PartialEq)]
pub struct RidgeScoreObservation {
    pub start_us: u64,
    pub at_us: u64,
    pub model: Vec3,
    pub hold: Vec3,
    pub offset: Offset,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RidgeSubsetStatus {
    pub mask: u8,
    pub samples: u64,
    pub coefficients: Vec<[f64; 3]>,
    pub pairs: [u64; 2],
    pub ready: bool,
    pub score_m: Option<f64>,
    pub hold_score_m: Option<f64>,
    pub sigma_m: f64,
    pub errors: [Option<RidgeScoreObservation>; 2],
}

#[derive(Clone, Debug, PartialEq)]
pub struct RidgeStatus {
    pub slots: Vec<ReferenceId>,
    pub ignored_references: u64,
    pub outliers: u64,
    /// Successful factorizations, cumulative over this model's lifetime.
    pub solves: u64,
    /// Factorizations attempted by the last learning call (at most two).
    pub last_solves: u64,
    pub subsets: Vec<RidgeSubsetStatus>,
}

#[derive(Clone, Debug)]
pub(super) struct Frame {
    pub(super) mask: u8,
    values: [f64; FEATURES],
    origin: Vec3,
    yaw: Mat3,
    torso_error: Option<TorsoError>,
}
impl Frame {
    pub(super) fn selects_by_variance(&self, params: &Params) -> bool {
        params.ood_mix == 0.0 && params.torso_est == 1.0 && self.torso_error.is_some()
    }

    fn local(&self, position: Vec3) -> Vec3 {
        self.yaw.transpose() * (position - self.origin)
    }
    fn features(&self, mask: u8) -> Vec<f64> {
        indices(mask).map(|i| self.values[i]).collect()
    }
    /// The features of one input. `slots` and `torso` give each reference its
    /// place; references outside the slots are left out.
    fn measure(
        axes: &Axes,
        slots: &[ReferenceId],
        torso: Option<u32>,
        dev: u32,
        refs: &BTreeMap<ReferenceId, Reference>,
        params: &Params,
    ) -> Self {
        let Axes {
            origin,
            head,
            tracker,
            yaw,
        } = *axes;
        let inverse = yaw.transpose();
        let mut values = [0.0; FEATURES];
        values[0] = 1.0;
        values[1] = origin.y;
        put_matrix(&mut values[2..11], inverse * head);
        put_matrix(&mut values[11..20], inverse * tracker);
        let mut mask = 0;
        for (k, id) in slots.iter().enumerate() {
            let Some(reference) = refs.get(id) else {
                continue;
            };
            let Some(rotation) = reference.rotation.normalized() else {
                continue;
            };
            let p = inverse * (reference.position - origin);
            if !finite(p) {
                continue;
            }
            let offset = BASE + SLOT * k;
            values[offset..offset + 3].copy_from_slice(&[p.x, p.y, p.z]);
            put_matrix(
                &mut values[offset + 3..offset + SLOT],
                inverse * rotation.to_matrix(),
            );
            mask |= 1 << k;
        }
        if params.ridge_hip == 1.0
            && let Some(torso) = torso.filter(|&torso| torso != dev)
            && let Some(slot) = slot_bit(slots, torso)
            && mask & slot != 0
            && let Some(waist) = refs.get(&ReferenceId::Tracker(torso))
            && let Some(waist_rotation) = waist.rotation.normalized()
        {
            let rotation_w = waist_rotation.to_matrix();
            let forward = rotation_w * Vec3::new(1.0, 0.0, 0.0);
            let heading = Vec3::new(forward.x, 0.0, forward.z);
            let length = heading.norm();
            if length.is_finite() && length >= 0.2 {
                let heading = heading * length.recip();
                let yaw_w = Mat3::new([
                    [-heading.z, 0.0, -heading.x],
                    [0.0, 1.0, 0.0],
                    [heading.x, 0.0, -heading.z],
                ]);
                let inverse_w = yaw_w.transpose();
                let p = inverse_w * (origin - waist.position);
                values[HIP_START..HIP_START + 3].copy_from_slice(&[p.x, p.y, p.z]);
                put_matrix(
                    &mut values[HIP_START + 3..HIP_START + 12],
                    inverse_w * tracker,
                );
                put_matrix(
                    &mut values[HIP_START + 12..],
                    rotation_w.transpose() * tracker,
                );
                mask |= HIP_MASK;
            }
        }
        Self {
            mask,
            values,
            origin,
            yaw,
            torso_error: None,
        }
    }
    fn finite(self) -> Option<Self> {
        self.values.iter().all(|v| v.is_finite()).then_some(self)
    }
}

/// The poses that every feature is measured from.
#[derive(Clone, Copy, Debug)]
struct Axes {
    origin: Vec3,
    head: Mat3,
    tracker: Mat3,
    yaw: Mat3,
}
impl Axes {
    fn new(sample: &TrackerSample, refs: &BTreeMap<ReferenceId, Reference>) -> Option<Self> {
        let hmd = refs.get(&ReferenceId::Hmd)?;
        let yaw = horizontal(hmd)?;
        let tracker = sample.rotation.normalized()?.to_matrix();
        if !finite(hmd.position) {
            return None;
        }
        Some(Self {
            origin: hmd.position,
            head: hmd.rotation.normalized()?.to_matrix(),
            tracker,
            yaw,
        })
    }
}

#[derive(Clone, Debug)]
pub(super) struct Frozen {
    pub(super) mask: u8,
    pub(super) sigma: f64,
    pub(super) score: Option<f64>,
    pub(super) hold_score: Option<f64>,
    coefficients: Arc<Vec<[f64; 3]>>,
    factor: Option<(Arc<Vec<f64>>, f64)>,
    range: Option<Arc<([f64; FEATURES], [f64; FEATURES])>>,
}
impl Frozen {
    /// The shared torso position perturbs the two position groups in opposite
    /// directions. Keep their cross term by squaring the difference, not each
    /// group separately (unlearned-posture 6.1).
    pub(super) fn torso_variance(&self, frame: &Frame) -> Option<f64> {
        let Some(error) = frame.torso_error else {
            return Some(0.0);
        };
        if self.mask & (1 << error.slot) == 0 {
            return Some(0.0);
        }
        let start = BASE + SLOT * usize::from(error.slot);
        let mut waist = [[0.0; 3]; 3];
        let mut hip = [[0.0; 3]; 3];
        for (index, coefficient) in indices(self.mask).zip(self.coefficients.iter()) {
            if (start..start + 3).contains(&index) {
                waist[index - start] = *coefficient;
            }
            if (HIP_START..HIP_START + 3).contains(&index) {
                hip[index - HIP_START] = *coefficient;
            }
        }
        let mut norm = 0.0;
        for output in 0..3 {
            for axis in 0..3 {
                let derivative: f64 = (0..3)
                    .map(|i| {
                        waist[i][output] * frame.yaw.rows[axis][i]
                            - hip[i][output] * error.yaw.rows[axis][i]
                    })
                    .sum();
                norm += derivative * derivative;
            }
        }
        let variance = error.variance * norm / 3.0;
        (variance.is_finite() && variance >= 0.0).then_some(variance)
    }
    pub(super) fn prediction_variance(&self, frame: &Frame, params: &Params) -> Option<f64> {
        self.variance_at_leverage(frame, self.leverage(frame)?, params)
    }
    pub(super) fn variance_at_leverage(
        &self,
        frame: &Frame,
        leverage: f64,
        params: &Params,
    ) -> Option<f64> {
        let variance =
            self.sigma.max(0.01).powi(2) * (1.0 + params.mix_gain * (leverage - 1.0).max(0.0));
        if frame.torso_error.is_some() {
            Some(variance + self.torso_variance(frame)?)
        } else {
            Some(variance)
        }
    }
    pub(super) fn leverage(&self, frame: &Frame) -> Option<f64> {
        let (lower, weight) = self.factor.as_ref()?;
        leverage(lower, *weight, frame.features(self.mask))
    }
    pub(super) fn excess(&self, frame: &Frame, params: &Params) -> Option<f64> {
        if self.mask & frame.mask != self.mask {
            return None;
        }
        let range = self.range.as_ref()?;
        Some(
            indices(self.mask)
                .filter(|&i| i != 0)
                .fold(0.0_f64, |v, i| {
                    v.max((range.0[i] - params.ridge_range_margin - frame.values[i]).max(0.0))
                        .max((frame.values[i] - range.1[i] - params.ridge_range_margin).max(0.0))
                }),
        )
    }

    pub(super) fn in_range(&self, frame: &Frame, params: &Params) -> bool {
        self.range.as_ref().is_some_and(|range| {
            self.mask & frame.mask == self.mask
                && indices(self.mask).filter(|&i| i != 0).all(|i| {
                    frame.values[i] >= range.0[i] - params.ridge_range_margin
                        && frame.values[i] <= range.1[i] + params.ridge_range_margin
                })
        })
    }
    pub(super) fn predict(&self, frame: &Frame) -> Option<Vec3> {
        if self.mask & frame.mask != self.mask {
            return None;
        }
        let mut sum = [0.0; 3];
        for (i, coefficient) in indices(self.mask).zip(self.coefficients.iter()) {
            for k in 0..3 {
                sum[k] += frame.values[i] * coefficient[k];
            }
        }
        let result = frame.origin + frame.yaw * Vec3::new(sum[0], sum[1], sum[2]);
        finite(result).then_some(result)
    }
}

/// The position and rotation of a tracker whose own pose no longer arrives,
/// from the HMD and the other trackers in `mask`. Only `Standby` uses it, which
/// belongs to the offline evaluation.
#[derive(Clone, Debug)]
pub(super) struct OthersModel {
    mask: u8,
    pub(super) sigma: f64,
    /// Targets: the position in the HMD frame, then the rotation by rows.
    coefficients: Vec<[f64; 12]>,
    range: ([f64; FEATURES], [f64; FEATURES]),
}
impl OthersModel {
    pub(super) fn in_range(&self, frame: &Frame, params: &Params) -> bool {
        self.mask & frame.mask == self.mask
            && others(self.mask).filter(|&i| i != 0).all(|i| {
                frame.values[i] >= self.range.0[i] - params.ridge_range_margin
                    && frame.values[i] <= self.range.1[i] + params.ridge_range_margin
            })
    }
    pub(super) fn predict(&self, frame: &Frame) -> Option<(Vec3, Mat3)> {
        if self.mask & frame.mask != self.mask {
            return None;
        }
        let mut sum = [0.0; 12];
        for (i, coefficient) in others(self.mask).zip(&self.coefficients) {
            for (sum, coefficient) in sum.iter_mut().zip(coefficient) {
                *sum += frame.values[i] * coefficient;
            }
        }
        let [x, y, z, xx, xy, xz, yx, yy, yz, zx, zy, zz] = sum;
        let position = frame.origin + frame.yaw * Vec3::new(x, y, z);
        // The regression ignores that the nine values form a rotation.
        let rotation = proper_rotation(Mat3::new([[xx, xy, xz], [yx, yy, yz], [zx, zy, zz]]))?;
        finite(position).then_some((position, frame.yaw * rotation))
    }
}

#[derive(Clone, Debug)]
pub(super) enum Candidate {
    Unavailable,
    OutOfRange,
    Available(Frozen),
}

#[derive(Clone, Copy, Debug, Default)]
struct Mean {
    sum: f64,
    weight: f64,
    count: u64,
    at_us: Option<u64>,
}
impl Mean {
    fn add(&mut self, square: f64, at_us: u64, tau: f64) {
        let decay = self
            .at_us
            .map_or(1.0, |t| forgetting(at_us.saturating_sub(t), tau));
        let sum = self.sum * decay + square;
        let weight = self.weight * decay + 1.0;
        if !sum.is_finite() || !weight.is_finite() {
            return;
        }
        self.sum = sum;
        self.weight = weight;
        self.count = self.count.saturating_add(1);
        self.at_us = Some(at_us);
    }
    fn value(self) -> Option<f64> {
        (self.weight > 0.0).then(|| self.sum / self.weight)
    }
}

#[derive(Clone, Debug)]
struct Start {
    at_us: u64,
    position: Vec3,
    frozen: Frozen,
    offset: Offset,
}

#[derive(Clone, Debug)]
struct SavedFit {
    gram: Vec<f64>,
    rhs: Vec<[f64; 3]>,
    samples: u64,
    min: Vec<f64>,
    max: Vec<f64>,
    signature: Option<super::FitSignature>,
}

type SavedBins = [Option<SavedFit>; 4];
pub(super) type SnapshotBins = [Option<SubsetPrior>; 4];

#[derive(Clone, Debug, Default)]
struct FitBins {
    confirmed: SavedBins,
    pending: SavedBins,
}

impl FitBins {
    fn observe(&mut self, bin: usize, z: &[f64], target: [f64; 3]) {
        let d = z.len();
        let pending = self.pending[bin].get_or_insert_with(|| SavedFit {
            gram: vec![0.0; d * (d + 1) / 2],
            rhs: vec![[0.0; 3]; d],
            samples: 0,
            min: vec![f64::INFINITY; d],
            max: vec![f64::NEG_INFINITY; d],
            signature: None,
        });
        // Outliers never arrive here. Leave a bin unchanged if its unweighted
        // arithmetic overflows even though the weighted online fit did not.
        if !(0..d).all(|i| {
            (0..=i).all(|j| (pending.gram[packed(i, j)] + z[i] * z[j]).is_finite())
                && (0..3).all(|k| (pending.rhs[i][k] + z[i] * target[k]).is_finite())
        }) {
            return;
        }
        for i in 0..d {
            for j in 0..=i {
                pending.gram[packed(i, j)] += z[i] * z[j];
            }
            for (value, input) in pending.rhs[i].iter_mut().zip(target) {
                *value += z[i] * input;
            }
            pending.min[i] = pending.min[i].min(z[i]);
            pending.max[i] = pending.max[i].max(z[i]);
        }
        pending.samples = pending.samples.saturating_add(1);
    }

    fn pending_count(&self) -> u64 {
        self.pending.iter().flatten().fold(0_u64, |total, pending| {
            total.saturating_add(pending.samples)
        })
    }

    fn confirm(&mut self) -> u64 {
        let mut count = 0_u64;
        for (saved, pending) in self.confirmed.iter_mut().zip(&mut self.pending) {
            let Some(pending) = pending.take().filter(|p| p.samples > 0) else {
                continue;
            };
            let Some(saved) = saved else {
                count = count.saturating_add(pending.samples);
                *saved = Some(pending);
                continue;
            };
            if !saved
                .gram
                .iter()
                .zip(&pending.gram)
                .chain(saved.rhs.iter().flatten().zip(pending.rhs.iter().flatten()))
                .all(|(old, new)| (old + new).is_finite())
            {
                continue;
            }
            for (old, new) in saved.gram.iter_mut().zip(pending.gram) {
                *old += new;
            }
            for (old, new) in saved
                .rhs
                .iter_mut()
                .flatten()
                .zip(pending.rhs.into_iter().flatten())
            {
                *old += new;
            }
            for (old, new) in saved.min.iter_mut().zip(pending.min) {
                *old = old.min(new);
            }
            for (old, new) in saved.max.iter_mut().zip(pending.max) {
                *old = old.max(new);
            }
            saved.samples = saved.samples.saturating_add(pending.samples);
            count = count.saturating_add(pending.samples);
        }
        count
    }
}

#[derive(Clone, Debug)]
struct Subset {
    mask: u8,
    // Packed lower triangle. The intercept is index zero and is not penalized.
    gram: Vec<f64>,
    rhs: Vec<[f64; 3]>,
    weight: f64,
    samples: u64,
    fit_us: Option<u64>,
    solve_us: Option<u64>,
    coefficients: Option<Arc<Vec<[f64; 3]>>>,
    factor: Option<(Arc<Vec<f64>>, f64)>,
    mixed: bool,
    saved_gram: Vec<f64>,
    saved_rhs: Vec<[f64; 3]>,
    saved_samples: u64,
    saved_min: Vec<f64>,
    saved_max: Vec<f64>,
    pending_fit: Option<SavedFit>,
    saved_fit: Option<super::FitSignature>,
    sealed_fit: Option<SavedFit>,
    bins: Option<Box<FitBins>>,
    residual: Mean,
    model_error: [Mean; 2],
    hold_error: [Mean; 2],
    starts: VecDeque<Start>,
    errors: [Option<RidgeScoreObservation>; 2],
}
impl Subset {
    fn new(mask: u8) -> Self {
        let d = dimension(mask);
        Self {
            mask,
            gram: vec![0.0; d * (d + 1) / 2],
            rhs: vec![[0.0; 3]; d],
            weight: 0.0,
            samples: 0,
            fit_us: None,
            solve_us: None,
            coefficients: None,
            factor: None,
            mixed: false,
            saved_gram: vec![0.0; d * (d + 1) / 2],
            saved_rhs: vec![[0.0; 3]; d],
            saved_samples: 0,
            saved_min: vec![f64::INFINITY; d],
            saved_max: vec![f64::NEG_INFINITY; d],
            pending_fit: None,
            saved_fit: None,
            sealed_fit: None,
            bins: None,
            residual: Mean::default(),
            model_error: [Mean::default(); 2],
            hold_error: [Mean::default(); 2],
            starts: VecDeque::new(),
            errors: [None, None],
        }
    }
    fn score(&self) -> Option<f64> {
        score(self.model_error)
    }
    fn hold_score(&self) -> Option<f64> {
        score(self.hold_error)
    }
    fn sigma(&self) -> f64 {
        self.residual.value().unwrap_or(0.0).sqrt()
    }
    fn ready(&self, params: &Params) -> bool {
        (self.mixed || self.samples >= params.ridge_ready_samples) && self.coefficients.is_some()
    }
    fn frozen(&self) -> Option<Frozen> {
        Some(Frozen {
            mask: self.mask,
            sigma: self.sigma(),
            score: self.score(),
            hold_score: self.hold_score(),
            coefficients: Arc::clone(self.coefficients.as_ref()?),
            factor: self.factor.clone(),
            range: None,
        })
    }
    /// A `kept` outlier only trains the current fit: it reaches neither the
    /// scores and the residual nor the sums which are saved for later sessions.
    fn observe(
        &mut self,
        frame: &Frame,
        sample: &TrackerSample,
        previous: Option<Vec3>,
        kept: bool,
        params: &Params,
    ) -> bool {
        let z = frame.features(self.mask);
        let y = frame.local(sample.position);
        if !finite(y) {
            return false;
        }
        let predicted = self.frozen().and_then(|f| f.predict(frame));
        let residual_square = predicted.map(|p| {
            let r = sample.position - p;
            r.dot(r)
        });
        let decay = self.fit_us.map_or(1.0, |t| {
            forgetting(sample.at_us.saturating_sub(t), params.ridge_tau_s)
        });
        let weight = self.weight * decay + 1.0;
        let target = [y.x, y.y, y.z];
        let mut gram = self.gram.clone();
        let mut rhs = self.rhs.clone();
        for i in 0..z.len() {
            for j in 0..=i {
                let index = packed(i, j);
                gram[index] = gram[index] * decay + z[i] * z[j];
            }
            for (k, value) in target.into_iter().enumerate() {
                rhs[i][k] = rhs[i][k] * decay + z[i] * value;
            }
        }
        if !weight.is_finite()
            || !gram.iter().all(|v| v.is_finite())
            || !rhs.iter().flatten().all(|v| v.is_finite())
        {
            return false;
        }
        self.errors = [None, None];
        // Start and score with coefficients from BEFORE this observation.
        if !kept
            && let (Some(position), Some(frozen), Some(predicted)) =
                (previous.filter(|p| finite(*p)), self.frozen(), predicted)
        {
            let offset = Offset::new(position - predicted, frozen.sigma, params);
            self.starts.push_back(Start {
                at_us: sample.at_us,
                position,
                frozen,
                offset,
            });
        }
        let retain = micros(params.horizon_s[1] + 1.0);
        while self
            .starts
            .front()
            .is_some_and(|s| sample.at_us.saturating_sub(s.at_us) > retain)
        {
            self.starts.pop_front();
        }
        let mut offset_params = params.clone();
        offset_params.offset_tau_s = params.ridge_offset_tau_s;
        let horizons = params.horizon_s.into_iter().enumerate();
        for (i, horizon) in horizons.filter(|_| !kept) {
            let Some(target_us) = sample.at_us.checked_sub(micros(horizon)) else {
                continue;
            };
            let Some(start) = self.starts.iter().rev().find(|s| s.at_us <= target_us) else {
                continue;
            };
            let elapsed = seconds(sample.at_us.saturating_sub(start.at_us));
            if elapsed > horizon + 0.2 {
                continue;
            }
            let Some(predicted) = start.frozen.predict(frame) else {
                continue;
            };
            let model = predicted + start.offset.value(elapsed, &offset_params) - sample.position;
            let hold = start.position - sample.position;
            let model_square = model.dot(model);
            let hold_square = hold.dot(hold);
            if model_square.is_finite() && hold_square.is_finite() {
                self.errors[i] = Some(RidgeScoreObservation {
                    start_us: start.at_us,
                    at_us: sample.at_us,
                    model,
                    hold,
                    offset: start.offset,
                });
                self.model_error[i].add(model_square, sample.at_us, params.score_tau_s);
                self.hold_error[i].add(hold_square, sample.at_us, params.score_tau_s);
            }
        }
        if !kept {
            if params.prior_form == 2 {
                self.bins.get_or_insert_with(Box::default).observe(
                    height_bin(frame.origin.y),
                    &z,
                    target,
                );
            } else if params.fit_watch == 1.0 {
                let confirmed = self.saved();
                let pending = self.pending_fit.take();
                self.clear_saved();
                if let Some(pending) = pending {
                    self.restore_saved(pending);
                }
                self.save(&z, target);
                self.pending_fit = Some(self.saved());
                self.restore_saved(confirmed);
            } else {
                self.save(&z, target);
            }
        }
        self.gram = gram;
        self.rhs = rhs;
        self.weight = weight;
        self.samples = self.samples.saturating_add(1);
        self.fit_us = Some(sample.at_us);
        if !kept && let Some(square) = residual_square.filter(|v| v.is_finite()) {
            self.residual.add(square, sample.at_us, params.score_tau_s);
        }
        true
    }
    /// Saving uses the accepted samples, without forgetting. Keep any
    /// numerical failure here independent of the ordinary online fit.
    fn save(&mut self, z: &[f64], target: [f64; 3]) {
        let mut saved_gram = self.saved_gram.clone();
        let mut saved_rhs = self.saved_rhs.clone();
        for i in 0..z.len() {
            for j in 0..=i {
                saved_gram[packed(i, j)] += z[i] * z[j];
            }
            for (k, value) in target.into_iter().enumerate() {
                saved_rhs[i][k] += z[i] * value;
            }
        }
        if saved_gram.iter().all(|v| v.is_finite())
            && saved_rhs.iter().flatten().all(|v| v.is_finite())
        {
            self.saved_gram = saved_gram;
            self.saved_rhs = saved_rhs;
            self.saved_samples = self.saved_samples.saturating_add(1);
            for (i, &value) in z.iter().enumerate() {
                self.saved_min[i] = self.saved_min[i].min(value);
                self.saved_max[i] = self.saved_max[i].max(value);
            }
        }
    }
    /// The penalized matrix of the normal equations, and its total weight.
    fn normal(&self, params: &Params, prior: Option<&PriorModel>) -> (Vec<f64>, f64) {
        let mut matrix = self.gram.clone();
        let mut weight = self.weight;
        if let Some(prior) = prior {
            for (value, &old) in matrix.iter_mut().zip(&prior.gram) {
                *value += params.prior_weight * old;
            }
            weight += params.prior_weight;
        }
        for i in 1..self.rhs.len() {
            matrix[packed(i, i)] += params.ridge_mu * weight;
        }
        (matrix, weight)
    }
    /// The regularized sums, with the previous nights' share.
    fn equations(&self, params: &Params, prior: Option<&PriorModel>) -> (Vec<f64>, Vec<[f64; 3]>) {
        let (matrix, _) = self.normal(params, prior);
        let mut rhs = self.rhs.clone();
        if let Some(prior) = prior {
            for (values, old) in rhs.iter_mut().zip(&prior.rhs) {
                for k in 0..3 {
                    values[k] += params.prior_weight * old[k];
                }
            }
        }
        (matrix, rhs)
    }
    fn solve(&mut self, at_us: u64, params: &Params, prior: Option<&PriorModel>) -> bool {
        self.solve_us = Some(at_us);
        let (matrix, rhs) = self.equations(params, prior);
        let Some((coefficients, lower)) = solve_factored(&matrix, &rhs) else {
            return false;
        };
        self.factor = if params.uses_loss_variance() {
            Some((
                Arc::new(lower),
                self.weight + prior.map_or(0.0, |_| params.prior_weight),
            ))
        } else {
            None
        };
        self.coefficients = Some(Arc::new(coefficients));
        self.mixed = prior.is_some();
        true
    }
    fn saved(&self) -> SavedFit {
        SavedFit {
            gram: self.saved_gram.clone(),
            rhs: self.saved_rhs.clone(),
            samples: self.saved_samples,
            min: self.saved_min.clone(),
            max: self.saved_max.clone(),
            signature: self.saved_fit.clone(),
        }
    }
    fn restore_saved(&mut self, saved: SavedFit) {
        self.saved_gram = saved.gram;
        self.saved_rhs = saved.rhs;
        self.saved_samples = saved.samples;
        self.saved_min = saved.min;
        self.saved_max = saved.max;
        self.saved_fit = saved.signature;
    }
    fn confirm_fit(&mut self, signature: super::FitSignature) {
        if let Some(bins) = &mut self.bins {
            let confirmed = bins.confirm();
            if confirmed > 0 {
                self.saved_samples = self.saved_samples.saturating_add(confirmed);
                self.saved_fit = Some(signature);
            }
            return;
        }
        let Some(pending) = self.pending_fit.take() else {
            return;
        };
        for (v, p) in self.saved_gram.iter_mut().zip(pending.gram) {
            *v += p;
        }
        for (v, p) in self.saved_rhs.iter_mut().zip(pending.rhs) {
            for k in 0..3 {
                v[k] += p[k];
            }
        }
        self.saved_samples = self.saved_samples.saturating_add(pending.samples);
        for ((min, max), (pmin, pmax)) in self
            .saved_min
            .iter_mut()
            .zip(&mut self.saved_max)
            .zip(pending.min.into_iter().zip(pending.max))
        {
            *min = min.min(pmin);
            *max = max.max(pmax);
        }
        // Refresh the rolling baseline's MAD/count at the confirming boundary.
        // The cohort changes only when a baseline is created/rebuilt/refit.
        self.saved_fit = Some(signature);
    }
    fn close_fit(&mut self, qualified: bool) {
        let qualified = qualified && self.saved_samples > 0 && self.saved_fit.is_some();
        if qualified {
            self.sealed_fit = Some(self.saved());
        }
        self.bins = None;
        self.pending_fit = None;
        self.saved_fit = None;
        self.clear_saved();
    }
    fn cap_weight(&mut self, keep: f64) {
        let factor = if self.weight > 0.0 {
            (keep / self.weight).min(1.0)
        } else {
            1.0
        };
        for value in &mut self.gram {
            *value *= factor;
        }
        for row in &mut self.rhs {
            for value in row {
                *value *= factor;
            }
        }
        self.weight *= factor;
        // Uniform scaling keeps the ordinary fit. Mixed coefficients must lose
        // their startup-prior contribution before the next ordinary solve.
        self.discard_mixed();
    }
    fn clear_saved(&mut self) {
        self.saved_gram.fill(0.0);
        self.saved_rhs.fill([0.0; 3]);
        self.saved_samples = 0;
        self.saved_min.fill(f64::INFINITY);
        self.saved_max.fill(f64::NEG_INFINITY);
    }
    fn pending_count(&self) -> u64 {
        self.bins.as_ref().map_or_else(
            || {
                self.pending_fit
                    .as_ref()
                    .map_or(0, |pending| pending.samples)
            },
            |bins| bins.pending_count(),
        )
    }
    fn discard_mixed(&mut self) {
        if self.mixed {
            self.coefficients = None;
            self.mixed = false;
            self.solve_us = None;
            // Frozen starts must not continue scoring a discarded prior.
            self.starts.clear();
        }
    }
}

#[derive(Clone, Debug)]
struct PriorModel {
    gram: Vec<f64>,
    rhs: Vec<[f64; 3]>,
    min: Vec<f64>,
    max: Vec<f64>,
    coefficients: Option<Vec<[f64; 3]>>,
    attempted: bool,
    /// `prior_early` mixes before this model is solved alone, so it must stop
    /// if either solution fails.
    failed: bool,
}
impl PriorModel {
    fn solve(&mut self, params: &Params) -> bool {
        self.attempted = true;
        let mut matrix = self.gram.clone();
        for i in 1..self.rhs.len() {
            matrix[packed(i, i)] += params.ridge_mu;
        }
        self.coefficients = solve(&matrix, &self.rhs);
        self.coefficients.is_some()
    }
}

#[derive(Clone, Debug)]
pub(super) struct Ridge {
    slots: Vec<ReferenceId>,
    torso: Option<u32>,
    ignored: u64,
    ignored_ids: BTreeSet<ReferenceId>,
    subsets: Vec<Subset>,
    min: [f64; FEATURES],
    max: [f64; FEATURES],
    outliers: u64,
    outlier_since: Option<u64>,
    /// The current run of outliers is being learned.
    keeping: bool,
    height: LearnedHeight,
    observed_us: Option<u64>,
    solves: u64,
    last_solves: u64,
    part: Option<Part>,
    part_ids: BTreeMap<ReferenceId, Part>,
    source_prior: Option<PartPrior>,
    sealed_part: Option<PartPrior>,
    sealed_bins: Vec<BinnedPrior>,
    staged_reference_bins: Vec<BinnedPrior>,
    prior_models: BTreeMap<u8, PriorModel>,
    prior_state: PriorState,
    prior_samples: u64,
    prior_square: f64,
    prior_compensation: f64,
    /// Errors of the prior alone, until `prior_early` decides on their median.
    prior_errors: Vec<f64>,
    prior_median: Option<f64>,
    prior_result: Option<(bool, f64)>,
}
impl Default for Ridge {
    fn default() -> Self {
        Self::new()
    }
}
impl Ridge {
    pub(super) fn new() -> Self {
        Self {
            slots: Vec::new(),
            torso: None,
            ignored: 0,
            ignored_ids: BTreeSet::new(),
            subsets: (0..HIP_MASK).map(Subset::new).collect(),
            min: [f64::INFINITY; FEATURES],
            max: [f64::NEG_INFINITY; FEATURES],
            outliers: 0,
            outlier_since: None,
            keeping: false,
            height: LearnedHeight::default(),
            observed_us: None,
            solves: 0,
            last_solves: 0,
            part: None,
            part_ids: BTreeMap::new(),
            source_prior: None,
            sealed_part: None,
            sealed_bins: Vec::new(),
            staged_reference_bins: Vec::new(),
            prior_models: BTreeMap::new(),
            prior_state: PriorState::Absent,
            prior_samples: 0,
            prior_square: 0.0,
            prior_compensation: 0.0,
            prior_errors: Vec::new(),
            prior_median: None,
            prior_result: None,
        }
    }
    /// Called only when the recognized assignment changes or is reset. A
    /// sides-only change also invalidates H even when the torso ID is unchanged.
    pub(super) fn set_torso(&mut self, torso: Option<u32>) {
        self.torso = torso;
        self.subsets.retain(|subset| subset.mask & HIP_MASK == 0);
        self.min[HIP_START..].fill(f64::INFINITY);
        self.max[HIP_START..].fill(f64::NEG_INFINITY);
    }
    /// Refresh a complete anatomical assignment without performing any solve.
    pub(super) fn set_parts(
        &mut self,
        part: Option<Part>,
        ids: BTreeMap<ReferenceId, Part>,
        source: Option<PartPrior>,
        clear_saved: bool,
    ) {
        for subset in &mut self.subsets {
            subset.discard_mixed();
            if clear_saved {
                subset.clear_saved();
                subset.pending_fit = None;
                subset.saved_fit = None;
                subset.sealed_fit = None;
                subset.bins = None;
            }
        }
        if clear_saved {
            self.sealed_part = None;
            self.sealed_bins.clear();
            self.staged_reference_bins.clear();
        }
        self.part = part;
        self.part_ids = ids;
        self.source_prior = source;
        self.prior_models.clear();
        self.prior_samples = 0;
        self.prior_square = 0.0;
        self.prior_compensation = 0.0;
        self.prior_errors.clear();
        self.prior_median = None;
        self.prior_result = None;
        self.prior_state = if self.source_prior.is_some() {
            PriorState::Checking
        } else {
            PriorState::Absent
        };
        self.map_prior();
    }
    fn subset_parts(&self, mask: u8) -> Option<Vec<Part>> {
        if mask & SLOT_MASK & !((1u8 << self.slots.len()) - 1) != 0
            || !valid_mask(mask, self.torso_slot())
        {
            return None;
        }
        let mut parts = Vec::new();
        for i in 0..self.slots.len() {
            if mask & (1 << i) != 0 {
                parts.push(*self.part_ids.get(&self.slots[i])?);
            }
        }
        parts.sort();
        Some(parts)
    }
    pub(super) fn fit_change(&mut self, changed: Part, refit: bool, params: &Params) {
        let own = self.part == Some(changed);
        if params.prior_form == 1
            && own
            && let Some(snapshot) = self.current_prior_snapshot(params)
        {
            self.sealed_part = Some(snapshot);
        }
        let masks: Vec<_> = self
            .subsets
            .iter()
            .filter(|s| {
                self.part == Some(changed)
                    || self
                        .subset_parts(s.mask)
                        .is_some_and(|parts| parts.contains(&changed))
            })
            .map(|s| s.mask)
            .collect();
        if params.prior_form == 2
            && let Some(part) = self.part
        {
            if own {
                if self.qualifying_base(params).is_some() {
                    for cohort in std::mem::take(&mut self.staged_reference_bins) {
                        record_binned_prior(&mut self.sealed_bins, cohort, params);
                    }
                    for bins in self.current_binned_snapshot(params, None) {
                        record_subset_bins(&mut self.sealed_bins, part, bins, params);
                    }
                } else {
                    self.staged_reference_bins.clear();
                }
            } else {
                // A reference cohort can close before the target has enough
                // samples. Keep it private until the target qualifies.
                for bins in self.current_binned_snapshot(params, Some(&masks)) {
                    record_subset_bins(&mut self.staged_reference_bins, part, bins, params);
                }
            }
        }
        for subset in &mut self.subsets {
            if masks.contains(&subset.mask) {
                let qualified = !own && subset.saved_samples >= params.ridge_ready_samples;
                subset.close_fit(qualified);
                if own {
                    subset.sealed_fit = None;
                }
                if refit {
                    subset.cap_weight(params.fit_keep_samples);
                }
            }
        }
        if refit {
            if let Some(prior) = &mut self.source_prior {
                prior
                    .subsets
                    .retain(|s| self.part != Some(changed) && !s.references.contains(&changed));
            }
            for mask in masks {
                self.prior_models.remove(&mask);
            }
            if self
                .source_prior
                .as_ref()
                .is_none_or(|p| p.subsets.is_empty())
            {
                self.source_prior = None;
                self.prior_state = PriorState::Absent;
            }
        }
    }
    pub(super) fn fit_update(
        &mut self,
        watch: &super::fit::FitWatch,
        params: &Params,
        compare: bool,
    ) -> Vec<(Vec<Part>, bool)> {
        let Some(part) = self.part else {
            return Vec::new();
        };
        let mut rejected = Vec::new();
        if compare && let Some(source) = &mut self.source_prior {
            source.subsets.retain(|subset| {
                let Some(old) = &subset.fit else {
                    return true;
                };
                let mismatch = watch.mismatches(old, part, params);
                if mismatch {
                    rejected.push((subset.references.clone(), subset.hip));
                }
                !mismatch
            });
        }
        for i in 0..self.subsets.len() {
            let mask = self.subsets[i].mask;
            let Some(refs) = self.subset_parts(mask) else {
                continue;
            };
            if rejected.contains(&(refs.clone(), mask & HIP_MASK != 0)) {
                self.prior_models.remove(&mask);
                self.subsets[i].discard_mixed();
            }
            if watch.confirmed(part)
                && refs.iter().all(|p| watch.confirmed(*p))
                && let Some(signature) = watch.signature(part, &refs)
            {
                self.subsets[i].confirm_fit(signature);
            }
        }
        if !rejected.is_empty()
            && self
                .source_prior
                .as_ref()
                .is_none_or(|p| p.subsets.is_empty())
        {
            self.source_prior = None;
            self.prior_state = PriorState::Rejected;
            // A fit mismatch is not a measured prediction error. Do not emit a
            // fabricated zero-error result through the legacy numeric log.
            self.prior_result = None;
        } else if !rejected.is_empty() && self.prior_state == PriorState::Checking {
            self.prior_samples = 0;
            self.prior_square = 0.0;
            self.prior_compensation = 0.0;
            self.prior_errors.clear();
            self.prior_median = None;
            self.prior_result = None;
        }
        rejected
    }
    pub(super) fn fit_cohort_counts(&self) -> Vec<super::FitCohortCounts> {
        let mut counts: Vec<_> = self
            .subsets
            .iter()
            .filter_map(|s| {
                if s.mask & SLOT_MASK & !((1u8 << self.slots.len()) - 1) != 0
                    || !valid_mask(s.mask, self.torso_slot())
                {
                    return None;
                }
                let references = self.subset_parts(s.mask).unwrap_or_default();
                let hip = s.mask & HIP_MASK != 0;
                let closed = self
                    .sealed_part
                    .as_ref()
                    .and_then(|p| {
                        p.subsets
                            .iter()
                            .find(|s| s.references == references && s.hip == hip)
                    })
                    .map_or(0, |s| s.samples);
                Some(super::FitCohortCounts {
                    mask: s.mask,
                    references,
                    hip,
                    confirmed: s.saved_samples,
                    pending: s.pending_count(),
                    sealed: s.sealed_fit.as_ref().map_or(0, |p| p.samples),
                    closed,
                })
            })
            .collect();
        counts.sort_by(|a, b| (&a.references, a.hip).cmp(&(&b.references, b.hip)));
        counts
    }
    pub(super) fn fit_counts(&self) -> (u64, u64) {
        self.subsets
            .iter()
            .find(|s| s.mask == 0)
            .map_or((0, 0), |s| (s.saved_samples, s.pending_count()))
    }
    pub(super) fn reset_fit_assignment(&mut self, changed: Part) {
        if self.part == Some(changed) {
            self.sealed_part = None;
            self.sealed_bins.clear();
            self.staged_reference_bins.clear();
        } else {
            if let Some(part) = &mut self.sealed_part {
                part.subsets.retain(|s| !s.references.contains(&changed));
            }
            for cohorts in [&mut self.sealed_bins, &mut self.staged_reference_bins] {
                cohorts.retain_mut(|cohort| {
                    for bin in &mut cohort.bins {
                        bin.parts.retain_mut(|part| {
                            part.subsets
                                .retain(|subset| !subset.references.contains(&changed));
                            !part.subsets.is_empty()
                        });
                    }
                    cohort.bins.iter().any(|bin| !bin.parts.is_empty())
                });
            }
        }
        let masks: Vec<_> = self
            .subsets
            .iter()
            .filter(|s| {
                self.part == Some(changed)
                    || self
                        .subset_parts(s.mask)
                        .is_some_and(|parts| parts.contains(&changed))
            })
            .map(|s| s.mask)
            .collect();
        for subset in &mut self.subsets {
            if masks.contains(&subset.mask) {
                *subset = Subset::new(subset.mask);
            }
        }
        if let Some(prior) = &mut self.source_prior {
            prior
                .subsets
                .retain(|s| self.part != Some(changed) && !s.references.contains(&changed));
        }
        for mask in masks {
            self.prior_models.remove(&mask);
        }
    }
    pub(super) fn uses_prior(&self, mask: u8) -> bool {
        self.subsets.iter().any(|s| s.mask == mask && s.mixed)
    }
    pub(super) fn prior_status(&self) -> PriorStatus {
        PriorStatus {
            part: self.part,
            state: self.prior_state,
            samples: self.prior_samples,
            error_m: self.prior_median.or_else(|| {
                (self.prior_samples > 0 && self.prior_errors.is_empty())
                    .then(|| (self.prior_square / self.prior_samples as f64).sqrt())
            }),
        }
    }
    pub(super) fn take_prior_result(&mut self) -> Option<(bool, f64)> {
        self.prior_result.take()
    }
    /// Map compact canonical blocks to the fixed slots of this session. The
    /// intercept/base and hip blocks keep their order; both Gram axes move.
    fn map_prior(&mut self) {
        let Some(source) = &self.source_prior else {
            return;
        };
        for prior in &source.subsets {
            let mut slots = Vec::new();
            let mut available = true;
            for &part in &prior.references {
                let slot = self
                    .slots
                    .iter()
                    .position(|id| self.part_ids.get(id) == Some(&part));
                if let Some(slot) = slot {
                    slots.push((slot, part));
                } else {
                    available = false;
                    break;
                }
            }
            if !available {
                continue;
            }
            slots.sort_unstable();
            let mut mask = if prior.hip { HIP_MASK } else { 0 };
            let mut permutation: Vec<_> = (0..BASE).collect();
            for (slot, part) in slots {
                mask |= 1 << slot;
                let Some(canonical) = prior.references.iter().position(|p| *p == part) else {
                    continue;
                };
                permutation.extend(BASE + SLOT * canonical..BASE + SLOT * (canonical + 1));
            }
            if prior.hip {
                let start = BASE + SLOT * prior.references.len();
                permutation.extend(start..start + HIP);
            }
            if self.prior_models.contains_key(&mask) || !valid_mask(mask, self.torso_slot()) {
                continue;
            }
            let d = permutation.len();
            let mut gram = vec![0.0; d * (d + 1) / 2];
            for i in 0..d {
                for j in 0..=i {
                    let (a, b) = (permutation[i], permutation[j]);
                    gram[packed(i, j)] = prior.gram[packed(a.max(b), a.min(b))];
                }
            }
            self.prior_models.insert(
                mask,
                PriorModel {
                    gram,
                    rhs: permutation.iter().map(|&i| prior.rhs[i]).collect(),
                    min: permutation.iter().map(|&i| prior.min[i]).collect(),
                    max: permutation.iter().map(|&i| prior.max[i]).collect(),
                    coefficients: None,
                    attempted: false,
                    failed: false,
                },
            );
        }
    }
    fn check_prior(&mut self, frame: &Frame, sample: &TrackerSample, params: &Params) {
        if self.prior_state != PriorState::Checking {
            return;
        }
        let mask = if params.prior_early == 1.0 {
            // A prior in use needs a judgement even if it lacks the subset of
            // every available reference.
            self.prior_models
                .iter()
                .filter(|(mask, prior)| *mask & frame.mask == **mask && !prior.failed)
                .map(|(&mask, _)| mask)
                .max_by_key(|mask| ((mask & SLOT_MASK).count_ones(), mask & HIP_MASK))
        } else {
            Some(frame.mask)
        };
        let Some((mask, coefficients)) = mask
            .and_then(|mask| Some((mask, self.prior_models.get(&mask)?.coefficients.as_ref()?)))
        else {
            return;
        };
        let values = frame.features(mask);
        let actual = frame.local(sample.position);
        let mut predicted = [0.0; 3];
        for (value, coefficient) in values.into_iter().zip(coefficients) {
            for k in 0..3 {
                predicted[k] += value * coefficient[k];
            }
        }
        let difference = Vec3::new(predicted[0], predicted[1], predicted[2]) - actual;
        let square = difference.dot(difference);
        if params.prior_early == 1.0 {
            self.watch_prior_error(square.sqrt(), params);
        } else {
            self.check_prior_square(square, params);
        }
    }
    /// The prior is already in use: remove it when it turns out not to fit.
    fn watch_prior_error(&mut self, error: f64, params: &Params) {
        if !error.is_finite() {
            return;
        }
        self.prior_errors.push(error);
        self.prior_samples = self.prior_samples.saturating_add(1);
        if self.prior_samples < params.prior_watch_samples {
            return;
        }
        let mut errors = std::mem::take(&mut self.prior_errors);
        errors.sort_unstable_by(f64::total_cmp);
        let middle = errors.len() / 2;
        let median = if errors.len().is_multiple_of(2) {
            (errors[middle - 1] + errors[middle]) * 0.5
        } else {
            errors[middle]
        };
        let accepted = median <= params.prior_watch_m;
        self.prior_median = Some(median);
        self.prior_state = if accepted {
            PriorState::Accepted
        } else {
            PriorState::Rejected
        };
        self.prior_result = Some((accepted, median));
        if !accepted {
            for subset in &mut self.subsets {
                subset.discard_mixed();
            }
        }
    }
    fn check_prior_square(&mut self, square: f64, params: &Params) {
        if !square.is_finite() || !(self.prior_square + square).is_finite() {
            return;
        }
        // Compensated accumulation preserves an inclusive boundary across
        // the complete check window without widening its acceptance threshold.
        let adjusted = square - self.prior_compensation;
        let total = self.prior_square + adjusted;
        self.prior_compensation = (total - self.prior_square) - adjusted;
        self.prior_square = total;
        self.prior_samples = self.prior_samples.saturating_add(1);
        if self.prior_samples == params.prior_check_samples {
            let rmse = (self.prior_square / self.prior_samples as f64).sqrt();
            let accepted = rmse <= params.prior_check_m;
            self.prior_state = if accepted {
                PriorState::Accepted
            } else {
                PriorState::Rejected
            };
            self.prior_result = Some((accepted, rmse));
        }
    }
    /// Whether this subset is solved together with the prior.
    fn mixes(&self, mask: u8, params: &Params) -> bool {
        (self.prior_state == PriorState::Accepted || self.watches_prior(params))
            && self
                .prior_models
                .get(&mask)
                .is_some_and(|prior| !prior.failed)
    }
    fn watches_prior(&self, params: &Params) -> bool {
        self.prior_state == PriorState::Checking && params.prior_early == 1.0
    }
    fn range(&self, mask: u8, params: &Params) -> ([f64; FEATURES], [f64; FEATURES]) {
        let mut min = self.min;
        let mut max = self.max;
        if self.mixes(mask, params)
            && let Some(prior) = self.prior_models.get(&mask)
        {
            for (k, i) in indices(mask).enumerate() {
                min[i] = min[i].min(prior.min[k]);
                max[i] = max[i].max(prior.max[k]);
            }
        }
        (min, max)
    }
    pub(super) fn prior_snapshot(&self, params: &Params) -> Option<PartPrior> {
        if params.fit_watch == 1.0
            && !self
                .subsets
                .iter()
                .find(|s| s.mask == 0)
                .is_some_and(|s| s.saved_samples >= params.prior_min_samples)
        {
            return self.sealed_part.clone();
        }
        self.current_prior_snapshot(params)
    }
    fn current_prior_snapshot(&self, params: &Params) -> Option<PartPrior> {
        let part = self.part?;
        let base = self.subsets.iter().find(|s| s.mask == 0)?;
        let choose = |s: &Subset| {
            if params.fit_watch == 1.0 && s.saved_samples < params.ridge_ready_samples {
                s.sealed_fit.clone().unwrap_or_else(|| s.saved())
            } else {
                s.saved()
            }
        };
        let samples = base.saved_samples;
        if samples < params.prior_min_samples {
            return None;
        }
        let mut subsets = Vec::new();
        for subset in &self.subsets {
            let saved = choose(subset);
            if saved.samples < params.ridge_ready_samples
                || (params.fit_watch == 1.0
                    && (saved.signature.is_none() || saved.samples > samples))
            {
                continue;
            }
            if let Some(snapshot) =
                self.snapshot_subset(subset.mask, &saved, saved.signature.clone())
            {
                subsets.push(snapshot);
            }
        }
        subsets.sort_by(|a, b| (&a.references, a.hip).cmp(&(&b.references, b.hip)));
        (!subsets.is_empty()).then_some(PartPrior {
            part,
            samples,
            subsets,
        })
    }
    pub(super) fn binned_prior_snapshot(&self, params: &Params) -> Vec<BinnedPrior> {
        let mut night = self.sealed_bins.clone();
        if self.qualifying_base(params).is_some()
            && let Some(part) = self.part
        {
            for cohort in &self.staged_reference_bins {
                record_binned_prior(&mut night, cohort.clone(), params);
            }
            for bins in self.current_binned_snapshot(params, None) {
                record_subset_bins(&mut night, part, bins, params);
            }
        }
        night
    }

    fn qualifying_base(&self, params: &Params) -> Option<u64> {
        let base = self.subsets.iter().find(|subset| subset.mask == 0)?;
        (base.saved_samples >= params.prior_min_samples).then_some(base.saved_samples)
    }

    fn current_binned_snapshot(&self, params: &Params, masks: Option<&[u8]>) -> Vec<SnapshotBins> {
        let base_samples = self
            .subsets
            .iter()
            .find(|subset| subset.mask == 0)
            .map_or(0, |base| base.saved_samples);
        self.subsets
            .iter()
            .filter(|subset| masks.is_none_or(|masks| masks.contains(&subset.mask)))
            .filter_map(|subset| {
                let bins = subset.bins.as_ref()?;
                let signature = subset.saved_fit.as_ref()?;
                let count = subset.saved_samples;
                if count < params.ridge_ready_samples
                    || count > base_samples
                    || signature.context.len() != 3
                {
                    return None;
                }
                let snapshot = std::array::from_fn(|i| {
                    let saved = bins.confirmed[i].as_ref().filter(|sum| sum.samples > 0)?;
                    self.snapshot_subset(subset.mask, saved, Some(signature.clone()))
                });
                snapshot.iter().any(Option::is_some).then_some(snapshot)
            })
            .collect()
    }

    fn snapshot_subset(
        &self,
        mask: u8,
        saved: &SavedFit,
        fit: Option<super::FitSignature>,
    ) -> Option<SubsetPrior> {
        let mut references = Vec::new();
        for (block, slot) in (0..MAX_SLOTS).filter(|k| mask & (1 << k) != 0).enumerate() {
            let role = self
                .slots
                .get(slot)
                .and_then(|id| self.part_ids.get(id))
                .copied()?;
            references.push((role, block));
        }
        references.sort_unstable();
        let mut permutation: Vec<_> = (0..BASE).collect();
        for (_, block) in &references {
            permutation.extend(BASE + SLOT * block..BASE + SLOT * (block + 1));
        }
        let hip = mask & HIP_MASK != 0;
        if hip {
            let start = BASE + SLOT * references.len();
            permutation.extend(start..start + HIP);
        }
        let d = permutation.len();
        let weight = saved.samples as f64;
        let mut gram = vec![0.0; d * (d + 1) / 2];
        for i in 0..d {
            for j in 0..=i {
                let (a, b) = (permutation[i], permutation[j]);
                gram[packed(i, j)] = saved.gram[packed(a.max(b), a.min(b))] / weight;
            }
        }
        Some(SubsetPrior {
            fit,
            references: references.into_iter().map(|(role, _)| role).collect(),
            hip,
            samples: saved.samples,
            gram,
            rhs: permutation
                .iter()
                .map(|&i| saved.rhs[i].map(|v| v / weight))
                .collect(),
            min: permutation.iter().map(|&i| saved.min[i]).collect(),
            max: permutation.iter().map(|&i| saved.max[i]).collect(),
        })
    }
    fn torso_slot(&self) -> Option<u8> {
        slot_bit(&self.slots, self.torso?)
    }
    fn ensure_hip_subsets(&mut self) {
        let Some(torso_slot) = self.torso_slot() else {
            return;
        };
        for slots in 0..1 << self.slots.len() {
            let mask = slots | HIP_MASK;
            if mask & torso_slot != 0 && !self.subsets.iter().any(|subset| subset.mask == mask) {
                self.subsets.push(Subset::new(mask));
            }
        }
    }
    /// References are already source-qualified, age-filtered and guard-filtered.
    pub(super) fn frame(
        &mut self,
        sample: &TrackerSample,
        refs: &BTreeMap<ReferenceId, Reference>,
        params: &Params,
    ) -> Option<Frame> {
        let axes = Axes::new(sample, refs)?;
        for &id in refs.keys().filter(|&&id| {
            id != ReferenceId::Hmd
                && id != ReferenceId::Ridge
                && id != ReferenceId::Tracker(sample.dev)
                && (params.ridge_refs == 1.0 || matches!(id, ReferenceId::Tracker(_)))
        }) {
            if !self.slots.contains(&id) {
                if self.slots.len() < params.ridge_slots.min(MAX_SLOTS) {
                    self.slots.push(id);
                } else if self.ignored_ids.insert(id) {
                    self.ignored = self.ignored.saturating_add(1);
                }
            }
        }
        self.map_prior();
        let frame = Frame::measure(&axes, &self.slots, self.torso, sample.dev, refs, params);
        if frame.mask & HIP_MASK != 0 {
            self.ensure_hip_subsets();
        }
        frame.finite()
    }
    /// Build a prediction-only frame using the fixed slots. This neither
    /// assigns slots nor observes the synthetic reference in any learner.
    pub(super) fn estimated_frame(
        &self,
        sample: &TrackerSample,
        refs: &BTreeMap<ReferenceId, Reference>,
        torso: EstimatedTorso,
        params: &Params,
    ) -> Option<Frame> {
        if sample.dev == torso.dev
            || self.torso != Some(torso.dev)
            || !torso.variance.is_finite()
            || torso.variance < 0.0
        {
            return None;
        }
        let slot = self
            .slots
            .iter()
            .position(|id| *id == ReferenceId::Tracker(torso.dev))?;
        let mut prediction_refs = refs.clone();
        prediction_refs.insert(
            ReferenceId::Tracker(torso.dev),
            Reference {
                id: ReferenceId::Tracker(torso.dev),
                at_us: torso.at_us,
                position: torso.position,
                rotation: torso.rotation,
                valid: true,
                worn: None,
            },
        );
        let axes = Axes::new(sample, &prediction_refs)?;
        let mut frame = Frame::measure(
            &axes,
            &self.slots,
            self.torso,
            sample.dev,
            &prediction_refs,
            params,
        )
        .finite()?;
        let rotation = torso.rotation.normalized()?.to_matrix();
        let forward = rotation * Vec3::new(1.0, 0.0, 0.0);
        let heading = Vec3::new(forward.x, 0.0, forward.z);
        // The hip group is absent when the torso x-axis is near vertical.
        let yaw = if heading.norm() >= 0.2 {
            let h = heading * heading.norm().recip();
            Mat3::new([[-h.z, 0.0, -h.x], [0.0, 1.0, 0.0], [h.x, 0.0, -h.z]])
        } else {
            Mat3::IDENTITY
        };
        frame.torso_error = Some(TorsoError {
            slot: slot as u8,
            variance: torso.variance,
            yaw,
        });
        Some(frame)
    }
    pub(super) fn observe(
        &mut self,
        frame: &Frame,
        sample: &TrackerSample,
        previous: Option<Vec3>,
        params: &Params,
    ) -> Observation {
        self.last_solves = 0;
        if self.observed_us.is_some_and(|t| sample.at_us <= t)
            || !finite(sample.position)
            || !frame.values.iter().all(|v| v.is_finite())
        {
            self.interrupt();
            return Observation::Invalid;
        }
        self.observed_us = Some(sample.at_us);
        if !self.subsets.iter().any(|subset| subset.mask == frame.mask) {
            self.interrupt();
            return Observation::Invalid;
        }
        // A prior in use can make every pose an outlier, and it must not hide
        // its own errors that way.
        let watching = self.watches_prior(params);
        if watching {
            self.check_prior(frame, sample, params);
        }
        let mut kept = None;
        if self.is_outlier(frame, sample, params) {
            self.outliers = self.outliers.saturating_add(1);
            let since = *self.outlier_since.get_or_insert(sample.at_us);
            if !long_run(sample.at_us.saturating_sub(since), params) {
                if watching {
                    self.solve_priors(params);
                }
                return Observation::Outlier;
            }
            if params.outlier_keep == 0.0 {
                self.reset_outlying(params);
                return Observation::Reset;
            }
            let first = !std::mem::replace(&mut self.keeping, true);
            kept = Some(Observation::Kept { first });
        } else {
            self.interrupt();
        }
        let mut accepted = false;
        let torso_slot = self.torso_slot();
        for subset in &mut self.subsets {
            if valid_mask(subset.mask, torso_slot) && subset.mask & frame.mask == subset.mask {
                accepted |= subset.observe(frame, sample, previous, kept.is_some(), params);
            }
        }
        if !accepted {
            return Observation::Invalid;
        }
        for i in indices(frame.mask).filter(|&i| i != 0) {
            self.min[i] = self.min[i].min(frame.values[i]);
            self.max[i] = self.max[i].max(frame.values[i]);
        }
        self.height.learn(sample.position.y);
        if !watching && kept.is_none() {
            self.check_prior(frame, sample, params);
        }
        let mut due: Vec<_> = self
            .subsets
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                let mixed = self.mixes(s.mask, params);
                (s.samples > 0 || mixed)
                    && ((mixed && !s.mixed)
                        || s.solve_us.is_none_or(|t| {
                            sample.at_us.saturating_sub(t) >= micros(params.ridge_solve_s)
                        }))
            })
            .map(|(i, s)| {
                let mixed_due = !s.mixed && self.mixes(s.mask, params);
                (!mixed_due, s.solve_us, i)
            })
            .collect();
        due.sort_unstable();
        for (_, _, i) in due.into_iter().take(2) {
            self.solve_subset(i, sample.at_us, params);
        }
        // Checking a prior cannot move ordinary refits: rejected priors must
        // produce exactly the same outgoing values as an absent prior.
        self.solve_priors(params);
        kept.unwrap_or(Observation::Accepted)
    }
    /// Judged by the subset of every available reference, before learning.
    fn is_outlier(&self, frame: &Frame, sample: &TrackerSample, params: &Params) -> bool {
        self.subsets
            .iter()
            .find(|subset| subset.mask == frame.mask && subset.ready(params))
            .and_then(|full| Some((full, full.frozen()?.predict(frame)?)))
            .is_some_and(|(full, prediction)| {
                (sample.position - prediction).norm()
                    > params.outlier_m.max(params.outlier_sigma * full.sigma())
            })
    }
    /// Start again after a long run of outliers.
    fn reset_outlying(&mut self, params: &Params) {
        let old = std::mem::take(self);
        self.outliers = old.outliers;
        self.torso = old.torso;
        self.set_parts(old.part, old.part_ids, old.source_prior, false);
        // The judgement of a prior in use does not depend on the models which
        // were just discarded, so a wrong one cannot come back with them.
        if params.prior_early == 1.0 && old.prior_state != PriorState::Accepted {
            self.prior_state = old.prior_state;
            self.prior_samples = old.prior_samples;
            self.prior_errors = old.prior_errors;
            self.prior_median = old.prior_median;
            self.prior_result = old.prior_result;
        }
    }
    fn solve_subset(&mut self, index: usize, at_us: u64, params: &Params) {
        self.last_solves += 1;
        let mask = self.subsets[index].mask;
        let mixes = self.mixes(mask, params);
        let prior = self.prior_models.get(&mask).filter(|_| mixes);
        if self.subsets[index].solve(at_us, params, prior) {
            self.solves = self.solves.saturating_add(1);
        } else if params.prior_early == 1.0
            && mixes
            && let Some(prior) = self.prior_models.get_mut(&mask)
        {
            prior.failed = true;
        }
    }
    /// Solve the priors alone with what remains of this call's two solutions.
    fn solve_priors(&mut self, params: &Params) {
        if self.prior_state != PriorState::Checking {
            return;
        }
        for (&mask, prior) in &mut self.prior_models {
            if prior.attempted {
                continue;
            }
            if self.last_solves == 2 {
                break;
            }
            self.last_solves += 1;
            if prior.solve(params) {
                self.solves = self.solves.saturating_add(1);
            } else if params.prior_early == 1.0 {
                prior.failed = true;
                for subset in self.subsets.iter_mut().filter(|s| s.mask == mask) {
                    subset.discard_mixed();
                }
            }
        }
    }
    /// At the start of a loss, refresh one of the subsets it can use with the
    /// samples since its last solution. Nothing is learned during the loss, so
    /// each subset is solved at most once.
    pub(super) fn solve_for_loss(&mut self, mask: u8, turn: bool, at_us: u64, params: &Params) {
        self.last_solves = 0;
        let stale = self
            .usable(mask, turn, params)
            .into_iter()
            .find(|&i| self.subsets[i].solve_us < self.subsets[i].fit_us);
        if let Some(index) = stale {
            self.solve_subset(index, at_us, params);
        }
    }
    pub(super) fn has_solve_budget(&self) -> bool {
        self.last_solves < 2
    }
    pub(super) fn lowest_height(&self) -> Option<f64> {
        self.height.lowest()
    }
    pub(super) fn interrupt(&mut self) {
        self.outlier_since = None;
        self.keeping = false;
    }
    /// The subsets which an estimate can use with these references, best first.
    fn usable(&self, mask: u8, turn: bool, params: &Params) -> Vec<usize> {
        let mut usable: Vec<_> = (0..self.subsets.len())
            .filter(|&i| {
                let s = &self.subsets[i];
                s.mask & mask == s.mask
                    && s.ready(params)
                    && (turn
                        || (s.model_error[1].count >= params.ready_pairs
                            && s.score().is_some_and(|score| score <= params.use_max_m)))
            })
            .collect();
        usable.sort_by(|&a, &b| preferred(&self.subsets[a], &self.subsets[b]));
        usable
    }
    pub(super) fn usable_masks(&self, frame: &Frame, turn: bool, params: &Params) -> Vec<u8> {
        self.usable(frame.mask, turn, params)
            .into_iter()
            .map(|i| self.subsets[i].mask)
            .collect()
    }
    /// The best usable subset, whether or not the pose is within its range.
    pub(super) fn best(&self, frame: &Frame, turn: bool, params: &Params) -> Option<Frozen> {
        let best = *self.usable(frame.mask, turn, params).first()?;
        self.subsets[best].frozen()
    }
    /// Whether some references would allow an estimate.
    pub(super) fn any_usable(&self, turn: bool, params: &Params) -> bool {
        !self.usable(u8::MAX, turn, params).is_empty()
    }
    pub(super) fn candidate(&self, frame: &Frame, turn: bool, params: &Params) -> Candidate {
        if turn && frame.selects_by_variance(params) {
            let mut selected: Option<(Frozen, f64)> = None;
            let mut has_fit = false;
            for index in self.usable(frame.mask, true, params) {
                let Some(mut candidate) = self.subsets[index].frozen() else {
                    continue;
                };
                has_fit = true;
                if !self.in_range(frame, candidate.mask, params) {
                    continue;
                }
                let Some(variance) = candidate
                    .prediction_variance(frame, params)
                    .filter(|variance| variance.is_finite())
                else {
                    continue;
                };
                if selected.as_ref().is_none_or(|(_, old)| variance < *old) {
                    candidate.range = Some(Arc::new(self.range(candidate.mask, params)));
                    selected = Some((candidate, variance));
                }
            }
            return match selected {
                Some((candidate, _)) => Candidate::Available(candidate),
                None if has_fit => Candidate::OutOfRange,
                None => Candidate::Unavailable,
            };
        }
        let Some(mut frozen) = self.best(frame, turn, params) else {
            return Candidate::Unavailable;
        };
        frozen.range = Some(Arc::new(self.range(frozen.mask, params)));
        if self.in_range(frame, frozen.mask, params) {
            Candidate::Available(frozen)
        } else {
            Candidate::OutOfRange
        }
    }
    /// The same preferred, ready subset without an OOD selection gate.
    pub(super) fn mix_candidate(&self, frame: &Frame, params: &Params) -> Option<Frozen> {
        let mut model = if params.torso_est == 1.0 && frame.torso_error.is_some() {
            let mut best: Option<(Frozen, f64)> = None;
            for index in self.usable(frame.mask, true, params) {
                let Some(candidate) = self.subsets[index].frozen() else {
                    continue;
                };
                let Some(variance) = candidate.prediction_variance(frame, params) else {
                    continue;
                };
                if best.as_ref().is_none_or(|(_, old)| variance < *old) {
                    best = Some((candidate, variance));
                }
            }
            best?.0
        } else {
            self.best(frame, true, params)?
        };
        model.range = Some(Arc::new(self.range(model.mask, params)));
        model.factor.as_ref()?;
        Some(model)
    }
    /// The combinations that `candidate` can choose with the turn gate, best
    /// first. It copies what they learned, so later samples do not change it.
    pub(super) fn learned(&self, params: &Params) -> Option<RidgeLearned> {
        let mut ready: Vec<_> = self.subsets.iter().filter(|s| s.ready(params)).collect();
        ready.sort_by(|a, b| preferred(a, b));
        let subsets: Vec<_> = ready
            .into_iter()
            .map(|subset| {
                let prior = subset
                    .mixed
                    .then(|| self.prior_models.get(&subset.mask))
                    .flatten();
                let (matrix, weight) = subset.normal(params, prior);
                LearnedSubset {
                    mask: subset.mask,
                    matrix,
                    weight,
                    lower: OnceLock::new(),
                }
            })
            .collect();
        (!subsets.is_empty()).then(|| RidgeLearned {
            slots: self.slots.clone(),
            torso: self.torso,
            subsets,
        })
    }
    /// Solves one subset again without the inputs that contain the tracker's own
    /// rotation. That rotation is an input of the ordinary fit, so the sums
    /// already hold its products with every other input, and it can be a target.
    pub(super) fn others_model(&self, mask: u8, params: &Params) -> Option<OthersModel> {
        let subset = self.subsets.iter().find(|subset| subset.mask == mask)?;
        let prior = self
            .prior_models
            .get(&mask)
            .filter(|_| self.mixes(mask, params));
        let (gram, rhs) = subset.equations(params, prior);
        let product = |i: usize, j: usize| gram[packed(i.max(j), i.min(j))];
        // Positions in the subset's sums. The own rotation keeps its features'
        // places, because the base features come first in every subset.
        let kept: Vec<_> = indices(mask)
            .enumerate()
            .filter_map(|(position, feature)| (!is_own(feature)).then_some(position))
            .collect();
        let mut matrix = Vec::with_capacity(kept.len() * (kept.len() + 1) / 2);
        for (count, &i) in kept.iter().enumerate() {
            matrix.extend(kept[..=count].iter().map(|&j| product(i, j)));
        }
        let targets: Vec<[f64; 12]> = kept
            .iter()
            .map(|&i| {
                std::array::from_fn(|k| match k.checked_sub(3) {
                    None => rhs[i][k],
                    Some(own) => product(i, OWN.start + own),
                })
            })
            .collect();
        Some(OthersModel {
            mask,
            sigma: subset.sigma(),
            coefficients: solve(&matrix, &targets)?,
            range: self.range(mask, params),
        })
    }
    pub(super) fn in_range(&self, frame: &Frame, mask: u8, params: &Params) -> bool {
        let (min, max) = self.range(mask, params);
        mask & frame.mask == mask
            && indices(mask).filter(|&i| i != 0).all(|i| {
                frame.values[i] >= min[i] - params.ridge_range_margin
                    && frame.values[i] <= max[i] + params.ridge_range_margin
            })
    }
    /// Used for a reconnect or a role/kind change. A transient disconnect must
    /// only remove the reference from the frame, preserving all learned values.
    pub(super) fn invalidate_reference(&mut self, id: ReferenceId) -> Option<u8> {
        let slot = self.slots.iter().position(|r| *r == id)?;
        for subset in &mut self.subsets {
            if subset.mask & (1 << slot) != 0 {
                *subset = Subset::new(subset.mask);
            }
        }
        for i in BASE + SLOT * slot..BASE + SLOT * (slot + 1) {
            self.min[i] = f64::INFINITY;
            self.max[i] = f64::NEG_INFINITY;
        }
        if self
            .torso
            .is_some_and(|torso| id == ReferenceId::Tracker(torso))
        {
            self.min[HIP_START..].fill(f64::INFINITY);
            self.max[HIP_START..].fill(f64::NEG_INFINITY);
        }
        self.prior_models.retain(|mask, _| mask & (1 << slot) == 0);
        self.interrupt();
        Some(1 << slot)
    }
    pub(super) fn ignored_references(&self) -> u64 {
        self.ignored
    }
    pub(super) fn status(&self, params: &Params) -> RidgeStatus {
        RidgeStatus {
            slots: self.slots.clone(),
            ignored_references: self.ignored,
            outliers: self.outliers,
            solves: self.solves,
            last_solves: self.last_solves,
            subsets: self
                .subsets
                .iter()
                .filter(|s| {
                    usize::from(s.mask & SLOT_MASK) < 1 << params.ridge_slots.min(MAX_SLOTS)
                        && (s.mask & HIP_MASK == 0
                            || (params.ridge_hip == 1.0 && valid_mask(s.mask, self.torso_slot())))
                })
                .map(|s| RidgeSubsetStatus {
                    mask: s.mask,
                    samples: s.samples,
                    coefficients: s
                        .coefficients
                        .as_ref()
                        .map_or_else(Vec::new, |v| v.as_ref().clone()),
                    pairs: s.model_error.map(|m| m.count),
                    ready: s.ready(params),
                    score_m: s.score(),
                    hold_score_m: s.hold_score(),
                    sigma_m: s.sigma(),
                    errors: s.errors.clone(),
                })
                .collect(),
        }
    }
}

#[derive(Clone, Debug)]
struct LearnedSubset {
    mask: u8,
    matrix: Vec<f64>,
    weight: f64,
    /// Factored on first use: most combinations are never chosen.
    lower: OnceLock<Option<Vec<f64>>>,
}

/// What one tracker's ridge models had learned at one moment. It answers how
/// far a later input lies from the samples behind them.
#[derive(Clone, Debug)]
pub struct RidgeLearned {
    slots: Vec<ReferenceId>,
    torso: Option<u32>,
    subsets: Vec<LearnedSubset>,
}
impl RidgeLearned {
    /// The leverage of this input in the combination that would be chosen for
    /// it: `W zᵀ (G + μ W I′)⁻¹ z / d`. Its mean over the training samples is at
    /// most one, and it grows in directions that they do not cover.
    pub(super) fn leverage(
        &self,
        sample: &TrackerSample,
        refs: &BTreeMap<ReferenceId, Reference>,
        params: &Params,
    ) -> Option<f64> {
        let axes = Axes::new(sample, refs)?;
        let frame = Frame::measure(&axes, &self.slots, self.torso, sample.dev, refs, params);
        let frame = frame.finite()?;
        let subset = self
            .subsets
            .iter()
            .find(|subset| subset.mask & frame.mask == subset.mask)?;
        let lower = subset
            .lower
            .get_or_init(|| factor(&subset.matrix, dimension(subset.mask)));
        leverage(lower.as_ref()?, subset.weight, frame.features(subset.mask))
    }
}

/// With `L Lᵀ` the penalized matrix, `zᵀ (L Lᵀ)⁻¹ z` is the squared length of
/// the solution of `L v = z`.
fn leverage(lower: &[f64], weight: f64, z: Vec<f64>) -> Option<f64> {
    let d = z.len();
    let mut v = z;
    for i in 0..d {
        let row = &lower[packed(i, 0)..=packed(i, i)];
        let sum: f64 = row[..i].iter().zip(&v).map(|(a, b)| a * b).sum();
        v[i] = (v[i] - sum) / row[i];
    }
    let value = weight * v.iter().map(|v| v * v).sum::<f64>() / d as f64;
    value.is_finite().then_some(value)
}

/// The order in which usable combinations are chosen.
fn preferred(a: &Subset, b: &Subset) -> Ordering {
    (b.mask & SLOT_MASK)
        .count_ones()
        .cmp(&(a.mask & SLOT_MASK).count_ones())
        .then_with(|| (b.mask & HIP_MASK).cmp(&(a.mask & HIP_MASK)))
        .then_with(|| b.samples.cmp(&a.samples))
        .then_with(|| lex_slots(a.mask).cmp(&lex_slots(b.mask)))
}

pub(super) fn horizontal(hmd: &Reference) -> Option<Mat3> {
    let rotation = hmd.rotation.normalized()?;
    let forward = rotation.rotate(Vec3::new(0.0, 0.0, -1.0));
    let mut h = Vec3::new(forward.x, 0.0, forward.z);
    if h.norm() < 0.2 {
        let up = rotation.rotate(Vec3::new(0.0, 1.0, 0.0));
        let sign = if forward.y < 0.0 { 1.0 } else { -1.0 };
        h = Vec3::new(up.x * sign, 0.0, up.z * sign);
    }
    let length = h.norm();
    if !length.is_finite() || length == 0.0 {
        return None;
    }
    h = h * length.recip();
    Some(Mat3::new([
        [-h.z, 0.0, -h.x],
        [0.0, 1.0, 0.0],
        [h.x, 0.0, -h.z],
    ]))
}
fn put_matrix(target: &mut [f64], matrix: Mat3) {
    for (target, value) in target.iter_mut().zip(matrix.rows.into_iter().flatten()) {
        *target = value;
    }
}
fn indices(mask: u8) -> impl Iterator<Item = usize> {
    (0..BASE)
        .chain(
            (0..MAX_SLOTS)
                .filter(move |k| mask & (1 << k) != 0)
                .flat_map(|k| BASE + SLOT * k..BASE + SLOT * (k + 1)),
        )
        .chain((HIP_START..FEATURES).filter(move |_| mask & HIP_MASK != 0))
}
fn is_own(feature: usize) -> bool {
    OWN.contains(&feature) || feature >= HIP_OWN
}
/// The features of a subset that do not need the tracker's own rotation.
fn others(mask: u8) -> impl Iterator<Item = usize> {
    indices(mask).filter(|&i| !is_own(i))
}
fn dimension(mask: u8) -> usize {
    BASE + SLOT * (mask & SLOT_MASK).count_ones() as usize + HIP * usize::from(mask & HIP_MASK != 0)
}
fn slot_bit(slots: &[ReferenceId], dev: u32) -> Option<u8> {
    slots
        .iter()
        .position(|slot| *slot == ReferenceId::Tracker(dev))
        .map(|slot| 1 << slot)
}
fn valid_mask(mask: u8, torso_slot: Option<u8>) -> bool {
    mask & HIP_MASK == 0 || torso_slot.is_some_and(|slot| mask & slot != 0)
}
fn lex_slots(mask: u8) -> Vec<usize> {
    (0..MAX_SLOTS).filter(|k| mask & (1 << k) != 0).collect()
}
fn packed(i: usize, j: usize) -> usize {
    i * (i + 1) / 2 + j
}
fn score(means: [Mean; 2]) -> Option<f64> {
    let score = ((means[0].value()? + means[1].value()?) * 0.5).sqrt();
    score.is_finite().then_some(score)
}
fn forgetting(elapsed: u64, tau: f64) -> f64 {
    (-seconds(elapsed) / tau).exp()
}
fn micros(seconds: f64) -> u64 {
    (seconds * 1_000_000.0) as u64
}

/// The lower triangle of the Cholesky factor of a packed symmetric matrix.
fn factor(matrix: &[f64], d: usize) -> Option<Vec<f64>> {
    if matrix.len() != d * (d + 1) / 2 {
        return None;
    }
    let mut lower = vec![0.0; matrix.len()];
    for i in 0..d {
        for j in 0..=i {
            let sum = (0..j)
                .map(|k| lower[packed(i, k)] * lower[packed(j, k)])
                .sum::<f64>();
            let remainder = matrix[packed(i, j)] - sum;
            let value = if i == j {
                if !remainder.is_finite() || remainder <= 0.0 {
                    return None;
                }
                remainder.sqrt()
            } else {
                remainder / lower[packed(j, j)]
            };
            if !value.is_finite() {
                return None;
            }
            lower[packed(i, j)] = value;
        }
    }
    Some(lower)
}

/// Solves a packed symmetric system with `N` right-hand sides.
pub(super) fn solve<const N: usize>(matrix: &[f64], rhs: &[[f64; N]]) -> Option<Vec<[f64; N]>> {
    solve_factored(matrix, rhs).map(|(solution, _)| solution)
}
fn solve_factored<const N: usize>(
    matrix: &[f64],
    rhs: &[[f64; N]],
) -> Option<(Vec<[f64; N]>, Vec<f64>)> {
    let d = rhs.len();
    let lower = factor(matrix, d)?;
    let mut solution = vec![[0.0; N]; d];
    for k in 0..N {
        for i in 0..d {
            solution[i][k] = (rhs[i][k]
                - (0..i)
                    .map(|j| lower[packed(i, j)] * solution[j][k])
                    .sum::<f64>())
                / lower[packed(i, i)];
        }
        for i in (0..d).rev() {
            solution[i][k] = (solution[i][k]
                - (i + 1..d)
                    .map(|j| lower[packed(j, i)] * solution[j][k])
                    .sum::<f64>())
                / lower[packed(i, i)];
        }
    }
    solution
        .iter()
        .flatten()
        .all(|v| v.is_finite())
        .then_some((solution, lower))
}

#[cfg(test)]
#[path = "ridge_fit_tests.rs"]
mod fit_tests;
#[cfg(test)]
mod le17_tests;
#[cfg(test)]
#[path = "../../tests/common/loss_ridge_body.rs"]
pub(super) mod leg_body;
#[cfg(test)]
mod leverage_tests;
#[cfg(test)]
mod others_tests;
#[cfg(test)]
mod prior_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod mix_tests;

#[cfg(test)]
#[path = "ridge/torso_est_tests.rs"]
mod torso_est_tests;
