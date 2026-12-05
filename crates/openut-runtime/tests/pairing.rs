//! Public pairing snapshots replay synthetic connection and registration events.

use openut_command::CommandId;
use openut_core::tracker::Serial;
use openut_dongle::decode::SlotStatus;
use openut_dongle::record::TrackerLabel;
use openut_runtime::pairing::{
    Pairing, PairingAction, PairingBlock, PairingConfig, PairingInput, PairingNotice,
    PairingOutput, PairingSend, PairingState, PairingView, UnpairEntry, UnpairKind,
};
use openut_runtime::{Config, ConnId, Input, Runtime, SendOutcome, Slot, Target};

const EMPTY: SlotStatus = SlotStatus {
    status: 3,
    flags: 0,
    timeout_ms: 0,
};
const PAIRED: SlotStatus = SlotStatus {
    status: 5,
    flags: 2,
    timeout_ms: 0,
};
const ACCEPTING: SlotStatus = SlotStatus {
    status: 6,
    flags: 4,
    timeout_ms: 0,
};
const CONNECTED: SlotStatus = SlotStatus {
    status: 8,
    flags: 2,
    timeout_ms: 0,
};

fn slot(number: u8) -> Slot {
    Slot::new(number).unwrap()
}

fn serial(value: &str) -> Serial {
    Serial(value.into())
}

fn apply(pairing: &mut Pairing, at_ms: u64, input: PairingInput) -> Vec<PairingOutput> {
    pairing.apply(at_ms, input, Ok(()))
}

fn command(output: Vec<PairingOutput>, id: CommandId) -> PairingSend {
    let sends: Vec<_> = output
        .into_iter()
        .filter_map(|output| match output {
            PairingOutput::Send(send) => Some(send),
            PairingOutput::UserUnpaired { .. } => None,
        })
        .collect();
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0].id, id);
    sends[0]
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

fn reply(
    pairing: &mut Pairing,
    at_ms: u64,
    request: PairingSend,
    slots: [SlotStatus; 5],
) -> Vec<PairingOutput> {
    assert!(sent(pairing, at_ms, request).is_empty());
    apply(
        pairing,
        at_ms + 1,
        PairingInput::QueryReply {
            seq: request.seq,
            slots,
        },
    )
}

fn open(pairing: &mut Pairing, at_ms: u64, slots: [SlotStatus; 5]) {
    let request = command(
        apply(pairing, at_ms, PairingInput::Action(PairingAction::Open)),
        CommandId::Dc04,
    );
    let output = reply(pairing, at_ms + 1, request, slots);
    if output.is_empty() {
        assert_eq!(pairing.view().state, PairingState::Full);
    } else {
        let admission = command(output, CommandId::Dc03a);
        assert!(sent(pairing, at_ms + 3, admission).is_empty());
        assert_eq!(pairing.view().state, PairingState::Open);
    }
}

fn order(view: &PairingView) -> Vec<u8> {
    view.trackers
        .iter()
        .map(|tracker| tracker.slot.number())
        .collect()
}

fn connect(pairing: &mut Pairing, at_ms: u64, number: u8, conn: u64, value: Option<&str>) {
    assert!(
        apply(
            pairing,
            at_ms,
            PairingInput::Connected {
                slot: slot(number),
                conn: ConnId(conn)
            }
        )
        .is_empty()
    );
    if let Some(value) = value {
        assert!(
            apply(
                pairing,
                at_ms + 1,
                PairingInput::Serial {
                    slot: slot(number),
                    conn: ConnId(conn),
                    serial: serial(value)
                }
            )
            .is_empty()
        );
    }
}

fn acceptance_replay() -> Pairing {
    let mut pairing = Pairing::new(PairingConfig::default());
    // This chronological replay deliberately differs from the main table's order.
    connect(&mut pairing, 0, 1, 1, Some("SYNTHAAAA0003"));
    connect(&mut pairing, 1_000, 4, 2, Some("SYNTHAAAA0001"));
    connect(&mut pairing, 2_000, 0, 3, None);
    open(
        &mut pairing,
        2_100,
        [CONNECTED, CONNECTED, PAIRED, ACCEPTING, CONNECTED],
    );
    pairing
}

#[test]
fn synthetic_replay_sorts_on_open_and_keeps_late_identity_in_place_until_reopen() {
    let mut pairing = acceptance_replay();
    let view = pairing.view();
    assert_eq!(order(&view), [4, 1, 0]);
    assert_eq!(
        view.trackers
            .iter()
            .map(|row| row.pending)
            .collect::<Vec<_>>(),
        [false, false, true]
    );
    assert_eq!((view.waiting, view.free, view.offline.len()), (true, 1, 0));
    let pending = &view.trackers[2];
    assert_eq!(pending.conn, ConnId(3));
    assert!(pending.serial.is_none());
    assert_eq!(pending.unpair, UnpairEntry::None);
    assert!(pending.unpair_action().is_none());
    assert!(
        apply(
            &mut pairing,
            2_200,
            PairingInput::Serial {
                slot: slot(0),
                conn: ConnId(3),
                serial: serial("SYNTHAAAA0002")
            }
        )
        .is_empty()
    );
    let identified = pairing.view();
    assert_eq!(order(&identified), [4, 1, 0]);
    assert!(!identified.trackers[2].pending);
    assert_eq!(identified.trackers[2].conn, pending.conn);
    assert_eq!(identified.trackers[2].serial, Some(serial("SYNTHAAAA0002")));
    let request = command(
        apply(
            &mut pairing,
            2_300,
            PairingInput::Action(PairingAction::Close),
        ),
        CommandId::Dc04,
    );
    let close = command(
        reply(
            &mut pairing,
            2_301,
            request,
            [CONNECTED, CONNECTED, PAIRED, ACCEPTING, CONNECTED],
        ),
        CommandId::Dc03c,
    );
    assert!(sent(&mut pairing, 2_303, close).is_empty());
    open(
        &mut pairing,
        2_400,
        [CONNECTED, CONNECTED, PAIRED, ACCEPTING, CONNECTED],
    );
    assert_eq!(order(&pairing.view()), [4, 0, 1]);
}

#[test]
fn new_connections_append_and_only_full_capacity_reveals_offline_records() {
    let mut pairing = acceptance_replay();
    connect(&mut pairing, 2_200, 3, 4, Some("SYNTHAAAA0000"));
    let view = pairing.view();
    assert_eq!(order(&view), [4, 1, 0, 3]);
    assert_eq!((view.waiting, view.free), (false, 0));
    assert_eq!(view.offline.len(), 1);
    assert_eq!(view.offline[0].slot, slot(2));
    assert_eq!(view.offline[0].unpair, UnpairEntry::Unnamed);
    assert!(view.offline[0].serial.is_none());
    // A fresh RF snapshot can free a record, but cannot open admission itself.
    assert!(
        apply(
            &mut pairing,
            2_300,
            PairingInput::Slots([CONNECTED, CONNECTED, EMPTY, CONNECTED, CONNECTED])
        )
        .is_empty()
    );
    let refreshed = pairing.view();
    assert_eq!(order(&refreshed), [4, 1, 0, 3]);
    assert_eq!((refreshed.free, refreshed.waiting), (1, false));
    assert!(refreshed.offline.is_empty());
    assert!(pairing.advance_to(2_400, Ok(())).is_empty());
}

#[test]
fn departure_removes_a_card_before_cut_and_old_epochs_cannot_restore_it() {
    let mut pairing = acceptance_replay();
    assert!(
        apply(
            &mut pairing,
            2_200,
            PairingInput::Departing {
                slot: slot(1),
                conn: ConnId(1)
            }
        )
        .is_empty()
    );
    let view = pairing.view();
    assert_eq!(order(&view), [4, 0]);
    assert_eq!(view.free, 1);
    assert!(view.offline.is_empty());
    assert!(
        apply(
            &mut pairing,
            2_201,
            PairingInput::Pose {
                slot: slot(1),
                conn: ConnId(1)
            }
        )
        .is_empty()
    );
    assert_eq!(order(&pairing.view()), [4, 0]);
    assert!(
        apply(
            &mut pairing,
            2_202,
            PairingInput::Disconnected {
                slot: slot(1),
                conn: ConnId(1)
            }
        )
        .is_empty()
    );
    connect(&mut pairing, 2_300, 1, 4, None);
    assert_eq!(order(&pairing.view()), [4, 0, 1]);
    assert_eq!(pairing.view().trackers[2].conn, ConnId(4));
    for input in [
        PairingInput::Departing {
            slot: slot(1),
            conn: ConnId(1),
        },
        PairingInput::Disconnected {
            slot: slot(1),
            conn: ConnId(1),
        },
        PairingInput::Serial {
            slot: slot(1),
            conn: ConnId(1),
            serial: serial("SYNTHAAAA0003"),
        },
    ] {
        assert!(apply(&mut pairing, 2_400, input).is_empty());
    }
    let row = pairing.view().trackers.pop().unwrap();
    assert!(row.pending);
    assert!(row.serial.is_none());
    assert!(row.unpair_action().is_none());
}

#[test]
fn disconnected_connections_append_on_reconnect_and_keep_main_row_actions() {
    let mut pairing = acceptance_replay();
    assert!(
        apply(
            &mut pairing,
            2_200,
            PairingInput::Disconnected {
                slot: slot(1),
                conn: ConnId(1)
            }
        )
        .is_empty()
    );
    assert_eq!(order(&pairing.view()), [4, 0]);
    assert!(pairing.view().offline.is_empty());
    assert!(
        matches!(pairing.view().row_unpair_action(&serial("SYNTHAAAA0003")), Some(PairingAction::Unpair { slot: selected, kind: UnpairKind::Named(_), .. }) if selected == slot(1))
    );
    connect(&mut pairing, 2_300, 1, 4, Some("SYNTHAAAA0003"));
    assert_eq!(order(&pairing.view()), [4, 0, 1]);
}

#[test]
fn inherited_unknown_connections_sort_last_by_slot_and_never_project_unverified_serials() {
    let mut runtime: Runtime = Runtime::new(Config::default());
    runtime.start(0);
    for number in [3, 0] {
        runtime.apply(
            1,
            Input::Attached(Target {
                slot: slot(number),
                label: TrackerLabel('?'),
            }),
        );
        let conn = runtime.current().connections[number as usize].unwrap();
        assert!(
            apply(
                runtime.pairing_mut(),
                2,
                PairingInput::Pose {
                    slot: slot(number),
                    conn
                }
            )
            .is_empty()
        );
        assert!(
            apply(
                runtime.pairing_mut(),
                3,
                PairingInput::IdentityComplete {
                    slot: slot(number),
                    conn
                }
            )
            .is_empty()
        );
        runtime.apply(
            4,
            Input::Serial {
                slot: slot(number),
                serial: serial("SYNTHUNVERIFIED"),
            },
        );
    }
    connect(runtime.pairing_mut(), 10, 4, 3, Some("SYNTHAAAA0001"));
    open(
        runtime.pairing_mut(),
        20,
        [CONNECTED, EMPTY, PAIRED, CONNECTED, CONNECTED],
    );
    let view = runtime.pairing_view();
    assert_eq!(order(&view), [4, 0, 3]);
    for row in &view.trackers[1..] {
        assert!(row.serial.is_none());
        assert!(!row.pending);
        assert_eq!(row.unpair, UnpairEntry::Unnamed);
    }
    assert!(!format!("{view:?}").contains("SYNTH"));
}

#[test]
fn full_offline_actions_are_guarded_and_reopen_only_the_user_unpaired_record() {
    for named in [false, true] {
        let mut pairing = Pairing::new(PairingConfig::default());
        if named {
            connect(&mut pairing, 0, 2, 1, Some("SYNTHAAAA0002"));
            apply(
                &mut pairing,
                2,
                PairingInput::Disconnected {
                    slot: slot(2),
                    conn: ConnId(1),
                },
            );
        }
        for (index, number) in [0, 1, 3, 4].into_iter().enumerate() {
            connect(
                &mut pairing,
                10 + index as u64 * 2,
                number,
                2 + index as u64,
                Some(&format!("SYNTHAAAA100{number}")),
            );
        }
        open(&mut pairing, 30, [PAIRED; 5]);
        let view = pairing.view();
        assert_eq!((view.free, view.waiting), (0, false));
        assert_eq!(view.offline.len(), 1);
        let offline = &view.offline[0];
        assert_eq!(
            offline.unpair,
            if named {
                UnpairEntry::Named
            } else {
                UnpairEntry::Unnamed
            }
        );
        assert_eq!(offline.serial.is_some(), named);
        let click = offline.unpair_action().unwrap();
        let send = command(
            apply(&mut pairing, 40, PairingInput::Action(click)),
            CommandId::Dc03e,
        );
        assert_eq!(send.slots, [false, false, true, false, false]);
        assert_eq!(send.slot, Some(slot(2)));
        assert!(send.validity.is_some());
        assert!(sent(&mut pairing, 41, send).iter().any(|output| matches!(output, PairingOutput::UserUnpaired { slot: selected, .. } if *selected == slot(2))));
        let request = command(
            apply(&mut pairing, 42, PairingInput::Unpaired(slot(2))),
            CommandId::Dc04,
        );
        let admission = command(
            reply(
                &mut pairing,
                43,
                request,
                [PAIRED, PAIRED, ACCEPTING, PAIRED, PAIRED],
            ),
            CommandId::Dc03a,
        );
        assert_eq!(admission.slots, [false, false, true, false, false]);
        assert!(sent(&mut pairing, 45, admission).is_empty());
        assert_eq!((pairing.view().free, pairing.view().waiting), (1, true));
        assert!(pairing.view().offline.is_empty());
    }
}

#[test]
fn five_live_connections_are_full_without_offline_or_admission() {
    let mut pairing = Pairing::new(PairingConfig::default());
    for number in 0..5 {
        connect(
            &mut pairing,
            number as u64 * 2,
            number,
            number as u64 + 1,
            None,
        );
    }
    open(&mut pairing, 20, [PAIRED; 5]);
    let view = pairing.view();
    assert_eq!(
        (view.trackers.len(), view.free, view.waiting),
        (5, 0, false)
    );
    assert!(view.offline.is_empty());
}

#[test]
fn stale_offline_click_still_fails_revision_and_identity_checks() {
    let mut pairing = Pairing::new(PairingConfig::default());
    apply(&mut pairing, 0, PairingInput::Slots([PAIRED; 5]));
    let click = pairing.view().offline[2].unpair_action().unwrap();
    connect(&mut pairing, 1, 2, 1, None);
    assert!(apply(&mut pairing, 2, PairingInput::Action(click)).is_empty());
    assert_eq!(pairing.view().notice, Some(PairingNotice::TrackerChanged));
    assert!(
        pairing
            .apply(
                3,
                PairingInput::Action(PairingAction::Open),
                Err(PairingBlock::FeatureUnavailable)
            )
            .is_empty()
    );
    assert!(!pairing.view().unpair_available());
}

#[test]
fn refresh_can_end_waiting_without_changing_the_close_timeout_mask() {
    let mut pairing = acceptance_replay();
    assert!(pairing.view().waiting);
    assert!(
        apply(
            &mut pairing,
            2_200,
            PairingInput::Slots([CONNECTED, CONNECTED, PAIRED, EMPTY, CONNECTED])
        )
        .is_empty()
    );
    assert_eq!((pairing.view().waiting, pairing.view().free), (false, 1));
    let request = command(
        apply(
            &mut pairing,
            2_300,
            PairingInput::Action(PairingAction::Close),
        ),
        CommandId::Dc04,
    );
    assert!(sent(&mut pairing, 2_301, request).is_empty());
    let close = command(pairing.advance_to(3_302, Ok(())), CommandId::Dc03c);
    assert_eq!(close.slots, [false, false, false, true, false]);
}

#[test]
fn admission_expiry_hides_waiting_while_preserving_free_capacity() {
    let mut pairing = Pairing::new(PairingConfig {
        open_max_s: 1,
        ..PairingConfig::default()
    });
    open(&mut pairing, 0, [EMPTY; 5]);
    assert_eq!((pairing.view().waiting, pairing.view().free), (true, 5));
    let request = command(pairing.advance_to(1_003, Ok(())), CommandId::Dc04);
    assert_eq!(pairing.view().state, PairingState::Closing);
    assert_eq!((pairing.view().waiting, pairing.view().free), (false, 5));
    assert_eq!(request.id, CommandId::Dc04);
}

#[test]
fn duplicate_named_rows_have_no_ambiguous_unpair_action() {
    let mut pairing = Pairing::new(PairingConfig::default());
    for number in [1, 4] {
        connect(
            &mut pairing,
            number as u64 * 2,
            number,
            number as u64,
            Some("SYNTHDUPLICATE"),
        );
    }
    let view = pairing.view();
    assert!(view.row_unpair_action(&serial("SYNTHDUPLICATE")).is_none());
    assert!(
        view.trackers
            .iter()
            .all(|row| row.unpair_action().is_some())
    );
}
