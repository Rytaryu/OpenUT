//! Private-data-free device cards for the calibration dashboard.

use std::time::Duration;

use openut_bridge::MAX_DEVICES;
use openut_core::display::UserState;
use openut_core::state::Connection;
use openut_core::tracker::Serial;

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

/// Transient identity facts used only to join the main-window rows to device cards.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrackerRow {
    pub serial: Option<Serial>,
    pub slot: Option<u8>,
    pub connection: Connection,
    pub standby: bool,
    pub state: Option<UserState>,
}

/// An observed dongle tracker. Identity is discarded after building the cards.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrackerDevice {
    pub device: u32,
    pub serial: Option<Serial>,
    pub slot: Option<u8>,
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
        rows: &[TrackerRow],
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
        let rows = &rows[..rows.len().min(MAX_DEVICES)];
        let mut matches = vec![None; rows.len()];
        let mut used = [false; MAX_DEVICES];
        // Reserve every identity match before a slot can claim a device.
        for (index, row) in rows.iter().enumerate() {
            if let Some(serial) = &row.serial
                && let Some(tracker) = trackers.iter().find(|tracker| {
                    tracker.device < MAX_DEVICES as u32
                        && !used[tracker.device as usize]
                        && tracker.serial.as_ref() == Some(serial)
                })
            {
                matches[index] = Some(tracker);
                used[tracker.device as usize] = true;
            }
        }
        for (index, row) in rows.iter().enumerate() {
            if matches[index].is_none()
                && row.connection == Connection::Dongle
                && let Some(slot) = row.slot
                && let Some(tracker) = trackers.iter().find(|tracker| {
                    tracker.device < MAX_DEVICES as u32
                        && !used[tracker.device as usize]
                        && tracker.connected
                        && tracker.slot == Some(slot)
                        && (row.serial.is_none()
                            || tracker.serial.is_none()
                            || row.serial == tracker.serial)
                })
            {
                matches[index] = Some(tracker);
                used[tracker.device as usize] = true;
            }
        }
        for (index, (row, tracker)) in rows.iter().zip(matches).enumerate() {
            let state = if row.state == Some(UserState::Fault) {
                CalibrationDeviceState::Fault
            } else if row.connection != Connection::Dongle || row.standby {
                CalibrationDeviceState::Disconnected
            } else if row.state == Some(UserState::Ok)
                && tracker
                    .is_some_and(|tracker| recent(tracker, now) && tracker.tracking_state == 2)
            {
                CalibrationDeviceState::Tracking
            } else {
                CalibrationDeviceState::Waiting
            };
            cards.trackers[index] = Some(CalibrationDevice {
                kind: CalibrationDeviceKind::Tracker,
                id: tracker.map(|tracker| tracker.device),
                state,
                moving: state != CalibrationDeviceState::Disconnected
                    && tracker.is_some_and(|tracker| moving(tracker, now)),
            });
        }
        let mut extras: Vec<_> = trackers
            .iter()
            .filter(|tracker| {
                tracker.device < MAX_DEVICES as u32
                    && !used[tracker.device as usize]
                    && tracker.connected
                    && recent(tracker, now)
            })
            .collect();
        extras.sort_unstable_by_key(|tracker| (tracker.name_number, tracker.device));
        let mut index = rows.len();
        for tracker in extras {
            if index == MAX_DEVICES {
                break;
            }
            if used[tracker.device as usize] {
                continue;
            }
            used[tracker.device as usize] = true;
            let state = if tracker.tracking_state == 2 {
                CalibrationDeviceState::Tracking
            } else {
                CalibrationDeviceState::Waiting
            };
            cards.trackers[index] = Some(CalibrationDevice {
                kind: CalibrationDeviceKind::Tracker,
                id: Some(tracker.device),
                state,
                moving: moving(tracker, now),
            });
            index += 1;
        }
        cards
    }
}

fn recent(tracker: &TrackerDevice, now: Duration) -> bool {
    now.checked_sub(tracker.last_pose_at)
        .is_some_and(|age| age <= TRACKER_DISCONNECT_AFTER)
}

fn moving(tracker: &TrackerDevice, now: Duration) -> bool {
    tracker.connected
        && recent(tracker, now)
        && matches!(tracker.tracking_state, 2..=4)
        && tracker.moving
}

#[cfg(test)]
mod tests;
