//! Waiting guidance uses startup receipts and the latest synthetic RF observation.

use openut_command::CommandId;
use openut_dongle::decode::SlotStatus;
use openut_runtime::wake::{
    ReceivedSlots, StartupWakeOutcome, Wake, WakeConfig, WakeFacts, WakeInput, WakeLog, WakeOutput,
    WakeSend, WakeView,
};
use openut_runtime::{Config, ConnId, Current, DropReason, Runtime, SendOutcome, SendSeq, Slot};

const EMPTY: SlotStatus = SlotStatus {
    status: 3,
    timeout_ms: 0,
    flags: 0,
};

fn facts() -> WakeFacts {
    WakeFacts {
        current: Current::default(),
        unpairing: [false; Slot::COUNT],
        permitted: true,
    }
}

fn table(status: u8, flags: u8) -> [SlotStatus; Slot::COUNT] {
    let mut slots = [EMPTY; Slot::COUNT];
    slots[2] = SlotStatus {
        status,
        timeout_ms: u16::MAX,
        flags,
    };
    slots
}

fn statuses(received_at_us: u64, slots: [SlotStatus; Slot::COUNT]) -> WakeInput {
    WakeInput::Statuses(ReceivedSlots {
        received_at_us,
        slots,
    })
}

fn only_send(outputs: Vec<WakeOutput>, id: CommandId) -> WakeSend {
    let sends: Vec<_> = outputs
        .into_iter()
        .filter_map(|output| match output {
            WakeOutput::Send(send) => Some(send),
            WakeOutput::Log(_) => None,
        })
        .collect();
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0].id(), id);
    sends[0]
}

fn query(wake: &mut Wake) -> WakeSend {
    only_send(
        wake.apply(3_000, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    )
}

fn query_sent(wake: &mut Wake, at_ms: u64, query: WakeSend) {
    assert!(
        wake.apply(
            at_ms,
            WakeInput::QuerySent {
                seq: query.seq(),
                sent_at_us: at_ms * 1_000,
                reply: None,
            },
            facts(),
        )
        .is_empty()
    );
}

fn outcome(wake: &mut Wake, at_ms: u64, send: WakeSend, outcome: SendOutcome) -> Vec<WakeOutput> {
    wake.apply(at_ms, WakeInput::Outcome { send, outcome }, facts())
}

fn queued_wake() -> (Wake, WakeSend) {
    let mut wake = Wake::new(WakeConfig::default(), 0);
    let request = query(&mut wake);
    query_sent(&mut wake, 3_001, request);
    let send = only_send(
        wake.apply(3_002, statuses(3_002_000, table(5, 2)), facts()),
        CommandId::Dc03w,
    );
    (wake, send)
}

#[test]
fn startup_stays_pending_until_the_actual_wake_receipt() {
    let mut wake = Wake::new(WakeConfig::default(), 0);
    assert_eq!(
        wake.view(),
        WakeView {
            startup: StartupWakeOutcome::Pending,
            recorded_slots: None,
        }
    );
    assert!(wake.apply(2_999, WakeInput::Tick, facts()).is_empty());
    let request = query(&mut wake);
    assert_eq!(wake.view().startup, StartupWakeOutcome::Pending);
    query_sent(&mut wake, 3_001, request);
    assert_eq!(wake.view().startup, StartupWakeOutcome::Pending);
    let send = only_send(
        wake.apply(3_002, statuses(3_002_000, table(8, 0x32)), facts()),
        CommandId::Dc03w,
    );
    assert_eq!(wake.view().startup, StartupWakeOutcome::Pending);
    assert_eq!(wake.view().recorded_slots, Some(true));
    assert_eq!(
        outcome(&mut wake, 3_003, send, SendOutcome::Sent),
        [WakeOutput::Log(WakeLog::Woke(send.selected()))]
    );
    assert_eq!(wake.view().startup, StartupWakeOutcome::Woken);
    assert!(outcome(&mut wake, 3_004, send, SendOutcome::Failed).is_empty());
    assert_eq!(wake.view().startup, StartupWakeOutcome::Woken);
}

#[test]
fn a_reply_without_a_selected_target_needs_no_wake() {
    for (slots, recorded, observed) in [
        ([EMPTY; Slot::COUNT], false, facts()),
        (table(6, 6), true, facts()),
        (table(8, 2), true, {
            let mut observed = facts();
            observed.current.connections[2] = Some(ConnId(1));
            observed
        }),
        (table(5, 2), true, {
            let mut observed = facts();
            observed.unpairing[2] = true;
            observed
        }),
    ] {
        let mut wake = Wake::new(WakeConfig::default(), 0);
        let request = query(&mut wake);
        query_sent(&mut wake, 3_001, request);
        assert_eq!(
            wake.apply(3_002, statuses(3_002_000, slots), observed),
            [WakeOutput::Log(WakeLog::NoTargets)]
        );
        assert_eq!(wake.view().startup, StartupWakeOutcome::NotNeeded);
        assert_eq!(wake.view().recorded_slots, Some(recorded));
    }
}

#[test]
fn only_prepare_a_filtering_every_target_counts_as_not_needed() {
    for exclusion in 0..4 {
        let (mut wake, send) = queued_wake();
        let mut changed = facts();
        match exclusion {
            0 => changed.current.connections[2] = Some(ConnId(2)),
            1 => changed.current.departing[2] = true,
            2 => changed.unpairing[2] = true,
            _ => {
                assert!(
                    wake.apply(
                        3_003,
                        WakeInput::UnpairPressed(Slot::new(2).unwrap()),
                        changed,
                    )
                    .is_empty()
                );
            }
        }
        assert!(wake.recheck(send, changed).is_none());
        assert_eq!(wake.view().startup, StartupWakeOutcome::NotNeeded);
        // The generic queue receipt carries no prepare-boundary information.
        outcome(
            &mut wake,
            3_004,
            send,
            SendOutcome::Dropped(DropReason::SlotChanged),
        );
        assert_eq!(wake.view().startup, StartupWakeOutcome::NotNeeded);
    }

    let (mut wake, send) = queued_wake();
    let checked = wake
        .recheck(send, facts())
        .expect("prepare A retains slot 2");
    assert_eq!(wake.view().startup, StartupWakeOutcome::Pending);
    // At prepare B, a newly connected slot drops the whole report.
    outcome(
        &mut wake,
        3_003,
        checked,
        SendOutcome::Dropped(DropReason::SlotConnected),
    );
    assert_eq!(wake.view().startup, StartupWakeOutcome::Unavailable);
}

#[test]
fn disabled_stopped_and_unpermitted_startup_sequences_are_unavailable() {
    let disabled = Wake::new(
        WakeConfig {
            enabled: false,
            ..WakeConfig::default()
        },
        0,
    );
    assert_eq!(disabled.view().startup, StartupWakeOutcome::Unavailable);

    for stage in 0..4 {
        for stop in 0..3 {
            let mut wake = Wake::new(WakeConfig::default(), 0);
            let mut pending = None;
            if stage > 0 {
                let request = query(&mut wake);
                if stage > 1 {
                    query_sent(&mut wake, 3_001, request);
                }
                if stage > 2 {
                    pending = Some(only_send(
                        wake.apply(3_002, statuses(3_002_000, table(5, 2)), facts()),
                        CommandId::Dc03w,
                    ));
                }
            }
            let mut observed = facts();
            let input = match stop {
                0 => WakeInput::Stop,
                1 => WakeInput::PowerExit,
                _ => {
                    observed.permitted = false;
                    WakeInput::Tick
                }
            };
            assert!(wake.apply(3_003, input, observed).is_empty());
            assert_eq!(wake.view().startup, StartupWakeOutcome::Unavailable);
            if let Some(send) = pending {
                let late = outcome(&mut wake, 3_004, send, SendOutcome::Sent);
                assert!(late.contains(&WakeOutput::Log(WakeLog::Woke(send.selected()))));
                assert_eq!(wake.view().startup, StartupWakeOutcome::Woken);
            }
        }
    }
}

#[test]
fn query_failure_missing_timing_timeout_and_capture_overflow_are_unavailable() {
    for result in [
        SendOutcome::Failed,
        SendOutcome::Dropped(DropReason::Stopped),
        SendOutcome::Dropped(DropReason::SlotConnected),
        SendOutcome::Sent,
    ] {
        let mut wake = Wake::new(WakeConfig::default(), 0);
        let request = query(&mut wake);
        assert!(outcome(&mut wake, 3_001, request, result).is_empty());
        assert_eq!(wake.view().startup, StartupWakeOutcome::Unavailable);
    }

    let mut wake = Wake::new(WakeConfig::default(), 0);
    let request = query(&mut wake);
    query_sent(&mut wake, 3_001, request);
    assert!(
        wake.apply(4_001, WakeInput::CapturedThrough(4_001_000), facts())
            .is_empty()
    );
    assert_eq!(wake.view().startup, StartupWakeOutcome::Pending);
    assert_eq!(
        wake.apply(4_002, WakeInput::CapturedThrough(4_001_001), facts()),
        [WakeOutput::Log(WakeLog::ReplyTimedOut)]
    );
    assert_eq!(wake.view().startup, StartupWakeOutcome::Unavailable);

    let mut wake = Wake::new(WakeConfig::default(), 0);
    query(&mut wake);
    for received_at_us in 3_000_001..=3_000_065 {
        assert!(
            wake.apply(3_001, statuses(received_at_us, table(5, 2)), facts())
                .is_empty()
        );
    }
    assert_eq!(wake.view().startup, StartupWakeOutcome::Unavailable);
    assert_eq!(wake.view().recorded_slots, Some(true));
}

#[test]
fn failed_or_dropped_wakes_are_unavailable() {
    for result in [
        SendOutcome::Failed,
        SendOutcome::Dropped(DropReason::Stopped),
        SendOutcome::Dropped(DropReason::GateBroken),
        SendOutcome::Dropped(DropReason::SlotChanged),
    ] {
        let (mut wake, send) = queued_wake();
        outcome(&mut wake, 3_003, send, result);
        assert_eq!(wake.view().startup, StartupWakeOutcome::Unavailable);
    }
}

#[test]
fn the_latest_received_record_bit_is_independent_of_wake_authorization() {
    let mut wake = Wake::new(WakeConfig::default(), 0);
    assert_eq!(wake.view().recorded_slots, None);
    for (at_ms, state, flags, recorded) in [
        (1, 8, 0x01, false),
        (2, 6, 0x04, false),
        (3, 0, 0xfe, true),
        (4, 8, 0x80, false),
        (5, 3, 0x02, true),
    ] {
        assert!(
            wake.apply(at_ms, statuses(at_ms * 1_000, table(state, flags)), facts())
                .is_empty()
        );
        assert_eq!(wake.view().recorded_slots, Some(recorded));
        assert_eq!(wake.view().startup, StartupWakeOutcome::Pending);
    }
    assert!(wake.apply(6, WakeInput::Stop, facts()).is_empty());
    assert!(
        wake.apply(7, statuses(7_000, table(8, 0x01)), facts())
            .is_empty()
    );
    assert_eq!(wake.view().recorded_slots, Some(false));
    // A delayed older normal-reader report cannot replace a newer observation.
    assert!(
        wake.apply(8, statuses(6_000, table(3, 2)), facts())
            .is_empty()
    );
    assert_eq!(wake.view().recorded_slots, Some(false));
    for (received_at_us, flags, recorded) in
        [(9_000, 6, true), (8_000, 0, true), (10_000, 0, false)]
    {
        assert!(
            wake.apply(
                10,
                WakeInput::QuerySent {
                    seq: SendSeq(999),
                    sent_at_us: 0,
                    reply: Some(ReceivedSlots {
                        received_at_us,
                        slots: table(0, flags),
                    }),
                },
                facts(),
            )
            .is_empty()
        );
        assert_eq!(wake.view().recorded_slots, Some(recorded));
    }
    assert_eq!(wake.view().startup, StartupWakeOutcome::Unavailable);
}

#[test]
fn a_feature_reply_updates_records_before_its_reader_watermark_authorizes_waking() {
    let mut wake = Wake::new(WakeConfig::default(), 0);
    let request = query(&mut wake);
    assert!(
        wake.apply(
            3_002,
            WakeInput::QuerySent {
                seq: request.seq(),
                sent_at_us: 3_001_000,
                reply: Some(ReceivedSlots {
                    received_at_us: 3_002_000,
                    slots: table(5, 2),
                }),
            },
            facts(),
        )
        .is_empty()
    );
    assert_eq!(wake.view().recorded_slots, Some(true));
    assert_eq!(wake.view().startup, StartupWakeOutcome::Pending);
    let send = only_send(
        wake.apply(3_003, WakeInput::CapturedThrough(3_002_000), facts()),
        CommandId::Dc03w,
    );
    assert_eq!(wake.view().startup, StartupWakeOutcome::Pending);
    outcome(&mut wake, 3_004, send, SendOutcome::Sent);
    assert_eq!(wake.view().startup, StartupWakeOutcome::Woken);
}

#[test]
fn reconnect_wakes_and_read_only_refreshes_cannot_rewrite_startup_results() {
    for startup in [
        StartupWakeOutcome::NotNeeded,
        StartupWakeOutcome::Unavailable,
    ] {
        let mut wake = Wake::new(WakeConfig::default(), 0);
        let request = query(&mut wake);
        if startup == StartupWakeOutcome::NotNeeded {
            query_sent(&mut wake, 3_001, request);
            wake.apply(3_002, statuses(3_002_000, [EMPTY; Slot::COUNT]), facts());
        } else {
            outcome(&mut wake, 3_001, request, SendOutcome::Failed);
        }
        assert_eq!(wake.view().startup, startup);
        assert!(
            wake.apply(
                4_000,
                WakeInput::Disconnected(Slot::new(2).unwrap()),
                facts()
            )
            .is_empty()
        );
        let request = only_send(
            wake.apply(5_000, WakeInput::Tick, facts()),
            CommandId::Dc04w,
        );
        assert!(request.is_rewake());
        query_sent(&mut wake, 5_001, request);
        let send = only_send(
            wake.apply(5_002, statuses(5_002_000, table(5, 2)), facts()),
            CommandId::Dc03w,
        );
        outcome(&mut wake, 5_003, send, SendOutcome::Sent);
        assert_eq!(wake.view().startup, startup);
        let refresh = only_send(
            wake.apply(6_003, WakeInput::Tick, facts()),
            CommandId::Dc04w,
        );
        assert!(refresh.is_refresh());
        query_sent(&mut wake, 6_004, refresh);
        assert!(
            wake.apply(6_005, statuses(6_005_000, [EMPTY; Slot::COUNT]), facts())
                .is_empty()
        );
        assert_eq!(wake.view().startup, startup);
        assert_eq!(wake.view().recorded_slots, Some(false));
    }

    let (mut wake, send) = queued_wake();
    outcome(&mut wake, 3_003, send, SendOutcome::Sent);
    let refresh = only_send(
        wake.apply(4_003, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    assert!(refresh.is_refresh());
    outcome(&mut wake, 4_004, refresh, SendOutcome::Failed);
    assert_eq!(wake.view().startup, StartupWakeOutcome::Woken);
}

#[test]
fn departure_pokes_carrying_the_startup_cycle_never_complete_startup() {
    let mut wake = Wake::new(WakeConfig::default(), 0);
    let slot = Slot::new(2).unwrap();
    for (at_ms, conn, expected) in [
        (1, ConnId(1), StartupWakeOutcome::Pending),
        (3_003, ConnId(2), StartupWakeOutcome::NotNeeded),
    ] {
        if at_ms > 1 {
            let request = query(&mut wake);
            query_sent(&mut wake, 3_001, request);
            wake.apply(3_002, statuses(3_002_000, [EMPTY; Slot::COUNT]), facts());
        }
        let mut departing = facts();
        departing.current.connections[2] = Some(conn);
        departing.current.departing[2] = true;
        let poke = only_send(
            wake.apply(at_ms, WakeInput::Departing { slot, conn }, departing),
            CommandId::Dc03p,
        );
        assert!(!poke.is_rewake());
        outcome(&mut wake, at_ms + 1, poke, SendOutcome::Sent);
        assert_eq!(wake.view().startup, expected);
    }
}

#[test]
fn runtime_snapshot_overlay_is_read_only_and_preserves_its_own_record_observation() {
    let runtime: Runtime = Runtime::new(Config::default());
    let original = runtime.snapshot();
    assert_eq!(original.startup_wake, StartupWakeOutcome::Unavailable);
    assert_eq!(original.recorded_slots, None);
    let wake = WakeView {
        startup: StartupWakeOutcome::Woken,
        recorded_slots: Some(true),
    };
    let combined = original.with_wake(wake);
    assert_eq!(combined.startup_wake, StartupWakeOutcome::Woken);
    assert_eq!(combined.recorded_slots, Some(true));
    assert_eq!(combined.slots, original.slots);
    assert_eq!(combined.host, original.host);
    assert_eq!(runtime.snapshot(), original);
    let mut observed = original;
    observed.recorded_slots = Some(false);
    assert_eq!(observed.with_wake(wake).recorded_slots, Some(false));
}
