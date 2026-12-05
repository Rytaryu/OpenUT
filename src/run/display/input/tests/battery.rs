use std::io::Cursor;

use openut_core::event::Battery;
use openut_core::state::Connection;
use openut_dongle::record::{Record, RecordReader};

use super::{TrackerEvents, TrackingDisplay, pose};

const RECORDING: &str = include_str!("../../../../../tests/fixtures/dongle/run-battery.jsonl");

fn tracker(trial: bool) -> TrackerEvents {
    #[cfg(feature = "unverified-commands")]
    if trial {
        let mut tracker = TrackerEvents::trial();
        tracker.enable_pairing();
        return tracker;
    }
    assert!(!trial, "the default build only supports passive replay");
    TrackerEvents::new()
}

fn assert_battery(display: &TrackingDisplay, serial_tail: &str, percent: Option<u8>) {
    let model = display.model();
    let row = model
        .devices
        .iter()
        .find(|row| row.label.serial_tail.as_deref() == Some(serial_tail))
        .expect("synthetic tracker row");
    assert_eq!(
        row.battery,
        percent.map(|percent| Battery {
            percent,
            charging: None,
        })
    );
}

#[test]
fn recorded_battery_reports_follow_connections_without_notices_or_commands() {
    for trial in [false, true] {
        if trial && !cfg!(feature = "unverified-commands") {
            continue;
        }
        let mut tracker = tracker(trial);
        let mut control = self::tracker(trial);
        let mut display = TrackingDisplay::new();
        let mut control_display = TrackingDisplay::new();
        display.apply(0, tracker.start(0));
        control_display.apply(0, control.start(0));
        #[cfg(feature = "unverified-commands")]
        if trial {
            tracker.set_pairing_allowed(0, Ok(()));
            control.set_pairing_allowed(0, Ok(()));
        }
        let mut reader = RecordReader::new(Cursor::new(RECORDING)).expect("synthetic header");
        while let Some(record) = reader.read_record().expect("synthetic report") {
            let Record::Input(report) = record else {
                panic!("fixture contains input reports only");
            };
            let at_ms = report.mono_us / 1_000;
            let mut without_battery = report.clone();
            if without_battery.bytes.get(9) == Some(&0x10) {
                // Only the multiplexed battery/button byte differs. Every runtime
                // event, command and notice must remain identical to the control.
                without_battery.bytes[13] = 0x80;
            }
            let output = tracker.report(&report);
            let control_output = control.report(&without_battery);
            assert_eq!(output, control_output, "runtime outputs at {at_ms}");
            display.update_batteries(&tracker);
            let notices = display.apply(at_ms, output);
            let control_notices = control_display.apply(at_ms, control_output);
            assert_eq!(notices, control_notices, "notices at {at_ms}");
            assert_eq!(display.lines(), control_display.lines());
            // The row projection must not feed the engine's low-battery notices.
            assert!(
                display
                    .engine
                    .snapshot()
                    .devices
                    .iter()
                    .all(|row| row.battery.is_none())
            );
            for row in display.model().devices {
                if row.connection == Connection::Disconnected {
                    assert_eq!(row.battery, None, "disconnected row at {at_ms}");
                }
            }
            match at_ms {
                2 | 3 => assert_battery(&display, "1001", None),
                4 | 5 => assert_battery(&display, "1001", Some(98)),
                6 => assert_battery(&display, "1001", Some(84)),
                8 => assert_battery(&display, "1001", None),
                10..=13 => assert_battery(&display, "1002", None),
                14 => assert_battery(&display, "1002", Some(0)),
                15 => assert_battery(&display, "1002", Some(100)),
                16 => assert_battery(&display, "1002", None),
                17 => {
                    let model = display.model();
                    let inherited = model
                        .devices
                        .iter()
                        .find(|row| row.serial.is_none())
                        .unwrap();
                    assert_eq!(
                        inherited.battery,
                        Some(Battery {
                            percent: 94,
                            charging: None
                        })
                    );
                }
                18 | 19 => assert_battery(&display, "1003", Some(94)),
                20 | 21 => assert_battery(&display, "1003", None),
                22 => assert_battery(&display, "1003", Some(92)),
                24 | 25 => assert_battery(&display, "1004", None),
                26..=29 => assert_battery(&display, "1004", Some(88)),
                30 => assert_battery(&display, "1004", None),
                _ => {}
            }
        }
    }
}

#[test]
fn battery_reports_for_other_slots_and_invalid_bytes_do_not_clear_known_values() {
    let mut tracker = TrackerEvents::new();
    let mut display = TrackingDisplay::new();
    display.apply(0, tracker.start(0));
    for (at_ms, slot, raw) in [(1, 0, 49), (2, 4, 42), (3, 0, 0x33), (4, 4, 0x80)] {
        let mut report = pose(at_ms, slot, slot + 1, 250, 2);
        report.bytes[13] = raw;
        let output = tracker.report(&report);
        display.update_batteries(&tracker);
        display.apply(at_ms, output);
    }
    assert_eq!(
        tracker.batteries().map(|value| value.map(|b| b.percent)),
        [Some(98), None, None, None, Some(84)]
    );
    let batteries: Vec<_> = display
        .model()
        .devices
        .into_iter()
        .map(|row| row.battery.unwrap().percent)
        .collect();
    assert_eq!(batteries, [98, 84]);
}

#[cfg(feature = "unverified-commands")]
#[test]
fn a_replacement_battery_waits_for_its_rows_delayed_unpair_receipt() {
    use openut_runtime::{DropReason, SendOutcome};

    for outcome in [
        SendOutcome::Sent,
        SendOutcome::Failed,
        SendOutcome::Dropped(DropReason::SlotChanged),
    ] {
        delayed_unpair_receipt(outcome);
    }
}

#[cfg(feature = "unverified-commands")]
fn delayed_unpair_receipt(outcome: openut_runtime::SendOutcome) {
    use super::{pair, text};
    use openut_command::CommandId;
    use openut_runtime::Output;
    use openut_runtime::pairing::PairingInput;

    let mut tracker = tracker(true);
    let mut display = TrackingDisplay::new();
    display.apply(0, tracker.start(0));
    tracker.set_pairing_allowed(0, Ok(()));
    for report in [
        pair(1, 2, 1, false),
        text(2, 2, 1, b"NADSsynthetic-battery-old-1001"),
        battery_pose(3, 1, 49),
    ] {
        let output = tracker.report(&report);
        display.update_batteries(&tracker);
        display.apply(report.mono_us / 1_000, output);
    }
    assert_battery(&display, "1001", Some(98));
    let action = tracker
        .pairing_view()
        .trackers
        .into_iter()
        .find(|row| row.slot.number() == 2)
        .unwrap()
        .unpair_action()
        .unwrap();
    let send = tracker
        .pairing_input(10, PairingInput::Action(action))
        .into_iter()
        .find_map(|output| match output {
            Output::Send(send) if send.id() == CommandId::Dc03e => Some(send),
            _ => None,
        })
        .expect("synthetic unpair command");
    for report in [
        pair(11, 2, 1, true),
        pair(12, 2, 2, false),
        text(13, 2, 2, b"NADSsynthetic-battery-new-1002"),
        battery_pose(14, 2, 42),
    ] {
        let output = tracker.report(&report);
        assert!(
            !output
                .iter()
                .any(|output| matches!(output, Output::Event(_)))
        );
        display.update_batteries(&tracker);
        display.apply(report.mono_us / 1_000, output);
        assert_battery(&display, "1001", None);
        assert_eq!(display.model().devices.len(), 1);
    }
    let receipt = tracker.outcome(15, &send, outcome);
    display.update_batteries(&tracker);
    display.apply(15, receipt);
    assert_battery(&display, "1001", None);
    assert_battery(&display, "1002", Some(84));
    for report in [battery_pose(16, 1, 50), pair(17, 2, 1, true)] {
        let output = tracker.report(&report);
        display.update_batteries(&tracker);
        display.apply(report.mono_us / 1_000, output);
        assert_battery(&display, "1002", Some(84));
    }
    let output = tracker.set_pairing_allowed(
        18,
        Err(openut_runtime::pairing::PairingBlock::DongleMissing),
    );
    display.update_batteries(&tracker);
    display.apply(18, output);
    assert_battery(&display, "1002", None);
    assert!(tracker.batteries().iter().all(Option::is_none));
}

#[cfg(feature = "unverified-commands")]
fn battery_pose(at_ms: u64, identity: u8, raw: u8) -> openut_dongle::record::RawReport {
    let mut report = pose(at_ms, 2, identity, 240, 2);
    report.bytes[13] = raw;
    report
}
