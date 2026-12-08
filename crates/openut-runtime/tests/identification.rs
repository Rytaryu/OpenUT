use openut_core::event::{Event, PoseStatus};
use openut_core::tracker::Serial;
use openut_dongle::record::TrackerLabel;
use openut_runtime::{
    IdentifyCompletion, Input, LogKind, Output, Runtime, RuntimeLog, SendKind, Slot, SlotPhase,
    Target,
};

const START: [SendKind; 8] = [
    SendKind::AssignNumber,
    SendKind::Atw,
    SendKind::CameraRate,
    SendKind::SyncClock,
    SendKind::WifiCountry,
    SendKind::Fw2,
    SendKind::StartHost,
    SendKind::DisableAutoSleep,
];

fn target(index: u8) -> Target {
    Target {
        slot: Slot::new(index).unwrap(),
        label: TrackerLabel(char::from(b'A' + index)),
    }
}

#[test]
fn power_readiness_belongs_to_the_connection_and_survives_only_completed_identity() {
    let mut runtime: Runtime = Runtime::new(Default::default());
    runtime.start(0);
    let slot = target(2).slot;
    runtime.apply(0, Input::Connected(target(2)));
    let first = runtime.current().connections[slot.index()].unwrap();
    assert!(!runtime.is_identified(slot));
    runtime.apply(1, Input::IdentityComplete(slot));
    assert!(runtime.is_identified(slot));
    runtime.apply(2, Input::PowerOff(slot));
    assert_eq!(runtime.snapshot().slots[2], SlotPhase::Departing);
    assert!(runtime.is_identified(slot));
    runtime.apply(3, Input::Connected(target(2)));
    assert_ne!(runtime.current().connections[slot.index()], Some(first));
    assert!(!runtime.is_identified(slot));
    runtime.apply(4, Input::PowerOff(slot));
    assert_eq!(runtime.snapshot().slots[2], SlotPhase::Departing);
    assert!(!runtime.is_identified(slot));
}

#[test]
fn power_readiness_requires_the_end_marker_but_preserves_unnamed_attached_trackers() {
    let mut runtime: Runtime = Runtime::new(Default::default());
    runtime.start(0);
    let slot = target(2).slot;
    runtime.apply(0, Input::Connected(target(2)));
    runtime.advance_to(30_000);
    assert!(!runtime.is_identified(slot));
    runtime.apply(30_001, Input::IdentityField(slot));
    runtime.advance_to(32_001);
    assert!(!runtime.is_identified(slot));
    runtime.advance_to(32_002);
    assert!(!runtime.is_identified(slot));
    runtime.apply(32_003, Input::IdentityComplete(slot));
    assert!(runtime.is_identified(slot));
    let inherited = target(0).slot;
    runtime.apply(32_004, Input::Attached(target(0)));
    assert!(runtime.is_identified(inherited));
}

fn sends(trace: &[Output]) -> Vec<(u64, u8, SendKind)> {
    trace
        .iter()
        .filter_map(|item| match item {
            Output::Send(send) => Some((send.at_ms, send.target.slot.number(), send.kind)),
            _ => None,
        })
        .collect()
}

fn logs(trace: &[Output]) -> Vec<RuntimeLog> {
    trace
        .iter()
        .filter_map(|item| match item {
            Output::Log(log) => Some(*log),
            _ => None,
        })
        .collect()
}

fn replay(scenario: &str, ticks: bool) -> (Runtime, Vec<Output>) {
    let mut runtime = Runtime::new(Default::default());
    let mut trace = runtime.start(0);
    let mut next_tick = 100;
    for line in include_str!("../../../tests/fixtures/dongle/nh1-identification.csv").lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let fields: Vec<_> = line.split(',').collect();
        if fields[0] != scenario {
            continue;
        }
        let at_ms = fields[1].parse().unwrap();
        if ticks {
            while next_tick <= at_ms {
                trace.extend(runtime.advance_to(next_tick));
                next_tick += 100;
            }
        }
        let slot = target(0).slot;
        let input = match fields[2] {
            "connect" => Some(Input::Connected(target(0))),
            "field" => Some(Input::IdentityField(slot)),
            "serial" => Some(Input::Serial {
                slot,
                serial: Serial("synthetic-private-serial".to_owned()),
            }),
            "firmware" => Some(Input::Firmware {
                slot,
                firmware: "1.2.3".to_owned(),
            }),
            "nazz" => Some(Input::IdentityComplete(slot)),
            "advance" => None,
            _ => panic!("unknown synthetic input"),
        };
        trace.extend(match input {
            Some(input) => runtime.apply(at_ms, input),
            None => runtime.advance_to(at_ms),
        });
    }
    (runtime, trace)
}

#[test]
fn no_identity_never_starts_and_reports_the_stall_once_at_twenty_seconds() {
    let (runtime, trace) = replay("silent", false);
    assert!(sends(&trace).is_empty());
    assert_eq!(runtime.snapshot().slots[0], SlotPhase::Identifying);
    assert_eq!(runtime.snapshot().host, None);
    assert!(runtime.snapshot().identify_stalled[0]);
    assert_eq!(runtime.next_deadline_ms(), None);
    assert_eq!(logs(&trace).len(), 1);
    assert_eq!(logs(&trace)[0].at_ms, 20_000);
    assert_eq!(
        logs(&trace)[0].kind,
        LogKind::IdentifyStalled {
            field_count: 0,
            since_last_field_ms: None,
        }
    );
    let message = logs(&trace)[0].to_string();
    assert!(message.contains("名乗りの項目: 0 件、最後の項目なし"));
    assert!(!message.contains("（A）"));
    assert!(!message.contains("NAZZ なしの待機期限"));
    assert_eq!(
        trace
            .iter()
            .filter(|item| matches!(item, Output::Event(Event::IdentifyStalled { .. })))
            .count(),
        1
    );
}

#[test]
fn delayed_identity_clears_the_advice_and_starts_the_same_command_sequence() {
    let (runtime, trace) = replay("late", false);
    assert!(!runtime.snapshot().identify_stalled[0]);
    assert_eq!(sends(&trace), START.map(|kind| (26_000, 0, kind)));
    assert!(logs(&trace).iter().any(|log| {
        log.at_ms == 25_000
            && log.kind
                == LogKind::IdentifyCompleted {
                    reason: IdentifyCompletion::EndMarker,
                    elapsed_ms: 25_000,
                }
    }));
}

#[test]
fn normal_end_marker_keeps_the_existing_timing_and_logs_only_public_facts() {
    let (_, trace) = replay("normal", false);
    assert_eq!(sends(&trace), START.map(|kind| (1_620, 0, kind)));
    let completion = logs(&trace);
    assert_eq!(completion.len(), 1);
    assert_eq!(completion[0].at_ms, 620);
    assert_eq!(
        completion[0].kind,
        LogKind::IdentifyCompleted {
            reason: IdentifyCompletion::EndMarker,
            elapsed_ms: 620,
        }
    );
    let message = completion[0].to_string();
    assert!(message.contains("NAZZ") && message.contains("620 ms"));
    assert!(message.contains("枠 0（A）"));
}

#[test]
fn missing_end_marker_keeps_waiting_after_device_information_and_logs_only_counts() {
    let (mut runtime, mut trace) = replay("quiet", false);
    assert!(sends(&trace).is_empty());
    assert_eq!(runtime.snapshot().slots[0], SlotPhase::Identifying);
    assert_eq!(runtime.snapshot().host, None);
    assert!(logs(&trace).is_empty());
    assert_eq!(runtime.next_deadline_ms(), Some(20_000));
    trace.extend(runtime.advance_to(20_001));
    let stalled = logs(&trace);
    assert_eq!(stalled.len(), 1);
    assert_eq!(stalled[0].at_ms, 20_000);
    assert_eq!(
        stalled[0].kind,
        LogKind::IdentifyStalled {
            field_count: 2,
            since_last_field_ms: Some(19_500),
        }
    );
    assert!(sends(&trace).is_empty());
    let message = stalled[0].to_string();
    assert!(message.contains("名乗りの項目: 2 件、最後の項目から 19500 ms"));
    assert!(!message.contains("（A）"));
    assert!(!message.contains("synthetic-private-serial"));
    assert!(!message.contains("1.2.3"));
    assert!(!message.contains("NAZZ なしの待機期限"));
}

#[test]
fn hundred_millisecond_ticks_do_not_change_any_saved_replay_output() {
    for scenario in ["silent", "late", "normal", "quiet"] {
        let (sparse, expected) = replay(scenario, false);
        let (ticked, actual) = replay(scenario, true);
        assert_eq!(actual, expected, "{scenario}");
        assert_eq!(ticked.snapshot(), sparse.snapshot(), "{scenario}");
    }
}

#[test]
fn non_identity_facts_do_not_create_a_start_or_a_host_candidate() {
    let mut runtime = Runtime::<()>::new(Default::default());
    let mut trace = runtime.start(0);
    trace.extend(runtime.apply(0, Input::Connected(target(0))));
    trace.extend(runtime.apply(
        100,
        Input::Pose {
            slot: target(0).slot,
            status: PoseStatus::Ok,
        },
    ));
    trace.extend(runtime.apply(
        200,
        Input::HostClaim {
            slot: target(0).slot,
            host: true,
        },
    ));
    trace.extend(runtime.apply(
        300,
        Input::MapReady {
            slot: target(0).slot,
            ready: true,
        },
    ));
    trace.extend(runtime.apply(400, Input::WifiRequest(target(0).slot)));
    trace.extend(runtime.advance_to(30_000));
    assert!(sends(&trace).is_empty());
    assert_eq!(runtime.snapshot().slots[0], SlotPhase::Identifying);
    assert_eq!(runtime.snapshot().host, None);
}

#[test]
fn reconnect_and_stop_discard_the_previous_identity_and_hint_deadlines() {
    let mut runtime = Runtime::<()>::new(Default::default());
    runtime.start(0);
    runtime.apply(0, Input::Connected(target(0)));
    runtime.apply(100, Input::IdentityField(target(0).slot));
    runtime.apply(200, Input::Disconnected(target(0).slot));
    runtime.apply(300, Input::Connected(target(0)));
    assert!(runtime.advance_to(2_101).is_empty());
    assert_eq!(runtime.snapshot().slots[0], SlotPhase::Identifying);
    let hint = runtime.advance_to(20_301);
    assert_eq!(logs(&hint)[0].at_ms, 20_300);
    assert_eq!(
        logs(&hint)[0].kind,
        LogKind::IdentifyStalled {
            field_count: 0,
            since_last_field_ms: None,
        }
    );
    runtime.apply(20_302, Input::Stopped);
    assert!(runtime.advance_to(100_000).is_empty());
    assert_eq!(runtime.snapshot().slots, [SlotPhase::Empty; 5]);
    assert_eq!(runtime.snapshot().identify_stalled, [false; 5]);
}

#[test]
fn identity_fields_do_not_create_a_completion_deadline() {
    let mut runtime = Runtime::<()>::new(Default::default());
    runtime.start(0);
    runtime.apply(0, Input::Connected(target(0)));
    runtime.apply(300, Input::IdentityField(target(0).slot));
    assert_eq!(runtime.next_deadline_ms(), Some(20_000));
    assert!(
        runtime
            .apply(2_300, Input::IdentityField(target(0).slot))
            .is_empty()
    );
    assert_eq!(runtime.next_deadline_ms(), Some(20_000));
    assert!(runtime.advance_to(4_300).is_empty());
    let end = runtime.apply(4_300, Input::IdentityComplete(target(0).slot));
    assert_eq!(logs(&end).len(), 1);
    assert!(matches!(
        logs(&end)[0].kind,
        LogKind::IdentifyCompleted {
            reason: IdentifyCompletion::EndMarker,
            ..
        }
    ));
}

#[test]
fn identifying_connections_are_not_host_replacements_or_handover_recipients() {
    let mut runtime = Runtime::<()>::new(Default::default());
    let mut trace = runtime.start(0);
    trace.extend(runtime.apply(0, Input::Connected(target(0))));
    trace.extend(runtime.apply(100, Input::IdentityComplete(target(0).slot)));
    trace.extend(runtime.apply(1_101, Input::HostWifi(target(0).slot, ())));
    for (at_ms, index) in [(1_200, 2), (1_300, 3)] {
        let slot = target(index).slot;
        trace.extend(runtime.apply(at_ms, Input::Connected(target(index))));
        trace.extend(runtime.apply(at_ms + 1, Input::IdentityComplete(slot)));
        trace.extend(runtime.apply(at_ms + 2, Input::WifiRequest(slot)));
        trace.extend(runtime.apply(
            at_ms + 3,
            Input::WifiConnected {
                slot,
                connected: true,
            },
        ));
        trace.extend(runtime.apply(
            at_ms + 4,
            Input::Pose {
                slot,
                status: PoseStatus::Ok,
            },
        ));
    }
    trace.extend(runtime.apply(1_400, Input::Connected(target(1))));
    trace.extend(runtime.apply(
        1_401,
        Input::HostClaim {
            slot: target(1).slot,
            host: true,
        },
    ));
    trace.extend(runtime.apply(1_402, Input::WifiRequest(target(1).slot)));
    trace.extend(runtime.apply(
        1_403,
        Input::WifiConnected {
            slot: target(1).slot,
            connected: true,
        },
    ));
    trace.extend(runtime.apply(
        1_404,
        Input::Pose {
            slot: target(1).slot,
            status: PoseStatus::Ok,
        },
    ));
    trace.extend(runtime.apply(2_000, Input::PowerOff(target(0).slot)));
    assert_eq!(runtime.snapshot().host, Some(target(2).slot));
    trace.extend(runtime.apply(2_500, Input::HostWifi(target(2).slot, ())));
    trace.extend(runtime.advance_to(30_000));
    assert_eq!(runtime.snapshot().slots[1], SlotPhase::Identifying);
    assert!(sends(&trace).iter().all(|(_, slot, _)| *slot != 1));
    assert!(
        sends(&trace)
            .iter()
            .any(|(_, slot, kind)| *slot == 3 && *kind == SendKind::WifiHandover)
    );
}
