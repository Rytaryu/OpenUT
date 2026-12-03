#![cfg(feature = "unverified-commands")]

use openut_command::{
    EmptyPairingSlots, RecordedPairingSlots, Report, close_pairing, query_wake_slots,
    wake_recorded_slots,
};
use openut_dongle::decode::{Decoder, DongleEvent, SlotStatus};

fn status(flags: u8, state: u8, timeout_ms: u16) -> Option<SlotStatus> {
    Some(SlotStatus {
        status: state,
        timeout_ms,
        flags,
    })
}

fn assert_frame(report: &Report, frame: &[u8]) {
    let mut expected = [0; 64];
    expected[..frame.len()].copy_from_slice(frame);
    assert_eq!(report.as_bytes_for_transport(), &expected);
}

#[test]
fn startup_query_and_recorded_slot_wake_match_all_64_bytes() {
    assert_frame(&query_wake_slots(), &[0x1e, 1]);
    let mut reply = [0; 29];
    reply[..2].copy_from_slice(&[0x1e, 29]);
    for (index, flags) in [0x01, 0x33, 0x33, 0x33, 0x01].into_iter().enumerate() {
        reply[9 + index * 4..13 + index * 4].copy_from_slice(&[
            if flags == 0x33 { 8 } else { 3 },
            0,
            0,
            flags,
        ]);
    }
    let DongleEvent::RfStatus { slots } = Decoder::default().decode(&reply) else {
        panic!("synthetic status reply");
    };
    let recorded = RecordedPairingSlots::from_statuses(slots.map(Some), [false; 5]);
    assert_eq!(recorded.selected(), [false, true, true, true, false]);
    assert_frame(
        &wake_recorded_slots(&recorded).expect("three recorded slots"),
        &[0x1d, 9, 2, 1, 0, 1, 1, 1, 0],
    );

    // Identical behavior bytes do not share pairing admission permissions.
    let empty = EmptyPairingSlots::from_statuses(slots.map(Some));
    assert_frame(
        &close_pairing(&empty).expect("two empty slots"),
        &[0x1d, 9, 2, 1, 1, 0, 0, 0, 1],
    );
}

#[test]
fn wake_requires_a_record_and_excludes_connected_unpairing_and_accepting_slots() {
    let observations = [
        status(2, 8, 0),
        status(2, 8, 0),
        status(2, 8, 0),
        status(6, 5, 0),
        None,
    ];
    // The runtime combines connection and in-flight user-unpair exclusions.
    let selected =
        RecordedPairingSlots::from_statuses(observations, [true, false, true, false, false]);
    assert_eq!(selected.selected(), [false, true, false, false, false]);
    assert_frame(
        &wake_recorded_slots(&selected).expect("one eligible slot"),
        &[0x1d, 9, 2, 1, 0, 1, 0, 0, 0],
    );
    let all_excluded = RecordedPairingSlots::from_statuses(observations, [true; 5]);
    assert!(wake_recorded_slots(&all_excluded).is_none());
    let no_records = RecordedPairingSlots::from_statuses([status(1, 3, 0); 5], [false; 5]);
    assert!(wake_recorded_slots(&no_records).is_none());
    let missing = RecordedPairingSlots::from_statuses([None; 5], [false; 5]);
    assert!(wake_recorded_slots(&missing).is_none());
}

#[test]
fn only_record_and_admission_flags_affect_wake_eligibility() {
    for flags in 0..=u8::MAX {
        for state in [3, 5, 8, 0x40, u8::MAX] {
            for timeout in [0, 50, u16::MAX] {
                let slots = RecordedPairingSlots::from_statuses(
                    [status(flags, state, timeout); 5],
                    [false; 5],
                );
                let eligible = flags & 2 != 0 && flags & 4 == 0;
                assert_eq!(slots.selected(), [eligible; 5]);
                assert_eq!(wake_recorded_slots(&slots).is_some(), eligible);
            }
        }
    }
}
