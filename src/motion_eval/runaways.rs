//! Future-aware labels from the recording, separate from detector variants.

pub(super) mod report;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

use openut_space::Vec3;
use openut_space::estimate::{
    EstimateOutput, Estimator, EventKind, Params, Phase, PriorSnapshot, Reason,
};

use crate::motion_record::{ReadError, Row};

use super::comparison::VariantSettings;
use super::replay::{Context, Converted, Key, exceeds, new_estimator};
use super::report::Distribution;
use super::select::base;
use super::{Options, Variant, prior};
#[cfg(test)]
use crate::motion_record::Reader;
use report::{AwayTime, Entry, Label, LabelMetrics, RunawayReport, Summary};

const SECOND: u64 = 1_000_000;
const MERGE: u64 = 10 * SECOND;
const LOOKBACK: u64 = 60 * SECOND;
const TAIL: u64 = 2 * SECOND;
/// Distances from the HMD whose excess is timed. A loss which ends beyond the
/// second one returned far from the body.
const AWAY_M: [f64; 2] = [2.0, 2.5];

fn seconds(us: u64) -> f64 {
    us as f64 / SECOND as f64
}

/// How long, and how far, the positions of one tracker were away from the HMD.
/// A position stands until the next pose of that tracker, unless that is a
/// second or more later.
#[derive(Default)]
struct Away {
    over_s: [f64; 2],
    tracked_s: [f64; 2],
    max_m: Option<f64>,
    last: Option<(u64, bool, Option<f64>)>,
}

impl Away {
    /// `distance` is `None` for a pose which is not counted.
    fn observe(&mut self, t: u64, tracked: bool, distance: Option<f64>) {
        if let Some((at, tracked, Some(distance))) = self.last.replace((t, tracked, distance))
            && t.saturating_sub(at) < SECOND
        {
            let elapsed = seconds(t.saturating_sub(at));
            for (index, limit) in AWAY_M.into_iter().enumerate() {
                if exceeds(distance, limit) {
                    self.over_s[index] += elapsed;
                    if tracked {
                        self.tracked_s[index] += elapsed;
                    }
                }
            }
        }
        if let Some(distance) = distance {
            maximum(&mut self.max_m, distance);
        }
    }

    fn row(&self, night: usize, key: Key, variant: Option<&str>) -> AwayTime {
        AwayTime {
            night,
            tracker: key.name(),
            variant: variant.map(str::to_owned),
            over_2m_s: self.over_s[0],
            over_2_5m_s: self.over_s[1],
            tracked_over_2m_s: self.tracked_s[0],
            tracked_over_2_5m_s: self.tracked_s[1],
            max_hmd_cm: self.max_m.map(|meters| meters * 100.0),
        }
    }
}

#[derive(Clone, Debug)]
struct Far {
    first: u64,
    last: u64,
    row: usize,
}

#[derive(Clone, Debug)]
struct Loss {
    start: u64,
    end: u64,
    row: usize,
    /// Ordinal of the first pose tracked again, if that pose is far away.
    away_return: Option<usize>,
    speed: f64,
    jump: f64,
    preceding_far: Option<u64>,
}

struct ActiveLoss {
    start: u64,
    row: usize,
    speed: f64,
    hold: Vec3,
    state4: bool,
    preceding_far: Option<u64>,
}

#[derive(Default)]
struct RawTracker {
    far: Vec<Far>,
    losses: Vec<Loss>,
    last_at: Option<u64>,
    last_status: i8,
    last_far: bool,
    last_hold: Option<Vec3>,
    speeds: VecDeque<(u64, f64)>,
    active: Option<ActiveLoss>,
    tracking_s: f64,
    away: Away,
}

impl RawTracker {
    /// `distance` is that of a tracked pose from the HMD, when both are known.
    fn observe(
        &mut self,
        row: usize,
        t: u64,
        status: i8,
        value: Option<&Converted>,
        distance: Option<f64>,
        label_far_m: f64,
    ) {
        let status = base(status);
        let far = distance.is_some_and(|distance| exceeds(distance, label_far_m));
        self.away.observe(t, status == 2, distance);
        let continuous = self
            .last_at
            .is_some_and(|last| t.saturating_sub(last) < SECOND);
        if !continuous {
            self.active = None;
            self.speeds.clear();
        }
        while self
            .speeds
            .front()
            .is_some_and(|(at, _)| t.saturating_sub(*at) > SECOND)
        {
            self.speeds.pop_front();
        }
        if status != 2
            && self.active.is_none()
            && continuous
            && self.last_status == 2
            && let Some(hold) = self.last_hold
        {
            self.active = Some(ActiveLoss {
                start: t,
                row,
                speed: self
                    .speeds
                    .iter()
                    .map(|(_, speed)| *speed)
                    .fold(0.0, f64::max),
                hold,
                state4: false,
                preceding_far: self.last_far.then_some(self.last_at.unwrap_or(t)),
            });
        }
        if status == 4
            && let Some(loss) = &mut self.active
        {
            loss.state4 = true;
        }
        if status == 2 {
            if let Some(loss) = self.active.take()
                && let Some(value) = value
                && loss.state4
                && continuous
            {
                self.losses.push(Loss {
                    start: loss.start,
                    end: t,
                    row: loss.row,
                    away_return: distance
                        .is_some_and(|distance| exceeds(distance, AWAY_M[1]))
                        .then_some(row),
                    speed: loss.speed,
                    jump: (loss.hold - value.truth).norm(),
                    preceding_far: loss.preceding_far,
                });
            }
            if let Some(value) = value {
                if continuous && self.last_status == 2 {
                    self.tracking_s += seconds(t.saturating_sub(self.last_at.unwrap_or(t)));
                }
                self.speeds.push_back((t, value.raw_velocity.norm()));
            }
            if far {
                if let Some(last) = self.far.last_mut()
                    && t.saturating_sub(last.last) <= MERGE
                {
                    last.last = t;
                } else {
                    self.far.push(Far {
                        first: t,
                        last: t,
                        row,
                    });
                }
            }
            self.last_far = far;
        } else if let (Some(loss), Some(value)) = (&mut self.active, value) {
            loss.hold = value.hold;
        }
        if let Some(value) = value {
            self.last_hold = Some(value.hold);
        }
        self.last_at = Some(t);
        self.last_status = status;
    }
}

#[derive(Clone, Debug)]
struct RawLabel {
    key: Key,
    id: usize,
    kind: &'static str,
    reference: u64,
    end: u64,
    /// Ordinal in the recording of the pose that sets `reference`.
    row: usize,
}

struct RawNight {
    origin: u64,
    last: u64,
    labels: Vec<RawLabel>,
    tracking_s: f64,
    away: Vec<(Key, Away)>,
    /// Ordinals of the poses which ended a real loss far away from the HMD.
    away_returns: BTreeSet<usize>,
    skipped: super::report::ReadCounts,
}

fn raw_night(path: &Path, label_far_m: f64) -> Result<RawNight, ReadError> {
    raw_night_with_refits(path, label_far_m, &[])
}

fn raw_night_with_refits(
    path: &Path,
    label_far_m: f64,
    events: &[super::refit::Resolved],
) -> Result<RawNight, ReadError> {
    let mut context = Context::with_refits(events);
    // Labels never use a variant's parameters, priors, outputs, or detections.
    let mut fixed = Estimator::new(Params::default()).map_err(|_| ReadError::InvalidInput)?;
    let mut reader = super::parallel::open(path)?;
    let mut origin = None;
    let mut last = 0;
    let mut trackers: BTreeMap<Key, RawTracker> = BTreeMap::new();
    let mut unknown = 0;
    for (row, record) in reader.by_ref().enumerate() {
        let record = match record {
            Ok(record) => record,
            Err(ReadError::HeaderMismatch) => break,
            Err(error) => return Err(error),
        };
        if let Some(t) = record.row.t() {
            origin.get_or_insert(t);
            last = last.max(t);
        }
        let (reset, _) = context.before_row_resets(&record, &mut fixed);
        if reset {
            for tracker in trackers.values_mut() {
                tracker.active = None;
                tracker.speeds.clear();
                tracker.last_hold = None;
            }
        }
        let Row::Pose(pose) = &record.row else {
            continue;
        };
        let Some(dev) = pose.dev else { continue };
        let key = Key(pose.slot, dev);
        let calibrated = record
            .space
            .as_ref()
            .is_some_and(|space| space.calibration.is_some());
        let value = context.convert(pose, record.space.as_deref(), false);
        if value.is_none() || !calibrated {
            unknown += 1;
        }
        let usable = calibrated.then_some(value.as_ref()).flatten();
        let distance = usable
            .zip(context.hmd(pose.t))
            .filter(|_| base(pose.st) == 2)
            .map(|(value, hmd)| (value.truth - hmd.position).norm());
        trackers.entry(key).or_default().observe(
            row,
            pose.t,
            pose.st,
            usable,
            distance,
            label_far_m,
        );
    }
    let mut labels = Vec::new();
    let tracking_s = trackers.values().map(|tracker| tracker.tracking_s).sum();
    let mut away = Vec::new();
    let mut away_returns = BTreeSet::new();
    for (key, tracker) in trackers {
        away_returns.extend(tracker.losses.iter().filter_map(|loss| loss.away_return));
        let mut extended = Vec::new();
        for far in &tracker.far {
            let end = tracker
                .losses
                .iter()
                .filter(|loss| {
                    loss.preceding_far
                        .is_some_and(|t| (far.first..=far.last).contains(&t))
                        || (loss.start <= far.last && loss.end >= far.first)
                })
                .map(|loss| loss.end)
                .fold(far.last, u64::max);
            extended.push((far.first, end));
            labels.push(RawLabel {
                key,
                id: 0,
                kind: "far",
                reference: far.first,
                end,
                row: far.row,
            });
        }
        for loss in &tracker.losses {
            if loss.speed > 1.0
                && exceeds(loss.jump, 1.0)
                && !extended
                    .iter()
                    .any(|(start, end)| loss.start <= *end && loss.end >= *start)
            {
                labels.push(RawLabel {
                    key,
                    id: 0,
                    kind: "near_loss",
                    reference: loss.start,
                    end: loss.end,
                    row: loss.row,
                });
            }
        }
        away.push((key, tracker.away));
    }
    labels.sort_by_key(|label| (label.reference, label.key, label.end));
    let stats = reader.stats();
    Ok(RawNight {
        origin: origin.unwrap_or(0),
        last,
        labels,
        tracking_s,
        away,
        away_returns,
        skipped: super::report::ReadCounts {
            malformed_lines: stats.malformed_lines,
            unknown_types: stats.unknown_types,
            unknown_fields: stats.unknown_fields,
            order_late: stats.order_late,
            unjoined_segments: stats.unjoined_segments,
            unknown_transform_poses: unknown,
        },
    })
}

struct ActiveEntry {
    row: Entry,
    at: u64,
    /// The tracker is lost, and has not been tracked again yet.
    losing: bool,
    /// Distances from the HMD of the positions held without a usable model.
    held_m: Vec<f64>,
}

#[derive(Default)]
struct VariantTracker {
    active: Option<ActiveEntry>,
    previous_output: Option<Vec3>,
    last_at: Option<u64>,
    last_status: i8,
    last_active: bool,
    /// The last position which was sent as a valid pose.
    previous_sent: Option<Vec3>,
    /// When the last pose held its position without a usable model.
    holding_at: Option<u64>,
    away: Away,
}

impl VariantTracker {
    /// The position of the last pose was held until `t`.
    fn count_hold(&mut self, t: u64) {
        if let Some(at) = self.holding_at.take()
            && let Some(active) = &mut self.active
            && t.saturating_sub(at) < SECOND
        {
            active.row.hold_s += seconds(t.saturating_sub(at));
        }
    }

    /// Count a loss of the tracker in the middle of a stop.
    fn count_loss(&mut self, status: i8) {
        if let Some(active) = &mut self.active {
            if status == 4 && !std::mem::replace(&mut active.losing, true) {
                active.row.losses += 1;
            } else if status == 2 {
                active.losing = false;
            }
        }
    }
}

/// The recorded row that ends a stop.
#[derive(Clone, Copy)]
struct Close<'a> {
    at: u64,
    row: usize,
    ending: &'a str,
    /// The row is a pose that left tracking, so the stop held until it.
    lost: bool,
}

fn close_entry(tracker: &mut VariantTracker, close: Close<'_>, entries: &mut Vec<Entry>) {
    tracker.count_hold(close.at);
    if let Some(mut active) = tracker.active.take() {
        active.row.hold_hmd_cm = Distribution::from_values(active.held_m)
            .median
            .map(|meters| meters * 100.0);
        active.row.duration_s = seconds(close.at.saturating_sub(active.at));
        active.row.ending = close.ending.to_owned();
        active.row.end_row = close.row;
        active.row.lost = close.lost;
        entries.push(active.row);
    }
}

fn close_lost(
    tracker: &mut VariantTracker,
    (at, row): (u64, usize),
    status: i8,
    entries: &mut Vec<Entry>,
) {
    let ending = if status == 4 { "loss" } else { "other" };
    close_entry(
        tracker,
        Close {
            at,
            row,
            ending,
            lost: true,
        },
        entries,
    );
}

/// How the estimator resumed tracking at this pose, and whether that discarded
/// what the model in use had learned. Learning from the pose itself can also
/// report an outlier, but only after the recovery.
fn resumed(output: &EstimateOutput) -> Option<(&'static str, bool)> {
    let index = output
        .events
        .iter()
        .position(|event| event.kind == EventKind::Recover)?;
    let ending = match output.events[index].reason {
        Some(Reason::Agreed) => "agreed",
        Some(Reason::Near) => "near",
        Some(Reason::Timeout) => "timeout",
        _ => return None,
    };
    let discarded = output.events[..index]
        .iter()
        .any(|event| event.kind == EventKind::Reset && event.reason == Some(Reason::Outlier));
    Some((ending, discarded))
}

fn maximum(target: &mut Option<f64>, value: f64) {
    if value.is_finite() {
        *target = Some(target.map_or(value, |last| last.max(value)));
    }
}

fn hmd_speed(history: &VecDeque<(u64, Vec3)>, t: u64, position: Vec3) -> Option<f64> {
    let (at, old) = history
        .iter()
        .find(|(at, _)| *at < t && t.saturating_sub(*at) <= SECOND / 2)?;
    Some((position - *old).norm() / seconds(t - *at))
}

fn distance_window(labels: &[RawLabel], index: usize, t: u64) -> bool {
    let label = &labels[index];
    if (label.reference..=label.end).contains(&t) {
        return true;
    }
    if t < label.reference.saturating_sub(LOOKBACK) || t > label.end.saturating_add(TAIL) {
        return false;
    }
    let previous = labels[..index]
        .iter()
        .rev()
        .find(|other| other.key == label.key);
    let next = labels[index + 1..]
        .iter()
        .find(|other| other.key == label.key);
    previous.is_none_or(|other| t > other.end.saturating_add(TAIL))
        && next.is_none_or(|other| t < other.reference)
}

fn associate(labels: &mut [Label], entries: &mut [Entry]) {
    // Timestamps are derived from integer microseconds. This tolerance is below
    // a recorded microsecond and absorbs only addition roundoff at an endpoint.
    const EPS: f64 = 1e-9;
    // Rows may share a timestamp, so their order in the recording, not the time,
    // decides whether a stop still held at the reference pose: a reset just
    // before that pose has already released the position (#1154). A loss at the
    // pose itself still counts as held.
    let continuing = |entry: &Entry, label: &Label| {
        entry.start_row <= label.reference_row
            && (entry.end_row > label.reference_row
                || (entry.end_row == label.reference_row && entry.lost))
    };
    for entry in entries.iter_mut() {
        entry.label_id = labels
            .iter()
            .filter(|label| {
                label.night == entry.night
                    && label.tracker == entry.tracker
                    && ((entry.at_s + EPS >= label.reference_s - 60.0
                        && entry.at_s <= label.end_s + EPS)
                        || continuing(entry, label))
            })
            .min_by(|a, b| {
                a.reference_s
                    .total_cmp(&b.reference_s)
                    .then(a.id.cmp(&b.id))
            })
            .map(|label| label.id);
    }
    for label in labels {
        let names: Vec<_> = label.variants.keys().cloned().collect();
        for name in names {
            let candidates: Vec<_> = entries
                .iter()
                .filter(|entry| {
                    entry.night == label.night
                        && entry.tracker == label.tracker
                        && entry.variant == name
                        && (entry.label_id == Some(label.id) || continuing(entry, label))
                })
                .collect();
            let chosen = candidates
                .iter()
                .copied()
                .filter(|entry| entry.end_row >= label.reference_row)
                .min_by(|a, b| a.at_s.total_cmp(&b.at_s).then(a.id.cmp(&b.id)))
                .or_else(|| {
                    candidates
                        .into_iter()
                        .max_by(|a, b| a.at_s.total_cmp(&b.at_s).then(a.id.cmp(&b.id)))
                });
            let Some(entry) = chosen else { continue };
            let metrics = label.variants.entry(name).or_default();
            metrics.detected = true;
            metrics.entry_id = Some(entry.id);
            metrics.rule = Some(entry.rule.clone());
            metrics.lead_s = Some(label.reference_s - entry.at_s);
            metrics.offset_cm = entry.offset_cm;
            metrics.entry_hmd_cm = entry.entry_hmd_cm;
        }
    }
}

/// What one variant did in one night, besides its labels and entries.
struct VariantNight {
    fit: Option<super::refit::audit::Captured>,
    replaced_s: f64,
    /// Far returns from a loss at which the variant did not follow the dongle.
    away_returns_stopped: u64,
    away: Vec<AwayTime>,
}

fn variant_night(
    path: &Path,
    options: &Options,
    variant: &Variant,
    prior: Option<&PriorSnapshot>,
    night: (usize, &RawNight),
    labels: &mut [Label],
    entries: &mut Vec<Entry>,
) -> Result<VariantNight, ReadError> {
    let (night, raw) = night;
    let mut context = Context::configured(path, options);
    let mut fit = super::refit::audit::Collector::new(path, options, Some(variant));
    let mut estimator = new_estimator(options, Some(variant), prior)?;
    // A stop then lasts through losses, and ends only when the estimator says
    // so. With 0 it ends at the first pose which is not tracked.
    let lasting = variant.params.runaway_return == 1.0;
    let mut reader = super::parallel::open(path)?;
    let mut trackers: BTreeMap<Key, VariantTracker> = BTreeMap::new();
    let mut history: VecDeque<(u64, Vec3)> = VecDeque::new();
    let mut replaced_s = 0.0;
    let mut away_returns_stopped = 0;
    for (row, record) in reader.by_ref().enumerate() {
        let record = match record {
            Ok(record) => record,
            Err(ReadError::HeaderMismatch) => break,
            Err(error) => return Err(error),
        };
        let t = record.row.t().unwrap_or(raw.origin);
        let released = |at, ending| Close {
            at,
            row,
            ending,
            lost: false,
        };
        let (reset, discarded) = context.before_row_resets(&record, &mut estimator);
        if let Some(fit) = &mut fit {
            fit.origin(record.row.t());
            fit.observe(&estimator, t);
        }
        if reset {
            history.clear();
        }
        for (key, tracker) in &mut trackers {
            let dev = u32::from(key.1);
            // Without one of its references a lasting stop goes on.
            if (reset || discarded.contains(&dev)) && !(lasting && estimator.runaway_active(dev)) {
                if tracker.last_status == 2
                    && tracker.last_active
                    && let Some(last) = tracker.last_at
                    && t.saturating_sub(last) < SECOND
                {
                    replaced_s += seconds(t.saturating_sub(last));
                }
                close_entry(tracker, released(t, "other"), entries);
                tracker.last_at = Some(t);
                tracker.last_active = false;
            }
        }
        let observed_hmd = context.hmd(t);
        let hmd_at = observed_hmd.map_or(t, |hmd| hmd.at_us);
        while history
            .front()
            .is_some_and(|(at, _)| hmd_at.saturating_sub(*at) > SECOND / 2)
        {
            history.pop_front();
        }
        if let Some(hmd) = observed_hmd
            && history.back().is_none_or(|(at, _)| *at != hmd.at_us)
        {
            history.push_back((hmd.at_us, hmd.position));
        }
        let Row::Pose(pose) = &record.row else {
            continue;
        };
        let Some(dev) = pose.dev else { continue };
        let key = Key(pose.slot, dev);
        if let Some(fit) = &mut fit {
            fit.tracker(key);
        }
        let tracker = trackers.entry(key).or_default();
        let status = base(pose.st);
        tracker.count_hold(pose.t);
        let Some(value) = context.convert(pose, record.space.as_deref(), false) else {
            if status != 2 && !(lasting && estimator.runaway_active(u32::from(dev))) {
                close_lost(tracker, (pose.t, row), status, entries);
            }
            tracker.count_loss(status);
            tracker.away.observe(pose.t, false, None);
            tracker.last_at = Some(pose.t);
            tracker.last_status = status;
            tracker.last_active = false;
            continue;
        };
        let output = estimator.step(value.sample, &context.refs());
        if let Some(fit) = &mut fit {
            fit.observe(&estimator, pose.t);
        }
        let active = estimator.runaway_active(u32::from(dev));
        if status != 2 && !(lasting && active) {
            close_lost(tracker, (pose.t, row), status, entries);
        } else if !active && let Some(stop) = &mut tracker.active {
            let resumed = resumed(&output);
            if let Some((_, discarded)) = resumed {
                stop.row.return_cm = tracker
                    .previous_sent
                    .map(|position| (position - value.truth).norm() * 100.0);
                stop.row.learning_discarded = discarded;
            }
            let ending = resumed.map_or("other", |(ending, _)| ending);
            close_entry(tracker, released(pose.t, ending), entries);
        }
        tracker.count_loss(status);
        if active && raw.away_returns.contains(&row) {
            away_returns_stopped += 1;
        }
        let hmd = context.hmd(pose.t);
        if let Some(event) = output
            .events
            .iter()
            // A stop which goes on after a loss is not another entry.
            .find(|event| {
                event.kind == EventKind::Runaway && event.reason != Some(Reason::Continued)
            })
        {
            close_entry(tracker, released(pose.t, "other"), entries);
            let at_s = seconds(pose.t.saturating_sub(raw.origin));
            tracker.active = Some(ActiveEntry {
                at: pose.t,
                losing: false,
                held_m: Vec::new(),
                row: Entry {
                    night,
                    tracker: key.name(),
                    variant: variant.name.clone(),
                    id: 0,
                    at_s,
                    start_row: row,
                    rule: match event.reason {
                        Some(Reason::Far) => "far",
                        Some(Reason::Return) => "return",
                        _ => "residual",
                    }
                    .to_owned(),
                    offset_cm: event.reference.map(|_| event.offset_mm as f64 / 10.0),
                    entry_hmd_cm: tracker
                        .previous_output
                        .zip(hmd)
                        .map(|(position, hmd)| (position - hmd.position).norm() * 100.0),
                    hmd_speed_m_s: hmd.and_then(|hmd| hmd_speed(&history, hmd.at_us, hmd.position)),
                    ..Entry::default()
                },
            });
        }
        if let Some(entry) = &mut tracker.active
            && status == 2
        {
            maximum(
                &mut entry.row.separation_max_cm,
                (output.position - value.truth).norm() * 100.0,
            );
        }
        // Only a valid pose is a position which SteamVR uses.
        let sent = output.state < 2;
        let calibrated = record
            .space
            .as_ref()
            .is_some_and(|space| space.calibration.is_some());
        let distance = hmd
            .filter(|_| sent && calibrated)
            .map(|hmd| (output.position - hmd.position).norm());
        tracker.away.observe(pose.t, status == 2, distance);
        if let Some(entry) = &mut tracker.active
            && sent
            && output.phase == Phase::Holding
        {
            tracker.holding_at = Some(pose.t);
            entry.held_m.extend(distance);
        }
        if let Some(hmd) = hmd {
            let distance = (output.position - hmd.position).norm() * 100.0;
            for (index, (raw_label, label)) in raw.labels.iter().zip(labels.iter_mut()).enumerate()
            {
                if raw_label.key == key && distance_window(&raw.labels, index, pose.t) {
                    maximum(
                        &mut label
                            .variants
                            .entry(variant.name.clone())
                            .or_default()
                            .max_hmd_cm,
                        distance,
                    );
                }
            }
        }
        if status == 2
            && tracker.last_status == 2
            && tracker.last_active
            && let Some(last) = tracker.last_at
            && pose.t.saturating_sub(last) < SECOND
        {
            replaced_s += seconds(pose.t.saturating_sub(last));
        }
        tracker.previous_output = Some(output.position);
        if sent {
            tracker.previous_sent = Some(output.position);
        }
        tracker.last_at = Some(pose.t);
        tracker.last_status = status;
        tracker.last_active = active;
        context.remember(key, value.sample, &output);
    }
    for tracker in trackers.values_mut() {
        // No row ends the stop: it held through the last pose.
        let end = Close {
            at: raw.last,
            row: usize::MAX,
            ending: "other",
            lost: false,
        };
        close_entry(tracker, end, entries);
    }
    Ok(VariantNight {
        fit: fit.map(|fit| fit.finish(&estimator)),
        replaced_s,
        away_returns_stopped,
        away: trackers
            .iter()
            .map(|(key, tracker)| tracker.away.row(night, *key, Some(&variant.name)))
            .collect(),
    })
}

/// Sums of what `variant_night` and `raw_night` returned for one variant.
#[derive(Clone, Copy, Default)]
struct Totals {
    replaced_s: f64,
    tracking_s: f64,
    used_s: f64,
    away_returns: u64,
    away_returns_stopped: u64,
}

pub(super) fn settings(variant: &Variant) -> VariantSettings {
    VariantSettings {
        name: variant.name.clone(),
        method: match variant.method {
            openut_space::estimate::Method::Joint => "joint",
            openut_space::estimate::Method::Ridge => "ridge",
        },
        gate: match variant.gate {
            openut_space::estimate::Gate::Score => "score",
            openut_space::estimate::Gate::Turn => "turn",
        },
        runaway: variant.runaway,
        overrides: variant.overrides.clone(),
    }
}

pub(super) fn evaluate(options: &Options) -> Result<RunawayReport, ReadError> {
    let variants = if options.variants.is_empty() {
        vec![options.default_variant()]
    } else {
        options.variants.clone()
    };
    let priors = prior::nights(options, &variants)?;
    let mut result = RunawayReport {
        recordings: options.paths.len(),
        label_far_m: options.runaway_label_far_m,
        overrides: options.overrides.clone(),
        settings: variants.iter().map(settings).collect(),
        ..RunawayReport::default()
    };
    let mut totals = BTreeMap::<String, Totals>::new();
    let indices: Vec<_> = (0..options.paths.len()).collect();
    let mut raws = super::parallel::map_ordered(&indices, options.jobs, |&night| {
        let one = super::refit::for_night(options, night);
        let events = super::refit::events_for_path(&one, &options.paths[night]);
        if events.is_empty() {
            raw_night(&options.paths[night], options.runaway_label_far_m)
        } else {
            raw_night_with_refits(&options.paths[night], options.runaway_label_far_m, &events)
        }
    })?;
    let mut label_count = 0;
    for raw in &mut raws {
        for (i, label) in raw.labels.iter_mut().enumerate() {
            label.id = label_count + i + 1;
        }
        label_count += raw.labels.len();
    }
    let label_rows = |night_index: usize, raw: &RawNight| -> Vec<Label> {
        let labels: Vec<_> = raw
            .labels
            .iter()
            .map(|label| Label {
                night: night_index + 1,
                tracker: label.key.name(),
                id: label.id,
                kind: label.kind.to_owned(),
                reference_s: seconds(label.reference.saturating_sub(raw.origin)),
                end_s: seconds(label.end.saturating_sub(raw.origin)),
                reference_row: label.row,
                variants: variants
                    .iter()
                    .map(|variant| (variant.name.clone(), LabelMetrics::default()))
                    .collect(),
            })
            .collect();
        labels
    };
    let tasks: Vec<_> = (0..options.paths.len())
        .flat_map(|night| (0..variants.len()).map(move |variant| (night, variant)))
        .collect();
    let evaluated = super::parallel::map_ordered(&tasks, options.jobs, |&(night, variant)| {
        let mut labels = label_rows(night, &raws[night]);
        let mut entries = Vec::new();
        let result = variant_night(
            &options.paths[night],
            &super::refit::for_night(options, night),
            &variants[variant],
            priors[variant]
                .as_ref()
                .and_then(|inputs| inputs.get(night)),
            (night + 1, &raws[night]),
            &mut labels,
            &mut entries,
        )?;
        Ok((labels, entries, result))
    })?;
    let mut evaluated = evaluated.into_iter();
    for (night_index, raw) in raws.iter().enumerate() {
        let mut labels = label_rows(night_index, raw);
        result.skipped.malformed_lines += raw.skipped.malformed_lines;
        result.skipped.unknown_types += raw.skipped.unknown_types;
        result.skipped.unknown_fields += raw.skipped.unknown_fields;
        result.skipped.order_late += raw.skipped.order_late;
        result.skipped.unjoined_segments += raw.skipped.unjoined_segments;
        result.skipped.unknown_transform_poses += raw.skipped.unknown_transform_poses;
        result.away.extend(
            raw.away
                .iter()
                .map(|(key, away)| away.row(night_index + 1, *key, None)),
        );
        for variant in &variants {
            let Some((observed, entries, mut night)) = evaluated.next() else {
                return Err(ReadError::InvalidInput);
            };
            for (label, mut observed) in labels.iter_mut().zip(observed) {
                if let Some(metrics) = observed.variants.remove(&variant.name) {
                    label.variants.insert(variant.name.clone(), metrics);
                }
            }
            if let Some(captured) = night.fit.take() {
                super::refit::metrics::append(
                    &mut result.fit,
                    super::refit::metrics::attach(captured, &[], 0),
                );
            }
            result.entries.extend(entries);
            result.away.extend(night.away);
            let totals = totals.entry(variant.name.clone()).or_default();
            totals.replaced_s += night.replaced_s;
            totals.tracking_s += raw.tracking_s;
            totals.used_s += seconds(raw.last.saturating_sub(raw.origin));
            totals.away_returns += raw.away_returns.len() as u64;
            totals.away_returns_stopped += night.away_returns_stopped;
        }
        result.labels.extend(labels);
    }
    result.entries.sort_by(|a, b| {
        a.night
            .cmp(&b.night)
            .then(a.at_s.total_cmp(&b.at_s))
            .then(a.tracker.cmp(&b.tracker))
            .then(a.variant.cmp(&b.variant))
    });
    for (index, entry) in result.entries.iter_mut().enumerate() {
        entry.id = index + 1;
    }
    associate(&mut result.labels, &mut result.entries);
    for variant in &variants {
        let Totals {
            replaced_s: replaced,
            tracking_s: tracking,
            used_s: used,
            away_returns,
            away_returns_stopped,
        } = totals.get(&variant.name).copied().unwrap_or_default();
        let metrics: Vec<_> = result
            .labels
            .iter()
            .filter_map(|label| label.variants.get(&variant.name))
            .collect();
        let entries = || {
            result
                .entries
                .iter()
                .filter(|entry| entry.variant == variant.name)
        };
        let false_entries: Vec<_> = entries().filter(|entry| entry.label_id.is_none()).collect();
        let count = false_entries.len() as u64;
        let false_by = |rule: &str| {
            false_entries
                .iter()
                .filter(|entry| entry.rule == rule)
                .count() as u64
        };
        let away = |time: fn(&AwayTime) -> f64| {
            result
                .away
                .iter()
                .filter(|row| row.variant.as_ref() == Some(&variant.name))
                .map(time)
                .sum()
        };
        result.summaries.push(Summary {
            variant: variant.name.clone(),
            far_labels: result
                .labels
                .iter()
                .filter(|label| label.kind == "far")
                .count() as u64,
            near_loss_labels: result
                .labels
                .iter()
                .filter(|label| label.kind == "near_loss")
                .count() as u64,
            detected: metrics.iter().filter(|metric| metric.detected).count() as u64,
            detected_within_1m: metrics
                .iter()
                .filter(|metric| metric.offset_cm.is_some_and(|offset| offset <= 100.0))
                .count() as u64,
            max_hmd_cm: Distribution::from_values(
                metrics.iter().filter_map(|metric| metric.max_hmd_cm),
            ),
            false_positives: count,
            false_per_tracking_hour: (tracking > 0.0).then(|| count as f64 * 3600.0 / tracking),
            false_per_use_hour: (used > 0.0).then(|| count as f64 * 3600.0 / used),
            false_separation_cm: Distribution::from_values(
                false_entries
                    .iter()
                    .filter_map(|entry| entry.separation_max_cm),
            ),
            false_duration_s: Distribution::from_values(
                false_entries.iter().map(|entry| entry.duration_s),
            ),
            replaced_tracking_seconds: replaced,
            tracking_seconds: tracking,
            use_seconds: used,
            replaced_tracking_fraction: (tracking > 0.0).then(|| replaced / tracking),
            over_2m_s: away(|row| row.over_2m_s),
            over_2_5m_s: away(|row| row.over_2_5m_s),
            tracked_over_2m_s: away(|row| row.tracked_over_2m_s),
            tracked_over_2_5m_s: away(|row| row.tracked_over_2_5m_s),
            away_returns,
            away_returns_stopped,
            hold_s: entries().map(|entry| entry.hold_s).sum(),
            hold_max_s: entries().map(|entry| entry.hold_s).reduce(f64::max),
            learning_discarded: entries().filter(|entry| entry.learning_discarded).count() as u64,
            false_far: false_by("far"),
            false_residual: false_by("residual"),
            false_return: false_by("return"),
        });
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
