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
                kind: LogKind::IdentifyCompleted { .. },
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
    assert!(actual.contains(&(0, SendKind::StartClient)));
    assert_eq!(runtime.snapshot().host, None);
    assert_eq!(runtime.next_deadline_ms(), None);
    assert_eq!(runtime.snapshot().slots[1..3], [SlotPhase::Attached; 2]);
}

#[test]
fn adopted_and_fresh_clients_wait_without_promoting_an_unknown_host() {
    let mut runtime = attached();
    let waiting = runtime.apply(10, Input::WifiRequest(target(1).slot));
    assert!(commands(&waiting).is_empty());
    assert_eq!(runtime.snapshot().slots[1], SlotPhase::WaitingForWifi);
    assert!(!runtime.is_attached(target(1).slot));
    assert!(!runtime.has_connection_notice(target(1).slot));
    assert!(runtime.has_attached());
    assert_eq!(runtime.next_deadline_ms(), None);
    assert!(!waiting.iter().any(|output| matches!(output,
        Output::Event(Event::WifiRequestUnanswered { tracker: Some(key) }) if key.0 == 1
    )));
    // A non-host begins immediately, without a host-selection window.
    runtime.apply(20, Input::Connected(target(3)));
    runtime.apply(
        21,
        Input::HostClaim {
            slot: target(3).slot,
            host: false,
        },
    );
    let start = runtime.apply(30, Input::IdentityComplete(target(3).slot));
    assert_eq!(commands(&start).len(), 8);
    assert!(commands(&start).contains(&(3, SendKind::StartClient)));
    assert_eq!(runtime.snapshot().host, None);
    assert_eq!(runtime.next_deadline_ms(), None);
    let unanswered = runtime.apply(31, Input::WifiRequest(target(3).slot));
    assert!(commands(&unanswered).is_empty());
    assert!(!unanswered.iter().any(|output| matches!(output,
        Output::Event(Event::WifiRequestUnanswered { tracker: Some(key) }) if key.0 == 3
    )));
    assert!(commands(&runtime.advance_to(100_000)).is_empty());
    // A fresh, explicit host claim resolves the unknown host immediately.
    runtime.apply(100_010, Input::Connected(target(0)));
    runtime.apply(
        100_011,
        Input::HostClaim {
            slot: target(0).slot,
            host: true,
        },
    );
    let host = runtime.apply(100_020, Input::IdentityComplete(target(0).slot));
    assert_eq!(commands(&host).len(), 8);
    assert!(commands(&host).contains(&(0, SendKind::StartHost)));
    assert_eq!(runtime.snapshot().host, Some(target(0).slot));
    let wifi = runtime.apply(100_021, Input::HostWifi(target(0).slot, ()));
    assert_eq!(
        commands(&wifi),
        [
            (1, SendKind::ShareWifi),
            (1, SendKind::Fw1),
            (3, SendKind::ShareWifi),
            (3, SendKind::Fw1)
        ]
    );
    // WS leaves adoption, so a known host supplies only Wi-Fi, not initialization.
    let repeated = runtime.apply(100_022, Input::WifiRequest(target(1).slot));
    assert_eq!(
        commands(&repeated),
        [(1, SendKind::ShareWifi), (1, SendKind::Fw1)]
    );
    assert!(
        !repeated
            .iter()
            .any(|output| matches!(output, Output::Log(_)))
    );
    let available = runtime.apply(100_023, Input::WifiRequest(target(2).slot));
    assert_eq!(
        commands(&available),
        [(2, SendKind::ShareWifi), (2, SendKind::Fw1)]
    );
    assert!(!runtime.has_attached());
}

#[test]
fn wifi_waiters_leave_adoption_and_can_replace_a_known_host_but_untouched_slots_cannot() {
    let mut runtime = attached();
    runtime.apply(20, Input::Connected(target(2)));
    runtime.apply(
        29,
        Input::HostClaim {
            slot: target(2).slot,
            host: true,
        },
    );
    runtime.apply(30, Input::IdentityComplete(target(2).slot));
    assert_eq!(runtime.snapshot().host, Some(target(2).slot));
    let conn = runtime.current().connections[0];
    // The known host has not sent WH yet: WS waits for its original deadline.
    let host_deadline = runtime.next_deadline_ms();
    let requested = runtime.apply(31, Input::WifiRequest(target(0).slot));
    assert!(commands(&requested).is_empty());
    assert!(
        !requested
            .iter()
            .any(|output| matches!(output, Output::Event(Event::HostWifiQueried { .. })))
    );
    assert_eq!(runtime.next_deadline_ms(), host_deadline);
    assert!(!runtime.is_attached(target(0).slot));
    assert_eq!(runtime.current().connections[0], conn);
    assert!(commands(&runtime.apply(32, Input::WifiRequest(target(0).slot))).is_empty());
    let wifi = runtime.apply(33, Input::HostWifi(target(2).slot, ()));
    assert_eq!(
        commands(&wifi),
        [(0, SendKind::ShareWifi), (0, SendKind::Fw1)]
    );
    let removed = runtime.apply(34, Input::Disconnected(target(2).slot));
    assert_eq!(
        commands(&removed),
        [
            (0, SendKind::Fw2),
            (0, SendKind::StartHost),
            (0, SendKind::DisableAutoSleep)
        ]
    );
    assert_eq!(runtime.snapshot().host, Some(target(0).slot));
    assert_eq!(runtime.snapshot().slots[1], SlotPhase::Attached);
    assert!(runtime.is_attached(target(1).slot));
    // Removing untouched adoption itself never hands off the host.
    let untouched_removed = runtime.apply(35, Input::Disconnected(target(1).slot));
    assert!(commands(&untouched_removed).is_empty());
    assert_eq!(runtime.snapshot().host, Some(target(0).slot));
}

#[test]
fn explicit_setup_cannot_prepare_or_select_a_host_while_any_adopted_connection_remains() {
    let mut runtime = attached();
    let connection = runtime.setup_connection(target(1).slot).unwrap();
    runtime.prepare_setup_host(10, connection);
    assert!(runtime.release_setup_host(20).is_empty());
    assert_eq!(runtime.snapshot().slots[..3], [SlotPhase::Attached; 3]);
    runtime.prepare_setup_host(30, connection);
    let selected = runtime.select_setup_host(40, connection);
    assert!(commands(&selected).is_empty());
    assert_eq!(runtime.snapshot().host, None);
    assert_eq!(runtime.snapshot().slots[1], SlotPhase::Attached);
    assert_eq!(runtime.snapshot().slots[0], SlotPhase::Attached);
    assert_eq!(runtime.snapshot().slots[2], SlotPhase::Attached);
}

#[test]
fn attachment_logs_are_once_per_transition_and_display_only_a_slot_and_anonymous_name() {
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
            "10 ms 枠 2（C） 起動前から接続されていたトラッカーを引き継ぎました。命令は送りません",
            "20 ms 枠 2 引き継いだトラッカーの要求で、Wi-Fi 情報を待つ状態に移りました",
            "20 ms 枠 2（C） ホストの Wi-Fi 情報を待っています",
        ]
    );
    assert!(
        lines
            .iter()
            .all(|line| !line.contains("synthetic-private-serial"))
    );
    let repeated = runtime.apply(30, Input::WifiRequest(target(2).slot));
    assert!(commands(&repeated).is_empty());
    assert!(
        !repeated
            .iter()
            .any(|output| matches!(output, Output::Log(_)))
    );
}

#[test]
fn setup_adoption_gate_preserves_existing_gate_priority_and_does_not_reset_an_attempt() {
    use openut_runtime::setup::{Failure, Setup, SetupConfig, SetupGate, SetupInput, Stage};

    let mut setup = Setup::new(SetupConfig::default());
    setup.apply(0, SetupInput::AttachedTrackers(true));
    assert_eq!(setup.start_block(), Some(Failure::DongleRemoved));
    setup.apply(
        0,
        SetupInput::Gate(SetupGate {
            feature_enabled: true,
            dongle_present: true,
            hub_running: true,
        }),
    );
    assert_eq!(setup.start_block(), Some(Failure::HubRunning));
    setup.apply(
        0,
        SetupInput::Gate(SetupGate {
            feature_enabled: true,
            dongle_present: true,
            hub_running: false,
        }),
    );
    assert_eq!(setup.start_block(), Some(Failure::AttachedTrackers));
    assert!(setup.apply(1, SetupInput::Start).is_empty());
    assert_eq!(setup.view().stage, Stage::Idle);
    setup.apply(2, SetupInput::AttachedTrackers(false));
    assert_eq!(setup.start_block(), Some(Failure::NoTrackers));
    let connection = openut_runtime::setup::SetupConnection {
        target: target(0),
        conn: openut_runtime::ConnId(1),
    };
    setup.apply(3, SetupInput::Connected(connection));
    setup.apply(
        3,
        SetupInput::Pose {
            connection,
            status: PoseStatus::Ok,
            orientation: None,
        },
    );
    setup.apply(4, SetupInput::Start);
    assert_eq!(setup.view().stage, Stage::Identify);
    setup.apply(5, SetupInput::AttachedTrackers(true));
    assert_eq!(setup.view().stage, Stage::Identify);
    assert_eq!(setup.start_block(), Some(Failure::AttachedTrackers));
    assert!(setup.apply(6, SetupInput::Button(connection)).is_empty());
    assert_eq!(setup.view().stage, Stage::Identify);
}

#[test]
fn discovery_keeps_the_original_pick_deadline_and_chooses_only_the_smallest_host_claim() {
    for claimed in [vec![], vec![2u8, 1], vec![2, 1, 0]] {
        for exit in [0, 1, 2] {
            let mut runtime = Runtime::<()>::new(Config::default());
            runtime.start(0);
            runtime.apply(1, Input::Connected(target(2)));
            runtime.apply(
                2,
                Input::HostClaim {
                    slot: target(2).slot,
                    host: claimed.contains(&2),
                },
            );
            runtime.apply(10, Input::IdentityComplete(target(2).slot));
            assert_eq!(runtime.next_deadline_ms(), Some(1_010));
            let discovered = runtime.apply(500, Input::Attached(target(4)));
            assert!(commands(&discovered).is_empty());
            assert_eq!(runtime.next_deadline_ms(), Some(1_010));
            runtime.apply(600, Input::Connected(target(1)));
            runtime.apply(
                601,
                Input::HostClaim {
                    slot: target(1).slot,
                    host: claimed.contains(&1),
                },
            );
            // Adoption can disappear before the window ends; its window policy persists.
            match exit {
                1 => {
                    assert!(
                        commands(&runtime.apply(700, Input::WifiRequest(target(4).slot)))
                            .is_empty()
                    );
                }
                2 => {
                    assert!(
                        commands(&runtime.apply(700, Input::Disconnected(target(4).slot)))
                            .is_empty()
                    );
                }
                _ => {}
            }
            runtime.apply(800, Input::Connected(target(0)));
            runtime.apply(
                801,
                Input::HostClaim {
                    slot: target(0).slot,
                    host: claimed.contains(&0),
                },
            );
            assert!(
                commands(&runtime.apply(1_009, Input::IdentityComplete(target(1).slot))).is_empty()
            );
            assert!(
                commands(&runtime.apply(1_010, Input::IdentityComplete(target(0).slot))).is_empty()
            );
            assert!(commands(&runtime.advance_to(1_010)).is_empty());
            let selected = runtime.advance_to(1_011);
            let actual = commands(&selected);
            assert_eq!(actual.len(), 24);
            let hosts: Vec<_> = actual
                .iter()
                .filter_map(|(slot, kind)| (*kind == SendKind::StartHost).then_some(*slot))
                .collect();
            assert_eq!(
                hosts,
                claimed
                    .iter()
                    .min()
                    .copied()
                    .into_iter()
                    .collect::<Vec<_>>()
            );
            assert!(actual.iter().all(|(slot, _)| *slot < 3));
            assert!(
                selected
                    .iter()
                    .all(|output| !matches!(output, Output::Send(send) if send.at_ms != 1_010))
            );
            let removed = runtime.apply(1_012, Input::Disconnected(target(4).slot));
            assert!(commands(&removed).is_empty());
            if claimed.is_empty() {
                assert_eq!(runtime.snapshot().host, None);
                assert!(commands(&runtime.advance_to(100_000)).is_empty());
            }
        }
    }
}

#[test]
fn identity_information_requires_an_end_marker_even_while_an_attached_host_is_unknown() {
    let mut runtime = attached();
    runtime.apply(10, Input::Connected(target(3)));
    runtime.apply(10, Input::IdentityField(target(3).slot));
    assert!(commands(&runtime.advance_to(2_010)).is_empty());
    assert!(commands(&runtime.advance_to(30_010)).is_empty());
    assert_eq!(runtime.snapshot().slots[3], SlotPhase::Identifying);
    let completed = runtime.apply(30_011, Input::IdentityComplete(target(3).slot));
    assert_eq!(commands(&completed).len(), 8);
    assert!(commands(&completed).contains(&(3, SendKind::StartClient)));
    assert!(
        !commands(&completed)
            .iter()
            .any(|(_, kind)| *kind == SendKind::StartHost)
    );
    assert_eq!(runtime.next_deadline_ms(), None);
    let requested = runtime.apply(30_012, Input::WifiRequest(target(3).slot));
    assert!(commands(&requested).is_empty());
    assert!(
        !requested
            .iter()
            .any(|output| matches!(output, Output::Event(Event::WifiRequestUnanswered { .. })))
    );
}
