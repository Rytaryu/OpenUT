//! RC-1 acceptance replays use synthetic slots and relative monotonic times only.

use openut_core::engine::{Engine, EngineConfig, Output as EngineOutput};
use openut_core::event::{Event, PoseStatus, Timed};
use openut_core::time::{LogTime, UtcOffset};
use openut_core::tracker::TrackerKey;
use openut_dongle::record::TrackerLabel;
use openut_runtime::{
    Config, DropReason, Input, LogKind, Output, Runtime, Send, SendKind, SendOutcome, SendReason,
    Slot, SlotPhase, Target,
};

const H: u8 = 2;
const C: u8 = 1;
const D: u8 = 4;
const WIFI: [SendKind; 2] = [SendKind::ShareWifi, SendKind::Fw1];
const RELINK: [SendKind; 3] = [
    SendKind::Fw2,
    SendKind::StartClient,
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
    output.iter().filter_map(|item| match item {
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

fn failures(output: &[Output], number: u8) -> usize {
    output
        .iter()
        .filter(|item| {
            matches!(item, Output::Event(Event::ClientWifiFailed { tracker })
                if *tracker == TrackerKey(u16::from(number)))
        })
        .count()
}

fn relinks(output: &[Output]) -> Vec<(u64, u8, SendKind)> {
    sends(output)
        .filter(|send| send.reason == SendReason::ClientRelinked)
        .map(|send| (send.at_ms, send.target.slot.number(), send.kind))
        .collect()
}

struct Replay {
    runtime: Runtime,
    output: Vec<Output>,
}

impl Replay {
    fn new(config: Config) -> Self {
        let mut runtime = Runtime::new(config);
        let output = runtime.start(0);
        Self { runtime, output }
    }

    fn apply(&mut self, at_ms: u64, input: Input) -> Vec<Output> {
        let output = self.runtime.apply(at_ms, input);
        self.output.extend(output.clone());
        output
    }

    fn advance(&mut self, at_ms: u64) -> Vec<Output> {
        let output = self.runtime.advance_to(at_ms);
        self.output.extend(output.clone());
        output
    }

    fn connected(&mut self, at_ms: u64, number: u8) {
        self.apply(at_ms, Input::Connected(target(number)));
        self.apply(at_ms, Input::IdentityComplete(slot(number)));
    }

    fn wc1(&mut self, at_ms: u64, number: u8) -> Vec<Output> {
        self.apply(
            at_ms,
            Input::WifiConnected {
                slot: slot(number),
                connected: true,
            },
        )
    }

    fn outcome(&mut self, at_ms: u64, send: &Send, result: SendOutcome) -> Vec<Output> {
        let output = self.runtime.outcome(at_ms, send, result);
        self.output.extend(output.clone());
        output
    }
}

// H is selected at 0; C is initialized at 1. Wi-Fi becomes available at 100.
fn waiting_client(max: u8, request: bool) -> Replay {
    let mut replay = Replay::new(Config {
        host_pick_ms: 0,
        client_relink_max: max,
        ..Config::default()
    });
    replay.connected(0, H);
    replay.advance(1);
    replay.connected(1, C);
    if request {
        assert!(trace(&replay.apply(50, Input::WifiRequest(slot(C)))).is_empty());
    }
    replay.apply(100, Input::HostWifi(slot(H), ()));
    assert_eq!(replay.runtime.snapshot().host, Some(slot(H)));
    replay
}

#[test]
fn night_one_ws_before_wh_does_not_restart_the_host() {
    fn scenario(ticked: bool) -> Replay {
        let mut replay = Replay::new(Config::default());
        let inputs = [
            (0, Input::Connected(target(H))),
            (
                900,
                Input::HostClaim {
                    slot: slot(H),
                    host: true,
                },
            ),
            (900, Input::IdentityComplete(slot(H))),
            (1_100, Input::Connected(target(C))),
            (1_800, Input::IdentityComplete(slot(C))),
            (2_300, Input::Connected(target(D))),
            (2_400, Input::WifiRequest(slot(C))),
            (2_580, Input::HostWifi(slot(H), ())),
            (3_200, Input::IdentityComplete(slot(D))),
            (
                3_300,
                Input::WifiConnected {
                    slot: slot(C),
                    connected: true,
                },
            ),
            (3_600, Input::WifiRequest(slot(D))),
            (
                4_300,
                Input::WifiConnected {
                    slot: slot(D),
                    connected: true,
                },
            ),
        ];
        let mut tick = 100;
        for (at_ms, input) in inputs {
            if ticked {
                while tick <= at_ms {
                    replay.advance(tick);
                    tick += 100;
                }
            }
            replay.apply(at_ms, input);
        }
        replay.advance(30_000);
        replay
    }
    let direct = scenario(false);
    assert_eq!(direct.output, scenario(true).output);
    let host_starts: Vec<_> = sends(&direct.output)
        .filter(|send| send.kind == SendKind::StartHost)
        .map(|send| (send.at_ms, send.target.slot))
        .collect();
    assert_eq!(host_starts, [(1_900, slot(H))]);
    let wifi: Vec<_> = sends(&direct.output)
        .filter(|send| WIFI.contains(&send.kind))
        .map(|send| (send.at_ms, send.target.slot.number(), send.kind))
        .collect();
    assert_eq!(
        wifi,
        expected(2_580, C, &WIFI)
            .into_iter()
            .chain(expected(3_600, D, &WIFI))
            .collect::<Vec<_>>()
    );
    assert!(!direct.output.iter().any(|item| matches!(
        item,
        Output::Event(Event::HostWifiQueried { .. } | Event::WifiRequestUnanswered { .. })
            | Output::Log(openut_runtime::RuntimeLog {
                kind: LogKind::HostRestarted,
                ..
            })
    )));
    assert!(relinks(&direct.output).is_empty());
}

#[test]
fn unanswered_requests_wait_for_the_original_host_deadline() {
    let mut replay = Replay::new(Config {
        host_pick_ms: 0,
        ..Config::default()
    });
    replay.connected(0, H);
    replay.apply(
        0,
        Input::HostClaim {
            slot: slot(H),
            host: true,
        },
    );
    replay.advance(1);
    replay.connected(1, C);
    for at in [100, 700, 2_999, 3_000] {
        let output = replay.apply(at, Input::WifiRequest(slot(C)));
        assert!(trace(&output).is_empty());
        assert!(!output.iter().any(|item| matches!(
            item,
            Output::Event(Event::HostWifiQueried { .. } | Event::WifiRequestUnanswered { .. })
        )));
    }
    let restart = replay.advance(3_001);
    assert_eq!(
        trace(&restart),
        expected(
            3_000,
            H,
            &[
                SendKind::Fw2,
                SendKind::StartHost,
                SendKind::DisableAutoSleep,
            ]
        )
    );
    assert_eq!(replay.runtime.next_deadline_ms(), Some(6_000));
    assert!(replay.advance(6_000).is_empty());
    let timeout = replay.advance(6_001);
    assert_eq!(
        timeout
            .iter()
            .filter(|item| matches!(item, Output::Event(Event::HostWifiTimedOut { .. })))
            .count(),
        1
    );
    assert!(replay.advance(60_000).is_empty());
    assert!(relinks(&replay.output).is_empty());
    assert_eq!(failures(&replay.output, C), 0);
}

#[test]
fn each_wh_answers_only_requests_not_yet_answered() {
    let mut replay = waiting_client(2, true);
    assert_eq!(
        sends(&replay.output)
            .filter(|send| send.kind == SendKind::ShareWifi)
            .count(),
        1
    );
    assert!(trace(&replay.apply(200, Input::HostWifi(slot(H), ()))).is_empty());
    assert_eq!(
        trace(&replay.apply(300, Input::WifiRequest(slot(C)))),
        expected(300, C, &WIFI)
    );
    assert!(trace(&replay.apply(400, Input::HostWifi(slot(H), ()))).is_empty());
    assert_eq!(replay.runtime.next_deadline_ms(), Some(5_100));
}

#[test]
fn silence_after_tc12_relinks_twice_and_exhausts_at_the_fixed_deadline() {
    let mut replay = waiting_client(2, true);
    assert_eq!(replay.runtime.next_deadline_ms(), Some(5_100));
    assert!(replay.advance(5_100).is_empty());
    assert_eq!(relinks(&replay.advance(5_101)), expected(5_100, C, &RELINK));
    assert_eq!(replay.runtime.next_deadline_ms(), Some(10_100));
    assert_eq!(
        relinks(&replay.advance(10_101)),
        expected(10_100, C, &RELINK)
    );
    assert_eq!(replay.runtime.next_deadline_ms(), Some(15_100));
    assert_eq!(failures(&replay.advance(15_101), C), 1);
    assert_eq!(replay.runtime.next_deadline_ms(), None);
    assert!(trace(&replay.advance(90_000)).is_empty());
    assert_eq!(failures(&replay.output, C), 1);
    // Exhaustion stops relinking, but a later request must still receive Wi-Fi.
    assert_eq!(
        trace(&replay.apply(90_001, Input::WifiRequest(slot(C)))),
        expected(90_001, C, &WIFI)
    );
    assert_eq!(replay.runtime.next_deadline_ms(), None);
}

#[test]
fn repeated_ws_and_send_outcomes_never_extend_an_attempt() {
    for result in [
        SendOutcome::Sent,
        SendOutcome::Failed,
        SendOutcome::Dropped(DropReason::Stopped),
    ] {
        let mut replay = waiting_client(2, true);
        let share = sends(&replay.output)
            .find(|send| send.kind == SendKind::ShareWifi)
            .copied()
            .unwrap();
        replay.outcome(101, &share, result);
        for at_ms in [4_100, 8_100, 12_100] {
            let output = replay.apply(at_ms, Input::WifiRequest(slot(C)));
            assert_eq!(
                sends(&output)
                    .filter(|send| send.kind == SendKind::ShareWifi)
                    .count(),
                1
            );
        }
        assert_eq!(
            relinks(&replay.output),
            expected(5_100, C, &RELINK)
                .into_iter()
                .chain(expected(10_100, C, &RELINK))
                .collect::<Vec<_>>()
        );
        assert_eq!(failures(&replay.advance(15_101), C), 1);
        assert_eq!(failures(&replay.output, C), 1);
    }
}

#[test]
fn initialization_with_known_wifi_starts_an_attempt_without_ws_or_wc1() {
    let mut replay = waiting_client(2, false);
    replay.wc1(101, C);
    replay.connected(200, D);
    assert_eq!(replay.runtime.next_deadline_ms(), Some(5_200));
    assert_eq!(
        relinks(&replay.advance(15_201)),
        expected(5_200, D, &RELINK)
            .into_iter()
            .chain(expected(10_200, D, &RELINK))
            .collect::<Vec<_>>()
    );
    assert_eq!(failures(&replay.output, D), 1);
    assert_eq!(failures(&replay.output, C), 0);
}

#[test]
fn wc1_at_the_exact_deadline_cancels_retries_and_wc0_does_not_shorten_it() {
    let mut replay = waiting_client(2, true);
    let wc0 = replay.apply(
        1_000,
        Input::WifiConnected {
            slot: slot(C),
            connected: false,
        },
    );
    assert!(trace(&wc0).is_empty());
    assert_eq!(
        wc0.iter()
            .filter(|item| matches!(item, Output::Log(_)))
            .count(),
        1
    );
    assert_eq!(replay.runtime.next_deadline_ms(), Some(5_100));
    assert!(relinks(&replay.wc1(5_100, C)).is_empty());
    assert_eq!(replay.runtime.next_deadline_ms(), None);
    assert!(trace(&replay.advance(60_000)).is_empty());
    assert_eq!(failures(&replay.output, C), 0);
    assert_eq!(
        replay.runtime.snapshot().slots[slot(C).index()],
        SlotPhase::WaitingForMap
    );
}

#[test]
fn zero_relink_budget_reports_failure_at_the_first_deadline() {
    let mut replay = waiting_client(0, true);
    assert_eq!(failures(&replay.advance(5_101), C), 1);
    assert!(relinks(&replay.output).is_empty());
    assert_eq!(replay.runtime.next_deadline_ms(), None);
    replay.advance(90_000);
    assert_eq!(failures(&replay.output, C), 1);
}

#[test]
fn wc1_then_ws_only_replies_without_starting_a_new_wait() {
    let mut replay = waiting_client(0, true);
    replay.wc1(200, C);
    replay.apply(
        201,
        Input::Pose {
            slot: slot(C),
            status: PoseStatus::Ok,
        },
    );
    assert_eq!(
        replay.runtime.snapshot().slots[slot(C).index()],
        SlotPhase::Tracking
    );
    assert_eq!(replay.runtime.next_deadline_ms(), None);
    assert_eq!(
        trace(&replay.apply(1_000, Input::WifiRequest(slot(C)))),
        expected(1_000, C, &WIFI)
    );
    assert_eq!(replay.runtime.next_deadline_ms(), None);
    assert_eq!(failures(&replay.advance(60_000), C), 0);
    assert!(relinks(&replay.output).is_empty());
}

#[test]
fn disconnect_departure_stop_and_dongle_removal_cancel_a_pending_attempt() {
    for input in [
        Input::Disconnected(slot(C)),
        Input::PowerOff(slot(C)),
        Input::Reset(slot(C)),
        Input::Stopped,
        Input::DongleRemoved,
    ] {
        let mut replay = waiting_client(2, true);
        replay.apply(5_100, input);
        let output = replay.advance(30_000);
        assert!(relinks(&output).is_empty());
        assert_eq!(failures(&output, C), 0);
    }
}

#[test]
fn dropped_relink_commands_are_not_reissued() {
    let mut replay = waiting_client(2, true);
    let first = replay.advance(5_101);
    for send in sends(&first) {
        assert!(
            trace(&replay.outcome(5_102, send, SendOutcome::Dropped(DropReason::Stopped)))
                .is_empty()
        );
    }
    assert_eq!(replay.runtime.next_deadline_ms(), Some(10_100));
    let second = replay.advance(10_101);
    assert_eq!(relinks(&second), expected(10_100, C, &RELINK));
    assert_eq!(failures(&replay.advance(15_101), C), 1);
}

#[test]
fn host_changed_drops_do_not_revalidate_a_relink_as_fresh_startup_commands() {
    // C has never requested Wi-Fi and remains StartingClient while it retries.
    let mut replay = waiting_client(2, false);
    add_tracking_replacement(&mut replay);
    let retry = replay.advance(5_101);
    assert_eq!(relinks(&retry), expected(5_100, C, &RELINK));
    replay.apply(5_200, Input::Disconnected(slot(H)));
    for send in sends(&retry) {
        assert!(
            trace(&replay.outcome(5_201, send, SendOutcome::Dropped(DropReason::HostChanged)))
                .is_empty()
        );
    }
    assert!(trace(&replay.apply(5_300, Input::HostWifi(slot(D), ()))).is_empty());
    assert_eq!(replay.runtime.next_deadline_ms(), Some(10_300));
}

#[test]
fn departure_discards_an_unanswered_request_before_host_wifi_arrives() {
    for input in [Input::PowerOff(slot(C)), Input::Reset(slot(C))] {
        let mut replay = Replay::new(Config {
            host_pick_ms: 0,
            ..Config::default()
        });
        replay.connected(0, H);
        replay.advance(1);
        replay.connected(1, C);
        replay.apply(50, Input::WifiRequest(slot(C)));
        replay.apply(60, input);
        assert!(trace(&replay.apply(100, Input::HostWifi(slot(H), ()))).is_empty());
        assert_eq!(replay.runtime.next_deadline_ms(), Some(10_060));
        assert!(relinks(&replay.advance(30_000)).is_empty());
        assert_eq!(failures(&replay.output, C), 0);
    }
}

#[test]
fn host_departure_cancels_old_client_attempts_while_the_replacement_waits_for_wifi() {
    for input in [Input::PowerOff(slot(H)), Input::Reset(slot(H))] {
        let mut replay = waiting_client(2, true);
        replay.connected(200, D);
        replay.apply(1_000, input);
        assert_eq!(replay.runtime.snapshot().host, Some(slot(C)));
        assert_eq!(replay.runtime.next_deadline_ms(), Some(9_000));
        let output = replay.advance(30_000);
        assert!(relinks(&output).is_empty());
        assert_eq!(failures(&output, C), 0);
        assert_eq!(failures(&output, D), 0);
    }
}

#[test]
fn setup_control_discards_the_old_deadline_then_restarts_when_released() {
    for controlled in [C, H] {
        let mut replay = waiting_client(2, true);
        let connection = replay.runtime.setup_connection(slot(controlled)).unwrap();
        replay.runtime.prepare_setup_host(1_000, connection);
        let output = replay.advance(20_000);
        assert!(relinks(&output).is_empty());
        assert_eq!(failures(&output, C), 0);
        let released = replay.runtime.release_setup_host(20_000);
        replay.output.extend(released);
        assert_eq!(replay.runtime.next_deadline_ms(), Some(25_000));
        assert_eq!(
            relinks(&replay.advance(25_001)),
            expected(25_000, C, &RELINK)
        );
    }
}

#[test]
fn committed_setup_control_suppresses_deadlines_for_its_entire_lifetime() {
    for controlled in [C, H] {
        let mut replay = waiting_client(2, true);
        replay.advance(5_101);
        let connection = replay.runtime.setup_connection(slot(controlled)).unwrap();
        assert!(
            replay
                .runtime
                .set_setup_control(6_000, Some(connection))
                .is_empty()
        );
        assert_eq!(replay.runtime.next_deadline_ms(), None);
        assert!(relinks(&replay.advance(20_000)).is_empty());
        assert_eq!(failures(&replay.output, C), 0);
        assert!(replay.runtime.set_setup_control(20_000, None).is_empty());
        assert_eq!(replay.runtime.next_deadline_ms(), Some(25_000));
        assert_eq!(
            relinks(&replay.advance(25_001)),
            expected(25_000, C, &RELINK)
        );
        // A paused attempt gets a fresh deadline, while the same host's budget
        // still includes the relink from before setup took control.
        assert_eq!(failures(&replay.advance(30_001), C), 1);
    }
}

#[test]
fn independently_waiting_clients_have_their_own_failure_and_request_clocks() {
    let mut replay = waiting_client(0, true);
    replay.connected(200, D);
    assert_eq!(failures(&replay.advance(5_101), C), 1);
    assert_eq!(failures(&replay.output, D), 0);
    assert_eq!(replay.runtime.next_deadline_ms(), Some(5_200));
    assert_eq!(failures(&replay.advance(5_201), D), 1);
    assert_eq!(failures(&replay.output, C), 1);
    assert_eq!(failures(&replay.output, D), 1);
}

#[test]
fn input_free_expiration_trace_is_independent_of_polling_cadence() {
    let mut direct = waiting_client(2, true);
    direct.advance(30_000);
    let mut ticked = waiting_client(2, true);
    for at_ms in (200..=30_000).step_by(100) {
        ticked.advance(at_ms);
    }
    assert_eq!(direct.output, ticked.output);
    assert_eq!(direct.runtime.next_deadline_ms(), None);
    assert_eq!(failures(&direct.output, C), 1);
}

#[test]
fn attached_connections_stay_inert_until_their_own_ws() {
    let mut replay = waiting_client(2, true);
    replay.wc1(101, C);
    replay.apply(200, Input::Attached(target(D)));
    assert!(trace(&replay.advance(30_000)).is_empty());
    assert_eq!(replay.runtime.next_deadline_ms(), None);
    assert_eq!(
        trace(&replay.apply(30_100, Input::WifiRequest(slot(D)))),
        expected(30_100, D, &WIFI)
    );
    assert_eq!(replay.runtime.next_deadline_ms(), Some(35_100));
    assert_eq!(
        relinks(&replay.advance(35_101)),
        expected(35_100, D, &RELINK)
    );
}

fn add_tracking_replacement(replay: &mut Replay) {
    replay.connected(200, D);
    replay.wc1(201, D);
    replay.apply(
        202,
        Input::Pose {
            slot: slot(D),
            status: PoseStatus::Ok,
        },
    );
}

#[test]
fn host_change_discards_old_attempt_and_waits_for_new_wh_without_resending_tc12() {
    let mut replay = waiting_client(2, true);
    add_tracking_replacement(&mut replay);
    let changed = replay.apply(1_100, Input::Disconnected(slot(H)));
    assert!(
        sends(&changed).any(|send| send.kind == SendKind::StartHost && send.target.slot == slot(D))
    );
    assert!(relinks(&changed).is_empty());
    let wifi = replay.apply(2_100, Input::HostWifi(slot(D), ()));
    assert!(trace(&wifi).is_empty());
    assert_eq!(replay.runtime.next_deadline_ms(), Some(7_100));
    assert_eq!(relinks(&replay.advance(7_101)), expected(7_100, C, &RELINK));
    assert_eq!(
        relinks(&replay.advance(12_101)),
        expected(12_100, C, &RELINK)
    );
    assert_eq!(failures(&replay.advance(17_101), C), 1);
}

#[test]
fn missing_replacement_wh_keeps_clients_silent_until_host_timeout() {
    let mut replay = waiting_client(2, true);
    add_tracking_replacement(&mut replay);
    replay.apply(1_000, Input::Disconnected(slot(H)));
    let output = replay.advance(12_001);
    assert_eq!(
        sends(&output)
            .filter(|send| send.kind == SendKind::StartHost)
            .map(|send| send.at_ms)
            .collect::<Vec<_>>(),
        [9_000]
    );
    assert_eq!(
        output
            .iter()
            .filter(|item| matches!(item, Output::Event(Event::HostWifiTimedOut { .. })))
            .count(),
        1
    );
    assert!(relinks(&output).is_empty());
    assert_eq!(failures(&output, C), 0);
    assert_eq!(replay.runtime.next_deadline_ms(), None);
}

#[test]
fn an_already_linked_client_does_not_restart_on_host_change_without_ws() {
    let mut replay = waiting_client(2, true);
    replay.wc1(101, C);
    add_tracking_replacement(&mut replay);
    replay.apply(1_100, Input::Disconnected(slot(H)));
    let handover = replay.apply(2_100, Input::HostWifi(slot(D), ()));
    assert_eq!(replay.runtime.next_deadline_ms(), Some(7_100));
    assert!(sends(&handover).any(|send| send.kind == SendKind::WifiHandover));
    let late = replay.advance(30_000);
    assert!(relinks(&late).is_empty());
    assert_eq!(late.iter().filter(|item| matches!(item, Output::Log(row) if row.kind == LogKind::ClientWifiHandoverTimedOut)).count(), 1);
    assert_eq!(failures(&replay.output, C), 0);
}

#[test]
fn failure_is_not_duplicated_on_host_change_but_clears_for_a_new_connection() {
    let mut replay = waiting_client(0, true);
    add_tracking_replacement(&mut replay);
    assert_eq!(failures(&replay.advance(5_101), C), 1);
    replay.apply(5_200, Input::Disconnected(slot(H)));
    replay.apply(5_300, Input::HostWifi(slot(D), ()));
    assert_eq!(failures(&replay.advance(10_301), C), 0);
    assert_eq!(failures(&replay.output, C), 1);
    replay.apply(10_400, Input::Disconnected(slot(C)));
    replay.connected(10_500, C);
    assert_eq!(failures(&replay.advance(15_501), C), 1);
    assert_eq!(failures(&replay.output, C), 2);
}

#[test]
fn client_failure_has_no_m1_rule_effect() {
    let mut with_failure = Engine::new(EngineConfig::default());
    let mut without_failure = Engine::new(EngineConfig::default());
    for engine in [&mut with_failure, &mut without_failure] {
        for (at, event) in [
            (0, Event::ServerStarted),
            (
                1,
                Event::TrackerAdded {
                    tracker: TrackerKey(u16::from(C)),
                    usb: false,
                },
            ),
        ] {
            engine.apply(Timed {
                at: LogTime(at),
                offset: UtcOffset(0),
                event,
            });
        }
        engine.drain();
    }
    with_failure.apply(Timed {
        at: LogTime(15_000),
        offset: UtcOffset(0),
        event: Event::ClientWifiFailed {
            tracker: TrackerKey(u16::from(C)),
        },
    });
    for engine in [&mut with_failure, &mut without_failure] {
        engine.advance_to(LogTime(300_000));
    }
    let detections = |output: Vec<EngineOutput>| {
        output
            .into_iter()
            .filter(|item| matches!(item, EngineOutput::Detection(_)))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        detections(with_failure.drain()),
        detections(without_failure.drain())
    );
}
