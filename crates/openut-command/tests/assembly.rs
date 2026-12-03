#![cfg(feature = "unverified-commands")]

use openut_command::{
    AssemblyError, CameraRate, CommandId, FwStage, Report, SetupCommand, TrackerAddress,
    TrackerCommand, TrackingRole, WifiSecret, tracker_builder,
};

const ADDRESS: [u8; 5] = [0x77, 0xa1, 0xb2, 0xc3, 0xd4];
const TARGET: TrackerAddress = TrackerAddress::from_bytes(ADDRESS);

fn build(command: TrackerCommand<'_>) -> Result<Vec<Report>, AssemblyError> {
    tracker_builder(command.id())
        .expect("trial tracker builder")
        .build(TARGET, command)
}

fn assert_frame(report: &Report, payload: &[u8]) {
    let length = u8::try_from(payload.len()).expect("small test payload");
    let mut expected = [0; 64];
    expected[..12].copy_from_slice(&[
        0x18,
        12 + length,
        0x03,
        0x23,
        0x77,
        0xa1,
        0xb2,
        0xc3,
        0xd4,
        0,
        1,
        length,
    ]);
    expected[12..12 + payload.len()].copy_from_slice(payload);
    assert_eq!(report.as_bytes_for_transport(), &expected);
}

#[test]
fn tracker_commands_match_all_64_bytes_for_the_k4_variants() {
    for (command, text) in [
        (TrackerCommand::PowerOff, "APF"),
        (TrackerCommand::TrackingMode(TrackingRole::Host), "ATM21"),
        (TrackerCommand::TrackingMode(TrackingRole::Client), "ATM11"),
        (TrackerCommand::AssignNumber(0), "ANI0"),
        (TrackerCommand::AssignNumber(4), "ANI4"),
        (TrackerCommand::SyncClock(1_800_000_000), "ATS1800000000"),
        (TrackerCommand::CameraRate(CameraRate::Hz50), "ACF50"),
        (TrackerCommand::CameraRate(CameraRate::Hz60), "ACF60"),
        (TrackerCommand::Atw, "ATW"),
        (TrackerCommand::FwStage(FwStage::BeforeTracking), "FW2"),
        (TrackerCommand::FwStage(FwStage::AfterWifi), "FW1"),
        (TrackerCommand::DisableAutoSleep, "pAS_TS0"),
        (TrackerCommand::WifiCountry(*b"FR"), "WcFR"),
    ] {
        let reports = build(command).expect("build trial report");
        assert_eq!(reports.len(), 1);
        assert_frame(&reports[0], text.as_bytes());
    }
}

#[test]
fn setup_commands_match_all_64_bytes_of_the_documented_reports() {
    for (action, id, text) in [
        (SetupCommand::IdentifyTracker, CommandId::Tc50, "AHT1,1,1,1"),
        (
            SetupCommand::EnterMapCreationMode,
            CommandId::Tc02m,
            "ATM20",
        ),
        (SetupCommand::SetScanCenter, CommandId::Tc34, "pMS_SC"),
        (SetupCommand::StartLowScan, CommandId::Tc34, "pMS_ILA"),
        (SetupCommand::StartHighScan, CommandId::Tc34, "pMS_IHA"),
        (SetupCommand::EndScan, CommandId::Tc34, "pMS_ES"),
        (SetupCommand::SaveMap, CommandId::Tc33, "ALE"),
    ] {
        assert_eq!(action.id(), id);
        let report = tracker_builder(id)
            .expect("trial setup builder")
            .build_setup(TARGET, action)
            .expect("build setup report");
        assert_frame(&report, text.as_bytes());
    }
}

#[test]
fn tracking_and_map_creation_modes_have_distinct_builders() {
    let tracking = tracker_builder(CommandId::Tc02).expect("trial tracking builder");
    let setup = tracker_builder(CommandId::Tc02m).expect("trial map creation builder");
    assert_eq!(
        tracking
            .build_setup(TARGET, SetupCommand::EnterMapCreationMode)
            .unwrap_err(),
        AssemblyError::CommandMismatch,
    );
    assert_eq!(
        setup
            .build(TARGET, TrackerCommand::TrackingMode(TrackingRole::Host))
            .unwrap_err(),
        AssemblyError::CommandMismatch,
    );
    assert!(tracker_builder(CommandId::Tc31).is_none());
}

#[test]
fn wifi_reports_use_the_specified_order_and_redact_all_values_from_debug() {
    let secret = WifiSecret::new(5975, "TEST-WIFI-ABC", "xy", "TEST-KEY-ABCD");
    let reports = build(TrackerCommand::Wifi(&secret)).expect("build Wi-Fi reports");
    assert_eq!(reports.len(), 4);
    for (report, payload) in reports.iter().zip([
        b"Wf5975".as_slice(),
        b"WsTEST-WIFI-ABC",
        b"Wtxy",
        b"WpTEST-KEY-ABCD",
    ]) {
        assert_frame(report, payload);
    }
    assert_eq!(format!("{secret:?}"), "WifiSecret(<redacted>)");
    assert_eq!(format!("{TARGET:?}"), "TrackerAddress(<redacted>)");
    assert!(
        reports
            .iter()
            .all(|report| format!("{report:?}") == "Report(<redacted>)")
    );
}

#[test]
fn wifi_name_continuation_accepts_the_wire_boundaries_without_a_digit_requirement() {
    for suffix in ["x", "xy", "ABCDEFGHIJKLM"] {
        let secret = WifiSecret::new(5180, "TEST-WIFI-ABC", suffix, "TEST-KEY-ABCD");
        let reports = build(TrackerCommand::Wifi(&secret)).expect("synthetic name continuation");
        assert_eq!(reports.len(), 4);
        assert_frame(&reports[0], b"Wf5180");
        assert_frame(&reports[1], b"WsTEST-WIFI-ABC");
        assert_frame(&reports[2], format!("Wt{suffix}").as_bytes());
        assert_frame(&reports[3], b"WpTEST-KEY-ABCD");
        assert_eq!(format!("{secret:?}"), "WifiSecret(<redacted>)");
    }
    let too_long = WifiSecret::new(5180, "TEST-WIFI-ABC", "ABCDEFGHIJKLMN", "TEST-KEY-ABCD");
    let error = build(TrackerCommand::Wifi(&too_long)).unwrap_err();
    assert_eq!(error, AssemblyError::TextTooLong);
    assert!(!format!("{error} {error:?}").contains("ABCDEFGHIJKLMN"));
}

#[test]
fn wifi_name_continuation_rejects_nonprintable_or_nonascii_text() {
    for suffix in ["a\nB", "a\tB", "a\0B", "\u{7f}", "é"] {
        let secret = WifiSecret::new(5180, "TEST-WIFI-ABC", suffix, "TEST-KEY-ABCD");
        let error = build(TrackerCommand::Wifi(&secret)).unwrap_err();
        assert_eq!(error, AssemblyError::NonPrintableAscii);
        assert!(!format!("{error} {error:?}").contains(suffix));
    }
}

#[test]
fn wifi_assembly_failure_reasons_are_static_and_contain_no_numeric_lengths() {
    for error in [
        AssemblyError::Unavailable,
        AssemblyError::WifiFieldCount,
        AssemblyError::WifiNameLength,
        AssemblyError::WifiPasswordLength,
        AssemblyError::WifiFrequency,
        AssemblyError::WifiText,
        AssemblyError::InvalidWifiAuxiliary,
    ] {
        let displayed = error.to_string();
        assert!(!displayed.is_empty());
        assert!(!displayed.chars().any(|value| value.is_ascii_digit()));
    }
}

#[test]
fn rejects_overlong_reports_at_the_wire_boundary_without_echoing_values() {
    let max = build(TrackerCommand::SyncClock(123_456_789_012)).expect("15 byte payload");
    assert_frame(&max[0], b"ATS123456789012");
    assert_eq!(
        build(TrackerCommand::SyncClock(1_234_567_890_123)).unwrap_err(),
        AssemblyError::TextTooLong
    );

    const TOO_LONG: &str = "EXAMPLE-TOO-LONG";
    for (network, password) in [(TOO_LONG, "TEST"), ("TEST", TOO_LONG)] {
        let secret = WifiSecret::new(5975, network, "07", password);
        let error = build(TrackerCommand::Wifi(&secret)).unwrap_err();
        assert_eq!(error, AssemblyError::TextTooLong);
        assert!(!format!("{error} {error:?}").contains(TOO_LONG));
    }
    let oversized_with_prefix = WifiSecret::new(5975, "EXAMPLE-NET-AB", "07", "TEST");
    assert_eq!(
        build(TrackerCommand::Wifi(&oversized_with_prefix)).unwrap_err(),
        AssemblyError::TextTooLong
    );
}

#[test]
fn rejects_wrong_variant_and_unsupported_field_formats() {
    let builder = tracker_builder(CommandId::Tc02).expect("trial tracking builder");
    assert_eq!(
        builder.build(TARGET, TrackerCommand::Atw).unwrap_err(),
        AssemblyError::CommandMismatch
    );
    assert_eq!(
        build(TrackerCommand::AssignNumber(5)).unwrap_err(),
        AssemblyError::SlotOutOfRange
    );
    assert_eq!(
        build(TrackerCommand::WifiCountry(*b"1R")).unwrap_err(),
        AssemblyError::InvalidCountry
    );
    let invalid_ascii = WifiSecret::new(5975, "TEST\nNET", "07", "TEST");
    assert_eq!(
        build(TrackerCommand::Wifi(&invalid_ascii)).unwrap_err(),
        AssemblyError::NonPrintableAscii
    );
    let invalid_aux = WifiSecret::new(5975, "TEST", "", "TEST");
    assert_eq!(
        build(TrackerCommand::Wifi(&invalid_aux)).unwrap_err(),
        AssemblyError::InvalidWifiAuxiliary
    );
}
