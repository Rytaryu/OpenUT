use openut_command::CommandId;
use openut_dongle::decode::SlotStatus;
use openut_runtime::pairing::{
    Pairing, PairingAction, PairingConfig, PairingInput, PairingOutput, PairingRefreshChange,
    PairingSend, PairingState,
};
use openut_runtime::{ConnId, DropReason, SendOutcome, Slot};

const EMPTY: SlotStatus = SlotStatus {
    status: 3,
    timeout_ms: 0,
    flags: 0,
};
const PAIRED: SlotStatus = SlotStatus {
    status: 8,
    timeout_ms: 0,
    flags: 2,
};

fn slot(index: u8) -> Slot {
    Slot::new(index).expect("valid synthetic slot")
}

fn send(outputs: Vec<PairingOutput>, id: CommandId) -> PairingSend {
    outputs
        .into_iter()
        .find_map(|output| match output {
            PairingOutput::Send(send) if send.id == id => Some(send),
            _ => None,
        })
        .expect("expected pairing command")
}

fn apply(pairing: &mut Pairing, at_ms: u64, input: PairingInput) -> Vec<PairingOutput> {
    pairing.apply(at_ms, input, Ok(()))
}

fn outcome(pairing: &mut Pairing, at_ms: u64, send: PairingSend, outcome: SendOutcome) {
    apply(pairing, at_ms, PairingInput::SendOutcome { send, outcome });
}

fn full_dialog() -> Pairing {
    let mut pairing = Pairing::new(PairingConfig::default());
    let query = send(
        apply(&mut pairing, 0, PairingInput::Action(PairingAction::Open)),
        CommandId::Dc04,
    );
    outcome(&mut pairing, 1, query, SendOutcome::Sent);
    apply(
        &mut pairing,
        2,
        PairingInput::QueryReply {
            seq: query.seq,
            slots: [PAIRED; 5],
        },
    );
    assert_eq!(pairing.view().state, PairingState::Full);
    pairing
}

#[test]
fn dialog_connection_changes_coalesce_by_generation_and_original_time() {
    let mut pairing = full_dialog();
    assert!(pairing.refresh_context().active);
    assert!(!pairing.refresh_context().busy);
    assert_eq!(pairing.refresh_context().change, None);
    for (at_ms, index, conn) in [(100, 1, ConnId(1)), (200, 2, ConnId(2))] {
        assert!(
            apply(
                &mut pairing,
                at_ms,
                PairingInput::Connected {
                    slot: slot(index),
                    conn,
                },
            )
            .is_empty()
        );
    }
    assert_eq!(
        pairing.refresh_context().change,
        Some(PairingRefreshChange {
            generation: 2,
            at_ms: 200,
        }),
    );
    // Duplicate arrivals, stale departures and poses are not new connection notices.
    for input in [
        PairingInput::Connected {
            slot: slot(2),
            conn: ConnId(2),
        },
        PairingInput::Disconnected {
            slot: slot(2),
            conn: ConnId(1),
        },
        PairingInput::Pose {
            slot: slot(2),
            conn: ConnId(2),
        },
    ] {
        assert!(apply(&mut pairing, 300, input).is_empty());
    }
    assert_eq!(pairing.refresh_context().change.unwrap().generation, 2);
    assert!(
        apply(
            &mut pairing,
            400,
            PairingInput::Disconnected {
                slot: slot(2),
                conn: ConnId(2),
            },
        )
        .is_empty()
    );
    assert_eq!(
        pairing.refresh_context().change,
        Some(PairingRefreshChange {
            generation: 3,
            at_ms: 400,
        }),
    );
}

#[test]
fn k5_query_and_admission_outcome_keep_refresh_busy_until_completed() {
    let mut pairing = Pairing::new(PairingConfig::default());
    let query = send(
        apply(&mut pairing, 0, PairingInput::Action(PairingAction::Open)),
        CommandId::Dc04,
    );
    assert!(pairing.refresh_context().busy);
    outcome(&mut pairing, 1, query, SendOutcome::Sent);
    assert!(pairing.refresh_context().busy);
    let admit = send(
        apply(
            &mut pairing,
            2,
            PairingInput::QueryReply {
                seq: query.seq,
                slots: [EMPTY; 5],
            },
        ),
        CommandId::Dc03a,
    );
    assert!(pairing.refresh_context().busy);
    outcome(&mut pairing, 3, admit, SendOutcome::Sent);
    assert!(!pairing.refresh_context().busy);
    assert!(pairing.refresh_context().active);
    let view = pairing.view();
    assert!(view.trackers.is_empty());
    assert!(view.waiting);
    assert_eq!(view.free, 5);
    assert!(view.offline.is_empty());
}

#[test]
fn unpair_result_restarts_refresh_and_no_status_or_timer_creates_a_change() {
    let mut pairing = full_dialog();
    assert!(pairing.advance_to(60_000, Ok(())).is_empty());
    assert_eq!(pairing.refresh_context().change, None);
    apply(&mut pairing, 60_001, PairingInput::Slots([PAIRED; 5]));
    assert_eq!(pairing.refresh_context().change, None);
    let action = pairing
        .view()
        .offline
        .into_iter()
        .find(|row| row.slot == slot(1))
        .expect("full dialog includes the registered offline tracker")
        .unpair_action()
        .expect("registered synthetic tracker");
    let unpair = send(
        apply(&mut pairing, 60_010, PairingInput::Action(action)),
        CommandId::Dc03e,
    );
    assert!(pairing.refresh_context().busy);
    outcome(
        &mut pairing,
        60_020,
        unpair,
        SendOutcome::Dropped(DropReason::SlotChanged),
    );
    assert!(!pairing.refresh_context().busy);
    assert_eq!(
        pairing.refresh_context().change,
        Some(PairingRefreshChange {
            generation: 1,
            at_ms: 60_020,
        }),
    );
}

#[test]
fn outside_dialog_connection_events_do_not_authorize_refresh() {
    let mut pairing = Pairing::new(PairingConfig::default());
    apply(
        &mut pairing,
        10,
        PairingInput::Connected {
            slot: slot(1),
            conn: ConnId(1),
        },
    );
    apply(
        &mut pairing,
        20,
        PairingInput::Disconnected {
            slot: slot(1),
            conn: ConnId(1),
        },
    );
    assert!(!pairing.refresh_context().active);
    assert_eq!(pairing.refresh_context().change, None);
}

#[test]
fn fresh_slot_snapshot_removes_old_registration_without_fabricating_connection() {
    let mut pairing = full_dialog();
    apply(
        &mut pairing,
        100,
        PairingInput::Connected {
            slot: slot(4),
            conn: ConnId(1),
        },
    );
    let mut slots = [PAIRED; 5];
    slots[1] = EMPTY;
    assert!(apply(&mut pairing, 1_100, PairingInput::Slots(slots)).is_empty());
    let view = pairing.view();
    assert_eq!(view.free, 1);
    assert!(!view.waiting);
    assert!(view.offline.is_empty());
    assert_eq!(view.trackers.len(), 1);
    assert_eq!(view.trackers[0].slot, slot(4));
    assert_eq!(view.trackers[0].conn, ConnId(1));
    // A freshly freed registration has not been admitted by the user's open
    // request. Refresh only updates the projection; it never sends DC-03a.
    assert!(pairing.advance_to(1_101, Ok(())).is_empty());
    assert!(!pairing.view().waiting);
}
