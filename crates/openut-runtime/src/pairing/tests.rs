use super::{
    Pairing, PairingAction, PairingBlock, PairingConfig, PairingInput, PairingNotice,
    PairingOutput, PairingSend, PairingSlotState, PairingState, UnpairEntry, UnpairKind,
};
use crate::{
    Config, ConnId, Current, DropReason, Input, Runtime, SendOutcome, Slot, SlotRev, Target,
    Validity,
};
use openut_command::CommandId;
use openut_core::tracker::Serial;
use openut_dongle::decode::SlotStatus;
use openut_dongle::record::TrackerLabel;

mod busy;

const EMPTY: SlotStatus = slot_status(3, 0);
const PAIRED: SlotStatus = slot_status(5, 2);
const CONNECTING: SlotStatus = slot_status(6, 6);
const CONNECTED: SlotStatus = slot_status(8, 2);
const TWO_EMPTY: [SlotStatus; 5] = [PAIRED, EMPTY, PAIRED, PAIRED, EMPTY];
const TWO_SLOTS: [bool; 5] = [false, true, false, false, true];
const SLOT_2_ONLY: [bool; 5] = [false, false, true, false, false];
const SLOT_4_ONLY: [bool; 5] = [false, false, false, false, true];
const A: ConnId = ConnId(1);
const C: ConnId = ConnId(2);

#[test]
fn a_current_pose_takes_precedence_over_an_older_query_snapshot() {
    let mut pairing = known_tracker();
    let revision = pairing.test_snapshot().slots[2].rev;
    let request = query(action(&mut pairing, 3, PairingAction::Open));
    assert!(sent(&mut pairing, 4, request).is_empty());
    assert!(
        apply(
            &mut pairing,
            5,
            PairingInput::Pose {
                slot: slot(2),
                conn: A
            }
        )
        .is_empty()
    );
    assert!(
        apply(
            &mut pairing,
            6,
            query_reply(request, slot_2_snapshot(EMPTY))
        )
        .is_empty()
    );
    assert_eq!(
        pairing.test_snapshot().slots[2].state,
        PairingSlotState::PairedConnected
    );
    assert_eq!(pairing.test_snapshot().slots[2].rev, revision);
    assert_eq!(
        pairing.test_snapshot().slots[2]
            .serial
            .as_ref()
            .map(|serial| serial.0.as_str()),
        Some("synthetic-tracker-000A")
    );
    assert_eq!(pairing.test_snapshot().state, PairingState::Full);
}

#[test]
fn rf_registration_is_offline_until_a_pair_or_pose_is_observed_this_run() {
    let mut pairing = Pairing::new(PairingConfig::default());
    let mut snapshot = [EMPTY; 5];
    for index in [0, 1, 3] {
        snapshot[index] = slot_status(8, 50);
    }
    assert!(apply(&mut pairing, 0, PairingInput::Slots(snapshot)).is_empty());
    let revisions = pairing.slot_revisions();
    for index in [0, 1, 3] {
        assert_eq!(
            pairing.test_snapshot().slots[index].state,
            PairingSlotState::PairedDisconnected
        );
        assert!(pairing.test_snapshot().slots[index].serial.is_none());
        assert_eq!(
            pairing.test_snapshot().slots[index].unpair,
            UnpairEntry::Unnamed
        );
    }
    assert!(apply(&mut pairing, 1, PairingInput::Slots(snapshot)).is_empty());
    assert_eq!(pairing.slot_revisions(), revisions);
    assert!(connect(&mut pairing, 2, slot(0), A).is_empty());
    assert!(
        apply(
            &mut pairing,
            3,
            PairingInput::Pose {
                slot: slot(1),
                conn: C
            }
        )
        .is_empty()
    );
    assert_eq!(
        pairing.test_snapshot().slots[0].state,
        PairingSlotState::PairedConnected
    );
    assert_eq!(
        pairing.test_snapshot().slots[1].state,
        PairingSlotState::PairedConnected
    );
    assert_eq!(
        pairing.test_snapshot().slots[3].state,
        PairingSlotState::PairedDisconnected
    );
    assert!(apply(&mut pairing, 4, PairingInput::Slots(snapshot)).is_empty());
    assert_eq!(
        pairing.test_snapshot().slots[0].state,
        PairingSlotState::PairedConnected
    );
}

#[test]
fn registration_only_does_not_complete_an_open_pairing_window() {
    let mut pairing = open_with_two_slots(PairingConfig::default());
    let snapshot = [CONNECTED, slot_status(8, 50), CONNECTED, CONNECTED, EMPTY];
    assert!(apply(&mut pairing, 2, PairingInput::Slots(snapshot)).is_empty());
    assert_eq!(pairing.test_snapshot().state, PairingState::Open);
    assert_eq!(
        pairing.test_snapshot().slots[1].state,
        PairingSlotState::PairedDisconnected
    );
    assert!(pairing.advance_to(3, Ok(())).is_empty());
    assert_eq!(pairing.test_snapshot().state, PairingState::Open);
}

#[test]
fn unsolicited_rf_hints_never_replace_a_coordinators_live_pair_or_attached_pose() {
    for attached_pose in [false, true] {
        for hint in [
            slot_status(5, 50),
            slot_status(6, 54),
            slot_status(3, 50),
            slot_status(4, 50),
            slot_status(8, 50),
            slot_status(3, 0),
            slot_status(6, 4),
            slot_status(8, 0),
        ] {
            let mut runtime: Runtime = Runtime::new(Config::default());
            runtime.start(0);
            let target = Target {
                slot: slot(2),
                label: TrackerLabel('A'),
            };
            runtime.apply(
                1,
                if attached_pose {
                    Input::Attached(target)
                } else {
                    Input::Connected(target)
                },
            );
            let conn = runtime.current().connections[2].unwrap();
            let input = if attached_pose {
                PairingInput::Pose {
                    slot: slot(2),
                    conn,
                }
            } else {
                PairingInput::Connected {
                    slot: slot(2),
                    conn,
                }
            };
            assert!(apply(runtime.pairing_mut(), 2, input).is_empty());
            assert!(apply(runtime.pairing_mut(), 3, with_slot_2(hint)).is_empty());
            assert_eq!(runtime.current().connections[2], Some(conn));
            assert_eq!(
                runtime.pairing().test_snapshot().slots[2].state,
                PairingSlotState::PairedConnected
            );
            let revision = runtime.pairing().test_snapshot().slots[2].rev;
            assert!(apply(runtime.pairing_mut(), 4, with_slot_2(hint)).is_empty());
            assert_eq!(runtime.pairing().test_snapshot().slots[2].rev, revision);
            assert_eq!(
                runtime.pairing().test_snapshot().slots[2].state,
                PairingSlotState::PairedConnected
            );
            assert!(
                apply(
                    runtime.pairing_mut(),
                    5,
                    PairingInput::Disconnected {
                        slot: slot(2),
                        conn
                    }
                )
                .is_empty()
            );
            runtime.apply(5, Input::Disconnected(slot(2)));
            assert_eq!(runtime.current().connections[2], None);
            assert_eq!(
                runtime.pairing().test_snapshot().slots[2].state,
                PairingSlotState::PairedDisconnected
            );
        }
    }
}

#[test]
fn a_registration_contradiction_invalidates_identity_and_queued_unpair_but_not_presence() {
    let target = Target {
        slot: slot(2),
        label: TrackerLabel('A'),
    };
    let mut runtime: Runtime = Runtime::new(Config::default());
    runtime.start(0);
    runtime.apply(1, Input::Connected(target));
    identify_tracker(runtime.pairing_mut());
    assert!(apply(runtime.pairing_mut(), 3, with_slot_2(CONNECTED)).is_empty());
    let prior = runtime.current();
    let click = offered_unpair(runtime.pairing());
    let send = one_send(
        action(runtime.pairing_mut(), 4, click.clone()),
        CommandId::Dc03e,
        SLOT_2_ONLY,
    );
    let validity = send.validity.unwrap();
    assert_eq!(validity.check(target, &prior), Ok(()));
    // Only the registration bit changes; the RF status remains 8.
    let cleared = with_slot_2(slot_status(8, 0));
    assert!(apply(runtime.pairing_mut(), 5, cleared.clone()).is_empty());
    let view = runtime.pairing().test_snapshot();
    assert_eq!(view.slots[2].state, PairingSlotState::PairedConnected);
    assert!(view.slots[2].serial.is_none());
    assert_eq!(view.slots[2].unpair, UnpairEntry::None);
    assert!(view.slots[2].rev.0 > prior.slot_revisions[2].0);
    let current = runtime.current();
    assert_eq!(current.connections, prior.connections);
    assert_eq!(
        validity.check(target, &current),
        Err(DropReason::SlotChanged)
    );
    assert!(apply(runtime.pairing_mut(), 6, cleared).is_empty());
    assert_eq!(runtime.current().slot_revisions, current.slot_revisions);
    assert!(
        apply(
            runtime.pairing_mut(),
            7,
            PairingInput::SendOutcome {
                send,
                outcome: SendOutcome::Dropped(DropReason::SlotChanged)
            }
        )
        .is_empty()
    );
    assert_eq!(
        runtime.pairing().test_snapshot().slots[2].unpair,
        UnpairEntry::Unnamed
    );
    assert_rejected(runtime.pairing_mut(), 8, click);
}

#[test]
fn an_old_pose_cannot_reopen_an_explicitly_disconnected_or_unpaired_connection() {
    for departure in [
        PairingInput::Disconnected {
            slot: slot(2),
            conn: A,
        },
        PairingInput::Unpaired(slot(2)),
    ] {
        let mut pairing = Pairing::new(PairingConfig::default());
        assert!(connect(&mut pairing, 1, slot(2), A).is_empty());
        assert!(apply(&mut pairing, 2, departure).is_empty());
        let old_pose = PairingInput::Pose {
            slot: slot(2),
            conn: A,
        };
        assert!(apply(&mut pairing, 3, old_pose.clone()).is_empty());
        assert_ne!(
            pairing.test_snapshot().slots[2].state,
            PairingSlotState::PairedConnected
        );
        assert!(apply(&mut pairing, 4, with_slot_2(slot_status(8, 50))).is_empty());
        let revision = pairing.test_snapshot().slots[2].rev;
        assert!(apply(&mut pairing, 5, old_pose).is_empty());
        assert_eq!(
            pairing.test_snapshot().slots[2].state,
            PairingSlotState::PairedDisconnected
        );
        assert_eq!(
            pairing.test_snapshot().slots[2].unpair,
            UnpairEntry::Unnamed
        );
        assert!(pairing.test_snapshot().slots[2].serial.is_none());
        assert_eq!(pairing.test_snapshot().slots[2].rev, revision);
        assert!(
            apply(
                &mut pairing,
                6,
                PairingInput::Pose {
                    slot: slot(2),
                    conn: C
                }
            )
            .is_empty()
        );
        assert_eq!(
            pairing.test_snapshot().slots[2].state,
            PairingSlotState::PairedConnected
        );
    }
}

#[test]
fn matching_user_unpair_verification_can_end_an_established_live_connection() {
    let config = PairingConfig::default();
    let mut pairing = known_tracker();
    let click = offered_unpair(&pairing);
    let send = one_send(
        action(&mut pairing, 3, click),
        CommandId::Dc03e,
        SLOT_2_ONLY,
    );
    assert!(sends(&sent(&mut pairing, 4, send)).is_empty());
    let at = 5 + config.unpair_wait_ms;
    let verify = query(pairing.advance_to(at, Ok(())));
    assert!(sent(&mut pairing, at, verify).is_empty());
    assert!(
        apply(
            &mut pairing,
            at + 1,
            query_reply(verify, slot_2_snapshot(EMPTY))
        )
        .is_empty()
    );
    let view = pairing.test_snapshot();
    assert_eq!(view.notice, Some(PairingNotice::Unpaired));
    assert_eq!(view.slots[2].state, PairingSlotState::Empty);
    assert_eq!(view.slots[2].unpair, UnpairEntry::None);
    assert!(
        apply(
            &mut pairing,
            at + 2,
            PairingInput::Pose {
                slot: slot(2),
                conn: A
            }
        )
        .is_empty()
    );
    assert_eq!(
        pairing.test_snapshot().slots[2].state,
        PairingSlotState::Empty
    );
}

#[test]
fn rf_identity_invalidation_and_connection_generations_remain_effective() {
    let mut pairing = known_disconnected_tracker();
    let named_rev = pairing.test_snapshot().slots[2].rev;
    assert!(apply(&mut pairing, 4, with_slot_2(CONNECTED)).is_empty());
    let unknown = pairing.test_snapshot().slots[2].clone();
    assert_eq!(unknown.state, PairingSlotState::PairedDisconnected);
    assert!(unknown.rev.0 > named_rev.0);
    assert!(unknown.serial.is_none());
    assert_rejected(
        &mut pairing,
        5,
        unpair(named_rev, UnpairKind::Named(serial("000A"))),
    );
    assert!(apply(&mut pairing, 6, with_slot_2(CONNECTED)).is_empty());
    assert_eq!(pairing.test_snapshot().slots[2].rev, unknown.rev);
    assert!(
        apply(
            &mut pairing,
            7,
            PairingInput::Pose {
                slot: slot(2),
                conn: A
            }
        )
        .is_empty()
    );
    assert_eq!(
        pairing.test_snapshot().slots[2].state,
        PairingSlotState::PairedDisconnected
    );
    assert!(pairing.test_snapshot().slots[2].serial.is_none());
    assert!(connect(&mut pairing, 8, slot(2), C).is_empty());
    assert!(
        apply(
            &mut pairing,
            9,
            PairingInput::Pose {
                slot: slot(2),
                conn: A
            }
        )
        .is_empty()
    );
    name(&mut pairing, 10, C, "000C");
    assert_eq!(
        pairing.test_snapshot().slots[2]
            .serial
            .as_ref()
            .map(|serial| serial.0.as_str()),
        Some("synthetic-tracker-000C")
    );
    assert!(
        apply(
            &mut pairing,
            11,
            PairingInput::Disconnected {
                slot: slot(2),
                conn: C
            }
        )
        .is_empty()
    );
    assert!(apply(&mut pairing, 12, with_slot_2(CONNECTED)).is_empty());
    assert_eq!(
        pairing.test_snapshot().slots[2].state,
        PairingSlotState::PairedDisconnected
    );
    assert!(apply(&mut pairing, 13, PairingInput::Unpaired(slot(2))).is_empty());
    assert!(
        apply(
            &mut pairing,
            14,
            PairingInput::Pose {
                slot: slot(2),
                conn: C
            }
        )
        .is_empty()
    );
    assert_eq!(
        pairing.test_snapshot().slots[2].state,
        PairingSlotState::Empty
    );
}

const fn slot_status(status: u8, flags: u8) -> SlotStatus {
    SlotStatus {
        status,
        timeout_ms: 0,
        flags,
    }
}

fn slot(number: u8) -> Slot {
    Slot::new(number).expect("fixture slot")
}

fn serial(name: &str) -> Serial {
    Serial(format!("synthetic-tracker-{name}"))
}

fn with_slot_2(status: SlotStatus) -> PairingInput {
    PairingInput::Slots(slot_2_snapshot(status))
}

fn slot_2_snapshot(status: SlotStatus) -> [SlotStatus; 5] {
    [PAIRED, PAIRED, status, PAIRED, PAIRED]
}

fn query_reply(request: PairingSend, slots: [SlotStatus; 5]) -> PairingInput {
    PairingInput::QueryReply {
        seq: request.seq,
        slots,
    }
}

fn apply(pairing: &mut Pairing, at_ms: u64, input: PairingInput) -> Vec<PairingOutput> {
    pairing.apply(at_ms, input, Ok(()))
}

fn action(pairing: &mut Pairing, at_ms: u64, action: PairingAction) -> Vec<PairingOutput> {
    apply(pairing, at_ms, PairingInput::Action(action))
}

fn sends(output: &[PairingOutput]) -> Vec<CommandId> {
    output
        .iter()
        .filter_map(|item| match item {
            PairingOutput::Send(send) => Some(send.id),
            _ => None,
        })
        .collect()
}

fn one_send(output: Vec<PairingOutput>, id: CommandId, slots: [bool; 5]) -> PairingSend {
    assert_eq!(sends(&output), [id]);
    let send = output
        .into_iter()
        .find_map(|item| match item {
            PairingOutput::Send(send) => Some(send),
            _ => None,
        })
        .expect("expected one command");
    assert_eq!(send.slots, slots);
    send
}

fn query(output: Vec<PairingOutput>) -> PairingSend {
    let send = one_send(output, CommandId::Dc04, [false; 5]);
    assert_eq!(send.slot, None);
    assert_eq!(send.validity, None);
    send
}

fn sent(pairing: &mut Pairing, at_ms: u64, send: PairingSend) -> Vec<PairingOutput> {
    apply(
        pairing,
        at_ms,
        PairingInput::SendOutcome {
            send,
            outcome: SendOutcome::Sent,
        },
    )
}

fn open_with_two_slots(config: PairingConfig) -> Pairing {
    let mut pairing = Pairing::new(config);
    assert_eq!(pairing.test_snapshot().state, PairingState::Closed);
    let request = query(action(&mut pairing, 0, PairingAction::Open));
    assert!(sent(&mut pairing, 0, request).is_empty());
    assert_eq!(pairing.test_snapshot().state, PairingState::Opening);
    let send = one_send(
        apply(&mut pairing, 1, query_reply(request, TWO_EMPTY)),
        CommandId::Dc03a,
        TWO_SLOTS,
    );
    assert_eq!(pairing.test_snapshot().state, PairingState::Opening);
    assert!(sent(&mut pairing, 1, send).is_empty());
    assert_eq!(pairing.test_snapshot().state, PairingState::Open);
    pairing
}

fn connect(pairing: &mut Pairing, at_ms: u64, slot: Slot, conn: ConnId) -> Vec<PairingOutput> {
    apply(pairing, at_ms, PairingInput::Connected { slot, conn })
}

fn name(pairing: &mut Pairing, at_ms: u64, conn: ConnId, name: &str) {
    assert!(
        apply(
            pairing,
            at_ms,
            PairingInput::Serial {
                slot: slot(2),
                conn,
                serial: serial(name),
            },
        )
        .is_empty()
    );
}

fn identify_tracker(pairing: &mut Pairing) {
    assert!(connect(pairing, 1, slot(2), A).is_empty());
    name(pairing, 2, A, "000A");
    assert_eq!(pairing.test_snapshot().slots[2].unpair, UnpairEntry::Named);
    assert_eq!(
        pairing.test_snapshot().slots[2]
            .serial
            .as_ref()
            .map(|serial| serial.0.as_str()),
        Some("synthetic-tracker-000A")
    );
}

fn disconnect_tracker(pairing: &mut Pairing) {
    let rev = pairing.test_snapshot().slots[2].rev;
    assert!(
        apply(
            pairing,
            3,
            PairingInput::Disconnected {
                slot: slot(2),
                conn: A
            }
        )
        .is_empty()
    );
    let view = pairing.test_snapshot();
    assert_eq!(view.slots[2].state, PairingSlotState::PairedDisconnected);
    assert_eq!(view.slots[2].unpair, UnpairEntry::Named);
    assert_eq!(view.slots[2].rev, rev);
}

fn known_tracker() -> Pairing {
    let mut pairing = Pairing::new(PairingConfig::default());
    identify_tracker(&mut pairing);
    pairing
}

fn known_disconnected_tracker() -> Pairing {
    let mut pairing = known_tracker();
    disconnect_tracker(&mut pairing);
    pairing
}

fn offered_unpair(pairing: &Pairing) -> PairingAction {
    pairing.test_snapshot().slots[2]
        .unpair_action()
        .expect("enabled unpair entry")
}

fn current_unpair(pairing: &Pairing, kind: UnpairKind) -> PairingAction {
    unpair(pairing.test_snapshot().slots[2].rev, kind)
}

fn unpair(rev: SlotRev, kind: UnpairKind) -> PairingAction {
    PairingAction::Unpair {
        slot: slot(2),
        rev,
        kind,
    }
}

fn assert_rejected(pairing: &mut Pairing, at_ms: u64, unpair: PairingAction) {
    assert!(action(pairing, at_ms, unpair).is_empty());
    assert_eq!(
        pairing.test_snapshot().notice,
        Some(PairingNotice::TrackerChanged)
    );
}

#[test]
fn opens_all_empty_slots_with_one_command_and_never_reopens_when_a_tracker_connects() {
    let mut pairing = open_with_two_slots(PairingConfig::default());
    let view = pairing.test_snapshot();
    assert_eq!(view.slots[0].state, PairingSlotState::PairedDisconnected);
    assert_eq!(view.slots[1].state, PairingSlotState::Waiting);
    assert_eq!(view.slots[4].state, PairingSlotState::Waiting);
    assert!(view.slots[1].first_waiting);
    assert!(!view.slots[4].first_waiting);

    assert!(connect(&mut pairing, 2, slot(1), A).is_empty());
    assert_eq!(
        pairing.test_snapshot().slots[1].state,
        PairingSlotState::PairedConnected
    );
    assert_eq!(pairing.view().trackers.len(), 1);
    assert!(pairing.test_snapshot().slots[4].first_waiting);
    assert!(connect(&mut pairing, 3, slot(0), C).is_empty());
    assert_eq!(pairing.view().trackers.len(), 2);
}

#[test]
fn a_full_dialog_restarts_with_a_query_after_unpairing() {
    let mut pairing = Pairing::new(PairingConfig::default());
    let request = query(action(&mut pairing, 0, PairingAction::Open));
    assert!(sent(&mut pairing, 0, request).is_empty());
    assert!(
        apply(
            &mut pairing,
            1,
            query_reply(request, slot_2_snapshot(PAIRED))
        )
        .is_empty()
    );
    assert_eq!(pairing.test_snapshot().state, PairingState::Full);

    let unpair = current_unpair(&pairing, UnpairKind::Unnamed);
    let send = one_send(
        action(&mut pairing, 2, unpair),
        CommandId::Dc03e,
        SLOT_2_ONLY,
    );
    assert!(sends(&sent(&mut pairing, 3, send)).is_empty());
    let reopen = query(apply(&mut pairing, 4, PairingInput::Unpaired(slot(2))));
    assert!(sent(&mut pairing, 4, reopen).is_empty());
    assert_eq!(pairing.test_snapshot().state, PairingState::Opening);
    let send = one_send(
        apply(&mut pairing, 5, query_reply(reopen, slot_2_snapshot(EMPTY))),
        CommandId::Dc03a,
        SLOT_2_ONLY,
    );
    assert!(sent(&mut pairing, 5, send).is_empty());
    assert_eq!(pairing.test_snapshot().state, PairingState::Open);
}

#[test]
fn closing_uses_the_latest_empty_slots_and_falls_back_to_unused_open_slots() {
    let config = PairingConfig::default();
    for reply_received in [true, false] {
        let mut pairing = open_with_two_slots(config);
        assert!(connect(&mut pairing, 2, slot(1), A).is_empty());
        let request = query(action(&mut pairing, 3, PairingAction::Close));
        assert!(sent(&mut pairing, 3, request).is_empty());
        assert_eq!(pairing.test_snapshot().state, PairingState::Closing);
        let (output, expected_slots) = if reply_received {
            // The fresh status can identify an empty slot outside the opening mask.
            (
                apply(
                    &mut pairing,
                    4,
                    query_reply(request, [EMPTY, CONNECTED, PAIRED, PAIRED, PAIRED]),
                ),
                [true, false, false, false, false],
            )
        } else {
            (pairing.advance_to(4 + config.reply_ms, Ok(())), SLOT_4_ONLY)
        };
        let send = one_send(output, CommandId::Dc03c, expected_slots);
        assert_eq!(pairing.test_snapshot().state, PairingState::Closing);
        assert!(sent(&mut pairing, send.at_ms + 1, send).is_empty());
        assert_eq!(pairing.test_snapshot().state, PairingState::Closed);
    }
}

#[test]
fn a_newer_slot_snapshot_keeps_a_paired_slot_out_of_the_close_request() {
    for reply_before_send_outcome in [false, true] {
        let mut pairing = open_with_two_slots(PairingConfig::default());
        let request = query(action(&mut pairing, 2, PairingAction::Close));
        let before_snapshot = if reply_before_send_outcome {
            apply(&mut pairing, 3, query_reply(request, TWO_EMPTY))
        } else {
            sent(&mut pairing, 3, request)
        };
        assert!(before_snapshot.is_empty());

        let mut newer = TWO_EMPTY;
        newer[4] = PAIRED;
        assert!(apply(&mut pairing, 4, PairingInput::Slots(newer)).is_empty());
        assert_eq!(
            pairing.test_snapshot().slots[4].state,
            PairingSlotState::PairedDisconnected
        );

        let after_snapshot = if reply_before_send_outcome {
            sent(&mut pairing, 5, request)
        } else {
            apply(&mut pairing, 5, query_reply(request, TWO_EMPTY))
        };
        let close = one_send(
            after_snapshot,
            CommandId::Dc03c,
            [false, true, false, false, false],
        );
        assert_eq!(
            pairing.test_snapshot().slots[4].state,
            PairingSlotState::PairedDisconnected
        );
        assert!(pairing.is_current(&close));
    }
}

#[test]
fn a_connection_invalidates_queued_admission_for_that_slot() {
    for (operation, command) in [
        (PairingAction::Open, CommandId::Dc03a),
        (PairingAction::Close, CommandId::Dc03c),
    ] {
        let mut pairing = if operation == PairingAction::Open {
            Pairing::new(PairingConfig::default())
        } else {
            open_with_two_slots(PairingConfig::default())
        };
        let request = query(action(&mut pairing, 2, operation));
        assert!(sent(&mut pairing, 3, request).is_empty());
        let send = one_send(
            apply(&mut pairing, 4, query_reply(request, TWO_EMPTY)),
            command,
            TWO_SLOTS,
        );
        assert!(pairing.is_current(&send));
        assert!(connect(&mut pairing, 5, slot(0), C).is_empty());
        assert!(pairing.is_current(&send));

        assert!(connect(&mut pairing, 6, slot(4), A).is_empty());
        assert_eq!(
            pairing.test_snapshot().slots[4].state,
            PairingSlotState::PairedConnected
        );
        assert!(!pairing.is_current(&send));
    }
}

#[test]
fn a_close_rejected_after_a_slot_fills_retries_only_the_remaining_empty_slot() {
    for remaining_slot_fills in [false, true] {
        let mut pairing = open_with_two_slots(PairingConfig::default());
        let request = query(action(&mut pairing, 2, PairingAction::Close));
        assert!(sent(&mut pairing, 3, request).is_empty());
        let original = one_send(
            apply(&mut pairing, 4, query_reply(request, TWO_EMPTY)),
            CommandId::Dc03c,
            TWO_SLOTS,
        );
        let validity = original.validity.expect("close needs slot revisions");
        let target = Target {
            slot: slot(0),
            label: TrackerLabel('?'),
        };
        let before = Current::default().with_slot_revisions(pairing.slot_revisions());
        assert_eq!(validity.check(target, &before), Ok(()));

        assert!(connect(&mut pairing, 5, slot(1), A).is_empty());
        let current = Current::default().with_slot_revisions(pairing.slot_revisions());
        let reason = validity
            .check(target, &current)
            .expect_err("the original mask includes a newly occupied slot");
        assert_eq!(reason, DropReason::SlotChanged);
        assert!(!pairing.is_current(&original));
        let retry = one_send(
            apply(
                &mut pairing,
                6,
                PairingInput::SendOutcome {
                    send: original,
                    outcome: SendOutcome::Dropped(reason),
                },
            ),
            CommandId::Dc03c,
            SLOT_4_ONLY,
        );
        assert_ne!(retry.seq, original.seq);
        assert!(pairing.is_current(&retry));
        let retry_validity =
            Validity::Slots([None, None, None, None, Some(current.slot_revisions[4])]);
        assert_eq!(retry.validity, Some(retry_validity));
        assert_eq!(retry_validity.check(target, &current), Ok(()));
        assert_eq!(pairing.test_snapshot().state, PairingState::Closing);
        assert_eq!(pairing.test_snapshot().notice, None);

        if remaining_slot_fills {
            assert!(connect(&mut pairing, 7, slot(4), C).is_empty());
            let current = Current::default().with_slot_revisions(pairing.slot_revisions());
            let reason = retry_validity
                .check(target, &current)
                .expect_err("the only remaining slot has filled");
            assert_eq!(reason, DropReason::SlotChanged);
            assert!(
                apply(
                    &mut pairing,
                    8,
                    PairingInput::SendOutcome {
                        send: retry,
                        outcome: SendOutcome::Dropped(reason),
                    },
                )
                .is_empty()
            );
        } else {
            assert!(sent(&mut pairing, 7, retry).is_empty());
        }
        assert_eq!(pairing.test_snapshot().state, PairingState::Closed);
        assert_eq!(pairing.test_snapshot().notice, None);
        assert_eq!(
            pairing.test_snapshot().slots[1].state,
            PairingSlotState::PairedConnected
        );
    }
}

#[test]
fn hub_appearance_and_dongle_removal_stop_without_delayed_close() {
    for (input, block) in [
        (PairingInput::HubAppeared, PairingBlock::HubRunning),
        (PairingInput::DongleRemoved, PairingBlock::DongleMissing),
    ] {
        let config = PairingConfig::default();
        let mut pairing = open_with_two_slots(config);
        assert!(pairing.apply(2, input, Err(block)).is_empty());
        assert_eq!(pairing.test_snapshot().state, PairingState::Stopped);
        assert_eq!(pairing.test_snapshot().blocked, Some(block));
        assert!(
            pairing
                .advance_to(5 + config.open_max_s * 1_000 + config.reply_ms, Ok(()))
                .is_empty()
        );
        let after_recovery = 6 + config.open_max_s * 1_000 + config.reply_ms;
        assert!(action(&mut pairing, after_recovery, PairingAction::Close).is_empty());
        assert_eq!(pairing.test_snapshot().state, PairingState::Closed);
    }
}

#[test]
fn safety_timeout_starts_closing_and_missing_open_reply_reports_failure() {
    let config = PairingConfig::default();
    let mut pairing = open_with_two_slots(config);
    assert!(
        pairing
            .advance_to(config.open_max_s * 1_000, Ok(()))
            .is_empty()
    );
    query(pairing.advance_to(1 + config.open_max_s * 1_000, Ok(())));
    assert_eq!(pairing.test_snapshot().state, PairingState::Closing);
    assert_eq!(
        pairing.test_snapshot().notice,
        Some(PairingNotice::OpenExpired)
    );

    let mut pairing = Pairing::new(config);
    let request = query(action(&mut pairing, 0, PairingAction::Open));
    assert!(sent(&mut pairing, 0, request).is_empty());
    assert!(pairing.advance_to(1 + config.reply_ms, Ok(())).is_empty());
    assert_eq!(
        pairing.test_snapshot().notice,
        Some(PairingNotice::OpenFailed)
    );
}

#[test]
fn unpair_confirms_by_matching_notice_or_status_and_reports_failed_confirmation() {
    let config = PairingConfig::default();
    for outcome in [None, Some(EMPTY), Some(PAIRED)] {
        let mut pairing = known_disconnected_tracker();
        let rev = pairing.test_snapshot().slots[2].rev;
        let send = one_send(
            action(
                &mut pairing,
                4,
                unpair(rev, UnpairKind::Named(serial("000A"))),
            ),
            CommandId::Dc03e,
            SLOT_2_ONLY,
        );
        assert!(sends(&sent(&mut pairing, 5, send)).is_empty());
        assert!(apply(&mut pairing, 6, PairingInput::Unpaired(slot(1))).is_empty());
        assert_eq!(pairing.test_snapshot().slots[2].unpair, UnpairEntry::None);

        if let Some(status) = outcome {
            let query_at = 6 + config.unpair_wait_ms;
            assert!(pairing.advance_to(query_at - 2, Ok(())).is_empty());
            let verify = query(pairing.advance_to(query_at, Ok(())));
            assert!(sent(&mut pairing, query_at, verify).is_empty());
            assert!(
                apply(
                    &mut pairing,
                    query_at + 1,
                    query_reply(verify, slot_2_snapshot(status))
                )
                .is_empty()
            );
        } else {
            assert!(apply(&mut pairing, 7, PairingInput::Unpaired(slot(2))).is_empty());
        }

        let view = pairing.test_snapshot();
        if outcome == Some(PAIRED) {
            assert_eq!(view.notice, Some(PairingNotice::UnpairFailed));
            assert_eq!(view.slots[2].state, PairingSlotState::PairedDisconnected);
            assert_eq!(view.slots[2].unpair, UnpairEntry::Named);
            assert_eq!(
                view.slots[2]
                    .serial
                    .as_ref()
                    .map(|serial| serial.0.as_str()),
                Some("synthetic-tracker-000A")
            );
            assert_eq!(view.slots[2].rev, rev);
        } else {
            assert_eq!(view.notice, Some(PairingNotice::Unpaired));
            assert_eq!(view.slots[2].state, PairingSlotState::Empty);
            assert_eq!(view.slots[2].unpair, UnpairEntry::None);
            assert!(view.slots[2].serial.is_none());
            assert!(view.slots[2].rev.0 > rev.0);
        }
    }
}

#[test]
fn sent_unpair_identifies_the_connected_tracker_as_a_user_action() {
    for outcome in [SendOutcome::Sent, SendOutcome::Failed] {
        let mut pairing = known_tracker();
        let unpair = current_unpair(&pairing, UnpairKind::Named(serial("000A")));
        let output = action(&mut pairing, 3, unpair);
        assert!(matches!(output.as_slice(), [PairingOutput::Send(_)]));
        let send = one_send(output, CommandId::Dc03e, SLOT_2_ONLY);
        let output = apply(&mut pairing, 4, PairingInput::SendOutcome { send, outcome });
        if outcome == SendOutcome::Sent {
            assert!(matches!(
                output.as_slice(),
                [PairingOutput::UserUnpaired {
                    slot: which,
                    conn: Some(A),
                }] if *which == slot(2)
            ));
        } else {
            assert!(output.is_empty());
        }
    }
}

#[test]
fn blocked_commands_are_checked_when_each_intent_would_be_emitted() {
    let config = PairingConfig::default();
    let gate = Err(PairingBlock::FeatureUnavailable);
    let open = PairingInput::Action(PairingAction::Open);
    let close = PairingInput::Action(PairingAction::Close);

    let mut pairing = Pairing::new(config);
    assert!(pairing.apply(0, open, gate).is_empty());
    assert_eq!(
        pairing.test_snapshot().blocked,
        Some(PairingBlock::FeatureUnavailable)
    );

    let mut pairing = Pairing::new(config);
    let request = query(action(&mut pairing, 0, PairingAction::Open));
    assert!(sent(&mut pairing, 0, request).is_empty());
    assert!(
        pairing
            .apply(1, query_reply(request, TWO_EMPTY), gate)
            .is_empty()
    );

    let mut pairing = open_with_two_slots(config);
    assert!(pairing.apply(2, close, gate).is_empty());

    for reply_received in [true, false] {
        let mut pairing = open_with_two_slots(config);
        let request = query(action(&mut pairing, 2, PairingAction::Close));
        assert!(sent(&mut pairing, 2, request).is_empty());
        let output = if reply_received {
            pairing.apply(3, query_reply(request, TWO_EMPTY), gate)
        } else {
            pairing.advance_to(3 + config.reply_ms, gate)
        };
        assert!(output.is_empty());
    }

    let mut pairing = known_disconnected_tracker();
    let unpair = current_unpair(&pairing, UnpairKind::Named(serial("000A")));
    assert!(
        pairing
            .apply(4, PairingInput::Action(unpair), gate)
            .is_empty()
    );
    assert_eq!(pairing.test_snapshot().slots[2].unpair, UnpairEntry::None);

    let mut pairing = known_disconnected_tracker();
    let unpair = current_unpair(&pairing, UnpairKind::Named(serial("000A")));
    let send = one_send(
        action(&mut pairing, 4, unpair),
        CommandId::Dc03e,
        SLOT_2_ONLY,
    );
    sent(&mut pairing, 5, send);
    assert!(
        pairing
            .advance_to(6 + config.unpair_wait_ms, gate)
            .is_empty()
    );
}

#[test]
fn a_fresh_run_can_only_unpair_a_reused_offline_slot_without_a_name() {
    let stale_click = {
        let prior = known_tracker();
        assert!(!format!("{:?}", prior.test_snapshot()).contains("synthetic-tracker-000A"));
        offered_unpair(&prior)
    };

    let mut pairing = Pairing::new(PairingConfig::default());
    assert!(apply(&mut pairing, 1, with_slot_2(PAIRED)).is_empty());
    let view = pairing.test_snapshot();
    assert_eq!(view.slots[2].state, PairingSlotState::PairedDisconnected);
    assert_eq!(view.slots[2].unpair, UnpairEntry::Unnamed);
    assert!(view.slots.iter().all(|slot| slot.serial.is_none()));

    assert_rejected(&mut pairing, 2, stale_click);
    let falsely_named = current_unpair(&pairing, UnpairKind::Named(serial("000A")));
    assert_rejected(&mut pairing, 3, falsely_named);
    let unnamed = offered_unpair(&pairing);
    one_send(
        action(&mut pairing, 4, unnamed),
        CommandId::Dc03e,
        SLOT_2_ONLY,
    );
}

#[test]
fn offline_slot_names_clear_on_hub_appearance_dongle_removal_or_empty_report() {
    for (clear, gate) in [
        (PairingInput::HubAppeared, Err(PairingBlock::HubRunning)),
        (
            PairingInput::DongleRemoved,
            Err(PairingBlock::DongleMissing),
        ),
        (with_slot_2(EMPTY), Ok(())),
    ] {
        let mut pairing = known_disconnected_tracker();
        let old_rev = pairing.test_snapshot().slots[2].rev;
        assert!(pairing.apply(4, clear, gate).is_empty());
        assert!(apply(&mut pairing, 5, with_slot_2(PAIRED)).is_empty());
        let slot_view = &pairing.test_snapshot().slots[2];
        assert!(slot_view.rev.0 > old_rev.0);
        assert_eq!(slot_view.unpair, UnpairEntry::Unnamed);
        assert!(slot_view.serial.is_none());
        assert_rejected(
            &mut pairing,
            6,
            unpair(old_rev, UnpairKind::Named(serial("000A"))),
        );
    }

    let mut pairing = known_tracker();
    let rev = pairing.test_snapshot().slots[2].rev;
    assert!(
        pairing
            .apply(3, PairingInput::HubAppeared, Err(PairingBlock::HubRunning))
            .is_empty()
    );
    assert!(pairing.advance_to(4, Ok(())).is_empty());
    let view = pairing.test_snapshot();
    assert_eq!(view.slots[2].rev, rev);
    assert_eq!(view.slots[2].unpair, UnpairEntry::Named);
    assert_eq!(
        view.slots[2]
            .serial
            .as_ref()
            .map(|serial| serial.0.as_str()),
        Some("synthetic-tracker-000A")
    );
}

#[test]
fn a_new_connection_hides_the_old_name_and_rejects_old_or_wrong_clicks() {
    let mut pairing = known_disconnected_tracker();
    let previous_rev = pairing.test_snapshot().slots[2].rev;
    assert!(connect(&mut pairing, 4, slot(2), C).is_empty());
    let pending = &pairing.test_snapshot().slots[2];
    assert!(pending.rev.0 > previous_rev.0);
    assert!(pending.serial.is_none());
    assert_eq!(pending.unpair, UnpairEntry::None);
    assert!(pending.unpair_action().is_none());
    assert_rejected(
        &mut pairing,
        5,
        unpair(previous_rev, UnpairKind::Named(serial("000A"))),
    );

    name(&mut pairing, 6, C, "000C");
    let slot_view = &pairing.test_snapshot().slots[2];
    assert_eq!(
        slot_view.serial.as_ref().map(|serial| serial.0.as_str()),
        Some("synthetic-tracker-000C")
    );
    assert_eq!(slot_view.unpair, UnpairEntry::Named);
    for stale in [UnpairKind::Named(serial("000A")), UnpairKind::Unnamed] {
        assert_rejected(&mut pairing, 7, unpair(previous_rev, stale));
    }
    let wrong_name = current_unpair(&pairing, UnpairKind::Named(serial("000A")));
    assert_rejected(&mut pairing, 8, wrong_name);
    let wrong_kind = current_unpair(&pairing, UnpairKind::Unnamed);
    assert_rejected(&mut pairing, 9, wrong_kind);
}

#[test]
fn reconnecting_with_the_same_serial_still_requires_a_fresh_click() {
    let mut pairing = known_disconnected_tracker();
    let previous_rev = pairing.test_snapshot().slots[2].rev;
    assert!(connect(&mut pairing, 4, slot(2), C).is_empty());
    name(&mut pairing, 5, C, "000A");
    assert_eq!(
        pairing.test_snapshot().slots[2]
            .serial
            .as_ref()
            .map(|serial| serial.0.as_str()),
        Some("synthetic-tracker-000A")
    );
    assert_rejected(
        &mut pairing,
        6,
        unpair(previous_rev, UnpairKind::Named(serial("000A"))),
    );
    let fresh = current_unpair(&pairing, UnpairKind::Named(serial("000A")));
    one_send(
        action(&mut pairing, 7, fresh),
        CommandId::Dc03e,
        SLOT_2_ONLY,
    );
}

#[test]
fn late_serial_from_old_connection_cannot_name_an_unidentified_tracker() {
    let mut pairing = known_disconnected_tracker();
    assert!(connect(&mut pairing, 4, slot(2), C).is_empty());
    let pending_rev = pairing.test_snapshot().slots[2].rev;
    name(&mut pairing, 5, A, "000A");
    let pending = &pairing.test_snapshot().slots[2];
    assert_eq!(pending.rev, pending_rev);
    assert_eq!(pending.unpair, UnpairEntry::None);
    assert!(pending.unpair_action().is_none());
    assert!(pending.serial.is_none());

    assert!(
        apply(
            &mut pairing,
            6,
            PairingInput::IdentityComplete {
                slot: slot(2),
                conn: C
            },
        )
        .is_empty()
    );
    let unknown = &pairing.test_snapshot().slots[2];
    assert!(unknown.rev.0 > pending_rev.0);
    assert_eq!(unknown.unpair, UnpairEntry::Unnamed);
    assert!(unknown.serial.is_none());
    name(&mut pairing, 7, A, "000A");
    assert_eq!(pairing.test_snapshot().slots[2].rev, unknown.rev);
    assert_eq!(
        pairing.test_snapshot().slots[2].unpair,
        UnpairEntry::Unnamed
    );
}

#[test]
fn an_unchanged_offline_slot_passes_the_send_guard() {
    let mut pairing = known_disconnected_tracker();
    let rev = pairing.test_snapshot().slots[2].rev;
    let send = one_send(
        action(
            &mut pairing,
            4,
            unpair(rev, UnpairKind::Named(serial("000A"))),
        ),
        CommandId::Dc03e,
        SLOT_2_ONLY,
    );
    assert_eq!(send.slot, Some(slot(2)));
    assert_eq!(send.validity, Some(Validity::Slot(rev)));

    let target = Target {
        slot: slot(2),
        label: TrackerLabel('A'),
    };
    let current = Current::default().with_slot_revisions(pairing.slot_revisions());
    assert_eq!(current.connections[2], None);
    let validity = send.validity.expect("queued unpair needs a slot guard");
    assert_eq!(validity.check(target, &current), Ok(()));

    assert!(apply(&mut pairing, 5, with_slot_2(PAIRED)).is_empty());
    assert_eq!(pairing.test_snapshot().slots[2].rev, rev);
    let same_report = Current::default().with_slot_revisions(pairing.slot_revisions());
    assert_eq!(same_report.connections[2], None);
    assert_eq!(validity.check(target, &same_report), Ok(()));
}

#[test]
fn queued_unpair_is_dropped_when_only_the_slot_revision_changes() {
    let target = Target {
        slot: slot(2),
        label: TrackerLabel('A'),
    };
    for (known, reported) in [
        (true, CONNECTED),
        (true, EMPTY),
        (true, CONNECTING),
        (false, CONNECTED),
    ] {
        let mut runtime: Runtime = Runtime::new(Config::default());
        runtime.start(0);
        if known {
            runtime.apply(1, Input::Connected(target));
            assert_eq!(runtime.current().connections[2], Some(A));
            identify_tracker(runtime.pairing_mut());
            runtime.apply(3, Input::Disconnected(target.slot));
            disconnect_tracker(runtime.pairing_mut());
        } else {
            assert!(apply(runtime.pairing_mut(), 1, with_slot_2(PAIRED)).is_empty());
        }
        let rev = runtime.pairing().test_snapshot().slots[2].rev;
        let click = offered_unpair(runtime.pairing());
        let send = one_send(
            action(runtime.pairing_mut(), 4, click),
            CommandId::Dc03e,
            SLOT_2_ONLY,
        );
        assert_eq!(send.validity, Some(Validity::Slot(rev)));
        let validity = send.validity.expect("queued unpair needs a slot guard");
        let before = runtime.current();
        assert_eq!(before.connections[2], None);
        assert_eq!(validity.check(target, &before), Ok(()));

        // No connection event changes the coordinator's connection IDs.
        assert!(apply(runtime.pairing_mut(), 5, with_slot_2(reported)).is_empty());
        let view = runtime.pairing().test_snapshot();
        assert!(view.slots[2].rev.0 > rev.0);
        assert!(view.slots[2].serial.is_none());
        let after = runtime.current();
        assert_eq!(after.connections, before.connections);
        assert_eq!(after.slot_revisions[2], view.slots[2].rev);
        assert_eq!(validity.check(target, &after), Err(DropReason::SlotChanged));
        assert!(
            apply(
                runtime.pairing_mut(),
                6,
                PairingInput::SendOutcome {
                    send,
                    outcome: SendOutcome::Dropped(DropReason::SlotChanged),
                },
            )
            .is_empty()
        );
        assert_eq!(
            runtime.pairing().test_snapshot().notice,
            Some(PairingNotice::TrackerChanged)
        );
    }
}

#[test]
fn reopening_drains_the_cancelled_query_before_a_fresh_status_query() {
    let config = PairingConfig::default();
    for reply_received in [true, false] {
        let mut pairing = Pairing::new(config);
        let old_query = query(action(&mut pairing, 0, PairingAction::Open));
        assert!(sent(&mut pairing, 0, old_query).is_empty());
        assert!(action(&mut pairing, 1, PairingAction::Close).is_empty());
        assert_eq!(pairing.test_snapshot().state, PairingState::Closed);
        assert!(action(&mut pairing, 2, PairingAction::Open).is_empty());
        assert_eq!(pairing.test_snapshot().state, PairingState::Opening);

        let (new_query, at_ms) = if reply_received {
            (
                query(apply(&mut pairing, 3, query_reply(old_query, TWO_EMPTY))),
                4,
            )
        } else {
            (
                query(pairing.advance_to(config.reply_ms + 1, Ok(()))),
                config.reply_ms + 2,
            )
        };
        assert_ne!(new_query.seq, old_query.seq);
        assert_eq!(pairing.test_snapshot().state, PairingState::Opening);

        assert!(sent(&mut pairing, at_ms - 1, new_query).is_empty());
        assert!(!pairing.is_current(&new_query));
        assert!(apply(&mut pairing, at_ms, query_reply(old_query, TWO_EMPTY)).is_empty());
        let send = one_send(
            apply(
                &mut pairing,
                at_ms + 1,
                query_reply(new_query, slot_2_snapshot(EMPTY)),
            ),
            CommandId::Dc03a,
            SLOT_2_ONLY,
        );
        assert!(sent(&mut pairing, at_ms + 1, send).is_empty());
        assert_eq!(pairing.test_snapshot().state, PairingState::Open);
    }
}

#[test]
fn a_late_timed_out_reply_cannot_open_before_the_new_query_fails() {
    let config = PairingConfig::default();
    let mut pairing = Pairing::new(config);
    let first = query(action(&mut pairing, 0, PairingAction::Open));
    assert!(sent(&mut pairing, 0, first).is_empty());
    assert!(action(&mut pairing, 1, PairingAction::Close).is_empty());
    assert!(action(&mut pairing, 2, PairingAction::Open).is_empty());
    let timed_out_at = config.reply_ms + 1;
    let second = query(pairing.advance_to(timed_out_at, Ok(())));
    assert_ne!(first.seq, second.seq);

    assert!(
        apply(
            &mut pairing,
            timed_out_at + 1,
            query_reply(first, TWO_EMPTY)
        )
        .is_empty()
    );
    assert_eq!(pairing.test_snapshot().state, PairingState::Opening);
    assert!(pairing.is_current(&second));
    assert!(
        apply(
            &mut pairing,
            timed_out_at + 2,
            PairingInput::SendOutcome {
                send: second,
                outcome: SendOutcome::Failed,
            },
        )
        .is_empty()
    );
    assert_eq!(pairing.test_snapshot().state, PairingState::Closed);
    assert_eq!(
        pairing.test_snapshot().notice,
        Some(PairingNotice::OpenFailed)
    );
    assert!(!pairing.is_current(&second));
}

#[test]
fn matching_early_replies_wait_for_a_successful_query_send() {
    for outcome in [SendOutcome::Sent, SendOutcome::Failed] {
        let mut pairing = Pairing::new(PairingConfig::default());
        let request = query(action(&mut pairing, 0, PairingAction::Open));
        assert!(apply(&mut pairing, 1, query_reply(request, TWO_EMPTY)).is_empty());
        assert_eq!(pairing.test_snapshot().state, PairingState::Opening);
        assert_eq!(
            pairing.test_snapshot().slots[0].state,
            PairingSlotState::Empty
        );
        assert!(pairing.is_current(&request));

        let output = apply(
            &mut pairing,
            2,
            PairingInput::SendOutcome {
                send: request,
                outcome,
            },
        );
        if outcome == SendOutcome::Sent {
            one_send(output, CommandId::Dc03a, TWO_SLOTS);
            assert_eq!(
                pairing.test_snapshot().slots[0].state,
                PairingSlotState::PairedDisconnected
            );
        } else {
            assert!(output.is_empty());
            assert_eq!(pairing.test_snapshot().state, PairingState::Closed);
            assert_eq!(
                pairing.test_snapshot().slots[0].state,
                PairingSlotState::Empty
            );
        }
    }
}

#[test]
fn a_new_connection_takes_precedence_over_an_older_slot_snapshot() {
    for reply_before_send_outcome in [true, false] {
        let mut pairing = Pairing::new(PairingConfig::default());
        let request = query(action(&mut pairing, 0, PairingAction::Open));
        let before_connection = if reply_before_send_outcome {
            apply(&mut pairing, 1, query_reply(request, TWO_EMPTY))
        } else {
            sent(&mut pairing, 1, request)
        };
        assert!(before_connection.is_empty());
        assert!(connect(&mut pairing, 2, slot(4), A).is_empty());

        let after_connection = if reply_before_send_outcome {
            sent(&mut pairing, 3, request)
        } else {
            apply(&mut pairing, 3, query_reply(request, TWO_EMPTY))
        };
        one_send(
            after_connection,
            CommandId::Dc03a,
            [false, true, false, false, false],
        );
        assert_eq!(
            pairing.test_snapshot().slots[4].state,
            PairingSlotState::PairedConnected
        );
    }
}

#[test]
fn a_failed_admission_refresh_leaves_only_the_original_slots_waiting() {
    let config = PairingConfig::default();
    let mut pairing = Pairing::new(config);
    let initial = query(action(&mut pairing, 0, PairingAction::Open));
    assert!(sent(&mut pairing, 0, initial).is_empty());
    let open = one_send(
        apply(
            &mut pairing,
            1,
            query_reply(initial, [PAIRED, PAIRED, PAIRED, PAIRED, EMPTY]),
        ),
        CommandId::Dc03a,
        SLOT_4_ONLY,
    );
    assert!(sent(&mut pairing, 1, open).is_empty());
    assert_eq!(
        pairing.test_snapshot().slots[4].state,
        PairingSlotState::Waiting
    );

    let unpair = offered_unpair(&pairing);
    let remove = one_send(
        action(&mut pairing, 2, unpair),
        CommandId::Dc03e,
        SLOT_2_ONLY,
    );
    assert!(sends(&sent(&mut pairing, 3, remove)).is_empty());
    let refresh = query(apply(&mut pairing, 4, PairingInput::Unpaired(slot(2))));
    assert!(sent(&mut pairing, 5, refresh).is_empty());
    let add = one_send(
        apply(
            &mut pairing,
            6,
            query_reply(refresh, [PAIRED, PAIRED, EMPTY, PAIRED, EMPTY]),
        ),
        CommandId::Dc03a,
        [false, false, true, false, true],
    );
    assert_eq!(
        pairing.test_snapshot().slots[2].state,
        PairingSlotState::Empty
    );
    assert!(
        apply(
            &mut pairing,
            7,
            PairingInput::SendOutcome {
                send: add,
                outcome: SendOutcome::Failed,
            },
        )
        .is_empty()
    );
    let view = pairing.test_snapshot();
    assert_eq!(view.state, PairingState::Open);
    assert_eq!(view.slots[2].state, PairingSlotState::Empty);
    assert_eq!(view.slots[4].state, PairingSlotState::Waiting);
    assert!(view.slots[4].first_waiting);

    let close_query = query(action(&mut pairing, 8, PairingAction::Close));
    assert!(sent(&mut pairing, 9, close_query).is_empty());
    one_send(
        pairing.advance_to(10 + config.reply_ms, Ok(())),
        CommandId::Dc03c,
        SLOT_4_ONLY,
    );
}

#[test]
fn a_previous_unpair_status_reply_cannot_resolve_the_current_unpair() {
    let config = PairingConfig::default();
    let mut pairing = Pairing::new(config);
    assert!(apply(&mut pairing, 0, with_slot_2(PAIRED)).is_empty());
    let first = offered_unpair(&pairing);
    let send = one_send(
        action(&mut pairing, 1, first),
        CommandId::Dc03e,
        SLOT_2_ONLY,
    );
    assert!(sends(&sent(&mut pairing, 2, send)).is_empty());
    let query_at = config.unpair_wait_ms + 3;
    let verify = query(pairing.advance_to(query_at, Ok(())));
    assert!(pairing.is_current(&verify));
    assert!(sent(&mut pairing, query_at, verify).is_empty());

    assert!(apply(&mut pairing, query_at + 1, PairingInput::Unpaired(slot(2))).is_empty());
    assert!(!pairing.is_current(&verify));
    assert_eq!(
        pairing.test_snapshot().notice,
        Some(PairingNotice::Unpaired)
    );

    let second = pairing.test_snapshot().slots[3]
        .unpair_action()
        .expect("second slot is paired");
    let send = one_send(
        action(&mut pairing, query_at + 2, second),
        CommandId::Dc03e,
        [false, false, false, true, false],
    );
    assert!(sends(&sent(&mut pairing, query_at + 3, send)).is_empty());
    assert!(
        apply(
            &mut pairing,
            query_at + 4,
            query_reply(verify, slot_2_snapshot(EMPTY))
        )
        .is_empty()
    );
    assert_eq!(pairing.test_snapshot().notice, None);
    assert_eq!(
        pairing.test_snapshot().slots[3].state,
        PairingSlotState::PairedDisconnected
    );

    assert!(apply(&mut pairing, query_at + 5, PairingInput::Unpaired(slot(3))).is_empty());
    assert_eq!(
        pairing.test_snapshot().notice,
        Some(PairingNotice::Unpaired)
    );
    assert_eq!(
        pairing.test_snapshot().slots[3].state,
        PairingSlotState::Empty
    );
}

#[test]
fn closing_a_pending_dialog_preserves_an_existing_unpair_query() {
    let config = PairingConfig::default();
    let mut pairing = Pairing::new(config);
    assert!(apply(&mut pairing, 0, with_slot_2(PAIRED)).is_empty());
    let unpair = offered_unpair(&pairing);
    let unpair_send = one_send(
        action(&mut pairing, 1, unpair),
        CommandId::Dc03e,
        SLOT_2_ONLY,
    );
    assert!(sends(&sent(&mut pairing, 2, unpair_send)).is_empty());
    let query_at = config.unpair_wait_ms + 3;
    let verify = query(pairing.advance_to(query_at, Ok(())));

    assert!(action(&mut pairing, query_at + 1, PairingAction::Open).is_empty());
    assert_eq!(pairing.test_snapshot().state, PairingState::Opening);
    assert!(action(&mut pairing, query_at + 2, PairingAction::Close).is_empty());
    assert_eq!(pairing.test_snapshot().state, PairingState::Closed);
    assert!(pairing.is_current(&verify));

    assert!(sent(&mut pairing, query_at + 2, verify).is_empty());
    assert!(
        apply(
            &mut pairing,
            query_at + 3,
            query_reply(verify, slot_2_snapshot(EMPTY))
        )
        .is_empty()
    );
    assert_eq!(
        pairing.test_snapshot().notice,
        Some(PairingNotice::Unpaired)
    );
}

#[test]
fn distinct_slots_unpair_independently_and_same_slot_clicks_are_noops() {
    use crate::operations::Conflict;

    let mut pairing = Pairing::new(PairingConfig::default());
    apply(&mut pairing, 0, PairingInput::Slots([PAIRED; 5]));
    let first = pairing.test_snapshot().slots[2].unpair_action().unwrap();
    let second = pairing.test_snapshot().slots[4].unpair_action().unwrap();
    let first_send = one_send(
        action(&mut pairing, 1, first.clone()),
        CommandId::Dc03e,
        SLOT_2_ONLY,
    );
    let busy_view = pairing.test_snapshot();
    assert!(action(&mut pairing, 1, first).is_empty());
    assert_eq!(pairing.test_snapshot(), busy_view);
    assert!(pairing.test_snapshot().slots[2].unpair_action().is_none());
    let second_send = one_send(
        action(&mut pairing, 2, second),
        CommandId::Dc03e,
        SLOT_4_ONLY,
    );
    assert_eq!(pairing.unpairing_slots(), [false, false, true, false, true]);
    pairing.reject_action(PairingBlock::Conflict(Conflict::Setup));
    assert!(pairing.is_current(&first_send));
    assert!(pairing.is_current(&second_send));
    assert_eq!(pairing.unpairing_slots(), [false, false, true, false, true]);
    assert_eq!(
        pairing.test_snapshot().blocked,
        Some(PairingBlock::Conflict(Conflict::Setup))
    );
    sent(&mut pairing, 3, second_send);
    apply(&mut pairing, 4, PairingInput::Unpaired(slot(4)));
    assert_eq!(
        pairing.unpair_notice(slot(4)),
        Some(PairingNotice::Unpaired)
    );
    assert_eq!(pairing.unpair_notice(slot(2)), None);
    assert_eq!(pairing.unpairing_slots(), SLOT_2_ONLY);
    apply(
        &mut pairing,
        5,
        PairingInput::SendOutcome {
            send: first_send,
            outcome: SendOutcome::Failed,
        },
    );
    assert_eq!(
        pairing.unpair_notice(slot(2)),
        Some(PairingNotice::UnpairFailed)
    );
    assert_eq!(
        pairing.unpair_notice(slot(4)),
        Some(PairingNotice::Unpaired)
    );
    assert_eq!(pairing.unpairing_slots(), [false; 5]);
}

#[test]
fn parallel_unpairs_serialize_verification_and_ignore_another_slots_late_query_reply() {
    let config = PairingConfig::default();
    let mut pairing = Pairing::new(config);
    apply(&mut pairing, 0, PairingInput::Slots([PAIRED; 5]));
    let first_action = pairing.test_snapshot().slots[2].unpair_action().unwrap();
    let second_action = pairing.test_snapshot().slots[4].unpair_action().unwrap();
    let first = one_send(
        action(&mut pairing, 1, first_action),
        CommandId::Dc03e,
        SLOT_2_ONLY,
    );
    let second = one_send(
        action(&mut pairing, 2, second_action),
        CommandId::Dc03e,
        SLOT_4_ONLY,
    );
    sent(&mut pairing, 3, first);
    sent(&mut pairing, 4, second);
    let verify_at = 4 + config.unpair_wait_ms;
    let first_query = query(pairing.advance_to(verify_at, Ok(())));
    assert!(pairing.advance_to(verify_at + 1, Ok(())).is_empty());
    sent(&mut pairing, verify_at + 1, first_query);
    let mut status = [PAIRED; 5];
    status[2] = EMPTY;
    let second_query = query(apply(
        &mut pairing,
        verify_at + 2,
        query_reply(first_query, status),
    ));
    assert_eq!(
        pairing.unpair_notice(slot(2)),
        Some(PairingNotice::Unpaired)
    );
    assert_eq!(pairing.unpair_notice(slot(4)), None);
    assert_eq!(pairing.unpairing_slots(), SLOT_4_ONLY);
    assert_ne!(first_query.seq, second_query.seq);
    sent(&mut pairing, verify_at + 3, second_query);
    assert!(
        apply(
            &mut pairing,
            verify_at + 4,
            query_reply(first_query, [EMPTY; 5])
        )
        .is_empty()
    );
    assert_eq!(pairing.unpair_notice(slot(4)), None);
    assert_eq!(pairing.unpairing_slots(), SLOT_4_ONLY);
    assert!(
        apply(
            &mut pairing,
            verify_at + 5,
            query_reply(second_query, status)
        )
        .is_empty()
    );
    assert_eq!(
        pairing.unpair_notice(slot(4)),
        Some(PairingNotice::UnpairFailed)
    );
    assert_eq!(
        pairing.unpair_notice(slot(2)),
        Some(PairingNotice::Unpaired)
    );
    assert_eq!(pairing.unpairing_slots(), [false; 5]);
}

#[test]
fn a_safety_stop_cancels_both_slots_without_losing_a_late_physical_receipt() {
    let mut pairing = Pairing::new(PairingConfig::default());
    apply(&mut pairing, 0, PairingInput::Slots([PAIRED; 5]));
    let first_action = pairing.test_snapshot().slots[2].unpair_action().unwrap();
    let second_action = pairing.test_snapshot().slots[4].unpair_action().unwrap();
    let first = one_send(
        action(&mut pairing, 1, first_action),
        CommandId::Dc03e,
        SLOT_2_ONLY,
    );
    let second = one_send(
        action(&mut pairing, 2, second_action),
        CommandId::Dc03e,
        SLOT_4_ONLY,
    );
    let gate = Err(PairingBlock::CaptureOverflow);
    assert!(pairing.advance_to(3, gate).is_empty());
    assert_eq!(pairing.unpairing_slots(), [false; 5]);
    assert!(!pairing.is_current(&first));
    assert!(!pairing.is_current(&second));
    let late = pairing.apply(
        4,
        PairingInput::SendOutcome {
            send: second,
            outcome: SendOutcome::Sent,
        },
        gate,
    );
    assert!(
        matches!(late.as_slice(), [PairingOutput::UserUnpaired { slot: which, .. }] if *which == slot(4))
    );
    assert!(
        pairing
            .apply(
                5,
                PairingInput::SendOutcome {
                    send: first,
                    outcome: SendOutcome::Dropped(DropReason::Stopped)
                },
                gate
            )
            .is_empty()
    );
    assert!(pairing.advance_to(100_000, gate).is_empty());
    assert_eq!(pairing.unpairing_slots(), [false; 5]);
    assert_eq!(
        pairing.test_snapshot().blocked,
        Some(PairingBlock::CaptureOverflow)
    );
}

#[test]
fn admission_activity_is_only_opening_open_full_and_closing() {
    let mut pairing = Pairing::new(PairingConfig::default());
    assert!(!pairing.admission_active());
    let request = query(action(&mut pairing, 0, PairingAction::Open));
    assert!(pairing.admission_active());
    sent(&mut pairing, 1, request);
    apply(&mut pairing, 2, query_reply(request, [PAIRED; 5]));
    assert_eq!(pairing.test_snapshot().state, PairingState::Full);
    assert!(pairing.admission_active());
    action(&mut pairing, 3, PairingAction::Close);
    assert!(!pairing.admission_active());
    let request = query(action(&mut pairing, 4, PairingAction::Open));
    sent(&mut pairing, 5, request);
    let admission = one_send(
        apply(&mut pairing, 6, query_reply(request, TWO_EMPTY)),
        CommandId::Dc03a,
        TWO_SLOTS,
    );
    sent(&mut pairing, 7, admission);
    assert_eq!(pairing.test_snapshot().state, PairingState::Open);
    assert!(pairing.admission_active());
    let closing = query(action(&mut pairing, 8, PairingAction::Close));
    assert_eq!(pairing.test_snapshot().state, PairingState::Closing);
    assert!(pairing.admission_active());
    sent(&mut pairing, 9, closing);
    let close = one_send(
        apply(&mut pairing, 10, query_reply(closing, TWO_EMPTY)),
        CommandId::Dc03c,
        TWO_SLOTS,
    );
    sent(&mut pairing, 11, close);
    assert!(!pairing.admission_active());
}

#[test]
fn screen_view_keeps_full_known_serials_even_when_short_or_sharing_a_tail() {
    let mut pairing = Pairing::new(PairingConfig::default());
    for (index, connection, value) in [(2, A, "AB12"), (3, C, "SYNTHLONGAB12")] {
        let slot = slot(index);
        assert!(connect(&mut pairing, 1, slot, connection).is_empty());
        assert!(
            apply(
                &mut pairing,
                2,
                PairingInput::Serial {
                    slot,
                    conn: connection,
                    serial: Serial(value.to_owned()),
                },
            )
            .is_empty()
        );
    }
    let view = pairing.test_snapshot();
    assert_eq!(
        view.slots[2].serial.as_ref(),
        Some(&Serial("AB12".to_owned()))
    );
    assert_eq!(
        view.slots[3].serial.as_ref(),
        Some(&Serial("SYNTHLONGAB12".to_owned()))
    );
    for slot in [&view.slots[2], &view.slots[3]] {
        assert_eq!(slot.unpair, UnpairEntry::Named);
        assert!(slot.unpair_action().is_some());
    }
    let debug = format!("{view:?}");
    assert!(!debug.contains("AB12"));
    assert!(!debug.contains("SYNTHLONGAB12"));
    assert!(!format!("{:?}", view.slots[2]).contains("AB12"));
}

// These command and revision regressions inspect internal slot facts. The screen
// snapshot deliberately has no slot array; public PV-2 behavior is tested separately.
#[derive(Clone, Debug, Eq, PartialEq)]
struct SlotSnapshot {
    state: PairingSlotState,
    first_waiting: bool,
    rev: SlotRev,
    serial: Option<Serial>,
    unpair: UnpairEntry,
    action: Option<PairingAction>,
}

impl SlotSnapshot {
    fn unpair_action(&self) -> Option<PairingAction> {
        self.action.clone()
    }
}

#[derive(Debug, Eq, PartialEq)]
struct InternalSnapshot {
    state: PairingState,
    slots: [SlotSnapshot; Slot::COUNT],
    blocked: Option<PairingBlock>,
    notice: Option<PairingNotice>,
}

impl Pairing {
    fn test_snapshot(&self) -> InternalSnapshot {
        let mut first_waiting = true;
        InternalSnapshot {
            state: self.state,
            slots: std::array::from_fn(|index| {
                let data = &self.slots[index];
                let state = if !data.recorded && self.open_slots[index].is_some() {
                    PairingSlotState::Waiting
                } else {
                    data.state
                };
                let is_first = state == PairingSlotState::Waiting && first_waiting;
                first_waiting &= state != PairingSlotState::Waiting;
                let action = self.unpair_action(Slot::new(index as u8).unwrap());
                SlotSnapshot {
                    state,
                    first_waiting: is_first,
                    rev: data.rev,
                    serial: data.known_serial().cloned(),
                    unpair: super::unpair_entry(&action),
                    action,
                }
            }),
            blocked: self.blocked,
            notice: self.notice,
        }
    }
}
