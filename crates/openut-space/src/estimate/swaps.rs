//! Counts changes between the ridge model and the per-reference joint models
//! within one loss. Offline evaluation and the runtime log share this rule.

use std::collections::BTreeMap;

use super::{Event, EventKind, ReferenceId};

/// Coordinate-free counts for one tracker's current loss.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModelSwaps {
    /// `switch` events, including changes of ridge subset and of reference.
    pub switches: u64,
    /// Changes of model kind. Leaving the ridge model and returning counts two.
    pub model_swaps: u64,
    /// Largest offset among the changes of model kind; `None` without a change.
    pub swap_mm: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Loss {
    counts: ModelSwaps,
    /// Whether the last selected model was the ridge; `None` before the first.
    ridge: Option<bool>,
}

/// Follows each tracker's estimator events in time order. Events of different
/// trackers may be interleaved.
#[derive(Clone, Debug, Default)]
pub struct ModelSwapCounter {
    losses: BTreeMap<u32, Loss>,
    total: u64,
}

impl ModelSwapCounter {
    pub fn observe(&mut self, event: &Event) {
        match event.kind {
            EventKind::Start | EventKind::Resume | EventKind::Switch | EventKind::Runaway => {
                let loss = self.losses.entry(event.dev).or_default();
                if event.kind == EventKind::Switch {
                    loss.counts.switches = loss.counts.switches.saturating_add(1);
                }
                // A runaway stop without a usable model selects nothing.
                let Some(reference) = event.reference else {
                    return;
                };
                let ridge = reference == ReferenceId::Ridge;
                if loss.ridge.replace(ridge).is_some_and(|last| last != ridge) {
                    loss.counts.model_swaps = loss.counts.model_swaps.saturating_add(1);
                    loss.counts.swap_mm = loss.counts.swap_mm.max(Some(event.offset_mm));
                    self.total = self.total.saturating_add(1);
                }
            }
            EventKind::Recover | EventKind::Tracked => {
                self.losses.remove(&event.dev);
            }
            // A reset naming a reference discards one learned model only.
            EventKind::Reset if event.reference.is_none() => {
                self.losses.remove(&event.dev);
            }
            EventKind::Reset | EventKind::Hold => {}
        }
    }

    /// Counts since the tracker's current loss began, or zero outside a loss.
    pub fn loss(&self, dev: u32) -> ModelSwaps {
        self.losses
            .get(&dev)
            .map_or_else(ModelSwaps::default, |loss| loss.counts)
    }

    /// Changes of model kind over all trackers and losses observed so far.
    pub fn total(&self) -> u64 {
        self.total
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::estimate::Reason;

    const HMD: Option<ReferenceId> = Some(ReferenceId::Hmd);
    const LEFT: Option<ReferenceId> = Some(ReferenceId::Left);
    const RIDGE: Option<ReferenceId> = Some(ReferenceId::Ridge);

    fn event(dev: u32, kind: EventKind, reference: Option<ReferenceId>, offset_mm: u64) -> Event {
        Event {
            at_us: 0,
            dev,
            kind,
            reference,
            score_mm: None,
            offset_mm,
            reason: None,
        }
    }

    fn observe(counter: &mut ModelSwapCounter, events: &[(EventKind, Option<ReferenceId>, u64)]) {
        for &(kind, reference, offset_mm) in events {
            counter.observe(&event(7, kind, reference, offset_mm));
        }
    }

    /// The sequence and counts given in the acceptance criteria of LE-24.
    const LOSS: [(EventKind, Option<ReferenceId>, u64); 6] = [
        (EventKind::Start, HMD, 900),
        (EventKind::Switch, RIDGE, 120),
        (EventKind::Switch, HMD, 350),
        (EventKind::Hold, None, 0),
        (EventKind::Resume, RIDGE, 80),
        (EventKind::Switch, RIDGE, 700),
    ];
    const COUNTS: ModelSwaps = ModelSwaps {
        switches: 3,
        model_swaps: 3,
        // Neither the first selection (900) nor the subset change (700) counts.
        swap_mm: Some(350),
    };

    #[test]
    fn kinds_are_compared_across_holds_and_subset_changes() {
        let mut counter = ModelSwapCounter::default();
        observe(&mut counter, &LOSS);
        assert_eq!(counter.loss(7), COUNTS);
        assert_eq!(counter.total(), 3);
    }

    #[test]
    fn changing_between_references_is_only_a_switch() {
        let mut counter = ModelSwapCounter::default();
        observe(
            &mut counter,
            &[
                (EventKind::Start, HMD, 10),
                (EventKind::Switch, LEFT, 900),
                (EventKind::Switch, Some(ReferenceId::Tracker(1)), 800),
                (EventKind::Switch, Some(ReferenceId::Vr(3)), 700),
            ],
        );
        assert_eq!(
            counter.loss(7),
            ModelSwaps {
                switches: 3,
                model_swaps: 0,
                swap_mm: None,
            }
        );
    }

    #[test]
    fn recovery_tracking_and_a_tracker_reset_start_the_next_loss_from_zero() {
        for end in [EventKind::Recover, EventKind::Tracked, EventKind::Reset] {
            // Recovery may name the model that was in use; a reset may not.
            for reference in [None, RIDGE] {
                if end == EventKind::Reset && reference.is_some() {
                    continue;
                }
                let mut counter = ModelSwapCounter::default();
                observe(&mut counter, &LOSS);
                observe(&mut counter, &[(end, reference, 600)]);
                assert_eq!(counter.loss(7), ModelSwaps::default(), "{end:?}");
                // The last model was the ridge. Starting with another kind is
                // not a change within this new loss.
                observe(&mut counter, &[(EventKind::Start, HMD, 500)]);
                assert_eq!(counter.loss(7), ModelSwaps::default(), "{end:?}");
                assert_eq!(counter.total(), 3, "{end:?}");
                observe(&mut counter, &[(EventKind::Switch, RIDGE, 40)]);
                assert_eq!(
                    counter.loss(7),
                    ModelSwaps {
                        switches: 1,
                        model_swaps: 1,
                        swap_mm: Some(40),
                    },
                    "{end:?}"
                );
                assert_eq!(counter.total(), 4, "{end:?}");
            }
        }
    }

    #[test]
    fn a_reset_of_one_reference_keeps_the_sequence() {
        let mut counter = ModelSwapCounter::default();
        observe(&mut counter, &LOSS);
        observe(
            &mut counter,
            &[(EventKind::Reset, HMD, 0), (EventKind::Reset, RIDGE, 0)],
        );
        assert_eq!(counter.loss(7), COUNTS);
        observe(&mut counter, &[(EventKind::Switch, LEFT, 360)]);
        assert_eq!(counter.loss(7).model_swaps, 4);
        assert_eq!(counter.loss(7).swap_mm, Some(360));
    }

    #[test]
    fn a_runaway_stop_continues_into_the_loss_that_follows_it() {
        let mut counter = ModelSwapCounter::default();
        observe(
            &mut counter,
            &[
                (EventKind::Runaway, RIDGE, 3_000),
                (EventKind::Start, RIDGE, 200),
            ],
        );
        assert_eq!(counter.loss(7), ModelSwaps::default());
        observe(&mut counter, &[(EventKind::Switch, HMD, 50)]);
        assert_eq!(counter.loss(7).model_swaps, 1);

        // Without a usable model, the stop has no kind to compare with.
        let mut counter = ModelSwapCounter::default();
        observe(
            &mut counter,
            &[
                (EventKind::Runaway, None, 0),
                (EventKind::Switch, HMD, 30),
                (EventKind::Start, HMD, 20),
            ],
        );
        assert_eq!(
            counter.loss(7),
            ModelSwaps {
                switches: 1,
                model_swaps: 0,
                swap_mm: None,
            }
        );
    }

    #[test]
    fn a_change_without_an_offset_is_reported_as_zero_instead_of_missing() {
        let mut counter = ModelSwapCounter::default();
        observe(
            &mut counter,
            &[(EventKind::Start, HMD, 9), (EventKind::Switch, RIDGE, 0)],
        );
        assert_eq!(counter.loss(7).swap_mm, Some(0));
    }

    #[test]
    fn interleaved_trackers_are_counted_separately_and_the_total_never_drops() {
        let mut counter = ModelSwapCounter::default();
        let other = [
            (EventKind::Resume, RIDGE, 5),
            (EventKind::Hold, None, 0),
            (EventKind::Resume, RIDGE, 6),
            (EventKind::Switch, LEFT, 990),
            (EventKind::Hold, None, 0),
            (EventKind::Hold, None, 0),
        ];
        for (&(kind, reference, offset), (kind2, reference2, offset2)) in LOSS.iter().zip(other) {
            counter.observe(&event(7, kind, reference, offset));
            counter.observe(&event(8, kind2, reference2, offset2));
        }
        assert_eq!(counter.loss(7), COUNTS);
        assert_eq!(
            counter.loss(8),
            ModelSwaps {
                switches: 1,
                model_swaps: 1,
                swap_mm: Some(990),
            }
        );
        assert_eq!(counter.total(), 4);
        counter.observe(&Event {
            reason: Some(Reason::Reconnect),
            ..event(7, EventKind::Reset, None, 0)
        });
        assert_eq!(counter.loss(7), ModelSwaps::default());
        assert_eq!(counter.loss(8).model_swaps, 1);
        assert_eq!(counter.total(), 4);
        assert_eq!(counter.loss(9), ModelSwaps::default());
    }
}
