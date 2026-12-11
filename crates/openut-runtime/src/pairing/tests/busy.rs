//! PV-3 snapshots follow accepted attempts without changing command sequencing.

use super::*;

fn full_known(connected: bool) -> Pairing {
    let mut pairing = if connected {
        known_tracker()
    } else {
        known_disconnected_tracker()
    };
    apply(&mut pairing, 4, PairingInput::Slots([PAIRED; 5]));
    pairing
}

fn begin(pairing: &mut Pairing, at_ms: u64) -> PairingSend {
    let click = pairing.view().row_unpair_action(&serial("000A")).unwrap();
    one_send(action(pairing, at_ms, click), CommandId::Dc03e, SLOT_2_ONLY)
}

fn assert_busy_projection(pairing: &Pairing) {
    let view = pairing.view();
    let busy = pairing.unpairing_slots();
    let mut projected = [false; 5];
    for (slot, entry, action) in view
        .trackers
        .iter()
        .map(|row| (row.slot, row.unpair, row.unpair_action()))
        .chain(
            view.offline
                .iter()
                .map(|row| (row.slot, row.unpair, row.unpair_action())),
        )
    {
        projected[slot.index()] = entry == UnpairEntry::Busy;
        assert_eq!(entry == UnpairEntry::Busy, busy[slot.index()]);
        if entry == UnpairEntry::Busy {
            assert_eq!(action, None);
        }
    }
    assert_eq!(projected, busy);
    for data in &pairing.slots {
        if let Some(serial) = data.known_serial() {
            let unique = pairing
                .slots
                .iter()
                .filter(|slot| slot.known_serial() == Some(serial))
                .count()
                == 1;
            let expected = unique
                && pairing
                    .slots
                    .iter()
                    .enumerate()
                    .any(|(index, slot)| slot.known_serial() == Some(serial) && busy[index]);
            assert_eq!(view.row_unpair_busy(serial), expected);
            if expected {
                assert_eq!(view.row_unpair_action(serial), None);
            }
        }
    }
    assert!(!view.row_unpair_busy(&serial("absent")));
}

#[test]
fn accepted_unpair_is_busy_in_cards_records_and_rows_through_verification() {
    for connected in [false, true] {
        let mut pairing = full_known(connected);
        assert!(!pairing.view().row_unpair_busy(&serial("000A")));
        let send = begin(&mut pairing, 10);
        assert_busy_projection(&pairing);
        assert!(pairing.view().row_unpair_busy(&serial("000A")));
        assert!(sends(&sent(&mut pairing, 11, send)).is_empty());
        assert_busy_projection(&pairing);
        let verify = query(pairing.advance_to(1_012, Ok(())));
        assert_busy_projection(&pairing);
        assert!(sent(&mut pairing, 1_013, verify).is_empty());
        assert_busy_projection(&pairing);
        assert!(apply(&mut pairing, 1_014, query_reply(verify, [PAIRED; 5])).is_empty());
        assert_busy_projection(&pairing);
        assert!(!pairing.view().row_unpair_busy(&serial("000A")));
        assert!(pairing.view().row_unpair_action(&serial("000A")).is_some());
    }
}

#[test]
fn every_success_failure_and_drop_ends_the_busy_projection() {
    #[derive(Clone, Copy, Debug)]
    enum Completion {
        Detached,
        EmptyReply,
        OccupiedReply,
        ReplyTimeout,
        Failed,
        SlotChanged,
        Stopped,
    }
    for connected in [false, true] {
        for completion in [
            Completion::Detached,
            Completion::EmptyReply,
            Completion::OccupiedReply,
            Completion::ReplyTimeout,
            Completion::Failed,
            Completion::SlotChanged,
            Completion::Stopped,
        ] {
            let mut pairing = full_known(connected);
            let send = begin(&mut pairing, 10);
            assert_busy_projection(&pairing);
            let expected = match completion {
                Completion::Failed | Completion::SlotChanged | Completion::Stopped => {
                    let outcome = match completion {
                        Completion::Failed => SendOutcome::Failed,
                        Completion::SlotChanged => SendOutcome::Dropped(DropReason::SlotChanged),
                        _ => SendOutcome::Dropped(DropReason::Stopped),
                    };
                    assert!(
                        apply(
                            &mut pairing,
                            11,
                            PairingInput::SendOutcome { send, outcome }
                        )
                        .is_empty()
                    );
                    if matches!(completion, Completion::SlotChanged) {
                        PairingNotice::TrackerChanged
                    } else {
                        PairingNotice::UnpairFailed
                    }
                }
                Completion::Detached => {
                    sent(&mut pairing, 11, send);
                    assert!(apply(&mut pairing, 12, PairingInput::Unpaired(slot(2))).is_empty());
                    PairingNotice::Unpaired
                }
                _ => {
                    sent(&mut pairing, 11, send);
                    let verify = query(pairing.advance_to(1_012, Ok(())));
                    sent(&mut pairing, 1_013, verify);
                    assert_busy_projection(&pairing);
                    match completion {
                        Completion::ReplyTimeout => {
                            assert!(pairing.advance_to(2_014, Ok(())).is_empty());
                        }
                        _ => {
                            let status = if matches!(completion, Completion::EmptyReply) {
                                slot_2_snapshot(EMPTY)
                            } else {
                                [PAIRED; 5]
                            };
                            assert!(
                                apply(&mut pairing, 1_014, query_reply(verify, status)).is_empty()
                            );
                        }
                    }
                    if matches!(completion, Completion::EmptyReply) {
                        PairingNotice::Unpaired
                    } else {
                        PairingNotice::UnpairFailed
                    }
                }
            };
            let view = pairing.view();
            assert_eq!(view.notice, Some(expected), "{completion:?}/{connected}");
            assert_eq!(pairing.unpairing_slots(), [false; 5]);
            assert!(!view.row_unpair_busy(&serial("000A")));
            if expected == PairingNotice::Unpaired {
                assert!(!view.trackers.iter().any(|row| row.slot == slot(2)));
                assert!(!view.offline.iter().any(|row| row.slot == slot(2)));
                assert_eq!(view.row_unpair_action(&serial("000A")), None);
            } else {
                assert_busy_projection(&pairing);
                assert!(view.row_unpair_action(&serial("000A")).is_some());
            }
        }
    }
    // A nameless registration also restores its original entrance after failure.
    let mut pairing = Pairing::new(PairingConfig::default());
    apply(&mut pairing, 0, PairingInput::Slots([PAIRED; 5]));
    let click = pairing.view().offline[2].unpair_action().unwrap();
    let send = one_send(
        action(&mut pairing, 1, click),
        CommandId::Dc03e,
        SLOT_2_ONLY,
    );
    assert_busy_projection(&pairing);
    apply(
        &mut pairing,
        2,
        PairingInput::SendOutcome {
            send,
            outcome: SendOutcome::Failed,
        },
    );
    assert_eq!(pairing.view().offline[2].unpair, UnpairEntry::Unnamed);
    assert!(!pairing.view().row_unpair_busy(&serial("000A")));
}

#[test]
fn cancelled_queued_attempts_hide_busy_but_still_suppress_duplicate_commands() {
    for (connected, stop) in [
        (false, PairingInput::HubAppeared),
        (true, PairingInput::HubAppeared),
        (false, PairingInput::DongleRemoved),
        (true, PairingInput::DongleRemoved),
    ] {
        let mut pairing = full_known(connected);
        let click = pairing.view().row_unpair_action(&serial("000A")).unwrap();
        let send = begin(&mut pairing, 10);
        apply(&mut pairing, 11, stop);
        assert_busy_projection(&pairing);
        assert!(!pairing.view().row_unpair_busy(&serial("000A")));
        assert!(action(&mut pairing, 12, click).is_empty());
        assert!(matches!(
            pairing.unpair[2].as_ref().unwrap().stage,
            super::super::UnpairStage::Cancelled
        ));
        assert!(
            apply(
                &mut pairing,
                13,
                PairingInput::SendOutcome {
                    send,
                    outcome: SendOutcome::Dropped(DropReason::Stopped),
                }
            )
            .is_empty()
        );
        assert!(pairing.unpair[2].is_none());
        assert_busy_projection(&pairing);
    }
}

#[test]
fn ownership_loss_also_clears_busy_after_send_and_during_verification() {
    for verifying in [false, true] {
        for stop in [PairingInput::HubAppeared, PairingInput::DongleRemoved] {
            let mut pairing = full_known(true);
            let send = begin(&mut pairing, 10);
            sent(&mut pairing, 11, send);
            if verifying {
                let query = query(pairing.advance_to(1_012, Ok(())));
                sent(&mut pairing, 1_013, query);
            }
            assert_busy_projection(&pairing);
            apply(&mut pairing, 1_014, stop);
            assert_busy_projection(&pairing);
            assert_eq!(pairing.unpairing_slots(), [false; 5]);
            assert!(!pairing.view().row_unpair_busy(&serial("000A")));
            assert!(pairing.unpair[2].is_none());
        }
    }
}

#[test]
fn two_slots_share_busy_across_entrances_without_blocking_other_slots_or_resolving_duplicates() {
    let mut pairing = full_known(false);
    connect(&mut pairing, 5, slot(4), C);
    apply(
        &mut pairing,
        6,
        PairingInput::Serial {
            slot: slot(4),
            conn: C,
            serial: serial("000C"),
        },
    );
    let first = begin(&mut pairing, 10);
    let second_click = pairing.view().row_unpair_action(&serial("000C")).unwrap();
    let second = one_send(
        action(&mut pairing, 11, second_click),
        CommandId::Dc03e,
        SLOT_4_ONLY,
    );
    assert_busy_projection(&pairing);
    assert_eq!(pairing.unpairing_slots(), [false, false, true, false, true]);
    assert!(
        pairing
            .view()
            .offline
            .iter()
            .filter(|row| row.slot != slot(2))
            .all(|row| row.unpair_action().is_some())
    );
    // A matching serial on any other Known slot makes the row ambiguous, even if only one is busy.
    connect(&mut pairing, 12, slot(0), ConnId(3));
    apply(
        &mut pairing,
        13,
        PairingInput::Serial {
            slot: slot(0),
            conn: ConnId(3),
            serial: serial("000A"),
        },
    );
    assert!(!pairing.view().row_unpair_busy(&serial("000A")));
    assert_eq!(pairing.view().row_unpair_action(&serial("000A")), None);
    assert_busy_projection(&pairing);
    sent(&mut pairing, 14, first);
    sent(&mut pairing, 15, second);
    assert_busy_projection(&pairing);
}

#[test]
fn a_replacement_pending_identity_never_borrows_the_old_attempts_busy_entrance() {
    let mut pairing = full_known(true);
    let send = begin(&mut pairing, 10);
    connect(&mut pairing, 11, slot(2), ConnId(20));
    let view = pairing.view();
    assert!(view.trackers[0].pending);
    assert_eq!(view.trackers[0].unpair, UnpairEntry::None);
    assert_eq!(view.trackers[0].unpair_action(), None);
    assert!(!view.row_unpair_busy(&serial("000A")));
    assert_eq!(view.row_unpair_action(&serial("000A")), None);
    apply(
        &mut pairing,
        12,
        PairingInput::SendOutcome {
            send,
            outcome: SendOutcome::Dropped(DropReason::SlotChanged),
        },
    );
    assert_eq!(pairing.unpairing_slots(), [false; 5]);
}

#[test]
fn shuffled_pure_input_sequences_keep_visible_busy_entries_equal_to_runtime_slots() {
    for mut seed in [1_u64, 7, 19, 71] {
        let mut pairing = full_known(false);
        let mut pending = Vec::new();
        let mut now = 10;
        for _ in 0..128 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            now += 1;
            let output = match (seed >> 32) % 5 {
                0 => {
                    let index = (seed as usize) % 5;
                    match pairing
                        .view()
                        .offline
                        .iter()
                        .find(|row| row.slot.index() == index)
                        .and_then(|row| row.unpair_action())
                    {
                        Some(click) => action(&mut pairing, now, click),
                        None => Vec::new(),
                    }
                }
                1 => match pending.pop() {
                    Some(send) => apply(
                        &mut pairing,
                        now,
                        PairingInput::SendOutcome {
                            send,
                            outcome: match seed % 3 {
                                0 => SendOutcome::Sent,
                                1 => SendOutcome::Failed,
                                _ => SendOutcome::Dropped(DropReason::SlotChanged),
                            },
                        },
                    ),
                    None => Vec::new(),
                },
                2 => {
                    now += 1_001;
                    pairing.advance_to(now, Ok(()))
                }
                3 => match pairing.query.as_ref().map(|query| query.send) {
                    Some(send) => {
                        sent(&mut pairing, now, send);
                        apply(&mut pairing, now, query_reply(send, [PAIRED; 5]))
                    }
                    None => Vec::new(),
                },
                _ => apply(&mut pairing, now, PairingInput::HubAppeared),
            };
            pending.extend(output.into_iter().filter_map(|output| match output {
                PairingOutput::Send(send) => Some(send),
                _ => None,
            }));
            assert_busy_projection(&pairing);
        }
    }
}
