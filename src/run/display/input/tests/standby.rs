//! NH-4: the status notice changes the UI, never the device-control sequence.

use openut_core::display::Overall;
use openut_core::engine::{Engine, EngineConfig};
use openut_core::rules::RuleId;
use openut_core::state::Connection;
use openut_runtime::{SendKind, SlotPhase};

use super::*;

struct Replay {
    adapter: TrackerEvents,
    display: TrackingDisplay,
    trace: Vec<Output>,
    advice: Vec<String>,
    app_log: Vec<String>,
}

impl Replay {
    fn tracking(r5_enabled: bool) -> Self {
        Self::tracking_with_pairing(r5_enabled, false)
    }

    fn tracking_with_pairing(r5_enabled: bool, pairing: bool) -> Self {
        let mut adapter = TrackerEvents::new();
        if pairing {
            adapter.enable_pairing();
        }
        let mut display = TrackingDisplay::new();
        let mut config = EngineConfig::default();
        config.rules.r5.enabled = r5_enabled;
        config.rules.r5.wait_s = 1;
        display.engine = Engine::new(config);
        let trace = adapter.start(0);
        display.apply(0, trace.iter().cloned());
        let mut replay = Self {
            adapter,
            display,
            trace,
            advice: Vec::new(),
            app_log: Vec::new(),
        };
        for slot in 0..3 {
            replay.report(pair(10, slot, slot + 1, false));
        }
        for slot in 0..3 {
            replay.report(text(20, slot, slot + 1, serial(slot).as_bytes()));
        }
        for slot in 0..3 {
            replay.report(text(21, slot, slot + 1, b"NAV11.2.3"));
        }
        replay.report(text(22, 0, 1, b"WHABCDEFGHIJKLMNO,test-pass,5975"));
        for slot in 0..3 {
            replay.report(text(30, slot, slot + 1, b"NAZZ"));
        }
        replay.advance(1_031);
        for slot in [1, 2] {
            replay.report(text(1_100, slot, slot + 1, b"WS"));
            replay.report(text(1_200, slot, slot + 1, b"WC1"));
            replay.report(text(1_210, slot, slot + 1, b"MS0,6"));
        }
        for slot in 0..3 {
            replay.report(pose(1_300, slot, slot + 1, 1, 2));
        }
        assert_eq!(replay.adapter.runtime.snapshot().host, Slot::new(0));
        assert_eq!(
            replay.adapter.runtime.snapshot().slots[1],
            SlotPhase::Tracking
        );
        assert_eq!(replay.display.stats().pushes, 0);
        replay.advice.clear();
        replay
    }

    fn apply(&mut self, at_ms: u64, output: Vec<Output>) {
        crate::run::record_runtime_logs(&output, |line| self.app_log.push(line.to_string()));
        self.display
            .update_connection_runtime(self.adapter.connection_runtime_view());
        self.display.update_batteries(&self.adapter);
        self.advice
            .extend(self.display.apply(at_ms, output.iter().cloned()));
        self.trace.extend(output);
    }

    fn report(&mut self, report: RawReport) -> Vec<Output> {
        let output = self.adapter.report(&report);
        self.apply(report.mono_us / 1_000, output.clone());
        output
    }

    fn advance(&mut self, at_ms: u64) {
        let output = self.adapter.advance_to(at_ms);
        self.apply(at_ms, output);
    }

    fn standby(&self, slot: u8) -> bool {
        self.display
            .snapshot()
            .devices
            .iter()
            .find(|row| row.key == Some(TrackerKey(u16::from(slot))))
            .is_some_and(|row| row.standby)
    }
}

fn serial(slot: u8) -> String {
    format!("NADSST-SYNTHETIC-100{slot}")
}

fn sends(output: &[Output]) -> Vec<(u8, SendKind)> {
    output
        .iter()
        .filter_map(|output| match output {
            Output::Send(send) => Some((send.target.slot.number(), send.kind)),
            _ => None,
        })
        .collect()
}

fn standby_count(output: &[Output], slot: u8) -> usize {
    output
        .iter()
        .filter(|output| {
            matches!(output,
                Output::Event(Event::Standby { tracker }) if *tracker == TrackerKey(u16::from(slot))
            )
        })
        .count()
}

fn published(
    model: openut_core::display::DisplayModel,
    pairing: openut_runtime::pairing::PairingView,
) -> openut_core::display::DisplayModel {
    use crate::hub_camera_rate::{CameraRate, Source};
    use crate::run::frequency::FrequencySettings;
    use crate::run::pairing_io::{channel, publish_display};

    let (ui, runtime) = channel(FrequencySettings::new(
        None,
        CameraRate::Hz60,
        Source::Default,
    ));
    publish_display(&runtime, model, pairing, true);
    ui.snapshot().unwrap().display
}

fn matching_published(
    display: &TrackingDisplay,
    pairing: openut_runtime::pairing::PairingView,
) -> openut_core::display::DisplayModel {
    let rows = display.calibration_rows(&pairing);
    let model = published(display.model(), pairing);
    assert_eq!(rows.len(), model.devices.len());
    for (row, device) in rows.iter().zip(&model.devices) {
        assert_eq!(row.serial, device.serial);
        assert_eq!(row.connection, device.connection);
        assert_eq!(row.standby, device.standby);
        assert_eq!(row.state, device.state);
    }
    model
}

#[test]
fn published_disconnected_standby_rows_do_not_need_an_identity_or_an_unpair_action() {
    for identified in [false, true] {
        for standby in [false, true] {
            let mut display = TrackingDisplay::new();
            display.apply(
                0,
                [Output::Event(Event::TrackerAdded {
                    tracker: TrackerKey(1),
                    usb: false,
                })],
            );
            if identified {
                display.apply(
                    1,
                    [Output::Event(Event::SerialKnown {
                        tracker: TrackerKey(1),
                        serial: openut_core::tracker::Serial("ST-SYNTHETIC-1001".to_owned()),
                        hub_number: None,
                        firmware: None,
                    })],
                );
            }
            if standby {
                display.apply(
                    2,
                    [Output::Event(Event::Standby {
                        tracker: TrackerKey(1),
                    })],
                );
            }
            display.apply(
                3,
                [Output::Event(Event::TrackerRemoved {
                    tracker: TrackerKey(1),
                    usb: false,
                })],
            );
            let pairing = openut_runtime::pairing::Pairing::new(Default::default()).view();
            assert!(
                pairing
                    .row_unpair_action(&openut_core::tracker::Serial(
                        "ST-SYNTHETIC-1001".to_owned()
                    ))
                    .is_none()
            );
            let model = matching_published(&display, pairing);
            assert_eq!(model.devices.len(), usize::from(standby));
            if standby {
                assert!(model.devices[0].standby);
                assert_eq!(model.devices[0].connection, Connection::Disconnected);
                assert!(model.devices[0].battery.is_none());
            }
        }
    }
}

fn observed_replay(step_ms: Option<u64>, pairing: bool) -> (Vec<Output>, Vec<String>) {
    let mut replay = Replay::tracking_with_pairing(false, pairing);
    let mut advanced = 1_300;
    for line in include_str!("../../../../../tests/fixtures/dongle/standby-fast-power-off.csv")
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
    {
        let fields: Vec<_> = line.splitn(5, ',').collect();
        let at_ms: u64 = fields[0].parse().unwrap();
        if let Some(step) = step_ms {
            while advanced + step < at_ms {
                advanced += step;
                replay.advance(advanced);
            }
        }
        let slot = fields[2].parse().unwrap();
        let identity = fields[3].parse().unwrap();
        match fields[1] {
            "text" => {
                replay.report(text(at_ms, slot, identity, fields[4].as_bytes()));
            }
            "pair" => {
                replay.report(pair(at_ms, slot, identity, fields[4] == "1"));
            }
            "pose" => {
                replay.report(pose(at_ms, slot, identity, 2, fields[4].parse().unwrap()));
            }
            "tick" => replay.advance(at_ms),
            _ => panic!("unsupported synthetic fixture row"),
        }
        advanced = at_ms;
        if [1_059_444, 1_059_476, 1_059_484, 1_060_000, 1_119_603].contains(&at_ms) {
            let model = matching_published(&replay.display, replay.adapter.pairing_view());
            if at_ms < 1_119_603 {
                let row = model
                    .devices
                    .iter()
                    .find(|row| {
                        row.serial
                            .as_ref()
                            .is_some_and(|serial| serial.0 == "ST-SYNTHETIC-1001")
                    })
                    .expect("the standby tracker must remain in the actual UI snapshot");
                assert!(row.standby);
                if [1_059_484, 1_060_000].contains(&at_ms) {
                    assert_eq!(row.connection, Connection::Disconnected);
                    assert!(row.battery.is_none());
                }
            } else {
                // A new connection clears standby before its identity arrives.
                assert!(model.devices.iter().all(|row| !row.standby));
            }
            assert_eq!(model.devices.len(), 3);
            assert_eq!(
                model
                    .devices
                    .iter()
                    .filter(|row| row.connection != Connection::Disconnected)
                    .count(),
                if !(1_059_484..1_119_603).contains(&at_ms) {
                    3
                } else {
                    2
                }
            );
        }
    }
    assert!(!replay.standby(1));
    assert_eq!(standby_count(&replay.trace, 1), 1);
    let standby_logs: Vec<_> = replay
        .app_log
        .iter()
        .filter(|line| line.contains("スタンバイ"))
        .collect();
    assert_eq!(standby_logs.len(), 1);
    assert!(standby_logs[0].starts_with("1059444 ms 枠 1"));
    assert!(
        standby_logs[0].ends_with("長いあいだ位置を見失ったため、トラッカーがスタンバイに入ります")
    );
    for line in &replay.app_log {
        for private in ["ST-SYNTHETIC", "ABCDEFGHIJKLMNO", "test-pass", "p83:"] {
            assert!(!line.contains(private));
        }
    }
    assert_eq!(replay.display.stats().pushes, 0);
    assert!(replay.advice.is_empty());
    assert!(
        replay
            .display
            .model()
            .faults
            .iter()
            .all(|fault| !matches!(fault.rule, RuleId::R4 | RuleId::R5))
    );
    (replay.trace, replay.app_log)
}

#[test]
fn observed_32_ms_power_off_and_8_ms_cut_keep_the_published_row_until_reconnection() {
    for pairing in [false, true] {
        assert_eq!(
            observed_replay(None, pairing),
            observed_replay(Some(1_000), pairing)
        );
    }
}

#[test]
fn client_standby_is_once_per_connection_retained_after_cut_and_cleared_on_reconnect() {
    for r5_enabled in [false, true] {
        let mut replay = Replay::tracking(r5_enabled);
        replay.report(pose(2_000, 1, 2, 2, 3));
        let notice = replay.report(text(2_100, 1, 2, b"p83:0:11"));
        assert_eq!(standby_count(&notice, 1), 1);
        assert!(sends(&notice).is_empty());
        assert!(replay.standby(1));
        let repeated = replay.report(text(2_150, 1, 2, b"p83:0:11"));
        assert_eq!(standby_count(&repeated, 1), 0);
        assert!(sends(&repeated).is_empty());
        replay.report(text(2_350, 1, 2, b"APF"));
        replay.report(pair(2_400, 1, 2, true));
        assert!(replay.standby(1));
        replay.advance(10_000);
        assert!(replay.standby(1));
        assert_eq!(standby_count(&replay.trace, 1), 1);
        assert_eq!(replay.display.stats().pushes, 0);
        assert!(
            replay
                .display
                .model()
                .faults
                .iter()
                .all(|fault| !matches!(fault.rule, RuleId::R4 | RuleId::R5))
        );
        assert!(replay.advice.is_empty());
        assert_eq!(replay.display.model().overall, Overall::Ok);
        replay.report(pair(10_100, 1, 2, false));
        assert!(!replay.standby(1));
        replay.report(text(10_120, 1, 2, b"p83:0:11"));
        assert_eq!(standby_count(&replay.trace, 1), 2);
    }
}

#[test]
fn a_standby_status_does_not_change_apf_or_disconnect_command_outputs() {
    let mut standby = Replay::tracking(false);
    let mut ordinary = Replay::tracking(false);
    assert!(sends(&standby.report(text(2_100, 1, 2, b"p83:0:11"))).is_empty());
    for report in [text(2_132, 1, 2, b"APF"), pair(2_140, 1, 2, true)] {
        assert_eq!(
            sends(&standby.report(report.clone())),
            sends(&ordinary.report(report))
        );
    }
    assert_eq!(standby.adapter.current(), ordinary.adapter.current());
    assert_eq!(standby.adapter.runtime.snapshot().host, Slot::new(0));
    let model = matching_published(&standby.display, standby.adapter.pairing_view());
    assert_eq!(model.devices.len(), 3);
    assert_eq!(model.devices.iter().filter(|row| row.standby).count(), 1);
    assert_eq!(
        ordinary.display.model().devices.len(),
        3,
        "raw history keeps the departed identity"
    );
    let model = matching_published(&ordinary.display, ordinary.adapter.pairing_view());
    assert_eq!(model.devices.len(), 2);
    assert_eq!(
        ordinary
            .display
            .calibration_rows(&ordinary.adapter.pairing_view())
            .iter()
            .map(|row| row.slot)
            .collect::<Vec<_>>(),
        [Some(0), Some(2)]
    );
    assert!(
        model
            .devices
            .iter()
            .all(|row| !row.standby && row.connection == Connection::Dongle)
    );
}

#[test]
fn host_standby_does_not_promote_a_client_until_the_ordinary_departure_notice() {
    let mut replay = Replay::tracking(false);
    let notice = replay.report(text(2_100, 0, 1, b"p83:0:11"));
    assert!(sends(&notice).is_empty());
    assert_eq!(standby_count(&notice, 0), 1);
    assert_eq!(replay.adapter.runtime.snapshot().host, Slot::new(0));
    assert_eq!(
        sends(&replay.report(text(2_350, 0, 1, b"APF"))),
        [
            (1, SendKind::Fw2),
            (1, SendKind::StartHost),
            (1, SendKind::DisableAutoSleep)
        ]
    );
    assert_eq!(replay.adapter.runtime.snapshot().host, Slot::new(1));
    assert_eq!(
        sends(&replay.report(text(2_610, 1, 2, b"WHABCDEFGHIJKLMNO,test-pass,5975"))),
        [
            (2, SendKind::Fw2),
            (2, SendKind::WifiHandover),
            (2, SendKind::WifiCountry),
            (2, SendKind::ShareWifi),
            (2, SendKind::Fw1)
        ]
    );
}

#[test]
fn other_tracker_status_does_not_identify_the_sender_as_host_or_expose_the_subject_number() {
    let mut adapter = TrackerEvents::new();
    adapter.start(0);
    adapter.report(&pose(1, 2, 3, 1, 2));
    for body in [
        b"p83:987:11".as_slice(),
        b"p83:987:0",
        b"p83:987:8",
        b"p83:987:555",
    ] {
        let output = adapter.report(&text(100, 2, 3, body));
        assert!(sends(&output).is_empty());
        assert!(events(&output).is_empty());
        assert!(!format!("{output:?}").contains("987"));
        for output in &output {
            if let Output::Log(log) = output {
                assert!(!log.to_string().contains("987"));
                assert!(!log.to_string().contains("555"));
            }
        }
    }
    assert_eq!(adapter.runtime.snapshot().host, None);
    assert_eq!(adapter.runtime.snapshot().slots[2], SlotPhase::Attached);
}

#[test]
fn own_loss_and_recovery_status_only_log_without_replacing_pose_tracking_state() {
    let mut replay = Replay::tracking(false);
    for body in [b"p83:0:0".as_slice(), b"p83:0:8", b"p83:0:555"] {
        let before = replay.adapter.runtime.snapshot();
        let output = replay.report(text(2_100, 1, 2, body));
        assert!(events(&output).is_empty());
        assert!(sends(&output).is_empty());
        assert_eq!(replay.adapter.runtime.snapshot(), before);
        assert!(!replay.standby(1));
    }
}

#[test]
fn the_same_serial_on_another_connection_clears_the_old_standby_row() {
    let mut replay = Replay::tracking(false);
    replay.report(text(2_100, 1, 2, b"p83:0:11"));
    replay.report(pair(2_200, 1, 2, true));
    assert!(replay.standby(1));
    replay.report(pair(2_300, 3, 4, false));
    replay.report(text(2_320, 3, 4, serial(1).as_bytes()));
    assert!(!replay.display.model().devices.iter().any(|row| row.standby));
    let model = matching_published(&replay.display, replay.adapter.pairing_view());
    assert!(model.devices.iter().all(|row| !row.standby));
    assert_eq!(
        model
            .devices
            .iter()
            .filter(|row| row
                .serial
                .as_ref()
                .is_some_and(|serial| serial.0 == "ST-SYNTHETIC-1001"))
            .count(),
        1
    );
    assert_eq!(replay.display.stats().pushes, 0);
}

fn saved_replay(fine_clock: bool) -> (Vec<Output>, Vec<String>) {
    let mut replay = Replay::tracking(true);
    let mut next_tick = 1_400;
    let mut standby_before_reconnect = false;
    for line in include_str!("../../../../../tests/fixtures/dongle/nh4-standby.csv")
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
    {
        let fields: Vec<_> = line.splitn(5, ',').collect();
        let at_ms: u64 = fields[0].parse().unwrap();
        if fine_clock {
            while next_tick < at_ms {
                replay.advance(next_tick);
                next_tick += 100;
            }
        }
        let slot = fields[2].parse().unwrap();
        let identity = fields[3].parse().unwrap();
        match fields[1] {
            "text" => {
                replay.report(text(at_ms, slot, identity, fields[4].as_bytes()));
            }
            "pair" => {
                replay.report(pair(at_ms, slot, identity, fields[4] == "1"));
            }
            "pose" => {
                replay.report(pose(at_ms, slot, identity, 2, fields[4].parse().unwrap()));
            }
            "tick" => replay.advance(at_ms),
            _ => panic!("unsupported synthetic fixture row"),
        }
        if at_ms == 4_000 {
            standby_before_reconnect = replay.standby(1);
            assert!(replay.advice.is_empty());
        }
    }
    assert!(standby_before_reconnect);
    assert!(!replay.standby(1));
    assert_eq!(standby_count(&replay.trace, 1), 1);
    assert_eq!(replay.display.stats().pushes, 0);
    assert!(
        replay
            .display
            .model()
            .faults
            .iter()
            .all(|fault| fault.rule != RuleId::R4)
    );
    (replay.trace, replay.advice)
}

#[test]
fn saved_status_apf_disconnect_and_reconnect_replay_is_independent_of_clock_cadence() {
    assert_eq!(saved_replay(false), saved_replay(true));
}
