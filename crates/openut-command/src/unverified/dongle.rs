//! Report assembly for trial tracker commands and dongle pairing.

use openut_dongle::decode::{Decoder, DongleEvent, SlotStatus};

use crate::{Report, TrackerAddress};

use super::AssemblyError;

const SLOT_COUNT: usize = 5;

/// The slots without a pairing record in a decoded DC-04 reply.
///
/// ```compile_fail
/// let _ = openut_command::EmptyPairingSlots([true; 5]);
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EmptyPairingSlots([bool; SLOT_COUNT]);

impl EmptyPairingSlots {
    /// Parses the known RF-status format. An invalid or unrelated reply yields `None`.
    pub fn from_status_reply(bytes: &[u8]) -> Option<Self> {
        let DongleEvent::RfStatus { slots } = Decoder::default().decode(bytes) else {
            return None;
        };
        Some(Self::from_statuses(slots.map(Some)))
    }

    /// Build from decoded RF status. A missing observation cannot authorize a slot.
    pub fn from_statuses(slots: [Option<SlotStatus>; SLOT_COUNT]) -> Self {
        const PAIRED_FLAG: u8 = 1 << 1;
        Self(slots.map(|slot| slot.is_some_and(|slot| slot.flags & PAIRED_FLAG == 0)))
    }
}

/// Recorded slots eligible for the one-shot startup wake sequence.
///
/// A slot must have a decoded pairing record, must not be accepting pairing,
/// and must not be excluded by the runtime's connection or unpair state.
///
/// ```compile_fail
/// let _ = openut_command::RecordedPairingSlots([true; 5]);
/// ```
///
/// Wake and user-pairing permissions cannot be interchanged.
///
/// ```compile_fail
/// let slots = openut_command::EmptyPairingSlots::from_statuses([None; 5]);
/// let _ = openut_command::wake_recorded_slots(&slots);
/// ```
///
/// ```compile_fail
/// let slots = openut_command::RecordedPairingSlots::from_statuses([None; 5], [false; 5]);
/// let _ = openut_command::close_pairing(&slots);
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordedPairingSlots([bool; SLOT_COUNT]);

impl RecordedPairingSlots {
    pub fn from_statuses(
        slots: [Option<SlotStatus>; SLOT_COUNT],
        excluded: [bool; SLOT_COUNT],
    ) -> Self {
        const PAIRED_FLAG: u8 = 1 << 1;
        const ACCEPTING_FLAG: u8 = 1 << 2;
        Self(std::array::from_fn(|index| {
            !excluded[index]
                && slots[index].is_some_and(|slot| {
                    slot.flags & PAIRED_FLAG != 0 && slot.flags & ACCEPTING_FLAG == 0
                })
        }))
    }

    pub const fn selected(self) -> [bool; SLOT_COUNT] {
        self.0
    }
}

/// The zero-based index of a single dongle slot.
///
/// ```compile_fail
/// let _ = openut_command::PairingSlot(5);
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PairingSlot(u8);

impl PairingSlot {
    pub const fn new(index: u8) -> Option<Self> {
        if (index as usize) < SLOT_COUNT {
            Some(Self(index))
        } else {
            None
        }
    }
}

/// DC-04: query the dongle's five pairing slots during a user pairing action.
pub fn query_pairing_slots() -> Report {
    assemble_slot_query()
}

/// DC-04w: query slots once during the startup wake sequence.
pub fn query_wake_slots() -> Report {
    assemble_slot_query()
}

fn assemble_slot_query() -> Report {
    let mut bytes = [0; 64];
    bytes[..2].copy_from_slice(&[0x1e, 1]);
    Report::from_encoded(bytes)
}

/// DC-03w: wake only the eligible recorded slots. An empty mask sends nothing.
pub fn wake_recorded_slots(slots: &RecordedPairingSlots) -> Option<Report> {
    slots
        .0
        .contains(&true)
        .then(|| assemble_slot_command(SlotAction::Close, slots.0))
}

/// DC-03p: wake the one slot whose connection announced power-off or reset.
///
/// The runtime supplies the slot from the departing connection, and revalidates
/// its connection generation before transport. A multi-slot wake permission
/// cannot authorize this command.
///
/// ```compile_fail
/// let slots = openut_command::RecordedPairingSlots::from_statuses([None; 5], [false; 5]);
/// let _ = openut_command::wake_departing_slot(&slots);
/// ```
///
/// ```compile_fail
/// let slot = openut_command::PairingSlot::new(0).unwrap();
/// let _ = openut_command::wake_departing_slot([slot, slot]);
/// ```
pub fn wake_departing_slot(slot: PairingSlot) -> Report {
    let mut selected = [false; SLOT_COUNT];
    selected[usize::from(slot.0)] = true;
    assemble_slot_command(SlotAction::Close, selected)
}

/// DC-03a: start accepting pairing on the empty slots. Returns `None` if all are paired.
pub fn open_pairing(slots: &EmptyPairingSlots) -> Option<Report> {
    assemble_admission(SlotAction::Open, slots)
}

/// DC-03c: stop accepting pairing on the empty slots. Returns `None` if all are paired.
pub fn close_pairing(slots: &EmptyPairingSlots) -> Option<Report> {
    assemble_admission(SlotAction::Close, slots)
}

/// DC-03e: remove the pairing record for one slot selected by the user.
pub fn unpair_slot(slot: PairingSlot) -> Report {
    let mut selected = [false; SLOT_COUNT];
    selected[usize::from(slot.0)] = true;
    assemble_slot_command(SlotAction::Unpair, selected)
}

enum SlotAction {
    Open = 0,
    Close = 2,
    Unpair = 6,
}

fn assemble_admission(action: SlotAction, slots: &EmptyPairingSlots) -> Option<Report> {
    slots
        .0
        .contains(&true)
        .then(|| assemble_slot_command(action, slots.0))
}

fn assemble_slot_command(action: SlotAction, selected: [bool; SLOT_COUNT]) -> Report {
    let mut bytes = [0; 64];
    bytes[..4].copy_from_slice(&[0x1d, 9, action as u8, 1]);
    bytes[4..9].copy_from_slice(&selected.map(u8::from));
    Report::from_encoded(bytes)
}

pub(super) fn assemble_text_report(
    target: TrackerAddress,
    prefix: &str,
    value: &str,
) -> Result<Report, AssemblyError> {
    const HEADER_LEN: usize = 12;
    let payload_len = prefix.len() + value.len();
    if payload_len > 15 {
        return Err(AssemblyError::TextTooLong);
    }
    if !value.bytes().all(|byte| (b' '..=b'~').contains(&byte)) {
        return Err(AssemblyError::NonPrintableAscii);
    }

    let mut bytes = [0; 64];
    let frame_len = HEADER_LEN + payload_len;
    bytes[..4].copy_from_slice(&[0x18, frame_len as u8, 0x03, 0x23]);
    bytes[4..9].copy_from_slice(&target.wire_bytes());
    bytes[10] = 1;
    bytes[11] = payload_len as u8;
    let value_start = HEADER_LEN + prefix.len();
    bytes[HEADER_LEN..value_start].copy_from_slice(prefix.as_bytes());
    bytes[value_start..frame_len].copy_from_slice(value.as_bytes());
    Ok(Report::from_encoded(bytes))
}
