//! Private-data-free device cards for the calibration dashboard.

use std::time::Duration;

use openut_bridge::MAX_DEVICES;

use super::ControllerHand;

const TRACKER_DISCONNECT_AFTER: Duration = Duration::from_secs(3);
const TRACKING_RUNNING_OK: i64 = 200;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CalibrationDeviceKind {
    LeftController,
    RightController,
    Tracker,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CalibrationDeviceState {
    Tracking,
    Waiting,
    Fault,
    Disconnected,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CalibrationDevice {
    pub kind: CalibrationDeviceKind,
    pub id: Option<u32>,
    pub state: CalibrationDeviceState,
    pub moving: bool,
}

impl CalibrationDevice {
    const fn absent(kind: CalibrationDeviceKind) -> Self {
        Self {
            kind,
            id: None,
            state: CalibrationDeviceState::Disconnected,
            moving: false,
        }
    }
}

/// The latest SteamVR slot flags, including controllers without a usable pose.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ControllerDevice {
    pub device: u32,
    pub hand: Option<ControllerHand>,
    pub connected: bool,
    pub valid: bool,
    pub tracking_result: i64,
    pub moving: bool,
}

/// An observed dongle tracker, identified only by its per-run device number.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TrackerDevice {
    pub device: u32,
    pub name_number: u64,
    pub connected: bool,
    pub last_pose_at: Duration,
    pub tracking_state: u8,
    pub moving: bool,
}

/// Bounded and copyable so every calibration state can carry the same snapshot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CalibrationDevices {
    pub controllers: [CalibrationDevice; 2],
    pub trackers: [Option<CalibrationDevice>; MAX_DEVICES],
}

impl Default for CalibrationDevices {
    fn default() -> Self {
        Self {
            controllers: [
                CalibrationDevice::absent(CalibrationDeviceKind::LeftController),
                CalibrationDevice::absent(CalibrationDeviceKind::RightController),
            ],
            trackers: [None; MAX_DEVICES],
        }
    }
}

impl CalibrationDevices {
    pub fn build(
        controllers: &[ControllerDevice],
        trackers: &[TrackerDevice],
        now: Duration,
    ) -> Self {
        let mut cards = Self::default();
        for (index, hand) in [ControllerHand::Left, ControllerHand::Right]
            .into_iter()
            .enumerate()
        {
            let Some(controller) = controllers
                .iter()
                .filter(|controller| controller.hand == Some(hand))
                .min_by_key(|controller| controller.device)
            else {
                continue;
            };
            let state = if !controller.connected {
                CalibrationDeviceState::Disconnected
            } else if controller.valid && controller.tracking_result == TRACKING_RUNNING_OK {
                CalibrationDeviceState::Tracking
            } else {
                CalibrationDeviceState::Waiting
            };
            cards.controllers[index] = CalibrationDevice {
                id: Some(controller.device),
                state,
                moving: state == CalibrationDeviceState::Tracking && controller.moving,
                ..cards.controllers[index]
            };
        }
        let mut sorted: Vec<_> = trackers
            .iter()
            .copied()
            .filter(|tracker| tracker.device < MAX_DEVICES as u32)
            .take(MAX_DEVICES)
            .collect();
        sorted.sort_unstable_by_key(|tracker| (tracker.name_number, tracker.device));
        for (index, tracker) in sorted.into_iter().enumerate() {
            let connected = tracker.connected
                && now
                    .checked_sub(tracker.last_pose_at)
                    .is_some_and(|age| age <= TRACKER_DISCONNECT_AFTER);
            let state = if !connected {
                CalibrationDeviceState::Disconnected
            } else if tracker.tracking_state == 2 {
                CalibrationDeviceState::Tracking
            } else {
                CalibrationDeviceState::Waiting
            };
            cards.trackers[index] = Some(CalibrationDevice {
                kind: CalibrationDeviceKind::Tracker,
                id: Some(tracker.device),
                state,
                moving: state == CalibrationDeviceState::Tracking && tracker.moving,
            });
        }
        cards
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn controller(device: u32, hand: Option<ControllerHand>) -> ControllerDevice {
        ControllerDevice {
            device,
            hand,
            connected: true,
            valid: true,
            tracking_result: TRACKING_RUNNING_OK,
            moving: true,
        }
    }

    #[test]
    fn controller_cards_keep_both_roles_choose_lowest_slot_and_preserve_raw_status() {
        let absent = CalibrationDevices::default();
        assert_eq!(
            absent.controllers[0].kind,
            CalibrationDeviceKind::LeftController
        );
        assert_eq!(
            absent.controllers[1].kind,
            CalibrationDeviceKind::RightController
        );
        assert!(absent.controllers.iter().all(|card| card.id.is_none() && card.state == CalibrationDeviceState::Disconnected));

        let mut inputs = [
            controller(5, Some(ControllerHand::Left)),
            controller(3, Some(ControllerHand::Left)),
            controller(1, None),
            controller(4, Some(ControllerHand::Right)),
        ];
        let cards = CalibrationDevices::build(&inputs, &[], Duration::ZERO);
        assert_eq!(cards.controllers[0].id, Some(3));
        assert_eq!(cards.controllers[1].id, Some(4));
        assert_eq!(cards.controllers[0].state, CalibrationDeviceState::Tracking);
        inputs[1].connected = false;
        inputs[3].tracking_result = 201;
        let changed = CalibrationDevices::build(&inputs, &[], Duration::ZERO);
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
            CalibrationDevices::build(&inputs, &[], Duration::ZERO).controllers[1].state,
            CalibrationDeviceState::Waiting
        );
        assert_ne!(changed, cards);
    }

    #[test]
    fn tracker_order_uses_persistent_name_numbers_and_exact_three_second_boundary() {
        let now = Duration::from_secs(10);
        let inputs = [
            TrackerDevice {
                device: 0,
                name_number: 12,
                connected: true,
                last_pose_at: Duration::from_secs(7),
                tracking_state: 2,
                moving: true,
            },
            TrackerDevice {
                device: 1,
                name_number: 2,
                connected: true,
                last_pose_at: now,
                tracking_state: 3,
                moving: true,
            },
        ];
        let cards = CalibrationDevices::build(&[], &inputs, now);
        let first = cards.trackers[0].unwrap();
        let second = cards.trackers[1].unwrap();
        assert_eq!(
            (first.id, first.state),
            (Some(1), CalibrationDeviceState::Waiting)
        );
        assert!(!first.moving);
        assert_eq!(
            (second.id, second.state),
            (Some(0), CalibrationDeviceState::Tracking)
        );
        let later = CalibrationDevices::build(&[], &inputs, now + Duration::from_nanos(1));
        assert_eq!(
            later.trackers[1].unwrap().state,
            CalibrationDeviceState::Disconnected
        );
        assert_eq!(later.trackers[1].unwrap().id, Some(0));
        assert!(!later.trackers[1].unwrap().moving);
        assert!(
            later
                .trackers
                .iter()
                .flatten()
                .all(|card| card.state != CalibrationDeviceState::Fault)
        );
        assert!(later.trackers[2..].iter().all(Option::is_none));
    }
}
