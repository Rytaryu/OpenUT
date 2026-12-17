use std::collections::{BTreeMap, VecDeque};

use super::model::{self, Observation, Pair};
use super::{
    EstimateOutput, Event, EventKind, Offset, Params, Phase, Reason, Reference, ReferenceId,
    TrackerSample, base_status, finite, seconds,
};
use crate::{Quat, Vec3};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Statistics {
    pub nonfinite: u64,
    /// Invalid latest reference values, counted only by `prepare`, not `learn`.
    pub invalid_references: u64,
    pub backwards: u64,
    pub clamped: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScoreObservation {
    pub start_us: u64,
    pub at_us: u64,
    pub model: Vec3,
    pub hold: Vec3,
    pub theta: [f64; 8],
    pub offset: Offset,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PairStatus {
    pub reference: ReferenceId,
    pub theta: [f64; 8],
    pub samples: u64,
    pub pairs: [u64; 2],
    pub outliers: u64,
    pub score_m: Option<f64>,
    pub hold_score_m: Option<f64>,
    pub sigma_m: f64,
    pub ready: bool,
    pub errors: [Option<ScoreObservation>; 2],
}

#[derive(Clone, Debug)]
struct Frozen {
    reference: ReferenceId,
    theta: [f64; 8],
    offset: Offset,
    at_us: u64,
}
#[derive(Clone, Copy, Debug)]
struct Blend {
    at_us: u64,
    duration: f64,
    offset: Vec3,
}
#[derive(Clone, Debug)]
struct Pending {
    sample: TrackerSample,
    previous: Option<Vec3>,
    eligible: bool,
    snapshot: bool,
}
#[derive(Clone, Debug)]
struct History {
    at_us: u64,
    reference: ReferenceId,
    position: Vec3,
    residual: f64,
}
#[derive(Clone, Debug)]
struct Tracker {
    phase: Phase,
    pairs: BTreeMap<ReferenceId, Pair>,
    last_position: Option<Vec3>,
    last_at: Option<u64>,
    last_status: i8,
    tracked_since: Option<u64>,
    sample_bucket: Option<u64>,
    active: Option<Frozen>,
    blend: Option<Blend>,
    pending: Option<Pending>,
    history: VecDeque<History>,
    runaway_since: Option<u64>,
    runaway_end_since: Option<u64>,
    runaway_start: Option<u64>,
}
impl Default for Tracker {
    fn default() -> Self {
        Self {
            phase: Phase::Tracking,
            pairs: BTreeMap::new(),
            last_position: None,
            last_at: None,
            last_status: -1,
            tracked_since: None,
            sample_bucket: None,
            active: None,
            blend: None,
            pending: None,
            history: VecDeque::new(),
            runaway_since: None,
            runaway_end_since: None,
            runaway_start: None,
        }
    }
}

/// Session-local estimator for any number of trackers. It owns no IO and is
/// cloneable so offline evaluation can fork the exact pre-loss learning state.
#[derive(Clone, Debug, Default)]
pub struct Estimator {
    params: Params,
    calibrated: bool,
    runaway: bool,
    report_tracked: bool,
    floor: Option<f64>,
    trackers: BTreeMap<u32, Tracker>,
    statistics: Statistics,
}
impl Estimator {
    pub fn new(params: Params) -> Result<Self, super::ParameterError> {
        params.validate()?;
        Ok(Self {
            params,
            ..Self::default()
        })
    }
    pub fn params(&self) -> &Params {
        &self.params
    }
    pub fn statistics(&self) -> &Statistics {
        &self.statistics
    }
    pub fn set_runaway(&mut self, enabled: bool) {
        self.runaway = enabled;
    }
    pub fn set_report_tracked(&mut self, enabled: bool) {
        self.report_tracked = enabled;
    }

    /// Changes calibration availability and discards all dependent learning.
    pub fn set_calibrated(&mut self, available: bool, at_us: u64) -> Vec<Event> {
        if self.calibrated == available {
            return Vec::new();
        }
        self.calibrated = available;
        self.reset_all(Reason::Calibration, at_us)
    }
    pub fn reset_all(&mut self, reason: Reason, at_us: u64) -> Vec<Event> {
        if matches!(reason, Reason::Calibration | Reason::SpaceChange) {
            self.floor = None;
        }
        self.trackers
            .iter_mut()
            .map(|(&dev, t)| reset(t, dev, reason, at_us))
            .collect()
    }
    /// A reconnect resets this tracker and every pair which used it as a reference.
    pub fn reset_tracker(&mut self, dev: u32, reason: Reason, at_us: u64) -> Vec<Event> {
        let mut events = Vec::new();
        if let Some(t) = self.trackers.get_mut(&dev) {
            events.push(reset(t, dev, reason, at_us));
        }
        events.extend(self.forget_reference(ReferenceId::Tracker(dev), at_us));
        events
    }
    /// Call on disconnect, device-kind/role changes, not on a transient stale pose.
    pub fn forget_reference(&mut self, id: ReferenceId, at_us: u64) -> Vec<Event> {
        let mut events = Vec::new();
        for (&dev, t) in &mut self.trackers {
            if t.pairs.remove(&id).is_some() {
                if t.active.as_ref().is_some_and(|a| a.reference == id) {
                    t.active = None;
                }
                events.push(event(
                    dev,
                    at_us,
                    EventKind::Reset,
                    Some(id),
                    None,
                    0.0,
                    Some(Reason::RefLost),
                ));
            }
        }
        events
    }
    pub fn pair_status(&self, dev: u32, id: ReferenceId) -> Option<PairStatus> {
        let p = self.trackers.get(&dev)?.pairs.get(&id)?;
        Some(PairStatus {
            reference: id,
            theta: p.theta(),
            samples: p.samples(),
            pairs: p.pairs(),
            outliers: p.outliers(),
            score_m: p.score(),
            hold_score_m: p.hold_score(),
            sigma_m: p.sigma(),
            ready: p.ready(&self.params),
            errors: p.last_errors().map(|e| {
                e.map(|v| ScoreObservation {
                    start_us: v.start_us,
                    at_us: v.at_us,
                    model: v.model,
                    hold: v.hold,
                    theta: v.theta,
                    offset: v.offset,
                })
            }),
        })
    }
    /// Records a known tracked floor observation without storing its coordinates.
    pub fn observe_floor(&mut self, height: f64) {
        if height.is_finite() {
            self.floor = Some(self.floor.map_or(height, |old| old.min(height)));
        }
    }

    /// Seed a fresh runtime's fallback with the last position actually sent.
    /// This retains no fit, scoring history, loss branch or recovery blend.
    pub fn seed_position(&mut self, dev: u32, position: Vec3) {
        if finite(position) {
            self.trackers.insert(
                dev,
                Tracker {
                    last_position: Some(position),
                    ..Tracker::default()
                },
            );
        }
    }

    pub fn prepare(&mut self, sample: TrackerSample, references: &[Reference]) -> EstimateOutput {
        let (refs, invalid_references) =
            available(references, sample.at_us, sample.dev, &self.params);
        self.statistics.invalid_references = self
            .statistics
            .invalid_references
            .saturating_add(invalid_references);
        for r in refs.values() {
            if matches!(
                r.id,
                ReferenceId::Left | ReferenceId::Right | ReferenceId::Tracker(_)
            ) {
                self.observe_floor(r.position.y);
            }
        }
        let state3_reset = base_status(sample.status) == 3
            && finite(sample.position)
            && finite(sample.velocity)
            && sample.rotation.normalized().is_some()
            && self.trackers.get(&sample.dev).is_none_or(|t| {
                t.last_status != 3 && t.last_at.is_none_or(|at| sample.at_us >= at)
            });
        let dependent_events = if state3_reset {
            self.forget_reference(ReferenceId::Tracker(sample.dev), sample.at_us)
        } else {
            Vec::new()
        };
        let t = self.trackers.entry(sample.dev).or_default();
        t.pending = None;
        if t.last_at.is_some_and(|last| sample.at_us < last) {
            self.statistics.backwards = self.statistics.backwards.saturating_add(1);
            interrupt_runaway(t);
            for pair in t.pairs.values_mut() {
                pair.interrupt();
            }
            return fallback(t, sample, false);
        }
        if !finite(sample.position)
            || !finite(sample.velocity)
            || sample.rotation.normalized().is_none()
        {
            self.statistics.nonfinite = self.statistics.nonfinite.saturating_add(1);
            interrupt_runaway(t);
            for pair in t.pairs.values_mut() {
                pair.interrupt();
            }
            return fallback(t, sample, true);
        }
        let previous = t.last_position;
        let previous_phase = t.phase;
        let status = base_status(sample.status);
        let dt = t
            .last_at
            .map_or(0.0, |last| seconds(sample.at_us.saturating_sub(last)));
        let mut events = dependent_events;
        if status == 2 {
            t.tracked_since.get_or_insert(sample.at_us);
        } else {
            t.tracked_since = None;
            interrupt_runaway(t);
        }
        if status == 3 {
            if t.last_status != 3 {
                events.push(reset(t, sample.dev, Reason::State3, sample.at_us));
            }
            t.phase = Phase::Holding;
        }
        let mut position = sample.position;
        let mut state = sample.state;
        let mut velocity = sample.velocity;
        let mut clamped = false;
        if status == 2 && t.phase == Phase::Runaway {
            if runaway_ended(t, &sample, &refs, &self.params) {
                if t.runaway_start.is_some_and(|start| {
                    seconds(sample.at_us.saturating_sub(start)) >= self.params.runaway_max_s
                }) && let Some(id) = t.active.as_ref().map(|a| a.reference)
                {
                    t.pairs.remove(&id);
                    events.push(event(
                        sample.dev,
                        sample.at_us,
                        EventKind::Reset,
                        Some(id),
                        None,
                        0.0,
                        Some(Reason::Outlier),
                    ));
                }
                begin_blend(t, &sample, &self.params, &mut events);
            }
        } else if status == 2 && matches!(t.phase, Phase::Estimating | Phase::Holding) {
            begin_blend(t, &sample, &self.params, &mut events);
        } else if status == 2
            && t.phase == Phase::Tracking
            && self.runaway
            && self.calibrated
            && runaway_detected(t, &sample, &refs, &self.params)
        {
            connect(
                t,
                &sample,
                &refs,
                &self.params,
                EventKind::Runaway,
                &mut events,
            );
            if t.active.is_some() {
                t.phase = Phase::Runaway;
                t.runaway_start = Some(sample.at_us);
            }
        }
        if status == 4 || (status == 2 && t.phase == Phase::Runaway) {
            let was_runaway = t.phase == Phase::Runaway;
            let active_available = t
                .active
                .as_ref()
                .is_some_and(|a| refs.contains_key(&a.reference));
            if !active_available || !matches!(t.phase, Phase::Estimating | Phase::Runaway) {
                let kind = match t.phase {
                    Phase::Holding => EventKind::Resume,
                    Phase::Estimating | Phase::Runaway => EventKind::Switch,
                    _ => EventKind::Start,
                };
                if self.calibrated {
                    connect(t, &sample, &refs, &self.params, kind, &mut events);
                } else {
                    hold(t, &sample, Reason::NotReady, &mut events);
                }
            }
            if let Some(a) = &t.active {
                if let Some(reference) = refs.get(&a.reference) {
                    if was_runaway && status == 4 {
                        events.push(event(
                            sample.dev,
                            sample.at_us,
                            EventKind::Start,
                            Some(a.reference),
                            t.pairs.get(&a.reference).and_then(Pair::score),
                            a.offset
                                .value(seconds(sample.at_us.saturating_sub(a.at_us)), &self.params)
                                .norm(),
                            None,
                        ));
                    }
                    position = model::predict(
                        a.theta,
                        reference,
                        sample.rotation.normalized().unwrap_or(Quat::IDENTITY),
                    ) + a
                        .offset
                        .value(seconds(sample.at_us.saturating_sub(a.at_us)), &self.params);
                    if sample.at_us == a.at_us
                        && let Some(last) = previous
                    {
                        position = last;
                    }
                    let before = position;
                    if let Some(height) = self.floor {
                        position.y = position.y.max(height - self.params.floor_margin_m);
                    }
                    if (position - reference.position).norm() > self.params.ref_max_m {
                        position = reference.position
                            + limited(position - reference.position, self.params.ref_max_m);
                    }
                    if let Some(last) = previous
                        && (position - last).norm() > self.params.max_speed_m_s * dt
                    {
                        position = last + limited(position - last, self.params.max_speed_m_s * dt);
                    }
                    clamped = position != before;
                    t.phase = if was_runaway && status == 2 {
                        Phase::Runaway
                    } else {
                        Phase::Estimating
                    };
                    state = u8::from(!self.report_tracked);
                } else {
                    position = previous.unwrap_or(sample.position);
                    state = if previous.is_some() { 1 } else { 2 };
                }
            } else {
                position = previous.unwrap_or(sample.position);
                state = if previous.is_some() { 1 } else { 2 };
            }
            velocity = Vec3::ZERO;
        } else if status == 2 && t.phase == Phase::Blending {
            if let Some(blend) = t.blend {
                let u = seconds(sample.at_us.saturating_sub(blend.at_us));
                if u >= blend.duration {
                    t.phase = Phase::Tracking;
                    t.blend = None;
                    t.active = None;
                    events.push(event(
                        sample.dev,
                        sample.at_us,
                        EventKind::Tracked,
                        None,
                        None,
                        0.0,
                        None,
                    ));
                } else {
                    position = sample.position + blend.offset * (1.0 - u / blend.duration);
                    state = 0;
                    velocity = Vec3::ZERO;
                }
            }
        } else if status == 3 {
            position = previous.unwrap_or(sample.position);
            state = if previous.is_some() { 1 } else { 2 };
            velocity = Vec3::ZERO;
        } else if status != 2 {
            state = 2;
            velocity = Vec3::ZERO;
        }
        if !finite(position) || !finite(velocity) {
            self.statistics.nonfinite = self.statistics.nonfinite.saturating_add(1);
            hold(t, &sample, Reason::RefLost, &mut events);
            position = previous.unwrap_or(Vec3::ZERO);
            velocity = Vec3::ZERO;
            state = if previous.is_some() { 1 } else { 2 };
        }
        if status == 2 && t.phase == Phase::Tracking {
            self.floor = Some(self.floor.map_or(position.y, |old| old.min(position.y)));
        }
        let eligible = status == 2
            && t.phase == Phase::Tracking
            && self.calibrated
            && t.tracked_since.is_some_and(|start| {
                seconds(sample.at_us.saturating_sub(start)) >= self.params.settle_s
            });
        t.pending = Some(Pending {
            sample,
            previous,
            eligible,
            snapshot: previous_phase == Phase::Tracking && t.last_status == 2,
        });
        t.last_position = if state < 2 { Some(position) } else { previous };
        t.last_at = Some(sample.at_us);
        t.last_status = status;
        if clamped {
            self.statistics.clamped = self.statistics.clamped.saturating_add(1);
        }
        EstimateOutput {
            position,
            rotation: sample.rotation,
            velocity,
            state,
            phase: t.phase,
            events,
            clamped,
        }
    }

    /// Trains only the exact prepared sample; call after handing the pose to the
    /// bridge. Outliers and all fallback phases leave the fitted sums untouched.
    pub fn learn(&mut self, sample: TrackerSample, references: &[Reference]) -> Vec<Event> {
        let (refs, _) = available(references, sample.at_us, sample.dev, &self.params);
        let Some(t) = self.trackers.get_mut(&sample.dev) else {
            return Vec::new();
        };
        let Some(pending) = t.pending.take() else {
            return Vec::new();
        };
        if pending.sample != sample || !pending.eligible {
            for pair in t.pairs.values_mut() {
                pair.interrupt();
            }
            return Vec::new();
        }
        let bucket = (seconds(sample.at_us) * self.params.sample_hz).floor() as u64;
        if t.sample_bucket == Some(bucket) {
            return Vec::new();
        }
        t.sample_bucket = Some(bucket);
        for (id, pair) in &mut t.pairs {
            if !refs.contains_key(id) {
                pair.interrupt();
            }
        }
        let mut events = Vec::new();
        let mut normalized = sample;
        normalized.rotation = sample.rotation.normalized().unwrap_or(Quat::IDENTITY);
        for (&id, reference) in &refs {
            let pair = t.pairs.entry(id).or_insert_with(Pair::new);
            if pair.observe(
                &normalized,
                reference,
                if pending.snapshot {
                    pending.previous
                } else {
                    None
                },
                &self.params,
            ) == Observation::Reset
            {
                events.push(event(
                    sample.dev,
                    sample.at_us,
                    EventKind::Reset,
                    Some(id),
                    None,
                    0.0,
                    Some(Reason::Outlier),
                ));
            }
        }
        events
    }
    /// Offline helper. Runtime callers should use `prepare`, send, then `learn`.
    pub fn step(&mut self, sample: TrackerSample, references: &[Reference]) -> EstimateOutput {
        let mut output = self.prepare(sample, references);
        output.events.extend(self.learn(sample, references));
        output
    }
}

fn available(
    references: &[Reference],
    at_us: u64,
    dev: u32,
    params: &Params,
) -> (BTreeMap<ReferenceId, Reference>, u64) {
    let mut latest = BTreeMap::new();
    for r in references {
        if r.id == ReferenceId::Tracker(dev) || r.at_us > at_us {
            continue;
        }
        if latest
            .get(&r.id)
            .is_none_or(|old: &Reference| old.at_us <= r.at_us)
        {
            latest.insert(r.id, *r);
        }
    }
    let mut invalid_references = 0u64;
    latest.retain(|_, r| {
        if !finite(r.position) || r.rotation.normalized().is_none() {
            invalid_references = invalid_references.saturating_add(1);
        }
        let good = r.valid
            && finite(r.position)
            && r.rotation.normalized().is_some()
            && !(r.id == ReferenceId::Hmd && r.worn == Some(false))
            && seconds(at_us.saturating_sub(r.at_us)) * 1000.0 <= params.ref_max_age_ms;
        if good {
            r.rotation = r.rotation.normalized().unwrap_or(Quat::IDENTITY);
        }
        good
    });
    (latest, invalid_references)
}
fn limited(v: Vec3, max: f64) -> Vec3 {
    let length = v.norm();
    if length > max && length > 0.0 {
        v * (max / length)
    } else {
        v
    }
}
fn mm(value: f64) -> u64 {
    if value.is_finite() {
        (value.max(0.0) * 1000.0).round() as u64
    } else {
        0
    }
}
fn event(
    dev: u32,
    at_us: u64,
    kind: EventKind,
    reference: Option<ReferenceId>,
    score: Option<f64>,
    offset: f64,
    reason: Option<Reason>,
) -> Event {
    Event {
        at_us,
        dev,
        kind,
        reference,
        score_mm: score.map(mm),
        offset_mm: mm(offset),
        reason,
    }
}
fn reset(t: &mut Tracker, dev: u32, reason: Reason, at_us: u64) -> Event {
    t.pairs.clear();
    t.sample_bucket = None;
    t.tracked_since = None;
    t.active = None;
    t.blend = None;
    t.pending = None;
    t.history.clear();
    t.runaway_since = None;
    t.runaway_start = None;
    t.runaway_end_since = None;
    t.phase = if t.last_status == 2 {
        Phase::Tracking
    } else {
        Phase::Holding
    };
    if reason == Reason::Reconnect {
        t.last_position = None;
        t.last_at = None;
        t.last_status = -1;
    }
    event(dev, at_us, EventKind::Reset, None, None, 0.0, Some(reason))
}
fn fallback(t: &Tracker, sample: TrackerSample, invalid: bool) -> EstimateOutput {
    EstimateOutput {
        position: t.last_position.unwrap_or(Vec3::ZERO),
        rotation: sample.rotation.normalized().unwrap_or(Quat::IDENTITY),
        velocity: Vec3::ZERO,
        state: if invalid || t.last_position.is_none() {
            2
        } else {
            1
        },
        phase: t.phase,
        events: Vec::new(),
        clamped: false,
    }
}
fn best_pair<'a>(
    t: &'a Tracker,
    refs: &BTreeMap<ReferenceId, Reference>,
    params: &Params,
) -> Option<(ReferenceId, &'a Pair)> {
    t.pairs
        .iter()
        .filter(|(id, p)| refs.contains_key(id) && p.ready(params))
        .min_by(|(ida, a), (idb, b)| {
            a.score()
                .unwrap_or(f64::INFINITY)
                .total_cmp(&b.score().unwrap_or(f64::INFINITY))
                .then(ida.cmp(idb))
        })
        .map(|(&id, p)| (id, p))
}
fn choose<'a>(
    t: &'a Tracker,
    refs: &BTreeMap<ReferenceId, Reference>,
    params: &Params,
) -> Option<(ReferenceId, &'a Pair)> {
    best_pair(t, refs, params).filter(|(_, p)| {
        p.score()
            .is_some_and(|s| p.hold_score().is_none_or(|hold| s < hold))
    })
}
fn hold(t: &mut Tracker, sample: &TrackerSample, reason: Reason, events: &mut Vec<Event>) {
    if t.phase != Phase::Holding {
        events.push(event(
            sample.dev,
            sample.at_us,
            EventKind::Hold,
            None,
            None,
            0.0,
            Some(reason),
        ));
    }
    t.phase = Phase::Holding;
    t.active = None;
    t.blend = None;
}
fn connect(
    t: &mut Tracker,
    sample: &TrackerSample,
    refs: &BTreeMap<ReferenceId, Reference>,
    params: &Params,
    kind: EventKind,
    events: &mut Vec<Event>,
) {
    let selection = if kind == EventKind::Runaway {
        best_pair(t, refs, params)
    } else {
        choose(t, refs, params)
    }
    .map(|(id, p)| (id, p.theta(), p.sigma(), p.score()));
    if let Some((id, theta, sigma, score)) = selection {
        let prediction = model::predict(
            theta,
            &refs[&id],
            sample.rotation.normalized().unwrap_or(Quat::IDENTITY),
        );
        let initial = t.last_position.unwrap_or(sample.position) - prediction;
        t.active = Some(Frozen {
            reference: id,
            theta,
            offset: Offset::new(initial, sigma, params),
            at_us: sample.at_us,
        });
        t.blend = None;
        t.phase = Phase::Estimating;
        events.push(event(
            sample.dev,
            sample.at_us,
            kind,
            Some(id),
            score,
            initial.norm(),
            None,
        ));
    } else {
        let reason = if t.active.is_some() {
            Reason::RefLost
        } else if t.pairs.values().any(|p| p.samples() > 0) {
            Reason::NoModel
        } else {
            Reason::NotReady
        };
        hold(t, sample, reason, events);
    }
}
fn begin_blend(t: &mut Tracker, sample: &TrackerSample, params: &Params, events: &mut Vec<Event>) {
    let delta = t.last_position.unwrap_or(sample.position) - sample.position;
    t.runaway_start = None;
    t.runaway_since = None;
    t.runaway_end_since = None;
    if delta.norm() < 0.01 {
        t.phase = Phase::Tracking;
        t.blend = None;
        t.active = None;
        events.push(event(
            sample.dev,
            sample.at_us,
            EventKind::Tracked,
            None,
            None,
            0.0,
            None,
        ));
    } else {
        t.phase = Phase::Blending;
        t.blend = Some(Blend {
            at_us: sample.at_us,
            duration: (delta.norm() / params.blend_speed_m_s)
                .clamp(params.blend_min_s, params.blend_max_s),
            offset: delta,
        });
        events.push(event(
            sample.dev,
            sample.at_us,
            EventKind::Recover,
            t.active.as_ref().map(|a| a.reference),
            None,
            delta.norm(),
            None,
        ));
    }
}
// Invalid/untracked input breaks the detector's continuous conditions, while
// retaining the fit and the frozen model/offset of an existing loss.
fn interrupt_runaway(t: &mut Tracker) {
    t.runaway_since = None;
    t.runaway_end_since = None;
    t.history.clear();
}
fn runaway_detected(
    t: &mut Tracker,
    sample: &TrackerSample,
    refs: &BTreeMap<ReferenceId, Reference>,
    params: &Params,
) -> bool {
    let Some((id, pair)) = best_pair(t, refs, params) else {
        t.runaway_since = None;
        t.history.clear();
        return false;
    };
    let reference = refs[&id];
    let residual = (sample.position
        - model::predict(
            pair.theta(),
            &reference,
            sample.rotation.normalized().unwrap_or(Quat::IDENTITY),
        ))
    .norm();
    let threshold = params.runaway_m.max(params.runaway_sigma * pair.sigma());
    let earlier = t
        .history
        .iter()
        .rev()
        .find(|h| h.reference == id && sample.at_us.saturating_sub(h.at_us) >= 500_000);
    let condition = earlier.is_some_and(|old| {
        residual > threshold
            && residual > old.residual
            && (reference.position - old.position).norm()
                / seconds(sample.at_us.saturating_sub(old.at_us))
                < params.runaway_ref_speed_m_s
    });
    t.history.push_back(History {
        at_us: sample.at_us,
        reference: id,
        position: reference.position,
        residual,
    });
    while t.history.len() > 1
        && t.history
            .get(1)
            .is_some_and(|h| sample.at_us.saturating_sub(h.at_us) >= 500_000)
    {
        t.history.pop_front();
    }
    if condition {
        let start = t.runaway_since.get_or_insert(sample.at_us);
        seconds(sample.at_us.saturating_sub(*start)) >= params.runaway_hold_s
    } else {
        t.runaway_since = None;
        false
    }
}
fn runaway_ended(
    t: &mut Tracker,
    sample: &TrackerSample,
    refs: &BTreeMap<ReferenceId, Reference>,
    params: &Params,
) -> bool {
    if t.runaway_start
        .is_some_and(|start| seconds(sample.at_us.saturating_sub(start)) >= params.runaway_max_s)
    {
        return true;
    }
    let below = t
        .active
        .as_ref()
        .and_then(|a| refs.get(&a.reference).map(|r| (a, r)))
        .is_some_and(|(a, r)| {
            let sigma = t.pairs.get(&a.reference).map_or(0.0, Pair::sigma);
            (sample.position
                - model::predict(
                    a.theta,
                    r,
                    sample.rotation.normalized().unwrap_or(Quat::IDENTITY),
                ))
            .norm()
                < params.runaway_m.max(params.runaway_sigma * sigma) * 0.5
        });
    if below {
        let start = t.runaway_end_since.get_or_insert(sample.at_us);
        seconds(sample.at_us.saturating_sub(*start)) >= params.runaway_end_s
    } else {
        t.runaway_end_since = None;
        false
    }
}
