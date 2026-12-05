use openut_core::engine::{Engine, EngineConfig, Output as EngineOutput};
use openut_core::event::{Event, Timed};
use openut_core::rules::{Detection, RuleId, Step};
use openut_core::time::{LogTime, UtcOffset};
use openut_core::tracker::TrackerKey;
use openut_dongle::record::TrackerLabel;
use openut_runtime::{Config, Input, Output, Runtime, SendKind, Slot, Target};

const HOST: TrackerKey = TrackerKey(2);

fn apply(engine: &mut Engine, at: i64, event: Event) {
    engine.apply(Timed {
        at: LogTime(at),
        offset: UtcOffset(0),
        event,
    });
}

fn ingest(engine: &mut Engine, at_ms: u64, outputs: Vec<Output>) {
    let at = i64::try_from(at_ms).unwrap();
    for output in outputs {
        if let Output::Event(event) = output {
            apply(engine, at, event);
        }
    }
    engine.advance_to(LogTime(at));
}

fn drain_r1(engine: &mut Engine) -> Vec<Detection> {
    engine
        .drain()
        .into_iter()
        .filter_map(|output| match output {
            EngineOutput::Detection(detection) if detection.rule == RuleId::R1 => Some(detection),
            _ => None,
        })
        .collect()
}

#[test]
fn exhausted_host_wifi_retry_raises_r1_once_in_the_default_engine() {
    let slot = Slot::new(2).unwrap();
    let mut runtime = Runtime::<()>::new(Config::default());
    let mut engine = Engine::new(EngineConfig::default());
    ingest(&mut engine, 0, runtime.start(0));
    ingest(
        &mut engine,
        1,
        runtime.apply(
            1,
            Input::Connected(Target {
                slot,
                label: TrackerLabel('A'),
            }),
        ),
    );
    ingest(
        &mut engine,
        19,
        runtime.apply(19, Input::HostClaim { slot, host: true }),
    );
    ingest(
        &mut engine,
        20,
        runtime.apply(20, Input::IdentityComplete(slot)),
    );
    // Poll past each deadline. Inputs arriving exactly on a deadline still count.
    for at in [1_021, 4_021, 7_020] {
        ingest(&mut engine, at, runtime.advance_to(at));
        assert!(drain_r1(&mut engine).is_empty());
    }

    ingest(&mut engine, 7_021, runtime.advance_to(7_021));
    let raised = drain_r1(&mut engine);
    assert_eq!(raised.len(), 1);
    assert_eq!(raised[0].step, Step::Raised);
    assert_eq!(raised[0].at, LogTime(7_021));
    assert_eq!(raised[0].tracker, Some(HOST));
    assert_eq!(raised[0].host_wifi_queried, Some(true));
    assert!(raised[0].conn.is_some());

    ingest(&mut engine, 60_000, runtime.advance_to(60_000));
    assert!(drain_r1(&mut engine).is_empty());
}

#[test]
fn unanswered_hub_requests_still_require_a_sustained_series() {
    let mut engine = Engine::new(EngineConfig::default());
    apply(
        &mut engine,
        1,
        Event::TrackerAdded {
            tracker: HOST,
            usb: false,
        },
    );
    apply(&mut engine, 10, Event::HostAssigned { tracker: HOST });
    for at in [20, 5_020, 10_020, 15_019] {
        apply(
            &mut engine,
            at,
            Event::WifiRequestUnanswered { tracker: None },
        );
        assert!(drain_r1(&mut engine).is_empty());
    }

    apply(
        &mut engine,
        15_020,
        Event::WifiRequestUnanswered { tracker: None },
    );
    let raised = drain_r1(&mut engine);
    assert_eq!(raised.len(), 1);
    assert_eq!(raised[0].step, Step::Raised);
    assert_eq!(raised[0].at, LogTime(15_020));
    assert_eq!(raised[0].tracker, Some(HOST));
}

fn target(index: u8) -> Target {
    Target {
        slot: Slot::new(index).unwrap(),
        label: TrackerLabel(char::from(b'A' + index)),
    }
}

fn commands(outputs: &[Output]) -> Vec<(u8, SendKind)> {
    outputs
        .iter()
        .filter_map(|output| match output {
            Output::Send(send) => Some((send.target.slot.number(), send.kind)),
            _ => None,
        })
        .collect()
}

fn unanswered(outputs: &[Output]) -> usize {
    outputs
        .iter()
        .filter(|output| matches!(output, Output::Event(Event::WifiRequestUnanswered { .. })))
        .count()
}

fn initialized(config: Config) -> (Runtime<()>, Engine) {
    let mut runtime = Runtime::new(Config {
        host_pick_ms: 0,
        ..config
    });
    let mut engine = Engine::new(EngineConfig::default());
    ingest(&mut engine, 0, runtime.start(0));
    ingest(
        &mut engine,
        1,
        runtime.apply(1, Input::Connected(target(2))),
    );
    ingest(
        &mut engine,
        19,
        runtime.apply(
            19,
            Input::HostClaim {
                slot: target(2).slot,
                host: true,
            },
        ),
    );
    ingest(
        &mut engine,
        20,
        runtime.apply(20, Input::IdentityComplete(target(2).slot)),
    );
    let host = runtime.advance_to(21);
    let initial = [
        SendKind::AssignNumber,
        SendKind::Atw,
        SendKind::CameraRate,
        SendKind::SyncClock,
        SendKind::WifiCountry,
        SendKind::Fw2,
        SendKind::StartHost,
        SendKind::DisableAutoSleep,
    ];
    assert_eq!(commands(&host), initial.map(|kind| (2, kind)));
    ingest(&mut engine, 21, host);
    ingest(
        &mut engine,
        22,
        runtime.apply(22, Input::Connected(target(1))),
    );
    let client = runtime.apply(23, Input::IdentityComplete(target(1).slot));
    let mut client_commands = initial;
    client_commands[6] = SendKind::StartClient;
    assert_eq!(commands(&client), client_commands.map(|kind| (1, kind)));
    ingest(&mut engine, 23, client);
    assert!(drain_r1(&mut engine).is_empty());
    (runtime, engine)
}

fn request_pending(runtime: &mut Runtime<()>, engine: &mut Engine) {
    let request = runtime.apply(500, Input::WifiRequest(target(1).slot));
    assert!(commands(&request).is_empty());
    assert_eq!(unanswered(&request), 0);
    ingest(engine, 500, request);
    assert!(drain_r1(engine).is_empty());
}

#[test]
fn failed_host_requests_keep_r1_until_the_series_stops_and_escalate_only_once() {
    let (mut runtime, mut engine) = initialized(Config::default());
    request_pending(&mut runtime, &mut engine);
    ingest(&mut engine, 3_021, runtime.advance_to(3_021));
    let timeout = runtime.advance_to(6_021);
    assert!(commands(&timeout).is_empty());
    assert!(
        timeout
            .iter()
            .any(|output| matches!(output, Output::Event(Event::HostWifiTimedOut { .. })))
    );
    ingest(&mut engine, 6_021, timeout);
    let raised = drain_r1(&mut engine);
    assert_eq!(raised.len(), 1);
    assert_eq!(raised[0].step, Step::Raised);
    let episode = raised[0].episode;
    let mut detections = Vec::new();
    for at in (6_500..=200_000).step_by(500) {
        let outputs = runtime.apply(at, Input::WifiRequest(target(1).slot));
        assert!(commands(&outputs).is_empty());
        assert_eq!(unanswered(&outputs), 1);
        ingest(&mut engine, at, outputs);
        detections.extend(drain_r1(&mut engine));
    }
    assert_eq!(detections.len(), 1);
    assert_eq!(detections[0].step, Step::Escalated);
    assert_eq!(detections[0].at, LogTime(186_021));
    assert_eq!(detections[0].episode, episode);
    ingest(&mut engine, 259_999, runtime.advance_to(259_999));
    assert!(drain_r1(&mut engine).is_empty());
    ingest(&mut engine, 260_001, runtime.advance_to(260_001));
    let ended = drain_r1(&mut engine);
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].step, Step::Ended);
    assert_eq!(ended[0].at, LogTime(260_000));
    assert_eq!(ended[0].episode, episode);
}

#[test]
fn replacing_the_failed_host_then_receiving_wifi_resolves_the_same_r1() {
    let (mut runtime, mut engine) = initialized(Config::default());
    request_pending(&mut runtime, &mut engine);
    ingest(&mut engine, 3_021, runtime.advance_to(3_021));
    ingest(&mut engine, 6_021, runtime.advance_to(6_021));
    let episode = drain_r1(&mut engine)[0].episode;
    let request = runtime.apply(6_100, Input::WifiRequest(target(1).slot));
    assert_eq!(unanswered(&request), 1);
    assert!(commands(&request).is_empty());
    ingest(&mut engine, 6_100, request);
    let replacement = runtime.apply(6_200, Input::Disconnected(target(2).slot));
    assert_eq!(
        commands(&replacement),
        [
            (1, SendKind::Fw2),
            (1, SendKind::StartHost),
            (1, SendKind::DisableAutoSleep)
        ]
    );
    ingest(&mut engine, 6_200, replacement);
    assert!(drain_r1(&mut engine).is_empty());
    let wifi = runtime.apply(6_300, Input::HostWifi(target(1).slot, ()));
    assert!(commands(&wifi).is_empty());
    ingest(&mut engine, 6_300, wifi);
    let resolved = drain_r1(&mut engine);
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].step, Step::Resolved);
    assert_eq!(resolved[0].episode, episode);
}

#[test]
fn wifi_during_normal_startup_has_no_unanswered_event_or_r1() {
    let (mut runtime, mut engine) = initialized(Config::default());
    request_pending(&mut runtime, &mut engine);
    let wifi = runtime.apply(1_000, Input::HostWifi(target(2).slot, ()));
    assert_eq!(
        commands(&wifi),
        [(1, SendKind::ShareWifi), (1, SendKind::Fw1)]
    );
    assert_eq!(unanswered(&wifi), 0);
    ingest(&mut engine, 1_000, wifi);
    ingest(&mut engine, 200_000, runtime.advance_to(200_000));
    assert!(drain_r1(&mut engine).is_empty());
}

#[test]
fn long_host_waits_never_raise_r1_before_the_runtime_timeout() {
    for wait_ms in [3_000, 30_000] {
        let (mut runtime, mut engine) = initialized(Config {
            host_wifi_wait_ms: wait_ms,
            restart_wait_ms: wait_ms,
            ..Config::default()
        });
        request_pending(&mut runtime, &mut engine);
        let timeout_at = 20 + 2 * wait_ms + 1;
        for at in (1_000..timeout_at).step_by(500) {
            let request = runtime.apply(at, Input::WifiRequest(target(1).slot));
            assert!(commands(&request).iter().all(|(slot, _)| *slot == 2));
            assert_eq!(unanswered(&request), 0);
            ingest(&mut engine, at, request);
            assert!(drain_r1(&mut engine).is_empty());
        }
        let outputs = runtime.advance_to(timeout_at);
        assert!(commands(&outputs).is_empty());
        assert!(
            outputs
                .iter()
                .any(|output| matches!(output, Output::Event(Event::HostWifiTimedOut { .. })))
        );
        ingest(&mut engine, timeout_at, outputs);
        let raised = drain_r1(&mut engine);
        assert_eq!(raised.len(), 1);
        assert_eq!(raised[0].step, Step::Raised);
        assert_eq!(raised[0].at, LogTime(timeout_at as i64));
    }
}

#[test]
fn setup_host_waits_do_not_count_client_requests_as_unanswered() {
    let (mut runtime, mut engine) = initialized(Config::default());
    let connection = runtime.setup_connection(target(1).slot).unwrap();
    runtime.prepare_setup_host(30, connection);
    ingest(&mut engine, 31, runtime.select_setup_host(31, connection));
    assert_eq!(runtime.snapshot().host, Some(target(1).slot));
    for at in (500..=40_000).step_by(500) {
        let outputs = runtime.apply(at, Input::WifiRequest(target(2).slot));
        assert!(commands(&outputs).is_empty());
        assert_eq!(unanswered(&outputs), 0);
        ingest(&mut engine, at, outputs);
        assert!(drain_r1(&mut engine).is_empty());
    }
}
