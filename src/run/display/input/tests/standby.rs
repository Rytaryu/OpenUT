//! NH-4: the status notice changes the UI, never the device-control sequence.

use openut_core::display::Overall;
use openut_core::engine::{Engine, EngineConfig};
use openut_core::notice::Notice;
use openut_core::rules::RuleId;
use openut_core::state::Connection;
use openut_runtime::{SendKind, SlotPhase};

use super::*;
use crate::config::NotifyConfig;
use crate::notify::{NoticeSink, notice_line};
use crate::run::battery_notice::{deliver, standby_notices_allowed};
use crate::steamvr::client::ClientState;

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
        let mut display = TrackingDisplay::new();
        let mut config = EngineConfig::default();
        config.rules.r5.enabled = r5_enabled;
        config.rules.r5.wait_s = 1;
        display.engine = Engine::new(config);
        Self::tracking_with_display(display, pairing)
    }

    fn tracking_with_display(mut display: TrackingDisplay, pairing: bool) -> Self {
        let mut adapter = TrackerEvents::new();
        if pairing {
            adapter.enable_pairing();
        }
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

    fn step(&mut self, at_ms: u64, report: Option<RawReport>) {
        match report {
            Some(report) => {
                self.report(report);
            }
            None => self.advance(at_ms),
        }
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

const FAST_POWER_OFF: &str =
    include_str!("../../../../../tests/fixtures/dongle/standby-fast-power-off.csv");
const SAVED: &str = include_str!("../../../../../tests/fixtures/dongle/nh4-standby.csv");

/// The rows of a fixture. A row without a report only moves the clock.
fn rows(fixture: &str) -> impl Iterator<Item = (u64, Option<RawReport>)> {
    fixture
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .map(|line| {
            let fields: Vec<_> = line.splitn(5, ',').collect();
            let at_ms = fields[0].parse().unwrap();
            let slot = fields[2].parse().unwrap();
            let identity = fields[3].parse().unwrap();
            let report = match fields[1] {
                "text" => Some(text(at_ms, slot, identity, fields[4].as_bytes())),
                "pair" => Some(pair(at_ms, slot, identity, fields[4] == "1")),
                "pose" => Some(pose(at_ms, slot, identity, 2, fields[4].parse().unwrap())),
                "tick" => None,
                _ => panic!("unsupported synthetic fixture row"),
            };
            (at_ms, report)
        })
}

fn observed_replay(step_ms: Option<u64>, pairing: bool) -> (Vec<Output>, Vec<String>) {
    let mut replay = Replay::tracking_with_pairing(false, pairing);
    let mut advanced = 1_300;
    for (at_ms, report) in rows(FAST_POWER_OFF) {
        if let Some(step) = step_ms {
            while advanced + step < at_ms {
                advanced += step;
                replay.advance(advanced);
            }
        }
        replay.step(at_ms, report);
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
    for (at_ms, report) in rows(SAVED) {
        if fine_clock {
            while next_tick < at_ms {
                replay.advance(next_tick);
                next_tick += 100;
            }
        }
        replay.step(at_ms, report);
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

/// Follows the order of the runtime loop from a report to the two outlets.
struct NoticeRun {
    replay: Replay,
    now_ms: u64,
    switches: NotifyConfig,
    vr: ClientState,
    creating_map: bool,
    shown: Vec<(u64, String)>,
    log: Vec<String>,
}

struct Outlet<'a>(&'a mut Vec<String>);

impl NoticeSink for Outlet<'_> {
    fn push(&mut self, notice: &Notice) -> std::io::Result<()> {
        self.0.extend(notice_line(notice, 90));
        Ok(())
    }
}

impl NoticeRun {
    fn new() -> Self {
        Self {
            // The synthetic poses report an empty battery, which is not the subject here.
            replay: Replay::tracking_with_display(TrackingDisplay::with_notices(0, 10), false),
            now_ms: 1_300,
            switches: NotifyConfig {
                steamvr: true,
                desktop: true,
            },
            vr: ClientState {
                connected: true,
                hmd_worn: Some(true),
                ..ClientState::default()
            },
            creating_map: false,
            shown: Vec::new(),
            log: Vec::new(),
        }
    }

    fn step(&mut self, at_ms: u64, report: Option<RawReport>) {
        self.now_ms = at_ms;
        let display = &mut self.replay.display;
        display.set_steamvr_running(self.vr.connected);
        display.set_standby_notices(standby_notices_allowed(
            self.switches,
            Some(self.vr),
            self.creating_map,
        ));
        self.replay.step(at_ms, report);
        let Replay {
            adapter, display, ..
        } = &mut self.replay;
        for notice in display.take_outlet_notices() {
            let label = display.notice_label(&notice, adapter);
            let (mut vr, mut desktop) = (Vec::new(), Vec::new());
            let (line, result) = deliver(
                &notice,
                label,
                self.switches,
                Some(&mut Outlet(&mut vr)),
                &mut Outlet(&mut desktop),
            );
            result.unwrap();
            assert!(desktop.is_empty(), "no toast");
            self.shown.extend(vr.into_iter().map(|line| (at_ms, line)));
            self.log.push(line);
        }
    }

    fn until(&mut self, at_ms: u64) {
        while self.now_ms + 1_000 < at_ms {
            self.step(self.now_ms + 1_000, None);
        }
        self.step(at_ms, None);
    }

    fn text(&mut self, slot: u8, body: &[u8]) {
        let at_ms = self.now_ms + 1;
        self.step(at_ms, Some(text(at_ms, slot, slot + 1, body)));
    }

    fn cut(&mut self, slot: u8) {
        self.text(slot, b"APF");
        let at_ms = self.now_ms + 1;
        self.step(at_ms, Some(pair(at_ms, slot, slot + 1, true)));
    }
}

fn standby_notice(tail: &str) -> String {
    format!("トラッカー（…{tail}）の接続が切れました。電源ボタンを押して、電源を入れてください。")
}

#[test]
fn a_recorded_long_loss_is_announced_once_when_the_tracker_goes_off() {
    let mut run = NoticeRun::new();
    for (at_ms, report) in rows(FAST_POWER_OFF) {
        // These steps pass 720 s and 899 s of the loss without a notice.
        while run.now_ms + 1_000 < at_ms {
            run.step(run.now_ms + 1_000, None);
            assert_eq!(run.shown.is_empty(), run.now_ms < 1_059_444);
        }
        run.step(at_ms, report);
    }
    let first = (1_059_444, standby_notice("1001"));
    assert_eq!(run.shown, std::slice::from_ref(&first));
    assert_eq!(run.log, ["スタンバイの通知: トラッカー B　出し先 VR"]);

    // The tracker was switched on again, and goes off once more.
    run.until(2_100_000);
    run.text(1, b"p83:0:11");
    run.text(1, b"p83:0:11");
    run.cut(1);
    run.until(2_200_000);
    assert_eq!(run.shown, [first, (2_100_001, standby_notice("1001"))]);
    assert_eq!(run.log.len(), 2);
}

#[test]
fn a_power_off_and_the_status_of_another_tracker_are_not_announced() {
    let mut run = NoticeRun::new();
    for body in [
        b"p83:987:11".as_slice(),
        b"p83:987:0",
        b"p83:0:0",
        b"p83:0:8",
        b"p83:0:555",
    ] {
        run.text(0, body);
        run.text(1, body);
    }
    run.cut(1);
    run.until(60_000);
    assert!(run.shown.is_empty());
    assert!(run.log.is_empty());
}

#[test]
fn a_standby_outside_vr_is_neither_announced_then_nor_later() {
    let blocked: [fn(&mut NoticeRun); 5] = [
        |run| run.vr.hmd_worn = Some(false),
        |run| run.vr.hmd_worn = None,
        |run| run.vr.connected = false,
        |run| run.creating_map = true,
        |run| run.switches.steamvr = false,
    ];
    for block in blocked {
        let mut run = NoticeRun::new();
        let ready = (run.vr, run.creating_map, run.switches);
        block(&mut run);
        run.text(1, b"p83:0:11");
        run.cut(1);
        run.until(3_000);
        (run.vr, run.creating_map, run.switches) = ready;
        run.until(60_000);
        assert!(run.shown.is_empty());
        assert!(run.log.is_empty());
        // The main window still shows it.
        assert!(run.replay.standby(1));
        run.text(2, b"p83:0:11");
        assert_eq!(run.shown, [(60_001, standby_notice("1002"))]);
    }
}

#[test]
fn a_waiting_notice_keeps_the_name_of_the_tracker_that_went_off() {
    let mut run = NoticeRun::new();
    run.text(1, b"p83:0:11");
    run.cut(1);
    run.until(4_000);
    run.text(2, b"p83:0:11");
    run.cut(2);
    // The slot is empty while the notice waits for the first one.
    let slot = Slot::new(2).unwrap();
    assert!(run.replay.adapter.log_label(slot).is_none());
    run.until(12_000);
    assert_eq!(
        run.shown,
        [
            (1_301, standby_notice("1001")),
            (12_000, standby_notice("1002"))
        ]
    );
    assert_eq!(
        run.log,
        [
            "スタンバイの通知: トラッカー B　出し先 VR",
            "スタンバイの通知: トラッカー C　出し先 VR"
        ]
    );
}
