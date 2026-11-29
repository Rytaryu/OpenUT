use openut_core::engine::{Engine, EngineConfig, Output as EngineOutput};
use openut_core::event::{Event, Timed};
use openut_core::rules::{RuleId, Step};
use openut_core::time::{LogTime, UtcOffset};
use openut_core::tracker::TrackerKey;
use openut_dongle::record::TrackerLabel;
use openut_runtime::{
    Config, DropReason, Input, Output, Runtime, Send, SendKind, SendOutcome, Slot, Target,
};

fn setup() -> (Runtime, Engine, Slot, Slot) {
    let host = Slot::new(0).expect("valid host slot");
    let client = Slot::new(1).expect("valid client slot");
    let mut runtime = Runtime::new(Config::default());
    let mut engine = Engine::new(EngineConfig::default());
    feed(&mut engine, 0, runtime.start(0));
    for (at_ms, input) in [
        (
            100,
            Input::Connected(Target {
                slot: host,
                label: TrackerLabel('A'),
            }),
        ),
        (200, Input::IdentityComplete(host)),
        (1_300, Input::HostWifi(host, ())),
        (
            1_400,
            Input::Connected(Target {
                slot: client,
                label: TrackerLabel('B'),
            }),
        ),
        (1_500, Input::IdentityComplete(client)),
    ] {
        feed(&mut engine, at_ms, runtime.apply(at_ms, input));
    }
    (runtime, engine, host, client)
}

fn feed(engine: &mut Engine, at_ms: u64, outputs: Vec<Output>) {
    let at = LogTime(i64::try_from(at_ms).expect("fixture time fits"));
    for output in outputs {
        if let Output::Event(event) = output {
            engine.apply(Timed {
                at,
                offset: UtcOffset(0),
                event,
            });
        }
    }
}

fn send(outputs: &[Output], kind: SendKind) -> Send {
    outputs
        .iter()
        .find_map(|output| match output {
            Output::Send(send) if send.kind == kind => Some(*send),
            _ => None,
        })
        .expect("expected a logical command")
}

#[test]
fn only_a_successful_wifi_send_suppresses_r4_at_the_result_time() {
    const RESULT: u64 = 48_000;
    const CUT: u64 = 49_000;
    let event = Output::Event(Event::WifiAssigned {
        tracker: TrackerKey(1),
    });
    for result in [
        None,
        Some(SendOutcome::Failed),
        Some(SendOutcome::Dropped(DropReason::Stopped)),
        Some(SendOutcome::Sent),
    ] {
        let (mut runtime, mut engine, _, client) = setup();
        let succeeded = result == Some(SendOutcome::Sent);
        // R4's command window is 12 seconds. Place the successful request
        // outside the window to verify that the result time controls it.
        let request_at = if succeeded { 35_000 } else { 47_000 };
        let queued = runtime.apply(request_at, Input::WifiRequest(client));
        let share = send(&queued, SendKind::ShareWifi);
        let followup = send(&queued, SendKind::Fw1);
        assert!(!queued.contains(&event));
        feed(&mut engine, request_at, queued);

        if let Some(result) = result {
            let outcome = runtime.outcome(RESULT, &share, result);
            assert_eq!(outcome.contains(&event), succeeded);
            feed(&mut engine, RESULT, outcome);
        }
        // A successful FW1 alone does not establish that the credentials were sent.
        let outcome = runtime.outcome(RESULT, &followup, SendOutcome::Sent);
        assert!(!outcome.contains(&event));
        feed(&mut engine, RESULT, outcome);

        feed(
            &mut engine,
            CUT,
            runtime.apply(CUT, Input::Disconnected(client)),
        );
        engine.advance_to(LogTime(60_000));
        let cuts: Vec<_> = engine
            .drain()
            .into_iter()
            .filter_map(|output| match output {
                EngineOutput::Detection(row)
                    if row.rule == RuleId::R4 && row.step == Step::Raised =>
                {
                    Some((row.tracker, row.at))
                }
                _ => None,
            })
            .collect();
        if succeeded {
            assert!(cuts.is_empty());
        } else {
            assert_eq!(cuts, [(Some(TrackerKey(1)), LogTime(54_000))]);
        }
    }
}

#[test]
fn a_stale_wifi_send_receipt_cannot_confirm_assignment() {
    let (_, _, host, client) = setup();
    for change in [
        Input::HostWifi(host, ()),
        Input::Disconnected(host),
        Input::Disconnected(client),
    ] {
        let (mut runtime, _, _, _) = setup();
        let queued = runtime.apply(2_000, Input::WifiRequest(client));
        let share = send(&queued, SendKind::ShareWifi);
        runtime.apply(2_100, change);
        assert!(!runtime.is_current(&share));
        assert!(runtime.outcome(2_200, &share, SendOutcome::Sent).is_empty());
    }
}
