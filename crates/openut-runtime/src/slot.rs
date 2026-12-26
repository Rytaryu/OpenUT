//! State tied to one connection in a dongle slot.

use openut_core::event::Event;
use openut_core::tracker::Serial;

use crate::standby::LossCount;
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
    Departing,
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
    pub(crate) identified: bool,
    pub(crate) connected_at_ms: u64,
    pub(crate) identity_field_count: u64,
    pub(crate) last_identity_field_ms: Option<u64>,
    pub(crate) identify_stalled: bool,
    pub(crate) standby: bool,
    pub(crate) claims_host: bool,
    pub(crate) map_ready: bool,
    pub(crate) wifi_requested: bool,
    pub(crate) wifi_request_logged: bool,
    pub(crate) client_waiting: bool,
    pub(crate) depart_until_ms: Option<u64>,
    pub(crate) ever_wc1: bool,
    pub(crate) inherited: bool,
    pub(crate) handoff_wc1: Option<bool>,
    pub(crate) handover_wait: Option<HandoverWait>,
    pub(crate) client_attempt: Option<ClientAttempt>,
    pub(crate) wifi_failed_reported: bool,
    pub(crate) role_generation: Option<HostGen>,
    pub(crate) loss: LossCount,
    pub(crate) serial: Option<Serial>,
    pub(crate) firmware: Option<String>,
}

pub(crate) struct HandoverWait {
    pub(crate) host: HostGen,
    pub(crate) deadline_ms: u64,
}

pub(crate) struct ClientAttempt {
    pub(crate) host: HostGen,
    pub(crate) deadline_ms: Option<u64>,
    pub(crate) relinks: u8,
    pub(crate) exhausted: bool,
}

impl SlotState {
    pub(crate) fn new(target: Target, connection: ConnId, connected_at_ms: u64) -> Self {
        Self {
            target,
            connection,
            phase: SlotPhase::Identifying,
            connection_observed: true,
            identified: false,
            connected_at_ms,
            identity_field_count: 0,
            last_identity_field_ms: None,
            identify_stalled: false,
            standby: false,
            claims_host: false,
            map_ready: false,
            wifi_requested: false,
            wifi_request_logged: false,
            client_waiting: false,
            depart_until_ms: None,
            ever_wc1: false,
            inherited: false,
            handoff_wc1: None,
            handover_wait: None,
            client_attempt: None,
            wifi_failed_reported: false,
            role_generation: None,
            loss: LossCount::default(),
            serial: None,
            firmware: None,
        }
    }

    pub(crate) fn attached(target: Target, connection: ConnId) -> Self {
        Self {
            phase: SlotPhase::Attached,
            connection_observed: false,
            identified: true,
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
