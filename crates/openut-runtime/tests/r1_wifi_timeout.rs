use openut_core::engine::{Engine, EngineConfig, Output as EngineOutput};
use openut_core::event::{Event, Timed};
use openut_core::rules::{Detection, RuleId, Step};
use openut_core::time::{LogTime, UtcOffset};
use openut_core::tracker::TrackerKey;
use openut_dongle::record::TrackerLabel;
use openut_runtime::{Config, Input, Output, Runtime, Slot, Target};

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
