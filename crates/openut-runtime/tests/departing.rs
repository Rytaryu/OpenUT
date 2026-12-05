//! RC-2 acceptance replays use anonymous slots and relative monotonic times.

use openut_command::CommandId;
use openut_core::event::{Event, PoseStatus};
use openut_core::tracker::TrackerKey;
use openut_dongle::decode::SlotStatus;
use openut_dongle::record::TrackerLabel;
use openut_runtime::wake::{ReceivedSlots, Wake, WakeConfig, WakeFacts, WakeInput, WakeOutput};
use openut_runtime::{
    Config, Current, DropReason, Input, LogKind, Output, Runtime, Send, SendKind, Slot, SlotPhase,
    Target,
};

const H: u8 = 2;
const A: u8 = 1;
const B: u8 = 4;
const HOST_START: [SendKind; 3] = [
    SendKind::Fw2,
    SendKind::StartHost,
    SendKind::DisableAutoSleep,
];

fn slot(number: u8) -> Slot {
    Slot::new(number).expect("anonymous test slot is in range")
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

fn expected(at_ms: u64, number: u8, kinds: &[SendKind]) -> Vec<(u64, u8, SendKind)> {
    kinds.iter().map(|kind| (at_ms, number, *kind)).collect()
}

fn host_assignments(output: &[Output]) -> Vec<TrackerKey> {
    output
        .iter()
        .filter_map(|output| match output {
            Output::Event(Event::HostAssigned { tracker }) => Some(*tracker),
            _ => None,
        })
        .collect()
}

fn connect(runtime: &mut Runtime<&'static str>, at_ms: u64, number: u8) -> Vec<Output> {
    let mut output = runtime.apply(at_ms, Input::Connected(target(number)));
    output.extend(runtime.apply(at_ms, Input::IdentityComplete(slot(number))));
    output
}

fn tracking(runtime: &mut Runtime<&'static str>, at_ms: u64, number: u8) {
    runtime.apply(
        at_ms,
        Input::WifiConnected {
            slot: slot(number),
            connected: true,
        },
    );
    runtime.apply(
        at_ms,
        Input::Pose {
            slot: slot(number),
            status: PoseStatus::Ok,
        },
    );
}

fn group() -> Runtime<&'static str> {
    let mut runtime = Runtime::new(Config {
        host_pick_ms: 0,
        ..Config::default()
    });
    runtime.start(0);
    connect(&mut runtime, 0, H);
    runtime.advance_to(1);
    runtime.apply(1, Input::HostWifi(slot(H), "old synthetic Wi-Fi"));
    connect(&mut runtime, 2, A);
    tracking(&mut runtime, 3, A);
    connect(&mut runtime, 4, B);
    tracking(&mut runtime, 5, B);
    runtime
}

#[test]
fn host_notice_immediately_replaces_host_and_invalidates_old_wifi_without_a_second_handover() {
    for reset in [false, true] {
        let mut runtime = group();
        let old_wifi = runtime.apply(50, Input::WifiRequest(slot(B)));
        let old_current = runtime.current();
        let old_connection = old_current.connections[H as usize];
        let input = if reset {
            Input::Reset(slot(H))
        } else {
            Input::PowerOff(slot(H))
        };
        let output = runtime.apply(100, input);
        assert_eq!(trace(&output), expected(100, A, &HOST_START));
        assert_eq!(host_assignments(&output), [TrackerKey(u16::from(A))]);
        assert_eq!(runtime.snapshot().host, Some(slot(A)));
        assert_eq!(runtime.snapshot().slots[H as usize], SlotPhase::Departing);
        assert_eq!(runtime.current().connections[H as usize], old_connection);
        assert!(runtime.current().departing[H as usize]);
        assert_ne!(runtime.current().wifi, old_current.wifi);
        assert!(runtime.host_wifi().is_none());
        for send in sends(&old_wifi) {
            assert!(send.valid.check(send.target, &runtime.current()).is_err());
            assert!(!runtime.is_current(send));
        }
        runtime.apply(200, Input::HostWifi(slot(A), "new synthetic Wi-Fi"));
        let output = runtime.apply(4_210, Input::Disconnected(slot(H)));
        assert!(trace(&output).is_empty());
        assert!(host_assignments(&output).is_empty());
        assert_eq!(runtime.snapshot().host, Some(slot(A)));
        assert_eq!(runtime.current().connections[H as usize], None);
        assert!(!runtime.current().departing[H as usize]);
    }
}

#[test]
fn client_request_after_host_notice_waits_for_the_new_hosts_wifi() {
    let mut runtime = group();
    runtime.apply(100, Input::PowerOff(slot(H)));
    assert!(trace(&runtime.apply(150, Input::WifiRequest(slot(B)))).is_empty());
    assert!(runtime.host_wifi().is_none());
    let output = runtime.apply(200, Input::HostWifi(slot(A), "new synthetic Wi-Fi"));
    assert_eq!(
        trace(&output),
        expected(200, B, &[SendKind::ShareWifi, SendKind::Fw1])
    );
    assert_eq!(runtime.host_wifi(), Some(&"new synthetic Wi-Fi"));
    assert!(sends(&output).all(|send| runtime.is_current(send)));
}

#[test]
fn departing_client_drops_queued_commands_and_never_retries_or_becomes_host() {
    let mut runtime = group();
    // A fresh connection starts an RC-1 attempt, before receiving WC1.
    runtime.apply(20, Input::Disconnected(slot(B)));
    let queued = connect(&mut runtime, 30, B);
    assert!(!trace(&queued).is_empty());
    let output = runtime.apply(100, Input::PowerOff(slot(B)));
    assert!(trace(&output).is_empty());
    for send in sends(&queued) {
        let current = runtime.current();
        // Scheduling (A) and transport (B) share the same public check.
        assert_eq!(
            send.valid.check(send.target, &current),
            Err(DropReason::Departing)
        );
        assert_eq!(
            send.valid.check_slot(send.target.slot, &current),
            Err(DropReason::Departing)
        );
        assert!(!runtime.is_current(send));
    }
    for at_ms in [110, 1_000, 4_000] {
        assert!(trace(&runtime.apply(at_ms, Input::WifiRequest(slot(B)))).is_empty());
    }
    let replacement = runtime.apply(4_100, Input::Disconnected(slot(H)));
    assert_eq!(trace(&replacement), expected(4_100, A, &HOST_START));
    runtime.apply(
        4_200,
        Input::HostWifi(slot(A), "replacement synthetic Wi-Fi"),
    );
    let later = runtime.advance_to(30_000);
    assert!(sends(&later).all(|send| send.target.slot != slot(B)));
    assert!(!later.iter().any(|output| matches!(
        output,
        Output::Event(Event::ClientWifiFailed { tracker }) if *tracker == TrackerKey(u16::from(B))
    )));
    assert_eq!(runtime.snapshot().slots[B as usize], SlotPhase::Departing);
}

#[test]
fn attached_notice_stays_passive_and_preserves_connection_occupancy() {
    let mut runtime = Runtime::<&'static str>::new(Config::default());
    runtime.start(0);
    runtime.apply(10, Input::Attached(target(A)));
    let connection = runtime.current().connections[A as usize];
    let output = runtime.apply(20, Input::PowerOff(slot(A)));
    assert!(trace(&output).is_empty());
    assert!(host_assignments(&output).is_empty());
    assert_eq!(runtime.snapshot().host, None);
    assert_eq!(runtime.snapshot().slots[A as usize], SlotPhase::Departing);
    assert_eq!(runtime.current().connections[A as usize], connection);
    assert!(runtime.current().departing[A as usize]);
    assert!(trace(&runtime.apply(30, Input::WifiRequest(slot(A)))).is_empty());
    assert!(trace(&runtime.apply(40, Input::IdentityComplete(slot(A)))).is_empty());
}

#[test]
fn departure_timeout_logs_once_stays_passive_and_a_connection_notice_starts_a_new_epoch() {
    let mut runtime = Runtime::<&'static str>::new(Config::default());
    runtime.start(0);
    runtime.apply(0, Input::Attached(target(A)));
    runtime.apply(100, Input::PowerOff(slot(A)));
    let old_connection = runtime.current().connections[A as usize];
    // A duplicate notice does not extend the hold period.
    runtime.apply(5_000, Input::Reset(slot(A)));
    assert!(runtime.advance_to(10_100).is_empty());
    let timeout = runtime.advance_to(10_101);
    assert!(trace(&timeout).is_empty());
    assert_eq!(
        timeout
            .iter()
            .filter(|output| matches!(
                output,
                Output::Log(row) if row.kind == LogKind::DepartureTimedOut && row.at_ms == 10_100
            ))
            .count(),
        1
    );
    assert!(runtime.advance_to(20_000).is_empty());
    assert_eq!(runtime.snapshot().slots[A as usize], SlotPhase::Departing);
    assert_eq!(runtime.current().connections[A as usize], old_connection);
    let output = runtime.apply(20_001, Input::Connected(target(A)));
    assert!(trace(&output).is_empty());
    assert_eq!(runtime.snapshot().slots[A as usize], SlotPhase::Identifying);
    assert_ne!(runtime.current().connections[A as usize], old_connection);
    assert!(!runtime.current().departing[A as usize]);
}

#[test]
fn all_off_clients_then_host_has_no_departing_host_candidates() {
    let mut runtime = group();
    assert!(trace(&runtime.apply(100, Input::PowerOff(slot(A)))).is_empty());
    assert!(trace(&runtime.apply(200, Input::PowerOff(slot(B)))).is_empty());
    let output = runtime.apply(300, Input::PowerOff(slot(H)));
    assert!(trace(&output).is_empty());
    assert!(host_assignments(&output).is_empty());
    assert_eq!(runtime.snapshot().host, None);
    assert!(runtime.current().departing[A as usize]);
    assert!(runtime.current().departing[B as usize]);
    assert!(runtime.current().departing[H as usize]);
    assert!(trace(&runtime.advance_to(30_000)).is_empty());
}

fn wake_facts(current: Current) -> WakeFacts {
    WakeFacts {
        current,
        unpairing: [false; Slot::COUNT],
        permitted: true,
    }
}

fn wake_send(output: Vec<WakeOutput>, id: CommandId) -> openut_runtime::wake::WakeSend {
    let sends: Vec<_> = output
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

fn recorded_wake(current: Current) -> (Wake, openut_runtime::wake::WakeSend) {
    let mut wake = Wake::new(WakeConfig::default(), 0);
    let facts = wake_facts(current);
    let query = wake_send(wake.apply(3_000, WakeInput::Tick, facts), CommandId::Dc04w);
    assert!(
        wake.apply(
            3_001,
            WakeInput::QuerySent {
                seq: query.seq(),
                sent_at_us: 3_000_000,
                reply: Some(ReceivedSlots {
                    received_at_us: 3_001_000,
                    slots: [SlotStatus {
                        status: 8,
                        timeout_ms: 0,
                        flags: 0x32
                    }; Slot::COUNT],
                }),
            },
            facts
        )
        .is_empty()
    );
    let send = wake_send(
        wake.apply(3_001, WakeInput::CapturedThrough(3_001_000), facts),
        CommandId::Dc03w,
    );
    (wake, send)
}

#[test]
fn departing_slots_are_excluded_from_startup_wake_and_rechecked_at_both_gates() {
    let mut runtime = Runtime::<&'static str>::new(Config::default());
    runtime.start(0);
    runtime.apply(10, Input::Attached(target(A)));
    runtime.apply(20, Input::PowerOff(slot(A)));
    let current = runtime.current();
    let (_, send) = recorded_wake(current);
    assert!(!send.selected()[A as usize]);
    let (mut wake, queued) = recorded_wake(Current::default());
    assert!(queued.selected()[A as usize]);
    let narrowed = wake
        .recheck(queued, wake_facts(current))
        .expect("other empty slots remain");
    assert!(!narrowed.selected()[A as usize]);
    let queued: Send = queued.into();
    assert_eq!(
        queued.valid.check(queued.target, &current),
        Err(DropReason::SlotConnected)
    );
    assert_eq!(
        queued.valid.check_slot(queued.target.slot, &current),
        Err(DropReason::SlotConnected)
    );
}

#[test]
fn departure_replay_has_identical_outputs_for_frequent_ticks_and_sparse_inputs() {
    fn scenario(ticked: bool) -> Vec<Output> {
        let mut runtime = group();
        let mut output = Vec::new();
        let inputs = [
            (1_000, Input::PowerOff(slot(H))),
            (1_100, Input::WifiRequest(slot(B))),
            (1_200, Input::HostWifi(slot(A), "new synthetic Wi-Fi")),
            (1_300, Input::PowerOff(slot(B))),
            (5_110, Input::Disconnected(slot(H))),
            (5_410, Input::Disconnected(slot(B))),
            (6_000, Input::Connected(target(H))),
            (6_100, Input::IdentityComplete(slot(H))),
            (6_200, Input::WifiRequest(slot(H))),
            (
                6_300,
                Input::WifiConnected {
                    slot: slot(H),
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
    assert_eq!(scenario(false), scenario(true));
}
