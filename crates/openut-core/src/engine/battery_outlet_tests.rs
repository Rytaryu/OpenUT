//! Battery values from outside the log, with only B1 reaching an outlet.

use super::{Engine, EngineConfig, Output};
use crate::event::{Battery, Event, PoseStatus, Timed};
use crate::notice::{Channel, Notice};
use crate::rules::{Detection, RuleId, Step};
use crate::time::{LogTime, UtcOffset};
use crate::tracker::{Serial, TrackerKey};

const FIRST: TrackerKey = TrackerKey(1);
const SECOND: TrackerKey = TrackerKey(2);
const HOST: TrackerKey = TrackerKey(3);

fn engine(battery_only_outlets: bool) -> Engine {
    let mut config = EngineConfig::default();
    config.rules.r1.span_s = 2;
    config.notice.battery_only_outlets = battery_only_outlets;
    Engine::new(config)
}

fn at(seconds: i64) -> LogTime {
    LogTime(seconds * 1_000)
}

fn apply(engine: &mut Engine, seconds: i64, event: Event) {
    engine.apply(Timed {
        at: at(seconds),
        offset: UtcOffset(0),
        event,
    });
}

fn connect(engine: &mut Engine, seconds: i64, tracker: TrackerKey, serial: &str) {
    for event in [
        Event::TrackerAdded {
            tracker,
            usb: false,
        },
        Event::SerialKnown {
            tracker,
            serial: Serial(serial.to_owned()),
            hub_number: None,
            firmware: None,
        },
    ] {
        apply(engine, seconds, event);
    }
}

fn remove(engine: &mut Engine, seconds: i64, tracker: TrackerKey) {
    apply(
        engine,
        seconds,
        Event::TrackerRemoved {
            tracker,
            usb: false,
        },
    );
}

fn percent(percent: u8) -> Option<Battery> {
    Some(Battery {
        percent,
        charging: None,
    })
}

fn pushes(engine: &mut Engine) -> Vec<Notice> {
    engine
        .drain()
        .into_iter()
        .filter_map(|output| match output {
            Output::Notice(notice) if notice.push => Some(notice),
            _ => None,
        })
        .collect()
}

#[derive(Default)]
struct Trace {
    faults: Vec<(i64, Notice)>,
    batteries: Vec<Notice>,
    detections: Vec<(i64, Detection)>,
}

/// B1 shares the episode counter, so later faults only differ in that number.
fn unnumbered(mut notice: Notice) -> Notice {
    notice.episode = 0;
    notice
}

/// R1 is pushed at 42 s. R4 and R2 follow at 45 s, and R2 waits for 52 s. R1 ends
/// at 70 s. A second tracker's R3 and the first one's return end the scenario.
fn replay(engine: &mut Engine, batteries: &[(i64, TrackerKey, u8)], steamvr: &[i64]) -> Trace {
    let mut trace = Trace::default();
    let mut running = false;
    for seconds in 0..=120 {
        match seconds {
            0 => {
                connect(engine, 0, FIRST, "SYNTHETIC0001");
                connect(engine, 0, SECOND, "SYNTHETIC0002");
                connect(engine, 0, HOST, "SYNTHETIC0003");
            }
            15 => apply(
                engine,
                15,
                Event::ClientLink {
                    tracker: SECOND,
                    connected: true,
                },
            ),
            40 => {
                remove(engine, 40, FIRST);
                apply(engine, 40, Event::HostAssigned { tracker: HOST });
                apply(
                    engine,
                    40,
                    Event::Pose {
                        tracker: HOST,
                        status: PoseStatus::Ok,
                    },
                );
            }
            70 => apply(engine, 70, Event::HostWifiObtained { host: Some(HOST) }),
            80 => connect(engine, 80, FIRST, "SYNTHETIC0001"),
            _ => {}
        }
        if (40..=42).contains(&seconds) {
            apply(
                engine,
                seconds,
                Event::WifiRequestUnanswered { tracker: None },
            );
        }
        engine.advance_to(at(seconds));
        if steamvr.contains(&seconds) {
            running = !running;
            engine.set_steamvr_running(running);
        }
        for (_, tracker, value) in batteries.iter().filter(|(when, ..)| *when == seconds) {
            engine.observe_battery(*tracker, percent(*value));
        }
        for output in engine.drain() {
            match output {
                Output::Notice(notice) if notice.rule == RuleId::B1 => {
                    trace
                        .batteries
                        .extend(Some(notice).filter(|notice| notice.push));
                }
                Output::Notice(notice) => trace.faults.push((seconds, unnumbered(notice))),
                Output::Detection(mut detection) => {
                    detection.episode = 0;
                    trace.detections.push((seconds, detection));
                }
                Output::DayClosed(_) => panic!("the scenario stays within one day"),
            }
        }
    }
    trace
}

#[test]
fn battery_notices_and_fault_pushes_do_not_delay_group_or_change_each_other() {
    let mut before = engine(false);
    let expected = replay(&mut before, &[], &[]);
    let fault_pushes: Vec<_> = expected
        .faults
        .iter()
        .filter(|(_, notice)| notice.push)
        .map(|(_, notice)| (notice.rule, notice.step, notice.at, notice.other_count))
        .collect();
    assert_eq!(
        fault_pushes[..2],
        [
            (RuleId::R1, Step::Raised, at(42), 0),
            (RuleId::R2, Step::Raised, at(52), 0),
        ]
    );
    assert!(
        expected
            .faults
            .iter()
            .any(|(_, notice)| notice.rule == RuleId::R4)
    );

    let batteries = [
        (10, SECOND, 60),
        // One second after R1 leaves for the console.
        (43, HOST, 18),
        // R2 is waiting now. Only the previous B1 delays this one.
        (47, SECOND, 16),
        (90, FIRST, 14),
    ];
    // Without SteamVR throughout, and with it starting at the R2 deadline. A shared
    // schedule would then release the due R2 one step early.
    for (steamvr, shown) in [
        (
            &[][..],
            [
                (at(43), HOST, 18, Channel::Desktop),
                (at(53), SECOND, 16, Channel::Desktop),
                (at(90), FIRST, 14, Channel::Desktop),
            ],
        ),
        (
            &[52, 53, 60][..],
            [
                (at(43), HOST, 18, Channel::Desktop),
                // The VR outlet has its own gap.
                (at(52), SECOND, 16, Channel::Vr),
                (at(90), FIRST, 14, Channel::Vr),
            ],
        ),
    ] {
        let mut engine = engine(true);
        let actual = replay(&mut engine, &batteries, steamvr);
        assert_eq!(actual.faults, expected.faults);
        assert_eq!(actual.detections, expected.detections);
        assert!(
            actual
                .batteries
                .iter()
                .all(|notice| notice.other_count == 0)
        );
        assert_eq!(
            actual
                .batteries
                .iter()
                .map(|notice| {
                    (
                        notice.at,
                        notice.tracker.unwrap(),
                        notice.battery_percent.unwrap(),
                        notice.channel.unwrap(),
                    )
                })
                .collect::<Vec<_>>(),
            shown
        );

        let mut snapshot = engine.snapshot();
        for tracker in &mut snapshot.trackers {
            assert!(tracker.battery.take().is_some());
        }
        for device in &mut snapshot.devices {
            device.battery = None;
        }
        assert_eq!(snapshot, before.snapshot());
        let live = |engine: &Engine| {
            engine
                .live_notices()
                .into_iter()
                .map(unnumbered)
                .collect::<Vec<_>>()
        };
        assert_eq!(live(&engine), live(&before));
        let mut stats = engine.stats().clone();
        assert_eq!(stats.pushes, before.stats().pushes + 3);
        stats.pushes = before.stats().pushes;
        assert_eq!(&stats, before.stats());
        let mut summaries = engine.open_summaries();
        for summary in &mut summaries {
            summary.pushes = before.stats().pushes;
        }
        assert_eq!(summaries, before.open_summaries());
    }
}

#[test]
fn direct_values_alert_once_until_the_reset_level_even_across_connections() {
    let mut engine = engine(true);
    connect(&mut engine, 0, FIRST, "SYNTHETIC0001");
    let mut alerts = Vec::new();
    for (seconds, value) in [22, 20, 18, 16, 24, 18, 26, 18].into_iter().enumerate() {
        let seconds = 20 * i64::try_from(seconds).unwrap();
        engine.advance_to(at(seconds));
        for _ in 0..3 {
            engine.observe_battery(FIRST, percent(value));
        }
        alerts.extend(
            pushes(&mut engine)
                .into_iter()
                .map(|notice| (seconds, notice.battery_percent)),
        );
    }
    assert_eq!(alerts, [(40, Some(18)), (140, Some(18))]);

    remove(&mut engine, 160, FIRST);
    // The old connection's value does not reach an empty slot or its successor.
    engine.observe_battery(FIRST, percent(10));
    connect(&mut engine, 170, FIRST, "SYNTHETIC0002");
    engine.advance_to(at(180));
    assert!(pushes(&mut engine).is_empty());
    assert!(engine.snapshot().trackers[0].battery.is_none());
    connect(&mut engine, 190, SECOND, "SYNTHETIC0001");
    engine.observe_battery(SECOND, percent(16));
    engine.advance_to(at(210));
    assert!(pushes(&mut engine).is_empty());
    engine.observe_battery(FIRST, percent(18));
    let output = pushes(&mut engine);
    assert_eq!(output.len(), 1);
    assert_eq!(output[0].serial, Some(Serial("SYNTHETIC0002".to_owned())));
}

#[test]
fn a_withdrawn_or_recovered_value_and_a_cut_discard_a_waiting_notice() {
    enum End {
        Withdrawn,
        Recovered,
        Cut,
    }
    for end in [End::Withdrawn, End::Recovered, End::Cut] {
        let mut engine = engine(true);
        connect(&mut engine, 0, FIRST, "SYNTHETIC0001");
        connect(&mut engine, 0, SECOND, "SYNTHETIC0002");
        engine.advance_to(at(1));
        engine.observe_battery(FIRST, percent(18));
        assert_eq!(pushes(&mut engine).len(), 1);
        engine.advance_to(at(3));
        engine.observe_battery(SECOND, percent(18));
        assert_eq!(engine.next_deadline(), Some(at(11)));
        engine.advance_to(at(5));
        match end {
            End::Withdrawn => engine.observe_battery(SECOND, None),
            End::Recovered => engine.observe_battery(SECOND, percent(26)),
            End::Cut => remove(&mut engine, 5, SECOND),
        }
        engine.advance_to(at(20));
        assert!(pushes(&mut engine).is_empty());

        // Nothing was shown, so the next low value is announced.
        if matches!(end, End::Cut) {
            connect(&mut engine, 21, SECOND, "SYNTHETIC0002");
        }
        engine.advance_to(at(22));
        engine.observe_battery(SECOND, percent(18));
        let output = pushes(&mut engine);
        assert_eq!(output.len(), 1);
        assert_eq!(output[0].tracker, Some(SECOND));
        assert_eq!(engine.stats().pushes, 2);
    }
}
