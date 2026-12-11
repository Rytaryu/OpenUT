use std::io::Cursor;
use std::num::NonZeroU32;
use std::time::Duration;

use crate::calib_flow::devices::{CalibrationDeviceState, CalibrationDevices};
use crate::run::pipeline::Pipeline;
use openut_space::{AxisMap, BodyRotation};

use openut_dongle::record::{RawReport, Record, RecordReader};
use openut_runtime::Output;

use super::{TrackingDisplay, input::TrackerEvents};

const RECORDING: &str =
    include_str!("../../../crates/openut-runtime/tests/fixtures/k4-host-wifi/dongle.jsonl");
const HOST_SERIAL: &str = "synthetic-host-1001";
const CLIENT_SERIAL: &str = "synthetic-client-1002";

fn recording() -> impl Iterator<Item = RawReport> {
    let mut reader = RecordReader::new(Cursor::new(RECORDING)).expect("synthetic recording header");
    std::iter::from_fn(
        move || match reader.read_record().expect("synthetic recording row") {
            Some(Record::Input(report)) => Some(report),
            None => None,
            Some(_) => panic!("expected a synthetic input report"),
        },
    )
}

fn serial_report(identity: &RawReport, at_ms: u64, serial: &str) -> RawReport {
    let text = format!("NADS{serial}");
    let mut bytes = identity.bytes[..11].to_vec();
    bytes.push(u8::try_from(text.len()).expect("short synthetic identity"));
    bytes.extend_from_slice(text.as_bytes());
    RawReport {
        mono_us: at_ms * 1000,
        wall_ms: i64::try_from(at_ms).expect("synthetic wall clock"),
        bytes,
    }
}

struct Replay {
    pipeline: Pipeline,
    input: TrackerEvents,
    display: TrackingDisplay,
}

impl Replay {
    fn new() -> Self {
        let mut replay = Self {
            pipeline: Pipeline::new(
                NonZeroU32::new(17).unwrap(),
                0,
                AxisMap::IDENTITY,
                BodyRotation::IDENTITY,
            )
            .with_identify_wait_ms(0),
            input: TrackerEvents::new(),
            display: TrackingDisplay::new(),
        };
        replay.input.enable_pairing();
        let outputs = replay.input.start(0);
        replay.apply(0, outputs);
        replay.input.set_pairing_allowed(0, Ok(()));
        replay
    }

    fn report(&mut self, report: &RawReport) -> Vec<String> {
        self.pipeline.report(report, report.mono_us);
        let outputs = self.input.report(report);
        self.apply(report.mono_us / 1000, outputs)
    }

    fn advance_to(&mut self, at_ms: u64) -> Vec<String> {
        self.pipeline.advance_to(at_ms * 1_000);
        let outputs = self.input.advance_to(at_ms);
        self.apply(at_ms, outputs)
    }

    fn apply(&mut self, at_ms: u64, outputs: Vec<Output>) -> Vec<String> {
        let notices = self.display.apply(at_ms, outputs);
        let model = self.display.model();
        let debug = format!("{model:?}");
        for private_value in [HOST_SERIAL, CLIENT_SERIAL] {
            assert!(
                !debug.contains(private_value),
                "display debug exposed a fixture serial"
            );
        }
        for line in notices.iter().chain(&self.display.lines()) {
            let lowercase = line.to_ascii_lowercase();
            for private_value in [
                HOST_SERIAL,
                CLIENT_SERIAL,
                "test-network",
                "test-password",
                "a2:00:00:00:01",
                "a1:00:00:00:02",
                "a200000001",
                "a100000002",
            ] {
                assert!(!lowercase.contains(private_value), "exposed private data");
            }
        }
        notices
    }

    fn cards(&self, at_ms: u64) -> CalibrationDevices {
        CalibrationDevices::build(
            &[],
            &self.display.calibration_rows(&self.input.pairing_view()),
            &self.pipeline.calibration_devices(),
            Duration::from_millis(at_ms),
        )
    }

    fn assert_row(&self, tail: &str, state: &str, host: bool) {
        let lines = self.display.lines();
        let row = lines
            .iter()
            .find(|line| line.contains(tail))
            .expect("tracker row");
        assert!(row.contains("VIVE Ultimate Tracker"));
        assert!(row.contains(state));
        assert_eq!(row.contains('★'), host);
        assert!(!row.contains("Tracker 1") && !row.contains("Tracker 2"));
    }
}

#[test]
fn recorded_trackers_move_from_waiting_to_syncing_and_connected() {
    let mut replay = Replay::new();
    let waiting = replay.display.lines().join("\n");
    assert!(waiting.contains("待機中"));
    assert!(!waiting.contains("トラッカーの電源を入れ直し"));
    assert!(!waiting.contains("新規ペアリング"));

    for mut report in recording() {
        let at_ms = report.mono_us / 1000;
        match at_ms {
            40 => {
                replay.report(&serial_report(&report, 30, HOST_SERIAL));
                replay.assert_row("1001", "同期中", false);
            }
            1100 => {
                replay.advance_to(1040);
                replay.assert_row("1001", "同期中", false);
                replay.advance_to(1041);
                replay.assert_row("1001", "同期中", true);
            }
            1250 => {
                replay.report(&serial_report(&report, 1220, CLIENT_SERIAL));
                replay.assert_row("1002", "同期中", false);
            }
            1600 => {
                replay.advance_to(1599);
                replay.assert_row("1002", "同期中", false);
                assert_eq!(report.bytes[9], 0x10);
                // This pose comes from the client independently of its payload counter.
                report.bytes[12] = 255;
            }
            _ => {}
        }
        replay.report(&report);
    }

    replay.assert_row("1001", "同期中", true);
    replay.assert_row("1002", "接続済み", false);
    assert!(!replay.display.lines().join("\n").contains("待機中"));
}

#[test]
fn a_missing_host_wifi_report_gives_host_only_advice_after_the_restart_deadline() {
    let mut replay = Replay::new();
    let mut reports = recording();
    replay.report(&reports.next().expect("host pairing"));
    let identity = reports.next().expect("host identity completion");
    replay.report(&serial_report(&identity, 30, HOST_SERIAL));
    replay.report(&identity);

    let advice = "の電源だけを入れ直してください";
    for at_ms in [1041, 9040, 9041, 12040] {
        assert!(!replay.advance_to(at_ms).join("\n").contains(advice));
    }
    let notice = replay.advance_to(12041).join("\n");
    assert!(notice.contains("トラッキングが始まりません"));
    assert!(notice.contains("1001"));
    assert!(notice.contains(advice));
    assert!(!replay.advance_to(12042).join("\n").contains(advice));
}

#[test]
fn dashboard_rows_replay_the_main_roster_order_states_and_private_identity() {
    use openut_core::display::UserState;
    use openut_core::event::{Event, PoseStatus};
    use openut_core::state::Connection;
    use openut_core::tracker::TrackerKey;

    let mut replay = Replay::new();
    let reports: Vec<_> = recording().collect();
    let host_identity = &reports[1];
    let mut host_pose = reports.last().unwrap().clone();
    host_pose.bytes[..9].copy_from_slice(&host_identity.bytes[..9]);
    host_pose.mono_us = 50_000;
    host_pose.wall_ms = 50;
    for report in &reports {
        match report.mono_us / 1_000 {
            40 => {
                replay.report(&serial_report(report, 30, HOST_SERIAL));
            }
            1250 => {
                replay.report(&serial_report(report, 1220, CLIENT_SERIAL));
            }
            _ => {}
        }
        replay.report(report);
        if report.mono_us == 40_000 {
            replay.report(&host_pose);
        }
    }
    host_pose.mono_us = 1_700_000;
    host_pose.wall_ms = 1_700;
    replay.report(&host_pose);
    let rows = replay
        .display
        .calibration_rows(&replay.input.pairing_view());
    let model = replay.display.model();
    assert_eq!(rows.len(), model.devices.len());
    assert_eq!(
        rows.iter()
            .map(|row| row.serial.clone())
            .collect::<Vec<_>>(),
        model
            .devices
            .iter()
            .map(|row| row.serial.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        rows.iter().map(|row| row.slot).collect::<Vec<_>>(),
        [Some(1), Some(2)]
    );
    assert!(rows.iter().all(|row| row.state == Some(UserState::Ok)));
    let cards = replay.cards(1_700);
    assert_eq!(
        cards
            .trackers
            .iter()
            .flatten()
            .map(|card| card.id)
            .collect::<Vec<_>>(),
        [Some(1), Some(0)]
    );
    assert!(
        cards
            .trackers
            .iter()
            .flatten()
            .all(|card| card.state == CalibrationDeviceState::Tracking)
    );

    replay.apply(
        1_701,
        vec![Output::Event(Event::ClientWifiFailed {
            tracker: TrackerKey(1),
        })],
    );
    assert_eq!(
        replay
            .display
            .calibration_rows(&replay.input.pairing_view())[0]
            .state,
        Some(UserState::Fault)
    );
    assert_eq!(
        replay.cards(1_701).trackers[0].unwrap().state,
        CalibrationDeviceState::Fault
    );
    let mut runtime = replay.input.connection_runtime_view();
    runtime.identify_stalled[2] = true;
    replay.display.update_connection_runtime(runtime);
    assert_eq!(
        replay
            .display
            .calibration_rows(&replay.input.pairing_view())[1]
            .state,
        Some(UserState::Waiting)
    );
    assert_eq!(
        replay.cards(1_701).trackers[1].unwrap().state,
        CalibrationDeviceState::Waiting
    );

    replay.apply(
        32_000,
        vec![Output::Event(Event::Pose {
            tracker: TrackerKey(1),
            status: PoseStatus::Ok,
        })],
    );
    replay.apply(
        33_000,
        vec![Output::Event(Event::TrackerRemoved {
            tracker: TrackerKey(1),
            usb: false,
        })],
    );
    replay.advance_to(38_001);
    let raw = replay.display.model();
    let removed = raw
        .devices
        .iter()
        .find(|row| {
            row.serial
                .as_ref()
                .is_some_and(|serial| serial.0 == CLIENT_SERIAL)
        })
        .unwrap();
    assert_eq!(removed.connection, Connection::Disconnected);
    assert_eq!(removed.state, Some(UserState::Fault));
    let rows = replay
        .display
        .calibration_rows(&replay.input.pairing_view());
    assert_eq!(
        rows.len(),
        1,
        "unregistered removed history is hidden by the actual main projection"
    );
    assert_eq!(rows[0].serial.as_ref().unwrap().0, HOST_SERIAL);
    assert_eq!(
        replay
            .cards(38_001)
            .trackers
            .iter()
            .flatten()
            .map(|card| card.id)
            .collect::<Vec<_>>(),
        [Some(0)]
    );
    let debug = format!("{:?}", replay.cards(38_001));
    for private_value in [
        HOST_SERIAL,
        CLIENT_SERIAL,
        "test-network",
        "test-password",
        "a200000001",
        "a100000002",
    ] {
        assert!(!debug.contains(private_value));
    }
}
