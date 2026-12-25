//! Acceptance tests from dongle reports to the notices handed to the outlets.

use std::io::Cursor;

use openut_core::display::DisplayModel;
use openut_core::event::{Battery, Event};
use openut_core::notice::Channel;
use openut_core::tracker::{HubNumber, Serial, TrackerKey};
use openut_dongle::record::{RawReport, Record, RecordReader};
use openut_runtime::Output;

use super::{TrackingDisplay, input::TrackerEvents};
use crate::config::WatchConfig;
use crate::notify::notice_line;
use crate::paths::TestDirectory;

const RECORDING: &str = include_str!("../../../tests/fixtures/dongle/run-battery-low.jsonl");

/// Follows the order of the runtime loop around one report or timer step.
struct Run {
    tracker: TrackerEvents,
    display: TrackingDisplay,
    advice: Vec<(u64, String)>,
    outputs: Vec<Output>,
}

#[derive(Debug, Eq, PartialEq)]
struct Shown {
    at_ms: i64,
    line: String,
    channel: Option<Channel>,
}

fn shown(at_ms: i64, tail: &str, percent: u8, others: &str, channel: Channel) -> Shown {
    Shown {
        at_ms,
        line: format!(
            "トラッカー（…{tail}）の電池が少なくなっています（残り{percent}%）{others}。充電してください。"
        ),
        channel: Some(channel),
    }
}

impl Run {
    fn new(display: TrackingDisplay) -> Self {
        let mut run = Self {
            tracker: TrackerEvents::new(),
            display,
            advice: Vec::new(),
            outputs: Vec::new(),
        };
        let output = run.tracker.start(0);
        run.apply(0, output);
        run
    }

    fn apply(&mut self, at_ms: u64, output: Vec<Output>) {
        self.display.update_batteries(&self.tracker);
        let lines = self.display.apply(at_ms, output.iter().cloned());
        self.advice
            .extend(lines.into_iter().map(|line| (at_ms, line)));
        self.outputs.extend(output);
    }

    fn step(&mut self, at_ms: u64, reports: &[RawReport], batteries: bool) -> Vec<Shown> {
        let mut output = Vec::new();
        for report in reports {
            output.extend(self.tracker.report(report));
        }
        output.extend(self.tracker.advance_to(at_ms));
        self.apply(at_ms, output);
        if !batteries {
            return Vec::new();
        }
        self.display
            .take_battery_notices()
            .into_iter()
            .map(|notice| Shown {
                at_ms: notice.at.0,
                line: notice_line(&notice, 90).unwrap(),
                channel: notice.channel,
            })
            .collect()
    }

    /// Runs in 100 ms steps. The switch to SteamVR takes effect at `steamvr_ms`.
    fn replay(&mut self, steamvr_ms: u64, batteries: bool) -> (Vec<Shown>, Vec<DisplayModel>) {
        let mut reader = RecordReader::new(Cursor::new(RECORDING)).expect("synthetic header");
        let mut reports = Vec::new();
        while let Some(record) = reader.read_record().expect("synthetic report") {
            let Record::Input(report) = record else {
                panic!("fixture contains input reports only");
            };
            reports.push(report);
        }
        let mut notices = Vec::new();
        let mut models = Vec::new();
        for at_ms in (0..=180_000).step_by(100) {
            self.display.set_steamvr_running(at_ms >= steamvr_ms);
            let due = reports.partition_point(|report| report.mono_us <= at_ms * 1_000);
            let due: Vec<_> = reports.drain(..due).collect();
            notices.extend(self.step(at_ms, &due, batteries));
            models.push(self.display.model());
        }
        assert!(reports.is_empty());
        (notices, models)
    }
}

#[test]
fn recorded_battery_drops_alert_once_and_group_on_the_current_outlet() {
    use Channel::{Desktop, Vr};

    let (desktop, _) = Run::new(TrackingDisplay::new()).replay(u64::MAX, true);
    let expected = |channel: [Channel; 6]| {
        [
            shown(30_000, "2001", 18, "", channel[0]),
            shown(80_000, "2001", 18, "", channel[1]),
            shown(100_000, "2002", 18, "", channel[2]),
            shown(110_000, "2003", 18, "", channel[3]),
            shown(130_000, "2001", 18, "", channel[4]),
            shown(140_000, "2002", 16, "（ほか1件）", channel[5]),
        ]
    };
    assert_eq!(desktop, expected([Desktop; 6]));
    let (vr, _) = Run::new(TrackingDisplay::new()).replay(0, true);
    assert_eq!(vr, expected([Vr; 6]));
    // The state when a notice comes out decides, not the state when it was made.
    let (mixed, _) = Run::new(TrackingDisplay::new()).replay(90_000, true);
    assert_eq!(mixed, expected([Desktop, Desktop, Vr, Vr, Vr, Vr]));
}

#[test]
fn battery_notices_leave_commands_console_advice_and_the_main_window_unchanged() {
    let mut run = Run::new(TrackingDisplay::new());
    let (notices, models) = run.replay(90_000, true);
    let mut control = Run::new(TrackingDisplay::new());
    let (_, control_models) = control.replay(u64::MAX, false);
    assert_eq!(notices.len(), 6);
    assert_eq!(run.outputs, control.outputs);
    assert!(!run.advice.is_empty(), "the replay covers fault advice");
    assert_eq!(run.advice, control.advice);
    assert!(
        run.advice.iter().all(|(_, line)| !line.contains("電池")),
        "battery notices stay off the console"
    );
    // The battery column shows the same values in both runs.
    assert_eq!(models, control_models);
    let mut stats = run.display.stats().clone();
    assert_eq!(stats.pushes, control.display.stats().pushes + 6);
    stats.pushes = control.display.stats().pushes;
    assert_eq!(&stats, control.display.stats());
}

#[test]
fn the_configured_threshold_applies_to_the_integrated_runtime() {
    let directory = TestDirectory::new().unwrap();
    let path = directory.0.join("config.toml");
    std::fs::write(&path, "[notice]\nbattery_low_percent = 17\n").unwrap();
    let (config, warning) = WatchConfig::read(Some(&path));
    assert!(warning.is_none());
    let display =
        TrackingDisplay::with_battery_low_percent(config.engine.notice.battery_low_percent);
    let (notices, _) = Run::new(display).replay(u64::MAX, true);
    assert_eq!(
        notices,
        [
            shown(40_000, "2001", 16, "", Channel::Desktop),
            shown(132_000, "2002", 16, "", Channel::Desktop),
            shown(142_000, "2003", 14, "", Channel::Desktop),
            shown(162_000, "2001", 16, "", Channel::Desktop),
        ]
    );
}

#[test]
fn outlet_names_never_contain_a_complete_serial_or_a_hub_number() {
    // The tail grows to the whole value when a shorter one would be ambiguous.
    let mut display = TrackingDisplay::new();
    let events = [(0, "0002"), (1, "SYNTHETIC_0002")]
        .into_iter()
        .flat_map(|(slot, serial)| {
            [
                Event::TrackerAdded {
                    tracker: TrackerKey(slot),
                    usb: false,
                },
                Event::SerialKnown {
                    tracker: TrackerKey(slot),
                    serial: Serial(serial.to_owned()),
                    hub_number: Some(HubNumber(8)),
                    firmware: None,
                },
            ]
        });
    display.apply(1, events.map(Output::Event));
    display.batteries[0] = Some(Battery {
        percent: 18,
        charging: None,
    });
    let notices = display.take_battery_notices();
    let [notice] = notices.as_slice() else {
        panic!("expected one battery notice");
    };
    assert_eq!(notice.serial, Some(Serial("0002".to_owned())));
    assert_eq!(
        notice_line(notice, 90).unwrap(),
        "トラッカーの電池が少なくなっています（残り18%）。充電してください。"
    );
}
