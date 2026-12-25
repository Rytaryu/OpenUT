use std::collections::BTreeMap;

use openut_space::Quat;
use openut_space::estimate::{
    EstimateOutput, Estimator, EventKind, ModelSwapCounter, Phase, Reason, Reference, ReferenceId,
    TrackerSample,
};

use crate::motion_record::Row;

use super::super::comparison::{IntervalSample, Measures, ReadySample, VariantInterval};
use super::{Converted, Interval, Key, SECOND, reason_name};

#[derive(Clone, Debug)]
pub(super) struct IntervalDetails {
    start_us: u64,
    length_us: u64,
    learn_us: u64,
    origin_us: u64,
    early_hold_max_m: f64,
    first: bool,
    used: Option<String>,
    refs: Option<Vec<String>>,
    reason: Option<String>,
    score_m: Option<f64>,
    fixing: bool,
    ridge: bool,
    turn_s: Option<f64>,
    turn_deg: f64,
    initial_rotation: Option<Quat>,
    previous_us: Option<u64>,
    previous_ood: bool,
    ood_us: u64,
    guard_start: u64,
    guard: u64,
    swaps: ModelSwapCounter,
    prior_enabled: bool,
    part: Option<String>,
    prior: bool,
    hip: bool,
}

impl IntervalDetails {
    pub(super) fn new(
        start_us: u64,
        length_us: u64,
        learning_start_us: u64,
        origin_us: u64,
        guard_start: u64,
    ) -> Self {
        Self {
            start_us,
            length_us,
            learn_us: start_us.saturating_sub(learning_start_us),
            origin_us,
            early_hold_max_m: 0.0,
            first: true,
            used: None,
            refs: None,
            reason: None,
            score_m: None,
            fixing: false,
            ridge: false,
            turn_s: None,
            turn_deg: 10.0,
            initial_rotation: None,
            previous_us: None,
            previous_ood: false,
            ood_us: 0,
            guard_start,
            guard: 0,
            swaps: ModelSwapCounter::default(),
            prior_enabled: false,
            part: None,
            prior: false,
            hip: false,
        }
    }

    pub(super) fn prior_enabled(&mut self, enabled: bool) {
        self.prior_enabled = enabled;
    }

    pub(super) fn add(
        &mut self,
        output: &EstimateOutput,
        value: &Converted,
        estimator: &Estimator,
    ) {
        let elapsed = value.sample.at_us.saturating_sub(self.start_us);
        if elapsed <= self.length_us / 4 {
            self.early_hold_max_m = self.early_hold_max_m.max((value.hold - value.truth).norm());
        }
        let diagnostics = estimator.diagnostics(value.sample.dev);
        if self.first {
            self.turn_deg = diagnostics
                .as_ref()
                .and_then(|state| state.turn_deg)
                .unwrap_or(estimator.params().turn_undecided_deg);
            if self.prior_enabled {
                let parts = estimator.parts_status();
                self.part = if parts.torso == Some(value.sample.dev) {
                    Some("torso")
                } else if parts.left == Some(value.sample.dev) {
                    Some("left")
                } else if parts.right == Some(value.sample.dev) {
                    Some("right")
                } else {
                    None
                }
                .map(str::to_owned);
            }
            self.reason = output
                .events
                .iter()
                .find(|event| event.kind == EventKind::Hold)
                .and_then(|event| event.reason)
                .map(reason_name)
                .map(str::to_owned);
            self.first = false;
        }
        self.ridge |= output.phase == Phase::Estimating
            && diagnostics
                .as_ref()
                .is_some_and(|state| state.ridge_active_mask.is_some());
        if let Some(current) = value.sample.rotation.normalized() {
            let initial = *self.initial_rotation.get_or_insert(current);
            let dot = (initial.w * current.w
                + initial.x * current.x
                + initial.y * current.y
                + initial.z * current.z)
                .abs()
                .clamp(0.0, 1.0);
            // This reports the same physical threshold for score and turn
            // variants, without changing either estimator's gate.
            if self.turn_s.is_none()
                && dot <= (self.turn_deg.to_radians() * 0.5).cos() + 4.0 * f64::EPSILON
            {
                self.turn_s = Some(elapsed as f64 / SECOND as f64);
            }
        }
        // Integrate the phase that applied after the preceding pose, up to this
        // pose. The final tail is included when the selected interval closes.
        let current_ood = output.phase == Phase::Holding
            && output
                .events
                .iter()
                .rev()
                .find_map(|event| {
                    matches!(
                        event.kind,
                        EventKind::Hold | EventKind::Resume | EventKind::Start
                    )
                    .then_some(event.reason == Some(Reason::Ood))
                })
                .unwrap_or(self.previous_ood);
        if let Some(previous) = self.previous_us
            && self.previous_ood
        {
            self.ood_us += value.sample.at_us.saturating_sub(previous);
        }
        self.previous_ood = current_ood;
        self.previous_us = Some(value.sample.at_us);
        self.guard = estimator
            .statistics()
            .guarded_references
            .saturating_sub(self.guard_start);
        for event in &output.events {
            self.swaps.observe(event);
            if matches!(
                event.kind,
                EventKind::Start | EventKind::Resume | EventKind::Switch
            ) && let Some(sigma) = event
                .reference
                .and_then(|id| super::model_sigma(estimator, value.sample.dev, id))
            {
                self.fixing |= event.offset_mm as f64 / 1000.0
                    > estimator
                        .params()
                        .start_m
                        .max(estimator.params().start_sigma * sigma);
            }
        }
        if self.used.is_some() || output.phase != Phase::Estimating {
            return;
        }
        let Some(event) = output.events.iter().find(|event| {
            matches!(
                event.kind,
                EventKind::Start | EventKind::Resume | EventKind::Switch
            ) && event.reference.is_some()
        }) else {
            return;
        };
        let id = event.reference.unwrap_or(ReferenceId::Ridge);
        self.used = Some(id.name());
        if id == ReferenceId::Ridge {
            if let Some(status) = estimator.ridge_status(value.sample.dev)
                && let Some(mask) = diagnostics.and_then(|d| d.ridge_active_mask)
            {
                // Turn gating can hold at the interval start. These flags
                // describe the same first selected model as used and refs.
                if self.prior_enabled {
                    self.prior = estimator.ridge_uses_prior(value.sample.dev, mask);
                    self.hip = mask & (1 << 4) != 0;
                }
                self.refs = Some(
                    status
                        .slots
                        .iter()
                        .enumerate()
                        .filter(|(index, _)| mask & (1 << index) != 0)
                        .map(|(_, id)| id.name())
                        .collect(),
                );
                if let Some(subset) = status.subsets.iter().find(|s| s.mask == mask) {
                    self.score_m = subset.score_m;
                }
            }
        } else if let Some(pair) = estimator.pair_status(value.sample.dev, id) {
            self.score_m = pair.score_m;
        }
    }

    pub(super) fn refresh_learning_start(&mut self, learning_start_us: u64) {
        self.learn_us = self.start_us.saturating_sub(learning_start_us);
    }

    pub(super) fn finish(&mut self, estimator: &Estimator) {
        if self.previous_ood
            && let Some(previous) = self.previous_us
        {
            self.ood_us += self
                .start_us
                .saturating_add(self.length_us)
                .saturating_sub(previous);
        }
        self.previous_ood = false;
        self.guard = estimator
            .statistics()
            .guarded_references
            .saturating_sub(self.guard_start);
    }

    pub(super) fn report(&self, key: Key, interval: &Interval) -> IntervalSample {
        let measurements = |values: &super::ErrorSum| Measures {
            mean_m: values.total / values.count.max(1) as f64,
            end_m: values.end,
            max_m: values.maximum,
        };
        let estimate = measurements(&interval.estimate);
        // The masked tracker stays lost, so the interval is a single loss.
        let swaps = self.swaps.loss(key.id());
        IntervalSample {
            tracker: key.name(),
            length_us: self.length_us,
            start_us: self.start_us.saturating_sub(self.origin_us),
            learn_us: self.learn_us,
            hold: measurements(&interval.hold),
            early_hold_max_m: self.early_hold_max_m,
            estimate: VariantInterval {
                model: interval.model,
                ridge: self.ridge,
                used: self.used.clone(),
                refs: self.refs.clone(),
                reason: self.reason.clone(),
                score_m: self.score_m,
                mean_m: estimate.mean_m,
                end_m: estimate.end_m,
                max_m: estimate.max_m,
                clamped: interval.clamped,
                switched: interval.switched,
                fixing: self.fixing,
                turn_s: self.turn_s,
                turn_deg: self.turn_deg,
                switches: swaps.switches,
                model_swaps: swaps.model_swaps,
                swap_m: swaps.swap_mm.map(|mm| mm as f64 / 1000.0),
                ood_s: self.ood_us as f64 / SECOND as f64,
                guard: self.guard,
                part: self.prior_enabled.then(|| self.part.clone()),
                prior: self.prior_enabled.then_some(self.prior),
                hip: self.prior_enabled.then_some(self.hip),
            },
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(in crate::motion_eval) struct Learning {
    origin_us: Option<u64>,
    global_start: u64,
    physical_start: BTreeMap<Key, u64>,
    ridge_progress: BTreeMap<Key, RidgeProgress>,
    active: BTreeMap<Key, ReadySample>,
    completed: Vec<ReadySample>,
}

#[derive(Clone, Debug)]
struct RidgeProgress {
    bucket: u64,
    solves: u64,
    samples: Vec<u64>,
}

impl Learning {
    pub(in crate::motion_eval) fn origin(&mut self, t: Option<u64>) {
        if self.origin_us.is_none()
            && let Some(t) = t
        {
            self.origin_us = Some(t);
            self.global_start = t;
        }
    }

    pub(in crate::motion_eval) fn origin_us(&self) -> u64 {
        self.origin_us.unwrap_or(0)
    }

    pub(in crate::motion_eval) fn start(&self, key: Key) -> u64 {
        self.physical_start
            .get(&key)
            .copied()
            .unwrap_or(self.global_start)
    }

    /// The tracker that this row says has disconnected or reconnected.
    pub(in crate::motion_eval) fn reconnected(row: &Row) -> Option<u32> {
        // Other recorded estimator events describe the recording's chosen
        // method. Only this physical lifecycle marker applies to every replay.
        match row {
            Row::Est(event)
                if event.event == "reset"
                    && event.reason.as_deref() == Some("reconnect")
                    && event.reference.is_none() =>
            {
                Some(event.dev)
            }
            _ => None,
        }
    }

    pub(in crate::motion_eval) fn reconnect(row: &Row, estimator: &mut Estimator) -> Vec<u32> {
        let Some(dev) = Self::reconnected(row) else {
            return Vec::new();
        };
        estimator
            .reset_tracker(dev, Reason::Reconnect, row.t().unwrap_or(0))
            .into_iter()
            .filter(|event| event.reference.is_some())
            .map(|event| event.dev)
            .collect()
    }

    pub(in crate::motion_eval) fn before_row(
        &mut self,
        row: &Row,
        global_reset: bool,
        estimator: &mut Estimator,
    ) {
        let t = row.t().unwrap_or_else(|| self.origin_us());
        if global_reset {
            self.global_start = t;
            for key in self.active.keys().copied().collect::<Vec<_>>() {
                self.reset_physical(key, t);
            }
        }
        let discarded = Self::reconnect(row, estimator);
        if let Some(dev) = Self::reconnected(row) {
            for key in self
                .active
                .keys()
                .copied()
                .filter(|key| key.id() == dev)
                .collect::<Vec<_>>()
            {
                self.reset_physical(key, t);
            }
        }
        self.models_discarded(&discarded, t);
    }

    fn reset_physical(&mut self, key: Key, t: u64) {
        self.physical_start.insert(key, t);
        self.ridge_progress.remove(&key);
        self.reset_ready(key, t);
    }

    fn reset_ready(&mut self, key: Key, t: u64) {
        if let Some(previous) = self.active.remove(&key) {
            self.completed.push(previous);
        }
        self.active.insert(
            key,
            ReadySample {
                tracker: key.name(),
                reset_us: t.saturating_sub(self.origin_us()),
                ..ReadySample::default()
            },
        );
    }

    pub(super) fn models_discarded(&mut self, devs: &[u32], t: u64) {
        for key in self
            .active
            .keys()
            .copied()
            .filter(|key| devs.contains(&key.id()))
            .collect::<Vec<_>>()
        {
            self.ridge_progress.remove(&key);
            // A per-reference outlier/lifecycle change discards some fits, but
            // does not restart the physical learning age used by learn_min.
            if self
                .active
                .get(&key)
                .is_none_or(|row| row.reset_us != t.saturating_sub(self.origin_us()))
            {
                self.reset_ready(key, t);
            }
        }
    }

    pub(in crate::motion_eval) fn reset_events(
        &mut self,
        key: Key,
        sample: &TrackerSample,
        output: &EstimateOutput,
    ) {
        if !self.active.contains_key(&key) {
            self.reset_physical(key, self.global_start);
        }
        if output.events.iter().any(|event| {
            event.dev == sample.dev
                && event.kind == EventKind::Reset
                && event.reference.is_none()
                && matches!(event.reason, Some(Reason::State3 | Reason::Reconnect))
        }) {
            self.reset_physical(key, sample.at_us);
        }
        let discarded: Vec<_> = output
            .events
            .iter()
            .filter(|event| {
                event.kind == EventKind::Reset
                    && event.reference.is_some()
                    && matches!(event.reason, Some(Reason::Outlier | Reason::RefLost))
            })
            .map(|event| event.dev)
            .collect();
        self.models_discarded(&discarded, sample.at_us);
    }

    pub(super) fn after_pose(
        &mut self,
        key: Key,
        sample: &TrackerSample,
        output: &EstimateOutput,
        estimator: &Estimator,
        references: &[Reference],
    ) {
        self.reset_events(key, sample, output);
        // Ridge intentionally suppresses its reset event before it has ever
        // been selected. Inspect its scalar progress once per learning bucket
        // as well, so those real discards still begin a new warm-up row.
        let bucket =
            ((sample.at_us as f64 / SECOND as f64) * estimator.params().sample_hz).floor() as u64;
        let inspect_progress = self
            .ridge_progress
            .get(&key)
            .is_none_or(|last| last.bucket != bucket);
        let need_ready = self
            .active
            .get(&key)
            .is_some_and(|ready| ready.full_min.is_none() || ready.empty_min.is_none());
        let status = (inspect_progress || need_ready)
            .then(|| estimator.ridge_status(sample.dev))
            .flatten();
        if inspect_progress && let Some(status) = &status {
            let samples: Vec<_> = status.subsets.iter().map(|subset| subset.samples).collect();
            let discarded = self.ridge_progress.get(&key).is_some_and(|last| {
                status.solves < last.solves
                    || samples
                        .iter()
                        .zip(&last.samples)
                        .any(|(now, before)| now < before)
            });
            if discarded {
                self.models_discarded(&[sample.dev], sample.at_us);
            }
            self.ridge_progress.insert(
                key,
                RidgeProgress {
                    bucket,
                    solves: status.solves,
                    samples,
                },
            );
        }
        let origin = self.origin_us();
        let Some(ready) = self.active.get_mut(&key) else {
            return;
        };
        let elapsed = sample
            .at_us
            .saturating_sub(origin.saturating_add(ready.reset_us)) as f64
            / 60_000_000.0;
        if ready.joint_min.is_none()
            && references.iter().any(|reference| {
                reference.valid
                    && reference.worn != Some(false)
                    && reference.at_us <= sample.at_us
                    && sample.at_us - reference.at_us
                        <= (estimator.params().ref_max_age_ms * 1000.0) as u64
                    && estimator
                        .pair_status(sample.dev, reference.id)
                        .is_some_and(|pair| pair.ready)
            })
        {
            ready.joint_min = Some(elapsed);
        }
        if (ready.full_min.is_none() || ready.empty_min.is_none())
            && let Some(status) = status
        {
            if ready.empty_min.is_none() && status.subsets.iter().any(|s| s.mask == 0 && s.ready) {
                ready.empty_min = Some(elapsed);
            }
            if ready.full_min.is_none()
                && let Some(mask) = estimator
                    .diagnostics(sample.dev)
                    .and_then(|d| d.ridge_available_mask)
                && status.subsets.iter().any(|s| s.mask == mask && s.ready)
            {
                ready.full_min = Some(elapsed);
            }
        }
    }

    pub(super) fn finish(mut self) -> Vec<ReadySample> {
        self.completed.extend(self.active.into_values());
        self.completed
            .sort_by(|a, b| (&a.tracker, a.reset_us).cmp(&(&b.tracker, b.reset_us)));
        self.completed
    }
}

#[cfg(test)]
#[path = "replay_details_tests.rs"]
mod tests;
