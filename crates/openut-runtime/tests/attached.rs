use openut_core::event::{Event, PoseStatus};
use openut_core::tracker::Serial;
use openut_dongle::record::TrackerLabel;
use openut_runtime::{Config, Input, LogKind, Output, Runtime, SendKind, Slot, SlotPhase, Target};

fn target(index: u8) -> Target {
    Target {
        slot: Slot::new(index).unwrap(),
        label: TrackerLabel(char::from(b'A' + index)),
    }
}

fn commands(trace: &[Output]) -> Vec<(u8, SendKind)> {
    trace
        .iter()
        .filter_map(|output| match output {
            Output::Send(send) => Some((send.target.slot.number(), send.kind)),
            _ => None,
        })
        .collect()
}

fn attached() -> Runtime<()> {
    let mut runtime = Runtime::new(Config::default());
    runtime.start(0);
    for index in 0..3 {
        runtime.apply(1, Input::Attached(target(index)));
    }
    runtime
}

#[test]
fn attached_metadata_and_healthy_poses_never_start_or_select_a_host() {
    let mut runtime = Runtime::<()>::new(Config::default());
    let mut trace = runtime.start(0);
    for index in 0..3 {
        let slot = target(index).slot;
        trace.extend(runtime.apply(1, Input::Attached(target(index))));
        trace.extend(runtime.apply(
            2,
            Input::Serial {
                slot,
                serial: Serial(format!("synthetic-{index}")),
            },
        ));
        trace.extend(runtime.apply(
            3,
            Input::Firmware {
                slot,
                firmware: "1.2.3".to_owned(),
            },
        ));
        trace.extend(runtime.apply(4, Input::HostClaim { slot, host: true }));
        trace.extend(runtime.apply(5, Input::MapReady { slot, ready: true }));
        trace.extend(runtime.apply(6, Input::IdentityComplete(slot)));
    }
    for at in [100, 2_001, 3_001, 10_001, 20_000] {
        for index in 0..3 {
            trace.extend(runtime.apply(
                at,
                Input::Pose {
                    slot: target(index).slot,
                    status: PoseStatus::Ok,
                },
            ));
        }
    }
    assert!(commands(&trace).is_empty());
    assert_eq!(runtime.snapshot().slots[..3], [SlotPhase::Attached; 3]);
    assert_eq!(runtime.snapshot().host, None);
    assert_eq!(runtime.next_deadline_ms(), None);
    assert!(!trace.iter().any(|output| matches!(
        output,
        Output::Event(Event::HostAssigned { .. })
            | Output::Log(openut_runtime::RuntimeLog {
                kind: LogKind::IdentifyTimedOut,
                ..
            })
    )));
    assert_eq!(
        trace
            .iter()
            .filter(|output| matches!(output, Output::Log(log) if log.kind == LogKind::Attached))
            .count(),
        3
    );
    assert_eq!(
        trace
            .iter()
            .filter(|output| matches!(
                output,
                Output::Event(Event::SerialKnown {
                    firmware: Some(_),
                    ..
                })
            ))
            .count(),
        3
    );
    assert!(runtime.apply(20_001, Input::Attached(target(0))).is_empty());
}

#[test]
fn a_fresh_connection_after_attached_wifi_wait_starts_only_that_slot() {
    let mut runtime = attached();
    runtime.apply(10, Input::WifiRequest(target(0).slot));
    let previous = runtime.current().connections[0];
    let mut trace = runtime.apply(20, Input::Connected(target(0)));
    assert_ne!(runtime.current().connections[0], previous);
    assert_eq!(runtime.snapshot().slots[0], SlotPhase::Identifying);
    let current = runtime.current().connections[0];
    assert!(runtime.apply(21, Input::Connected(target(0))).is_empty());
    assert_eq!(runtime.current().connections[0], current);
    trace.extend(runtime.apply(30, Input::IdentityComplete(target(0).slot)));
    trace.extend(runtime.advance_to(1_031));
    let actual = commands(&trace);
    assert_eq!(actual.len(), 8);
    assert!(actual.iter().all(|(index, _)| *index == 0));
    assert!(actual.contains(&(0, SendKind::StartHost)));
    assert_eq!(runtime.snapshot().slots[1..3], [SlotPhase::Attached; 2]);
}

#[test]
fn attached_wifi_requests_wait_for_a_current_host_and_skip_initialization() {
    let mut runtime = attached();
    let waiting = runtime.apply(10, Input::WifiRequest(target(1).slot));
    assert!(commands(&waiting).is_empty());
    assert_eq!(runtime.snapshot().slots[1], SlotPhase::WaitingForWifi);
    assert_eq!(runtime.next_deadline_ms(), None);
    assert_eq!(waiting.iter().filter(|output| matches!(output, Output::Log(log) if log.kind == LogKind::AttachedWifiRequested)).count(), 1);
    assert!(
        runtime
            .apply(11, Input::WifiRequest(target(1).slot))
            .is_empty()
    );
    runtime.apply(20, Input::Connected(target(0)));
    runtime.apply(30, Input::IdentityComplete(target(0).slot));
    let start = runtime.advance_to(1_031);
    assert_eq!(commands(&start).len(), 8);
    assert!(commands(&start).iter().all(|(index, _)| *index == 0));
    let wifi = runtime.apply(1_040, Input::HostWifi(target(0).slot, ()));
    assert_eq!(
        commands(&wifi),
        [(1, SendKind::ShareWifi), (1, SendKind::Fw1)]
    );
    assert_eq!(runtime.snapshot().slots[2], SlotPhase::Attached);
    let available = runtime.apply(1_050, Input::WifiRequest(target(2).slot));
    assert_eq!(
        commands(&available),
        [(2, SendKind::ShareWifi), (2, SendKind::Fw1)]
    );
}

#[test]
fn attached_slots_are_never_host_replacement_candidates() {
    let mut runtime = attached();
    runtime.apply(
        10,
        Input::HostClaim {
            slot: target(0).slot,
            host: true,
        },
    );
    runtime.apply(20, Input::Connected(target(2)));
    runtime.apply(30, Input::IdentityComplete(target(2).slot));
    runtime.advance_to(1_031);
    assert_eq!(runtime.snapshot().host, Some(target(2).slot));
    let removed = runtime.apply(1_040, Input::Disconnected(target(2).slot));
    assert!(commands(&removed).is_empty());
    assert!(commands(&runtime.advance_to(20_000)).is_empty());
    assert_eq!(runtime.snapshot().host, None);
    assert_eq!(runtime.next_deadline_ms(), None);
    assert_eq!(runtime.snapshot().slots[..2], [SlotPhase::Attached; 2]);
}

#[test]
fn explicit_setup_selects_only_its_attached_host_and_unsent_setup_preserves_attachment() {
    let mut runtime = attached();
    let connection = runtime.setup_connection(target(1).slot).unwrap();
    runtime.prepare_setup_host(10, connection);
    assert!(runtime.release_setup_host(20).is_empty());
    assert_eq!(runtime.snapshot().slots[..3], [SlotPhase::Attached; 3]);
    runtime.prepare_setup_host(30, connection);
    let selected = runtime.select_setup_host(40, connection);
    assert!(commands(&selected).is_empty());
    assert_eq!(runtime.snapshot().host, Some(target(1).slot));
    assert_eq!(runtime.snapshot().slots[1], SlotPhase::StartingHost);
    assert_eq!(runtime.snapshot().slots[0], SlotPhase::Attached);
    assert_eq!(runtime.snapshot().slots[2], SlotPhase::Attached);
}

#[test]
fn attachment_logs_are_once_per_transition_and_display_only_a_slot() {
    let mut runtime = Runtime::<()>::new(Config::default());
    runtime.start(0);
    let attached = runtime.apply(10, Input::Attached(target(2)));
    runtime.apply(
        11,
        Input::Serial {
            slot: target(2).slot,
            serial: Serial("synthetic-private-serial".to_owned()),
        },
    );
    let waiting = runtime.apply(20, Input::WifiRequest(target(2).slot));
    let lines: Vec<_> = attached
        .iter()
        .chain(&waiting)
        .filter_map(|output| match output {
            Output::Log(log) => Some(log.to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(
        lines,
        [
            "10 ms 枠 2 起動前から接続されていたトラッカーを引き継ぎました。命令は送りません",
            "20 ms 枠 2 引き継いだトラッカーの要求で、Wi-Fi 情報を待つ状態に移りました",
        ]
    );
    assert!(
        lines
            .iter()
            .all(|line| !line.contains("synthetic-private-serial") && !line.contains('C'))
    );
    assert!(
        runtime
            .apply(30, Input::WifiRequest(target(2).slot))
            .is_empty()
    );
}
