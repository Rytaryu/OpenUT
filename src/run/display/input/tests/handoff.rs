//! RH-1: replay the previous process and the first reports after a restart.

use openut_core::time::LogDate;
use openut_dongle::decode::TrackerAddress;

use crate::run::handoff::Candidates;
use crate::tracker_names::{TrackerNames, TrackerSerial};

use super::*;

const WRITTEN_AT: i64 = 1_000_000;

// RH-1 remains the explicit display-only fallback selected by this switch.
fn legacy_adapter(trial: bool) -> TrackerEvents {
    let config = Config {
        handoff_roles: false,
        ..Config::default()
    };
    if trial {
        TrackerEvents::trial_with_config(config)
    } else {
        TrackerEvents::with_config(config)
    }
}

fn serial(slot: u8) -> String {
    format!("RH-SYNTHETIC-100{slot}")
}

fn address(slot: u8, identity: u8) -> TrackerAddress {
    TrackerAddress::from_identifier([0xa0 | slot, 0, 0, 0, identity])
}

fn name_table() -> TrackerNames {
    let mut names = TrackerNames::default();
    for slot in 0..3 {
        names.observe_serial(
            address(slot, slot + 1),
            &TrackerSerial::new(&serial(slot)).unwrap(),
            LogDate::from_days_since_epoch(20_000).unwrap(),
            |_| Ok(()),
        );
    }
    names
}

fn previous_process() -> TrackerEvents {
    let mut previous = legacy_adapter(false);
    previous.start(0);
    for slot in 0..3 {
        previous.report(&pair(10, slot, slot + 1, false));
    }
    for slot in 0..3 {
        previous.report(&text(
            20,
            slot,
            slot + 1,
            format!("NADS{}", serial(slot)).as_bytes(),
        ));
    }
    for slot in 0..3 {
        previous.report(&text(21, slot, slot + 1, b"NAV11.2.3"));
    }
    previous.report(&text(22, 1, 2, b"WHsynthetic-network,synthetic-key,5975"));
    for slot in 0..3 {
        previous.report(&text(30, slot, slot + 1, b"NAZZ"));
    }
    previous.advance_to(1_031);
    assert_eq!(previous.runtime.snapshot().host, Slot::new(1));
    assert!(previous.runtime.snapshot().host_wifi_available);
    for slot in [0, 2] {
        previous.report(&text(1_100, slot, slot + 1, b"WS"));
        previous.report(&text(1_200, slot, slot + 1, b"WC1"));
    }
    for slot in 0..3 {
        previous.report(&pose(1_300, slot, slot + 1, 1, 2));
    }
    previous
}

fn handoff_bytes(names: &TrackerNames) -> Vec<u8> {
    let prepared = previous_process().prepare_handoff(1_500, names);
    assert_eq!(prepared.len(), 3);
    prepared.encode(WRITTEN_AT, 1).unwrap()
}

fn install(adapter: &mut TrackerEvents, bytes: &[u8], names: &TrackerNames) {
    adapter.install_handoff(Candidates::read(bytes, WRITTEN_AT + 1_500, Some(1), names).unwrap());
}

fn restarted(
    mut adapter: TrackerEvents,
    bytes: &[u8],
    names: &TrackerNames,
) -> (TrackerEvents, TrackingDisplay, Vec<Output>) {
    install(&mut adapter, bytes, names);
    let mut display = TrackingDisplay::new();
    let mut trace = adapter.start(0);
    display.apply(0, trace.iter().cloned());
    for slot in 0..3 {
        let output = adapter.report(&pose(800, slot, slot + 1, 1, 2));
        display.apply(800, output.iter().cloned());
        trace.extend(output);
    }
    display.update_batteries(&adapter);
    (adapter, display, trace)
}

fn assert_rows(display: &TrackingDisplay, excluded: &[u8], host: Option<u8>) {
    let model = display.model();
    let snapshot = display.snapshot();
    assert_eq!(model.devices.len(), 3);
    for slot in 0..3 {
        let row = snapshot
            .devices
            .iter()
            .find(|row| row.key == Some(TrackerKey(u16::from(slot))))
            .expect("every synthetic slot has one live display row");
        if excluded.contains(&slot) {
            assert!(row.serial.is_none());
            assert!(row.firmware.is_none());
            assert!(!row.host);
        } else {
            assert_eq!(
                row.serial.as_ref().map(|value| &value.0),
                Some(&serial(slot))
            );
            assert_eq!(row.firmware.as_deref(), Some("1.2.3"));
            assert_eq!(row.host, host == Some(slot));
            let shown = model
                .devices
                .iter()
                .find(|shown| shown.serial == row.serial)
                .expect("the typed UI model includes the live identity");
            assert_eq!(shown.firmware, row.firmware);
            assert_eq!(shown.host, row.host);
        }
    }
    assert_eq!(
        model
            .devices
            .iter()
            .filter(|row| row.serial.is_none())
            .count(),
        excluded.len()
    );
}

fn assert_no_control(trace: &[Output], adapter: &TrackerEvents) {
    assert!(!trace.iter().any(|output| matches!(output, Output::Send(_))));
    assert!(
        !trace
            .iter()
            .any(|output| matches!(output, Output::Event(Event::HostAssigned { .. })))
    );
    assert_eq!(adapter.runtime.snapshot().host, None);
    assert!(!adapter.runtime.snapshot().host_wifi_available);
}

fn assert_private_outputs(bytes: &[u8], trace: &[Output], lines: &[String], logs: &[String]) {
    let serialized = String::from_utf8(bytes.to_vec()).unwrap();
    let debug = format!("{trace:?}");
    for slot in 0..3 {
        let private = serial(slot);
        for output in [&serialized, &debug] {
            assert!(!output.contains(&private));
            assert!(!output.contains("a000000001"));
            assert!(!output.contains("a100000002"));
            assert!(!output.contains("a200000003"));
            assert!(!output.contains("synthetic-network"));
            assert!(!output.contains("synthetic-key"));
        }
        for output in lines.iter().chain(logs) {
            assert!(!output.contains(&private));
        }
    }
}

#[test]
fn passive_restart_restores_three_rows_and_only_the_display_host_without_commands() {
    let names = name_table();
    let original_names = names.to_json().unwrap();
    let bytes = handoff_bytes(&names);
    let (mut adapter, display, trace) = restarted(legacy_adapter(false), &bytes, &names);
    assert_rows(&display, &[], Some(1));
    assert_no_control(&trace, &adapter);
    assert_eq!(adapter.runtime.snapshot().inherited_host, Slot::new(1));
    assert_eq!(
        adapter.runtime.snapshot().slots[..3],
        [openut_runtime::SlotPhase::Attached; 3]
    );
    assert!(adapter.advance_to(3_001).is_empty());
    let logs = adapter.take_handoff_logs();
    assert_eq!(logs.len(), 1);
    assert!(logs[0].contains("3 台に使いました"));
    assert!(adapter.advance_to(4_001).is_empty());
    assert!(adapter.take_handoff_logs().is_empty());
    assert_private_outputs(&bytes, &trace, &display.lines(), &logs);
    assert_eq!(names.to_json().unwrap(), original_names);
}

#[test]
fn trial_restart_restores_named_pairing_entries_without_sending_anything() {
    use openut_runtime::pairing::UnpairEntry;

    let names = name_table();
    let bytes = handoff_bytes(&names);
    let mut adapter = legacy_adapter(true);
    adapter.enable_pairing();
    let (mut adapter, display, trace) = restarted(adapter, &bytes, &names);
    assert!(adapter.set_pairing_allowed(801, Ok(())).is_empty());
    assert_rows(&display, &[], Some(1));
    assert_no_control(&trace, &adapter);
    let view = adapter.pairing_view();
    for slot in 0..3 {
        let row = view
            .trackers
            .iter()
            .find(|row| row.slot.number() == slot)
            .unwrap();
        assert_eq!(
            row.serial.as_ref().map(|value| &value.0),
            Some(&serial(slot))
        );
        assert_eq!(row.unpair, UnpairEntry::Named);
        assert!(row.unpair_action().is_some());
    }
    assert!(!format!("{view:?}").contains("RH-SYNTHETIC"));
    assert_private_outputs(
        &bytes,
        &trace,
        &display.lines(),
        &adapter.take_handoff_logs(),
    );
}

#[test]
fn a_real_serial_after_handoff_replaces_the_display_and_named_pairing_identity() {
    use openut_runtime::pairing::UnpairEntry;

    let names = name_table();
    let bytes = handoff_bytes(&names);
    let mut adapter = legacy_adapter(true);
    adapter.enable_pairing();
    let (mut adapter, mut display, mut trace) = restarted(adapter, &bytes, &names);
    assert!(adapter.set_pairing_allowed(801, Ok(())).is_empty());
    let output = adapter.report(&text(900, 0, 1, b"NADSsynthetic-real-9999"));
    display.apply(900, output.iter().cloned());
    trace.extend(output);
    display.update_batteries(&adapter);
    assert!(display.model().devices.iter().any(|row| {
        row.serial
            .as_ref()
            .is_some_and(|value| value.0 == "synthetic-real-9999")
            && row.connection == openut_core::state::Connection::Dongle
    }));
    let view = adapter.pairing_view();
    assert_eq!(
        view.trackers
            .iter()
            .find(|row| row.slot.number() == 0)
            .unwrap()
            .serial
            .as_ref()
            .map(|value| value.0.as_str()),
        Some("synthetic-real-9999")
    );
    assert_eq!(
        view.trackers
            .iter()
            .find(|row| row.slot.number() == 0)
            .unwrap()
            .unpair,
        UnpairEntry::Named
    );
    assert_no_control(&trace, &adapter);
}

#[test]
fn first_connection_notice_disqualifies_only_its_row_and_real_identity_can_replace_it() {
    let names = name_table();
    let bytes = handoff_bytes(&names);
    let mut adapter = legacy_adapter(false);
    install(&mut adapter, &bytes, &names);
    let mut display = TrackingDisplay::new();
    display.apply(0, adapter.start(0));
    display.apply(500, adapter.report(&pair(500, 1, 2, false)));
    for slot in 0..3 {
        display.apply(800, adapter.report(&pose(800, slot, slot + 1, 1, 2)));
    }
    display.update_batteries(&adapter);
    assert_rows(&display, &[1], None);
    display.apply(
        900,
        adapter.report(&text(900, 1, 2, b"NADSsynthetic-new-9999")),
    );
    let model = display.model();
    assert!(model.devices.iter().any(|row| {
        row.serial
            .as_ref()
            .is_some_and(|value| value.0 == "synthetic-new-9999")
            && row.connection == openut_core::state::Connection::Dongle
    }));
    assert_eq!(adapter.runtime.snapshot().inherited_host, None);
}

#[test]
fn late_first_report_or_changed_identifier_does_not_restore_a_wrong_identity() {
    for late in [false, true] {
        let names = name_table();
        let bytes = handoff_bytes(&names);
        let mut adapter = legacy_adapter(false);
        install(&mut adapter, &bytes, &names);
        let mut display = TrackingDisplay::new();
        let mut trace = adapter.start(0);
        display.apply(0, trace.iter().cloned());
        for slot in 0..2 {
            let output = adapter.report(&pose(800, slot, slot + 1, 1, 2));
            display.apply(800, output.iter().cloned());
            trace.extend(output);
        }
        let at_ms = if late { 3_500 } else { 800 };
        let identity = if late { 3 } else { 99 };
        let output = adapter.report(&pose(at_ms, 2, identity, 1, 2));
        display.apply(at_ms, output.iter().cloned());
        trace.extend(output);
        display.update_batteries(&adapter);
        assert_rows(&display, &[2], Some(1));
        assert_no_control(&trace, &adapter);
        adapter.advance_to(4_000);
        let logs = adapter.take_handoff_logs();
        assert_eq!(logs.len(), 1);
        assert!(logs[0].contains("2 台に使いました"));
        assert_private_outputs(&bytes, &trace, &display.lines(), &logs);
    }
}

#[test]
fn departed_and_stale_connections_are_not_written_into_the_next_handoff() {
    let names = name_table();
    for notice in [b"APF".as_slice(), b"APR".as_slice()] {
        let mut previous = previous_process();
        previous.report(&text(1_400, 0, 1, notice));
        assert_eq!(previous.prepare_handoff(1_500, &names).len(), 2);
        // The other two reports are exactly 1,000 ms old at this boundary.
        assert_eq!(previous.prepare_handoff(2_300, &names).len(), 2);
        assert!(previous.prepare_handoff(2_301, &names).is_empty());
    }
}

#[test]
fn ws_removes_the_inherited_host_marker_without_starting_an_unknown_host() {
    let names = name_table();
    let bytes = handoff_bytes(&names);
    let (mut adapter, mut display, mut trace) = restarted(legacy_adapter(false), &bytes, &names);
    let output = adapter.report(&text(900, 1, 2, b"WS"));
    display.apply(900, output.iter().cloned());
    trace.extend(output);
    display.update_batteries(&adapter);
    assert_rows(&display, &[], None);
    assert_eq!(adapter.runtime.snapshot().inherited_host, None);
    assert_no_control(&trace, &adapter);
}

#[test]
fn departure_or_a_new_connection_removes_the_inherited_host_marker_immediately() {
    let names = name_table();
    let bytes = handoff_bytes(&names);
    for notice in [
        text(900, 1, 2, b"APF"),
        text(900, 1, 2, b"APR"),
        pair(900, 1, 2, true),
        pair(900, 1, 2, false),
    ] {
        let (mut adapter, mut display, _) = restarted(legacy_adapter(false), &bytes, &names);
        display.apply(900, adapter.report(&notice));
        display.update_batteries(&adapter);
        assert_eq!(adapter.runtime.snapshot().inherited_host, None);
        assert_eq!(adapter.runtime.snapshot().host, None);
        assert!(display.model().devices.iter().all(|row| !row.host));
    }
}

#[test]
fn a_new_explicit_host_replaces_the_display_only_inherited_host() {
    let names = name_table();
    let bytes = handoff_bytes(&names);
    let (mut adapter, mut display, _) = restarted(legacy_adapter(false), &bytes, &names);
    for raw in [
        pair(900, 3, 4, false),
        text(910, 3, 4, b"WHsynthetic-network,synthetic-key,5975"),
        text(920, 3, 4, b"NAZZ"),
    ] {
        display.apply(raw.mono_us / 1_000, adapter.report(&raw));
    }
    display.update_batteries(&adapter);
    assert_eq!(adapter.runtime.snapshot().host, Slot::new(3));
    assert_eq!(adapter.runtime.snapshot().inherited_host, None);
    let model = display.model();
    assert_eq!(model.devices.iter().filter(|row| row.host).count(), 1);
    assert!(!model.devices[1].host);
    assert!(model.devices[3].host);
}

#[test]
fn identity_and_host_survive_another_restart_without_reusing_private_values_in_the_file() {
    let names = name_table();
    let bytes = handoff_bytes(&names);
    let (adapter, _, _) = restarted(legacy_adapter(false), &bytes, &names);
    let next = adapter
        .prepare_handoff(900, &names)
        .encode(WRITTEN_AT + 2_000, 2)
        .unwrap();
    let mut third = legacy_adapter(false);
    third.install_handoff(Candidates::read(&next, WRITTEN_AT + 3_000, Some(2), &names).unwrap());
    let mut display = TrackingDisplay::new();
    let mut trace = third.start(0);
    display.apply(0, trace.iter().cloned());
    for slot in 0..3 {
        let output = third.report(&pose(800, slot, slot + 1, 1, 2));
        display.apply(800, output.iter().cloned());
        trace.extend(output);
    }
    display.update_batteries(&third);
    assert_rows(&display, &[], Some(1));
    assert_no_control(&trace, &third);
    assert_private_outputs(&next, &trace, &display.lines(), &third.take_handoff_logs());
}

#[test]
fn a_second_restart_uses_the_active_processes_new_host_and_moved_tracker_only() {
    use openut_runtime::pairing::UnpairEntry;

    let mut names = name_table();
    let first = handoff_bytes(&names);
    let mut adapter = legacy_adapter(true);
    adapter.enable_pairing();
    let (mut adapter, _, _) = restarted(adapter, &first, &names);
    assert!(adapter.set_pairing_allowed(801, Ok(())).is_empty());
    for raw in [
        text(900, 1, 2, b"APF"),
        pair(910, 1, 2, true),
        pair(1_000, 2, 3, true),
        pair(1_010, 2, 3, false),
        text(1_020, 2, 3, format!("NADS{}", serial(2)).as_bytes()),
        text(1_021, 2, 3, b"NAV11.2.3"),
        text(1_030, 2, 3, b"WHsynthetic-network,synthetic-key,5975"),
        text(1_040, 2, 3, b"NAZZ"),
        pair(1_100, 0, 1, true),
        pair(1_110, 3, 4, false),
        text(1_120, 3, 4, format!("NADS{}", serial(0)).as_bytes()),
        text(1_121, 3, 4, b"NAV11.2.3"),
        text(1_130, 3, 4, b"NAZZ"),
        pose(1_200, 2, 3, 2, 2),
        pose(1_200, 3, 4, 1, 2),
    ] {
        adapter.report(&raw);
    }
    assert_eq!(adapter.runtime.snapshot().host, Slot::new(2));
    assert!(adapter.runtime.snapshot().host_wifi_available);
    assert_eq!(adapter.runtime.snapshot().inherited_host, None);
    names.observe_serial(
        address(3, 4),
        &TrackerSerial::new(&serial(0)).unwrap(),
        LogDate::from_days_since_epoch(20_000).unwrap(),
        |_| Ok(()),
    );
    let prepared = adapter.prepare_handoff(1_300, &names);
    assert_eq!(prepared.len(), 2);
    let next = prepared.encode(WRITTEN_AT + 2_000, 2).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&next).unwrap();
    assert_eq!(json["rows"][0]["slot"], 2);
    assert_eq!(json["rows"][0]["host"], true);
    assert_eq!(json["rows"][1]["slot"], 3);
    assert_eq!(json["rows"][1]["host"], false);

    let mut third = legacy_adapter(true);
    third.enable_pairing();
    third.install_handoff(Candidates::read(&next, WRITTEN_AT + 3_000, Some(2), &names).unwrap());
    let mut display = TrackingDisplay::new();
    let mut trace = third.start(0);
    display.apply(0, trace.iter().cloned());
    for slot in [2, 3] {
        let output = third.report(&pose(800, slot, slot + 1, 1, 2));
        display.apply(800, output.iter().cloned());
        trace.extend(output);
    }
    assert!(third.set_pairing_allowed(801, Ok(())).is_empty());
    display.update_batteries(&third);
    let model = display.model();
    assert_eq!(model.devices.len(), 2);
    for source in [0, 2] {
        let row = model
            .devices
            .iter()
            .find(|row| {
                row.serial
                    .as_ref()
                    .is_some_and(|value| value.0 == serial(source))
            })
            .unwrap();
        assert_eq!(row.host, source == 2);
        assert_eq!(row.firmware.as_deref(), Some("1.2.3"));
        assert_eq!(row.connection, openut_core::state::Connection::Dongle);
    }
    assert!(
        model
            .devices
            .iter()
            .all(|row| row.serial.as_ref().is_none_or(|value| value.0 != serial(1)))
    );
    let view = third.pairing_view();
    assert!(
        view.trackers
            .iter()
            .filter(|row| row.slot.number() < 2)
            .all(|row| row.serial.is_none())
    );
    for (slot, source) in [(2, 2), (3, 0)] {
        let row = view
            .trackers
            .iter()
            .find(|row| row.slot.number() as usize == slot)
            .unwrap();
        assert_eq!(
            row.serial.as_ref().map(|value| &value.0),
            Some(&serial(source))
        );
        assert_eq!(row.unpair, UnpairEntry::Named);
    }
    assert_no_control(&trace, &third);
    assert_private_outputs(&next, &trace, &display.lines(), &third.take_handoff_logs());
}

#[test]
fn restored_display_identity_does_not_change_steamvr_numbers_or_the_name_table() {
    use crate::run::pipeline::Pipeline;
    use openut_space::{AxisMap, BodyRotation};
    use std::num::NonZeroU32;

    let names = name_table();
    let original = names.to_json().unwrap();
    let bytes = handoff_bytes(&names);
    let make_pipeline = || {
        Pipeline::new(
            NonZeroU32::new(1).unwrap(),
            0,
            AxisMap::default(),
            BodyRotation::default(),
        )
        .with_tracker_names(TrackerNames::from_json(&original).unwrap(), |_| {
            panic!("restarting must not rewrite a current name row")
        })
    };
    let mut baseline = make_pipeline();
    let mut restored = make_pipeline();
    let mut adapter = legacy_adapter(false);
    install(&mut adapter, &bytes, &names);
    adapter.start(0);
    for slot in 0..3 {
        let mut report = pose(800, slot, slot + 1, 1, 2);
        report.wall_ms = 20_000 * 86_400_000;
        adapter.report(&report);
        assert_eq!(
            restored.report(&report, report.mono_us),
            baseline.report(&report, report.mono_us)
        );
    }
    let numbers = |pipeline: &Pipeline| {
        pipeline
            .calibration_devices()
            .iter()
            .map(|device| (device.device, device.name_number, device.connected))
            .collect::<Vec<_>>()
    };
    assert_eq!(numbers(&restored), numbers(&baseline));
    assert_eq!(
        numbers(&restored),
        vec![(0, 1, true), (1, 2, true), (2, 3, true)]
    );
    assert_eq!(
        restored.tracker_names().unwrap().to_json().unwrap(),
        original
    );
    assert_eq!(
        baseline.tracker_names().unwrap().to_json().unwrap(),
        original
    );
}

fn send_kinds(outputs: &[Output]) -> Vec<(u8, openut_runtime::SendKind)> {
    outputs
        .iter()
        .filter_map(|output| match output {
            Output::Send(send) => Some((send.target.slot.number(), send.kind)),
            _ => None,
        })
        .collect()
}

fn assert_inherited_roles(adapter: &TrackerEvents, host: u8, clients: &[u8]) {
    use openut_runtime::SlotPhase;
    let view = adapter.runtime.snapshot();
    assert_eq!(view.host, Slot::new(host));
    // The first healthy pose advances Host to Tracking without changing its role.
    assert!(matches!(
        view.slots[usize::from(host)],
        SlotPhase::Host | SlotPhase::Tracking
    ));
    assert!(!view.host_wifi_available);
    for &client in clients {
        assert_eq!(view.slots[usize::from(client)], SlotPhase::Tracking);
    }
    assert!(
        adapter.has_attached(),
        "setup must keep rejecting inherited connections"
    );
    assert_eq!(adapter.connection_advice_state(), (true, false));
}

#[test]
fn default_restart_restores_roles_and_wc1_without_start_commands_or_host_assigned() {
    let names = name_table();
    let bytes = handoff_bytes(&names);
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["schema"], 2);
    for slot in 0..3 {
        assert_eq!(json["rows"][slot]["host"], slot == 1);
        assert_eq!(json["rows"][slot]["wifi_connected"], slot != 1);
    }
    let (mut adapter, display, trace) = restarted(TrackerEvents::new(), &bytes, &names);
    assert_inherited_roles(&adapter, 1, &[0, 2]);
    assert_rows(&display, &[], Some(1));
    assert!(send_kinds(&trace).is_empty());
    assert!(
        !trace
            .iter()
            .any(|output| matches!(output, Output::Event(Event::HostAssigned { .. })))
    );
    assert!(
        adapter.advance_to(60_000).is_empty(),
        "no host restart or Wi-Fi timer"
    );
    assert_private_outputs(
        &bytes,
        &trace,
        &display.lines(),
        &adapter.take_handoff_logs(),
    );
}

#[test]
fn a_new_client_starts_on_nazz_immediately_when_the_inherited_host_is_known() {
    use openut_runtime::SendKind;
    let names = name_table();
    let bytes = handoff_bytes(&names);
    let (mut adapter, _, _) = restarted(TrackerEvents::new(), &bytes, &names);
    assert!(send_kinds(&adapter.report(&pair(900, 3, 4, false))).is_empty());
    let output = adapter.report(&text(920, 3, 4, b"NAZZ"));
    let kinds = send_kinds(&output);
    assert_eq!(kinds.len(), 8);
    assert_eq!(
        kinds[5..],
        [
            (3, SendKind::Fw2),
            (3, SendKind::StartClient),
            (3, SendKind::DisableAutoSleep)
        ]
    );
    assert!(!kinds.iter().any(|(_, kind)| *kind == SendKind::StartHost));
    assert_eq!(adapter.runtime.snapshot().host, Slot::new(1));
}

#[test]
fn an_invalid_host_row_cannot_promote_any_verified_client() {
    use openut_runtime::SlotPhase;
    let names = name_table();
    let bytes = handoff_bytes(&names);
    let mut adapter = TrackerEvents::new();
    install(&mut adapter, &bytes, &names);
    let mut trace = adapter.start(0);
    for (slot, identity) in [(0, 1), (1, 99), (2, 3)] {
        trace.extend(adapter.report(&pose(800, slot, identity, 1, 2)));
    }
    assert_eq!(
        adapter.runtime.snapshot().slots[..3],
        [SlotPhase::Attached; 3]
    );
    assert_no_control(&trace, &adapter);
    assert_eq!(adapter.runtime.snapshot().inherited_host, None);
    let output = adapter.report(&text(900, 0, 1, b"WS"));
    assert!(send_kinds(&output).is_empty());
    assert_eq!(adapter.connection_advice_state(), (true, true));
}

#[test]
fn a_late_handoff_host_does_not_replace_a_host_already_started_by_this_process() {
    use openut_runtime::{SendKind, SlotPhase};
    let names = name_table();
    let bytes = handoff_bytes(&names);
    let mut adapter = TrackerEvents::new();
    install(&mut adapter, &bytes, &names);
    adapter.start(0);
    adapter.report(&pair(10, 3, 4, false));
    adapter.report(&text(15, 3, 4, b"WHsynthetic-network,synthetic-key,5975"));
    adapter.report(&text(20, 3, 4, b"NAZZ"));
    let start = adapter.advance_to(1_021);
    assert!(send_kinds(&start).contains(&(3, SendKind::StartHost)));
    for slot in [0, 2, 1] {
        assert!(send_kinds(&adapter.report(&pose(1_100, slot, slot + 1, 1, 2))).is_empty());
    }
    let view = adapter.runtime.snapshot();
    assert_eq!(view.host, Slot::new(3));
    assert_eq!(view.inherited_host, None);
    assert_eq!(view.slots[..3], [SlotPhase::Attached; 3]);
}

#[test]
fn a_verified_handoff_host_during_the_pick_window_makes_even_a_claiming_candidate_a_client() {
    use openut_runtime::SendKind;
    let names = name_table();
    let bytes = handoff_bytes(&names);
    let mut adapter = TrackerEvents::new();
    install(&mut adapter, &bytes, &names);
    adapter.start(0);
    adapter.report(&pair(10, 3, 4, false));
    adapter.report(&text(15, 3, 4, b"WHsynthetic-network,synthetic-key,5975"));
    adapter.report(&text(20, 3, 4, b"NAZZ"));
    for slot in [0, 2, 1] {
        assert!(send_kinds(&adapter.report(&pose(800, slot, slot + 1, 1, 2))).is_empty());
    }
    let output = adapter.advance_to(1_021);
    assert!(send_kinds(&output).contains(&(3, SendKind::StartClient)));
    assert!(
        !send_kinds(&output)
            .iter()
            .any(|(_, kind)| *kind == SendKind::StartHost)
    );
    assert_eq!(adapter.runtime.snapshot().host, Slot::new(1));
}

#[test]
fn inherited_wc1_clients_take_over_and_receive_the_existing_handover_sequence() {
    use openut_runtime::SendKind;
    let names = name_table();
    let bytes = handoff_bytes(&names);
    let (mut adapter, _, _) = restarted(TrackerEvents::new(), &bytes, &names);
    let off = adapter.report(&text(900, 1, 2, b"APF"));
    assert_eq!(
        send_kinds(&off),
        [
            (0, SendKind::Fw2),
            (0, SendKind::StartHost),
            (0, SendKind::DisableAutoSleep)
        ]
    );
    let wifi = adapter.report(&text(
        1_160,
        0,
        1,
        b"WHsynthetic-network,synthetic-key,5975",
    ));
    assert_eq!(
        send_kinds(&wifi),
        [
            (2, SendKind::Fw2),
            (2, SendKind::WifiHandover),
            (2, SendKind::WifiCountry),
            (2, SendKind::ShareWifi),
            (2, SendKind::Fw1)
        ]
    );
    assert_eq!(adapter.runtime.snapshot().host, Slot::new(0));
}

#[test]
fn two_restarts_keep_the_inherited_host_and_original_wc1_flags_without_secrets() {
    let names = name_table();
    let bytes = handoff_bytes(&names);
    let (adapter, _, trace) = restarted(TrackerEvents::new(), &bytes, &names);
    assert_inherited_roles(&adapter, 1, &[0, 2]);
    let next = adapter
        .prepare_handoff(900, &names)
        .encode(WRITTEN_AT + 2_000, 2)
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&next).unwrap();
    for slot in 0..3 {
        assert_eq!(json["rows"][slot]["host"], slot == 1);
        assert_eq!(json["rows"][slot]["wifi_connected"], slot != 1);
    }
    let mut third = TrackerEvents::new();
    third.install_handoff(Candidates::read(&next, WRITTEN_AT + 3_000, Some(2), &names).unwrap());
    third.start(0);
    for slot in [2, 1, 0] {
        assert!(send_kinds(&third.report(&pose(800, slot, slot + 1, 1, 2))).is_empty());
    }
    assert_inherited_roles(&third, 1, &[0, 2]);
    assert_private_outputs(&next, &trace, &[], &third.take_handoff_logs());
}

fn research_handoff() -> (TrackerNames, Vec<u8>) {
    let mut names = TrackerNames::default();
    let mut previous = TrackerEvents::new();
    previous.start(0);
    for slot in [0, 2, 4] {
        names.observe_serial(
            address(slot, slot + 1),
            &TrackerSerial::new(&serial(slot)).unwrap(),
            LogDate::from_days_since_epoch(20_000).unwrap(),
            |_| Ok(()),
        );
        previous.report(&pair(10, slot, slot + 1, false));
        previous.report(&text(
            20,
            slot,
            slot + 1,
            format!("NADS{}", serial(slot)).as_bytes(),
        ));
        previous.report(&text(21, slot, slot + 1, b"NAV11.2.3"));
    }
    previous.report(&text(22, 4, 5, b"WHABCDEFGHIJKLMNO,test-pass,5975"));
    for slot in [0, 2, 4] {
        previous.report(&text(30, slot, slot + 1, b"NAZZ"));
    }
    previous.advance_to(1_031);
    assert_eq!(previous.runtime.snapshot().host, Slot::new(4));
    for slot in [0, 2] {
        previous.report(&text(1_100, slot, slot + 1, b"WS"));
        previous.report(&text(1_200, slot, slot + 1, b"WC1"));
    }
    for slot in [0, 2, 4] {
        previous.report(&pose(1_300, slot, slot + 1, 1, 2));
    }
    let bytes = previous
        .prepare_handoff(1_500, &names)
        .encode(WRITTEN_AT, 1)
        .unwrap();
    (names, bytes)
}

fn research_replay(fine_clock: bool) -> Vec<Output> {
    use openut_command::{CameraRate, FeatureSet, Operation};
    use openut_runtime::{LogKind, SendKind, Validity};
    let (names, bytes) = research_handoff();
    let mut adapter = TrackerEvents::with_features(
        Config::default(),
        FeatureSet::all().restricted_to(&[Operation::Tracking, Operation::HostWifiQuery]),
    );
    install(&mut adapter, &bytes, &names);
    let mut trace = adapter.start(0);
    let mut next_tick = 100;
    let mut query_seen = false;
    let mut wifi_seen = false;
    for row in include_str!("../../../../../tests/fixtures/dongle/nh3-restart-wifi.csv")
        .lines()
        .filter(|row| !row.starts_with('#') && !row.is_empty())
    {
        let fields: Vec<_> = row.splitn(5, ',').collect();
        let at_ms = fields[0].parse().unwrap();
        let slot = fields[2].parse().unwrap();
        let identity = fields[3].parse().unwrap();
        if fine_clock {
            while next_tick < at_ms {
                trace.extend(adapter.advance_to(next_tick));
                next_tick += 100;
            }
        }
        let raw = match fields[1] {
            "pose" => pose(at_ms, slot, identity, 1, fields[4].parse().unwrap()),
            "pair" => pair(at_ms, slot, identity, fields[4] == "1"),
            "text" => text(at_ms, slot, identity, fields[4].as_bytes()),
            _ => panic!("unsupported synthetic fixture row"),
        };
        let output = adapter.report(&raw);
        match at_ms {
            800 => assert!(send_kinds(&output).is_empty()),
            1_620 => assert!(send_kinds(&output).contains(&(2, SendKind::StartClient))),
            2_020 => {
                assert_eq!(
                    send_kinds(&output),
                    [(4, SendKind::Fw2), (4, SendKind::QueryHostWifi)]
                );
                let current = adapter.current();
                for send in output.iter().filter_map(|o| {
                    if let Output::Send(s) = o {
                        Some(s)
                    } else {
                        None
                    }
                }) {
                    assert_eq!(
                        send.valid,
                        Validity::Connection {
                            conn: current.connections[4].unwrap(),
                            host: Some(current.host),
                            wifi: None,
                        }
                    );
                    let reports = adapter
                        .assemble(*send, 1_800_000_000, CameraRate::Hz60, *b"JP")
                        .unwrap();
                    let bytes = reports[0].as_bytes_for_transport();
                    let payload = &bytes[12..12 + usize::from(bytes[11])];
                    assert_eq!(
                        payload,
                        if send.kind == SendKind::Fw2 {
                            b"FW2".as_slice()
                        } else {
                            b"WH".as_slice()
                        }
                    );
                }
                query_seen = true;
            }
            2_100 => assert!(
                send_kinds(&output).is_empty(),
                "query only once per host connection"
            ),
            2_280 => {
                assert_eq!(
                    send_kinds(&output),
                    [(2, SendKind::ShareWifi), (2, SendKind::Fw1)]
                );
                assert!(output.iter().any(|o| matches!(o, Output::Log(log)
                    if log.kind == LogKind::HostQueryAnswered { elapsed_ms: 260 })));
                let mut payloads = Vec::new();
                for send in output.iter().filter_map(|o| {
                    if let Output::Send(s) = o {
                        Some(s)
                    } else {
                        None
                    }
                }) {
                    for report in adapter
                        .assemble(*send, 1_800_000_000, CameraRate::Hz60, *b"JP")
                        .unwrap()
                    {
                        assert_eq!(format!("{report:?}"), "Report(<redacted>)");
                        let bytes = report.as_bytes_for_transport();
                        payloads.push(bytes[12..12 + usize::from(bytes[11])].to_vec());
                    }
                }
                assert_eq!(
                    payloads,
                    [
                        b"Wf5975".to_vec(),
                        b"WsABCDEFGHIJKLM".to_vec(),
                        b"WtNO".to_vec(),
                        b"Wptest-pass".to_vec(),
                        b"FW1".to_vec()
                    ]
                );
                wifi_seen = true;
            }
            _ => {}
        }
        trace.extend(output);
    }
    assert!(query_seen && wifi_seen);
    assert_eq!(adapter.runtime.snapshot().host, Slot::new(4));
    assert_eq!(
        adapter.runtime.snapshot().slots[2],
        openut_runtime::SlotPhase::Tracking
    );
    for private in ["ABCDEFGHIJKLMNO", "test-pass"] {
        assert!(!format!("{trace:?}").contains(private));
        assert!(!String::from_utf8_lossy(&bytes).contains(private));
    }
    trace
}

#[test]
fn saved_restart_replay_returns_wifi_and_fw1_after_one_host_query_with_cadence_independence() {
    assert_eq!(research_replay(false), research_replay(true));
}
