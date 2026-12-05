#![cfg(feature = "unverified-commands")]

use openut_command::{
    CommandId, EmptyPairingSlots, PairingSlot, close_pairing, open_pairing, query_pairing_slots,
    unpair_slot,
};
use openut_dongle::decode::{Decoder, DongleEvent};
use openut_runtime::SendOutcome;
use openut_runtime::pairing::{Pairing, PairingAction, PairingInput, PairingOutput, PairingSend};

fn intent(pairing: &mut Pairing, at_ms: u64, input: PairingInput, id: CommandId) -> PairingSend {
    let output = pairing.apply(at_ms, input, Ok(()));
    let [PairingOutput::Send(send)] = output.as_slice() else {
        panic!("expected one {id:?} intent");
    };
    assert_eq!(send.id, id);
    *send
}

fn sent(pairing: &mut Pairing, at_ms: u64, send: PairingSend) {
    assert!(
        pairing
            .apply(
                at_ms,
                PairingInput::SendOutcome {
                    send,
                    outcome: SendOutcome::Sent,
                },
                Ok(()),
            )
            .is_empty()
    );
}

#[test]
fn pairing_intents_match_the_trial_command_builders() {
    let mut pairing = Pairing::new(Default::default());
    let mut reply = [0; 29];
    reply[..2].copy_from_slice(&[0x1e, 29]);
    let (records, _) = reply[9..].as_chunks_mut::<4>();
    records.copy_from_slice(&[
        [3, 0, 0, 0],
        [5, 0, 0, 2],
        [5, 0, 0, 2],
        [3, 0, 0, 0],
        [5, 0, 0, 2],
    ]);
    let DongleEvent::RfStatus { slots } = Decoder::default().decode(&reply) else {
        panic!("expected an RF status reply");
    };
    let empty = EmptyPairingSlots::from_status_reply(&reply).unwrap();

    let open_query = intent(
        &mut pairing,
        0,
        PairingInput::Action(PairingAction::Open),
        CommandId::Dc04,
    );
    assert_eq!(
        &query_pairing_slots().as_bytes_for_transport()[..2],
        &[0x1e, 1]
    );
    sent(&mut pairing, 1, open_query);
    let open = intent(
        &mut pairing,
        2,
        PairingInput::QueryReply {
            seq: open_query.seq,
            slots,
        },
        CommandId::Dc03a,
    );
    assert_eq!(
        open.slots.map(u8::from),
        open_pairing(&empty).unwrap().as_bytes_for_transport()[4..9]
    );
    sent(&mut pairing, 3, open);

    let close_query = intent(
        &mut pairing,
        4,
        PairingInput::Action(PairingAction::Close),
        CommandId::Dc04,
    );
    sent(&mut pairing, 5, close_query);
    let close = intent(
        &mut pairing,
        6,
        PairingInput::QueryReply {
            seq: close_query.seq,
            slots,
        },
        CommandId::Dc03c,
    );
    assert_eq!(
        close.slots.map(u8::from),
        close_pairing(&empty).unwrap().as_bytes_for_transport()[4..9]
    );
    sent(&mut pairing, 7, close);

    // A full set of registration records exposes offline cleanup in the dialog.
    let mut full = slots;
    for record in &mut full {
        record.flags |= 2;
    }
    assert!(
        pairing
            .apply(8, PairingInput::Slots(full), Ok(()))
            .is_empty()
    );
    let unpair = pairing
        .view()
        .offline
        .iter()
        .find(|record| record.slot.number() == 2)
        .unwrap()
        .unpair_action()
        .unwrap();
    let selected = intent(
        &mut pairing,
        9,
        PairingInput::Action(unpair),
        CommandId::Dc03e,
    );
    let target = PairingSlot::new(selected.slot.unwrap().number()).unwrap();
    assert_eq!(
        selected.slots.map(u8::from),
        unpair_slot(target).as_bytes_for_transport()[4..9]
    );
}
