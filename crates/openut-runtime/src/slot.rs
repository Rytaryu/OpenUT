//! State tied to one connection in a dongle slot.

use openut_core::event::Event;
use openut_core::tracker::Serial;

use crate::{ConnId, HostGen, Target};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SlotPhase {
    Empty,
    Attached,
    Identifying,
    ChoosingHost,
    StartingHost,
    Host,
    StartingClient,
    WaitingForWifi,
    WaitingForMap,
    Tracking,
}

impl SlotPhase {
    pub(crate) const fn is_client(self) -> bool {
        matches!(
            self,
            Self::StartingClient | Self::WaitingForWifi | Self::WaitingForMap | Self::Tracking
        )
    }

    pub(crate) const fn is_starting(self) -> bool {
        matches!(self, Self::StartingHost | Self::StartingClient)
    }
}

pub(crate) struct SlotState {
    pub(crate) target: Target,
    pub(crate) connection: ConnId,
    pub(crate) phase: SlotPhase,
    pub(crate) connection_observed: bool,
    pub(crate) identify_until_ms: Option<u64>,
    pub(crate) claims_host: bool,
    pub(crate) map_ready: bool,
    pub(crate) wifi_requested: bool,
    pub(crate) role_generation: Option<HostGen>,
    pub(crate) serial: Option<Serial>,
    pub(crate) firmware: Option<String>,
}

impl SlotState {
    pub(crate) fn new(target: Target, connection: ConnId, identify_until_ms: u64) -> Self {
        Self {
            target,
            connection,
            phase: SlotPhase::Identifying,
            connection_observed: true,
            identify_until_ms: Some(identify_until_ms),
            claims_host: false,
            map_ready: false,
            wifi_requested: false,
            role_generation: None,
            serial: None,
            firmware: None,
        }
    }

    pub(crate) fn attached(target: Target, connection: ConnId) -> Self {
        Self {
            phase: SlotPhase::Attached,
            connection_observed: false,
            identify_until_ms: None,
            ..Self::new(target, connection, 0)
        }
    }

    pub(crate) fn serial_known(&self) -> Option<Event> {
        Some(Event::SerialKnown {
            tracker: self.target.slot.tracker_key(),
            serial: self.serial.clone()?,
            hub_number: None,
            firmware: self.firmware.clone(),
        })
    }
}
