//! Future-aware labels from the recording, separate from detector variants.

pub(super) mod report;

use std::collections::{BTreeMap, VecDeque};
use std::path::Path;

use openut_space::Vec3;
use openut_space::estimate::{Estimator, EventKind, Params, PriorSnapshot, Reason};

use crate::motion_record::{ReadError, Reader, Row};

use super::comparison::VariantSettings;
use super::replay::{Context, Converted, Key, exceeds, new_estimator};
use super::report::Distribution;
use super::select::base;
use super::{Options, Variant, prior};
use report::{Entry, Label, LabelMetrics, RunawayReport, Summary};

const SECOND: u64 = 1_000_000;
const MERGE: u64 = 10 * SECOND;
const LOOKBACK: u64 = 60 * SECOND;
const TAIL: u64 = 2 * SECOND;

fn seconds(us: u64) -> f64 {
    us as f64 / SECOND as f64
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
}

impl RawTracker {
    fn observe(&mut self, row: usize, t: u64, status: i8, value: Option<&Converted>, far: bool) {
        let status = base(status);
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
    skipped: super::report::ReadCounts,
}

fn raw_night(path: &Path, label_far_m: f64) -> Result<RawNight, ReadError> {
    let mut context = Context::default();
    // Labels never use a variant's parameters, priors, outputs, or detections.
    let mut fixed = Estimator::new(Params::default()).map_err(|_| ReadError::InvalidInput)?;
    let mut reader = Reader::open(path)?;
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
        let far = base(pose.st) == 2
            && usable.zip(context.hmd(pose.t)).is_some_and(|(value, hmd)| {
                exceeds((value.truth - hmd.position).norm(), label_far_m)
            });
        trackers
            .entry(key)
            .or_default()
            .observe(row, pose.t, pose.st, usable, far);
    }
    let mut labels = Vec::new();
    let tracking_s = trackers.values().map(|tracker| tracker.tracking_s).sum();
    for (key, tracker) in trackers {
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
    }
    labels.sort_by_key(|label| (label.reference, label.key, label.end));
    let stats = reader.stats();
    Ok(RawNight {
        origin: origin.unwrap_or(0),
        last,
        labels,
        tracking_s,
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
}

#[derive(Default)]
struct VariantTracker {
    active: Option<ActiveEntry>,
    previous_output: Option<Vec3>,
    last_at: Option<u64>,
    last_status: i8,
    last_active: bool,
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
    if let Some(mut active) = tracker.active.take() {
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

fn variant_night(
    path: &Path,
    options: &Options,
    variant: &Variant,
    prior: Option<&PriorSnapshot>,
    night: (usize, &RawNight),
    labels: &mut [Label],
    entries: &mut Vec<Entry>,
) -> Result<f64, ReadError> {
    let (night, raw) = night;
    let mut context = Context::default();
    let mut estimator = new_estimator(options, Some(variant), prior)?;
    let mut reader = Reader::open(path)?;
    let mut trackers: BTreeMap<Key, VariantTracker> = BTreeMap::new();
    let mut history: VecDeque<(u64, Vec3)> = VecDeque::new();
    let mut replaced_s = 0.0;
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
        if reset {
            history.clear();
        }
        for (key, tracker) in &mut trackers {
            if reset || discarded.contains(&u32::from(key.1)) {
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
        let tracker = trackers.entry(key).or_default();
        let status = base(pose.st);
        let Some(value) = context.convert(pose, record.space.as_deref(), false) else {
            if status != 2 {
                close_lost(tracker, (pose.t, row), status, entries);
            }
            tracker.last_at = Some(pose.t);
            tracker.last_status = status;
            tracker.last_active = false;
            continue;
        };
        let output = estimator.step(value.sample, &context.refs());
        let active = estimator.runaway_active(u32::from(dev));
        if status != 2 {
            close_lost(tracker, (pose.t, row), status, entries);
        } else if tracker.active.is_some() && !active {
            let ending = output
                .events
                .iter()
                .find_map(|event| match event.reason {
                    Some(Reason::Agreed) => Some("agreed"),
                    Some(Reason::Near) => Some("near"),
                    Some(Reason::Timeout) => Some("timeout"),
                    _ => None,
                })
                .unwrap_or("other");
            close_entry(tracker, released(pose.t, ending), entries);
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
    Ok(replaced_s)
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
    let priors = variants
        .iter()
        .map(|variant| {
            options
                .prior
                .map(|mode| {
                    prior::recordings(options, variant)
                        .map(|records| prior::inputs(&records, mode, options.prior_swap))
                })
                .transpose()
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut result = RunawayReport {
        recordings: options.paths.len(),
        label_far_m: options.runaway_label_far_m,
        overrides: options.overrides.clone(),
        settings: variants.iter().map(settings).collect(),
        ..RunawayReport::default()
    };
    let mut totals = BTreeMap::<String, (f64, f64, f64)>::new();
    for (night_index, path) in options.paths.iter().enumerate() {
        let mut raw = raw_night(path, options.runaway_label_far_m)?;
        let offset = result.labels.len();
        for (i, label) in raw.labels.iter_mut().enumerate() {
            label.id = offset + i + 1;
        }
        let mut labels: Vec<_> = raw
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
        result.skipped.malformed_lines += raw.skipped.malformed_lines;
        result.skipped.unknown_types += raw.skipped.unknown_types;
        result.skipped.unknown_fields += raw.skipped.unknown_fields;
        result.skipped.order_late += raw.skipped.order_late;
        result.skipped.unjoined_segments += raw.skipped.unjoined_segments;
        result.skipped.unknown_transform_poses += raw.skipped.unknown_transform_poses;
        for (index, variant) in variants.iter().enumerate() {
            let replaced = variant_night(
                path,
                options,
                variant,
                priors[index].as_ref().map(|nights| &nights[night_index]),
                (night_index + 1, &raw),
                &mut labels,
                &mut result.entries,
            )?;
            let totals = totals.entry(variant.name.clone()).or_default();
            totals.0 += replaced;
            totals.1 += raw.tracking_s;
            totals.2 += seconds(raw.last.saturating_sub(raw.origin));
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
        let (replaced, tracking, used) = totals.get(&variant.name).copied().unwrap_or_default();
        let metrics: Vec<_> = result
            .labels
            .iter()
            .filter_map(|label| label.variants.get(&variant.name))
            .collect();
        let false_entries: Vec<_> = result
            .entries
            .iter()
            .filter(|entry| entry.variant == variant.name && entry.label_id.is_none())
            .collect();
        let count = false_entries.len() as u64;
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
        });
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
