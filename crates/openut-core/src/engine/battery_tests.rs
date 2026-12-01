use super::{Engine, EngineConfig, Output};
use crate::event::{Battery, Event, Timed};
use crate::notice::{Channel, Notice};
use crate::rules::{RuleId, Step};
use crate::summary::DetectionCounts;
use crate::time::{LogTime, UtcOffset};
use crate::tracker::{Serial, TrackerKey};

const FIRST: TrackerKey = TrackerKey(1);
const SECOND: TrackerKey = TrackerKey(2);
const SERIAL: &str = "SYNTHETIC0001";

fn engine() -> Engine {
    let mut config = EngineConfig::default();
    config.notice.min_gap_s = 0;
    Engine::new(config)
}

fn apply(engine: &mut Engine, seconds: i64, event: Event) {
    engine.apply(Timed {
        at: LogTime(seconds * 1_000),
        offset: UtcOffset(0),
        event,
    });
}

fn battery(percent: u8, charging: bool) -> Option<Battery> {
    Some(Battery {
        percent,
        charging: Some(charging),
    })
}

fn status(engine: &mut Engine, seconds: i64, tracker: TrackerKey, battery: Option<Battery>) {
    apply(
        engine,
        seconds,
        Event::Status {
            tracker,
            connected: true,
            host: false,
            map_ready: false,
            usb: Some(false),
            has_map: None,
            battery,
        },
    );
}

fn connect(engine: &mut Engine, seconds: i64, tracker: TrackerKey, serial: Option<&str>) {
    apply(
        engine,
        seconds,
        Event::TrackerAdded {
            tracker,
            usb: false,
        },
    );
    if let Some(serial) = serial {
        apply(
            engine,
            seconds,
            Event::SerialKnown {
                tracker,
                serial: Serial(serial.into()),
                hub_number: None,
                firmware: None,
            },
        );
    }
}

fn pushes(engine: &mut Engine) -> Vec<Notice> {
    engine
        .drain()
        .into_iter()
        .filter_map(|item| match item {
            Output::Detection(detection) => {
                assert_ne!(detection.rule, RuleId::B1);
                None
            }
            Output::Notice(notice) if notice.push => Some(notice),
            _ => None,
        })
        .collect()
}

fn assert_push(engine: &mut Engine, seconds: i64, percent: u8, channel: Channel) {
    let output = pushes(engine);
    let [notice] = output.as_slice() else {
        panic!("expected one battery notice: {output:?}");
    };
    assert_eq!(notice.rule, RuleId::B1);
    assert_eq!(notice.step, Step::Raised);
    assert_eq!(notice.at, LogTime(seconds * 1_000));
    assert_eq!(notice.battery_percent, Some(percent));
    assert_eq!(notice.channel, Some(channel));
}

#[test]
fn lowers_once_until_hysteresis_or_charging_resets_the_alert() {
    let mut engine = engine();
    connect(&mut engine, 0, FIRST, Some(SERIAL));
    for (seconds, percent, charging, expected) in [
        (1, 25, false, false),
        (2, 21, false, false),
        (3, 19, false, true),
        (4, 15, false, false),
        (5, 24, false, false),
        (6, 18, false, false),
        (7, 10, true, false),
        (8, 30, false, false),
        (9, 19, false, true),
        (10, 25, false, false),
        (11, 19, false, true),
        (12, 20, true, false),
        (13, 19, false, true),
    ] {
        status(&mut engine, seconds, FIRST, battery(percent, charging));
        if expected {
            assert_push(&mut engine, seconds, percent, Channel::Desktop);
        } else {
            assert!(pushes(&mut engine).is_empty(), "at {seconds}s");
        }
    }
    assert_eq!(engine.stats().pushes, 4);
    assert!(engine.live_notices().is_empty());
    let summaries = engine.open_summaries();
    assert_eq!(summaries[0].detections, DetectionCounts::default());
    assert_eq!(summaries[0].pushes, 4);
}

#[test]
fn first_known_value_and_a_drop_after_an_unknown_sample_can_alert() {
    for previous in [None, battery(30, false)] {
        let mut engine = engine();
        status(&mut engine, 0, FIRST, previous);
        status(&mut engine, 1, FIRST, None);
        assert!(pushes(&mut engine).is_empty());
        status(&mut engine, 2, FIRST, battery(15, false));
        assert_push(&mut engine, 2, 15, Channel::Desktop);
    }
}

#[test]
fn serial_deduplication_survives_reconnect_to_a_different_slot() {
    let mut engine = engine();
    // Learn the identity after the notice and carry it into the next connection.
    connect(&mut engine, 0, FIRST, None);
    status(&mut engine, 1, FIRST, battery(15, false));
    assert_push(&mut engine, 1, 15, Channel::Desktop);
    apply(
        &mut engine,
        2,
        Event::SerialKnown {
            tracker: FIRST,
            serial: Serial(SERIAL.into()),
            hub_number: None,
            firmware: None,
        },
    );
    apply(
        &mut engine,
        3,
        Event::TrackerRemoved {
            tracker: FIRST,
            usb: false,
        },
    );
    connect(&mut engine, 5, SECOND, Some(SERIAL));
    status(&mut engine, 6, SECOND, battery(15, false));
    assert!(pushes(&mut engine).is_empty());
    status(&mut engine, 7, SECOND, battery(25, false));
    status(&mut engine, 8, SECOND, battery(16, false));
    assert_push(&mut engine, 8, 16, Channel::Desktop);
}

#[test]
fn unknown_serials_are_compared_by_connection() {
    let mut engine = engine();
    for seconds in [0, 5] {
        connect(&mut engine, seconds, FIRST, None);
        status(&mut engine, seconds + 1, FIRST, battery(15, false));
        assert_push(&mut engine, seconds + 1, 15, Channel::Desktop);
        apply(
            &mut engine,
            seconds + 2,
            Event::TrackerRemoved {
                tracker: FIRST,
                usb: false,
            },
        );
    }
}

#[test]
fn catch_up_uses_the_latest_value_and_rebuild_keeps_delivered_identity_and_route() {
    let mut engine = engine();
    engine.set_steamvr_running(true);
    engine.set_catching_up(true);
    connect(&mut engine, 0, FIRST, Some(SERIAL));
    status(&mut engine, 1, FIRST, battery(17, false));
    status(&mut engine, 2, FIRST, battery(15, false));
    assert!(pushes(&mut engine).is_empty());
    engine.set_catching_up(false);
    assert_push(&mut engine, 2, 15, Channel::Vr);

    engine.rebuild();
    engine.set_catching_up(true);
    connect(&mut engine, 0, SECOND, Some(SERIAL));
    status(&mut engine, 1, SECOND, battery(30, false));
    status(&mut engine, 2, SECOND, battery(15, false));
    engine.set_catching_up(false);
    assert!(pushes(&mut engine).is_empty());
    status(&mut engine, 3, SECOND, battery(30, false));
    status(&mut engine, 4, SECOND, battery(15, false));
    assert_push(&mut engine, 4, 15, Channel::Vr);
}

#[test]
fn hub_down_cancels_undrained_battery_and_does_not_announce_again_until_a_new_drop() {
    let mut engine = engine();
    connect(&mut engine, 0, FIRST, Some(SERIAL));
    status(&mut engine, 1, FIRST, battery(15, false));
    engine.set_hub_down(true);
    assert!(pushes(&mut engine).is_empty());
    status(&mut engine, 2, FIRST, battery(30, false));
    status(&mut engine, 3, FIRST, battery(15, false));
    assert!(pushes(&mut engine).is_empty());
    engine.set_hub_down(false);
    status(&mut engine, 4, FIRST, battery(14, false));
    assert!(pushes(&mut engine).is_empty());
    status(&mut engine, 5, FIRST, battery(30, false));
    status(&mut engine, 6, FIRST, battery(14, false));
    assert_push(&mut engine, 6, 14, Channel::Desktop);
}

#[test]
fn an_alert_group_marks_other_batteries_as_announced() {
    let mut engine = Engine::new(EngineConfig::default());
    let third = TrackerKey(3);
    let third_serial = "SYNTHETIC0003";
    connect(&mut engine, 0, FIRST, None);
    connect(&mut engine, 0, SECOND, None);
    connect(&mut engine, 0, third, Some(third_serial));
    status(&mut engine, 0, FIRST, battery(15, false));
    assert_push(&mut engine, 0, 15, Channel::Desktop);

    status(&mut engine, 3, SECOND, battery(14, false));
    status(&mut engine, 4, third, battery(13, false));
    assert!(pushes(&mut engine).is_empty());
    engine.advance_to(LogTime(11_000));
    let grouped = pushes(&mut engine);
    assert_eq!(grouped.len(), 1);
    assert_eq!(grouped[0].tracker, Some(SECOND));
    assert_eq!(grouped[0].at, LogTime(10_000));
    assert_eq!(grouped[0].other_count, 1);

    apply(
        &mut engine,
        12,
        Event::TrackerRemoved {
            tracker: third,
            usb: false,
        },
    );
    connect(&mut engine, 13, TrackerKey(4), Some(third_serial));
    status(&mut engine, 14, TrackerKey(4), battery(12, false));
    engine.advance_to(LogTime(31_000));
    assert!(pushes(&mut engine).is_empty());
    assert_eq!(engine.stats().pushes, 2);
}

#[test]
fn warning_waiting_for_its_gap_is_discarded_if_the_battery_recovers() {
    let mut engine = Engine::new(EngineConfig::default());
    connect(&mut engine, 0, FIRST, None);
    connect(&mut engine, 0, SECOND, Some(SERIAL));
    status(&mut engine, 0, FIRST, battery(15, false));
    assert_push(&mut engine, 0, 15, Channel::Desktop);

    status(&mut engine, 3, SECOND, battery(18, false));
    status(&mut engine, 5, SECOND, battery(21, false));
    engine.advance_to(LogTime(11_000));
    assert!(pushes(&mut engine).is_empty());
    status(&mut engine, 12, SECOND, battery(17, false));
    assert_push(&mut engine, 12, 17, Channel::Desktop);
}
