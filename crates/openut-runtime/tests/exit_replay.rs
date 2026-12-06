use openut_command::CommandId;
use openut_core::engine::{Engine, EngineConfig};
use openut_core::event::{Event, PoseStatus, Timed};
use openut_core::rules::{RuleId, Step};
use openut_core::time::{LogTime, UtcOffset};
use openut_core::tracker::{Serial, TrackerKey};
use openut_dongle::record::TrackerLabel;
use openut_runtime::exit::{Restart, RestartInput, RestartOutput};
use openut_runtime::power::{Power, PowerConfig, PowerInput, PowerOutput, PowerSend};
use openut_runtime::{ConnId, SendOutcome, Slot, Target};

const TRACE: &str = include_str!("../../../tests/replay/synthetic-exit/exit.trace");

fn timed(at: u64, event: Event) -> Timed {
    Timed {
        at: LogTime(at as i64),
        offset: UtcOffset(0),
        event,
    }
}

fn replay(power_off: bool, forward_marks: bool) -> (Vec<PowerSend>, u64, usize, bool) {
    let mut power = Power::new(PowerConfig::default());
    let mut config = EngineConfig::default();
    // Isolate user-power-off evidence instead of relying on the burst exclusion.
    config.rules.r4.burst_s = 0;
    let mut engine = Engine::new(config);
    let mut sent: [Option<PowerSend>; 5] = [None; 5];
    let mut all_sends = Vec::new();
    let mut prior_at = 0;
    let mut restart_requested = false;
    engine.apply(timed(0, Event::ServerStarted));
    for line in TRACE
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
    {
        let columns: Vec<_> = line.split_whitespace().collect();
        let at: u64 = columns[0].parse().unwrap();
        assert!(at >= prior_at, "saved fixture must remain in time order");
        prior_at = at;
        let index: usize = columns.get(2).map_or(0, |value| value.parse().unwrap());
        let slot = Slot::new(index as u8).unwrap();
        let conn = ConnId(index as u64 + 10);
        let output = match columns[1] {
            "connect" => {
                let key = TrackerKey(index as u16);
                engine.apply(timed(
                    at,
                    Event::TrackerAdded {
                        tracker: key,
                        usb: false,
                    },
                ));
                engine.apply(timed(
                    at,
                    Event::SerialKnown {
                        tracker: key,
                        serial: Serial(format!("SYNTHETIC-EXIT-{index}")),
                        hub_number: None,
                        firmware: None,
                    },
                ));
                power.apply(
                    at,
                    PowerInput::Connected {
                        target: Target {
                            slot,
                            label: TrackerLabel(char::from(b'A' + index as u8)),
                        },
                        conn,
                        host: columns[3] == "host",
                        usb: false,
                        identified: true,
                    },
                    Ok(()),
                )
            }
            "track" => {
                for index in 0..3 {
                    engine.apply(timed(
                        at,
                        Event::Pose {
                            tracker: TrackerKey(index),
                            status: PoseStatus::Ok,
                        },
                    ));
                }
                Vec::new()
            }
            "choose" if power_off => {
                assert!(power.prepare_exit());
                power.begin_exit(at, Ok(()), [false; 5])
            }
            "choose" => {
                let mut restart = Restart::new(at, false);
                assert_eq!(
                    restart.apply(at, RestartInput::Closed),
                    [RestartOutput::Spawn]
                );
                restart_requested = true;
                Vec::new()
            }
            "sent" => sent[index].map_or_else(Vec::new, |send| {
                power.apply(
                    at,
                    PowerInput::SendOutcome {
                        send,
                        outcome: SendOutcome::Sent,
                    },
                    Ok(()),
                )
            }),
            "disconnect" => {
                let output = power.apply(at, PowerInput::Disconnected { slot, conn }, Ok(()));
                // The core marker identifies an already observed connection ending.
                engine.apply(timed(
                    at,
                    Event::TrackerRemoved {
                        tracker: TrackerKey(index as u16),
                        usb: false,
                    },
                ));
                for item in &output {
                    if let PowerOutput::UserPowerOff(mark) = item
                        && forward_marks
                    {
                        engine.apply_ordered(
                            timed(mark.at_ms, mark.event()),
                            LogTime(mark.ordered_at_ms as i64),
                        );
                    }
                }
                output
            }
            "tick" => power.apply(at, PowerInput::Tick, Ok(())),
            other => panic!("unknown fixture operation {other}"),
        };
        for item in output {
            if let PowerOutput::Send(send) = item {
                assert_eq!(send.id(), CommandId::Tc41);
                sent[send.target.slot.index()] = Some(send);
                all_sends.push(send);
            }
        }
    }
    engine.advance_to(LogTime(140_000));
    let r4=engine.drain().into_iter().filter(|output|matches!(output,openut_core::engine::Output::Detection(detection) if detection.rule==RuleId::R4 && detection.step==Step::Raised)).count();
    if power_off {
        assert!(power.exit_result().unwrap().all_off());
    }
    (all_sends, engine.stats().power_offs, r4, restart_requested)
}

#[test]
fn saved_tracking_trace_closes_with_only_three_tc41_and_no_unexpected_disconnects() {
    let (sends, power_offs, r4, restarted) = replay(true, true);
    assert_eq!(
        sends
            .iter()
            .map(|send| send.target.slot.number())
            .collect::<Vec<_>>(),
        [0, 2, 1]
    );
    assert_eq!(
        sends.iter().map(|send| send.at_ms).collect::<Vec<_>>(),
        [120_000, 120_100, 120_200]
    );
    assert!(sends.iter().all(|send| send.id() == CommandId::Tc41));
    assert_eq!((power_offs, r4, restarted), (3, 0, false));
    // Counterexample: this trace really raises R4 when its user-power-off evidence is omitted.
    let (_, power_offs, r4, _) = replay(true, false);
    assert_eq!((power_offs, r4), (0, 3));
}

#[test]
fn choosing_restart_in_the_same_saved_trace_does_not_add_any_power_command() {
    let (sends, power_offs, _, restarted) = replay(false, true);
    assert!(sends.is_empty());
    assert_eq!(power_offs, 0);
    assert!(restarted);
}
