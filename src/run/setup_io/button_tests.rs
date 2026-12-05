use openut_core::event::PoseStatus;
use openut_dongle::record::RawReport;

use super::*;

fn pose(at_ms: u64, value: u8, identity: u8) -> RawReport {
    let mut bytes = vec![0x28, 0, 0, 0, 0xa1, 0, 0, 0, identity, 0x10, 0x01, 37];
    let mut payload = [0; 37];
    payload[0] = 1;
    payload[1] = value;
    payload[36] = 3;
    bytes.extend_from_slice(&payload);
    RawReport {
        mono_us: at_ms * 1_000,
        wall_ms: 0,
        bytes,
    }
}

fn observe(
    setup: &mut SetupRuntime,
    tracking: &mut TrackerEvents,
    raw: &RawReport,
) -> Option<SetupConnection> {
    let at_ms = raw.mono_us / 1_000;
    let (_, measurement, button) = tracking.report_with_setup(raw);
    setup.update_connections(at_ms, tracking);
    if let Some(measurement) = measurement {
        setup.apply(at_ms, measurement);
    }
    button.and_then(|input| setup.observe_button(at_ms, input))
}

fn identify() -> (SetupRuntime, TrackerEvents) {
    let mut tracking = TrackerEvents::trial();
    tracking.start(0);
    tracking.report(&RawReport {
        mono_us: 1_000,
        wall_ms: 0,
        bytes: vec![0x18, 12, 0, 0, 0, 0, 0, 0xa1, 0, 0, 0, 2],
    });
    let (_sender, console) = mpsc::sync_channel(1);
    let mut setup = SetupRuntime::with_console(SetupConfig::default(), console);
    assert!(!setup.reserves_buttons());
    setup.set_gate(
        1,
        SetupGate {
            feature_enabled: true,
            dongle_present: true,
            hub_running: false,
        },
    );
    observe(&mut setup, &mut tracking, &pose(2, 0x80, 2));
    setup.start_from_ui(10).unwrap();
    setup.take_sends();
    assert_eq!(setup.flow.view().stage, Stage::Identify);
    assert!(setup.reserves_buttons());
    (setup, tracking)
}

#[test]
fn a_raw_short_press_with_an_intervening_battery_value_reserves_the_selected_host() {
    let (mut setup, mut tracking) = identify();
    let connection = setup.connections[1].unwrap();
    assert_eq!(observe(&mut setup, &mut tracking, &pose(20, 0x81, 2)), None);
    assert!(setup.take_sends().is_empty());
    // A high bit of zero reports battery percent, not a released button.
    assert_eq!(observe(&mut setup, &mut tracking, &pose(80, 36, 2)), None);
    assert_eq!(setup.flow.view().stage, Stage::Identify);
    assert!(setup.take_sends().is_empty());
    assert_eq!(
        observe(&mut setup, &mut tracking, &pose(140, 0x80, 2)),
        Some(connection)
    );
    assert_eq!(setup.pending_host, Some(connection));
    assert!(setup.reserves_buttons());
    let sends = setup.take_sends();
    assert_eq!(sends.len(), 3);
    assert!(sends.iter().all(|send| send.connection == connection));
    assert_eq!(setup.flow.view().stage, Stage::Starting);
}

#[test]
fn a_physical_selection_uses_the_same_persistence_gate_as_the_console() {
    let (mut setup, mut tracking) = identify();
    observe(&mut setup, &mut tracking, &pose(20, 0x81, 2));
    assert!(observe(&mut setup, &mut tracking, &pose(140, 0x80, 2)).is_some());
    assert!(
        setup
            .prepare_selected_host(140, || Err(io::ErrorKind::PermissionDenied.into()))
            .is_err()
    );
    assert!(setup.take_sends().is_empty());
    assert!(setup.pending_host.is_none());
    assert_eq!(setup.flow.view().start_sent, StartSent::No);
}

#[test]
fn a_five_second_hold_ending_in_power_off_never_sends_map_commands() {
    let (mut setup, mut tracking) = identify();
    for at_ms in [20, 1_020, 2_020, 3_020, 4_020] {
        assert_eq!(
            observe(&mut setup, &mut tracking, &pose(at_ms, 0x81, 2)),
            None
        );
    }
    let power_off = RawReport {
        mono_us: 5_020_000,
        wall_ms: 0,
        bytes: vec![
            0x28, 0, 0, 0, 0xa1, 0, 0, 0, 2, 0x01, 0x01, 3, b'A', b'P', b'F',
        ],
    };
    assert_eq!(observe(&mut setup, &mut tracking, &power_off), None);
    setup.apply(6_020, SetupInput::Tick);
    assert_eq!(setup.flow.view().stage, Stage::Identify);
    assert!(
        setup
            .take_sends()
            .iter()
            .all(|send| send.kind == openut_runtime::setup::SetupSendKind::Identify)
    );
    assert!(setup.pending_host.is_none());
}

#[test]
fn reports_from_another_identity_cannot_complete_the_short_press() {
    let (mut setup, mut tracking) = identify();
    observe(&mut setup, &mut tracking, &pose(20, 0x81, 2));
    assert_eq!(
        observe(&mut setup, &mut tracking, &pose(140, 0x80, 3)),
        None
    );
    assert_eq!(setup.flow.view().stage, Stage::Identify);
    assert!(setup.take_sends().is_empty());
    assert_eq!(
        observe(&mut setup, &mut tracking, &pose(1_020, 0x80, 2)),
        None
    );
    assert_eq!(setup.flow.view().stage, Stage::Identify);
}

#[test]
fn tracker_buttons_stay_reserved_while_scanning_and_confirming_the_save() {
    let (mut setup, _, _) = super::tests::start_scan(ProgressMode::Timer);
    assert!(setup.reserves_buttons());
    let mut save_at = None;
    for at_ms in 8..300 {
        setup.apply(at_ms, SetupInput::Tick);
        assert!(setup.reserves_buttons());
        if setup.flow.view().stage == Stage::Saving {
            save_at = Some(at_ms);
            break;
        }
    }
    let save_at = save_at.unwrap();
    assert_eq!(setup.flow.view().stage, Stage::Saving);
    let save = setup
        .take_sends()
        .into_iter()
        .find(|send| send.kind == openut_runtime::setup::SetupSendKind::SaveMap)
        .unwrap();
    setup.outcome(save_at + 1, save.seq, SendOutcome::Sent);
    setup.apply(save_at + 12, SetupInput::Tick);
    assert_eq!(setup.flow.view().stage, Stage::SaveUnconfirmed);
    assert!(setup.reserves_buttons());
}

#[test]
fn an_idle_or_disabled_setup_never_starts_from_a_physical_press() {
    let (_sender, console) = mpsc::sync_channel(1);
    let mut setup = SetupRuntime::with_console(SetupConfig::default(), console);
    setup.set_gate(
        0,
        SetupGate {
            feature_enabled: false,
            dongle_present: true,
            hub_running: false,
        },
    );
    let mut tracking = TrackerEvents::trial();
    tracking.start(0);
    observe(&mut setup, &mut tracking, &pose(20, 0x81, 2));
    observe(&mut setup, &mut tracking, &pose(140, 0x80, 2));
    assert!(!setup.reserves_buttons());
    assert_eq!(setup.flow.view().stage, Stage::Idle);
    assert!(setup.take_sends().is_empty());
    assert_eq!(setup.flow.start_block(), Some(Failure::SendingDisabled));
    assert!(setup.flow.has_trackers());
    // The setup pose path also accepts orientation-only/lost tracker reports.
    let connection = setup.connections[1].unwrap();
    setup.apply(
        141,
        SetupInput::Pose {
            connection,
            status: PoseStatus::Lost,
            orientation: None,
        },
    );
    assert!(!setup.reserves_buttons());
}
