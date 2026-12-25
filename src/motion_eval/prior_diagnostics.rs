//! Coordinate-free part and prior diagnostics from the unmasked night replay.

use std::collections::BTreeMap;

use openut_space::estimate::{Estimator, PartEventKind, PartStatus, PriorState};
use serde::{Serialize, Serializer};

use super::comparison::Cm;

fn decimal<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    let rounded = (value * 10.0).round() / 10.0;
    (if rounded == 0.0 { 0.0 } else { rounded }).serialize(serializer)
}

fn optional_decimal<S: Serializer>(value: &Option<f64>, serializer: S) -> Result<S::Ok, S::Error> {
    value
        .map(|value| (value * 10.0).round() / 10.0)
        .serialize(serializer)
}

#[derive(Clone, Debug, Default, Serialize)]
pub(super) struct PartEpoch {
    #[serde(serialize_with = "decimal")]
    pub reset_s: f64,
    #[serde(serialize_with = "optional_decimal")]
    pub torso_s: Option<f64>,
    #[serde(serialize_with = "optional_decimal")]
    pub left_s: Option<f64>,
    #[serde(serialize_with = "optional_decimal")]
    pub right_s: Option<f64>,
    pub reason: Option<&'static str>,
    #[serde(skip)]
    start_us: u64,
    #[serde(skip)]
    three_trackers: bool,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct TrackerPrior {
    pub tracker: String,
    pub part: Option<&'static str>,
    pub state: &'static str,
    pub r_p_cm: Cm,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(super) struct NightParts {
    pub epochs: Vec<PartEpoch>,
    pub changes: u64,
    pub trackers: Vec<TrackerPrior>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Collector {
    applicable: bool,
    origin_us: Option<u64>,
    epochs: Vec<PartEpoch>,
    trackers: BTreeMap<u32, String>,
    connected_count: usize,
}

impl Collector {
    pub(super) fn new(applicable: bool) -> Self {
        Self {
            applicable,
            ..Self::default()
        }
    }

    pub(super) fn origin(&mut self, at_us: Option<u64>) {
        if self.origin_us.is_none()
            && let Some(at_us) = at_us
        {
            self.origin_us = Some(at_us);
            self.reset(at_us);
        }
    }

    pub(super) fn tracker(&mut self, dev: u32, name: String) {
        self.trackers.insert(dev, name);
    }

    fn reset(&mut self, at_us: u64) {
        let origin = self.origin_us.unwrap_or(at_us);
        // Several lifecycle events can reset the classifier on the same pose.
        if self
            .epochs
            .last()
            .is_some_and(|epoch| epoch.start_us == at_us)
        {
            return;
        }
        self.epochs.push(PartEpoch {
            reset_s: at_us.saturating_sub(origin) as f64 / 1_000_000.0,
            start_us: at_us,
            three_trackers: self.connected_count == 3,
            ..PartEpoch::default()
        });
    }

    fn decided(&mut self, at_us: u64, status: PartStatus) {
        let Some(epoch) = self.epochs.last_mut() else {
            return;
        };
        let elapsed = at_us.saturating_sub(epoch.start_us) as f64 / 1_000_000.0;
        for (known, time) in [
            (status.torso.is_some(), &mut epoch.torso_s),
            (status.left.is_some(), &mut epoch.left_s),
            (status.right.is_some(), &mut epoch.right_s),
        ] {
            if known {
                time.get_or_insert(elapsed);
            }
        }
    }

    pub(super) fn observe(&mut self, estimator: &mut Estimator) {
        for event in estimator.take_part_events() {
            if event.kind == PartEventKind::Reset {
                self.reset(event.at_us);
            } else {
                self.decided(event.at_us, event.status);
            }
        }
        self.connected_count = estimator.connected_tracker_count();
        if let Some(epoch) = self.epochs.last_mut() {
            epoch.three_trackers = self.connected_count == 3;
        }
        // The final status belongs to the current assignment; old acceptance
        // events must not survive a reset or a reassignment in the summary.
        let _ = estimator.take_prior_events();
    }

    pub(super) fn finish(mut self, estimator: &Estimator) -> NightParts {
        for epoch in &mut self.epochs {
            epoch.reason = if !self.applicable {
                Some("not_applicable")
            } else {
                (epoch.torso_s.is_none() || epoch.left_s.is_none() || epoch.right_s.is_none())
                    .then_some(if epoch.three_trackers {
                        "votes"
                    } else {
                        "tracker_count"
                    })
            };
        }
        let assignments = estimator.parts_status();
        let trackers = self
            .trackers
            .into_iter()
            .map(|(dev, tracker)| {
                let status = estimator.prior_status(dev);
                let state = match status.state {
                    PriorState::Accepted => "used",
                    PriorState::Rejected => "rejected",
                    PriorState::Checking => "checking",
                    PriorState::Absent => "absent",
                };
                let part = if assignments.torso == Some(dev) {
                    Some("torso")
                } else if assignments.left == Some(dev) {
                    Some("left")
                } else if assignments.right == Some(dev) {
                    Some("right")
                } else {
                    None
                };
                TrackerPrior {
                    tracker,
                    part,
                    state,
                    r_p_cm: Cm((status.state == PriorState::Rejected)
                        .then_some(status.error_m)
                        .flatten()),
                }
            })
            .collect();
        NightParts {
            epochs: self.epochs,
            changes: assignments.changes,
            trackers,
        }
    }
}
