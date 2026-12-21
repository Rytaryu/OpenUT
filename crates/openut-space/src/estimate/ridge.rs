//! Multi-reference ridge fitting in the HMD's horizontal frame.
//!
//! Every subset keeps its own sufficient statistics: missing references never
//! become zero-valued observations, and resetting a slot leaves other subsets
//! intact. Coefficients used for scoring and losses are immutable snapshots.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use super::model::Observation;
use super::{Offset, Params, Reference, ReferenceId, TrackerSample, finite, seconds};
#[cfg(test)]
use crate::Quat;
use crate::{Mat3, Vec3};

const BASE: usize = 20;
const SLOT: usize = 12;
const MAX_SLOTS: usize = 4;
pub(super) const HIP_MASK: u8 = 1 << MAX_SLOTS;
const SLOT_MASK: u8 = HIP_MASK - 1;
const HIP: usize = 21;
const HIP_START: usize = BASE + MAX_SLOTS * SLOT;
const FEATURES: usize = HIP_START + HIP;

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
}
impl Frame {
    fn local(&self, position: Vec3) -> Vec3 {
        self.yaw.transpose() * (position - self.origin)
    }
    fn features(&self, mask: u8) -> Vec<f64> {
        indices(mask).map(|i| self.values[i]).collect()
    }
}

#[derive(Clone, Debug)]
pub(super) struct Frozen {
    pub(super) mask: u8,
    pub(super) sigma: f64,
    pub(super) score: Option<f64>,
    pub(super) hold_score: Option<f64>,
    coefficients: Arc<Vec<[f64; 3]>>,
    range: Option<Arc<([f64; FEATURES], [f64; FEATURES])>>,
}
impl Frozen {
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
        self.samples >= params.ridge_ready_samples && self.coefficients.is_some()
    }
    fn frozen(&self) -> Option<Frozen> {
        Some(Frozen {
            mask: self.mask,
            sigma: self.sigma(),
            score: self.score(),
            hold_score: self.hold_score(),
            coefficients: Arc::clone(self.coefficients.as_ref()?),
            range: None,
        })
    }
    fn observe(
        &mut self,
        frame: &Frame,
        sample: &TrackerSample,
        previous: Option<Vec3>,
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
        if let (Some(position), Some(frozen), Some(predicted)) =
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
        for (i, horizon) in params.horizon_s.into_iter().enumerate() {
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
        self.gram = gram;
        self.rhs = rhs;
        self.weight = weight;
        self.samples = self.samples.saturating_add(1);
        self.fit_us = Some(sample.at_us);
        if let Some(square) = residual_square.filter(|v| v.is_finite()) {
            self.residual.add(square, sample.at_us, params.score_tau_s);
        }
        true
    }
    fn solve(&mut self, at_us: u64, params: &Params) -> bool {
        self.solve_us = Some(at_us);
        let mut matrix = self.gram.clone();
        for i in 1..self.rhs.len() {
            matrix[packed(i, i)] += params.ridge_mu * self.weight;
        }
        let Some(coefficients) = solve(&matrix, &self.rhs) else {
            return false;
        };
        self.coefficients = Some(Arc::new(coefficients));
        true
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
    observed_us: Option<u64>,
    solves: u64,
    last_solves: u64,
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
            observed_us: None,
            solves: 0,
            last_solves: 0,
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
    fn torso_slot(&self) -> Option<u8> {
        let id = ReferenceId::Tracker(self.torso?);
        self.slots
            .iter()
            .position(|slot| *slot == id)
            .map(|slot| 1 << slot)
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
        let hmd = refs.get(&ReferenceId::Hmd)?;
        let yaw = horizontal(hmd)?;
        let inverse = yaw.transpose();
        let rotation = sample.rotation.normalized()?.to_matrix();
        if !finite(hmd.position) {
            return None;
        }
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
        let mut values = [0.0; FEATURES];
        values[0] = 1.0;
        values[1] = hmd.position.y;
        put_matrix(
            &mut values[2..11],
            inverse * hmd.rotation.normalized()?.to_matrix(),
        );
        put_matrix(&mut values[11..20], inverse * rotation);
        let mut mask = 0;
        for (k, id) in self.slots.iter().enumerate() {
            let Some(reference) = refs.get(id) else {
                continue;
            };
            let Some(rotation) = reference.rotation.normalized() else {
                continue;
            };
            let p = inverse * (reference.position - hmd.position);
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
            && let Some(torso) = self.torso.filter(|&torso| torso != sample.dev)
            && let Some(slot) = self.torso_slot()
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
                let p = inverse_w * (hmd.position - waist.position);
                values[HIP_START..HIP_START + 3].copy_from_slice(&[p.x, p.y, p.z]);
                put_matrix(
                    &mut values[HIP_START + 3..HIP_START + 12],
                    inverse_w * rotation,
                );
                put_matrix(
                    &mut values[HIP_START + 12..],
                    rotation_w.transpose() * rotation,
                );
                mask |= HIP_MASK;
                self.ensure_hip_subsets();
            }
        }
        values.iter().all(|v| v.is_finite()).then_some(Frame {
            mask,
            values,
            origin: hmd.position,
            yaw,
        })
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
        let Some(full) = self.subsets.iter().find(|subset| subset.mask == frame.mask) else {
            self.interrupt();
            return Observation::Invalid;
        };
        if full.ready(params)
            && let Some(prediction) = full.frozen().and_then(|f| f.predict(frame))
        {
            let distance = (sample.position - prediction).norm();
            if distance > params.outlier_m.max(params.outlier_sigma * full.sigma()) {
                self.outliers = self.outliers.saturating_add(1);
                let since = *self.outlier_since.get_or_insert(sample.at_us);
                if seconds(sample.at_us.saturating_sub(since)) >= params.outlier_reset_s {
                    let outliers = self.outliers;
                    let torso = self.torso;
                    *self = Self::new();
                    self.outliers = outliers;
                    self.torso = torso;
                    return Observation::Reset;
                }
                return Observation::Outlier;
            }
        }
        self.outlier_since = None;
        let mut accepted = false;
        let torso_slot = self.torso_slot();
        for subset in &mut self.subsets {
            if valid_mask(subset.mask, torso_slot) && subset.mask & frame.mask == subset.mask {
                accepted |= subset.observe(frame, sample, previous, params);
            }
        }
        if !accepted {
            return Observation::Invalid;
        }
        for i in indices(frame.mask).filter(|&i| i != 0) {
            self.min[i] = self.min[i].min(frame.values[i]);
            self.max[i] = self.max[i].max(frame.values[i]);
        }
        let mut due: Vec<_> = self
            .subsets
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                s.samples > 0
                    && s.solve_us.is_none_or(|t| {
                        sample.at_us.saturating_sub(t) >= micros(params.ridge_solve_s)
                    })
            })
            .map(|(i, s)| (s.solve_us, i))
            .collect();
        due.sort_unstable();
        for (_, i) in due.into_iter().take(2) {
            self.last_solves += 1;
            if self.subsets[i].solve(sample.at_us, params) {
                self.solves = self.solves.saturating_add(1);
            }
        }
        Observation::Accepted
    }
    pub(super) fn interrupt(&mut self) {
        self.outlier_since = None;
    }
    pub(super) fn candidate(&self, frame: &Frame, turn: bool, params: &Params) -> Candidate {
        let mut candidates: Vec<_> = self
            .subsets
            .iter()
            .filter(|s| {
                s.mask & frame.mask == s.mask
                    && s.ready(params)
                    && (turn
                        || (s.model_error[1].count >= params.ready_pairs
                            && s.score().is_some_and(|score| score <= params.use_max_m)))
            })
            .collect();
        candidates.sort_by(|a, b| {
            (b.mask & SLOT_MASK)
                .count_ones()
                .cmp(&(a.mask & SLOT_MASK).count_ones())
                .then_with(|| (b.mask & HIP_MASK).cmp(&(a.mask & HIP_MASK)))
                .then_with(|| b.samples.cmp(&a.samples))
                .then_with(|| lex_slots(a.mask).cmp(&lex_slots(b.mask)))
        });
        let Some(mut frozen) = candidates.first().and_then(|s| s.frozen()) else {
            return Candidate::Unavailable;
        };
        frozen.range = Some(Arc::new((self.min, self.max)));
        if self.in_range(frame, frozen.mask, params) {
            Candidate::Available(frozen)
        } else {
            Candidate::OutOfRange
        }
    }
    pub(super) fn in_range(&self, frame: &Frame, mask: u8, params: &Params) -> bool {
        mask & frame.mask == mask
            && indices(mask).filter(|&i| i != 0).all(|i| {
                frame.values[i] >= self.min[i] - params.ridge_range_margin
                    && frame.values[i] <= self.max[i] + params.ridge_range_margin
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
fn dimension(mask: u8) -> usize {
    BASE + SLOT * (mask & SLOT_MASK).count_ones() as usize + HIP * usize::from(mask & HIP_MASK != 0)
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

/// Cholesky of a packed symmetric matrix, with three right-hand sides.
fn solve(matrix: &[f64], rhs: &[[f64; 3]]) -> Option<Vec<[f64; 3]>> {
    let d = rhs.len();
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
    let mut solution = vec![[0.0; 3]; d];
    for k in 0..3 {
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
        .then_some(solution)
}

#[cfg(test)]
mod le17_tests;
#[cfg(test)]
#[path = "../../tests/common/loss_ridge_body.rs"]
mod leg_body;
#[cfg(test)]
mod tests;
