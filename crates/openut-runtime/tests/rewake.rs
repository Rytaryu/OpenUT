//! RC-3 synthetic cut notices, status replies and timestamped transport receipts.

use openut_command::CommandId;
use openut_dongle::decode::SlotStatus;
use openut_runtime::wake::{
    ReceivedSlots, Wake, WakeConfig, WakeFacts, WakeInput, WakeLog, WakeOutput, WakeSend,
};
use openut_runtime::{ConnId, Current, DropReason, SendOutcome, Slot};

fn slot(number: u8) -> Slot {
    Slot::new(number).unwrap()
}
fn facts() -> WakeFacts {
    WakeFacts {
        current: Current::default(),
        unpairing: [false; Slot::COUNT],
        permitted: true,
    }
}
fn statuses(recorded: &[u8], status: u8, flags: u8) -> [SlotStatus; Slot::COUNT] {
    std::array::from_fn(|index| SlotStatus {
        status: if recorded.contains(&(index as u8)) {
            status
        } else {
            3
        },
        timeout_ms: 0,
        flags: if recorded.contains(&(index as u8)) {
            flags
        } else {
            1
        },
    })
}
fn sends(output: Vec<WakeOutput>) -> Vec<WakeSend> {
    output
        .into_iter()
        .filter_map(|row| match row {
            WakeOutput::Send(send) => Some(send),
            _ => None,
        })
        .collect()
}
fn only(output: Vec<WakeOutput>, id: CommandId) -> WakeSend {
    let sends = sends(output);
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0].id(), id);
    sends[0]
}
fn receipt(wake: &mut Wake, at: u64, send: WakeSend, facts: WakeFacts) -> Vec<WakeOutput> {
    wake.apply(
        at,
        WakeInput::Outcome {
            send,
            outcome: SendOutcome::Sent,
        },
        facts,
    )
}
fn reply(
    wake: &mut Wake,
    at: u64,
    query: WakeSend,
    slots: [SlotStatus; Slot::COUNT],
    facts: WakeFacts,
) -> Vec<WakeOutput> {
    let output = wake.apply(
        at,
        WakeInput::QuerySent {
            seq: query.seq(),
            sent_at_us: at * 1_000,
            reply: Some(ReceivedSlots {
                received_at_us: at * 1_000,
                slots,
            }),
        },
        facts,
    );
    assert!(
        output.is_empty(),
        "feature reply waits for reader watermark"
    );
    wake.apply(at, WakeInput::CapturedThrough(at * 1_000), facts)
}
fn ready() -> Wake {
    let mut wake = Wake::new(WakeConfig::default(), 0);
    let query = only(
        wake.apply(3_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    let output = reply(&mut wake, 3_001, query, statuses(&[], 0, 0), facts());
    assert_eq!(output, vec![WakeOutput::Log(WakeLog::NoTargets)]);
    wake
}
fn cut(wake: &mut Wake, at: u64, number: u8) {
    assert!(sends(wake.apply(at, WakeInput::Disconnected(slot(number)), facts())).is_empty());
}
fn complete_refresh(wake: &mut Wake, at: u64) {
    let query = only(wake.apply(at, WakeInput::Tick, facts()), CommandId::Dc04w);
    assert!(query.is_refresh());
    assert!(reply(wake, at, query, statuses(&[], 0, 0), facts()).is_empty());
}

#[test]
fn a_cut_is_debounced_then_only_recorded_vacant_slots_are_woken() {
    let mut wake = ready();
    cut(&mut wake, 12_000, 4);
    assert_eq!(wake.next_deadline_ms(), Some(13_000));
    assert!(sends(wake.apply(12_999, WakeInput::Tick, facts())).is_empty());
    let query = only(
        wake.apply(13_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    assert!(query.is_rewake());
    let mut observed = facts();
    observed.current.connections[1] = Some(ConnId(2));
    observed.current.connections[2] = Some(ConnId(3));
    let send = only(
        reply(
            &mut wake,
            13_005,
            query,
            statuses(&[1, 2, 4], 8, 0x32),
            observed,
        ),
        CommandId::Dc03w,
    );
    assert_eq!(send.selected(), [false, false, false, false, true]);
    assert_eq!(
        receipt(&mut wake, 13_008, send, observed),
        vec![WakeOutput::Log(WakeLog::Rewoke(send.selected()))]
    );
}

#[test]
fn three_cuts_one_hundred_ms_apart_share_one_query_and_mask() {
    let mut wake = ready();
    for (at, number) in [(12_000, 1), (12_100, 2), (12_200, 4)] {
        cut(&mut wake, at, number);
    }
    assert!(sends(wake.apply(13_199, WakeInput::Tick, facts())).is_empty());
    let query = only(
        wake.apply(13_200, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    let send = only(
        reply(
            &mut wake,
            13_201,
            query,
            statuses(&[1, 2, 4], 8, 0x32),
            facts(),
        ),
        CommandId::Dc03w,
    );
    assert_eq!(send.selected(), [false, true, true, false, true]);
    receipt(&mut wake, 13_202, send, facts());
    complete_refresh(&mut wake, 14_202);
    assert!(sends(wake.apply(100_000, WakeInput::Tick, facts())).is_empty());
}

#[test]
fn outcome_based_gap_includes_startup_and_accepts_its_exact_boundary() {
    let mut wake = Wake::new(WakeConfig::default(), 0);
    let query = only(
        wake.apply(3_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    let startup = only(
        reply(&mut wake, 3_001, query, statuses(&[4], 8, 0x32), facts()),
        CommandId::Dc03w,
    );
    receipt(&mut wake, 10_000, startup, facts());
    cut(&mut wake, 10_100, 4);
    cut(&mut wake, 10_200, 3);
    assert_eq!(wake.next_deadline_ms(), Some(11_000));
    complete_refresh(&mut wake, 11_000);
    assert_eq!(wake.next_deadline_ms(), Some(15_000));
    assert!(sends(wake.apply(14_999, WakeInput::Tick, facts())).is_empty());
    let query = only(
        wake.apply(15_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    let send = only(
        reply(
            &mut wake,
            15_001,
            query,
            statuses(&[3, 4], 8, 0x32),
            facts(),
        ),
        CommandId::Dc03w,
    );
    receipt(&mut wake, 15_002, send, facts());
    cut(&mut wake, 15_003, 4);
    assert_eq!(wake.next_deadline_ms(), Some(16_002));
    complete_refresh(&mut wake, 16_002);
    assert_eq!(wake.next_deadline_ms(), Some(20_002));
    assert!(sends(wake.apply(20_001, WakeInput::Tick, facts())).is_empty());
    only(
        wake.apply(20_002, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
}

#[test]
fn startup_snapshot_consumes_cuts_it_already_covers() {
    let mut wake = Wake::new(WakeConfig::default(), 0);
    cut(&mut wake, 1_000, 4);
    let query = only(
        wake.apply(3_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    let send = only(
        reply(&mut wake, 3_001, query, statuses(&[4], 8, 0x32), facts()),
        CommandId::Dc03w,
    );
    receipt(&mut wake, 3_002, send, facts());
    complete_refresh(&mut wake, 4_002);
    assert!(sends(wake.apply(100_000, WakeInput::Tick, facts())).is_empty());
    cut(&mut wake, 100_001, 4);
    only(
        wake.apply(101_001, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
}

#[test]
fn cuts_after_startup_snapshot_are_kept_until_startup_receipt() {
    let mut wake = Wake::new(WakeConfig::default(), 0);
    let query = only(
        wake.apply(3_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    let send = only(
        reply(&mut wake, 3_001, query, statuses(&[4], 8, 0x32), facts()),
        CommandId::Dc03w,
    );
    cut(&mut wake, 3_002, 3);
    assert!(sends(wake.apply(9_000, WakeInput::Tick, facts())).is_empty());
    receipt(&mut wake, 9_001, send, facts());
    assert_eq!(wake.next_deadline_ms(), Some(10_001));
    complete_refresh(&mut wake, 10_001);
    assert_eq!(wake.next_deadline_ms(), Some(14_001));
    only(
        wake.apply(14_001, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
}

#[test]
fn pairing_closing_and_setup_pause_until_fully_finished_then_restart_delay() {
    for end in [20_000, 30_000] {
        let mut wake = ready();
        wake.apply(11_000, WakeInput::RewakePaused(true), facts());
        let first = wake.apply(12_000, WakeInput::Disconnected(slot(4)), facts());
        assert_eq!(first, vec![WakeOutput::Log(WakeLog::RewakeWaiting)]);
        assert!(wake.apply(end - 1, WakeInput::Tick, facts()).is_empty());
        assert_eq!(wake.next_deadline_ms(), None);
        assert!(
            wake.apply(end, WakeInput::RewakePaused(false), facts())
                .is_empty()
        );
        assert!(wake.apply(end + 999, WakeInput::Tick, facts()).is_empty());
        only(
            wake.apply(end + 1_000, WakeInput::Tick, facts()),
            CommandId::Dc04w,
        );
    }
}

#[test]
fn pause_cancels_a_queued_rewake_query_and_ignores_its_late_reply() {
    let mut wake = ready();
    cut(&mut wake, 12_000, 4);
    let query = only(
        wake.apply(13_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    wake.apply(13_001, WakeInput::RewakePaused(true), facts());
    assert!(wake.recheck(query, facts()).is_none());
    assert!(reply(&mut wake, 13_002, query, statuses(&[4], 8, 0x32), facts()).is_empty());
    wake.apply(20_000, WakeInput::RewakePaused(false), facts());
    let next = only(
        wake.apply(21_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    assert_ne!(next.seq(), query.seq());
}

#[test]
fn a_and_b_rechecks_remove_connections_and_unpair_operations() {
    let mut wake = ready();
    cut(&mut wake, 12_000, 4);
    let query = only(
        wake.apply(13_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    let send = only(
        reply(
            &mut wake,
            13_001,
            query,
            statuses(&[1, 4], 8, 0x32),
            facts(),
        ),
        CommandId::Dc03w,
    );
    let mut connected = facts();
    connected.current.connections[4] = Some(ConnId(9));
    let narrowed = wake.recheck(send, connected).unwrap();
    assert_eq!(narrowed.selected(), [false, true, false, false, false]);
    let mut unpairing = connected;
    unpairing.unpairing[1] = true;
    assert!(wake.recheck(narrowed, unpairing).is_none());
    assert_eq!(
        openut_runtime::Validity::VacantSlots(send.selected())
            .check_slot(slot(4), &connected.current),
        Err(DropReason::SlotConnected)
    );
}

#[test]
fn missing_reply_logs_once_and_requires_another_cut() {
    let mut wake = ready();
    cut(&mut wake, 12_000, 4);
    let query = only(
        wake.apply(13_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    wake.apply(
        13_001,
        WakeInput::QuerySent {
            seq: query.seq(),
            sent_at_us: 13_001_000,
            reply: None,
        },
        facts(),
    );
    assert!(
        wake.apply(14_001, WakeInput::CapturedThrough(14_001_000), facts())
            .is_empty()
    );
    assert_eq!(
        wake.apply(14_002, WakeInput::CapturedThrough(14_002_000), facts()),
        vec![WakeOutput::Log(WakeLog::RewakeReplyTimedOut)]
    );
    assert!(wake.apply(100_000, WakeInput::Tick, facts()).is_empty());
    cut(&mut wake, 100_001, 4);
    only(
        wake.apply(101_001, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
}

#[test]
fn failed_query_and_failed_wake_never_retry_without_a_new_cut() {
    for fail_query in [true, false] {
        let mut wake = ready();
        cut(&mut wake, 12_000, 4);
        let query = only(
            wake.apply(13_000, WakeInput::Tick, facts()),
            CommandId::Dc04w,
        );
        let send = if fail_query {
            query
        } else {
            only(
                reply(&mut wake, 13_001, query, statuses(&[4], 8, 0x32), facts()),
                CommandId::Dc03w,
            )
        };
        wake.apply(
            13_002,
            WakeInput::Outcome {
                send,
                outcome: SendOutcome::Failed,
            },
            facts(),
        );
        assert!(wake.apply(100_000, WakeInput::Tick, facts()).is_empty());
    }
}

#[test]
fn disabled_rewake_preserves_startup_and_suppresses_all_later_cuts() {
    let mut wake = Wake::new(WakeConfig::default(), 0).with_rewake(false);
    let query = only(
        wake.apply(3_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    let send = only(
        reply(&mut wake, 3_001, query, statuses(&[4], 8, 0x32), facts()),
        CommandId::Dc03w,
    );
    receipt(&mut wake, 3_002, send, facts());
    complete_refresh(&mut wake, 4_002);
    cut(&mut wake, 12_000, 4);
    assert!(wake.apply(100_000, WakeInput::Tick, facts()).is_empty());
    let mut disabled = Wake::new(
        WakeConfig {
            enabled: false,
            ..WakeConfig::default()
        },
        0,
    );
    assert!(sends(disabled.apply(12_000, WakeInput::Disconnected(slot(4)), facts())).is_empty());
    assert!(disabled.apply(100_000, WakeInput::Tick, facts()).is_empty());
}

#[test]
fn global_stop_hub_or_missing_dongle_cancel_pending_rewake_permanently() {
    for stop_input in [true, false] {
        let mut wake = ready();
        cut(&mut wake, 12_000, 4);
        let mut blocked = facts();
        blocked.permitted = false;
        assert!(
            sends(wake.apply(
                12_500,
                if stop_input {
                    WakeInput::Stop
                } else {
                    WakeInput::Tick
                },
                if stop_input { facts() } else { blocked }
            ))
            .is_empty()
        );
        assert!(wake.apply(100_000, WakeInput::Tick, facts()).is_empty());
    }
}

#[test]
fn sixty_seconds_of_reconnects_never_exceed_twelve_wake_sends() {
    let mut wake = ready();
    let mut count = 0;
    for at in (10_000..70_000).step_by(100) {
        if at % 5_000 == 0 {
            cut(&mut wake, at, 4);
        }
        for query in sends(wake.apply(at, WakeInput::Tick, facts())) {
            assert_eq!(query.id(), CommandId::Dc04w);
            if query.is_refresh() {
                assert!(reply(&mut wake, at, query, statuses(&[4], 8, 0x32), facts()).is_empty());
                continue;
            }
            let send = only(
                reply(&mut wake, at, query, statuses(&[4], 8, 0x32), facts()),
                CommandId::Dc03w,
            );
            receipt(&mut wake, at, send, facts());
            count += 1;
        }
    }
    assert!((10..=12).contains(&count), "observed {count} wake sends");
}

fn departing(number: u8, conn: ConnId) -> WakeFacts {
    let mut current = facts();
    current.current.connections[usize::from(number)] = Some(conn);
    current.current.latest_connections[usize::from(number)] = Some(conn);
    current.current.departing[usize::from(number)] = true;
    current
}

#[test]
fn departure_notice_wakes_exactly_its_connection_once_without_waiting_for_startup() {
    let mut wake = Wake::new(WakeConfig::default(), 0);
    let observed = departing(4, ConnId(40));
    let notice = WakeInput::Departing {
        slot: slot(4),
        conn: ConnId(40),
    };
    let send = only(wake.apply(1_000, notice, observed), CommandId::Dc03p);
    assert_eq!(send.at_ms(), 1_000);
    assert_eq!(send.departure(), Some((slot(4), ConnId(40))));
    assert_eq!(send.selected(), [false, false, false, false, true]);
    assert!(!send.is_rewake());
    assert_eq!(
        send.build().is_some(),
        cfg!(feature = "unverified-commands")
    );
    assert!(wake.apply(1_001, notice, observed).is_empty());
    assert_eq!(
        receipt(&mut wake, 1_002, send, observed),
        vec![WakeOutput::Log(WakeLog::DepartureWoke(slot(4)))]
    );
    assert_eq!(
        wake.departure_outcome(slot(4), ConnId(40)),
        Some(SendOutcome::Sent)
    );
    assert_eq!(wake.departure_outcome(slot(4), ConnId(41)), None);
    assert!(wake.apply(1_003, notice, observed).is_empty());
    // This command is independent of the startup query and its one-shot mask.
    let startup = only(
        wake.apply(3_000, WakeInput::Tick, observed),
        CommandId::Dc04w,
    );
    assert!(!startup.is_rewake());
}

#[test]
fn fast_cut_after_power_notice_rechecks_then_rewakes_state_five_flag_0a() {
    let mut wake = ready();
    let observed = departing(4, ConnId(40));
    let poke = only(
        wake.apply(
            12_000,
            WakeInput::Departing {
                slot: slot(4),
                conn: ConnId(40),
            },
            observed,
        ),
        CommandId::Dc03p,
    );
    let mut cut_facts = observed;
    cut_facts.current.connections[4] = None;
    cut_facts.current.departing[4] = false;
    assert_eq!(wake.recheck(poke, cut_facts), Some(poke));
    assert!(
        wake.apply(12_008, WakeInput::Disconnected(slot(4)), cut_facts)
            .is_empty()
    );
    receipt(&mut wake, 12_009, poke, cut_facts);
    assert!(wake.apply(13_007, WakeInput::Tick, cut_facts).is_empty());
    let query = only(
        wake.apply(13_008, WakeInput::Tick, cut_facts),
        CommandId::Dc04w,
    );
    let send = only(
        reply(&mut wake, 13_010, query, statuses(&[4], 5, 0x0a), cut_facts),
        CommandId::Dc03w,
    );
    assert_eq!(send.selected(), [false, false, false, false, true]);
}

#[test]
fn queued_departure_allows_pairing_pause_but_rejects_changed_connection_and_stop() {
    let mut wake = ready();
    let observed = departing(4, ConnId(40));
    let send = only(
        wake.apply(
            12_000,
            WakeInput::Departing {
                slot: slot(4),
                conn: ConnId(40),
            },
            observed,
        ),
        CommandId::Dc03p,
    );
    wake.apply(12_001, WakeInput::RewakePaused(true), observed);
    assert_eq!(wake.recheck(send, observed), Some(send));
    let new = departing(4, ConnId(41));
    assert!(wake.recheck(send, new).is_none());
    let mut new_cut = new;
    new_cut.current.connections[4] = None;
    new_cut.current.departing[4] = false;
    assert!(wake.recheck(send, new_cut).is_none());
    wake.apply(12_002, WakeInput::Stop, observed);
    assert!(wake.recheck(send, observed).is_none());
    // An in-flight physical outcome is retained even after stop.
    assert_eq!(
        receipt(&mut wake, 12_003, send, observed),
        vec![WakeOutput::Log(WakeLog::DepartureWoke(slot(4)))]
    );
}

#[test]
fn departure_requires_an_actual_departing_connection_and_never_retries_a_drop() {
    let mut wake = ready();
    let observed = departing(4, ConnId(40));
    assert!(
        wake.apply(
            12_000,
            WakeInput::Departing {
                slot: slot(3),
                conn: ConnId(40)
            },
            observed
        )
        .is_empty()
    );
    let mut still_active = observed;
    still_active.current.departing[4] = false;
    assert!(
        wake.apply(
            12_000,
            WakeInput::Departing {
                slot: slot(4),
                conn: ConnId(40)
            },
            still_active
        )
        .is_empty()
    );
    let send = only(
        wake.apply(
            12_000,
            WakeInput::Departing {
                slot: slot(4),
                conn: ConnId(40),
            },
            observed,
        ),
        CommandId::Dc03p,
    );
    wake.apply(
        12_001,
        WakeInput::Outcome {
            send,
            outcome: SendOutcome::Dropped(DropReason::Disconnected),
        },
        observed,
    );
    assert_eq!(
        wake.departure_outcome(slot(4), ConnId(40)),
        Some(SendOutcome::Dropped(DropReason::Disconnected))
    );
    assert!(
        wake.apply(
            12_002,
            WakeInput::Departing {
                slot: slot(4),
                conn: ConnId(40)
            },
            observed
        )
        .is_empty()
    );
    assert!(wake.apply(100_000, WakeInput::Tick, observed).is_empty());
    let next = departing(4, ConnId(41));
    only(
        wake.apply(
            100_001,
            WakeInput::Departing {
                slot: slot(4),
                conn: ConnId(41),
            },
            next,
        ),
        CommandId::Dc03p,
    );
}

#[test]
fn each_disabled_or_busy_gate_logs_one_suppressed_notice_and_never_pokes() {
    use openut_runtime::wake::DepartureSkip;
    for reason in [
        DepartureSkip::Disabled,
        DepartureSkip::Paused,
        DepartureSkip::PowerExit,
        DepartureSkip::Stopped,
    ] {
        let mut wake = ready();
        let mut observed = departing(4, ConnId(40));
        match reason {
            DepartureSkip::Disabled => wake = wake.with_rewake(false),
            DepartureSkip::Paused => {
                wake.apply(11_000, WakeInput::RewakePaused(true), observed);
            }
            DepartureSkip::PowerExit => {
                wake.apply(11_000, WakeInput::PowerExit, observed);
            }
            DepartureSkip::Stopped => observed.permitted = false,
        }
        let notice = WakeInput::Departing {
            slot: slot(4),
            conn: ConnId(40),
        };
        assert_eq!(
            wake.apply(12_000, notice, observed),
            vec![WakeOutput::Log(WakeLog::DepartureSkipped {
                slot: slot(4),
                reason
            })]
        );
        assert!(wake.apply(12_001, notice, observed).is_empty());
        assert_eq!(wake.departure_outcome(slot(4), ConnId(40)), None);
    }
    let mut wake = Wake::new(
        WakeConfig {
            enabled: false,
            ..WakeConfig::default()
        },
        0,
    );
    let observed = departing(4, ConnId(40));
    let rows = wake.apply(
        1_000,
        WakeInput::Departing {
            slot: slot(4),
            conn: ConnId(40),
        },
        observed,
    );
    assert_eq!(
        rows,
        vec![
            WakeOutput::Log(WakeLog::Disabled),
            WakeOutput::Log(WakeLog::DepartureSkipped {
                slot: slot(4),
                reason: DepartureSkip::Disabled
            })
        ]
    );
}

#[test]
fn departure_pokes_ignore_the_gap_without_extending_it() {
    let mut wake = ready();
    cut(&mut wake, 12_000, 1);
    let query = only(
        wake.apply(13_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    let send = only(
        reply(&mut wake, 13_001, query, statuses(&[1], 8, 0x32), facts()),
        CommandId::Dc03w,
    );
    receipt(&mut wake, 13_002, send, facts());
    let observed = departing(4, ConnId(40));
    let poke = only(
        wake.apply(
            14_002,
            WakeInput::Departing {
                slot: slot(4),
                conn: ConnId(40),
            },
            observed,
        ),
        CommandId::Dc03p,
    );
    let refresh = only(receipt(&mut wake, 14_003, poke, observed), CommandId::Dc04w);
    assert!(refresh.is_refresh());
    assert!(reply(&mut wake, 14_004, refresh, statuses(&[], 0, 0), observed).is_empty());
    cut(&mut wake, 14_010, 4);
    assert_eq!(wake.next_deadline_ms(), Some(18_002));
    only(
        wake.apply(18_002, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
}

#[test]
fn departure_alone_also_excludes_a_slot_from_startup_and_rewake_masks() {
    let mut wake = ready();
    cut(&mut wake, 12_000, 1);
    let query = only(
        wake.apply(13_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    let mut observed = facts();
    observed.current.departing[4] = true;
    let send = only(
        reply(
            &mut wake,
            13_001,
            query,
            statuses(&[1, 4], 8, 0x32),
            observed,
        ),
        CommandId::Dc03w,
    );
    assert_eq!(send.selected(), [false, true, false, false, false]);
    observed.current.departing[1] = true;
    assert!(wake.recheck(send, observed).is_none());
}

#[test]
fn pause_after_a_wake_decision_keeps_newer_cuts_until_its_delayed_receipt() {
    for outcome in [
        SendOutcome::Sent,
        SendOutcome::Dropped(DropReason::SlotChanged),
    ] {
        for new_cut in [false, true] {
            let mut wake = ready();
            cut(&mut wake, 12_000, 4);
            let query = only(
                wake.apply(13_000, WakeInput::Tick, facts()),
                CommandId::Dc04w,
            );
            let send = only(
                reply(&mut wake, 13_001, query, statuses(&[4], 8, 0x32), facts()),
                CommandId::Dc03w,
            );
            wake.apply(13_002, WakeInput::RewakePaused(true), facts());
            if new_cut {
                cut(&mut wake, 13_003, 4);
            }
            wake.apply(14_000, WakeInput::RewakePaused(false), facts());
            assert!(wake.apply(15_000, WakeInput::Tick, facts()).is_empty());
            wake.apply(15_001, WakeInput::Outcome { send, outcome }, facts());
            if outcome == SendOutcome::Sent {
                assert_eq!(wake.next_deadline_ms(), Some(16_001));
                complete_refresh(&mut wake, 16_001);
            }
            let expected = if outcome == SendOutcome::Sent && !new_cut {
                None
            } else {
                Some(20_001)
            };
            assert_eq!(wake.next_deadline_ms(), expected);
            if expected.is_some() {
                only(
                    wake.apply(20_001, WakeInput::Tick, facts()),
                    CommandId::Dc04w,
                );
            }
        }
    }
}

#[test]
fn pausing_a_feature_reply_before_reader_catchup_cannot_authorize_an_old_wake() {
    let mut wake = ready();
    cut(&mut wake, 12_000, 4);
    let query = only(
        wake.apply(13_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    assert!(
        wake.apply(
            13_010,
            WakeInput::QuerySent {
                seq: query.seq(),
                sent_at_us: 13_001_000,
                reply: Some(ReceivedSlots {
                    received_at_us: 13_005_000,
                    slots: statuses(&[4], 8, 0x32)
                })
            },
            facts()
        )
        .is_empty()
    );
    wake.apply(13_011, WakeInput::RewakePaused(true), facts());
    assert!(
        wake.apply(13_012, WakeInput::CapturedThrough(13_012_000), facts())
            .is_empty()
    );
    wake.apply(20_000, WakeInput::RewakePaused(false), facts());
    let next = only(
        wake.apply(21_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    assert_ne!(next.seq(), query.seq());
}
