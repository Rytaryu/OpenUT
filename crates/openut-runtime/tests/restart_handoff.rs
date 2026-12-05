//! Synthetic replay of the restart, client reconnect, and host-Wi-Fi recovery.

use openut_core::event::{Event, PoseStatus};
use openut_dongle::record::TrackerLabel;
use openut_runtime::{
    Config, ConnId, DropReason, Input, LogKind, Output, Runtime, RuntimeView, Send, SendKind,
    SendOutcome, Slot, SlotPhase, Target, Validity,
};

fn slot(index: u8) -> Slot {
    Slot::new(index).unwrap()
}

fn target(index: u8) -> Target {
    Target {
        slot: slot(index),
        label: TrackerLabel(char::from(b'A' + index)),
    }
}

fn sends(trace: &[Output]) -> Vec<Send> {
    trace
        .iter()
        .filter_map(|output| match output {
            Output::Send(send) => Some(*send),
            _ => None,
        })
        .collect()
}

fn commands(trace: &[Output]) -> Vec<(u8, SendKind)> {
    sends(trace)
        .into_iter()
        .map(|send| (send.target.slot.number(), send.kind))
        .collect()
}

fn inherit(
    runtime: &mut Runtime<String>,
    at_ms: u64,
    index: u8,
    host: bool,
    wifi_connected: bool,
) -> Vec<Output> {
    let conn = runtime.current().connections[index as usize].unwrap();
    runtime.inherit_connection(at_ms, slot(index), conn, host, wifi_connected)
}

fn inherited(config: Config, host: u8) -> (Runtime<String>, Vec<Output>) {
    let mut runtime = Runtime::new(config);
    let mut trace = runtime.start(0);
    // A client's first report arrives before the verified host row.
    trace.extend(runtime.apply(10, Input::Attached(target(0))));
    trace.extend(inherit(&mut runtime, 11, 0, false, true));
    trace.extend(runtime.apply(12, Input::Attached(target(host))));
    trace.extend(inherit(&mut runtime, 13, host, true, false));
    // Another verified client arrives after the host has been adopted.
    trace.extend(runtime.apply(14, Input::Attached(target(2))));
    trace.extend(inherit(&mut runtime, 15, 2, false, true));
    (runtime, trace)
}

fn query_enabled() -> Config {
    Config {
        host_query_available: true,
        ..Config::default()
    }
}

#[test]
fn verified_restart_roles_do_not_initialize_or_restart_existing_connections() {
    let (mut runtime, mut trace) = inherited(query_enabled(), 1);
    let view = runtime.snapshot();
    assert_eq!(view.host, Some(slot(1)));
    assert_eq!(view.slots[0], SlotPhase::Tracking);
    assert_eq!(view.slots[1], SlotPhase::Host);
    assert_eq!(view.slots[2], SlotPhase::Tracking);
    assert!(!view.host_wifi_available);
    assert!(runtime.has_inherited_connections());
    assert!(runtime.handoff_wifi_connected(slot(0)));
    assert!(!runtime.handoff_wifi_connected(slot(1)));
    assert!(runtime.handoff_wifi_connected(slot(2)));
    assert_eq!(runtime.next_deadline_ms(), None);
    trace.extend(runtime.advance_to(1_000_000));
    assert!(sends(&trace).is_empty());
    assert!(!trace.iter().any(|output| matches!(
        output,
        Output::Event(Event::HostAssigned { .. })
            | Output::Event(Event::HostWifiQueried { .. })
            | Output::Event(Event::HostWifiTimedOut { .. })
    )));
}

#[test]
fn client_metadata_alone_cannot_resolve_an_unknown_host() {
    let mut runtime = Runtime::<String>::new(query_enabled());
    runtime.start(0);
    runtime.apply(10, Input::Attached(target(0)));
    assert!(sends(&inherit(&mut runtime, 11, 0, false, true)).is_empty());
    assert_eq!(runtime.snapshot().host, None);
    assert_eq!(runtime.snapshot().slots[0], SlotPhase::Attached);
    assert!(!runtime.has_inherited_connections());
    assert!(sends(&runtime.apply(100, Input::WifiRequest(slot(0)))).is_empty());
    assert!(sends(&runtime.advance_to(10_000)).is_empty());
}

#[test]
fn inherited_host_makes_a_fresh_connection_start_as_client_without_a_window() {
    let (mut runtime, _) = inherited(query_enabled(), 1);
    runtime.apply(100, Input::Connected(target(3)));
    let complete = runtime.apply(720, Input::IdentityComplete(slot(3)));
    assert_eq!(sends(&complete).len(), 8);
    assert!(commands(&complete).contains(&(3, SendKind::StartClient)));
    assert!(
        !commands(&complete)
            .iter()
            .any(|(_, kind)| *kind == SendKind::StartHost)
    );
    assert!(sends(&complete).iter().all(|send| send.at_ms == 720));
    assert_eq!(runtime.snapshot().host, Some(slot(1)));
    assert_eq!(runtime.snapshot().slots[3], SlotPhase::StartingClient);
    assert_eq!(runtime.next_deadline_ms(), None);
}

#[test]
fn inherited_host_departure_hands_over_only_to_verified_clients_and_retains_wc1() {
    let (mut runtime, _) = inherited(query_enabled(), 1);
    runtime.apply(20, Input::Attached(target(4)));
    let departure = runtime.apply(100, Input::PowerOff(slot(1)));
    assert_eq!(
        commands(&departure),
        [
            (0, SendKind::Fw2),
            (0, SendKind::StartHost),
            (0, SendKind::DisableAutoSleep),
        ]
    );
    assert_eq!(runtime.snapshot().host, Some(slot(0)));
    assert_eq!(runtime.snapshot().slots[4], SlotPhase::Attached);
    let wifi = runtime.apply(360, Input::HostWifi(slot(0), "synthetic-wifi".into()));
    assert_eq!(
        commands(&wifi),
        [
            (2, SendKind::Fw2),
            (2, SendKind::WifiHandover),
            (2, SendKind::WifiCountry),
            (2, SendKind::ShareWifi),
            (2, SendKind::Fw1),
        ]
    );
    assert!(sends(&runtime.apply(361, Input::Disconnected(slot(1)))).is_empty());
    assert_eq!(runtime.snapshot().host, Some(slot(0)));
}

#[test]
fn an_inherited_client_disconnect_does_not_change_the_host() {
    let (mut runtime, _) = inherited(query_enabled(), 1);
    let disconnected = runtime.apply(100, Input::Disconnected(slot(0)));
    assert!(sends(&disconnected).is_empty());
    assert_eq!(runtime.snapshot().host, Some(slot(1)));
    assert_eq!(runtime.snapshot().slots[0], SlotPhase::Empty);
    assert!(!runtime.handoff_wifi_connected(slot(0)));
}

#[test]
fn disabling_handoff_roles_keeps_the_previous_display_only_behavior() {
    let (mut runtime, trace) = inherited(
        Config {
            handoff_roles: false,
            ..query_enabled()
        },
        1,
    );
    assert!(sends(&trace).is_empty());
    assert_eq!(runtime.snapshot().host, None);
    assert_eq!(runtime.snapshot().inherited_host, Some(slot(1)));
    assert_eq!(runtime.snapshot().slots[..3], [SlotPhase::Attached; 3]);
    assert!(!runtime.has_inherited_connections());
    assert!(sends(&runtime.apply(100, Input::WifiRequest(slot(0)))).is_empty());
}

#[test]
fn stale_or_fresh_connection_metadata_cannot_assign_an_inherited_role() {
    let mut runtime = Runtime::<String>::new(query_enabled());
    runtime.start(0);
    runtime.apply(10, Input::Attached(target(1)));
    let old = runtime.current().connections[1].unwrap();
    assert!(
        runtime
            .inherit_connection(11, slot(1), ConnId(old.0 + 1), true, false)
            .is_empty()
    );
    assert_eq!(runtime.snapshot().host, None);
    runtime.apply(20, Input::Connected(target(1)));
    assert!(
        runtime
            .inherit_connection(21, slot(1), old, true, false)
            .is_empty()
    );
    let current = runtime.current().connections[1].unwrap();
    assert!(
        runtime
            .inherit_connection(22, slot(1), current, true, false)
            .is_empty()
    );
    assert_eq!(runtime.snapshot().host, None);
    assert_eq!(runtime.snapshot().slots[1], SlotPhase::Identifying);
}

#[test]
fn a_late_inherited_host_never_overwrites_a_host_started_by_this_launch() {
    let mut runtime = Runtime::<String>::new(query_enabled());
    runtime.start(0);
    runtime.apply(10, Input::Connected(target(3)));
    runtime.apply(20, Input::IdentityComplete(slot(3)));
    runtime.advance_to(1_021);
    assert_eq!(runtime.snapshot().host, Some(slot(3)));
    runtime.apply(1_100, Input::Attached(target(0)));
    inherit(&mut runtime, 1_101, 0, false, true);
    runtime.apply(1_102, Input::Attached(target(1)));
    let late = inherit(&mut runtime, 1_103, 1, true, false);
    assert!(sends(&late).is_empty());
    assert_eq!(runtime.snapshot().host, Some(slot(3)));
    assert_eq!(runtime.snapshot().inherited_host, None);
    assert_eq!(runtime.snapshot().slots[0], SlotPhase::Attached);
    assert_eq!(runtime.snapshot().slots[1], SlotPhase::Attached);
    assert!(!runtime.has_inherited_connections());
}

#[test]
fn a_verified_inherited_host_during_an_open_window_overrides_fresh_self_claims() {
    let mut runtime = Runtime::<String>::new(query_enabled());
    runtime.start(0);
    runtime.apply(10, Input::Connected(target(3)));
    runtime.apply(
        11,
        Input::HostClaim {
            slot: slot(3),
            host: true,
        },
    );
    runtime.apply(20, Input::IdentityComplete(slot(3)));
    runtime.apply(100, Input::Attached(target(1)));
    assert!(sends(&inherit(&mut runtime, 101, 1, true, false)).is_empty());
    let completed = runtime.advance_to(1_021);
    assert_eq!(runtime.snapshot().host, Some(slot(1)));
    assert!(commands(&completed).contains(&(3, SendKind::StartClient)));
    assert!(
        !commands(&completed)
            .iter()
            .any(|(_, kind)| *kind == SendKind::StartHost)
    );
    assert!(
        sends(&completed)
            .iter()
            .all(|send| send.target.slot == slot(3))
    );
}

fn query_after_reconnect(runtime: &mut Runtime<String>) -> Vec<Output> {
    runtime.apply(100, Input::Disconnected(slot(2)));
    runtime.apply(200, Input::Connected(target(2)));
    let started = runtime.apply(820, Input::IdentityComplete(slot(2)));
    assert!(commands(&started).contains(&(2, SendKind::StartClient)));
    runtime.apply(1_220, Input::WifiRequest(slot(2)))
}

#[test]
fn the_night_reconnect_queries_once_and_delivers_wifi_260_ms_later() {
    let (mut runtime, _) = inherited(query_enabled(), 4);
    let query = query_after_reconnect(&mut runtime);
    assert_eq!(
        commands(&query),
        [(4, SendKind::Fw2), (4, SendKind::QueryHostWifi)]
    );
    let current = runtime.current();
    for send in sends(&query) {
        assert_eq!(
            send.valid,
            Validity::Connection {
                conn: current.connections[4].unwrap(),
                host: Some(current.host),
                wifi: None,
            }
        );
        assert!(runtime.is_current(&send));
    }
    assert!(sends(&runtime.apply(1_300, Input::WifiRequest(slot(2)))).is_empty());
    let secret = "synthetic-private-wifi-value";
    let answer = runtime.apply(1_480, Input::HostWifi(slot(4), secret.into()));
    assert_eq!(
        commands(&answer),
        [(2, SendKind::ShareWifi), (2, SendKind::Fw1)]
    );
    assert!(answer.iter().any(|output| matches!(
        output,
        Output::Event(Event::HostWifiObtained { host: Some(key) }) if key.0 == 4
    )));
    assert!(runtime.snapshot().host_wifi_available);
    assert_eq!(runtime.host_wifi().map(String::as_str), Some(secret));
    let debug = format!("{query:?}{answer:?}");
    assert!(!debug.contains(secret));
    let log = answer
        .iter()
        .filter_map(|output| match output {
            Output::Log(log) => Some(log.to_string()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!log.contains(secret));
    assert!(log.contains("260"), "query reply diagnostic: {log}");
    let again = runtime.apply(1_500, Input::WifiRequest(slot(2)));
    assert_eq!(
        commands(&again),
        [(2, SendKind::ShareWifi), (2, SendKind::Fw1)]
    );
}

#[test]
fn pending_request_is_queried_when_the_inherited_host_is_verified_later() {
    let mut runtime = Runtime::<String>::new(query_enabled());
    runtime.start(0);
    runtime.apply(10, Input::Attached(target(2)));
    inherit(&mut runtime, 11, 2, false, false);
    assert!(sends(&runtime.apply(20, Input::WifiRequest(slot(2)))).is_empty());
    runtime.apply(30, Input::Attached(target(4)));
    let query = inherit(&mut runtime, 31, 4, true, false);
    assert_eq!(
        commands(&query),
        [(4, SendKind::Fw2), (4, SendKind::QueryHostWifi)]
    );
    let answer = runtime.apply(291, Input::HostWifi(slot(4), "synthetic-wifi".into()));
    assert_eq!(
        commands(&answer),
        [(2, SendKind::ShareWifi), (2, SendKind::Fw1)]
    );
}

#[test]
fn unanswered_queries_time_out_without_restarting_or_querying_again() {
    let (mut runtime, _) = inherited(query_enabled(), 4);
    query_after_reconnect(&mut runtime);
    assert_eq!(runtime.next_deadline_ms(), Some(3_220));
    assert!(runtime.advance_to(3_220).is_empty());
    let timeout = runtime.advance_to(3_221);
    assert!(sends(&timeout).is_empty());
    assert_eq!(
        timeout
            .iter()
            .filter(|output| matches!(
                output,
                Output::Event(Event::HostWifiTimedOut { host }) if host.0 == 4
            ))
            .count(),
        1
    );
    let repeated = runtime.apply(3_300, Input::WifiRequest(slot(2)));
    assert!(sends(&repeated).is_empty());
    assert!(repeated.iter().any(|output| matches!(
        output,
        Output::Event(Event::WifiRequestUnanswered { tracker: Some(key) }) if key.0 == 2
    )));
    assert!(sends(&runtime.advance_to(100_000)).is_empty());
}

#[test]
fn unavailable_query_modes_fail_to_guidance_without_a_command() {
    for config in [
        Config::default(),
        Config {
            host_query: false,
            ..query_enabled()
        },
    ] {
        let (mut runtime, _) = inherited(config, 4);
        let rejected = query_after_reconnect(&mut runtime);
        assert!(sends(&rejected).is_empty());
        assert!(rejected.iter().any(|output| matches!(
            output,
            Output::Event(Event::HostWifiTimedOut { host }) if host.0 == 4
        )));
        assert_eq!(runtime.next_deadline_ms(), None);
        assert!(sends(&runtime.advance_to(100_000)).is_empty());
    }
}

#[test]
fn ordinary_or_unknown_hosts_are_never_queried() {
    for adopted in [false, true] {
        let mut runtime = Runtime::<String>::new(query_enabled());
        runtime.start(0);
        if adopted {
            runtime.apply(10, Input::Attached(target(4)));
        } else {
            runtime.apply(10, Input::Connected(target(4)));
            runtime.apply(
                11,
                Input::HostClaim {
                    slot: slot(4),
                    host: true,
                },
            );
            runtime.apply(20, Input::IdentityComplete(slot(4)));
            runtime.advance_to(1_021);
        }
        runtime.apply(1_100, Input::Connected(target(2)));
        runtime.apply(1_720, Input::IdentityComplete(slot(2)));
        let requested = runtime.apply(2_120, Input::WifiRequest(slot(2)));
        assert!(
            !commands(&requested)
                .iter()
                .any(|(_, kind)| *kind == SendKind::QueryHostWifi)
        );
    }
}

#[test]
fn failed_or_dropped_query_prefix_cancels_wh_and_reports_guidance_once() {
    for outcome in [
        SendOutcome::Failed,
        SendOutcome::Dropped(DropReason::GateBroken),
    ] {
        let (mut runtime, _) = inherited(query_enabled(), 4);
        let query = sends(&query_after_reconnect(&mut runtime));
        assert_eq!(query.len(), 2);
        let failed = runtime.outcome(1_230, &query[0], outcome);
        assert!(sends(&failed).is_empty());
        assert_eq!(
            failed
                .iter()
                .filter(|output| matches!(
                    output,
                    Output::Event(Event::HostWifiTimedOut { host }) if host.0 == 4
                ))
                .count(),
            1
        );
        assert!(!runtime.is_current(&query[1]));
        let remainder = runtime.outcome(
            1_231,
            &query[1],
            SendOutcome::Dropped(DropReason::GateBroken),
        );
        assert!(
            !remainder
                .iter()
                .any(|output| matches!(output, Output::Event(Event::HostWifiTimedOut { .. })))
        );
        assert!(sends(&runtime.apply(1_240, Input::WifiRequest(slot(2)))).is_empty());
        assert!(sends(&runtime.advance_to(100_000)).is_empty());
    }
}

#[test]
fn disabling_the_query_gate_invalidates_the_queued_pair() {
    let (mut runtime, _) = inherited(query_enabled(), 4);
    let query = sends(&query_after_reconnect(&mut runtime));
    runtime.set_host_query_available(false);
    assert!(query.iter().all(|send| !runtime.is_current(send)));
    let rejected = runtime.outcome(
        1_230,
        &query[0],
        SendOutcome::Dropped(DropReason::GateBroken),
    );
    assert!(rejected.iter().any(|output| matches!(
        output,
        Output::Event(Event::HostWifiTimedOut { host }) if host.0 == 4
    )));
    assert!(sends(&runtime.apply(1_240, Input::WifiRequest(slot(2)))).is_empty());
}

#[test]
fn stale_query_outcomes_cannot_fail_a_replacement_host() {
    let (mut runtime, _) = inherited(query_enabled(), 4);
    let query = sends(&query_after_reconnect(&mut runtime));
    let replacement = runtime.apply(1_230, Input::Disconnected(slot(4)));
    assert!(commands(&replacement).contains(&(0, SendKind::StartHost)));
    assert!(query.iter().all(|send| !runtime.is_current(send)));
    for send in &query {
        let stale = runtime.outcome(1_240, send, SendOutcome::Failed);
        assert!(stale.is_empty());
    }
    let answered = runtime.apply(1_490, Input::HostWifi(slot(0), "synthetic-new-wifi".into()));
    assert_eq!(
        commands(&answered),
        [(2, SendKind::ShareWifi), (2, SendKind::Fw1)]
    );
    assert_eq!(runtime.snapshot().host, Some(slot(0)));
    assert!(runtime.snapshot().host_wifi_available);
}

#[test]
fn the_r1_host_power_cycle_recovers_a_waiting_client_without_query_support() {
    let (mut runtime, _) = inherited(Config::default(), 4);
    let guidance = query_after_reconnect(&mut runtime);
    assert!(guidance.iter().any(|output| matches!(
        output,
        Output::Event(Event::HostWifiTimedOut { host }) if host.0 == 4
    )));
    let switched = runtime.apply(1_500, Input::PowerOff(slot(4)));
    assert_eq!(
        commands(&switched),
        [
            (0, SendKind::Fw2),
            (0, SendKind::StartHost),
            (0, SendKind::DisableAutoSleep)
        ]
    );
    let wifi = runtime.apply(1_760, Input::HostWifi(slot(0), "synthetic-new-wifi".into()));
    assert_eq!(
        commands(&wifi),
        [(2, SendKind::ShareWifi), (2, SendKind::Fw1)]
    );
    runtime.apply(
        1_770,
        Input::WifiConnected {
            slot: slot(2),
            connected: true,
        },
    );
    runtime.apply(
        1_780,
        Input::Pose {
            slot: slot(2),
            status: PoseStatus::Ok,
        },
    );
    assert_eq!(runtime.snapshot().slots[2], SlotPhase::Tracking);
    runtime.apply(1_800, Input::Disconnected(slot(4)));
    runtime.apply(1_900, Input::Connected(target(4)));
    let former_host = runtime.apply(2_520, Input::IdentityComplete(slot(4)));
    assert!(commands(&former_host).contains(&(4, SendKind::StartClient)));
    assert_eq!(runtime.snapshot().host, Some(slot(0)));
}

fn saved_restart_replay(cadence: Option<u64>) -> (Vec<Output>, RuntimeView) {
    let mut runtime = Runtime::<String>::new(query_enabled());
    let mut trace = Vec::new();
    let mut next_tick = cadence;
    let mut previous_at = 0;
    for row in include_str!("fixtures/restart-handoff.csv").lines().skip(1) {
        let fields = row.split(',').collect::<Vec<_>>();
        assert_eq!(fields.len(), 3);
        let at_ms = fields[0].parse::<u64>().unwrap();
        let index = fields[2].parse::<u8>().unwrap();
        assert!(at_ms >= previous_at);
        previous_at = at_ms;
        while let Some(tick) = next_tick.filter(|tick| *tick < at_ms) {
            trace.extend(runtime.advance_to(tick));
            next_tick = cadence.map(|step| tick + step);
        }
        let output = match fields[1] {
            "start" => runtime.start(at_ms),
            "attached" => runtime.apply(at_ms, Input::Attached(target(index))),
            "client" => inherit(&mut runtime, at_ms, index, false, true),
            "host" => inherit(&mut runtime, at_ms, index, true, false),
            "disconnected" => runtime.apply(at_ms, Input::Disconnected(slot(index))),
            "connected" => runtime.apply(at_ms, Input::Connected(target(index))),
            "NAZZ" => runtime.apply(at_ms, Input::IdentityComplete(slot(index))),
            "WS" => runtime.apply(at_ms, Input::WifiRequest(slot(index))),
            "WH" => runtime.apply(
                at_ms,
                Input::HostWifi(slot(index), "synthetic-private-wifi".into()),
            ),
            "WC1" => runtime.apply(
                at_ms,
                Input::WifiConnected {
                    slot: slot(index),
                    connected: true,
                },
            ),
            "pose" => runtime.apply(
                at_ms,
                Input::Pose {
                    slot: slot(index),
                    status: PoseStatus::Ok,
                },
            ),
            _ => panic!("unknown synthetic replay event"),
        };
        trace.extend(output);
    }
    trace.extend(runtime.advance_to(10_000));
    (trace, runtime.snapshot())
}

#[test]
fn saved_restart_replay_is_independent_of_advance_cadence() {
    let (expected, final_view) = saved_restart_replay(None);
    assert_eq!(final_view.host, Some(slot(4)));
    assert_eq!(final_view.slots[2], SlotPhase::Tracking);
    assert!(final_view.host_wifi_available);
    assert_eq!(
        sends(&expected)
            .iter()
            .filter(|send| send.kind == SendKind::QueryHostWifi)
            .count(),
        1
    );
    assert!(expected.iter().any(|output| matches!(
        output,
        Output::Log(log) if log.kind == LogKind::HostQueryAnswered { elapsed_ms: 260 }
    )));
    for cadence in [37, 100] {
        assert_eq!(
            saved_restart_replay(Some(cadence)),
            (expected.clone(), final_view)
        );
    }
    assert!(!format!("{expected:?}").contains("synthetic-private-wifi"));
}
