#![cfg(feature = "unverified-commands")]

use openut_command::{
    EmptyPairingSlots, PairingSlot, Report, close_pairing, open_pairing, query_pairing_slots,
    unpair_slot,
};
use openut_dongle::decode::{Decoder, DongleEvent};

const SLOT_STATUS: [(u8, u16, u8); 5] = [
    (3, 0x0102, 0b000_0101),
    (5, 0x0304, 0b100_0010),
    (8, 0x0506, 0b001_1010),
    (6, 0x0708, 0b010_0000),
    (5, 0x090a, 0b000_0010),
];

fn status_reply(slots: [(u8, u16, u8); 5]) -> [u8; 29] {
    let mut bytes = [0; 29];
    bytes[..2].copy_from_slice(&[0x1e, 29]);
    let (records, _) = bytes[9..].as_chunks_mut::<4>();
    for (record, (status, timeout, flags)) in records.iter_mut().zip(slots) {
        let [low, high] = timeout.to_le_bytes();
        *record = [status, low, high, flags];
    }
    bytes
}

fn assert_wire_bytes(report: &Report, frame: &[u8]) {
    let mut expected = [0; 64];
    expected[..frame.len()].copy_from_slice(frame);
    assert_eq!(report.as_bytes_for_transport(), &expected);
}

#[test]
fn queries_and_opens_or_closes_only_slots_without_a_pairing_record() {
    assert_wire_bytes(&query_pairing_slots(), &[0x1e, 1]);

    let reply = status_reply(SLOT_STATUS);
    let slots = EmptyPairingSlots::from_status_reply(&reply).expect("five decoded slots");
    let open = open_pairing(&slots).expect("two unpaired slots");
    let close = close_pairing(&slots).expect("two unpaired slots");
    assert_wire_bytes(&open, &[0x1d, 9, 0, 1, 1, 0, 0, 1, 0]);
    assert_wire_bytes(&close, &[0x1d, 9, 2, 1, 1, 0, 0, 1, 0]);
}

#[test]
fn does_not_open_or_close_when_every_slot_has_a_pairing_record() {
    let reply = status_reply(
        SLOT_STATUS.map(|(status, timeout, flags)| (status, timeout, flags | 0b000_0010)),
    );
    let slots = EmptyPairingSlots::from_status_reply(&reply).expect("five decoded slots");
    assert!(open_pairing(&slots).is_none());
    assert!(close_pairing(&slots).is_none());
}

#[test]
fn unpairs_exactly_one_valid_slot() {
    for index in 0..5 {
        let slot = PairingSlot::new(index).expect("valid slot index");
        let mut expected = [0x1d, 9, 6, 1, 0, 0, 0, 0, 0];
        expected[4 + usize::from(index)] = 1;
        assert_wire_bytes(&unpair_slot(slot), &expected);
    }
    for index in 5..=u8::MAX {
        assert!(PairingSlot::new(index).is_none(), "slot {index}");
    }
}

#[test]
fn decodes_the_documented_statuses_and_flags() {
    let reply = status_reply(SLOT_STATUS);
    let DongleEvent::RfStatus { slots } = Decoder::default().decode(&reply) else {
        panic!("expected an RF status reply");
    };
    assert_eq!(
        slots.map(|slot| (slot.status, slot.timeout_ms, slot.flags)),
        SLOT_STATUS,
    );
}

#[test]
fn rejects_short_or_wrong_status_replies() {
    let mut reply = status_reply(SLOT_STATUS);
    for len in 0..reply.len() {
        assert!(EmptyPairingSlots::from_status_reply(&reply[..len]).is_none());
    }
    for declared in [28, 30] {
        reply[1] = declared;
        assert!(EmptyPairingSlots::from_status_reply(&reply).is_none());
    }
    reply[..2].copy_from_slice(&[0x1d, 29]);
    assert!(EmptyPairingSlots::from_status_reply(&reply).is_none());
}
