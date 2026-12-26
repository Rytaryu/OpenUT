//! Host selection, Wi-Fi retry, and the protocol intents emitted by the runtime.

use openut_core::event::Event;

use crate::setup::SetupConnection;
use crate::slot::{ClientAttempt, HandoverWait};
use crate::{
    ConnId, IdentifyCompletion, LogKind, Output, Runtime, Send, SendKind, SendReason, SendSeq,
    Slot, SlotPhase, Validity,
};

const INITIAL_COMMANDS: [SendKind; 5] = [
    SendKind::AssignNumber,
    SendKind::Atw,
    SendKind::CameraRate,
    SendKind::SyncClock,
    SendKind::WifiCountry,
];
const WIFI_COMMANDS: [SendKind; 2] = [SendKind::ShareWifi, SendKind::Fw1];
const CLIENT_LINK_WAIT_MS: u64 = 5_000;
const HOST_SWITCH_WAIT_MS: u64 = 8_000;
const HOST_QUERY_WAIT_MS: u64 = 2_000;

#[derive(Clone, Copy)]
pub(crate) struct Host {
    pub(crate) slot: Slot,
    pub(crate) wifi: HostWifi,
    // Capture the connections that had joined the previous host before replacement.
    pub(crate) handover_clients: Option<[Option<ConnId>; Slot::COUNT]>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum HostWifi {
    InitialWait(u64),
    RestartWait(u64),
    Setup,
    Available,
    Failed,
    Inherited,
    QueryWait {
        started_at_ms: u64,
        deadline_ms: u64,
    },
    QueryFailed,
}

impl HostWifi {
    pub(crate) const fn deadline(self) -> Option<u64> {
        match self {
            Self::InitialWait(at) | Self::RestartWait(at) => Some(at),
            Self::QueryWait { deadline_ms, .. } => Some(deadline_ms),
            Self::Setup | Self::Available | Self::Failed | Self::Inherited | Self::QueryFailed => {
                None
            }
        }
    }
}

impl<W> Runtime<W> {
    /// Adopt only handoff rows verified against this exact passive connection.
    /// A client row alone cannot establish the previous launch's host.
    pub fn inherit_connection(
        &mut self,
        at_ms: u64,
        slot: Slot,
        conn: ConnId,
        host: bool,
        wifi_connected: bool,
    ) -> Vec<Output> {
        let Some(state) = self.slots[slot.index()].as_mut().filter(|state| {
            state.connection == conn
                && !state.connection_observed
                && state.phase != SlotPhase::Departing
        }) else {
            return Vec::new();
        };
        self.now_ms = self.now_ms.max(at_ms);
        state.handoff_wc1 = Some(!host && wifi_connected);
        if !self.config.handoff_roles {
            if host {
                self.mark_inherited_host(slot, conn);
            }
            return Vec::new();
        }
        if host {
            // A late handoff must never replace a host selected by this process.
            if self.host.is_some() {
                return Vec::new();
            }
            self.host_generation.0 = self.host_generation.0.saturating_add(1);
            self.inherited_host = Some((slot, conn));
            self.host = Some(Host {
                slot,
                wifi: HostWifi::Inherited,
                handover_clients: None,
            });
            // The verified slot has not been removed or replaced above.
            let Some(state) = self.slots[slot.index()].as_mut() else {
                return Vec::new();
            };
            state.phase = SlotPhase::Host;
            state.inherited = true;
            state.ever_wc1 = false;
            state.client_waiting = false;
            state.wifi_requested = false;
        }
        let Some(inherited_host) = self.host.filter(|host| {
            self.slots[host.slot.index()]
                .as_ref()
                .is_some_and(|state| state.inherited)
        }) else {
            return Vec::new();
        };
        for state in self.slots.iter_mut().flatten() {
            if state.target.slot == inherited_host.slot
                || state.connection_observed
                || state.phase == SlotPhase::Departing
            {
                continue;
            }
            let Some(wc1) = state.handoff_wc1 else {
                continue;
            };
            state.inherited = true;
            state.ever_wc1 |= wc1;
            state.phase = if state.wifi_requested {
                SlotPhase::WaitingForWifi
            } else {
                SlotPhase::Tracking
            };
            state.client_waiting = state.wifi_requested && !state.ever_wc1;
        }
        let mut output = Vec::new();
        self.query_inherited_host(self.now_ms, &mut output);
        output
    }

    /// Suppress client retries while setup owns either endpoint of the link.
    pub fn set_setup_control(
        &mut self,
        at_ms: u64,
        connection: Option<SetupConnection>,
    ) -> Vec<Output> {
        self.active_setup_host = connection.filter(|connection| {
            self.setup_connection(connection.target.slot) == Some(*connection)
        });
        self.now_ms = self.now_ms.max(at_ms);
        self.refresh_client_attempts(self.now_ms);
        Vec::new()
    }

    /// Current tracker identity and connection epoch for setup observations.
    pub fn setup_connection(&self, slot: Slot) -> Option<SetupConnection> {
        let state = self.slots[slot.index()].as_ref()?;
        Some(SetupConnection {
            target: state.target,
            conn: state.connection,
        })
    }

    /// Keep the existing host until the setup start may have reached the device.
    /// Retire queued role commands before allowing this setup's first send.
    pub fn prepare_setup_host(&mut self, at_ms: u64, connection: SetupConnection) {
        let slot = connection.target.slot;
        if !self.running
            || self.has_attached()
            || self.has_inherited_connections()
            || self.pending_setup_host == Some(connection)
            || self.setup_connection(slot) != Some(connection)
        {
            return;
        }
        self.now_ms = self.now_ms.max(at_ms);
        self.pending_setup_host = Some(connection);
        self.host_generation.0 = self.host_generation.0.saturating_add(1);
        self.refresh_client_attempts(self.now_ms);
    }

    /// Resume ordinary host selection after all start commands were dropped.
    pub fn release_setup_host(&mut self, at_ms: u64) -> Vec<Output> {
        let Some(connection) = self.pending_setup_host.take() else {
            return Vec::new();
        };
        let mut outputs = self.advance_to(at_ms);
        if self.host.is_none() && self.pick_until_ms.is_none() {
            self.replace_host(self.now_ms, &mut outputs);
        }
        if self.host.is_some_and(|host| host.wifi != HostWifi::Failed)
            && let Some(state) = &self.slots[connection.target.slot.index()]
        {
            let slot = state.target.slot;
            if state.phase == SlotPhase::ChoosingHost {
                self.initialize_client(slot, self.now_ms, &mut outputs);
            } else if state.phase.is_starting() && state.role_generation.is_none() {
                self.emit_role(slot, self.now_ms, SendReason::RoleRevalidated, &mut outputs);
            }
        }
        self.refresh_client_attempts(self.now_ms);
        outputs
    }

    pub(crate) fn setup_controls_slot(&self, slot: Slot) -> bool {
        self.pending_setup_host
            .is_some_and(|connection| connection.target.slot == slot)
    }

    /// Commit the prepared host after a setup start may have reached the device.
    /// Setup starts this host itself. K4 may only restart the previous host as a client.
    pub fn select_setup_host(&mut self, at_ms: u64, connection: SetupConnection) -> Vec<Output> {
        let slot = connection.target.slot;
        if self.pending_setup_host != Some(connection)
            || self.has_attached()
            || self.has_inherited_connections()
            || self.setup_connection(slot) != Some(connection)
        {
            return Vec::new();
        }

        self.pending_setup_host = None;
        let at_ms = at_ms.max(self.now_ms);
        self.now_ms = at_ms;
        self.pick_until_ms = None;
        self.pick_claims_only = false;
        let previous = self.host;
        let unchanged = previous.is_some_and(|host| host.slot == slot);
        if !unchanged {
            self.clear_host();
        }
        self.host_generation.0 = self.host_generation.0.saturating_add(1);
        let wifi = if unchanged && self.host_wifi.is_some() {
            HostWifi::Available
        } else {
            HostWifi::Setup
        };
        self.inherited_host = None;
        self.host = Some(Host {
            slot,
            wifi,
            handover_clients: None,
        });
        if let Some(selected) = &mut self.slots[slot.index()] {
            if !unchanged {
                selected.phase = SlotPhase::StartingHost;
            }
            selected.wifi_requested = false;
            selected.client_waiting = false;
            // Pending K4 role sends for this host must neither run nor be revalidated.
            selected.role_generation = Some(self.host_generation);
        }

        if unchanged {
            self.refresh_client_attempts(at_ms);
            return Vec::new();
        }
        let mut outputs = vec![Output::Event(Event::HostAssigned {
            tracker: slot.tracker_key(),
        })];
        if let Some(previous_slot) = previous.map(|host| host.slot)
            && let Some(previous_state) = &mut self.slots[previous_slot.index()]
        {
            previous_state.phase = SlotPhase::StartingClient;
            previous_state.wifi_requested = false;
            previous_state.client_waiting = true;
            self.emit_role(previous_slot, at_ms, SendReason::HostChanged, &mut outputs);
        }
        self.initialize_waiting_clients(at_ms, &mut outputs);
        self.refresh_client_attempts(at_ms);
        outputs
    }

    pub(crate) fn identify_complete(&mut self, slot: Slot, at_ms: u64, output: &mut Vec<Output>) {
        let Some(state) = &mut self.slots[slot.index()] else {
            return;
        };
        if state.phase != SlotPhase::Identifying {
            return;
        }
        let target = state.target;
        let elapsed_ms = at_ms.saturating_sub(state.connected_at_ms);
        state.identified = true;
        state.phase = SlotPhase::ChoosingHost;
        Self::log(
            output,
            at_ms,
            Some(target),
            LogKind::IdentifyCompleted {
                reason: IdentifyCompletion::EndMarker,
                elapsed_ms,
            },
        );

        if self.setup_controls_slot(slot) && self.host.is_some() {
            return;
        }

        match self.host.map(|host| host.wifi) {
            Some(HostWifi::Failed) => {}
            Some(_) => self.initialize_client(slot, at_ms, output),
            None => {
                if self.pick_until_ms.is_some() {
                    return;
                }
                if self.has_attached() {
                    self.finish_host_pick(at_ms, output);
                } else {
                    self.pick_claims_only = false;
                    self.pick_until_ms = Some(at_ms.saturating_add(self.config.host_pick_ms));
                }
            }
        }
    }

    pub(crate) fn finish_host_pick(&mut self, at_ms: u64, output: &mut Vec<Output>) {
        self.pick_until_ms = None;
        let claims_only = std::mem::take(&mut self.pick_claims_only);
        if self.host.is_some() {
            self.initialize_waiting_clients(at_ms, output);
            return;
        }
        if self.has_attached() || claims_only {
            // Only a fresh connection explicitly reporting its previous host
            // role can resolve the unknown host. Missing claims stay clients.
            let host = self
                .slots
                .iter()
                .flatten()
                .find(|state| state.phase == SlotPhase::ChoosingHost && state.claims_host)
                .map(|state| state.target.slot);
            if let Some(host) = host {
                self.select_host(host, at_ms, SendReason::HostSelected, output);
            }
            self.initialize_waiting_clients(at_ms, output);
            return;
        }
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
        if self.pending_setup_host.is_some() {
            return;
        }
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
            if self.has_attached() {
                self.finish_host_pick(at_ms, output);
            } else {
                self.pick_claims_only = false;
                self.pick_until_ms = Some(at_ms.saturating_add(self.config.host_pick_ms));
            }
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
        let handover_clients =
            (reason == SendReason::HostChanged).then(|| self.joined_clients(None));
        let Some(state) = self.slots[slot.index()]
            .as_mut()
            .filter(|state| !matches!(state.phase, SlotPhase::Attached | SlotPhase::Departing))
        else {
            return;
        };
        let was_initialized = state.phase.is_client();
        let wifi_wait_ms = if reason == SendReason::HostChanged || !state.claims_host {
            HOST_SWITCH_WAIT_MS
        } else {
            self.config.host_wifi_wait_ms
        };
        state.phase = SlotPhase::StartingHost;
        state.wifi_requested = false;
        state.client_waiting = false;
        state.client_attempt = None;
        self.host_generation.0 = self.host_generation.0.saturating_add(1);
        self.inherited_host = None;
        self.host = Some(Host {
            slot,
            wifi: HostWifi::InitialWait(at_ms.saturating_add(wifi_wait_ms)),
            handover_clients,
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

    /// Connections which have joined the host's Wi-Fi. A tracked host is in the
    /// same phase as its tracked clients, so a caller which keeps it names it.
    pub(crate) fn joined_clients(&self, host: Option<Slot>) -> [Option<ConnId>; Slot::COUNT] {
        self.slots.each_ref().map(|state| {
            state
                .as_ref()
                .filter(|state| state.ever_wc1 && state.phase.is_client())
                .filter(|state| host != Some(state.target.slot))
                .map(|state| state.connection)
        })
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
        if let Some(state) = &mut self.slots[slot.index()]
            && !matches!(state.phase, SlotPhase::Attached | SlotPhase::Departing)
        {
            state.phase = SlotPhase::StartingClient;
            state.client_waiting = true;
            self.emit(
                slot,
                &INITIAL_COMMANDS,
                at_ms,
                SendReason::Initialize,
                output,
            );
            self.emit_role(slot, at_ms, SendReason::Initialize, output);
            self.refresh_client_attempts(at_ms);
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
                self.inherited_host = None;
                self.host = Some(Host {
                    slot: host.slot,
                    wifi: HostWifi::Failed,
                    handover_clients: None,
                });
                output.push(Output::Event(Event::HostWifiTimedOut {
                    host: host.slot.tracker_key(),
                }));
                let target = self.slots[host.slot.index()]
                    .as_ref()
                    .map(|state| state.target);
                Self::log(output, at_ms, target, LogKind::HostWifiUnavailable);
            }
            HostWifi::QueryWait { .. } => self.fail_host_query(at_ms, None, output),
            HostWifi::Setup
            | HostWifi::Available
            | HostWifi::Failed
            | HostWifi::Inherited
            | HostWifi::QueryFailed => {}
        }
    }

    fn restart_host(&mut self, at_ms: u64, output: &mut Vec<Output>) {
        let Some(host) = &mut self.host else {
            return;
        };
        if self
            .pending_setup_host
            .is_some_and(|connection| connection.target.slot == host.slot)
        {
            return;
        }
        if !matches!(host.wifi, HostWifi::InitialWait(_)) {
            return;
        }
        host.wifi = HostWifi::RestartWait(at_ms.saturating_add(self.config.restart_wait_ms));
        self.host_generation.0 = self.host_generation.0.saturating_add(1);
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
        let handover_clients = host.handover_clients.take();
        let query_elapsed = match host.wifi {
            HostWifi::QueryWait { started_at_ms, .. } => Some(at_ms.saturating_sub(started_at_ms)),
            _ => None,
        };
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
        if let Some(elapsed_ms) = query_elapsed {
            let target = self.slots[slot.index()].as_ref().map(|state| state.target);
            Self::log(
                output,
                at_ms,
                target,
                LogKind::HostQueryAnswered { elapsed_ms },
            );
        }
        for index in 0..self.slots.len() {
            let Some(state) = &self.slots[index] else {
                continue;
            };
            if state.phase == SlotPhase::Attached || state.phase == SlotPhase::Departing {
                continue;
            }
            let target_slot = state.target.slot;
            if state.wifi_requested {
                self.emit_wifi(target_slot, at_ms, output);
            } else if self.config.handover
                && state.phase.is_client()
                && state.ever_wc1
                && handover_clients.is_some_and(|clients| clients[index] == Some(state.connection))
                && !self.client_setup_controlled(target_slot)
            {
                self.emit_handover(target_slot, at_ms, output);
            }
        }
        self.refresh_client_attempts(at_ms);
    }

    pub(crate) fn request_host_wifi(&mut self, slot: Slot, at_ms: u64, output: &mut Vec<Output>) {
        if self.host.is_some_and(|host| host.slot == slot) {
            return;
        }
        self.clear_inherited_host(slot);
        let Some(state) = &mut self.slots[slot.index()] else {
            return;
        };
        if state.phase == SlotPhase::Attached {
            state.phase = SlotPhase::WaitingForWifi;
            Self::log(
                output,
                at_ms,
                Some(state.target),
                LogKind::AttachedWifiRequested,
            );
        }
        if !state.phase.is_client() || state.phase == SlotPhase::Departing {
            return;
        }
        state.wifi_requested = true;
        // A repeated start is never followed by another one for want of WC1.
        state.client_waiting = !state.ever_wc1 && !state.loss.restarted();
        if !state.ever_wc1 && state.phase != SlotPhase::Tracking {
            state.phase = SlotPhase::WaitingForWifi;
        }
        if self.host_wifi.is_some() {
            self.emit_wifi(slot, at_ms, output);
        } else if self
            .host
            .is_some_and(|host| matches!(host.wifi, HostWifi::Failed | HostWifi::QueryFailed))
        {
            output.push(Output::Event(Event::WifiRequestUnanswered {
                tracker: Some(slot.tracker_key()),
            }));
        } else if !state.wifi_request_logged {
            state.wifi_request_logged = true;
            Self::log(
                output,
                at_ms,
                Some(state.target),
                LogKind::ClientWifiRequestPending,
            );
        }
        self.query_inherited_host(at_ms, output);
    }

    fn query_inherited_host(&mut self, at_ms: u64, output: &mut Vec<Output>) {
        let Some(host) = self.host.filter(|host| host.wifi == HostWifi::Inherited) else {
            return;
        };
        if !self
            .slots
            .iter()
            .flatten()
            .any(|state| state.phase.is_client() && state.wifi_requested)
        {
            return;
        }
        if !self.config.host_query {
            self.fail_host_query(at_ms, Some(crate::HostQueryUnavailable::Disabled), output);
            return;
        }
        if !self.config.host_query_available {
            self.fail_host_query(
                at_ms,
                Some(crate::HostQueryUnavailable::Unavailable),
                output,
            );
            return;
        }
        if let Some(host) = self.host.as_mut() {
            host.wifi = HostWifi::QueryWait {
                started_at_ms: at_ms,
                deadline_ms: at_ms.saturating_add(HOST_QUERY_WAIT_MS),
            };
        }
        let target = self.slots[host.slot.index()]
            .as_ref()
            .map(|state| state.target);
        Self::log(output, at_ms, target, LogKind::HostQueryStarted);
        self.emit(
            host.slot,
            &[SendKind::Fw2, SendKind::QueryHostWifi],
            at_ms,
            SendReason::HostWifiQuery,
            output,
        );
    }

    pub(crate) fn fail_host_query(
        &mut self,
        at_ms: u64,
        unavailable: Option<crate::HostQueryUnavailable>,
        output: &mut Vec<Output>,
    ) {
        let Some(host) = self
            .host
            .as_mut()
            .filter(|host| matches!(host.wifi, HostWifi::Inherited | HostWifi::QueryWait { .. }))
        else {
            return;
        };
        host.wifi = HostWifi::QueryFailed;
        let slot = host.slot;
        output.push(Output::Event(Event::HostWifiTimedOut {
            host: slot.tracker_key(),
        }));
        let target = self.slots[slot.index()].as_ref().map(|state| state.target);
        Self::log(
            output,
            at_ms,
            target,
            match unavailable {
                Some(reason) => LogKind::HostQueryUnavailable { reason },
                None => LogKind::HostQueryTimedOut,
            },
        );
    }

    fn emit_wifi(&mut self, slot: Slot, at_ms: u64, output: &mut Vec<Output>) {
        if self.is_attached(slot)
            || self.slots[slot.index()]
                .as_ref()
                .is_some_and(|state| state.phase == SlotPhase::Departing)
        {
            return;
        }
        if let Some(state) = &mut self.slots[slot.index()] {
            state.wifi_requested = false;
        }
        self.emit(
            slot,
            &WIFI_COMMANDS,
            at_ms,
            SendReason::WifiRequested,
            output,
        );
    }

    fn client_setup_controlled(&self, slot: Slot) -> bool {
        [self.pending_setup_host, self.active_setup_host]
            .iter()
            .flatten()
            .any(|connection| {
                connection.target.slot == slot
                    || self
                        .host
                        .is_some_and(|host| connection.target.slot == host.slot)
            })
    }

    fn emit_handover(&mut self, slot: Slot, at_ms: u64, output: &mut Vec<Output>) {
        let Some(state) = &mut self.slots[slot.index()] else {
            return;
        };
        state.client_waiting = false;
        state.client_attempt = None;
        state.handover_wait = Some(HandoverWait {
            host: self.host_generation,
            deadline_ms: at_ms.saturating_add(CLIENT_LINK_WAIT_MS),
        });
        Self::log(
            output,
            at_ms,
            Some(state.target),
            LogKind::ClientWifiHandover,
        );
        self.emit(
            slot,
            &[
                SendKind::Fw2,
                SendKind::WifiHandover,
                SendKind::WifiCountry,
                SendKind::ShareWifi,
                SendKind::Fw1,
            ],
            at_ms,
            SendReason::WifiHandover,
            output,
        );
    }

    pub(crate) fn handover_wifi_deadline(
        &mut self,
        slot: Slot,
        at_ms: u64,
        output: &mut Vec<Output>,
    ) {
        let Some(state) = &mut self.slots[slot.index()] else {
            return;
        };
        if state
            .handover_wait
            .as_ref()
            .is_some_and(|wait| wait.deadline_ms == at_ms)
        {
            state.handover_wait = None;
            Self::log(
                output,
                at_ms,
                Some(state.target),
                LogKind::ClientWifiHandoverTimedOut,
            );
        }
    }

    /// Attempts follow the decision clock, independently of sender outcomes.
    pub(crate) fn refresh_client_attempts(&mut self, at_ms: u64) {
        let host = self.host;
        let wifi_available = self.host_wifi.is_some();
        let host_departed = host.is_some_and(|host| {
            self.slots[host.slot.index()]
                .as_ref()
                .is_some_and(|state| state.phase == SlotPhase::Departing)
        });
        let controlled = [self.pending_setup_host, self.active_setup_host];
        for state in self.slots.iter_mut().flatten() {
            if state.handover_wait.as_ref().is_some_and(|wait| {
                wait.host != self.host_generation
                    || state.phase == SlotPhase::Departing
                    || !state.phase.is_client()
                    || controlled.iter().flatten().any(|connection| {
                        connection.target.slot == state.target.slot
                            || host.is_some_and(|host| connection.target.slot == host.slot)
                    })
            }) {
                state.handover_wait = None;
            }
            let eligible = self.running
                && wifi_available
                && !host_departed
                && state.client_waiting
                && !state.ever_wc1
                && state.phase.is_client()
                && state.phase != SlotPhase::Departing
                && host.is_some_and(|host| host.slot != state.target.slot)
                && !controlled.iter().flatten().any(|connection| {
                    connection.target.slot == state.target.slot
                        || host.is_some_and(|host| connection.target.slot == host.slot)
                });
            if state
                .client_attempt
                .as_ref()
                .is_some_and(|attempt| attempt.host != self.host_generation)
            {
                state.client_attempt = None;
            }
            if !eligible {
                if let Some(attempt) = &mut state.client_attempt {
                    attempt.deadline_ms = None;
                }
                continue;
            }
            let attempt = state.client_attempt.get_or_insert(ClientAttempt {
                host: self.host_generation,
                deadline_ms: None,
                relinks: 0,
                exhausted: false,
            });
            if !attempt.exhausted && attempt.deadline_ms.is_none() {
                attempt.deadline_ms = Some(at_ms.saturating_add(CLIENT_LINK_WAIT_MS));
            }
        }
    }

    pub(crate) fn client_wifi_deadline(
        &mut self,
        slot: Slot,
        at_ms: u64,
        output: &mut Vec<Output>,
    ) {
        self.refresh_client_attempts(at_ms);
        let Some(state) = &mut self.slots[slot.index()] else {
            return;
        };
        let Some(attempt) = &mut state.client_attempt else {
            return;
        };
        if attempt.deadline_ms != Some(at_ms) {
            return;
        }
        if attempt.relinks >= self.config.client_relink_max.min(5) {
            attempt.deadline_ms = None;
            attempt.exhausted = true;
            if !state.wifi_failed_reported {
                state.wifi_failed_reported = true;
                output.push(Output::Event(Event::ClientWifiFailed {
                    tracker: slot.tracker_key(),
                }));
                Self::log(output, at_ms, Some(state.target), LogKind::ClientWifiFailed);
            }
        } else {
            attempt.relinks += 1;
            attempt.deadline_ms = Some(at_ms.saturating_add(CLIENT_LINK_WAIT_MS));
            state.wifi_requested = false;
            Self::log(
                output,
                at_ms,
                Some(state.target),
                LogKind::ClientRelinked {
                    attempt: attempt.relinks,
                },
            );
            self.emit_role(slot, at_ms, SendReason::ClientRelinked, output);
        }
    }

    pub(crate) fn revalidate_role(&mut self, send: &Send, at_ms: u64, output: &mut Vec<Output>) {
        // A consumed retry budget is never reissued after transport invalidation.
        if matches!(
            send.reason,
            SendReason::ClientRelinked
                | SendReason::WifiHandover
                | SendReason::HostWifiQuery
                | SendReason::StandbyRestart
        ) {
            return;
        }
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
        if let Some(connection) = self.pending_setup_host
            && slot == connection.target.slot
        {
            if matches!(send.valid, Validity::Connection { conn, .. } if conn == connection.conn)
                && let Some(state) = &mut self.slots[slot.index()]
            {
                state.role_generation = None;
            }
            return;
        }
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

    pub(crate) fn emit_role(
        &mut self,
        slot: Slot,
        at_ms: u64,
        reason: SendReason,
        output: &mut Vec<Output>,
    ) {
        let Some(state) = self.slots[slot.index()]
            .as_mut()
            .filter(|state| !matches!(state.phase, SlotPhase::Attached | SlotPhase::Departing))
        else {
            return;
        };
        state.role_generation = Some(self.host_generation);
        state.loss.role_started(at_ms);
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
        if state.phase == SlotPhase::Departing {
            return;
        }
        for &kind in commands {
            let (host, wifi) = if reason == SendReason::WifiHandover {
                (Some(self.host_generation), Some(self.wifi_generation))
            } else {
                match kind {
                    SendKind::AssignNumber
                    | SendKind::Atw
                    | SendKind::CameraRate
                    | SendKind::SyncClock
                    | SendKind::WifiCountry => (None, None),
                    SendKind::Fw2
                    | SendKind::StartHost
                    | SendKind::StartClient
                    | SendKind::DisableAutoSleep => (Some(self.host_generation), None),
                    SendKind::QueryHostWifi => (Some(self.host_generation), None),
                    SendKind::ShareWifi | SendKind::Fw1 | SendKind::WifiHandover => {
                        (Some(self.host_generation), Some(self.wifi_generation))
                    }
                    SendKind::Pairing(_)
                    | SendKind::Setup(_)
                    | SendKind::Power(_)
                    | SendKind::Wake(_) => continue,
                }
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
