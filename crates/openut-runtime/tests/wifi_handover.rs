//! RC-9 acceptance traces replay synthetic clients and monotonic timestamps.

use openut_core::event::{Event, PoseStatus};
use openut_dongle::record::TrackerLabel;
use openut_runtime::setup::SetupConnection;
use openut_runtime::{
    Config, DropReason, Input, LogKind, Output, Runtime, Send, SendKind, SendOutcome, SendReason,
    Slot, SlotPhase, Target, Validity,
};

const H: u8 = 1;
const A: u8 = 2;
const B: u8 = 3;
const HANDOVER: [SendKind; 5] = [
    SendKind::Fw2,
    SendKind::WifiHandover,
    SendKind::WifiCountry,
    SendKind::ShareWifi,
    SendKind::Fw1,
];
const REPLY: [SendKind; 2] = [SendKind::ShareWifi, SendKind::Fw1];

fn slot(number: u8) -> Slot {
    Slot::new(number).expect("synthetic slot is in range")
}

fn target(number: u8) -> Target {
    Target {
        slot: slot(number),
        label: TrackerLabel(char::from(b'A' + number)),
    }
}

fn sends(output: &[Output]) -> Vec<Send> {
    output
        .iter()
        .filter_map(|item| match item {
            Output::Send(send) => Some(*send),
            _ => None,
        })
        .collect()
}

fn kinds(output: &[Output], number: u8) -> Vec<SendKind> {
    sends(output)
        .iter()
        .filter(|send| send.target.slot == slot(number))
        .map(|send| send.kind)
        .collect()
}

fn log_count(output: &[Output], kind: LogKind) -> usize {
    output
        .iter()
        .filter(|item| matches!(item, Output::Log(row) if row.kind == kind))
        .count()
}

fn assert_no_retry(output: &[Output]) {
    assert!(
        !sends(output)
            .iter()
            .any(|send| send.kind == SendKind::StartClient)
    );
    assert!(
        !output
            .iter()
            .any(|item| matches!(item, Output::Event(Event::ClientWifiFailed { .. })))
    );
}

fn fresh(runtime: &mut Runtime, at_ms: u64, number: u8) {
    runtime.apply(at_ms, Input::Connected(target(number)));
    runtime.apply(at_ms, Input::IdentityComplete(slot(number)));
}

fn wc1(runtime: &mut Runtime, at_ms: u64, number: u8) -> Vec<Output> {
    runtime.apply(
        at_ms,
        Input::WifiConnected {
            slot: slot(number),
            connected: true,
        },
    )
}

fn tracking(runtime: &mut Runtime, at_ms: u64, number: u8) {
    wc1(runtime, at_ms, number);
    runtime.apply(
        at_ms,
        Input::Pose {
            slot: slot(number),
            status: PoseStatus::Ok,
        },
    );
}

fn three(config: Config) -> Runtime {
    let mut runtime = Runtime::new(Config {
        host_pick_ms: 0,
        host_wifi_wait_ms: 8_000,
        ..config
    });
    runtime.start(0);
    fresh(&mut runtime, 0, H);
    runtime.advance_to(1);
    fresh(&mut runtime, 1, A);
    fresh(&mut runtime, 1, B);
    runtime.apply(100, Input::HostWifi(slot(H), ()));
    tracking(&mut runtime, 200, A);
    tracking(&mut runtime, 200, B);
    runtime
}

#[test]
fn noon_handover_then_wc1_and_ws_is_one_shot_without_restarting_client() {
    let mut runtime = three(Config::default());
    let replaced = runtime.apply(1_000, Input::Disconnected(slot(H)));
    assert_eq!(runtime.snapshot().host, Some(slot(A)));
    assert_eq!(
        kinds(&replaced, A),
        [
            SendKind::Fw2,
            SendKind::StartHost,
            SendKind::DisableAutoSleep
        ]
    );
    let handover = runtime.apply(6_160, Input::HostWifi(slot(A), ()));
    assert_eq!(kinds(&handover, B), HANDOVER);
    assert!(kinds(&handover, A).is_empty());
    assert_eq!(log_count(&handover, LogKind::ClientWifiHandover), 1);
    for send in sends(&handover) {
        assert_eq!(send.at_ms, 6_160);
        assert_eq!(send.reason, SendReason::WifiHandover);
        assert!(matches!(
            send.valid,
            Validity::Connection {
                host: Some(_),
                wifi: Some(_),
                ..
            }
        ));
        assert!(runtime.is_current(&send));
    }
    assert!(sends(&wc1(&mut runtime, 6_710, B)).is_empty());
    let reply = runtime.apply(6_740, Input::WifiRequest(slot(B)));
    assert_eq!(kinds(&reply, B), REPLY);
    assert_eq!(
        runtime.snapshot().slots[slot(B).index()],
        SlotPhase::Tracking
    );
    let late = runtime.advance_to(60_000);
    assert_no_retry(&late);
    assert_eq!(log_count(&late, LogKind::ClientWifiHandoverTimedOut), 0);
}

#[test]
fn unanswered_handover_logs_once_at_five_seconds_and_keeps_tracking() {
    let mut runtime = three(Config::default());
    runtime.apply(1_000, Input::Disconnected(slot(H)));
    runtime.apply(6_160, Input::HostWifi(slot(A), ()));
    assert!(runtime.advance_to(11_160).is_empty());
    let late = runtime.advance_to(11_161);
    assert_eq!(log_count(&late, LogKind::ClientWifiHandoverTimedOut), 1);
    assert_no_retry(&late);
    assert!(runtime.advance_to(60_000).is_empty());
    assert_eq!(
        runtime.snapshot().slots[slot(B).index()],
        SlotPhase::Tracking
    );
}

#[test]
fn wc1_at_the_handover_deadline_is_in_time() {
    let mut runtime = three(Config::default());
    runtime.apply(1_000, Input::Disconnected(slot(H)));
    runtime.apply(6_160, Input::HostWifi(slot(A), ()));
    assert_eq!(
        log_count(
            &wc1(&mut runtime, 11_160, B),
            LogKind::ClientWifiHandoverTimedOut
        ),
        0
    );
    assert!(runtime.advance_to(60_000).is_empty());
}

#[test]
fn pending_ws_gets_only_a_reply_and_no_handover() {
    let mut runtime = three(Config::default());
    runtime.apply(1_000, Input::Disconnected(slot(H)));
    assert!(sends(&runtime.apply(1_100, Input::WifiRequest(slot(B)))).is_empty());
    let reply = runtime.apply(6_160, Input::HostWifi(slot(A), ()));
    assert_eq!(kinds(&reply, B), REPLY);
    assert_eq!(log_count(&reply, LogKind::ClientWifiHandover), 0);
    assert_no_retry(&runtime.advance_to(60_000));
}

#[test]
fn second_wh_does_not_repeat_handover_but_retires_all_queued_generations() {
    let mut runtime = three(Config::default());
    runtime.apply(1_000, Input::Disconnected(slot(H)));
    let first = runtime.apply(6_160, Input::HostWifi(slot(A), ()));
    let replacement = runtime.apply(6_200, Input::HostWifi(slot(A), ()));
    assert!(sends(&replacement).is_empty());
    for send in sends(&first) {
        assert!(!runtime.is_current(&send));
        assert!(
            runtime
                .outcome(6_201, &send, SendOutcome::Dropped(DropReason::WifiChanged))
                .is_empty()
        );
    }
    assert_no_retry(&runtime.advance_to(60_000));
}

#[test]
fn opt_out_preserves_ever_wc1_ws_response_without_retry() {
    let mut runtime = three(Config {
        handover: false,
        ..Config::default()
    });
    runtime.apply(1_000, Input::Disconnected(slot(H)));
    let wh = runtime.apply(6_160, Input::HostWifi(slot(A), ()));
    assert!(sends(&wh).is_empty());
    assert_eq!(
        kinds(&runtime.apply(6_740, Input::WifiRequest(slot(B))), B),
        REPLY
    );
    assert_no_retry(&runtime.advance_to(60_000));
}

#[test]
fn setup_owned_client_or_host_does_not_receive_handover() {
    for number in [A, B] {
        let mut runtime = three(Config::default());
        runtime.apply(1_000, Input::Disconnected(slot(H)));
        let connection: SetupConnection = runtime
            .setup_connection(slot(number))
            .expect("connected synthetic tracker");
        runtime.set_setup_control(1_100, Some(connection));
        let wh = runtime.apply(6_160, Input::HostWifi(slot(A), ()));
        assert!(sends(&wh).is_empty());
        runtime.set_setup_control(6_200, None);
        assert!(sends(&runtime.apply(6_300, Input::HostWifi(slot(A), ()))).is_empty());
    }
}

#[test]
fn clients_without_wc1_keep_the_existing_relink_attempt() {
    let mut runtime = three(Config::default());
    runtime.apply(300, Input::Disconnected(slot(B)));
    fresh(&mut runtime, 301, B);
    runtime.apply(1_000, Input::Disconnected(slot(H)));
    let wh = runtime.apply(6_160, Input::HostWifi(slot(A), ()));
    assert!(kinds(&wh, B).is_empty());
    let retry = runtime.advance_to(11_161);
    assert_eq!(
        kinds(&retry, B),
        [
            SendKind::Fw2,
            SendKind::StartClient,
            SendKind::DisableAutoSleep
        ]
    );
    assert_eq!(log_count(&retry, LogKind::ClientWifiHandoverTimedOut), 0);
}

#[test]
fn initial_or_same_host_restart_wh_never_hands_wifi_over() {
    let mut runtime = Runtime::new(Config {
        host_pick_ms: 0,
        host_wifi_wait_ms: 3_000,
        ..Config::default()
    });
    runtime.start(0);
    fresh(&mut runtime, 0, H);
    runtime.apply(
        0,
        Input::HostClaim {
            slot: slot(H),
            host: true,
        },
    );
    runtime.advance_to(1);
    fresh(&mut runtime, 1, A);
    tracking(&mut runtime, 100, A);
    let restart = runtime.advance_to(3_001);
    assert_eq!(log_count(&restart, LogKind::HostRestarted), 1);
    assert!(sends(&runtime.apply(3_100, Input::HostWifi(slot(H), ()))).is_empty());
    assert_no_retry(&runtime.advance_to(60_000));
}

#[test]
fn replacement_host_restart_keeps_only_the_first_handover() {
    let mut runtime = three(Config::default());
    runtime.apply(1_000, Input::Disconnected(slot(H)));
    assert_eq!(
        log_count(&runtime.advance_to(9_001), LogKind::HostRestarted),
        1
    );
    assert_eq!(
        kinds(&runtime.apply(9_100, Input::HostWifi(slot(A), ())), B),
        HANDOVER
    );
    assert!(sends(&runtime.apply(9_200, Input::HostWifi(slot(A), ()))).is_empty());
}

#[test]
fn only_connections_that_had_wc1_before_the_host_change_are_candidates() {
    let mut runtime = three(Config::default());
    runtime.apply(300, Input::Disconnected(slot(B)));
    fresh(&mut runtime, 301, B);
    runtime.apply(1_000, Input::Disconnected(slot(H)));
    tracking(&mut runtime, 1_100, B);
    assert!(sends(&runtime.apply(6_160, Input::HostWifi(slot(A), ()))).is_empty());
}

#[test]
fn logs_and_debug_output_expose_only_synthetic_slot_labels() {
    let mut runtime = three(Config::default());
    runtime.apply(1_000, Input::Disconnected(slot(H)));
    let mut trace = runtime.apply(6_160, Input::HostWifi(slot(A), ()));
    trace.extend(runtime.advance_to(11_161));
    let logs: Vec<_> = trace
        .iter()
        .filter_map(|item| match item {
            Output::Log(row) => Some(row.to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(logs.len(), 2);
    assert!(logs.iter().all(|row| row.contains("枠 3（D）")
        && !row.contains("password")
        && !row.contains("serial")));
    let sensitive = Input::HostWifi(slot(A), "synthetic-only-password".to_string());
    assert!(!format!("{sensitive:?}").contains("synthetic-only-password"));
}

#[test]
fn attached_connections_never_receive_handover() {
    let mut runtime = three(Config::default());
    runtime.apply(300, Input::Attached(target(4)));
    wc1(&mut runtime, 301, 4);
    runtime.apply(1_000, Input::Disconnected(slot(H)));
    let wh = runtime.apply(6_160, Input::HostWifi(slot(A), ()));
    assert_eq!(kinds(&wh, B), HANDOVER);
    assert!(kinds(&wh, 4).is_empty());
    assert_eq!(
        runtime.snapshot().slots[slot(4).index()],
        SlotPhase::Attached
    );
}

#[test]
fn dropped_handover_commands_never_become_role_revalidation_commands() {
    let mut runtime = three(Config::default());
    runtime.apply(1_000, Input::Disconnected(slot(H)));
    let handover = runtime.apply(6_160, Input::HostWifi(slot(A), ()));
    for send in sends(&handover) {
        for outcome in [
            SendOutcome::Sent,
            SendOutcome::Failed,
            SendOutcome::Dropped(DropReason::HostChanged),
        ] {
            assert!(sends(&runtime.outcome(6_161, &send, outcome)).is_empty());
        }
    }
    assert_no_retry(&runtime.advance_to(60_000));
}

#[test]
fn recorded_input_replay_is_independent_of_tick_cadence() {
    fn replay(tick_step: Option<u64>) -> Vec<Output> {
        let mut runtime = three(Config::default());
        let input = [
            (1_000, Input::Disconnected(slot(H))),
            (6_160, Input::HostWifi(slot(A), ())),
            (
                6_710,
                Input::WifiConnected {
                    slot: slot(B),
                    connected: true,
                },
            ),
            (6_740, Input::WifiRequest(slot(B))),
        ];
        let mut output = Vec::new();
        let mut tick = 300;
        for (at, event) in input {
            if let Some(step) = tick_step {
                while tick <= at {
                    output.extend(runtime.advance_to(tick));
                    tick += step;
                }
            }
            output.extend(runtime.apply(at, event));
        }
        output.extend(runtime.advance_to(60_000));
        output
    }
    assert_eq!(replay(None), replay(Some(17)));
}

#[test]
fn ws_after_handover_neither_extends_the_wait_nor_starts_a_retry() {
    let mut runtime = three(Config::default());
    runtime.apply(1_000, Input::Disconnected(slot(H)));
    runtime.apply(6_160, Input::HostWifi(slot(A), ()));
    assert_eq!(
        kinds(&runtime.apply(7_000, Input::WifiRequest(slot(B))), B),
        REPLY
    );
    assert_eq!(runtime.next_deadline_ms(), Some(11_160));
    let late = runtime.advance_to(60_000);
    assert_eq!(log_count(&late, LogKind::ClientWifiHandoverTimedOut), 1);
    assert_no_retry(&late);
}

#[test]
fn power_off_and_reset_handover_immediately_without_waiting_for_actual_disconnect() {
    for notice in [Input::PowerOff(slot(H)), Input::Reset(slot(H))] {
        let mut runtime = three(Config::default());
        let changed = runtime.apply(1_000, notice);
        assert_eq!(
            runtime.snapshot().slots[slot(H).index()],
            SlotPhase::Departing
        );
        assert_eq!(runtime.snapshot().host, Some(slot(A)));
        assert_eq!(
            kinds(&changed, A),
            [
                SendKind::Fw2,
                SendKind::StartHost,
                SendKind::DisableAutoSleep
            ]
        );
        assert!(kinds(&changed, H).is_empty());
        let wh = runtime.apply(6_160, Input::HostWifi(slot(A), ()));
        assert_eq!(kinds(&wh, B), HANDOVER);
        assert!(kinds(&wh, H).is_empty());
        assert!(sends(&runtime.apply(6_200, Input::Disconnected(slot(H)))).is_empty());
    }
}

#[test]
fn departing_clients_and_new_connections_in_an_old_candidate_slot_are_excluded() {
    for reconnect in [false, true] {
        let mut runtime = three(Config::default());
        runtime.apply(1_000, Input::Disconnected(slot(H)));
        runtime.apply(1_100, Input::PowerOff(slot(B)));
        if reconnect {
            runtime.apply(1_200, Input::Disconnected(slot(B)));
            fresh(&mut runtime, 1_300, B);
            tracking(&mut runtime, 1_400, B);
        }
        let wh = runtime.apply(6_160, Input::HostWifi(slot(A), ()));
        assert!(kinds(&wh, B).is_empty());
        assert_no_retry(&runtime.advance_to(60_000));
    }
}

#[test]
fn replacing_the_host_or_stopping_cancels_the_old_handover_timeout() {
    for input in [
        Input::Disconnected(slot(A)),
        Input::Stopped,
        Input::DongleRemoved,
    ] {
        let mut runtime = three(Config::default());
        runtime.apply(1_000, Input::Disconnected(slot(H)));
        runtime.apply(6_160, Input::HostWifi(slot(A), ()));
        runtime.apply(6_500, input);
        let late = runtime.advance_to(11_161);
        assert_eq!(log_count(&late, LogKind::ClientWifiHandoverTimedOut), 0);
        assert_no_retry(&late);
    }
}
