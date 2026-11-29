use std::io::Cursor;

use openut_core::event::{Event, PoseStatus};
use openut_dongle::decode::{Decoder, DongleEvent, TrackerMessage};
use openut_dongle::record::{Record, RecordReader};
use openut_runtime::{Config, Input, Output, Runtime, SendKind, Slot, SlotPhase, Target};

const RECORD: &str = include_str!("fixtures/k4-host-wifi/dongle.jsonl");

fn replay(tick_every_ms: Option<u64>) -> (Runtime, Vec<Output>) {
    let mut reader = RecordReader::new(Cursor::new(RECORD)).expect("synthetic K4 recording header");
    let mut decoder = Decoder::default();
    let mut runtime = Runtime::new(Config::default());
    let mut trace = runtime.start(0);
    let mut next_tick = tick_every_ms;
    while let Some(Record::Input(report)) = reader.read_record().expect("synthetic K4 input") {
        let at_ms = report.mono_us / 1000;
        if let Some(period) = tick_every_ms {
            while let Some(tick) = next_tick.filter(|tick| *tick <= at_ms) {
                trace.extend(runtime.advance_to(tick));
                next_tick = Some(tick + period);
            }
        }
        let event = decoder.decode(&report.bytes);
        let tracker = match event {
            DongleEvent::Pair { tracker, .. }
            | DongleEvent::Text { tracker, .. }
            | DongleEvent::Pose { tracker, .. } => tracker,
            _ => panic!("unexpected report in the synthetic fixture"),
        };
        let slot = decoder
            .slot_hint(tracker)
            .and_then(Slot::new)
            .expect("valid synthetic slot");
        let input = match event {
            DongleEvent::Pair {
                unpaired: false, ..
            } => Input::Connected(Target {
                slot,
                label: tracker,
            }),
            DongleEvent::Text { message, .. } => match message {
                TrackerMessage::Nazz => Input::IdentityComplete(slot),
                TrackerMessage::WifiHostInfo => Input::HostWifi(slot, ()),
                TrackerMessage::WifiInfoRequest => Input::WifiRequest(slot),
                TrackerMessage::WifiConnected { ok } => Input::WifiConnected {
                    slot,
                    connected: ok,
                },
                _ => panic!("unexpected tracker text in the synthetic fixture"),
            },
            DongleEvent::Pose { sample, .. } if sample.tracking_status == 2 => Input::Pose {
                slot,
                status: PoseStatus::Ok,
            },
            _ => panic!("unexpected tracker event in the synthetic fixture"),
        };
        trace.extend(runtime.apply(at_ms, input));
    }
    (runtime, trace)
}

#[test]
fn recorded_host_and_client_have_the_same_outputs_with_or_without_periodic_ticks() {
    let (runtime, outputs) = replay(None);
    let (_, with_ticks) = replay(Some(100));
    assert_eq!(outputs, with_ticks);
    let commands: Vec<_> = outputs
        .iter()
        .filter_map(|output| match output {
            Output::Send(send) => Some((send.kind, send.target.slot.number(), send.at_ms)),
            _ => None,
        })
        .collect();
    assert_eq!(commands.len(), 18);
    assert_eq!(commands[6], (SendKind::StartHost, 2, 1040));
    assert_eq!(commands[14], (SendKind::StartClient, 1, 1250));
    assert_eq!(commands[16], (SendKind::ShareWifi, 1, 1400));
    assert_eq!(commands[17], (SendKind::Fw1, 1, 1400));
    assert_eq!(runtime.snapshot().slots[1], SlotPhase::Tracking);
    assert!(outputs.iter().any(|output| matches!(
        output,
        Output::Event(Event::Pose {
            status: PoseStatus::Ok,
            ..
        })
    )));
}
