//! Host selection, Wi-Fi retry, and the protocol intents emitted by the runtime.

use openut_core::event::Event;

use crate::{
    LogKind, Output, Runtime, Send, SendKind, SendReason, SendSeq, Slot, SlotPhase, Validity,
};

const INITIAL_COMMANDS: [SendKind; 5] = [
    SendKind::AssignNumber,
    SendKind::Atw,
    SendKind::CameraRate,
    SendKind::SyncClock,
    SendKind::WifiCountry,
];
const WIFI_COMMANDS: [SendKind; 2] = [SendKind::ShareWifi, SendKind::Fw1];

#[derive(Clone, Copy)]
pub(crate) struct Host {
    pub(crate) slot: Slot,
    pub(crate) wifi: HostWifi,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum HostWifi {
    InitialWait(u64),
    RestartWait(u64),
    Available,
    Failed,
}

impl HostWifi {
    pub(crate) const fn deadline(self) -> Option<u64> {
        match self {
            Self::InitialWait(at) | Self::RestartWait(at) => Some(at),
            Self::Available | Self::Failed => None,
        }
    }
}

impl<W> Runtime<W> {
    pub(crate) fn identify_complete(&mut self, slot: Slot, at_ms: u64, output: &mut Vec<Output>) {
        let Some(state) = &mut self.slots[slot.index()] else {
            return;
        };
        if state.phase != SlotPhase::Identifying {
            return;
        }
        state.phase = SlotPhase::ChoosingHost;

        match self.host.map(|host| host.wifi) {
            Some(HostWifi::Failed) => {}
            Some(_) => self.initialize_client(slot, at_ms, output),
            None => {
                self.pick_until_ms
                    .get_or_insert(at_ms.saturating_add(self.config.host_pick_ms));
            }
        }
    }

    pub(crate) fn finish_host_pick(&mut self, at_ms: u64, output: &mut Vec<Output>) {
        self.pick_until_ms = None;
        let host = self
            .slots
            .iter()
            .flatten()
            .filter(|state| state.phase == SlotPhase::ChoosingHost)
            .min_by_key(|state| {
                let priority = if state.claims_host {
                    0
                } else if state.map_ready {
                    1
                } else {
                    2
                };
                (priority, state.target.slot.index())
            })
            .map(|state| state.target.slot);
        if let Some(host) = host {
            self.select_host(host, at_ms, SendReason::HostSelected, output);
            self.initialize_waiting_clients(at_ms, output);
        }
    }

    pub(crate) fn replace_host(&mut self, at_ms: u64, output: &mut Vec<Output>) {
        let replacement = self
            .slots
            .iter()
            .flatten()
            .filter(|state| state.phase.is_client())
            .min_by_key(|state| {
                (
                    state.phase != SlotPhase::Tracking,
                    state.target.slot.index(),
                )
            })
            .map(|state| state.target.slot);
        if let Some(slot) = replacement {
            self.select_host(slot, at_ms, SendReason::HostChanged, output);
            self.initialize_waiting_clients(at_ms, output);
        } else if self
            .slots
            .iter()
            .flatten()
            .any(|state| state.phase == SlotPhase::ChoosingHost)
        {
            self.pick_until_ms = Some(at_ms.saturating_add(self.config.host_pick_ms));
        }
    }

    pub(crate) fn clear_host(&mut self) {
        if self.host.take().is_some() {
            self.host_generation.0 = self.host_generation.0.saturating_add(1);
        }
        if self.host_wifi.take().is_some() {
            self.wifi_generation.0 = self.wifi_generation.0.saturating_add(1);
        }
    }

    fn select_host(
        &mut self,
        slot: Slot,
        at_ms: u64,
        reason: SendReason,
        output: &mut Vec<Output>,
    ) {
        let Some(state) = &mut self.slots[slot.index()] else {
            return;
        };
        let was_initialized = state.phase.is_client();
        state.phase = SlotPhase::StartingHost;
        state.wifi_requested = false;
        self.host_generation.0 = self.host_generation.0.saturating_add(1);
        self.host = Some(Host {
            slot,
            wifi: HostWifi::InitialWait(at_ms.saturating_add(self.config.host_wifi_wait_ms)),
        });
        output.push(Output::Event(Event::HostAssigned {
            tracker: slot.tracker_key(),
        }));
        if !was_initialized {
            self.emit(
                slot,
                &INITIAL_COMMANDS,
                at_ms,
                SendReason::Initialize,
                output,
            );
        }
        self.emit_role(slot, at_ms, reason, output);
    }

    fn initialize_waiting_clients(&mut self, at_ms: u64, output: &mut Vec<Output>) {
        for index in 0..self.slots.len() {
            if let Some(state) = &self.slots[index]
                && state.phase == SlotPhase::ChoosingHost
            {
                self.initialize_client(state.target.slot, at_ms, output);
            }
        }
    }

    fn initialize_client(&mut self, slot: Slot, at_ms: u64, output: &mut Vec<Output>) {
        if let Some(state) = &mut self.slots[slot.index()] {
            state.phase = SlotPhase::StartingClient;
            self.emit(
                slot,
                &INITIAL_COMMANDS,
                at_ms,
                SendReason::Initialize,
                output,
            );
            self.emit_role(slot, at_ms, SendReason::Initialize, output);
        }
    }

    pub(crate) fn host_wifi_deadline(&mut self, at_ms: u64, output: &mut Vec<Output>) {
        let Some(host) = self.host else {
            return;
        };
        match host.wifi {
            HostWifi::InitialWait(_) => self.restart_host(at_ms, output),
            HostWifi::RestartWait(_) => {
                // An expired host can no longer accept any queued role commands.
                self.host_generation.0 = self.host_generation.0.saturating_add(1);
                self.host = Some(Host {
                    slot: host.slot,
                    wifi: HostWifi::Failed,
                });
                output.push(Output::Event(Event::HostWifiTimedOut {
                    host: host.slot.tracker_key(),
                }));
                let target = self.slots[host.slot.index()]
                    .as_ref()
                    .map(|state| state.target);
                Self::log(output, at_ms, target, LogKind::HostWifiUnavailable);
            }
            HostWifi::Available | HostWifi::Failed => {}
        }
    }

    fn restart_host(&mut self, at_ms: u64, output: &mut Vec<Output>) {
        let Some(host) = &mut self.host else {
            return;
        };
        if !matches!(host.wifi, HostWifi::InitialWait(_)) {
            return;
        }
        host.wifi = HostWifi::RestartWait(at_ms.saturating_add(self.config.restart_wait_ms));
        let slot = host.slot;
        output.push(Output::Event(Event::HostWifiQueried {
            host: slot.tracker_key(),
        }));
        let target = self.slots[slot.index()].as_ref().map(|state| state.target);
        Self::log(output, at_ms, target, LogKind::HostRestarted);
        self.emit_role(slot, at_ms, SendReason::HostRestarted, output);
    }

    pub(crate) fn receive_host_wifi(
        &mut self,
        slot: Slot,
        info: W,
        at_ms: u64,
        output: &mut Vec<Output>,
    ) {
        let Some(host) = &mut self.host else {
            return;
        };
        if host.slot != slot || host.wifi == HostWifi::Failed {
            return;
        }
        host.wifi = HostWifi::Available;
        self.host_wifi = Some(info);
        self.wifi_generation.0 = self.wifi_generation.0.saturating_add(1);
        if let Some(state) = &mut self.slots[slot.index()]
            && state.phase == SlotPhase::StartingHost
        {
            state.phase = SlotPhase::Host;
        }
        output.push(Output::Event(Event::HostWifiObtained {
            host: Some(slot.tracker_key()),
        }));
        for index in 0..self.slots.len() {
            if let Some(state) = &self.slots[index]
                && state.wifi_requested
            {
                self.emit_wifi(state.target.slot, at_ms, output);
            }
        }
    }

    pub(crate) fn request_host_wifi(&mut self, slot: Slot, at_ms: u64, output: &mut Vec<Output>) {
        if self.host.is_some_and(|host| host.slot == slot) {
            return;
        }
        let Some(state) = &mut self.slots[slot.index()] else {
            return;
        };
        if !state.phase.is_client() {
            return;
        }
        state.wifi_requested = true;
        if state.phase != SlotPhase::Tracking {
            state.phase = SlotPhase::WaitingForWifi;
        }
        if self.host_wifi.is_some() {
            self.emit_wifi(slot, at_ms, output);
        } else {
            self.restart_host(at_ms, output);
        }
    }

    fn emit_wifi(&mut self, slot: Slot, at_ms: u64, output: &mut Vec<Output>) {
        self.emit(
            slot,
            &WIFI_COMMANDS,
            at_ms,
            SendReason::WifiRequested,
            output,
        );
    }

    pub(crate) fn revalidate_role(&mut self, send: &Send, at_ms: u64, output: &mut Vec<Output>) {
        if !matches!(
            send.kind,
            SendKind::Fw2
                | SendKind::StartHost
                | SendKind::StartClient
                | SendKind::DisableAutoSleep
        ) || self.host.is_none_or(|host| host.wifi == HostWifi::Failed)
        {
            return;
        }
        let slot = send.target.slot;
        let Some(state) = &self.slots[slot.index()] else {
            return;
        };
        if matches!(send.valid, Validity::Connection { conn, .. } if conn == state.connection)
            && state.phase.is_starting()
            && state.role_generation != Some(self.host_generation)
        {
            self.emit_role(slot, at_ms, SendReason::RoleRevalidated, output);
        }
    }

    fn emit_role(&mut self, slot: Slot, at_ms: u64, reason: SendReason, output: &mut Vec<Output>) {
        let Some(state) = &mut self.slots[slot.index()] else {
            return;
        };
        state.role_generation = Some(self.host_generation);
        let mode = if self.host.is_some_and(|host| host.slot == slot) {
            SendKind::StartHost
        } else {
            SendKind::StartClient
        };
        let commands = [SendKind::Fw2, mode, SendKind::DisableAutoSleep];
        self.emit(slot, &commands, at_ms, reason, output);
    }

    fn emit(
        &mut self,
        slot: Slot,
        commands: &[SendKind],
        at_ms: u64,
        reason: SendReason,
        output: &mut Vec<Output>,
    ) {
        let Some(state) = &self.slots[slot.index()] else {
            return;
        };
        for &kind in commands {
            let (host, wifi) = match kind {
                SendKind::AssignNumber
                | SendKind::Atw
                | SendKind::CameraRate
                | SendKind::SyncClock
                | SendKind::WifiCountry => (None, None),
                SendKind::Fw2
                | SendKind::StartHost
                | SendKind::StartClient
                | SendKind::DisableAutoSleep => (Some(self.host_generation), None),
                SendKind::ShareWifi | SendKind::Fw1 => {
                    (Some(self.host_generation), Some(self.wifi_generation))
                }
                SendKind::Pairing(_) => continue,
            };
            let Some(next) = self.next_send.0.checked_add(1) else {
                break;
            };
            self.next_send = SendSeq(next);
            output.push(Output::Send(Send {
                seq: self.next_send,
                kind,
                reason,
                target: state.target,
                valid: Validity::Connection {
                    conn: state.connection,
                    host,
                    wifi,
                },
                at_ms,
            }));
        }
    }
}
