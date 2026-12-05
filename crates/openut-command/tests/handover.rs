#![cfg(feature = "unverified-commands")]

use openut_command::{AssemblyError, CommandId, TrackerAddress, TrackerCommand, tracker_builder};

#[test]
fn host_handover_ws_is_a_fixed_two_byte_payload() {
    let target = TrackerAddress::from_bytes([0x77, 0xa1, 0xb2, 0xc3, 0xd4]);
    let command = TrackerCommand::WifiHandover;
    assert_eq!(command.id(), CommandId::Tc14);
    let reports = tracker_builder(CommandId::Tc14)
        .expect("trial TC-14 builder")
        .build(target, command)
        .expect("fixed WS report");
    assert_eq!(reports.len(), 1);
    let mut expected = [0; 64];
    expected[..14].copy_from_slice(&[
        0x18, 14, 0x03, 0x23, 0x77, 0xa1, 0xb2, 0xc3, 0xd4, 0, 1, 2, b'W', b'S',
    ]);
    assert_eq!(reports[0].as_bytes_for_transport(), &expected);
    assert_eq!(format!("{:?}", reports[0]), "Report(<redacted>)");
}

#[test]
fn ws_cannot_use_a_different_builder_and_wh_has_no_builder() {
    let target = TrackerAddress::from_bytes([0x77, 0xa1, 0xb2, 0xc3, 0xd4]);
    assert_eq!(
        tracker_builder(CommandId::Tc09)
            .expect("trial FW builder")
            .build(target, TrackerCommand::WifiHandover)
            .unwrap_err(),
        AssemblyError::CommandMismatch,
    );
    assert!(tracker_builder(CommandId::Tc22).is_none());
}
