use std::collections::{BTreeMap, VecDeque};
use std::path::Path;

use openut_space::estimate::{
    BinnedPrior, EstimateOutput, Estimator, EventKind, LearningRuleStatistics, Phase,
    PriorSnapshot, Reason, Reference, ReferenceId, ResumeReport, TrackerSample,
};
use openut_space::{AxisMap, BodyRotation, Calibration, Pose, Quat, Vec3};

use crate::motion_record::{
    DeviceClass, Hand, Host, ReadError, ReadStats, Record, Restart, Row, Space, SpaceCause,
    SteamVrEvent,
};
use crate::run::pipeline::MAX_VELOCITY_M_S;

#[cfg(test)]
use super::comparison::VariantReplay;
use super::comparison::{IntervalSample, NightReplay, ReadySample};
use super::prior::Input;
use super::prior_diagnostics::{Collector, NightParts};
use super::report::{
    Distribution, Errors, Horizon, LearningGuard, RealLoss, Report, Runaway, ScoreBin, Tracker,
    Tracking,
};
#[cfg(test)]
use super::select::legacy::select;
use super::select::{GridWindow, Rejected, base, spacing_us};
use super::{Options, Variant};

const SECOND: u64 = 1_000_000;
pub(super) const LENGTHS: [u64; 5] = [600_000, 3_000_000, 10_000_000, 30_000_000, 90_000_000];

#[path = "replay_details.rs"]
mod details;
use details::IntervalDetails;
pub(super) use details::Learning;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Key(pub char, pub u8);

impl Key {
    fn id(self) -> u32 {
        u32::from(self.1)
    }
    pub(super) fn name(self) -> String {
        format!("{} / {}", self.0, self.1)
    }
}

pub(crate) fn exceeds(value: f64, limit: f64) -> bool {
    // Input coordinates are f32. Preserve inclusive physical boundaries after
    // their JSON -> f32 -> f64 round trip, without accepting a real excess.
    value > limit + limit.max(1.0) * f64::from(f32::EPSILON)
}

pub(crate) fn speed(value: Vec3) -> f64 {
    value.norm()
}

fn v3(value: [f32; 3]) -> Vec3 {
    let [x, y, z] = value.map(f64::from);
    Vec3::new(x, y, z)
}
fn q4(value: [f32; 4]) -> Option<Quat> {
    let [w, x, y, z] = value.map(f64::from);
    Quat::new(w, x, y, z).normalized()
}
fn quantize(v: Vec3) -> Vec3 {
    Vec3::new(
        f64::from(v.x as f32),
        f64::from(v.y as f32),
        f64::from(v.z as f32),
    )
}
pub(super) fn quantize_q(q: Quat) -> Quat {
    Quat::new(
        f64::from(q.w as f32),
        f64::from(q.x as f32),
        f64::from(q.y as f32),
        f64::from(q.z as f32),
    )
}
fn cross(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(
        a.y * b.z - a.z * b.y,
        a.z * b.x - a.x * b.z,
        a.x * b.y - a.y * b.x,
    )
}
fn finite(v: Vec3) -> bool {
    [v.x, v.y, v.z].into_iter().all(f64::is_finite)
}

fn reference_id(device: &crate::motion_record::VrDevice) -> Option<ReferenceId> {
    match (device.c, device.hand) {
        (DeviceClass::Hmd, _) => Some(ReferenceId::Hmd),
        (DeviceClass::Controller, Some(Hand::Left)) => Some(ReferenceId::Left),
        (DeviceClass::Controller, Some(Hand::Right)) => Some(ReferenceId::Right),
        (DeviceClass::Tracker, _) => Some(ReferenceId::Vr(device.i)),
        _ => None,
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Converted {
    pub sample: TrackerSample,
    pub truth: Vec3,
    pub hold: Vec3,
    pub raw_velocity: Vec3,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Context {
    raw_positions: BTreeMap<Key, Vec3>,
    references: BTreeMap<ReferenceId, Reference>,
    vr_indices: BTreeMap<u32, ReferenceId>,
    previous_space: Option<Space>,
    send_velocity: bool,
    last_states: BTreeMap<Key, u8>,
    refit: super::refit::transform::Transform,
}

impl Context {
    pub(super) fn with_refits(events: &[super::refit::Resolved]) -> Self {
        Self {
            refit: super::refit::transform::Transform::new(events),
            ..Self::default()
        }
    }
    pub(super) fn configured(path: &Path, options: &Options) -> Self {
        Self::with_refits(&super::refit::events_for_path(options, path))
    }
    pub fn hmd(&self, t: u64) -> Option<Reference> {
        self.references
            .get(&ReferenceId::Hmd)
            .copied()
            .filter(|r| r.valid && r.worn != Some(false) && r.at_us <= t && t - r.at_us <= 100_000)
    }

    pub fn observe_row(&mut self, row: &Row) -> Vec<ReferenceId> {
        let mut forgotten = Vec::new();
        match row {
            Row::Header(header) => self.send_velocity = header.settings.send_velocity,
            Row::Vr(vr) => {
                let current: BTreeMap<_, _> = vr
                    .dev
                    .iter()
                    .filter(|device| device.on)
                    .filter_map(|device| reference_id(device).map(|id| (device.i, id)))
                    .collect();
                // Remove obsolete ownership before inserting new values. A
                // left/right swap must not erase the other hand's new pose.
                for (index, old) in &self.vr_indices {
                    if current.get(index) != Some(old) {
                        forgotten.push(*old);
                        self.references.remove(old);
                    }
                }
                for device in &vr.dev {
                    let Some(id) = reference_id(device) else {
                        continue;
                    };
                    if !device.on {
                        forgotten.push(id);
                        self.references.remove(&id);
                        continue;
                    }
                    let pose = device
                        .p
                        .zip(device.q)
                        .and_then(|(p, q)| q4(q).map(|q| (v3(p), q)));
                    let (position, rotation) = pose.unwrap_or((Vec3::ZERO, Quat::IDENTITY));
                    self.references.insert(
                        id,
                        Reference {
                            id,
                            at_us: vr.t,
                            position,
                            rotation,
                            valid: device.ok
                                && device.r == 200
                                && pose.is_some()
                                && finite(position),
                            worn: if device.c == DeviceClass::Hmd {
                                device.worn
                            } else {
                                None
                            },
                        },
                    );
                }
                self.vr_indices = current;
            }
            Row::SteamVr(event) if event.event == SteamVrEvent::Disconnected => {
                forgotten.extend(self.vr_indices.values().copied());
                self.references
                    .retain(|id, _| matches!(id, ReferenceId::Tracker(_)));
                self.vr_indices.clear();
            }
            _ => {}
        }
        forgotten
    }

    pub(super) fn before_row(&mut self, record: &Record, estimator: &mut Estimator) -> bool {
        self.before_row_resets(record, estimator).0
    }

    pub(super) fn before_row_resets(
        &mut self,
        record: &Record,
        estimator: &mut Estimator,
    ) -> (bool, Vec<u32>) {
        let row = &record.row;
        let t = row.t().unwrap_or(0);
        let mut reset = false;
        let mut discarded = Vec::new();
        let changed: Vec<_> = match row {
            Row::Vr(vr) => self
                .vr_indices
                .iter()
                .filter(|(index, old)| {
                    vr.dev
                        .iter()
                        .find(|device| device.i == **index)
                        .is_some_and(|device| reference_id(device) != Some(**old))
                })
                .map(|(_, id)| *id)
                .collect(),
            _ => Vec::new(),
        };
        for id in self.observe_row(row) {
            let events = if changed.contains(&id) {
                estimator.forget_reference(id, t)
            } else {
                estimator.disconnect_reference(id, t)
            };
            discarded.extend(events.into_iter().map(|event| event.dev));
        }
        match row {
            Row::Space(space) => {
                let mut normalized = space.clone();
                normalized.t = 0;
                normalized.cause = SpaceCause::Start;
                let changed = self
                    .previous_space
                    .as_ref()
                    .is_some_and(|last| last != &normalized);
                // Segment headers repeat the latest transform and its cause.
                // Only physical snapshots can suppress a repeated reset cause;
                // a same-valued in-stream event still starts a new epoch.
                let repeated_snapshot =
                    record.space_snapshot && self.previous_space.as_ref() == Some(&normalized);
                reset = changed
                    || (!repeated_snapshot
                        && matches!(
                            space.cause,
                            SpaceCause::Calibration | SpaceCause::File | SpaceCause::SpaceChange
                        ));
                estimator.set_calibrated(space.calibration.is_some(), t);
                if reset {
                    estimator.reset_all(
                        if space.cause == SpaceCause::SpaceChange {
                            Reason::SpaceChange
                        } else {
                            Reason::Calibration
                        },
                        t,
                    );
                }
                self.previous_space = Some(normalized);
            }
            Row::SteamVr(event)
                if matches!(
                    event.event,
                    SteamVrEvent::SpaceChanged | SteamVrEvent::Disconnected
                ) =>
            {
                estimator.reset_all(Reason::SpaceChange, t);
                reset = true;
            }
            Row::Host(Host { dev, .. }) | Row::Restart(Restart { dev, .. }) => {
                estimator.host_changed(u32::from(*dev), t);
            }
            _ => {}
        }
        discarded.sort_unstable();
        discarded.dedup();
        (reset, discarded)
    }

    pub fn convert(
        &mut self,
        pose: &crate::motion_record::Pose,
        space: Option<&Space>,
        mask: bool,
    ) -> Option<Converted> {
        let space = space?;
        let dev = pose.dev?;
        let key = Key(pose.slot, dev);
        let previous_state = self.last_states.insert(key, 2).unwrap_or(2);
        let map: AxisMap = space.axis_map.parse().ok()?;
        let body: BodyRotation = space.body_rotation.parse().ok()?;
        let calibration = space.calibration.map_or(Calibration::IDENTITY, |c| {
            Calibration::new(
                c.yaw_rad,
                Vec3::new(c.translation[0], c.translation[1], c.translation[2]),
                c.scale,
            )
        });
        let rotation = q4(pose.q?)?;
        let raw = pose.p.map(v3).filter(|v| finite(*v));
        let status = if mask { 4 } else { base(pose.st) };
        if status == 2 {
            self.raw_positions.insert(key, raw?);
        }
        let held = self.raw_positions.get(&key).copied();
        let raw_position = if status == 2 {
            raw?
        } else {
            held.unwrap_or(Vec3::ZERO)
        };
        let offset = Vec3::new(
            space.origin_offset[0],
            space.origin_offset[1],
            space.origin_offset[2],
        );
        let displacement =
            Quat::yaw(calibration.yaw_rad).rotate(map.apply_position(rotation.rotate(offset)));
        let transform = |position| {
            let mut value = calibration.apply(Pose {
                position: map.apply_position(position),
                rotation: body.apply_rotation(map.apply_rotation(rotation)),
            });
            value.position = quantize(value.position + displacement);
            value.rotation = quantize_q(value.rotation);
            value
        };
        let truth = transform(raw.unwrap_or(raw_position)).position;
        let value = transform(raw_position);
        let raw_velocity = pose.v.map(v3).unwrap_or(Vec3::ZERO);
        let measured = calibration.apply_velocity(map.apply_position(raw_velocity));
        let state = if status == 2 {
            0
        } else if matches!(status, 3 | 4) && held.is_some() {
            1
        } else {
            2
        };
        let mut velocity = Vec3::ZERO;
        if self.send_velocity
            && state == 0
            && previous_state == 0
            && finite(measured)
            && measured.norm() <= MAX_VELOCITY_M_S
        {
            velocity = measured;
            if let Some(angular) = pose.w.map(v3).filter(|w| finite(*w) && w.norm() <= 20.0) {
                velocity = velocity
                    + cross(
                        openut_space::body_angular_velocity(map, calibration, rotation, angular),
                        displacement,
                    );
            }
            velocity = quantize(velocity);
        }
        if !finite(value.position) || !finite(truth) || !finite(velocity) {
            return None;
        }
        self.last_states.insert(key, state);
        let mut converted = Converted {
            sample: TrackerSample {
                dev: key.id(),
                at_us: pose.t,
                status,
                position: value.position,
                rotation: value.rotation,
                velocity,
                state,
            },
            truth,
            hold: value.position,
            raw_velocity,
        };
        let transformed = self.refit.apply(key, &mut converted);
        (!transformed || (finite(converted.sample.position) && finite(converted.truth)))
            .then_some(converted)
    }

    pub(super) fn refs(&self) -> Vec<Reference> {
        self.references.values().copied().collect()
    }

    /// The pose that the replay last gave for a tracker.
    pub(super) fn given(&self, key: Key) -> Option<Reference> {
        self.references
            .get(&ReferenceId::Tracker(key.id()))
            .copied()
    }

    fn fork(&self, together: bool) -> Self {
        self.fork_hiding(|_| together)
    }

    /// A copy for a masked replay, without the trackers that `hides` names.
    pub(super) fn fork_hiding(&self, hides: impl Fn(u32) -> bool) -> Self {
        let mut fork = self.clone();
        // Hidden references disappear at the selected boundary, even when
        // their first masked row follows this target's row at t0.
        for reference in fork.references.values_mut() {
            if matches!(reference.id, ReferenceId::Tracker(dev) if hides(dev)) {
                reference.valid = false;
            }
        }
        fork
    }

    pub(super) fn remember(&mut self, key: Key, sample: TrackerSample, output: &EstimateOutput) {
        self.references.insert(
            ReferenceId::Tracker(key.id()),
            Reference {
                id: ReferenceId::Tracker(key.id()),
                at_us: sample.at_us,
                position: output.position,
                rotation: output.rotation,
                valid: base(sample.status) == 2
                    && output.phase == Phase::Tracking
                    && output.state == 0,
                worn: None,
            },
        );
    }
}

#[derive(Clone, Debug, Default)]
struct ErrorSum {
    count: u64,
    total: f64,
    end: f64,
    maximum: f64,
    drift: BTreeMap<String, f64>,
}
impl ErrorSum {
    fn add(&mut self, distance: f64, elapsed: u64) {
        self.count += 1;
        self.total += distance;
        self.end = distance;
        self.maximum = self.maximum.max(distance);
        for (at, name) in [
            (10 * SECOND, "10"),
            (30 * SECOND, "30"),
            (60 * SECOND, "60"),
            (90 * SECOND, "90"),
        ] {
            if elapsed >= at {
                self.drift.entry(name.to_owned()).or_insert(distance);
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Interval {
    estimate: ErrorSum,
    hold: ErrorSum,
    model: bool,
    reason: Option<String>,
    reference: Option<String>,
    score_bin: Option<u64>,
    clamped: bool,
    switched: bool,
    fixing: bool,
    details: Option<IntervalDetails>,
}

impl Interval {
    fn finish(&mut self, length: u64) {
        if length == 90 * SECOND && self.estimate.count > 0 {
            self.estimate
                .drift
                .insert("90".to_owned(), self.estimate.end);
            self.hold.drift.insert("90".to_owned(), self.hold.end);
        }
    }
    fn add(
        &mut self,
        output: &EstimateOutput,
        value: &Converted,
        elapsed: u64,
        estimator: &Estimator,
    ) {
        self.estimate
            .add((output.position - value.truth).norm(), elapsed);
        self.hold.add((value.hold - value.truth).norm(), elapsed);
        self.model |= output.phase == Phase::Estimating;
        self.clamped |= output.clamped;
        for event in &output.events {
            self.switched |= matches!(
                event.kind,
                EventKind::Switch | EventKind::Hold | EventKind::Resume
            );
            if self.reason.is_none() {
                self.reason = event.reason.map(reason_name).map(str::to_owned);
            }
            if self.reference.is_none()
                && let Some(id) = event.reference
            {
                self.reference = Some(id.name());
                if let Some(pair) = estimator.pair_status(value.sample.dev, id) {
                    self.score_bin = pair.score_m.map(|s| (s / 0.05).floor() as u64);
                    self.fixing = event.offset_mm as f64 / 1000.0
                        > estimator
                            .params()
                            .start_m
                            .max(estimator.params().start_sigma * pair.sigma_m);
                }
            }
        }
    }
}

/// One simulated loss of one tracker, measured with the values of `Interval`.
#[derive(Clone, Debug)]
pub(super) struct Loss {
    key: Key,
    start_us: u64,
    length_us: u64,
    interval: Interval,
    details: IntervalDetails,
}

impl Loss {
    /// `estimator` and `learning` are those of the unmasked replay at the start.
    pub fn new(
        key: Key,
        start_us: u64,
        length_us: u64,
        estimator: &Estimator,
        learning: &Learning,
        prior: bool,
    ) -> Self {
        let mut details = IntervalDetails::new(
            start_us,
            length_us,
            learning.start(key),
            learning.origin_us(),
            estimator.statistics().guarded_references,
        );
        details.prior_enabled(prior);
        Self {
            key,
            start_us,
            length_us,
            interval: Interval::default(),
            details,
        }
    }

    pub fn end_us(&self) -> u64 {
        self.start_us.saturating_add(self.length_us)
    }

    /// A reset stamped exactly at the start still belongs to it, whatever the
    /// order of the rows with that timestamp.
    pub fn refresh(&mut self, learning: &Learning) {
        self.details
            .refresh_learning_start(learning.start(self.key));
    }

    pub fn add(&mut self, output: &EstimateOutput, value: &Converted, estimator: &Estimator) {
        let elapsed = value.sample.at_us.saturating_sub(self.start_us);
        self.interval.add(output, value, elapsed, estimator);
        self.details.add(output, value, estimator);
    }

    pub fn finish(mut self, estimator: &Estimator) -> IntervalSample {
        self.details.finish(estimator);
        self.interval.finish(self.length_us);
        self.details.report(self.key, &self.interval)
    }
}

fn reason_name(reason: Reason) -> &'static str {
    match reason {
        Reason::Calibration => "calibration",
        Reason::SpaceChange => "space_change",
        Reason::Reconnect => "reconnect",
        Reason::State3 => "state3",
        Reason::Outlier => "outlier",
        Reason::RefLost => "ref_lost",
        Reason::NoModel => "no_model",
        Reason::NotReady => "not_ready",
        Reason::Still => "still",
        Reason::Ood => "ood",
        Reason::Far => "far",
        Reason::Residual => "residual",
        Reason::Agreed => "agreed",
        Reason::Timeout => "timeout",
        Reason::Runaway => "runaway",
        Reason::Guarded => "guarded",
        Reason::Return => "return",
        Reason::Continued => "continued",
        Reason::Near => "near",
    }
}

fn model_sigma(estimator: &Estimator, dev: u32, id: ReferenceId) -> Option<f64> {
    if id == ReferenceId::Ridge {
        let mask = estimator.diagnostics(dev)?.ridge_active_mask?;
        estimator
            .ridge_status(dev)?
            .subsets
            .iter()
            .find(|s| s.mask == mask)
            .map(|s| s.sigma_m)
    } else {
        estimator.pair_status(dev, id).map(|pair| pair.sigma_m)
    }
}

#[derive(Clone, Debug, Default)]
struct Artificial {
    length: u64,
    rejected: Rejected,
    intervals: Vec<Interval>,
}

fn errors(intervals: &[&Interval], estimate: bool) -> Errors {
    fn get(i: &Interval, estimate: bool) -> &ErrorSum {
        if estimate { &i.estimate } else { &i.hold }
    }
    let mut drift = BTreeMap::new();
    for at in ["10", "30", "60", "90"] {
        let d = Distribution::from_values(
            intervals
                .iter()
                .filter_map(|i| get(i, estimate).drift.get(at).copied()),
        );
        if d.count > 0 {
            drift.insert(at.to_owned(), d);
        }
    }
    Errors {
        mean_m: Distribution::from_values(intervals.iter().map(|i| {
            let s = get(i, estimate);
            s.total / s.count.max(1) as f64
        })),
        end_m: Distribution::from_values(intervals.iter().map(|i| get(i, estimate).end)),
        max_m: Distribution::from_values(intervals.iter().map(|i| get(i, estimate).maximum)),
        drift_m: drift,
    }
}

impl Artificial {
    fn report(&self) -> Horizon {
        let all: Vec<_> = self
            .intervals
            .iter()
            .filter(|i| i.estimate.count > 0)
            .collect();
        let model: Vec<_> = all.iter().copied().filter(|i| i.model).collect();
        let mut fallback_reasons = BTreeMap::new();
        let mut selected_references = BTreeMap::new();
        let mut bins: BTreeMap<u64, Vec<f64>> = BTreeMap::new();
        for i in &all {
            if !i.model {
                *fallback_reasons
                    .entry(i.reason.clone().unwrap_or_else(|| "not_ready".to_owned()))
                    .or_default() += 1;
            }
            if let Some(reference) = &i.reference {
                *selected_references.entry(reference.clone()).or_default() += 1;
            }
            if let Some(bin) = i.score_bin {
                bins.entry(bin).or_default().push(i.estimate.end);
            }
        }
        Horizon {
            length_s: self.length as f64 / SECOND as f64,
            grid_spacing_s: spacing_us(self.length) as f64 / SECOND as f64,
            accepted: all.len() as u64,
            rejected: self.rejected.clone(),
            estimate: errors(&all, true),
            hold: errors(&all, false),
            model_estimate: errors(&model, true),
            model_hold: errors(&model, false),
            model_intervals: model.len() as u64,
            fallback_reasons,
            selected_references,
            clamped_intervals: model.iter().filter(|i| i.clamped).count() as u64,
            switched_or_held_intervals: model.iter().filter(|i| i.switched).count() as u64,
            offset_fixing_intervals: model.iter().filter(|i| i.fixing).count() as u64,
            score_bins_5cm: bins
                .into_iter()
                .map(|(bin, v)| {
                    (
                        format!(
                            "{}-{}",
                            bin.saturating_mul(5),
                            bin.saturating_add(1).saturating_mul(5)
                        ),
                        ScoreBin {
                            count: v.len() as u64,
                            end_m: Distribution::from_values(v),
                        },
                    )
                })
                .collect(),
            worse_max_by_30cm: all
                .iter()
                .filter(|i| i.estimate.maximum >= i.hold.maximum + 0.3)
                .count() as u64,
            hold_max_below_50cm_estimate_above_1m: all
                .iter()
                .filter(|i| i.hold.maximum <= 0.5 && i.estimate.maximum > 1.0)
                .count() as u64,
        }
    }
}

pub(super) fn new_estimator(
    options: &Options,
    variant: Option<&Variant>,
    prior: Option<&Input>,
) -> Result<Estimator, ReadError> {
    let mut estimator =
        Estimator::new(variant.map_or_else(|| options.params.clone(), |v| v.params.clone()))
            .map_err(|_| ReadError::InvalidInput)?;
    estimator.set_runaway(variant.map_or(options.runaway, |v| v.runaway));
    if let Some(variant) = variant {
        estimator.set_method(variant.method);
        estimator.set_gate(variant.gate);
    }
    match prior {
        Some(Input::Legacy(snapshot)) => estimator.set_prior(snapshot.clone()),
        Some(Input::Archive(archive)) => {
            estimator.set_prior_archive(PriorSnapshot::default(), archive.clone())
        }
        None => Ok(()),
    }
    .map_err(|_| ReadError::InvalidInput)?;
    Ok(estimator)
}

#[cfg(test)]
fn artificial_replay_observed(
    path: &Path,
    length: u64,
    options: &Options,
    variant: Option<&Variant>,
    together: bool,
    prior: Option<&Input>,
    observe: &mut impl FnMut(Key, &TrackerSample, &[Reference], &EstimateOutput),
) -> Result<(BTreeMap<Key, Artificial>, crate::motion_record::ReadStats), ReadError> {
    let selected = select(path, length)?;
    let mut windows: BTreeMap<_, VecDeque<_>> = selected
        .windows
        .into_iter()
        .map(|(key, v)| (key, v.into()))
        .collect();
    let mut result: BTreeMap<Key, Artificial> = selected
        .rejected
        .into_iter()
        .map(|(key, rejected)| {
            (
                key,
                Artificial {
                    length,
                    rejected,
                    ..Artificial::default()
                },
            )
        })
        .collect();
    let mut active: BTreeMap<Key, (GridWindow, Interval, Estimator, Context)> = BTreeMap::new();
    let mut estimator = new_estimator(options, variant, prior)?;
    let mut context = Context::configured(path, options);
    let mut learning = Learning::default();
    let mut reader = super::parallel::open(path)?;
    for record in reader.by_ref() {
        let record = match record {
            Ok(record) => record,
            Err(ReadError::HeaderMismatch) => break,
            Err(error) => return Err(error),
        };
        let t = record.row.t().unwrap_or(0);
        learning.origin(record.row.t());
        let completed: Vec<_> = active
            .iter()
            .filter(|(_, (window, _, _, _))| t >= window.end_us)
            .map(|(key, _)| *key)
            .collect();
        for key in completed {
            if let Some((_, mut interval, fork, _)) = active.remove(&key) {
                if let Some(details) = &mut interval.details {
                    details.finish(&fork);
                }
                interval.finish(length);
                result.entry(key).or_default().intervals.push(interval);
            }
        }
        let pending: Vec<_> = if variant.is_some() && record.row.t().is_some() {
            // Snapshot every target at the grid boundary, before any row at
            // that timestamp can teach another tracker's position or floor.
            windows
                .iter()
                .filter(|(key, queue)| {
                    !active.contains_key(key)
                        && queue.front().is_some_and(|window| t >= window.start_us)
                })
                .map(|(key, _)| *key)
                .collect()
        } else if let Row::Pose(pose) = &record.row {
            // Preserve the original first-target-pose timing for legacy output.
            pose.dev
                .map(|dev| Key(pose.slot, dev))
                .filter(|key| {
                    !active.contains_key(key)
                        && windows
                            .get(key)
                            .and_then(|queue| queue.front())
                            .is_some_and(|window| t >= window.start_us)
                })
                .into_iter()
                .collect()
        } else {
            Vec::new()
        };
        for key in pending {
            if !active.contains_key(&key)
                && let Some(queue) = windows.get_mut(&key)
            {
                while queue.front().is_some_and(|w| t >= w.end_us) {
                    queue.pop_front();
                }
                if queue.front().is_some_and(|w| t >= w.start_us)
                    && let Some(window) = queue.pop_front()
                {
                    active.insert(
                        key,
                        (
                            window.clone(),
                            Interval {
                                details: (variant.is_some() || super::refit::enabled(options))
                                    .then(|| {
                                        let mut details = IntervalDetails::new(
                                            window.start_us,
                                            length,
                                            learning.start(key),
                                            learning.origin_us(),
                                            estimator.statistics().guarded_references,
                                        );
                                        details.prior_enabled(options.prior.is_some());
                                        details
                                    }),
                                ..Interval::default()
                            },
                            estimator.clone(),
                            context.fork(together),
                        ),
                    );
                }
            }
        }
        for (target, (window, interval, fork, source)) in &mut active {
            source.before_row(&record, fork);
            if variant.is_some() {
                Learning::reconnect(&record.row, fork);
            }
            if let Row::Pose(pose) = &record.row
                && let Some(dev) = pose.dev
            {
                let key = Key(pose.slot, dev);
                let masked = key == *target || together;
                if let Some(value) = source.convert(pose, record.space.as_deref(), masked) {
                    let references = source.refs();
                    let output = fork.step(value.sample, &references);
                    observe(*target, &value.sample, &references, &output);
                    if key == *target {
                        interval.add(
                            &output,
                            &value,
                            pose.t.saturating_sub(window.start_us),
                            fork,
                        );
                        if let Some(details) = &mut interval.details {
                            details.add(&output, &value, fork);
                        }
                    }
                    source.remember(key, value.sample, &output);
                }
            }
        }
        let (reset, discarded) = context.before_row_resets(&record, &mut estimator);
        if variant.is_some() {
            learning.before_row(&record.row, reset, &mut estimator);
            if !reset {
                learning.models_discarded(&discarded, t);
            }
        }
        if let Row::Pose(pose) = &record.row
            && let Some(dev) = pose.dev
        {
            let key = Key(pose.slot, dev);
            if let Some(value) = context.convert(pose, record.space.as_deref(), false) {
                let output = estimator.step(value.sample, &context.refs());
                if variant.is_some() {
                    learning.reset_events(key, &value.sample, &output);
                }
                context.remember(key, value.sample, &output);
            }
        }
        if variant.is_some() {
            // All physical resets stamped exactly at t0 belong to the start
            // age, regardless of their order among same-timestamp rows. A
            // later reset inside the interval must not rewrite that age.
            for (key, (window, interval, _, _)) in &mut active {
                if window.start_us == t
                    && let Some(details) = &mut interval.details
                {
                    details.refresh_learning_start(learning.start(*key));
                }
            }
        }
    }
    // A valid selected interval is complete at EOF even when the final line is
    // exactly the endpoint and contains no next pose for this particular device.
    for (key, (_, mut interval, fork, _)) in active {
        if let Some(details) = &mut interval.details {
            details.finish(&fork);
        }
        interval.finish(length);
        result.entry(key).or_default().intervals.push(interval);
    }
    Ok((result, selected.stats))
}

/// One horizon's masked forks. Only scalar selection metadata is shared.
struct ArtificialHorizon {
    length: u64,
    windows: BTreeMap<Key, VecDeque<GridWindow>>,
    result: BTreeMap<Key, Artificial>,
    active: BTreeMap<Key, (GridWindow, Interval, Estimator, Context)>,
}

impl ArtificialHorizon {
    fn new(length: u64, selected: super::select::Selection) -> Self {
        let windows: BTreeMap<_, VecDeque<_>> = selected
            .windows
            .into_iter()
            .map(|(key, v)| (key, v.into()))
            .collect();
        let result: BTreeMap<Key, Artificial> = selected
            .rejected
            .into_iter()
            .map(|(key, rejected)| {
                (
                    key,
                    Artificial {
                        length,
                        rejected,
                        ..Artificial::default()
                    },
                )
            })
            .collect();
        Self {
            length,
            windows,
            result,
            active: BTreeMap::new(),
        }
    }

    fn before_row(
        &mut self,
        record: &Record,
        options: &Options,
        variant: Option<&Variant>,
        together: bool,
        baseline: &ActualState,
        observe: &mut impl FnMut(Key, &TrackerSample, &[Reference], &EstimateOutput),
    ) {
        let Self {
            length,
            windows,
            result,
            active,
        } = self;
        let length = *length;
        let t = record.row.t().unwrap_or(0);
        let estimator = &baseline.estimator;
        let context = &baseline.context;
        let learning = &baseline.learning;
        let completed: Vec<_> = active
            .iter()
            .filter(|(_, (window, _, _, _))| t >= window.end_us)
            .map(|(key, _)| *key)
            .collect();
        for key in completed {
            if let Some((_, mut interval, fork, _)) = active.remove(&key) {
                if let Some(details) = &mut interval.details {
                    details.finish(&fork);
                }
                interval.finish(length);
                result.entry(key).or_default().intervals.push(interval);
            }
        }
        let pending: Vec<_> = if variant.is_some() && record.row.t().is_some() {
            // Snapshot every target at the grid boundary, before any row at
            // that timestamp can teach another tracker's position or floor.
            windows
                .iter()
                .filter(|(key, queue)| {
                    !active.contains_key(key)
                        && queue.front().is_some_and(|window| t >= window.start_us)
                })
                .map(|(key, _)| *key)
                .collect()
        } else if let Row::Pose(pose) = &record.row {
            // Preserve the original first-target-pose timing for legacy output.
            pose.dev
                .map(|dev| Key(pose.slot, dev))
                .filter(|key| {
                    !active.contains_key(key)
                        && windows
                            .get(key)
                            .and_then(|queue| queue.front())
                            .is_some_and(|window| t >= window.start_us)
                })
                .into_iter()
                .collect()
        } else {
            Vec::new()
        };
        for key in pending {
            if !active.contains_key(&key)
                && let Some(queue) = windows.get_mut(&key)
            {
                while queue.front().is_some_and(|w| t >= w.end_us) {
                    queue.pop_front();
                }
                if queue.front().is_some_and(|w| t >= w.start_us)
                    && let Some(window) = queue.pop_front()
                {
                    active.insert(
                        key,
                        (
                            window.clone(),
                            Interval {
                                details: (variant.is_some() || super::refit::enabled(options))
                                    .then(|| {
                                        let mut details = IntervalDetails::new(
                                            window.start_us,
                                            length,
                                            learning.start(key),
                                            learning.origin_us(),
                                            estimator.statistics().guarded_references,
                                        );
                                        details.prior_enabled(options.prior.is_some());
                                        details
                                    }),
                                ..Interval::default()
                            },
                            estimator.clone(),
                            context.fork(together),
                        ),
                    );
                }
            }
        }
        for (target, (window, interval, fork, source)) in active {
            source.before_row(record, fork);
            if variant.is_some() {
                Learning::reconnect(&record.row, fork);
            }
            if let Row::Pose(pose) = &record.row
                && let Some(dev) = pose.dev
            {
                let key = Key(pose.slot, dev);
                let masked = key == *target || together;
                if let Some(value) = source.convert(pose, record.space.as_deref(), masked) {
                    let references = source.refs();
                    let output = fork.step(value.sample, &references);
                    observe(*target, &value.sample, &references, &output);
                    if key == *target {
                        interval.add(
                            &output,
                            &value,
                            pose.t.saturating_sub(window.start_us),
                            fork,
                        );
                        if let Some(details) = &mut interval.details {
                            details.add(&output, &value, fork);
                        }
                    }
                    source.remember(key, value.sample, &output);
                }
            }
        }
    }

    fn after_row(&mut self, record: &Record, variant: Option<&Variant>, learning: &Learning) {
        let t = record.row.t().unwrap_or(0);
        let active = &mut self.active;
        if variant.is_some() {
            // All physical resets stamped exactly at t0 belong to the start
            // age, regardless of their order among same-timestamp rows. A
            // later reset inside the interval must not rewrite that age.
            for (key, (window, interval, _, _)) in active {
                if window.start_us == t
                    && let Some(details) = &mut interval.details
                {
                    details.refresh_learning_start(learning.start(*key));
                }
            }
        }
    }

    fn finish(self) -> BTreeMap<Key, Artificial> {
        let Self {
            length,
            active,
            mut result,
            ..
        } = self;
        // A valid selected interval is complete at EOF even when the final line is
        // exactly the endpoint and contains no next pose for this particular device.
        for (key, (_, mut interval, fork, _)) in active {
            if let Some(details) = &mut interval.details {
                details.finish(&fork);
            }
            interval.finish(length);
            result.entry(key).or_default().intervals.push(interval);
        }
        result
    }
}

/// Drive every masked horizon and the original replay from one decoded row.
fn combined_replay(
    path: &Path,
    options: &Options,
    variant: Option<&Variant>,
    together: bool,
    prior: Option<&Input>,
    selections: &[super::select::Selection],
) -> Result<(Vec<BTreeMap<Key, Artificial>>, ActualReplay), ReadError> {
    let mut horizons: Vec<_> = LENGTHS
        .iter()
        .zip(selections)
        .map(|(&length, selected)| ArtificialHorizon::new(length, selected.clone()))
        .collect();
    let mut baseline = ActualState::new(path, options, variant, prior)?;
    let mut reader = super::parallel::open(path)?;
    for record in reader.by_ref() {
        let record = match record {
            Ok(record) => record,
            Err(ReadError::HeaderMismatch) => break,
            Err(error) => return Err(error),
        };
        baseline.learning.origin(record.row.t());
        for horizon in &mut horizons {
            horizon.before_row(
                &record,
                options,
                variant,
                together,
                &baseline,
                &mut |_, _, _, _| {},
            );
        }
        baseline.row(&record, options, variant, &mut |_| {});
        for horizon in &mut horizons {
            horizon.after_row(&record, variant, &baseline.learning);
        }
    }
    Ok((
        horizons
            .into_iter()
            .map(ArtificialHorizon::finish)
            .collect(),
        baseline.finish(reader.stats().clone()),
    ))
}

#[cfg(test)]
pub(super) fn observe_artificial(
    path: &Path,
    length: u64,
    options: &Options,
    variant: &Variant,
    together: bool,
    observe: &mut impl FnMut(Key, &TrackerSample, &[Reference], &EstimateOutput),
) -> Result<(), ReadError> {
    artificial_replay_observed(
        path,
        length,
        options,
        Some(variant),
        together,
        None,
        observe,
    )
    .map(|_| ())
}

#[derive(Clone, Debug)]
struct ActiveLoss {
    start: u64,
    speed: f64,
    has_state4: bool,
    last_estimate: Vec3,
    last_hold: Vec3,
    clamped: u64,
    fallback: Option<String>,
    runaway: bool,
}

#[derive(Clone, Debug)]
struct CompletedLoss {
    duration: f64,
    estimate: f64,
    hold: f64,
    clamped: u64,
    fallback: Option<String>,
    runaway: bool,
}

#[derive(Clone, Debug, Default)]
struct ActualTracker {
    last_at: Option<u64>,
    last_status: i8,
    last_phase: Option<Phase>,
    speeds: VecDeque<(u64, f64)>,
    active: Option<ActiveLoss>,
    losses: BTreeMap<String, Vec<CompletedLoss>>,
    tracking: Tracking,
    runaway: Runaway,
    learning_guard: LearningGuard,
    /// `None` while every learning rule is off, which leaves the output as is.
    learning_rules: Option<LearningRuleStatistics>,
    pending_detections: VecDeque<(u64, f64)>,
    detection_offsets: Vec<f64>,
    last_valid: Option<(Vec3, Vec3)>,
}

pub(crate) fn duration_group(us: u64) -> &'static str {
    match us {
        0..1_000_000 => "<1s",
        1_000_000..5_000_000 => "1-5s",
        5_000_000..20_000_000 => "5-20s",
        20_000_000..60_000_000 => "20-60s",
        _ => ">=60s",
    }
}
pub(crate) fn speed_group(speed: f64) -> &'static str {
    if speed >= 1.0 {
        ">=1m/s"
    } else if speed >= 0.3 {
        "0.3-1m/s"
    } else {
        "<0.3m/s"
    }
}

impl ActualTracker {
    fn expire_detections(&mut self, at: u64) {
        while self
            .pending_detections
            .front()
            .is_some_and(|(t, _)| at.saturating_sub(*t) > 10 * SECOND)
        {
            self.pending_detections.pop_front();
            self.runaway.unconfirmed_within_10s += 1;
        }
    }
    fn confirm_state4(&mut self) {
        if let Some(loss) = &mut self.active
            && !loss.has_state4
        {
            loss.has_state4 = true;
            if loss.speed > 1.0 {
                self.runaway.fast_losses += 1;
                if let Some((_, offset)) = self.pending_detections.back() {
                    self.runaway.fast_losses_detected += 1;
                    self.detection_offsets.push(*offset);
                }
            }
            self.pending_detections.clear();
        }
    }
    fn unusable(&mut self, at: u64, status: i8) {
        let status = base(status);
        let continuous = self
            .last_at
            .is_some_and(|last| at.saturating_sub(last) < SECOND);
        if !continuous {
            self.active = None;
            self.speeds.clear();
            self.pending_detections.clear();
        }
        self.expire_detections(at);
        while self
            .speeds
            .front()
            .is_some_and(|(t, _)| at.saturating_sub(*t) > SECOND)
        {
            self.speeds.pop_front();
        }
        if status != 2
            && self.active.is_none()
            && continuous
            && self.last_status == 2
            && let Some((estimate, hold)) = self.last_valid
        {
            let velocity = self.speeds.iter().map(|(_, v)| *v).fold(0.0, f64::max);
            self.active = Some(ActiveLoss {
                start: at,
                speed: velocity,
                has_state4: false,
                last_estimate: estimate,
                last_hold: hold,
                clamped: 0,
                fallback: None,
                runaway: false,
            });
        }
        if status == 2 {
            // A recovery without a known transform/position cannot supply truth.
            self.active = None;
        } else if status == 4 {
            self.confirm_state4();
        }
        self.last_at = Some(at);
        self.last_status = status;
        self.last_phase = None;
    }
    fn add(&mut self, value: &Converted, output: &EstimateOutput, estimator: &Estimator) {
        let t = value.sample.at_us;
        let status = base(value.sample.status);
        let continuous = self
            .last_at
            .is_some_and(|last| t.saturating_sub(last) < SECOND);
        while self
            .speeds
            .front()
            .is_some_and(|(at, _)| t.saturating_sub(*at) > SECOND)
        {
            self.speeds.pop_front();
        }
        if !continuous {
            self.active = None;
            self.speeds.clear();
            self.pending_detections.clear();
        }
        self.expire_detections(t);
        if status != 2 && self.active.is_none() && continuous && self.last_status == 2 {
            let fast = self.speeds.iter().map(|(_, v)| *v).fold(0.0, f64::max);
            self.active = Some(ActiveLoss {
                start: t,
                speed: fast,
                has_state4: false,
                last_estimate: output.position,
                last_hold: value.hold,
                clamped: 0,
                fallback: None,
                runaway: false,
            });
        }
        if status == 2 {
            if let Some(loss) = self.active.take()
                && loss.has_state4
                && continuous
            {
                let duration = t.saturating_sub(loss.start);
                let group = format!("{}/{}", speed_group(loss.speed), duration_group(duration));
                self.losses.entry(group).or_default().push(CompletedLoss {
                    duration: duration as f64 / SECOND as f64,
                    estimate: (loss.last_estimate - value.truth).norm(),
                    hold: (loss.last_hold - value.truth).norm(),
                    clamped: loss.clamped,
                    fallback: loss.fallback,
                    runaway: loss.runaway,
                });
            }
            self.tracking.poses += 1;
            if continuous && self.last_status == 2 {
                let dt = t.saturating_sub(self.last_at.unwrap_or(t)) as f64 / SECOND as f64;
                self.tracking.seconds += dt;
                if self.last_phase == Some(Phase::Blending) {
                    self.tracking.blending_seconds += dt;
                }
            }
            if (output.position - value.hold).norm() >= 0.001 {
                match output.phase {
                    Phase::Blending => self.tracking.differences_blending += 1,
                    Phase::Runaway => self.tracking.differences_runaway += 1,
                    // Without a usable model the stop holds near the body
                    // instead of estimating, which reads as a loss's hold.
                    Phase::Holding if estimator.runaway_active(value.sample.dev) => {
                        self.tracking.differences_runaway += 1;
                    }
                    _ => self.tracking.differences_other += 1,
                }
            }
            self.speeds.push_back((t, value.raw_velocity.norm()));
        } else {
            if status == 4 {
                self.confirm_state4();
            }
            if let Some(loss) = &mut self.active {
                loss.last_estimate = output.position;
                loss.last_hold = value.hold;
                loss.clamped += u64::from(output.clamped);
                for event in &output.events {
                    if let Some(reason) = event.reason {
                        loss.fallback
                            .get_or_insert_with(|| reason_name(reason).to_owned());
                    }
                    if event.kind == EventKind::Start {
                        let threshold = event
                            .reference
                            .and_then(|id| model_sigma(estimator, value.sample.dev, id))
                            .map_or(estimator.params().start_m, |sigma_m| {
                                estimator
                                    .params()
                                    .start_m
                                    .max(estimator.params().start_sigma * sigma_m)
                            });
                        loss.runaway |= event.offset_mm as f64 / 1000.0 > threshold;
                    }
                }
            }
        }
        for event in &output.events {
            // A stop which goes on after a loss is not another detection.
            if event.kind == EventKind::Runaway && event.reason != Some(Reason::Continued) {
                self.runaway.detections += 1;
                self.pending_detections
                    .push_back((t, event.offset_mm as f64 / 1000.0));
            }
        }
        self.last_at = Some(t);
        self.last_status = status;
        self.last_phase = Some(output.phase);
        self.last_valid = Some((output.position, value.hold));
    }

    fn complete(&mut self) {
        // Only observed ten-second follow-up can support a false-detection rate.
        self.tracking.blending_fraction = if self.tracking.seconds > 0.0 {
            self.tracking.blending_seconds / self.tracking.seconds
        } else {
            0.0
        };
        self.runaway.unconfirmed_per_tracking_hour = (self.tracking.seconds > 0.0)
            .then(|| self.runaway.unconfirmed_within_10s as f64 * 3600.0 / self.tracking.seconds);
        self.runaway.detected_offset_m =
            Distribution::from_values(self.detection_offsets.iter().copied());
    }
    fn report(&self) -> Tracker {
        let real_losses = self
            .losses
            .iter()
            .map(|(group, losses)| {
                let mut fallback = BTreeMap::new();
                for loss in losses {
                    if let Some(reason) = &loss.fallback {
                        *fallback.entry(reason.clone()).or_default() += 1;
                    }
                }
                (
                    group.clone(),
                    RealLoss {
                        count: losses.len() as u64,
                        duration_s: Distribution::from_values(losses.iter().map(|l| l.duration)),
                        recovery_estimate_m: Distribution::from_values(
                            losses.iter().map(|l| l.estimate),
                        ),
                        recovery_hold_m: Distribution::from_values(losses.iter().map(|l| l.hold)),
                        estimate_above_30cm: losses.iter().filter(|l| l.estimate > 0.3).count()
                            as u64,
                        estimate_above_1m: losses.iter().filter(|l| l.estimate > 1.0).count()
                            as u64,
                        hold_above_30cm: losses.iter().filter(|l| l.hold > 0.3).count() as u64,
                        hold_above_1m: losses.iter().filter(|l| l.hold > 1.0).count() as u64,
                        fallback_reasons: fallback,
                        clamped_poses: losses.iter().map(|l| l.clamped).sum(),
                        runaway_start_offset: losses.iter().filter(|l| l.runaway).count() as u64,
                    },
                )
            })
            .collect();
        Tracker {
            real_losses,
            tracking: self.tracking.clone(),
            runaway: self.runaway.clone(),
            learning_guard: self.learning_guard,
            learning_rules: self.learning_rules.map(Into::into),
            ..Tracker::default()
        }
    }
}

struct ActualReplay {
    trackers: BTreeMap<Key, ActualTracker>,
    readiness: Vec<ReadySample>,
    parts: Option<NightParts>,
    stats: ReadStats,
    fit: Option<super::refit::audit::Captured>,
}

/// One row of the unmasked replay, once the row has been applied.
pub(super) struct Observed<'a> {
    pub record: &'a Record,
    /// The row changed the space, so poses before it are in another one.
    pub reset: bool,
    pub context: &'a Context,
    pub estimator: &'a Estimator,
    /// `None` for a row that is no pose, and for a pose that has no position in
    /// the SteamVR space.
    pub pose: Option<(&'a Converted, &'a EstimateOutput)>,
}

/// The same unmasked pass, retaining evaluation-only fit diagnostics.
pub(super) fn observe_actual_with_fit(
    path: &Path,
    options: &Options,
    variant: &Variant,
    prior: Option<&Input>,
    observe: &mut impl FnMut(Observed<'_>),
) -> Result<(ReadStats, Option<super::refit::audit::Captured>), ReadError> {
    actual_replay_observed(path, options, Some(variant), prior, observe)
        .map(|replay| (replay.stats, replay.fit))
}

#[cfg(test)]
fn actual_replay(
    path: &Path,
    options: &Options,
    variant: Option<&Variant>,
    prior: Option<&Input>,
) -> Result<ActualReplay, ReadError> {
    actual_replay_observed(path, options, variant, prior, &mut |_| {})
}

struct ActualState {
    context: Context,
    estimator: Estimator,
    learning: Learning,
    parts: Option<Collector>,
    trackers: BTreeMap<Key, ActualTracker>,
    fit: Option<super::refit::audit::Collector>,
}

impl ActualState {
    fn new(
        path: &Path,
        options: &Options,
        variant: Option<&Variant>,
        prior: Option<&Input>,
    ) -> Result<Self, ReadError> {
        let context = Context::configured(path, options);
        let estimator = new_estimator(options, variant, prior)?;
        let learning = Learning::default();
        let parts = options.prior.map(|_| {
            Collector::new(
                variant.is_some_and(|v| v.method == openut_space::estimate::Method::Ridge),
            )
        });
        Ok(Self {
            context,
            estimator,
            learning,
            parts,
            trackers: BTreeMap::new(),
            fit: super::refit::audit::Collector::new(path, options, variant),
        })
    }

    fn row(
        &mut self,
        record: &Record,
        options: &Options,
        variant: Option<&Variant>,
        observe: &mut impl FnMut(Observed<'_>),
    ) {
        let Self {
            context,
            estimator,
            learning,
            parts,
            trackers,
            fit,
        } = self;
        learning.origin(record.row.t());
        if let Some(fit) = fit {
            fit.origin(record.row.t());
        }
        if let Some(parts) = parts {
            parts.origin(record.row.t());
        }
        let (reset, discarded) = context.before_row_resets(record, estimator);
        if variant.is_some() {
            learning.before_row(&record.row, reset, estimator);
            if !reset {
                learning.models_discarded(&discarded, record.row.t().unwrap_or(0));
            }
        }
        if let Some(parts) = parts {
            parts.observe(estimator);
        }
        let Row::Pose(pose) = &record.row else {
            if let Some(fit) = fit {
                fit.observe(estimator, record.row.t().unwrap_or(0));
            }
            observe(Observed {
                record,
                reset,
                context,
                estimator,
                pose: None,
            });
            return;
        };
        let Some(dev) = pose.dev else { return };
        let key = Key(pose.slot, dev);
        if let Some(fit) = fit {
            fit.tracker(key);
        }
        if let Some(parts) = parts {
            parts.tracker(u32::from(dev), key.name());
        }
        let Some(value) = context.convert(pose, record.space.as_deref(), false) else {
            trackers.entry(key).or_default().unusable(pose.t, pose.st);
            observe(Observed {
                record,
                reset,
                context,
                estimator,
                pose: None,
            });
            return;
        };
        let before = estimator.learning_guard_statistics(value.sample.dev);
        let rules_before = estimator.learning_rule_statistics(value.sample.dev);
        let teach = variant.is_none_or(|v| options.long_settings.teaches(v, context.hmd(pose.t)));
        let output = estimator.step_if(value.sample, &context.refs(), teach);
        if let Some(fit) = fit {
            fit.observe(estimator, pose.t);
        }
        if let Some(parts) = parts {
            parts.observe(estimator);
        }
        let guarded = LearningGuard::between(
            before,
            estimator.learning_guard_statistics(value.sample.dev),
        );
        if variant.is_some() {
            learning.after_pose(key, &value.sample, &output, estimator, &context.refs());
        }
        trackers
            .entry(key)
            .or_default()
            .add(&value, &output, estimator);
        trackers
            .entry(key)
            .or_default()
            .learning_guard
            .add(&guarded);
        if estimator.params().uses_learning_rules() {
            let rules = estimator
                .learning_rule_statistics(value.sample.dev)
                .since(rules_before);
            add_rules(
                &mut trackers.entry(key).or_default().learning_rules,
                Some(rules),
            );
        }
        context.remember(key, value.sample, &output);
        observe(Observed {
            record,
            reset,
            context,
            estimator,
            pose: Some((&value, &output)),
        });
    }

    fn finish(self, stats: ReadStats) -> ActualReplay {
        let Self {
            estimator,
            learning,
            parts,
            mut trackers,
            fit,
            ..
        } = self;
        for tracker in trackers.values_mut() {
            tracker.complete();
        }
        let fit = fit.map(|fit| fit.finish(&estimator));
        ActualReplay {
            fit,
            trackers,
            readiness: learning.finish(),
            parts: parts.map(|parts| parts.finish(&estimator)),
            stats,
        }
    }
}

fn actual_replay_observed(
    path: &Path,
    options: &Options,
    variant: Option<&Variant>,
    prior: Option<&Input>,
    observe: &mut impl FnMut(Observed<'_>),
) -> Result<ActualReplay, ReadError> {
    let (state, stats) = read_actual_state(path, options, variant, prior, observe)?;
    Ok(state.finish(stats))
}

fn read_actual_state(
    path: &Path,
    options: &Options,
    variant: Option<&Variant>,
    prior: Option<&Input>,
    observe: &mut impl FnMut(Observed<'_>),
) -> Result<(ActualState, ReadStats), ReadError> {
    let state = ActualState::new(path, options, variant, prior)?;
    visit_actual_rows(path, state, |state, record| {
        state.row(record, options, variant, observe);
    })
}

fn visit_actual_rows(
    path: &Path,
    mut state: ActualState,
    mut visit: impl FnMut(&mut ActualState, &Record),
) -> Result<(ActualState, ReadStats), ReadError> {
    let mut reader = super::parallel::open(path)?;
    for record in reader.by_ref() {
        let record = match record {
            Ok(record) => record,
            Err(ReadError::HeaderMismatch) => break,
            Err(error) => return Err(error),
        };
        visit(&mut state, &record);
    }
    Ok((state, reader.stats().clone()))
}

type ResumeRows = Vec<(String, ResumeReport)>;

pub(super) fn observe_returns(
    path: &Path,
    options: &Options,
    variant: &Variant,
    prior: Option<&Input>,
) -> Result<(ResumeRows, ReadStats), ReadError> {
    let mut state = ActualState::new(path, options, Some(variant), prior)?;
    state.estimator.enable_resume_reports();
    let mut episodes = BTreeMap::new();
    let mut devices = BTreeMap::new();
    let mut rows = Vec::new();
    let mut last = 0;
    let mut drain = |estimator: &mut Estimator, pose: Option<Key>| {
        if let Some(key) = pose {
            devices.insert(key.id(), key);
        }
        for start in estimator.take_wrong_resumes() {
            if let Some(&key) = devices.get(&start.dev) {
                episodes.entry((start.dev, start.at_us)).or_insert(key);
            }
        }
        for report in estimator.take_resume_reports() {
            let key = episodes.remove(&(report.entry.dev, report.entry.at_us));
            rows.push((key.map_or_else(|| "-".to_owned(), Key::name), report));
        }
    };
    let (mut state, stats) = visit_actual_rows(path, state, |state, record| {
        last = last.max(record.row.t().unwrap_or(0));
        state.row(record, options, Some(variant), &mut |_| {});
        let key = match &record.row {
            Row::Pose(pose) => pose.dev.map(|dev| Key(pose.slot, dev)),
            _ => None,
        };
        drain(&mut state.estimator, key);
    })?;
    state.estimator.finish_resume_reports(last);
    drain(&mut state.estimator, None);
    rows.sort_by(|(ka, a), (kb, b)| a.entry.at_us.cmp(&b.entry.at_us).then_with(|| ka.cmp(kb)));
    Ok((rows, stats))
}

/// The table of recorded losses, without the simulated ones.
#[cfg(test)]
pub(super) fn recorded_losses(
    path: &Path,
    options: &Options,
    variant: &Variant,
) -> Result<BTreeMap<String, BTreeMap<String, RealLoss>>, ReadError> {
    Ok(actual_replay(path, options, Some(variant), None)?
        .trackers
        .into_iter()
        .map(|(key, tracker)| (key.name(), tracker.report().real_losses))
        .collect())
}

pub(super) fn record_prior(
    path: &Path,
    options: &Options,
    variant: &Variant,
) -> Result<PriorSnapshot, ReadError> {
    record_prior_pass(path, options, variant).map(|estimator| estimator.prior_snapshot())
}

pub(super) fn record_binned_prior(
    path: &Path,
    options: &Options,
    variant: &Variant,
) -> Result<Vec<BinnedPrior>, ReadError> {
    record_prior_pass(path, options, variant).map(|estimator| estimator.binned_prior_snapshot())
}

fn record_prior_pass(
    path: &Path,
    options: &Options,
    variant: &Variant,
) -> Result<Estimator, ReadError> {
    let mut variant = variant.clone();
    variant.params.prior = 0.0;
    let mut options = options.clone();
    options.prior = None;
    read_actual_state(path, &options, Some(&variant), None, &mut |_| {})
        .map(|(state, _)| state.estimator)
}

fn add_rules(target: &mut Option<LearningRuleStatistics>, source: Option<LearningRuleStatistics>) {
    if let Some(source) = source {
        *target = Some(target.unwrap_or_default().plus(source));
    }
}

fn merge_actual(target: &mut ActualTracker, source: ActualTracker) {
    target.learning_guard.add(&source.learning_guard);
    add_rules(&mut target.learning_rules, source.learning_rules);
    for (group, losses) in source.losses {
        target.losses.entry(group).or_default().extend(losses);
    }
    target.tracking.poses += source.tracking.poses;
    target.tracking.seconds += source.tracking.seconds;
    target.tracking.differences_blending += source.tracking.differences_blending;
    target.tracking.differences_runaway += source.tracking.differences_runaway;
    target.tracking.differences_other += source.tracking.differences_other;
    target.tracking.blending_seconds += source.tracking.blending_seconds;
    target.runaway.detections += source.runaway.detections;
    target.runaway.unconfirmed_within_10s += source.runaway.unconfirmed_within_10s;
    target.runaway.fast_losses += source.runaway.fast_losses;
    target.runaway.fast_losses_detected += source.runaway.fast_losses_detected;
    target.detection_offsets.extend(source.detection_offsets);
}

pub(super) fn evaluate(options: &Options) -> Result<Report, ReadError> {
    evaluate_plain(options)
}

struct ConfiguredReplay {
    report: Report,
    intervals: Vec<IntervalSample>,
    readiness: Vec<ReadySample>,
    parts: Option<NightParts>,
}

fn evaluate_configured(
    options: &Options,
    variant: Option<&Variant>,
    together: bool,
    prior: Option<&Input>,
    selections: &[Vec<super::select::Selection>],
) -> Result<ConfiguredReplay, ReadError> {
    let mut report = Report {
        recordings: options.paths.len() as u64,
        overrides: options.overrides.clone(),
        selection_recordings_required: 3,
        validation_recordings_required: 2,
        ..Report::default()
    };
    let mut artificial_all: BTreeMap<(Key, u64), Artificial> = BTreeMap::new();
    let mut actual_all: BTreeMap<Key, ActualTracker> = BTreeMap::new();
    let mut intervals = Vec::new();
    let mut readiness = Vec::new();
    let mut parts = None;
    let indices: Vec<_> = (0..options.paths.len()).collect();
    let passes = super::parallel::map_ordered(&indices, options.jobs, |&index| {
        combined_replay(
            &options.paths[index],
            &super::refit::for_night(options, index),
            variant,
            together,
            prior,
            &selections[index],
        )
    })?;
    for (night_index, (horizons, mut actual)) in passes.into_iter().enumerate() {
        if let Some(fit) = actual.fit.take() {
            let samples: Vec<_> = horizons
                .iter()
                .flat_map(|h| h.iter())
                .flat_map(|(key, tracker)| {
                    tracker.intervals.iter().filter_map(|i| {
                        i.details
                            .as_ref()
                            .map(|d| super::refit::metrics::ScopedInterval {
                                set: if together { "all" } else { "one" },
                                sample: d.report(*key, i),
                            })
                    })
                })
                .collect();
            let skipped = selections[night_index]
                .iter()
                .map(|s| s.refit_skipped)
                .sum();
            super::refit::metrics::append(
                &mut report.fit,
                super::refit::metrics::attach(fit, &samples, skipped),
            );
        }
        let selected = &selections[night_index];
        if let Some(first) = selected.first() {
            let stats = &first.stats;
            let count = &mut report.skipped;
            count.malformed_lines += stats.malformed_lines;
            count.unknown_types += stats.unknown_types;
            count.unknown_fields += stats.unknown_fields;
            count.order_late += stats.order_late;
            count.unjoined_segments += stats.unjoined_segments;
            count.unknown_transform_poses += stats.unknown_transform_poses;
        }
        for (length, trackers) in LENGTHS.into_iter().zip(horizons) {
            for (key, tracker) in trackers {
                let target = artificial_all
                    .entry((key, length))
                    .or_insert_with(|| Artificial {
                        length,
                        ..Artificial::default()
                    });
                target.rejected.add(&tracker.rejected);
                target.intervals.extend(tracker.intervals);
            }
        }
        readiness.extend(actual.readiness);
        parts = actual.parts;
        for (key, tracker) in actual.trackers {
            merge_actual(actual_all.entry(key).or_default(), tracker);
        }
    }
    let mut combined_actual = ActualTracker::default();
    for (key, mut tracker) in actual_all {
        tracker.complete();
        report.trackers.insert(key.name(), tracker.report());
        merge_actual(&mut combined_actual, tracker);
    }
    combined_actual.complete();
    report.combined = combined_actual.report();
    let mut combined: BTreeMap<u64, Artificial> = BTreeMap::new();
    for ((key, length), value) in artificial_all {
        for interval in &value.intervals {
            if let Some(details) = &interval.details
                && interval.estimate.count > 0
            {
                intervals.push(details.report(key, interval));
            }
        }
        let name = format!("{:.1}", length as f64 / SECOND as f64);
        report
            .trackers
            .entry(key.name())
            .or_default()
            .artificial
            .insert(name, value.report());
        let target = combined.entry(length).or_insert_with(|| Artificial {
            length,
            ..Artificial::default()
        });
        target.rejected.add(&value.rejected);
        target.intervals.extend(value.intervals);
    }
    for (length, value) in combined {
        report.combined.artificial.insert(
            format!("{:.1}", length as f64 / SECOND as f64),
            value.report(),
        );
    }
    intervals.sort_by(|a, b| {
        (&a.tracker, a.length_us, a.start_us).cmp(&(&b.tracker, b.length_us, b.start_us))
    });
    Ok(ConfiguredReplay {
        report,
        intervals,
        readiness,
        parts,
    })
}

pub(super) fn selections(
    options: &Options,
) -> Result<Vec<Vec<super::select::Selection>>, ReadError> {
    let indices: Vec<_> = (0..options.paths.len()).collect();
    super::parallel::map_ordered(&indices, options.jobs, |&night| {
        let one = super::refit::for_night(options, night);
        let events = super::refit::events_for_path(&one, &options.paths[night]);
        if events.is_empty() {
            super::select::select_many(&options.paths[night], &LENGTHS)
        } else {
            super::select::select_many_with_refits(&options.paths[night], &LENGTHS, &events)
        }
    })
}

pub(super) fn evaluate_night(
    options: &Options,
    variant: Option<&Variant>,
    together: bool,
    prior: Option<&Input>,
    night: usize,
    selections: &[super::select::Selection],
) -> Result<NightReplay, ReadError> {
    let mut one = super::refit::for_night(options, night);
    one.paths = vec![options.paths[night].clone()];
    if let Some(variant) = variant {
        one.overrides = variant.overrides.clone();
    }
    let replay = evaluate_configured(&one, variant, together, prior, &[selections.to_vec()])?;
    Ok(NightReplay {
        night: night + 1,
        report: replay.report,
        intervals: replay.intervals,
        readiness: replay.readiness,
        parts: replay.parts,
    })
}

#[cfg(test)]
pub(super) fn evaluate_variant(
    options: &Options,
    variant: &Variant,
    together: bool,
    priors: Option<&[Input]>,
) -> Result<VariantReplay, ReadError> {
    let selected = selections(options)?;
    let indices: Vec<_> = (0..options.paths.len()).collect();
    let nights = super::parallel::map_ordered(&indices, options.jobs, |&night| {
        evaluate_night(
            options,
            Some(variant),
            together,
            priors.and_then(|inputs| inputs.get(night)),
            night,
            &selected[night],
        )
    })?;
    Ok(VariantReplay { nights })
}

fn evaluate_plain(options: &Options) -> Result<Report, ReadError> {
    let selections = selections(options)?;
    evaluate_configured(options, None, false, None, &selections).map(|value| value.report)
}

#[cfg(test)]
#[path = "replay_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "pass_tests.rs"]
mod pass_tests;

#[cfg(test)]
#[path = "legacy_plain.rs"]
mod legacy_plain;

#[cfg(test)]
#[path = "pass_compat_tests.rs"]
mod pass_compat_tests;
