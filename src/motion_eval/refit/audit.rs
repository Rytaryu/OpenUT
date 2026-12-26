//! Coordinate-free provenance alongside the estimator's actual save counters.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use openut_space::estimate::{Estimator, FitCohortCounts, FitStatus, Part, PartStatus};

use super::{Resolved, data};
use crate::motion_eval::replay::Key;
use crate::motion_eval::{Options, Variant};

#[derive(Clone, Copy, Debug, Default)]
struct Split {
    before: u64,
    after: u64,
    unknown: u64,
}
impl Split {
    fn total(self) -> u64 {
        self.before + self.after + self.unknown
    }
    fn add(&mut self, other: Self) {
        self.before += other.before;
        self.after += other.after;
        self.unknown += other.unknown;
    }
    fn at(&mut self, count: u64, at: u64, boundary: u64) {
        if at < boundary {
            self.before += count;
        } else {
            self.after += count;
        }
    }
    fn reconcile(&mut self, count: u64) {
        let total = self.total();
        if total < count {
            self.unknown += count - total;
        } else if total > count {
            *self = Self {
                unknown: count,
                ..Self::default()
            };
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Tags {
    confirmed: Split,
    pending: Split,
    sealed: Split,
    closed: Split,
}

#[derive(Clone, Debug)]
struct Cohort {
    raw: FitCohortCounts,
    tags: Vec<Tags>,
}

#[derive(Clone, Debug)]
struct Request {
    id: usize,
    event: Resolved,
    detected: Option<u64>,
}

pub(crate) struct Captured {
    pub night: data::Night,
    pub origin_us: u64,
    pub end_us: u64,
    pub requests: Vec<(usize, u64, Option<u64>)>,
}

pub(crate) struct Collector {
    night: usize,
    variant: String,
    origin: Option<u64>,
    last: u64,
    requests: Vec<Request>,
    previous: BTreeMap<Part, FitStatus>,
    totals: BTreeMap<Part, data::PartCounts>,
    cohorts: BTreeMap<(u32, u8), Cohort>,
    slots: BTreeMap<u32, Key>,
}

fn device(status: PartStatus, part: Part) -> Option<u32> {
    match part {
        Part::Torso => status.torso,
        Part::Left => status.left,
        Part::Right => status.right,
    }
}
fn part_of(status: PartStatus, dev: u32) -> Option<Part> {
    [Part::Torso, Part::Left, Part::Right]
        .into_iter()
        .find(|part| device(status, *part) == Some(dev))
}

impl Collector {
    pub(crate) fn new(path: &Path, options: &Options, variant: Option<&Variant>) -> Option<Self> {
        if !super::enabled(options) {
            return None;
        }
        let mut used = BTreeSet::new();
        let requests = super::events_for_path(options, path)
            .into_iter()
            .map(|event| {
                let index = options
                    .refits
                    .iter()
                    .enumerate()
                    .find(|(i, s)| !used.contains(i) && **s == event.spec)
                    .map(|(i, _)| i)
                    .unwrap_or(0);
                used.insert(index);
                Request {
                    id: index + 1,
                    event,
                    detected: None,
                }
            })
            .collect();
        Some(Self {
            night: options
                .evaluation_night
                .unwrap_or_else(|| options.paths.iter().position(|p| p == path).unwrap_or(0) + 1),
            variant: variant.map_or_else(|| options.default_variant().name, |v| v.name.clone()),
            origin: None,
            last: 0,
            requests,
            previous: BTreeMap::new(),
            totals: BTreeMap::new(),
            cohorts: BTreeMap::new(),
            slots: BTreeMap::new(),
        })
    }
    pub(crate) fn origin(&mut self, at: Option<u64>) {
        if let Some(at) = at {
            self.origin.get_or_insert(at);
            self.last = self.last.max(at);
        }
    }
    pub(crate) fn tracker(&mut self, key: Key) {
        self.slots.insert(u32::from(key.1), key);
    }

    pub(crate) fn observe(&mut self, estimator: &Estimator, at: u64) {
        self.origin(Some(at));
        let status = estimator.parts_status();
        let mut changed = BTreeSet::new();
        for part in [Part::Torso, Part::Left, Part::Right] {
            let current = estimator.fit_status(part);
            let old = self.previous.insert(part, current).unwrap_or_default();
            let total = self.totals.entry(part).or_insert_with(|| data::PartCounts {
                part: part.name().into(),
                ..data::PartCounts::default()
            });
            total.created += current.created.saturating_sub(old.created);
            total.rebuilt += current.rebuilt.saturating_sub(old.rebuilt);
            total.detected += current.refits.saturating_sub(old.refits);
            if current.created > old.created
                || current.rebuilt > old.rebuilt
                || current.refits > old.refits
            {
                changed.insert(part);
            }
            if current.refits > old.refits
                && let Some(dev) = device(status, part)
                && let Some(key) = self.slots.get(&dev)
            {
                for request in &mut self.requests {
                    if request.detected.is_none()
                        && request.event.key.0 == key.0
                        && at >= request.event.at_us
                    {
                        request.detected = Some(at);
                    }
                }
            }
        }
        if self.requests.is_empty() {
            return;
        }
        let old = std::mem::take(&mut self.cohorts);
        let mut current = BTreeMap::new();
        for &dev in self.slots.keys() {
            let own = part_of(status, dev).is_some_and(|part| changed.contains(&part));
            let qualified = old.get(&(dev, 0)).is_some_and(|base| {
                base.raw.confirmed
                    >= estimator
                        .params()
                        .prior_min_samples
                        .max(estimator.params().ridge_ready_samples)
            });
            for raw in estimator.fit_cohort_counts(dev) {
                let previous = old.get(&(dev, raw.mask));
                let mut tags = previous.map_or_else(
                    || vec![Tags::default(); self.requests.len()],
                    |old| old.tags.clone(),
                );
                for (i, tag) in tags.iter_mut().enumerate() {
                    if let Some(previous) = previous {
                        if own {
                            if qualified {
                                tag.closed = if previous.raw.confirmed
                                    >= estimator.params().ridge_ready_samples
                                {
                                    tag.confirmed
                                } else {
                                    tag.sealed
                                };
                            }
                            tag.confirmed = Split::default();
                            tag.pending = Split::default();
                            tag.sealed = Split::default();
                        } else if raw.references.iter().any(|part| changed.contains(part)) {
                            if previous.raw.confirmed >= estimator.params().ridge_ready_samples {
                                tag.sealed = tag.confirmed;
                            }
                            tag.confirmed = Split::default();
                            tag.pending = Split::default();
                        } else if raw.confirmed < previous.raw.confirmed {
                            *tag = Tags::default();
                            if raw.confirmed <= 1 {
                                tag.confirmed
                                    .at(raw.confirmed, at, self.requests[i].event.at_us);
                            }
                        } else {
                            let gain = raw.confirmed - previous.raw.confirmed;
                            if previous.raw.pending > 0 && gain >= previous.raw.pending {
                                tag.confirmed.add(tag.pending);
                                tag.pending = Split::default();
                                tag.confirmed.at(
                                    gain - previous.raw.pending,
                                    at,
                                    self.requests[i].event.at_us,
                                );
                            } else {
                                tag.confirmed.at(gain, at, self.requests[i].event.at_us);
                                if raw.pending < previous.raw.pending {
                                    tag.pending = Split::default();
                                }
                            }
                        }
                    }
                    let pending = raw.pending.saturating_sub(tag.pending.total());
                    tag.pending.at(pending, at, self.requests[i].event.at_us);
                    // A legacy save increments confirmed directly. A new model
                    // can also appear after a reset with its first observation.
                    if tag.confirmed.total() == 0 && raw.confirmed > 0 && previous.is_none() {
                        tag.confirmed
                            .at(raw.confirmed, at, self.requests[i].event.at_us);
                    }
                    tag.confirmed.reconcile(raw.confirmed);
                    tag.pending.reconcile(raw.pending);
                    tag.sealed.reconcile(raw.sealed);
                    tag.closed.reconcile(raw.closed);
                }
                current.insert((dev, raw.mask), Cohort { raw, tags });
            }
        }
        self.cohorts = current;
    }

    pub(crate) fn finish(self, estimator: &Estimator) -> Captured {
        let origin = self.origin.unwrap_or(0);
        let snapshot = estimator.prior_snapshot();
        let status = estimator.parts_status();
        let mut refits = Vec::new();
        for (index, request) in self.requests.iter().enumerate() {
            let mut candidates = Vec::new();
            for part in &snapshot.parts {
                let Some(dev) = device(status, part.part) else {
                    continue;
                };
                let Some(key) = self.slots.get(&dev) else {
                    continue;
                };
                let qualified = self
                    .cohorts
                    .get(&(dev, 0))
                    .is_some_and(|base| base.raw.confirmed >= estimator.params().prior_min_samples);
                for subset in &part.subsets {
                    let cohort = self.cohorts.iter().find(|((device, _), cohort)| {
                        *device == dev
                            && cohort.raw.hip == subset.hip
                            && cohort.raw.references == subset.references
                            && (!subset.references.is_empty() || cohort.raw.mask == 0)
                    });
                    let mut split = Split::default();
                    let mut source = "current";
                    if let Some((_, cohort)) = cohort {
                        let tags = &cohort.tags[index];
                        split = if !qualified {
                            source = "target_closed";
                            tags.closed
                        } else if cohort.raw.confirmed >= estimator.params().ridge_ready_samples {
                            tags.confirmed
                        } else {
                            source = "reference_closed";
                            tags.sealed
                        };
                    }
                    split.reconcile(subset.samples);
                    candidates.push(data::Candidate {
                        target: part.part.name().into(),
                        tracker: key.name(),
                        references: subset
                            .references
                            .iter()
                            .map(|part| part.name().into())
                            .collect(),
                        hip: subset.hip,
                        source: source.into(),
                        samples: subset.samples,
                        before: split.before,
                        after: split.after,
                        unknown: split.unknown,
                    });
                }
            }
            refits.push(data::Refit {
                id: request.id,
                part: request.event.spec.part.name().into(),
                tracker: request.event.key.0.to_string(),
                at_s: request.event.spec.at_us as f64 / 1e6,
                detected_s: request
                    .detected
                    .map(|t| t.saturating_sub(origin) as f64 / 1e6),
                delay_s: request
                    .detected
                    .map(|t| t.saturating_sub(request.event.at_us) as f64 / 1e6),
                windows: Vec::new(),
                candidates,
            });
        }
        Captured {
            night: data::Night {
                night: self.night,
                variant: self.variant,
                parts: self.totals.into_values().collect(),
                refits,
                skipped_intervals: 0,
            },
            origin_us: origin,
            end_us: self.last,
            requests: self
                .requests
                .iter()
                .map(|r| (r.id, r.event.at_us, r.detected))
                .collect(),
        }
    }
}
