use openut_command::CommandId;
use openut_dongle::decode::SlotStatus;
use openut_runtime::pairing::{PairingRefreshChange, PairingRefreshContext};
use openut_runtime::wake::{
    ReceivedSlots, Wake, WakeConfig, WakeFacts, WakeInput, WakeOutput, WakeSend,
};
use openut_runtime::{ConnId, Current, DropReason, SendOutcome, Slot};

const EMPTY: SlotStatus = SlotStatus {
    status: 3,
    timeout_ms: 0,
    flags: 0,
};
const OFFLINE: SlotStatus = SlotStatus {
    status: 8,
    timeout_ms: 0,
    flags: 0x32,
};

fn facts() -> WakeFacts {
    WakeFacts {
        current: Current::default(),
        unpairing: [false; 5],
        permitted: true,
    }
}

fn sends(outputs: Vec<WakeOutput>) -> Vec<WakeSend> {
    outputs
        .into_iter()
        .filter_map(|output| match output {
            WakeOutput::Send(send) => Some(send),
            WakeOutput::Log(_) => None,
        })
        .collect()
}

fn one(outputs: Vec<WakeOutput>, id: CommandId) -> WakeSend {
    let sends = sends(outputs);
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0].id(), id);
    sends[0]
}

fn status(at_ms: u64, slots: [SlotStatus; 5]) -> WakeInput {
    WakeInput::Statuses(ReceivedSlots {
        received_at_us: at_ms * 1_000,
        slots,
    })
}

fn query_sent(wake: &mut Wake, at_ms: u64, send: WakeSend, facts: WakeFacts) {
    assert!(
        sends(wake.apply(
            at_ms,
            WakeInput::QuerySent {
                seq: send.seq(),
                sent_at_us: at_ms * 1_000,
                reply: None,
            },
            facts,
        ))
        .is_empty(),
    );
}

fn outcome(wake: &mut Wake, at_ms: u64, send: WakeSend, outcome: SendOutcome) {
    assert!(sends(wake.apply(at_ms, WakeInput::Outcome { send, outcome }, facts())).is_empty(),);
}

fn opened() -> Wake {
    let mut wake = Wake::new(
        WakeConfig {
            watch_ms: 0,
            ..WakeConfig::default()
        },
        0,
    );
    let query = one(wake.apply(0, WakeInput::Tick, facts()), CommandId::Dc04w);
    query_sent(&mut wake, 1, query, facts());
    assert!(sends(wake.apply(2, status(2, [EMPTY; 5]), facts())).is_empty());
    wake
}

fn context(generation: u64, at_ms: u64, busy: bool) -> PairingRefreshContext {
    PairingRefreshContext {
        active: true,
        busy,
        change: Some(PairingRefreshChange { generation, at_ms }),
    }
}

#[test]
fn startup_and_rewake_sent_each_authorize_one_read_only_refresh_after_one_second() {
    for startup in [true, false] {
        let mut wake = if startup {
            Wake::new(WakeConfig::default(), 0)
        } else {
            opened()
        };
        let query_at = if startup { 3_000 } else { 2_000 };
        if !startup {
            assert!(
                sends(wake.apply(
                    1_000,
                    WakeInput::Disconnected(Slot::new(4).unwrap()),
                    facts(),
                ))
                .is_empty(),
            );
        }
        let query = one(
            wake.apply(query_at, WakeInput::Tick, facts()),
            CommandId::Dc04w,
        );
        query_sent(&mut wake, query_at + 1, query, facts());
        let command = one(
            wake.apply(query_at + 2, status(query_at + 2, [OFFLINE; 5]), facts()),
            CommandId::Dc03w,
        );
        let sent_at = query_at + 3;
        outcome(&mut wake, sent_at, command, SendOutcome::Sent);
        assert!(sends(wake.apply(sent_at + 999, WakeInput::Tick, facts())).is_empty());
        let refresh = one(
            wake.apply(sent_at + 1_000, WakeInput::Tick, facts()),
            CommandId::Dc04w,
        );
        query_sent(&mut wake, sent_at + 1_001, refresh, facts());
        // A refresh reply is never permission to wake even when all slots look recorded.
        assert!(
            sends(wake.apply(
                sent_at + 1_002,
                status(sent_at + 1_002, [OFFLINE; 5]),
                facts(),
            ))
            .is_empty(),
        );
        assert!(sends(wake.apply(sent_at + 60_000, WakeInput::Tick, facts())).is_empty());
    }
}

#[test]
fn dialog_refresh_trace_has_three_queries_and_a_new_change_resets_the_budget() {
    let mut wake = opened();
    assert!(
        sends(wake.apply(
            100,
            WakeInput::PairingRefresh(context(1, 100, false)),
            facts()
        ))
        .is_empty(),
    );
    assert!(sends(wake.apply(1_099, WakeInput::Tick, facts())).is_empty());
    for query_at in [1_100, 4_102, 7_104] {
        let query = one(
            wake.apply(query_at, WakeInput::Tick, facts()),
            CommandId::Dc04w,
        );
        query_sent(&mut wake, query_at + 1, query, facts());
        assert!(
            sends(wake.apply(query_at + 2, status(query_at + 2, [OFFLINE; 5]), facts())).is_empty(),
        );
        assert!(sends(wake.apply(query_at + 3_001, WakeInput::Tick, facts())).is_empty());
    }
    assert!(sends(wake.apply(12_000, WakeInput::Tick, facts())).is_empty());
    assert!(
        sends(wake.apply(
            12_100,
            WakeInput::PairingRefresh(context(2, 12_100, false)),
            facts(),
        ))
        .is_empty(),
    );
    one(
        wake.apply(13_100, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
}

#[test]
fn dialog_without_a_change_is_not_polled_and_closed_dialogs_are_not_refreshed() {
    let mut wake = opened();
    wake.apply(
        10,
        WakeInput::PairingRefresh(PairingRefreshContext {
            active: true,
            ..PairingRefreshContext::default()
        }),
        facts(),
    );
    for at_ms in [1_000, 10_000, 60_010] {
        assert!(sends(wake.apply(at_ms, WakeInput::Tick, facts())).is_empty());
    }
    wake.apply(
        61_000,
        WakeInput::PairingRefresh(context(1, 61_000, false)),
        facts(),
    );
    wake.apply(
        61_500,
        WakeInput::PairingRefresh(PairingRefreshContext::default()),
        facts(),
    );
    assert!(sends(wake.apply(62_000, WakeInput::Tick, facts())).is_empty());
}

#[test]
fn connection_notices_before_the_first_query_restart_the_one_second_delay() {
    let mut wake = opened();
    for (generation, at_ms) in [(1, 100), (2, 200), (3, 300)] {
        assert!(
            sends(wake.apply(
                at_ms,
                WakeInput::PairingRefresh(context(generation, at_ms, false)),
                facts(),
            ))
            .is_empty(),
        );
    }
    assert!(sends(wake.apply(1_299, WakeInput::Tick, facts())).is_empty());
    let query = one(
        wake.apply(1_300, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    assert_eq!(query.at_ms(), 1_300);
}

#[test]
fn k5_ownership_defers_queries_and_is_rechecked_before_transport() {
    let mut wake = opened();
    wake.apply(
        100,
        WakeInput::PairingRefresh(context(1, 100, true)),
        facts(),
    );
    assert!(sends(wake.apply(1_100, WakeInput::Tick, facts())).is_empty());
    let query = one(
        wake.apply(
            1_500,
            WakeInput::PairingRefresh(context(1, 100, false)),
            facts(),
        ),
        CommandId::Dc04w,
    );
    assert_eq!(query.at_ms(), 1_500);
    assert!(wake.recheck(query, facts()).is_some());
    wake.apply(
        1_501,
        WakeInput::PairingRefresh(context(1, 100, true)),
        facts(),
    );
    assert!(wake.recheck(query, facts()).is_none());
    outcome(
        &mut wake,
        1_502,
        query,
        SendOutcome::Dropped(DropReason::Stopped),
    );
    wake.apply(
        1_600,
        WakeInput::PairingRefresh(context(1, 100, false)),
        facts(),
    );
    assert!(sends(wake.apply(60_000, WakeInput::Tick, facts())).is_empty());
}

#[test]
fn a_new_notice_while_a_query_is_in_flight_preserves_its_own_delay_and_budget() {
    let mut wake = opened();
    wake.apply(
        100,
        WakeInput::PairingRefresh(context(1, 100, false)),
        facts(),
    );
    let query = one(
        wake.apply(1_100, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    query_sent(&mut wake, 1_101, query, facts());
    wake.apply(
        1_200,
        WakeInput::PairingRefresh(context(2, 1_200, false)),
        facts(),
    );
    assert!(sends(wake.apply(1_300, status(1_300, [OFFLINE; 5]), facts())).is_empty());
    assert!(sends(wake.apply(2_199, WakeInput::Tick, facts())).is_empty());
    one(
        wake.apply(2_200, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
}

#[test]
fn only_unbound_state_six_or_eight_retries_and_failed_queries_are_not_resent() {
    for retry in [false, true] {
        let mut wake = opened();
        wake.apply(
            100,
            WakeInput::PairingRefresh(context(1, 100, false)),
            facts(),
        );
        let query = one(
            wake.apply(1_100, WakeInput::Tick, facts()),
            CommandId::Dc04w,
        );
        let mut observed = facts();
        observed.current.connections = [Some(ConnId(1)); 5];
        if retry {
            observed.current.connections[3] = None;
        }
        query_sent(&mut wake, 1_101, query, observed);
        assert!(sends(wake.apply(1_102, status(1_102, [OFFLINE; 5]), observed)).is_empty());
        let sends = sends(wake.apply(4_102, WakeInput::Tick, observed));
        assert_eq!(sends.len(), usize::from(retry));
    }
    let mut wake = opened();
    wake.apply(
        100,
        WakeInput::PairingRefresh(context(1, 100, false)),
        facts(),
    );
    let query = one(
        wake.apply(1_100, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    outcome(&mut wake, 1_101, query, SendOutcome::Failed);
    assert!(sends(wake.apply(60_000, WakeInput::Tick, facts())).is_empty());

    let mut wake = opened();
    wake.apply(
        100,
        WakeInput::PairingRefresh(context(1, 100, false)),
        facts(),
    );
    let query = one(
        wake.apply(1_100, WakeInput::Tick, facts()),
        CommandId::Dc04w,
    );
    query_sent(&mut wake, 1_101, query, facts());
    // A response exactly at the deadline would still be accepted; no response
    // after that inclusive boundary ends this change's refresh batch.
    assert!(sends(wake.apply(2_102, WakeInput::CapturedThrough(2_102_000), facts())).is_empty(),);
    assert!(sends(wake.apply(60_000, WakeInput::Tick, facts())).is_empty());
}

#[test]
fn wake_opt_out_blocks_dialog_refresh_without_changing_startup_opt_in() {
    let mut wake = Wake::new(
        WakeConfig {
            enabled: false,
            ..WakeConfig::default()
        },
        0,
    );
    wake.apply(
        100,
        WakeInput::PairingRefresh(context(1, 100, false)),
        facts(),
    );
    assert!(sends(wake.apply(60_000, WakeInput::Tick, facts())).is_empty());
    let mut wake = opened().with_rewake(false);
    wake.apply(100, WakeInput::Disconnected(Slot::new(4).unwrap()), facts());
    assert!(sends(wake.apply(1_100, WakeInput::Tick, facts())).is_empty());
}
