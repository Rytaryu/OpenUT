//! RC-8 acceptance scenarios use anonymous slots and monotonic relative time.

use openut_core::event::{Event, PoseStatus};
use openut_core::tracker::TrackerKey;
use openut_dongle::record::TrackerLabel;
use openut_runtime::{
    Config, Input, LogKind, Output, Runtime, Send, SendKind, SendReason, Slot, Target,
};

const H: u8 = 2;
const A: u8 = 1;
const C: u8 = 4;
const ROLE: [SendKind; 3] = [
    SendKind::Fw2,
    SendKind::StartHost,
    SendKind::DisableAutoSleep,
];

fn slot(number: u8) -> Slot {
    Slot::new(number).expect("synthetic slot is in range")
}

fn target(number: u8) -> Target {
    Target {
        slot: slot(number),
        label: TrackerLabel(char::from(b'A' + number)),
    }
}

fn sends(output: &[Output]) -> impl Iterator<Item = &Send> {
    output.iter().filter_map(|output| match output {
        Output::Send(send) => Some(send),
        _ => None,
    })
}

fn trace(output: &[Output]) -> Vec<(u64, u8, SendKind)> {
    sends(output)
        .map(|send| (send.at_ms, send.target.slot.number(), send.kind))
        .collect()
}

fn expected(at_ms: u64, number: u8) -> Vec<(u64, u8, SendKind)> {
    ROLE.map(|kind| (at_ms, number, kind)).to_vec()
}

fn connect(runtime: &mut Runtime, at_ms: u64, number: u8) {
    runtime.apply(at_ms, Input::Connected(target(number)));
    runtime.apply(at_ms, Input::IdentityComplete(slot(number)));
}

fn group() -> Runtime {
    let mut runtime = Runtime::new(Config {
        host_pick_ms: 0,
        ..Config::default()
    });
    runtime.start(0);
    connect(&mut runtime, 0, H);
    runtime.advance_to(1);
    runtime.apply(1, Input::HostWifi(slot(H), ()));
    connect(&mut runtime, 2, A);
    runtime.apply(
        3,
        Input::WifiConnected {
            slot: slot(A),
            connected: true,
        },
    );
    runtime.apply(
        3,
        Input::Pose {
            slot: slot(A),
            status: PoseStatus::Ok,
        },
    );
    connect(&mut runtime, 4, C);
    runtime
}

fn handover(runtime: &mut Runtime, notice: bool) -> Vec<Output> {
    runtime.apply(
        1_000,
        if notice {
            Input::PowerOff(slot(H))
        } else {
            Input::Disconnected(slot(H))
        },
    )
}

fn is_restart(output: &Output) -> bool {
    matches!(output,
        Output::Log(row) if row.kind == LogKind::HostRestarted
    ) || matches!(output, Output::Event(Event::HostWifiQueried { .. }))
}

#[test]
fn replacement_wifi_after_five_point_three_seconds_does_not_restart_the_new_host() {
    for notice in [false, true] {
        let mut runtime = group();
        let first = handover(&mut runtime, notice);
        assert_eq!(trace(&first), expected(1_000, A));
        assert_eq!(runtime.next_deadline_ms(), Some(9_000));
        let waiting = runtime.apply(2_000, Input::WifiRequest(slot(C)));
        assert!(trace(&waiting).is_empty());
        assert!(!waiting.iter().any(is_restart));
        assert!(runtime.advance_to(6_299).is_empty());
        let arrived = runtime.apply(6_300, Input::HostWifi(slot(A), ()));
        assert!(!arrived.iter().any(is_restart));
        assert_eq!(
            trace(&arrived),
            [(6_300, C, SendKind::ShareWifi), (6_300, C, SendKind::Fw1),]
        );
        assert!(runtime.snapshot().host_wifi_available);
        assert_eq!(runtime.snapshot().host, Some(slot(A)));
        // Cancel the pending client's separate RC-1 wait before examining only host timers.
        runtime.apply(
            6_400,
            Input::WifiConnected {
                slot: slot(C),
                connected: true,
            },
        );
        let later = runtime.advance_to(30_000);
        assert!(trace(&later).is_empty());
        assert!(!later.iter().any(is_restart));
        assert!(
            !later
                .iter()
                .any(|output| matches!(output, Output::Event(Event::HostWifiTimedOut { .. })))
        );
    }
}

#[test]
fn absent_replacement_wifi_restarts_once_at_eight_seconds_and_times_out_at_eleven() {
    for notice in [false, true] {
        let mut runtime = group();
        handover(&mut runtime, notice);
        if notice {
            runtime.apply(5_110, Input::Disconnected(slot(H)));
        }
        assert!(runtime.advance_to(8_999).is_empty());
        assert!(runtime.advance_to(9_000).is_empty());
        let restart = runtime.advance_to(9_001);
        assert_eq!(trace(&restart), expected(9_000, A));
        assert!(sends(&restart).all(|send| send.reason == SendReason::HostRestarted));
        assert_eq!(runtime.next_deadline_ms(), Some(12_000));
        assert!(
            !runtime
                .advance_to(12_000)
                .iter()
                .any(|output| matches!(output, Output::Event(Event::HostWifiTimedOut { .. })))
        );
        let timeout = runtime.advance_to(12_001);
        assert!(trace(&timeout).is_empty());
        assert_eq!(timeout.iter().filter(|output| matches!(output,
            Output::Event(Event::HostWifiTimedOut { host }) if *host == TrackerKey(u16::from(A))
        )).count(), 1);
        let later = runtime.advance_to(30_000);
        assert!(trace(&later).is_empty());
        assert!(!later.iter().any(is_restart));
        assert!(
            !later
                .iter()
                .any(|output| matches!(output, Output::Event(Event::ClientWifiFailed { .. })))
        );
    }
}

#[test]
fn replacement_wifi_exactly_on_the_eight_second_deadline_is_in_time() {
    for notice in [false, true] {
        let mut runtime = group();
        handover(&mut runtime, notice);
        runtime.apply(2_000, Input::WifiRequest(slot(C)));
        let output = runtime.apply(9_000, Input::HostWifi(slot(A), ()));
        assert!(!output.iter().any(is_restart));
        assert!(sends(&output).all(|send| send.kind != SendKind::StartHost));
        assert!(runtime.snapshot().host_wifi_available);
        runtime.apply(
            9_001,
            Input::WifiConnected {
                slot: slot(C),
                connected: true,
            },
        );
        assert!(!runtime.advance_to(20_000).iter().any(is_restart));
    }
}

#[test]
fn initial_claimed_host_keeps_three_seconds_but_unclaimed_selection_waits_eight() {
    for claimed in [false, true] {
        let mut runtime = Runtime::<()>::new(Config {
            host_pick_ms: 0,
            ..Config::default()
        });
        runtime.start(0);
        runtime.apply(0, Input::Connected(target(H)));
        runtime.apply(
            0,
            Input::HostClaim {
                slot: slot(H),
                host: claimed,
            },
        );
        runtime.apply(
            0,
            Input::MapReady {
                slot: slot(H),
                ready: true,
            },
        );
        runtime.apply(0, Input::IdentityComplete(slot(H)));
        runtime.advance_to(1);
        let expected_deadline = if claimed { 3_000 } else { 8_000 };
        assert_eq!(runtime.next_deadline_ms(), Some(expected_deadline));
        assert!(runtime.advance_to(expected_deadline).is_empty());
        assert_eq!(
            trace(&runtime.advance_to(expected_deadline + 1)),
            expected(expected_deadline, H)
        );
        assert_eq!(runtime.next_deadline_ms(), Some(expected_deadline + 3_000));
    }
}

#[test]
fn replacement_uses_eight_seconds_even_if_its_identity_previously_claimed_host() {
    let mut runtime = group();
    runtime.apply(
        100,
        Input::HostClaim {
            slot: slot(A),
            host: true,
        },
    );
    handover(&mut runtime, false);
    assert_eq!(runtime.next_deadline_ms(), Some(9_000));
    assert!(runtime.advance_to(4_001).is_empty());
    assert_eq!(trace(&runtime.advance_to(9_001)), expected(9_000, A));
}

#[test]
fn client_attempt_starts_only_when_the_replacement_wifi_arrives() {
    let mut runtime = group();
    handover(&mut runtime, false);
    runtime.apply(2_000, Input::WifiRequest(slot(C)));
    let waiting = runtime.advance_to(8_000);
    assert!(trace(&waiting).is_empty());
    assert!(
        !waiting
            .iter()
            .any(|output| matches!(output, Output::Event(Event::ClientWifiFailed { .. })))
    );
    assert_eq!(runtime.next_deadline_ms(), Some(9_000));
    let wifi = runtime.apply(8_001, Input::HostWifi(slot(A), ()));
    assert_eq!(
        trace(&wifi),
        [(8_001, C, SendKind::ShareWifi), (8_001, C, SendKind::Fw1),]
    );
    assert_eq!(runtime.next_deadline_ms(), Some(13_001));
    assert!(runtime.advance_to(13_001).is_empty());
    let retry = runtime.advance_to(13_002);
    assert_eq!(
        sends(&retry)
            .filter(|send| send.reason == SendReason::ClientRelinked)
            .count(),
        3
    );
    assert!(sends(&retry).all(|send| send.at_ms == 13_001 && send.target.slot == slot(C)));
}

#[test]
fn host_switch_replay_is_identical_with_sparse_input_and_frequent_ticks() {
    fn replay(ticked: bool) -> Vec<Output> {
        let mut runtime = group();
        let mut output = Vec::new();
        let inputs = [
            (1_000, Input::PowerOff(slot(H))),
            (2_000, Input::WifiRequest(slot(C))),
            (5_110, Input::Disconnected(slot(H))),
            (6_300, Input::HostWifi(slot(A), ())),
            (
                6_400,
                Input::WifiConnected {
                    slot: slot(C),
                    connected: true,
                },
            ),
        ];
        let mut tick = 100;
        for (at_ms, input) in inputs {
            if ticked {
                while tick <= at_ms {
                    output.extend(runtime.advance_to(tick));
                    tick += 100;
                }
            }
            output.extend(runtime.apply(at_ms, input));
        }
        output.extend(runtime.advance_to(30_000));
        output
    }
    let sparse = replay(false);
    assert_eq!(sparse, replay(true));
    assert!(!sparse.iter().any(is_restart));
}
