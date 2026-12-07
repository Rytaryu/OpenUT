use openut_command::CommandId;
use openut_core::event::{Event, PoseStatus};
use openut_core::tracker::{Serial, TrackerKey};
use openut_dongle::decode::{Decoder, DongleEvent, TrackerMessage};
use openut_dongle::record::TrackerLabel;
use openut_runtime::{
    Config, DropReason, Input, LogKind, Output, Runtime, Send, SendKind, SendOutcome, Slot, Target,
    Validity,
};

use SendKind::{
    AssignNumber, Atw, CameraRate, DisableAutoSleep, Fw1, Fw2, ShareWifi, StartClient, StartHost,
    SyncClock, WifiCountry,
};

const HOST_START: [SendKind; 8] = [
    AssignNumber,
    Atw,
    CameraRate,
    SyncClock,
    WifiCountry,
    Fw2,
    StartHost,
    DisableAutoSleep,
];
const CLIENT_START: [SendKind; 8] = [
    AssignNumber,
    Atw,
    CameraRate,
    SyncClock,
    WifiCountry,
    Fw2,
    StartClient,
    DisableAutoSleep,
];
const RESTART_HOST: &[SendKind] = &[Fw2, StartHost, DisableAutoSleep];
const RESTART_CLIENT: &[SendKind] = &[Fw2, StartClient, DisableAutoSleep];
const WIFI: &[SendKind] = &[ShareWifi, Fw1];
const START_IDS: [CommandId; 8] = [
    CommandId::Tc05,
    CommandId::Tc08,
    CommandId::Tc07,
    CommandId::Tc06,
    CommandId::Tc11,
    CommandId::Tc09,
    CommandId::Tc02,
    CommandId::Tc10,
];
const ALLOWED_IDS: [CommandId; 9] = [
    CommandId::Tc02,
    CommandId::Tc05,
    CommandId::Tc06,
    CommandId::Tc07,
    CommandId::Tc08,
    CommandId::Tc09,
    CommandId::Tc10,
    CommandId::Tc11,
    CommandId::Tc12,
];

fn slot(number: u8) -> Slot {
    Slot::new(number).expect("valid synthetic slot")
}

fn target(number: u8) -> Target {
    Target {
        slot: slot(number),
        label: TrackerLabel(char::from(b'A' + number)),
    }
}

fn command_trace(outputs: &[Output]) -> Vec<(u64, u8, SendKind)> {
    sends(outputs)
        .map(|send| (send.at_ms, send.target.slot.number(), send.kind))
        .collect()
}

fn sends(outputs: &[Output]) -> impl Iterator<Item = &Send> {
    outputs.iter().filter_map(|output| match output {
        Output::Send(send) => Some(send),
        _ => None,
    })
}

fn events(outputs: &[Output]) -> impl Iterator<Item = &Event> {
    outputs.iter().filter_map(|output| match output {
        Output::Event(event) => Some(event),
        _ => None,
    })
}

fn expected(
    at_ms: u64,
    slot: u8,
    kinds: &[SendKind],
) -> impl Iterator<Item = (u64, u8, SendKind)> + '_ {
    kinds.iter().copied().map(move |kind| (at_ms, slot, kind))
}

struct Replay<W = ()> {
    runtime: Runtime<W>,
    outputs: Vec<Output>,
}

impl<W> Replay<W> {
    fn new() -> Self {
        let mut replay = Self {
            runtime: Runtime::new(Config::default()),
            outputs: Vec::new(),
        };
        let outputs = replay.runtime.start(0);
        replay.capture(outputs);
        replay
    }

    fn apply(&mut self, at_ms: u64, input: Input<W>) -> &[Output] {
        let outputs = self.runtime.apply(at_ms, input);
        self.capture(outputs)
    }

    fn advance_to(&mut self, at_ms: u64) -> &[Output] {
        let outputs = self.runtime.advance_to(at_ms);
        self.capture(outputs)
    }

    fn outcome(&mut self, at_ms: u64, send: &Send, outcome: SendOutcome) -> &[Output] {
        let outputs = self.runtime.outcome(at_ms, send, outcome);
        self.capture(outputs)
    }

    fn capture(&mut self, outputs: Vec<Output>) -> &[Output] {
        let from = self.outputs.len();
        self.outputs.extend(outputs);
        let before = self.runtime.snapshot();
        let current = self.runtime.current();
        assert_eq!(self.runtime.current(), current);
        assert_eq!(self.runtime.snapshot(), before);
        for send in sends(&self.outputs) {
            assert!(ALLOWED_IDS.contains(&send.id()));
            let holds = send.valid.holds(send.target, &current);
            assert_eq!(send.valid.check(send.target, &current).is_ok(), holds);
            assert_eq!(self.runtime.is_current(send), holds);
        }
        &self.outputs[from..]
    }

    fn last_send(&self, number: u8, kind: SendKind) -> Send {
        sends(&self.outputs)
            .filter(|send| send.target.slot == slot(number) && send.kind == kind)
            .last()
            .copied()
            .expect("expected a command for the slot")
    }
}

fn replay<W>(
    inputs: impl IntoIterator<Item = (u64, Input<W>)>,
    end_ms: u64,
    ticked: bool,
) -> Replay<W> {
    let mut replay = Replay::new();
    let mut tick = 100;
    for (at_ms, input) in inputs {
        if ticked {
            while tick <= at_ms {
                replay.advance_to(tick);
                tick += 100;
            }
        }
        replay.apply(at_ms, input);
    }
    if ticked {
        while tick <= end_ms {
            replay.advance_to(tick);
            tick += 100;
        }
    }
    replay.advance_to(end_ms);
    replay
}

// §2.4. Supply only the timing and facts required to reproduce the sequence.
fn host_and_client<W>(wifi: W) -> [(u64, Input<W>); 8] {
    [
        (0, Input::DongleAdded),
        (20_000, Input::Connected(target(2))),
        (
            20_939,
            Input::HostClaim {
                slot: slot(2),
                host: true,
            },
        ),
        (
            20_939,
            Input::MapReady {
                slot: slot(2),
                ready: true,
            },
        ),
        (20_940, Input::IdentityComplete(slot(2))),
        (23_200, Input::HostWifi(slot(2), wifi)),
        (24_000, Input::Connected(target(1))),
        (24_600, Input::IdentityComplete(slot(1))),
    ]
}

fn normal_tracking() -> impl Iterator<Item = (u64, Input)> {
    host_and_client(()).into_iter().chain([
        (25_000, Input::WifiRequest(slot(1))),
        (
            25_700,
            Input::WifiConnected {
                slot: slot(1),
                connected: true,
            },
        ),
        (
            130_000,
            Input::Pose {
                slot: slot(2),
                status: PoseStatus::Ok,
            },
        ),
        (
            180_000,
            Input::Pose {
                slot: slot(1),
                status: PoseStatus::Ok,
            },
        ),
    ])
}

#[test]
fn host_and_client_commands_follow_the_observed_order_and_clock() {
    let direct = replay(normal_tracking(), 180_000, false);
    let ticked = replay(normal_tracking(), 180_000, true);
    let expected: Vec<_> = expected(21_940, 2, &HOST_START)
        .chain(expected(24_600, 1, &CLIENT_START))
        .chain(expected(25_000, 1, WIFI))
        .collect();
    assert_eq!(command_trace(&direct.outputs), expected);
    assert_eq!(direct.outputs, ticked.outputs);
    assert_eq!(
        sends(&direct.outputs)
            .copied()
            .map(Send::id)
            .collect::<Vec<_>>(),
        START_IDS
            .into_iter()
            .chain(START_IDS)
            .chain([CommandId::Tc12, CommandId::Tc09])
            .collect::<Vec<_>>()
    );
    let actual_events: Vec<_> = events(&direct.outputs).collect();
    for event in [
        Event::ServerStarted,
        Event::DongleAdded,
        Event::TrackerAdded {
            tracker: TrackerKey(2),
            usb: false,
        },
        Event::HostAssigned {
            tracker: TrackerKey(2),
        },
        Event::HostWifiObtained {
            host: Some(TrackerKey(2)),
        },
        Event::TrackerAdded {
            tracker: TrackerKey(1),
            usb: false,
        },
        Event::ClientLink {
            tracker: TrackerKey(1),
            connected: true,
        },
        Event::Pose {
            tracker: TrackerKey(1),
            status: PoseStatus::Ok,
        },
    ] {
        assert!(actual_events.contains(&&event), "missing engine event");
    }
}

#[test]
fn a_transient_host_claim_preserves_wifi_for_the_first_request() {
    let mut replay = replay(host_and_client(()), 24_600, false);
    let wifi_generation = replay.runtime.current().wifi;
    replay.apply(
        24_650,
        Input::HostClaim {
            slot: slot(2),
            host: false,
        },
    );
    replay.apply(
        25_650,
        Input::HostClaim {
            slot: slot(2),
            host: true,
        },
    );
    assert_eq!(replay.runtime.current().wifi, wifi_generation);
    for time in [25_700, 26_300, 26_900] {
        let outputs = replay.apply(time, Input::WifiRequest(slot(1)));
        assert_eq!(
            command_trace(outputs),
            expected(time, 1, WIFI).collect::<Vec<_>>()
        );
        assert!(!events(outputs).any(|event| matches!(event, Event::HostWifiTimedOut { .. })));
    }
}

fn add_tracking_client(replay: &mut Replay, number: u8) {
    replay.apply(25_000, Input::Connected(target(number)));
    replay.apply(25_010, Input::IdentityComplete(slot(number)));
    replay.apply(25_020, Input::WifiRequest(slot(number)));
    replay.apply(
        25_030,
        Input::WifiConnected {
            slot: slot(number),
            connected: true,
        },
    );
    replay.apply(
        25_040,
        Input::Pose {
            slot: slot(number),
            status: PoseStatus::Ok,
        },
    );
}

#[test]
fn host_departure_promotes_a_tracking_client_before_a_lower_slot() {
    let mut replay = replay(host_and_client(()), 24_600, false);
    add_tracking_client(&mut replay, 4);
    let outputs = replay.apply(25_050, Input::Disconnected(slot(2)));
    assert_eq!(
        command_trace(outputs),
        expected(25_050, 4, RESTART_HOST).collect::<Vec<_>>()
    );
    assert!(events(outputs).any(|event| *event
        == Event::HostAssigned {
            tracker: TrackerKey(4)
        }));
    assert_eq!(replay.runtime.snapshot().host, Some(slot(4)));
}

#[test]
fn missing_host_wifi_restarts_once_then_reports_the_fault() {
    let setup = || -> [(u64, Input); 3] {
        [
            (1, Input::Connected(target(0))),
            (
                19,
                Input::HostClaim {
                    slot: slot(0),
                    host: true,
                },
            ),
            (20, Input::IdentityComplete(slot(0))),
        ]
    };
    let mut direct = replay(setup(), 1_021, false);
    assert_eq!(
        command_trace(direct.advance_to(4_021)),
        expected(4_020, 0, RESTART_HOST).collect::<Vec<_>>()
    );
    assert!(events(&direct.outputs).any(|event| *event
        == Event::HostWifiQueried {
            host: TrackerKey(0)
        }));
    let unavailable = direct.advance_to(7_021);
    assert!(command_trace(unavailable).is_empty());
    assert!(events(unavailable).any(|event| *event
        == Event::HostWifiTimedOut {
            host: TrackerKey(0),
        }));
    assert!(command_trace(direct.advance_to(60_000)).is_empty());
    assert_eq!(direct.outputs, replay(setup(), 60_000, true).outputs);
}

#[test]
fn silent_identification_keeps_waiting_without_resetting_or_unpairing() {
    let setup = || -> [(u64, Input); 1] { [(100, Input::Connected(target(2)))] };
    let mut direct = replay(setup(), 2_101, false);
    assert!(command_trace(&direct.outputs).is_empty());
    assert!(command_trace(direct.advance_to(3_100)).is_empty());
    assert!(command_trace(direct.advance_to(30_101)).is_empty());
    assert!(
        direct
            .outputs
            .iter()
            .any(|output| matches!(output, Output::Log(log) if log.at_ms == 20_100 && matches!(log.kind, LogKind::IdentifyStalled {
                field_count: 0,
                since_last_field_ms: None,
            })))
    );
    assert_eq!(direct.outputs, replay(setup(), 30_101, true).outputs);
}

#[test]
fn the_empty_runtime_waits_and_shutdown_preempts_due_commands() {
    let mut empty = Replay::<()>::new();
    assert!(empty.runtime.snapshot().waiting);
    assert!(command_trace(empty.advance_to(900_000)).is_empty());
    assert!(empty.runtime.snapshot().waiting);

    let mut pending = Replay::<()>::new();
    pending.apply(100, Input::Connected(target(0)));
    assert!(!pending.runtime.snapshot().waiting);
    let end = pending.apply(60_000, Input::Stopped);
    assert!(command_trace(end).is_empty());
    assert!(events(end).any(|event| *event == Event::ServerStopped));
    assert!(command_trace(pending.advance_to(90_000)).is_empty());
}

#[test]
fn the_host_window_includes_its_exact_endpoint_and_excludes_disconnected_candidates() {
    fn scenario(b_ready: u64, a_disconnects: bool) -> Vec<(u64, Input)> {
        let mut inputs = vec![
            (1, Input::Connected(target(0))),
            (2, Input::Connected(target(1))),
            (
                3,
                Input::HostClaim {
                    slot: slot(1),
                    host: true,
                },
            ),
            (20, Input::IdentityComplete(slot(0))),
            (b_ready, Input::IdentityComplete(slot(1))),
        ];
        if a_disconnects {
            inputs.push((500, Input::Disconnected(slot(0))));
            inputs.sort_by_key(|(at_ms, _)| *at_ms);
        }
        inputs
    }

    for b_ready in [80, 1_020, 1_021] {
        let mut direct = Replay::new();
        for (at, input) in scenario(b_ready, false) {
            if at >= 1_020 {
                direct.advance_to(1_020);
                assert!(command_trace(&direct.outputs).is_empty());
            }
            direct.apply(at, input);
        }
        if b_ready <= 1_020 {
            direct.advance_to(1_020);
            assert!(command_trace(&direct.outputs).is_empty());
        }
        direct.advance_to(1_021);
        let expected: Vec<_> = if b_ready <= 1_020 {
            expected(1_020, 1, &HOST_START)
                .chain(expected(1_020, 0, &CLIENT_START))
                .collect()
        } else {
            expected(1_020, 0, &HOST_START)
                .chain(expected(1_021, 1, &CLIENT_START))
                .collect()
        };
        assert_eq!(command_trace(&direct.outputs), expected);
        assert_eq!(
            direct.outputs,
            replay(scenario(b_ready, false), 1_021, true).outputs
        );
    }

    let disconnected = replay(scenario(80, true), 1_021, false);
    assert_eq!(
        command_trace(&disconnected.outputs),
        expected(1_020, 1, &HOST_START).collect::<Vec<_>>()
    );
    assert_eq!(
        disconnected.outputs,
        replay(scenario(80, true), 1_021, true).outputs
    );
}

#[test]
fn late_disconnect_keeps_due_intents_but_invalidates_every_send_to_that_slot() {
    let inputs = [
        (1, Input::<()>::Connected(target(0))),
        (20, Input::IdentityComplete(slot(0))),
        (1_200, Input::Disconnected(slot(0))),
    ];
    let direct = replay(inputs.clone(), 1_200, false);
    let ticked = replay(inputs, 1_200, true);

    assert_eq!(direct.outputs, ticked.outputs);
    assert_eq!(
        command_trace(&direct.outputs),
        expected(1_020, 0, &HOST_START).collect::<Vec<_>>()
    );
    let current = direct.runtime.current();
    for send in sends(&direct.outputs) {
        assert_eq!(
            send.valid.check(send.target, &current),
            Err(DropReason::Disconnected)
        );
    }
}

#[test]
fn generation_checks_keep_shared_commands_and_reject_changed_wifi_and_connections() {
    let mut replay = replay(host_and_client(()), 24_600, false);
    replay.apply(25_000, Input::WifiRequest(slot(1)));
    let common = replay.last_send(1, AssignNumber);
    let role = replay.last_send(1, StartClient);
    let old_wifi = replay.last_send(1, ShareWifi);
    let old_wifi_followup = replay.last_send(1, Fw1);
    replay.apply(25_010, Input::HostWifi(slot(2), ()));
    let current = replay.runtime.current();
    assert_eq!(common.valid.check(common.target, &current), Ok(()));
    assert_eq!(role.valid.check(role.target, &current), Ok(()));
    for send in [old_wifi, old_wifi_followup] {
        assert_eq!(
            send.valid.check(send.target, &current),
            Err(DropReason::WifiChanged)
        );
        assert!(
            command_trace(replay.outcome(
                25_010,
                &send,
                SendOutcome::Dropped(DropReason::WifiChanged),
            ))
            .is_empty()
        );
    }

    let fresh = replay.apply(25_020, Input::WifiRequest(slot(1)));
    assert_eq!(
        command_trace(fresh),
        expected(25_020, 1, WIFI).collect::<Vec<_>>()
    );
    let new_wifi = replay.last_send(1, ShareWifi);
    assert!(replay.runtime.is_current(&new_wifi));
    assert!(matches!(
        (old_wifi.valid, new_wifi.valid),
        (
            Validity::Connection { wifi: Some(old), .. },
            Validity::Connection { wifi: Some(new), .. }
        ) if old != new
    ));

    replay.apply(25_030, Input::Disconnected(slot(2)));
    let changed_host = replay.runtime.current();
    assert_eq!(common.valid.check(common.target, &changed_host), Ok(()));
    assert_eq!(
        role.valid.check(role.target, &changed_host),
        Err(DropReason::HostChanged)
    );
    assert_eq!(
        new_wifi.valid.check(new_wifi.target, &changed_host),
        Err(DropReason::HostChanged)
    );
    // Promotion already replaced this slot's startup commands. The old result is inert.
    assert!(
        command_trace(replay.outcome(25_030, &role, SendOutcome::Dropped(DropReason::HostChanged)))
            .is_empty()
    );

    replay.apply(25_040, Input::Disconnected(slot(1)));
    for send in [common, role, old_wifi, old_wifi_followup, new_wifi] {
        assert_eq!(
            send.valid.check(send.target, &replay.runtime.current()),
            Err(DropReason::Disconnected)
        );
    }
    replay.apply(25_050, Input::Connected(target(1)));
    assert_eq!(
        common.valid.check(common.target, &replay.runtime.current()),
        Err(DropReason::Disconnected)
    );
    assert!(
        command_trace(replay.outcome(
            25_050,
            &common,
            SendOutcome::Dropped(DropReason::Disconnected),
        ))
        .is_empty()
    );
}

#[test]
fn dropping_stale_startup_commands_recomputes_the_last_three_at_most_once() {
    let mut replay = replay(host_and_client(()), 24_600, false);
    let old_role = replay.last_send(1, StartClient);
    let old_sleep = replay.last_send(1, DisableAutoSleep);
    let old_common = replay.last_send(1, CameraRate);
    add_tracking_client(&mut replay, 4);
    replay.apply(25_050, Input::Disconnected(slot(2)));
    assert!(replay.runtime.is_current(&old_common));
    assert!(!replay.runtime.is_current(&old_role));
    assert!(
        command_trace(replay.outcome(25_050, &old_role, SendOutcome::Dropped(DropReason::Stopped)))
            .is_empty()
    );
    let retry = replay.outcome(
        25_050,
        &old_role,
        SendOutcome::Dropped(DropReason::HostChanged),
    );
    assert_eq!(
        command_trace(retry),
        expected(25_050, 1, RESTART_CLIENT).collect::<Vec<_>>()
    );
    assert!(replay.runtime.is_current(&replay.last_send(1, StartClient)));
    assert!(
        command_trace(replay.outcome(
            25_050,
            &old_role,
            SendOutcome::Dropped(DropReason::HostChanged),
        ))
        .is_empty()
    );
    assert!(
        command_trace(replay.outcome(
            25_050,
            &old_sleep,
            SendOutcome::Dropped(DropReason::HostChanged),
        ))
        .is_empty()
    );
}

#[test]
fn synthetic_private_input_stays_out_of_commands_and_runtime_diagnostics() {
    const WIFI_NAME: &str = "fixture-net";
    const WIFI_PASSWORD: &str = "fixture-secret";
    const SERIAL: &str = "fixture-private-serial";
    const RADIO_ID: [u8; 5] = [0x32, 0x71, 0x50, 0x99, 0xc1];
    // Decode a synthetic WH report. The coordination runtime holds private
    // Wi-Fi values behind an accessor, and uses the slot in its outputs.
    let notice = format!("WH{WIFI_NAME},{WIFI_PASSWORD},2400,02");
    let mut packet = vec![0x28, 0, 0, 0];
    packet.extend(RADIO_ID);
    packet.extend([
        1,
        1,
        u8::try_from(notice.len()).expect("short synthetic report"),
    ]);
    packet.extend(notice.bytes());
    assert!(matches!(
        Decoder::default().decode(&packet),
        DongleEvent::Text {
            message: TrackerMessage::WifiHostInfo,
            ..
        }
    ));
    let wifi = (WIFI_NAME, WIFI_PASSWORD);
    let mut replay = replay(host_and_client(wifi), 24_600, false);
    assert!(matches!(replay.runtime.host_wifi(), Some(value) if *value == wifi));
    replay.apply(
        24_700,
        Input::Serial {
            slot: slot(1),
            serial: Serial(SERIAL.to_owned()),
        },
    );
    replay.apply(
        24_710,
        Input::Firmware {
            slot: slot(1),
            firmware: "1.2.3".to_owned(),
        },
    );
    replay.apply(25_000, Input::WifiRequest(slot(1)));
    let sent = replay.last_send(1, ShareWifi);
    let failure = replay.outcome(25_001, &sent, SendOutcome::Failed);
    assert!(command_trace(failure).is_empty());
    assert!(
        failure
            .iter()
            .any(|output| matches!(output, Output::Log(row) if row.kind == LogKind::SendFailed))
    );

    let radio_debug = format!("{RADIO_ID:?}");
    let private = [
        WIFI_NAME,
        WIFI_PASSWORD,
        SERIAL,
        "32715099c1",
        radio_debug.as_str(),
    ];
    let assert_private = |text: &str| {
        assert!(
            private.iter().all(|value| !text.contains(value)),
            "private data reached output"
        );
    };
    assert_private(&format!("{sent:?}"));
    assert_private(&format!("{:?}", replay.runtime.current()));
    assert_private(&format!("{:?}", replay.outputs));
    let mut saw_serial_event = false;
    for output in &replay.outputs {
        match output {
            Output::Send(send) => assert_private(&format!("{send:?}")),
            Output::Log(log) => {
                assert_private(&format!("{log:?}"));
                assert_private(&log.to_string());
            }
            Output::Event(Event::SerialKnown { serial, .. }) => {
                assert!(serial.0 == SERIAL);
                saw_serial_event = true;
            }
            Output::Event(event) => assert_private(&format!("{event:?}")),
        }
    }
    assert!(saw_serial_event);
}
