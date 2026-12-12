use super::*;

fn tracker(device: u32, serial: Option<&str>, slot: Option<u8>) -> TrackerDevice {
    TrackerDevice {
        device,
        serial: serial.map(|value| Serial(value.to_owned())),
        slot,
        name_number: u64::from(device) + 1,
        connected: true,
        last_pose_at: Duration::from_secs(10),
        tracking_state: 2,
        moving: true,
    }
}

fn row(serial: Option<&str>, slot: Option<u8>) -> TrackerRow {
    TrackerRow {
        serial: serial.map(|value| Serial(value.to_owned())),
        slot,
        connection: Connection::Dongle,
        standby: false,
        state: Some(UserState::Ok),
    }
}

fn ids(cards: CalibrationDevices) -> Vec<Option<u32>> {
    cards
        .trackers
        .into_iter()
        .flatten()
        .map(|card| card.id)
        .collect()
}

#[test]
fn controller_cards_keep_both_roles_choose_lowest_slot_and_preserve_raw_status() {
    let controller = |device, hand| ControllerDevice {
        device,
        hand,
        connected: true,
        valid: true,
        tracking_result: TRACKING_RUNNING_OK,
        moving: true,
    };
    let mut inputs = [
        controller(5, Some(ControllerHand::Left)),
        controller(3, Some(ControllerHand::Left)),
        controller(1, None),
        controller(4, Some(ControllerHand::Right)),
    ];
    let cards = CalibrationDevices::build(&inputs, &[], &[], Duration::ZERO);
    assert_eq!(cards.controllers[0].id, Some(3));
    assert_eq!(cards.controllers[1].id, Some(4));
    assert!(
        cards
            .controllers
            .iter()
            .all(|card| card.state == CalibrationDeviceState::Tracking)
    );
    inputs[1].connected = false;
    inputs[3].tracking_result = 201;
    let changed = CalibrationDevices::build(&inputs, &[], &[], Duration::ZERO);
    assert_eq!(
        changed.controllers[0].state,
        CalibrationDeviceState::Disconnected
    );
    assert_eq!(
        changed.controllers[1].state,
        CalibrationDeviceState::Waiting
    );
    assert!(changed.controllers.iter().all(|card| !card.moving));
    inputs[3].tracking_result = TRACKING_RUNNING_OK;
    inputs[3].valid = false;
    assert_eq!(
        CalibrationDevices::build(&inputs, &[], &[], Duration::ZERO).controllers[1].state,
        CalibrationDeviceState::Waiting
    );
    assert!(
        CalibrationDevices::default()
            .controllers
            .iter()
            .all(|card| card.id.is_none() && card.state == CalibrationDeviceState::Disconnected)
    );
}

#[test]
fn main_rows_keep_identity_order_and_never_seen_trackers() {
    let rows = [
        row(Some("SYNTHETIC_A"), Some(2)),
        row(Some("SYNTHETIC_B"), Some(0)),
        TrackerRow {
            connection: Connection::Disconnected,
            ..row(Some("SYNTHETIC_C"), None)
        },
        row(None, Some(1)),
    ];
    let mut trackers = [
        tracker(0, Some("SYNTHETIC_B"), Some(0)),
        tracker(1, Some("SYNTHETIC_A"), Some(2)),
        tracker(2, None, Some(1)),
    ];
    trackers[0].name_number = 1;
    trackers[1].name_number = 9;
    let cards = CalibrationDevices::build(&[], &rows, &trackers, Duration::from_secs(10));
    assert_eq!(ids(cards), [Some(1), Some(0), None, Some(2)]);
    let unseen = cards.trackers[2].unwrap();
    assert_eq!(unseen.state, CalibrationDeviceState::Disconnected);
    assert!(!unseen.moving);
}

#[test]
fn row_states_use_fault_first_then_connection_then_fresh_tracking() {
    use CalibrationDeviceState::{Disconnected, Fault, Tracking, Waiting};
    let now = Duration::from_secs(10);
    let mut device = tracker(0, Some("SYNTHETIC_A"), Some(0));
    device.last_pose_at = Duration::from_secs(7);
    for (connection, standby, state, tracking, age_extra, expected) in [
        (
            Connection::Disconnected,
            false,
            Some(UserState::Fault),
            2,
            0,
            Fault,
        ),
        (Connection::Usb, true, Some(UserState::Fault), 2, 0, Fault),
        (
            Connection::Disconnected,
            false,
            Some(UserState::Ok),
            2,
            0,
            Disconnected,
        ),
        (
            Connection::Usb,
            false,
            Some(UserState::Ok),
            2,
            0,
            Disconnected,
        ),
        (
            Connection::Dongle,
            true,
            Some(UserState::Ok),
            2,
            0,
            Disconnected,
        ),
        (
            Connection::Dongle,
            false,
            Some(UserState::Ok),
            2,
            0,
            Tracking,
        ),
        (
            Connection::Dongle,
            false,
            Some(UserState::Ok),
            2,
            1,
            Waiting,
        ),
        (
            Connection::Dongle,
            false,
            Some(UserState::Waiting),
            2,
            0,
            Waiting,
        ),
        (Connection::Dongle, false, None, 2, 0, Waiting),
        (
            Connection::Dongle,
            false,
            Some(UserState::Ok),
            3,
            0,
            Waiting,
        ),
    ] {
        let input = TrackerRow {
            connection,
            standby,
            state,
            ..row(Some("SYNTHETIC_A"), Some(0))
        };
        device.tracking_state = tracking;
        let cards = CalibrationDevices::build(
            &[],
            &[input],
            &[device.clone()],
            now + Duration::from_nanos(age_extra),
        );
        let card = cards.trackers[0].unwrap();
        assert_eq!(
            card.state, expected,
            "connection={connection:?} standby={standby} state={state:?}"
        );
        assert_eq!(card.id, Some(0));
        assert_eq!(
            card.moving,
            expected != Disconnected && age_extra == 0 && matches!(tracking, 2..=4)
        );
    }
    let cards = CalibrationDevices::build(&[], &[row(Some("SYNTHETIC_UNSEEN"), Some(1))], &[], now);
    assert_eq!(cards.trackers[0].unwrap().state, Waiting);
    assert_eq!(cards.trackers[0].unwrap().id, None);
}

#[test]
fn waiting_and_fault_cards_move_but_disconnected_or_invalid_poses_do_not() {
    let now = Duration::from_secs(10);
    for tracking_state in [2, 3, 4, 0, 1, u8::MAX] {
        for (state, connection, expected_card) in [
            (
                Some(UserState::Waiting),
                Connection::Dongle,
                CalibrationDeviceState::Waiting,
            ),
            (
                Some(UserState::Fault),
                Connection::Dongle,
                CalibrationDeviceState::Fault,
            ),
            (
                Some(UserState::Ok),
                Connection::Disconnected,
                CalibrationDeviceState::Disconnected,
            ),
        ] {
            let input = TrackerRow {
                state,
                connection,
                ..row(Some("SYNTHETIC_A"), Some(0))
            };
            let device = TrackerDevice {
                tracking_state,
                ..tracker(0, Some("SYNTHETIC_A"), Some(0))
            };
            let cards = CalibrationDevices::build(&[], &[input], &[device], now);
            let card = cards.trackers[0].unwrap();
            assert_eq!(card.state, expected_card);
            assert_eq!(
                card.moving,
                expected_card != CalibrationDeviceState::Disconnected
                    && matches!(tracking_state, 2..=4)
            );
        }
    }
    let device = TrackerDevice {
        tracking_state: 4,
        ..tracker(0, None, Some(0))
    };
    let extras = CalibrationDevices::build(&[], &[], &[device], now);
    assert_eq!(
        extras.trackers[0].unwrap().state,
        CalibrationDeviceState::Waiting
    );
    assert!(extras.trackers[0].unwrap().moving);
}

#[test]
fn serial_matches_reserve_devices_before_slot_fallback_and_survive_disconnection() {
    let rows = [
        row(None, Some(1)),
        row(Some("SYNTHETIC_A"), Some(2)),
        row(Some("SYNTHETIC_B"), Some(0)),
    ];
    let trackers = [
        tracker(0, Some("SYNTHETIC_A"), Some(1)),
        tracker(1, Some("SYNTHETIC_B"), Some(0)),
        tracker(2, None, Some(2)),
    ];
    let now = Duration::from_secs(10);
    let cards = CalibrationDevices::build(&[], &rows, &trackers, now);
    assert_eq!(ids(cards), [None, Some(0), Some(1), Some(2)]);
    let fallback = CalibrationDevices::build(
        &[],
        &[row(Some("SYNTHETIC_LATE"), Some(2))],
        &trackers[2..],
        now,
    );
    assert_eq!(ids(fallback), [Some(2)]);
    let different = CalibrationDevices::build(
        &[],
        &[row(Some("SYNTHETIC_OTHER"), Some(1))],
        &trackers[..1],
        now,
    );
    assert_eq!(ids(different), [None, Some(0)]);
    let mut offline = trackers[0].clone();
    offline.connected = false;
    offline.slot = None;
    let disconnected = TrackerRow {
        connection: Connection::Disconnected,
        ..row(Some("SYNTHETIC_A"), Some(4))
    };
    let cards = CalibrationDevices::build(&[], &[disconnected], &[offline.clone()], now);
    assert_eq!(ids(cards), [Some(0)]);
    assert_eq!(
        cards.trackers[0].unwrap().state,
        CalibrationDeviceState::Disconnected
    );
    assert!(
        CalibrationDevices::build(&[], &[row(None, Some(1))], &[offline], now).trackers[0]
            .unwrap()
            .id
            .is_none()
    );
}

#[test]
fn unmatched_devices_are_fresh_connected_sorted_extras_and_total_capacity_is_bounded() {
    let now = Duration::from_secs(10);
    let mut trackers: Vec<_> = (0..8).map(|id| tracker(id, None, None)).collect();
    for device in &mut trackers {
        device.name_number = 8 - u64::from(device.device);
    }
    let rows: Vec<_> = (0..6).map(|_| row(None, None)).collect();
    assert_eq!(
        ids(CalibrationDevices::build(&[], &rows, &trackers, now)),
        [None, None, None, None, None, None, Some(7), Some(6)]
    );
    trackers[7].connected = false;
    trackers[6].last_pose_at = Duration::from_secs(6);
    trackers[5].last_pose_at = Duration::from_secs(7);
    trackers[4].tracking_state = 3;
    let extras = CalibrationDevices::build(&[], &[], &trackers, now);
    assert_eq!(
        ids(extras),
        [Some(5), Some(4), Some(3), Some(2), Some(1), Some(0)]
    );
    assert!(
        extras
            .trackers
            .iter()
            .flatten()
            .all(|card| card.state != CalibrationDeviceState::Fault)
    );
    assert_eq!(
        extras.trackers[1].unwrap().state,
        CalibrationDeviceState::Waiting
    );
    assert_eq!(
        ids(CalibrationDevices::build(
            &[],
            &[],
            &trackers,
            now + Duration::from_nanos(1)
        )),
        [Some(4), Some(3), Some(2), Some(1), Some(0)]
    );
    assert_eq!(
        CalibrationDevices::build(&[], &vec![row(None, None); 12], &trackers, now)
            .trackers
            .iter()
            .flatten()
            .count(),
        8
    );
}

#[test]
fn transient_identity_is_redacted_and_never_reaches_cards() {
    let serial = "SYNTHETIC_PRIVATE_SERIAL_CANARY";
    let rows = [row(Some(serial), Some(0))];
    let trackers = [tracker(0, Some(serial), Some(0))];
    let cards = CalibrationDevices::build(&[], &rows, &trackers, Duration::from_secs(10));
    for debug in [
        format!("{rows:?}"),
        format!("{trackers:?}"),
        format!("{cards:?}"),
    ] {
        assert!(!debug.contains(serial));
    }
    assert_eq!(ids(cards), [Some(0)]);
}
