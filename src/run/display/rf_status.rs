//! Deduplicates passive RF slot observations without retaining tracker identities.

use std::fmt;

use openut_dongle::decode::SlotStatus;
use openut_runtime::Slot;

#[derive(Default)]
pub(super) struct RfStatusChanges {
    previous: Option<[SlotStatus; Slot::COUNT]>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::run) struct RfStatusLog {
    at_ms: u64,
    slot: usize,
    state: u8,
    flags: u8,
}

impl RfStatusChanges {
    pub fn observe(&mut self, at_ms: u64, slots: [SlotStatus; Slot::COUNT]) -> Vec<RfStatusLog> {
        let logs = slots
            .iter()
            .enumerate()
            .filter_map(|(slot, status)| {
                let changed = self.previous.as_ref().is_none_or(|previous| {
                    previous[slot].status != status.status || previous[slot].flags != status.flags
                });
                changed.then_some(RfStatusLog {
                    at_ms,
                    slot,
                    state: status.status,
                    flags: status.flags,
                })
            })
            .collect();
        self.previous = Some(slots);
        logs
    }
}

impl fmt::Display for RfStatusLog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ms 枠 {} の状態 state={} flags=0x{:02x}",
            self.at_ms, self.slot, self.state, self.flags
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_observation_and_changes_are_per_slot_and_timeout_is_not_a_change() {
        let mut changes = RfStatusChanges::default();
        let mut slots = [SlotStatus {
            status: 3,
            timeout_ms: 0,
            flags: 0x01,
        }; Slot::COUNT];
        assert_eq!(changes.observe(0, slots).len(), Slot::COUNT);
        slots[0].timeout_ms = u16::MAX;
        assert!(changes.observe(1, slots).is_empty());
        slots[0].status = 8;
        slots[4].flags = u8::MAX;
        let logs = changes.observe(u64::MAX, slots);
        assert_eq!(logs.len(), 2);
        assert_eq!(logs[0].slot, 0);
        assert_eq!(logs[1].slot, 4);
        assert_eq!(
            logs[1].to_string(),
            format!("{} ms 枠 4 の状態 state=3 flags=0xff", u64::MAX)
        );
        assert!(changes.observe(0, slots).is_empty());
    }
}
