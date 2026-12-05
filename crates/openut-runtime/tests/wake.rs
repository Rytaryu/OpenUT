//! Startup-only wake decisions with synthetic RF observations and explicit receipts.

use openut_command::CommandId;
use openut_dongle::decode::SlotStatus;
use openut_runtime::wake::{
    ReceivedSlots, Wake, WakeConfig, WakeFacts, WakeInput, WakeLog, WakeOutput, WakeSend,
};
use openut_runtime::{ConnId, Current, DropReason, SendOutcome, SendSeq, Slot};

fn facts() -> WakeFacts {
    WakeFacts {
        current: Current::default(),
        unpairing: [false; Slot::COUNT],
        permitted: true,
    }
}

fn p0() -> [SlotStatus; Slot::COUNT] {
    std::array::from_fn(|index| SlotStatus {
        status: if (1..=3).contains(&index) { 8 } else { 3 },
        timeout_ms: 0,
        flags: if (1..=3).contains(&index) { 0x33 } else { 0x01 },
    })
}

fn sends(output: Vec<WakeOutput>) -> Vec<WakeSend> {
    output
        .into_iter()
        .filter_map(|output| match output {
            WakeOutput::Send(send) => Some(send),
            WakeOutput::Log(_) => None,
        })
        .collect()
}

fn one(output: Vec<WakeOutput>, id: CommandId) -> WakeSend {
    let mut sends = sends(output);
    assert_eq!(sends.len(), 1);
    let send = sends.pop().unwrap();
    assert_eq!(send.id(), id);
    send
}

fn logs(output: Vec<WakeOutput>) -> Vec<WakeLog> {
    output
        .into_iter()
        .filter_map(|output| match output {
            WakeOutput::Send(_) => None,
            WakeOutput::Log(log) => Some(log),
        })
        .collect()
}

fn statuses(at_ms: u64, slots: [SlotStatus; Slot::COUNT]) -> WakeInput {
    WakeInput::Statuses(ReceivedSlots {
        received_at_us: at_ms * 1_000,
        slots,
    })
}

fn sent(wake: &mut Wake, at_ms: u64, send: WakeSend, facts: WakeFacts) -> Vec<WakeOutput> {
    if send.id() == CommandId::Dc04w {
        return wake.apply(
            at_ms,
            WakeInput::QuerySent {
                seq: send.seq(),
                sent_at_us: at_ms * 1_000,
                reply: None,
            },
            facts,
        );
    }
    wake.apply(
        at_ms,
        WakeInput::Outcome {
            send,
            outcome: SendOutcome::Sent,
        },
        facts,
    )
}

fn queried() -> (Wake, WakeSend) {
    let mut wake = Wake::new(WakeConfig::default(), 0);
    let query = one(
        wake.apply(3_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    assert!(sent(&mut wake, 3_005, query, facts()).is_empty());
    let send = one(
        wake.apply(3_006, statuses(3_006, p0()), facts()),
        CommandId::Dc03w,
    );
    (wake, send)
}

#[test]
fn p0_wakes_recorded_slots_once_after_the_actual_source_open_watch() {
    let mut wake = Wake::new(WakeConfig::default(), 8_000);
    for at_ms in [8_000, 9_000, 10_999] {
        assert!(sends(wake.apply(at_ms, WakeInput::Tick, facts())).is_empty());
    }
    let query = one(
        wake.apply(11_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    assert_eq!(query.at_ms(), 11_000);
    assert!(sent(&mut wake, 11_005, query, facts()).is_empty());
    let send = one(
        wake.apply(11_006, statuses(11_006, p0()), facts()),
        CommandId::Dc03w,
    );
    assert_eq!(send.selected(), [false, true, true, true, false]);
    assert_eq!(
        logs(sent(&mut wake, 11_007, send, facts())),
        [WakeLog::Woke(send.selected())]
    );
    assert!(wake.apply(12_006, WakeInput::Tick, facts()).is_empty());
    let refresh = one(
        wake.apply(12_007, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    assert!(refresh.is_refresh());
    assert!(sent(&mut wake, 12_008, refresh, facts()).is_empty());
    assert!(
        wake.apply(12_009, statuses(12_009, p0()), facts())
            .is_empty()
    );
    for at_ms in [12_010, 15_000, 600_000] {
        assert!(wake.apply(at_ms, statuses(at_ms, p0()), facts()).is_empty());
        assert!(wake.apply(at_ms, WakeInput::Tick, facts()).is_empty());
    }
}

#[test]
fn observed_live_connections_remove_attached_slots_and_all_connected_means_no_targets() {
    for indices in [vec![1, 3], vec![1, 2, 3]] {
        let mut wake = Wake::new(WakeConfig::default(), 0);
        let mut observed = facts();
        for index in &indices {
            observed.current.connections[*index] = Some(ConnId(10 + *index as u64));
            assert!(sends(wake.apply(1_000, WakeInput::Tick, observed)).is_empty());
        }
        let query = one(
            wake.apply(3_000, WakeInput::Tick, observed),
            CommandId::Dc04w,
        );
        sent(&mut wake, 3_005, query, observed);
        let output = wake.apply(3_006, statuses(3_006, p0()), observed);
        if indices.len() == 2 {
            assert_eq!(
                one(output, CommandId::Dc03w).selected(),
                [false, false, true, false, false]
            );
        } else {
            assert!(
                output
                    .iter()
                    .all(|output| matches!(output, WakeOutput::Log(_)))
            );
            assert_eq!(logs(output), [WakeLog::NoTargets]);
        }
    }
}

#[test]
fn an_old_snapshot_unsent_query_and_wrong_query_owner_cannot_authorize_a_wake() {
    let mut wake = Wake::new(WakeConfig::default(), 0);
    assert!(wake.apply(1_000, statuses(1_000, p0()), facts()).is_empty());
    let query = one(
        wake.apply(3_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    assert!(wake.apply(3_001, statuses(3_001, p0()), facts()).is_empty());
    let received = ReceivedSlots {
        received_at_us: 3_003_000,
        slots: p0(),
    };
    assert!(
        wake.apply(
            3_005,
            WakeInput::QuerySent {
                seq: SendSeq(query.seq().0 + 1),
                sent_at_us: 3_002_000,
                reply: Some(received),
            },
            facts()
        )
        .is_empty()
    );
    assert!(sent(&mut wake, 3_005, query, facts()).is_empty());
    // A queued reader report can be processed after the receipt while retaining
    // a capture time from before the query was sent.
    assert!(wake.apply(3_006, statuses(2_999, p0()), facts()).is_empty());
    let wake_send = one(
        wake.apply(3_007, statuses(3_007, p0()), facts()),
        CommandId::Dc03w,
    );
    assert_eq!(wake_send.selected(), [false, true, true, true, false]);
    assert!(
        wake.apply(
            3_008,
            statuses(
                3_008,
                [SlotStatus {
                    status: 3,
                    timeout_ms: 0,
                    flags: 1
                }; 5]
            ),
            facts()
        )
        .is_empty()
    );
}

#[test]
fn reply_timeout_starts_at_actual_send_and_late_reports_never_retry() {
    let mut wake = Wake::new(WakeConfig::default(), 0);
    let query = one(
        wake.apply(3_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    // A slow, serialized writer has not sent the query yet.
    assert!(wake.apply(8_000, WakeInput::Tick, facts()).is_empty());
    sent(&mut wake, 8_005, query, facts());
    assert!(
        wake.apply(9_005, WakeInput::CapturedThrough(9_005_000), facts())
            .is_empty()
    );
    assert_eq!(
        logs(wake.apply(9_006, WakeInput::CapturedThrough(9_006_000), facts())),
        [WakeLog::ReplyTimedOut]
    );
    for at_ms in [9_007, 15_000, 600_000] {
        assert!(wake.apply(at_ms, statuses(at_ms, p0()), facts()).is_empty());
        assert!(wake.apply(at_ms, WakeInput::Tick, facts()).is_empty());
    }
}

#[test]
fn the_first_reply_at_the_inclusive_deadline_is_still_usable() {
    let mut wake = Wake::new(WakeConfig::default(), 0);
    let query = one(
        wake.apply(3_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    sent(&mut wake, 3_005, query, facts());
    assert_eq!(
        one(
            wake.apply(4_005, statuses(4_005, p0()), facts()),
            CommandId::Dc03w
        )
        .selected(),
        [false, true, true, true, false]
    );
}

#[test]
fn only_records_not_current_state_sleep_or_connecting_bits_select_targets() {
    let mut wake = Wake::new(WakeConfig::default(), 0);
    let mut observed = facts();
    observed.unpairing[2] = true;
    let query = one(
        wake.apply(3_000, WakeInput::Tick, observed),
        CommandId::Dc04w,
    );
    sent(&mut wake, 3_005, query, observed);
    let slots = [
        SlotStatus {
            status: 8,
            timeout_ms: 0,
            flags: 0x01,
        },
        SlotStatus {
            status: 8,
            timeout_ms: 0,
            flags: 0x06,
        },
        SlotStatus {
            status: 3,
            timeout_ms: 0,
            flags: 0x33,
        },
        SlotStatus {
            status: 5,
            timeout_ms: u16::MAX,
            flags: 0x0a,
        },
        SlotStatus {
            status: 3,
            timeout_ms: 1,
            flags: 0x03,
        },
    ];
    let send = one(
        wake.apply(3_006, statuses(3_006, slots), observed),
        CommandId::Dc03w,
    );
    assert_eq!(send.selected(), [false, false, false, true, true]);
}

#[test]
fn empty_record_tables_finish_without_a_wake_and_without_later_rearming() {
    let mut wake = Wake::new(WakeConfig::default(), 0);
    let query = one(
        wake.apply(3_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    sent(&mut wake, 3_005, query, facts());
    let output = wake.apply(
        3_006,
        statuses(
            3_006,
            [SlotStatus {
                status: 3,
                timeout_ms: 0,
                flags: 1,
            }; 5],
        ),
        facts(),
    );
    assert!(
        output
            .iter()
            .all(|output| matches!(output, WakeOutput::Log(_)))
    );
    assert_eq!(logs(output), [WakeLog::NoTargets]);
    assert!(
        wake.apply(10_000, statuses(10_000, p0()), facts())
            .is_empty()
    );
    assert!(wake.apply(600_000, WakeInput::Tick, facts()).is_empty());
}

#[test]
fn disabling_or_losing_permission_stops_the_sequence_for_the_whole_session() {
    let mut disabled = Wake::new(
        WakeConfig {
            enabled: false,
            ..WakeConfig::default()
        },
        0,
    );
    let output = disabled.apply(0, WakeInput::Tick, facts());
    assert!(
        output
            .iter()
            .all(|output| matches!(output, WakeOutput::Log(_)))
    );
    assert_eq!(logs(output), [WakeLog::Disabled]);
    assert!(disabled.apply(600_000, WakeInput::Tick, facts()).is_empty());
    for stop_at in [0, 2_999, 3_001] {
        let mut wake = Wake::new(WakeConfig::default(), 0);
        if stop_at > 3_000 {
            let query = one(
                wake.apply(3_000, WakeInput::Tick, facts()),
                CommandId::Dc04w,
            );
            sent(&mut wake, 3_000, query, facts());
        }
        let mut stopped = facts();
        stopped.permitted = false;
        assert!(sends(wake.apply(stop_at, WakeInput::Tick, stopped)).is_empty());
        assert!(sends(wake.apply(10_000, statuses(10_000, p0()), facts())).is_empty());
        assert!(sends(wake.apply(600_000, WakeInput::Tick, facts())).is_empty());
    }
}

#[test]
fn main_thread_recheck_removes_connections_and_remembers_unpair_after_the_reply() {
    let (mut wake, send) = queried();
    let mut changed = facts();
    changed.current.connections[1] = Some(ConnId(40));
    let narrowed = wake
        .recheck(send, changed)
        .expect("two remaining recorded slots");
    assert_eq!(narrowed.seq(), send.seq());
    assert_eq!(narrowed.selected(), [false, false, true, true, false]);
    wake.apply(
        3_007,
        WakeInput::UnpairPressed(Slot::new(2).unwrap()),
        changed,
    );
    // The operation may have ended by handoff, but this startup wake still excludes it.
    let narrowed = wake
        .recheck(narrowed, changed)
        .expect("one remaining recorded slot");
    assert_eq!(narrowed.selected(), [false, false, false, true, false]);
    let output = sent(&mut wake, 3_008, narrowed, changed);
    assert!(logs(output).contains(&WakeLog::Woke(narrowed.selected())));

    let (mut wake, send) = queried();
    let mut changed = facts();
    for (index, connection) in changed
        .current
        .connections
        .iter_mut()
        .enumerate()
        .take(4)
        .skip(1)
    {
        *connection = Some(ConnId(50 + index as u64));
    }
    assert!(wake.recheck(send, changed).is_none());
    assert!(sends(wake.apply(3_010, WakeInput::Tick, changed)).is_empty());
    assert!(
        wake.apply(600_000, statuses(600_000, p0()), facts())
            .is_empty()
    );
}

#[test]
fn stop_keeps_late_physical_evidence_without_resending_or_rearming() {
    let (mut wake, send) = queried();
    assert!(sends(wake.apply(3_007, WakeInput::Stop, facts())).is_empty());
    let output = sent(&mut wake, 3_008, send, facts());
    assert!(logs(output).contains(&WakeLog::Woke(send.selected())));
    assert!(
        wake.apply(
            3_009,
            WakeInput::Outcome {
                send,
                outcome: SendOutcome::Sent
            },
            facts()
        )
        .is_empty()
    );
    assert!(wake.apply(600_000, WakeInput::Tick, facts()).is_empty());
}

#[test]
fn failed_query_or_wake_never_retries() {
    for outcome in [
        SendOutcome::Failed,
        SendOutcome::Dropped(DropReason::Stopped),
    ] {
        let mut wake = Wake::new(WakeConfig::default(), 0);
        let query = one(
            wake.apply(3_000, WakeInput::Tick, facts()),
            CommandId::Dc04w,
        );
        assert!(
            sends(wake.apply(
                3_005,
                WakeInput::Outcome {
                    send: query,
                    outcome
                },
                facts()
            ))
            .is_empty()
        );
        assert!(
            wake.apply(10_000, statuses(10_000, p0()), facts())
                .is_empty()
        );
        assert!(wake.apply(600_000, WakeInput::Tick, facts()).is_empty());

        let (mut wake, send) = queried();
        let output = wake.apply(3_007, WakeInput::Outcome { send, outcome }, facts());
        assert!(
            !logs(output)
                .iter()
                .any(|log| matches!(log, WakeLog::Woke(_)))
        );
        assert!(wake.apply(600_000, WakeInput::Tick, facts()).is_empty());
    }
}

#[test]
fn too_many_statuses_before_the_query_receipt_abandon_wake_without_using_a_later_reply() {
    let mut wake = Wake::new(WakeConfig::default(), 0);
    let query = one(
        wake.apply(3_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    for received_at_us in 3_000_001..=3_000_065 {
        assert!(
            wake.apply(
                3_001,
                WakeInput::Statuses(ReceivedSlots {
                    received_at_us,
                    slots: p0(),
                }),
                facts()
            )
            .is_empty()
        );
    }
    assert!(
        wake.apply(
            3_010,
            WakeInput::QuerySent {
                seq: query.seq(),
                sent_at_us: 3_000_000,
                reply: Some(ReceivedSlots {
                    received_at_us: 3_010_000,
                    slots: p0(),
                }),
            },
            facts()
        )
        .is_empty()
    );
    assert!(wake.apply(3_011, statuses(3_011, p0()), facts()).is_empty());
    assert!(wake.apply(5_000, WakeInput::Tick, facts()).is_empty());
}
