//! Admission rules for explicit user operations; transport validity remains separate.

use crate::Slot;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    Pair,
    Unpair(Slot),
    Setup,
    Power(Slot),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopReason {
    HubAppeared,
    CaptureOverflow,
    DongleRemoved,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Conflict {
    Pairing,
    Setup,
    Power,
    Unpair,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockReason {
    HubRunning,
    Stopped(StopReason),
    DongleMissing,
    OutsideScope,
    NoTrackers,
    AttachedTrackers,
    Conflict(Conflict),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Decision {
    Allow,
    Ignore,
    Block(BlockReason),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Scope {
    pub pairing: bool,
    pub setup: bool,
    pub power: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Gate {
    pub scope: Scope,
    pub hub_running: bool,
    pub stopped: Option<StopReason>,
    pub dongle_present: bool,
    pub has_trackers: bool,
    pub has_attached: bool,
}

impl Gate {
    fn preflight(self, permitted: bool) -> Result<(), BlockReason> {
        // A live Hub takes priority, retaining the restart instruction after a latch.
        if self.hub_running {
            return Err(if self.stopped.is_some() {
                BlockReason::Stopped(StopReason::HubAppeared)
            } else {
                BlockReason::HubRunning
            });
        }
        if let Some(reason) = self.stopped {
            return Err(BlockReason::Stopped(reason));
        }
        if !self.dongle_present {
            return Err(BlockReason::DongleMissing);
        }
        if !permitted {
            return Err(BlockReason::OutsideScope);
        }
        Ok(())
    }
}

/// A snapshot, not another operation state machine. Refresh it before each action.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Operations {
    pub pairing: bool,
    pub setup: bool,
    pub power: [bool; Slot::COUNT],
    pub unpair: [bool; Slot::COUNT],
}

impl Operations {
    pub fn decide(&self, operation: Operation, gate: Gate) -> Decision {
        let permitted = match operation {
            Operation::Pair | Operation::Unpair(_) => gate.scope.pairing,
            Operation::Setup => gate.scope.setup,
            Operation::Power(_) => gate.scope.power,
        };
        if let Err(reason) = gate.preflight(permitted) {
            return Decision::Block(reason);
        }
        let conflict = match operation {
            Operation::Pair => {
                if self.pairing {
                    return Decision::Ignore;
                }
                if self.setup {
                    Some(Conflict::Setup)
                } else if self.unpair.contains(&true) {
                    Some(Conflict::Unpair)
                } else {
                    None
                }
            }
            Operation::Unpair(slot) => {
                if self.unpair[slot.index()] {
                    return Decision::Ignore;
                }
                if self.setup {
                    Some(Conflict::Setup)
                } else if self.power[slot.index()] {
                    Some(Conflict::Power)
                } else {
                    None
                }
            }
            Operation::Setup => {
                if self.setup {
                    return Decision::Ignore;
                }
                if self.pairing {
                    Some(Conflict::Pairing)
                } else if self.power.contains(&true) {
                    Some(Conflict::Power)
                } else if self.unpair.contains(&true) {
                    Some(Conflict::Unpair)
                } else {
                    if gate.has_attached {
                        return Decision::Block(BlockReason::AttachedTrackers);
                    }
                    if !gate.has_trackers {
                        return Decision::Block(BlockReason::NoTrackers);
                    }
                    None
                }
            }
            Operation::Power(slot) => {
                if self.power[slot.index()] {
                    return Decision::Ignore;
                }
                self.power_conflict()
                    .or_else(|| self.unpair[slot.index()].then_some(Conflict::Unpair))
            }
        };
        conflict.map_or(Decision::Allow, |conflict| {
            Decision::Block(BlockReason::Conflict(conflict))
        })
    }

    /// Bulk power keeps the existing transport order, omitting occupied slots.
    pub fn power_targets(&self, gate: Gate) -> Result<[bool; Slot::COUNT], BlockReason> {
        gate.preflight(gate.scope.power)?;
        if let Some(conflict) = self.power_conflict() {
            return Err(BlockReason::Conflict(conflict));
        }
        Ok(std::array::from_fn(|index| {
            !self.power[index] && !self.unpair[index]
        }))
    }

    fn power_conflict(&self) -> Option<Conflict> {
        if self.pairing {
            Some(Conflict::Pairing)
        } else {
            self.setup.then_some(Conflict::Setup)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate() -> Gate {
        Gate {
            scope: Scope {
                pairing: true,
                setup: true,
                power: true,
            },
            dongle_present: true,
            has_trackers: true,
            ..Gate::default()
        }
    }

    fn slot(index: u8) -> Slot {
        Slot::new(index).unwrap()
    }

    #[test]
    fn admission_matches_the_documented_matrix_and_slot_boundaries() {
        use Conflict::{Pairing, Power, Setup, Unpair};
        use Decision::{Allow, Ignore};
        let blocked = |reason| Decision::Block(BlockReason::Conflict(reason));
        let mut states = [Operations::default(); 6];
        states[0].pairing = true;
        states[1].setup = true;
        states[2].power[0] = true;
        states[3].power[4] = true;
        states[4].unpair[0] = true;
        states[5].unpair[4] = true;
        let rows = [
            (
                Operation::Pair,
                [
                    Ignore,
                    blocked(Setup),
                    Allow,
                    Allow,
                    blocked(Unpair),
                    blocked(Unpair),
                ],
            ),
            (
                Operation::Unpair(slot(0)),
                [Allow, blocked(Setup), blocked(Power), Allow, Ignore, Allow],
            ),
            (
                Operation::Setup,
                [
                    blocked(Pairing),
                    Ignore,
                    blocked(Power),
                    blocked(Power),
                    blocked(Unpair),
                    blocked(Unpair),
                ],
            ),
            (
                Operation::Power(slot(0)),
                [
                    blocked(Pairing),
                    blocked(Setup),
                    Ignore,
                    Allow,
                    blocked(Unpair),
                    Allow,
                ],
            ),
        ];
        for (operation, expected) in rows {
            assert_eq!(Operations::default().decide(operation, gate()), Allow);
            for (state, expected) in states.iter().zip(expected) {
                assert_eq!(
                    state.decide(operation, gate()),
                    expected,
                    "{operation:?}, {state:?}"
                );
            }
        }
    }

    #[test]
    fn live_hub_latched_stop_dongle_and_scope_have_one_priority_for_every_operation() {
        for operation in [
            Operation::Pair,
            Operation::Unpair(slot(0)),
            Operation::Setup,
            Operation::Power(slot(0)),
        ] {
            let state = Operations {
                pairing: true,
                setup: true,
                power: [true; Slot::COUNT],
                unpair: [true; Slot::COUNT],
            };
            let mut conditions = Gate {
                hub_running: true,
                stopped: Some(StopReason::CaptureOverflow),
                ..Gate::default()
            };
            assert_eq!(
                state.decide(operation, conditions),
                Decision::Block(BlockReason::Stopped(StopReason::HubAppeared))
            );
            conditions.hub_running = false;
            for reason in [
                StopReason::CaptureOverflow,
                StopReason::HubAppeared,
                StopReason::DongleRemoved,
            ] {
                conditions.stopped = Some(reason);
                assert_eq!(
                    state.decide(operation, conditions),
                    Decision::Block(BlockReason::Stopped(reason))
                );
                conditions.dongle_present = true;
                assert_eq!(
                    state.decide(operation, conditions),
                    Decision::Block(BlockReason::Stopped(reason))
                );
            }
            conditions.stopped = None;
            conditions.dongle_present = false;
            assert_eq!(
                state.decide(operation, conditions),
                Decision::Block(BlockReason::DongleMissing)
            );
            conditions.dongle_present = true;
            assert_eq!(
                state.decide(operation, conditions),
                Decision::Block(BlockReason::OutsideScope)
            );
            conditions.hub_running = true;
            assert_eq!(
                state.decide(operation, conditions),
                Decision::Block(BlockReason::HubRunning)
            );
        }
    }

    #[test]
    fn bulk_power_excludes_only_busy_and_unpairing_slots_without_bypassing_global_reasons() {
        let state = Operations {
            power: [false, true, false, false, false],
            unpair: [false, false, false, true, false],
            ..Operations::default()
        };
        assert_eq!(
            state.power_targets(gate()),
            Ok([true, false, true, false, true])
        );
        assert_eq!(
            Operations {
                pairing: true,
                ..state
            }
            .power_targets(gate()),
            Err(BlockReason::Conflict(Conflict::Pairing))
        );
        assert_eq!(
            Operations {
                setup: true,
                ..state
            }
            .power_targets(gate()),
            Err(BlockReason::Conflict(Conflict::Setup))
        );
        assert_eq!(
            state.power_targets(Gate {
                stopped: Some(StopReason::CaptureOverflow),
                ..gate()
            }),
            Err(BlockReason::Stopped(StopReason::CaptureOverflow))
        );
    }

    #[test]
    fn only_setup_uses_tracker_readiness_and_attached_connections() {
        let state = Operations::default();
        let conditions = Gate {
            has_trackers: false,
            has_attached: true,
            ..gate()
        };
        assert_eq!(
            state.decide(Operation::Setup, conditions),
            Decision::Block(BlockReason::AttachedTrackers)
        );
        assert_eq!(
            state.decide(
                Operation::Setup,
                Gate {
                    has_attached: false,
                    ..conditions
                }
            ),
            Decision::Block(BlockReason::NoTrackers)
        );
        for operation in [
            Operation::Pair,
            Operation::Unpair(slot(0)),
            Operation::Power(slot(0)),
        ] {
            assert_eq!(state.decide(operation, conditions), Decision::Allow);
        }
    }
}
