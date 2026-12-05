//! NH-4: the status notice changes the UI, never the device-control sequence.

use openut_core::display::Overall;
use openut_core::engine::{Engine, EngineConfig};
use openut_core::rules::RuleId;
use openut_runtime::{SendKind, SlotPhase};

use super::*;

struct Replay {
    adapter: TrackerEvents,
    display: TrackingDisplay,
    trace: Vec<Output>,
    advice: Vec<String>,
}

impl Replay {
    fn tracking(r5_enabled: bool) -> Self {
        let mut adapter = TrackerEvents::new();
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
    for report in [text(2_350, 1, 2, b"APF"), pair(2_400, 1, 2, true)] {
        assert_eq!(
            sends(&standby.report(report.clone())),
            sends(&ordinary.report(report))
        );
    }
    assert_eq!(standby.adapter.current(), ordinary.adapter.current());
    assert_eq!(standby.adapter.runtime.snapshot().host, Slot::new(0));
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
