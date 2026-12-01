use openut_command::CommandId;
use openut_core::tracker::Serial;
use openut_dongle::decode::SlotStatus;
use openut_dongle::record::TrackerLabel;
use openut_runtime::pairing::{
    Pairing, PairingAction, PairingBlock, PairingConfig, PairingInput, PairingNotice,
    PairingOutput, PairingSend, PairingSlotState, PairingState, UnpairEntry, UnpairKind,
};
use openut_runtime::{
    Config, ConnId, Current, DropReason, Input, Runtime, SendOutcome, Slot, SlotRev, Target,
    Validity,
};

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
    PairingInput::Slots([PAIRED, PAIRED, status, PAIRED, PAIRED])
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
    assert_eq!(pairing.view().state, PairingState::Closed);
    query(action(&mut pairing, 0, PairingAction::Open));
    assert_eq!(pairing.view().state, PairingState::Opening);
    let send = one_send(
        apply(&mut pairing, 1, PairingInput::Slots(TWO_EMPTY)),
        CommandId::Dc03a,
        TWO_SLOTS,
    );
    assert_eq!(pairing.view().state, PairingState::Opening);
    assert!(sent(&mut pairing, 1, send).is_empty());
    assert_eq!(pairing.view().state, PairingState::Open);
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
    assert_eq!(pairing.view().slots[2].unpair, UnpairEntry::Named);
    assert_eq!(pairing.view().slots[2].serial_tail.as_deref(), Some("000A"));
}

fn disconnect_tracker(pairing: &mut Pairing) {
    let rev = pairing.view().slots[2].rev;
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
    let view = pairing.view();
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
    pairing.view().slots[2]
        .unpair_action()
        .expect("enabled unpair entry")
}

fn current_unpair(pairing: &Pairing, kind: UnpairKind) -> PairingAction {
    unpair(pairing.view().slots[2].rev, kind)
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
    assert_eq!(pairing.view().notice, Some(PairingNotice::TrackerChanged));
}

#[test]
fn opens_all_empty_slots_with_one_command_and_never_reopens_when_a_tracker_connects() {
    let mut pairing = open_with_two_slots(PairingConfig::default());
    let view = pairing.view();
    assert_eq!(view.slots[0].state, PairingSlotState::PairedDisconnected);
    assert_eq!(view.slots[1].state, PairingSlotState::Waiting);
    assert_eq!(view.slots[4].state, PairingSlotState::Waiting);
    assert!(view.slots[1].first_waiting);
    assert!(!view.slots[4].first_waiting);

    assert!(connect(&mut pairing, 2, slot(1), A).is_empty());
    assert_eq!(
        pairing.view().slots[1].state,
        PairingSlotState::PairedConnected
    );
    assert!(pairing.view().slots[1].just_paired);
    assert!(pairing.view().slots[4].first_waiting);
    assert!(connect(&mut pairing, 3, slot(0), C).is_empty());
    assert!(!pairing.view().slots[0].just_paired);
    assert!(pairing.view().slots[1].just_paired);
}

#[test]
fn a_full_dialog_restarts_with_a_query_after_unpairing() {
    let mut pairing = Pairing::new(PairingConfig::default());
    query(action(&mut pairing, 0, PairingAction::Open));
    assert!(apply(&mut pairing, 1, with_slot_2(PAIRED)).is_empty());
    assert_eq!(pairing.view().state, PairingState::Full);

    let unpair = current_unpair(&pairing, UnpairKind::Unnamed);
    let send = one_send(
        action(&mut pairing, 2, unpair),
        CommandId::Dc03e,
        SLOT_2_ONLY,
    );
    assert!(sends(&sent(&mut pairing, 3, send)).is_empty());
    query(apply(&mut pairing, 4, PairingInput::Unpaired(slot(2))));
    assert_eq!(pairing.view().state, PairingState::Opening);
    let send = one_send(
        apply(&mut pairing, 5, with_slot_2(EMPTY)),
        CommandId::Dc03a,
        SLOT_2_ONLY,
    );
    assert!(sent(&mut pairing, 5, send).is_empty());
    assert_eq!(pairing.view().state, PairingState::Open);
}

#[test]
fn closing_uses_the_latest_empty_slots_and_falls_back_to_unused_open_slots() {
    let config = PairingConfig::default();
    for reply_received in [true, false] {
        let mut pairing = open_with_two_slots(config);
        assert!(connect(&mut pairing, 2, slot(1), A).is_empty());
        query(action(&mut pairing, 3, PairingAction::Close));
        assert_eq!(pairing.view().state, PairingState::Closing);
        let (output, expected_slots) = if reply_received {
            // The fresh status can identify an empty slot outside the opening mask.
            (
                apply(
                    &mut pairing,
                    4,
                    PairingInput::Slots([EMPTY, CONNECTED, PAIRED, PAIRED, PAIRED]),
                ),
                [true, false, false, false, false],
            )
        } else {
            (pairing.advance_to(4 + config.reply_ms, Ok(())), SLOT_4_ONLY)
        };
        let send = one_send(output, CommandId::Dc03c, expected_slots);
        assert_eq!(pairing.view().state, PairingState::Closing);
        assert!(sent(&mut pairing, send.at_ms + 1, send).is_empty());
        assert_eq!(pairing.view().state, PairingState::Closed);
        assert!(!pairing.view().slots[1].just_paired);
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
        assert_eq!(pairing.view().state, PairingState::Stopped);
        assert_eq!(pairing.view().blocked, Some(block));
        assert!(
            pairing
                .advance_to(5 + config.open_max_s * 1_000 + config.reply_ms, Ok(()))
                .is_empty()
        );
        let after_recovery = 6 + config.open_max_s * 1_000 + config.reply_ms;
        assert!(action(&mut pairing, after_recovery, PairingAction::Close).is_empty());
        assert_eq!(pairing.view().state, PairingState::Closed);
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
    assert_eq!(pairing.view().state, PairingState::Closing);
    assert_eq!(pairing.view().notice, Some(PairingNotice::OpenExpired));

    let mut pairing = Pairing::new(config);
    query(action(&mut pairing, 0, PairingAction::Open));
    assert!(pairing.advance_to(1 + config.reply_ms, Ok(())).is_empty());
    assert_eq!(pairing.view().notice, Some(PairingNotice::OpenFailed));
}

#[test]
fn unpair_confirms_by_matching_notice_or_status_and_reports_failed_confirmation() {
    let config = PairingConfig::default();
    for outcome in [None, Some(EMPTY), Some(PAIRED)] {
        let mut pairing = known_disconnected_tracker();
        let rev = pairing.view().slots[2].rev;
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
        assert_eq!(pairing.view().slots[2].unpair, UnpairEntry::Named);

        if let Some(status) = outcome {
            let query_at = 6 + config.unpair_wait_ms;
            assert!(pairing.advance_to(query_at - 2, Ok(())).is_empty());
            query(pairing.advance_to(query_at, Ok(())));
            assert!(apply(&mut pairing, query_at + 1, with_slot_2(status)).is_empty());
        } else {
            assert!(apply(&mut pairing, 7, PairingInput::Unpaired(slot(2))).is_empty());
        }

        let view = pairing.view();
        if outcome == Some(PAIRED) {
            assert_eq!(view.notice, Some(PairingNotice::UnpairFailed));
            assert_eq!(view.slots[2].state, PairingSlotState::PairedDisconnected);
            assert_eq!(view.slots[2].unpair, UnpairEntry::Named);
            assert_eq!(view.slots[2].serial_tail.as_deref(), Some("000A"));
            assert_eq!(view.slots[2].rev, rev);
        } else {
            assert_eq!(view.notice, Some(PairingNotice::Unpaired));
            assert_eq!(view.slots[2].state, PairingSlotState::Empty);
            assert_eq!(view.slots[2].unpair, UnpairEntry::None);
            assert!(view.slots[2].serial_tail.is_none());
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
    let gate = Err(PairingBlock::TrialDisabled);
    let open = PairingInput::Action(PairingAction::Open);
    let close = PairingInput::Action(PairingAction::Close);

    let mut pairing = Pairing::new(config);
    assert!(pairing.apply(0, open, gate).is_empty());
    assert_eq!(pairing.view().blocked, Some(PairingBlock::TrialDisabled));

    let mut pairing = Pairing::new(config);
    query(action(&mut pairing, 0, PairingAction::Open));
    assert!(
        pairing
            .apply(1, PairingInput::Slots(TWO_EMPTY), gate)
            .is_empty()
    );

    let mut pairing = open_with_two_slots(config);
    assert!(pairing.apply(2, close, gate).is_empty());

    for reply_received in [true, false] {
        let mut pairing = open_with_two_slots(config);
        query(action(&mut pairing, 2, PairingAction::Close));
        let output = if reply_received {
            pairing.apply(3, PairingInput::Slots(TWO_EMPTY), gate)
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
    assert_eq!(pairing.view().slots[2].unpair, UnpairEntry::None);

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
        assert!(!format!("{:?}", prior.view()).contains("synthetic-tracker-000A"));
        offered_unpair(&prior)
    };

    let mut pairing = Pairing::new(PairingConfig::default());
    assert!(apply(&mut pairing, 1, with_slot_2(PAIRED)).is_empty());
    let view = pairing.view();
    assert_eq!(view.slots[2].state, PairingSlotState::PairedDisconnected);
    assert_eq!(view.slots[2].unpair, UnpairEntry::Unnamed);
    assert!(view.slots.iter().all(|slot| slot.serial_tail.is_none()));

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
        let old_rev = pairing.view().slots[2].rev;
        assert!(pairing.apply(4, clear, gate).is_empty());
        assert!(apply(&mut pairing, 5, with_slot_2(PAIRED)).is_empty());
        let slot_view = &pairing.view().slots[2];
        assert!(slot_view.rev.0 > old_rev.0);
        assert_eq!(slot_view.unpair, UnpairEntry::Unnamed);
        assert!(slot_view.serial_tail.is_none());
        assert_rejected(
            &mut pairing,
            6,
            unpair(old_rev, UnpairKind::Named(serial("000A"))),
        );
    }

    let mut pairing = known_tracker();
    let rev = pairing.view().slots[2].rev;
    assert!(
        pairing
            .apply(3, PairingInput::HubAppeared, Err(PairingBlock::HubRunning))
            .is_empty()
    );
    assert!(pairing.advance_to(4, Ok(())).is_empty());
    let view = pairing.view();
    assert_eq!(view.slots[2].rev, rev);
    assert_eq!(view.slots[2].unpair, UnpairEntry::Named);
    assert_eq!(view.slots[2].serial_tail.as_deref(), Some("000A"));
}

#[test]
fn a_new_connection_hides_the_old_name_and_rejects_old_or_wrong_clicks() {
    let mut pairing = known_disconnected_tracker();
    let previous_rev = pairing.view().slots[2].rev;
    assert!(connect(&mut pairing, 4, slot(2), C).is_empty());
    let pending = &pairing.view().slots[2];
    assert!(pending.rev.0 > previous_rev.0);
    assert!(pending.serial_tail.is_none());
    assert_eq!(pending.unpair, UnpairEntry::None);
    assert!(pending.unpair_action().is_none());
    assert_rejected(
        &mut pairing,
        5,
        unpair(previous_rev, UnpairKind::Named(serial("000A"))),
    );

    name(&mut pairing, 6, C, "000C");
    let slot_view = &pairing.view().slots[2];
    assert_eq!(slot_view.serial_tail.as_deref(), Some("000C"));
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
    let previous_rev = pairing.view().slots[2].rev;
    assert!(connect(&mut pairing, 4, slot(2), C).is_empty());
    name(&mut pairing, 5, C, "000A");
    assert_eq!(pairing.view().slots[2].serial_tail.as_deref(), Some("000A"));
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
    let pending_rev = pairing.view().slots[2].rev;
    name(&mut pairing, 5, A, "000A");
    let pending = &pairing.view().slots[2];
    assert_eq!(pending.rev, pending_rev);
    assert_eq!(pending.unpair, UnpairEntry::None);
    assert!(pending.unpair_action().is_none());
    assert!(pending.serial_tail.is_none());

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
    let unknown = &pairing.view().slots[2];
    assert!(unknown.rev.0 > pending_rev.0);
    assert_eq!(unknown.unpair, UnpairEntry::Unnamed);
    assert!(unknown.serial_tail.is_none());
    name(&mut pairing, 7, A, "000A");
    assert_eq!(pairing.view().slots[2].rev, unknown.rev);
    assert_eq!(pairing.view().slots[2].unpair, UnpairEntry::Unnamed);
}

#[test]
fn an_unchanged_offline_slot_passes_the_send_guard() {
    let mut pairing = known_disconnected_tracker();
    let rev = pairing.view().slots[2].rev;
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
    assert_eq!(pairing.view().slots[2].rev, rev);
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
        let rev = runtime.pairing().view().slots[2].rev;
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
        let view = runtime.pairing().view();
        assert!(view.slots[2].rev.0 > rev.0);
        assert!(view.slots[2].serial_tail.is_none());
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
            runtime.pairing().view().notice,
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
        assert_eq!(pairing.view().state, PairingState::Closed);
        assert!(action(&mut pairing, 2, PairingAction::Open).is_empty());
        assert_eq!(pairing.view().state, PairingState::Opening);

        let (new_query, at_ms) = if reply_received {
            (
                query(apply(&mut pairing, 3, PairingInput::Slots(TWO_EMPTY))),
                4,
            )
        } else {
            (
                query(pairing.advance_to(config.reply_ms + 1, Ok(()))),
                config.reply_ms + 2,
            )
        };
        assert_ne!(new_query.seq, old_query.seq);
        assert_eq!(pairing.view().state, PairingState::Opening);

        let send = one_send(
            apply(&mut pairing, at_ms, with_slot_2(EMPTY)),
            CommandId::Dc03a,
            SLOT_2_ONLY,
        );
        assert!(sent(&mut pairing, at_ms, send).is_empty());
        assert_eq!(pairing.view().state, PairingState::Open);
    }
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

    assert!(apply(&mut pairing, query_at + 1, PairingInput::Unpaired(slot(2))).is_empty());
    assert!(!pairing.is_current(&verify));
    assert_eq!(pairing.view().notice, Some(PairingNotice::Unpaired));

    let second = pairing.view().slots[3]
        .unpair_action()
        .expect("second slot is paired");
    let send = one_send(
        action(&mut pairing, query_at + 2, second),
        CommandId::Dc03e,
        [false, false, false, true, false],
    );
    assert!(sends(&sent(&mut pairing, query_at + 3, send)).is_empty());
    assert!(apply(&mut pairing, query_at + 4, with_slot_2(EMPTY)).is_empty());
    assert_eq!(pairing.view().notice, None);
    assert_eq!(
        pairing.view().slots[3].state,
        PairingSlotState::PairedDisconnected
    );

    assert!(apply(&mut pairing, query_at + 5, PairingInput::Unpaired(slot(3))).is_empty());
    assert_eq!(pairing.view().notice, Some(PairingNotice::Unpaired));
    assert_eq!(pairing.view().slots[3].state, PairingSlotState::Empty);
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
    assert_eq!(pairing.view().state, PairingState::Opening);
    assert!(action(&mut pairing, query_at + 2, PairingAction::Close).is_empty());
    assert_eq!(pairing.view().state, PairingState::Closed);
    assert!(pairing.is_current(&verify));

    assert!(apply(&mut pairing, query_at + 3, with_slot_2(EMPTY)).is_empty());
    assert_eq!(pairing.view().notice, Some(PairingNotice::Unpaired));
}
