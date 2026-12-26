//! Deterministic tracking coordination. The caller supplies time and handles the outputs.

mod events;
mod host;
pub mod setup;
mod slot;
mod standby;
mod validity;

pub mod exit;
pub mod operations;
pub mod pairing;
pub mod power;
pub mod wake;

pub use events::{
    HostQueryUnavailable, IdentifyCompletion, Input, LogKind, Output, RuntimeLog, Send, SendKind,
    SendOutcome, SendReason, SendSeq, StandbyRestartEnd, TrackerStatusCode,
};
pub use slot::SlotPhase;
pub use validity::{
    ConnId, Current, DropReason, HostGen, Slot, SlotRev, Target, Validity, WifiGen,
};

use openut_core::event::{Event, PoseStatus};

use host::Host;
use pairing::Pairing;
use slot::SlotState;

const DEPART_HOLD_MS: u64 = 10_000;
const IDENTIFY_HINT_MS: u64 = 20_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Config {
    pub host_pick_ms: u64,
    pub host_wifi_wait_ms: u64,
    pub restart_wait_ms: u64,
    pub client_relink_max: u8,
    pub handover: bool,
    pub handoff_roles: bool,
    pub host_query: bool,
    /// The adapter's command/feature gate permits the dedicated query operation.
    pub host_query_available: bool,
    /// Repeat the start commands after a loss of this length; 0 never does.
    pub standby_restart_ms: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            host_pick_ms: 1_000,
            host_wifi_wait_ms: 3_000,
            restart_wait_ms: 3_000,
            client_relink_max: 2,
            handover: true,
            handoff_roles: true,
            host_query: true,
            host_query_available: false,
            standby_restart_ms: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RuntimeView {
    pub slots: [SlotPhase; 5],
    pub identify_stalled: [bool; 5],
    pub host: Option<Slot>,
    /// A verified previous-launch host; display-only when handoff roles are disabled.
    pub inherited_host: Option<Slot>,
    pub host_wifi_available: bool,
    pub waiting: bool,
    pub startup_wake: wake::StartupWakeOutcome,
    pub recorded_slots: Option<bool>,
}

impl RuntimeView {
    /// Adapter observations include passive reports even when no wake flow exists.
    pub fn with_wake(mut self, wake: wake::WakeView) -> Self {
        self.startup_wake = wake.startup;
        self.recorded_slots = self.recorded_slots.or(wake.recorded_slots);
        self
    }
}

pub struct Runtime<W = ()> {
    config: Config,
    now_ms: u64,
    running: bool,
    slots: [Option<SlotState>; 5],
    latest_connections: [Option<ConnId>; Slot::COUNT],
    next_connection: ConnId,
    next_send: SendSeq,
    host: Option<Host>,
    inherited_host: Option<(Slot, ConnId)>,
    host_wifi: Option<W>,
    host_generation: HostGen,
    wifi_generation: WifiGen,
    pick_until_ms: Option<u64>,
    // Discovery during a window changes its policy without shortening it.
    pick_claims_only: bool,
    pending_setup_host: Option<setup::SetupConnection>,
    active_setup_host: Option<setup::SetupConnection>,
    losses_excluded: bool,
    pairing: Pairing,
}

enum Timer {
    IdentifyHint(Slot),
    PickHost,
    HostWifi,
    ClientWifi(Slot),
    Departure(Slot),
    HandoverWifi(Slot),
    StandbyRestart(Slot),
    StandbyRestartResult(Slot),
}

impl<W> Runtime<W> {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            now_ms: 0,
            running: false,
            slots: std::array::from_fn(|_| None),
            latest_connections: [None; Slot::COUNT],
            next_connection: ConnId(0),
            next_send: SendSeq(0),
            host: None,
            inherited_host: None,
            host_wifi: None,
            host_generation: HostGen(0),
            wifi_generation: WifiGen(0),
            pick_until_ms: None,
            pick_claims_only: false,
            pending_setup_host: None,
            active_setup_host: None,
            losses_excluded: false,
            pairing: Pairing::new(pairing::PairingConfig::default()),
        }
    }

    pub fn start(&mut self, at_ms: u64) -> Vec<Output> {
        if self.running {
            return Vec::new();
        }
        self.now_ms = self.now_ms.max(at_ms);
        self.running = true;
        vec![Output::Event(Event::ServerStarted)]
    }

    pub fn apply(&mut self, at_ms: u64, input: Input<W>) -> Vec<Output> {
        if !self.running {
            return Vec::new();
        }
        let at_ms = at_ms.max(self.now_ms);

        // Shutdown and dongle removal supersede any timer that could request a send.
        match input {
            Input::Stopped => {
                self.now_ms = at_ms;
                self.running = false;
                let mut output = self.finish_standby_restarts(at_ms, StandbyRestartEnd::Shutdown);
                self.clear_connections();
                output.push(Output::Event(Event::ServerStopped));
                return output;
            }
            Input::DongleRemoved => {
                self.now_ms = at_ms;
                let mut output =
                    self.finish_standby_restarts(at_ms, StandbyRestartEnd::Disconnected);
                self.clear_connections();
                output.push(Output::Event(Event::DongleRemoved));
                return output;
            }
            _ => {}
        }

        // Keep intents from earlier deadlines in the trace. Handling the
        // disconnect invalidates the connection before the caller can send them.
        let mut output = self.advance_to(at_ms);
        self.handle_input(input, at_ms, &mut output);
        output
    }

    pub fn advance_to(&mut self, at_ms: u64) -> Vec<Output> {
        let mut output = Vec::new();
        if !self.running {
            return output;
        }
        let at_ms = at_ms.max(self.now_ms);

        // A frame at the deadline is still in time. Each timer is stamped with
        // its deadline so the output is independent of the cadence of ticks.
        while let Some((deadline, timer)) = self.next_timer() {
            if deadline >= at_ms {
                break;
            }
            match timer {
                Timer::IdentifyHint(slot) => {
                    if let Some(state) = &mut self.slots[slot.index()] {
                        state.identify_stalled = true;
                        let target = state.target;
                        Self::log(
                            &mut output,
                            deadline,
                            Some(target),
                            LogKind::IdentifyStalled {
                                field_count: state.identity_field_count,
                                since_last_field_ms: state
                                    .last_identity_field_ms
                                    .map(|last| deadline.saturating_sub(last)),
                            },
                        );
                        output.push(Output::Event(Event::IdentifyStalled {
                            tracker: slot.tracker_key(),
                        }));
                    }
                }
                Timer::PickHost => self.finish_host_pick(deadline, &mut output),
                Timer::HostWifi => self.host_wifi_deadline(deadline, &mut output),
                Timer::ClientWifi(slot) => self.client_wifi_deadline(slot, deadline, &mut output),
                Timer::Departure(slot) => {
                    if let Some(state) = &mut self.slots[slot.index()] {
                        state.depart_until_ms = None;
                        Self::log(
                            &mut output,
                            deadline,
                            Some(state.target),
                            LogKind::DepartureTimedOut,
                        );
                    }
                }
                Timer::HandoverWifi(slot) => {
                    self.handover_wifi_deadline(slot, deadline, &mut output)
                }
                Timer::StandbyRestart(slot) => {
                    self.restart_before_standby(slot, deadline, &mut output);
                }
                Timer::StandbyRestartResult(slot) => {
                    if let Some(state) = &mut self.slots[slot.index()] {
                        Self::finish_restart_watch(
                            state,
                            deadline,
                            StandbyRestartEnd::Connected,
                            &mut output,
                        );
                    }
                }
            }
        }
        self.now_ms = at_ms;
        output
    }

    /// The next scheduled deadline. An input at that millisecond is still in time.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        self.next_timer().map(|(deadline, _)| deadline)
    }

    pub fn current(&self) -> Current {
        Current {
            connections: self
                .slots
                .each_ref()
                .map(|slot| slot.as_ref().map(|s| s.connection)),
            latest_connections: self.latest_connections,
            departing: self.slots.each_ref().map(|slot| {
                slot.as_ref()
                    .is_some_and(|state| state.phase == SlotPhase::Departing)
            }),
            host: self.host_generation,
            wifi: self.wifi_generation,
            ..Current::default()
        }
        .with_slot_revisions(self.pairing.slot_revisions())
    }

    pub fn pairing(&self) -> &Pairing {
        &self.pairing
    }

    pub fn pairing_mut(&mut self) -> &mut Pairing {
        &mut self.pairing
    }

    /// The pairing flow exposes only identities verified for the same connection.
    pub fn pairing_view(&self) -> pairing::PairingView {
        self.pairing.view()
    }

    pub fn is_current(&self, send: &Send) -> bool {
        send.valid.holds(send.target, &self.current())
            && match send.reason {
                SendReason::HostWifiQuery => {
                    self.config.host_query_available
                        && self.host.is_some_and(|host| {
                            matches!(host.wifi, host::HostWifi::QueryWait { .. })
                        })
                }
                SendReason::StandbyRestart => self.standby_restart_is_current(send),
                _ => true,
            }
    }

    /// Why a queued repeat of the start commands must be dropped, if at all.
    pub fn check_standby_restart(&self, send: &Send) -> Result<(), DropReason> {
        send.valid.check(send.target, &self.current())?;
        if self.is_current(send) {
            Ok(())
        } else {
            Err(DropReason::LossEnded)
        }
    }

    /// Reports one outcome for the logical command after its physical reports finish.
    /// Use the result time on the same clock as input events when forwarding output events.
    pub fn outcome(&mut self, at_ms: u64, send: &Send, outcome: SendOutcome) -> Vec<Output> {
        let mut output = Vec::new();
        let at_ms = at_ms.max(self.now_ms);
        if send.reason == SendReason::HostWifiQuery
            && outcome != SendOutcome::Sent
            && send.valid.holds(send.target, &self.current())
        {
            self.fail_host_query(at_ms, Some(HostQueryUnavailable::SendFailed), &mut output);
            return output;
        }
        if send.reason == SendReason::StandbyRestart
            && matches!(send.kind, SendKind::StartHost | SendKind::StartClient)
            && outcome == SendOutcome::Sent
            && send.valid.holds(send.target, &self.current())
        {
            self.standby_restart_sent(send, at_ms);
        }
        match outcome {
            SendOutcome::Sent if send.kind == SendKind::ShareWifi && self.is_current(send) => {
                output.push(Output::Event(Event::WifiAssigned {
                    tracker: send.target.slot.tracker_key(),
                }));
            }
            SendOutcome::Failed if self.is_current(send) => {
                Self::log(&mut output, at_ms, Some(send.target), LogKind::SendFailed);
            }
            SendOutcome::Dropped(DropReason::HostChanged) => {
                self.revalidate_role(send, at_ms, &mut output);
            }
            _ => {}
        }
        output
    }

    /// Borrows the current private Wi-Fi information for the sender.
    ///
    /// First validate the queued command against `current()`.
    pub fn host_wifi(&self) -> Option<&W> {
        self.host_wifi.as_ref()
    }

    /// Whether the tracker is currently adopted, before its first Wi-Fi request.
    pub fn is_attached(&self, slot: Slot) -> bool {
        self.slots[slot.index()]
            .as_ref()
            .is_some_and(|state| state.phase == SlotPhase::Attached)
    }

    /// Whether this connection has left identity collection, including adopted links.
    /// Departure alone never completes identity collection.
    pub fn is_identified(&self, slot: Slot) -> bool {
        self.slots[slot.index()]
            .as_ref()
            .is_some_and(|state| state.identified)
    }

    /// Identity verification still requires an actual connection notice after WS.
    pub fn has_connection_notice(&self, slot: Slot) -> bool {
        self.slots[slot.index()]
            .as_ref()
            .is_some_and(|state| state.connection_observed)
    }

    pub fn has_attached(&self) -> bool {
        self.slots
            .iter()
            .flatten()
            .any(|state| state.phase == SlotPhase::Attached)
    }

    /// Setup cannot take over links inherited from a previous process.
    pub fn has_inherited_connections(&self) -> bool {
        self.slots.iter().flatten().any(|state| state.inherited)
    }

    /// An anonymous handoff stores whether this same connection reported WC1.
    pub fn handoff_wifi_connected(&self, slot: Slot) -> bool {
        self.slots[slot.index()]
            .as_ref()
            .is_some_and(|state| state.ever_wc1 && !self.host.is_some_and(|host| host.slot == slot))
    }

    /// Update the dedicated query gate, independently from ordinary tracking.
    pub fn set_host_query_available(&mut self, available: bool) {
        self.config.host_query_available = available;
    }

    pub fn mark_inherited_host(&mut self, slot: Slot, conn: ConnId) {
        if self.host.is_none()
            && self.is_attached(slot)
            && self.current().connections[slot.index()] == Some(conn)
        {
            self.inherited_host = Some((slot, conn));
        }
    }

    pub fn clear_inherited_host(&mut self, slot: Slot) {
        if self
            .inherited_host
            .is_some_and(|(previous, _)| previous == slot)
        {
            self.inherited_host = None;
        }
    }

    pub fn snapshot(&self) -> RuntimeView {
        RuntimeView {
            slots: self
                .slots
                .each_ref()
                .map(|slot| slot.as_ref().map_or(SlotPhase::Empty, |state| state.phase)),
            identify_stalled: self.slots.each_ref().map(|slot| {
                slot.as_ref().is_some_and(|state| {
                    state.phase == SlotPhase::Identifying && state.identify_stalled
                })
            }),
            host: self.host.map(|host| host.slot),
            inherited_host: self
                .inherited_host
                .filter(|(slot, conn)| {
                    self.current().connections[slot.index()] == Some(*conn)
                        && ((self.host.is_none() && self.is_attached(*slot))
                            || self.host.is_some_and(|host| host.slot == *slot)
                                && self.slots[slot.index()]
                                    .as_ref()
                                    .is_some_and(|state| state.inherited))
                })
                .map(|(slot, _)| slot),
            host_wifi_available: self.host_wifi.is_some(),
            waiting: self.running && self.slots.iter().all(Option::is_none),
            startup_wake: wake::StartupWakeOutcome::Unavailable,
            recorded_slots: None,
        }
    }

    fn next_timer(&self) -> Option<(u64, Timer)> {
        self.slots
            .iter()
            .flatten()
            .filter(|state| state.phase == SlotPhase::Identifying && !state.identify_stalled)
            .map(|state| {
                (
                    state.connected_at_ms.saturating_add(IDENTIFY_HINT_MS),
                    Timer::IdentifyHint(state.target.slot),
                )
            })
            .chain(
                self.pick_until_ms
                    .filter(|_| self.pending_setup_host.is_none())
                    .map(|deadline| (deadline, Timer::PickHost)),
            )
            .chain(self.host.and_then(|host| {
                if self.setup_controls_slot(host.slot) {
                    return None;
                }
                host.wifi
                    .deadline()
                    .map(|deadline| (deadline, Timer::HostWifi))
            }))
            .chain(self.slots.iter().flatten().filter_map(|state| {
                state
                    .client_attempt
                    .as_ref()?
                    .deadline_ms
                    .map(|deadline| (deadline, Timer::ClientWifi(state.target.slot)))
            }))
            .chain(self.slots.iter().flatten().filter_map(|state| {
                state
                    .depart_until_ms
                    .map(|deadline| (deadline, Timer::Departure(state.target.slot)))
            }))
            .chain(self.slots.iter().flatten().filter_map(|state| {
                state
                    .handover_wait
                    .as_ref()
                    .map(|wait| (wait.deadline_ms, Timer::HandoverWifi(state.target.slot)))
            }))
            .chain(self.slots.iter().flatten().filter_map(|state| {
                self.standby_restart_deadline(state)
                    .map(|deadline| (deadline, Timer::StandbyRestart(state.target.slot)))
            }))
            .chain(self.slots.iter().flatten().filter_map(|state| {
                state
                    .loss
                    .result_deadline()
                    .map(|deadline| (deadline, Timer::StandbyRestartResult(state.target.slot)))
            }))
            .min_by_key(|(deadline, _)| *deadline)
    }

    fn handle_input(&mut self, input: Input<W>, at_ms: u64, output: &mut Vec<Output>) {
        match input {
            Input::DongleAdded => output.push(Output::Event(Event::DongleAdded)),
            Input::DongleRemoved | Input::Stopped => {}
            Input::Connected(target) => self.connect(target, at_ms, output),
            Input::Attached(target) => self.attach(target, at_ms, output),
            Input::Disconnected(slot) => self.disconnect(slot, at_ms, output),
            Input::IdentityField(slot) => self.identity_field(slot, at_ms),
            Input::IdentityComplete(slot) => self.identify_complete(slot, at_ms, output),
            Input::Serial { slot, serial } => {
                self.identity_field(slot, at_ms);
                if let Some(state) = &mut self.slots[slot.index()]
                    && state.serial.as_ref() != Some(&serial)
                {
                    state.serial = Some(serial);
                    output.extend(state.serial_known().map(Output::Event));
                }
            }
            Input::Firmware { slot, firmware } => {
                self.identity_field(slot, at_ms);
                if let Some(state) = &mut self.slots[slot.index()]
                    && state.firmware.as_ref() != Some(&firmware)
                {
                    state.firmware = Some(firmware);
                    output.extend(state.serial_known().map(Output::Event));
                }
            }
            Input::HostClaim { slot, host } => {
                if let Some(state) = &mut self.slots[slot.index()]
                    && state.phase != SlotPhase::Attached
                {
                    state.claims_host = host;
                }
            }
            Input::MapReady { slot, ready } => {
                if let Some(state) = &mut self.slots[slot.index()] {
                    state.map_ready = ready;
                    output.push(Output::Event(Event::Status {
                        tracker: slot.tracker_key(),
                        connected: true,
                        host: self.host.is_some_and(|host| host.slot == slot),
                        map_ready: ready,
                        usb: Some(false),
                        has_map: None,
                        battery: None,
                    }));
                }
            }
            Input::HostWifi(slot, info) => self.receive_host_wifi(slot, info, at_ms, output),
            Input::WifiRequest(slot) => self.request_host_wifi(slot, at_ms, output),
            Input::WifiConnected { slot, connected } => {
                self.wifi_connected(slot, connected, at_ms, output);
            }
            Input::Pose { slot, status } => {
                self.observe_loss(slot, at_ms, status, output);
                self.pose(slot, status, output);
            }
            Input::TrackerStatus { slot, own, code } => {
                let Some(state) = self.slots[slot.index()].as_mut() else {
                    return;
                };
                let code = TrackerStatusCode::from_raw(code);
                if own && code == TrackerStatusCode::Lost {
                    Self::observe_lost_notice(state);
                }
                if own && code == TrackerStatusCode::Standby {
                    let end = StandbyRestartEnd::Standby;
                    Self::finish_restart_watch(state, at_ms, end, output);
                    if !state.standby {
                        state.standby = true;
                        output.push(Output::Event(Event::Standby {
                            tracker: slot.tracker_key(),
                        }));
                        Self::log(output, at_ms, Some(state.target), LogKind::Standby);
                    }
                } else {
                    Self::log(
                        output,
                        at_ms,
                        Some(state.target),
                        LogKind::TrackerStatus { own, code },
                    );
                }
            }
            Input::PowerOff(slot) => {
                self.clear_inherited_host(slot);
                if self.depart(slot, at_ms, output) {
                    output.push(Output::Event(Event::PowerOffNotice {
                        tracker: slot.tracker_key(),
                    }));
                }
            }
            Input::Reset(slot) => {
                self.clear_inherited_host(slot);
                self.depart(slot, at_ms, output);
            }
        }
        self.refresh_client_attempts(at_ms);
    }

    fn connect(&mut self, target: Target, at_ms: u64, output: &mut Vec<Output>) {
        let slot = target.slot;
        if self.slots[slot.index()].as_ref().is_some_and(|state| {
            state.target == target
                && state.connection_observed
                && state.phase != SlotPhase::Departing
        }) {
            return;
        }
        self.disconnect(slot, at_ms, output);
        let Some(next) = self.next_connection.0.checked_add(1) else {
            return;
        };
        self.next_connection = ConnId(next);
        self.latest_connections[slot.index()] = Some(self.next_connection);
        self.slots[slot.index()] = Some(SlotState::new(target, self.next_connection, at_ms));
        output.push(Output::Event(Event::TrackerAdded {
            tracker: slot.tracker_key(),
            usb: false,
        }));
    }

    fn identity_field(&mut self, slot: Slot, at_ms: u64) {
        if let Some(state) = &mut self.slots[slot.index()]
            && state.phase == SlotPhase::Identifying
        {
            state.identity_field_count = state.identity_field_count.saturating_add(1);
            state.last_identity_field_ms = Some(at_ms);
        }
    }

    fn attach(&mut self, target: Target, at_ms: u64, output: &mut Vec<Output>) {
        // Data may fill an empty slot, but cannot replace a live connection.
        if self.slots[target.slot.index()].is_some() {
            return;
        }
        let Some(next) = self.next_connection.0.checked_add(1) else {
            return;
        };
        self.next_connection = ConnId(next);
        self.latest_connections[target.slot.index()] = Some(self.next_connection);
        self.slots[target.slot.index()] = Some(SlotState::attached(target, self.next_connection));
        output.push(Output::Event(Event::TrackerAdded {
            tracker: target.slot.tracker_key(),
            usb: false,
        }));
        Self::log(output, at_ms, Some(target), LogKind::Attached);
        if self.host.is_none() && self.pick_until_ms.is_some() {
            // Keep the original candidate window, but never infer a second host.
            // The policy lasts for this window even if adoption ends before it.
            self.pick_claims_only = true;
        }
    }

    fn disconnect(&mut self, slot: Slot, at_ms: u64, output: &mut Vec<Output>) {
        self.clear_inherited_host(slot);
        let Some(mut state) = self.slots[slot.index()].take() else {
            return;
        };
        let end = StandbyRestartEnd::Disconnected;
        Self::finish_restart_watch(&mut state, at_ms, end, output);
        if state.phase == SlotPhase::Departing {
            Self::log(output, at_ms, Some(state.target), LogKind::DepartureEnded);
        }
        let setup_host_removed = self.setup_controls_slot(slot);
        if setup_host_removed {
            self.pending_setup_host = None;
        }
        output.push(Output::Event(Event::TrackerRemoved {
            tracker: slot.tracker_key(),
            usb: false,
        }));
        if self.host.is_some_and(|host| host.slot == slot) {
            self.clear_host();
            self.replace_host(at_ms, output);
        } else if setup_host_removed && self.host.is_none() {
            self.replace_host(at_ms, output);
        } else if !self
            .slots
            .iter()
            .flatten()
            .any(|s| s.phase == SlotPhase::ChoosingHost)
        {
            self.pick_until_ms = None;
            self.pick_claims_only = false;
        }
    }

    /// Retain the connection epoch until the dongle reports its actual end.
    /// Host ownership changes immediately, so a later disconnect cannot change it twice.
    fn depart(&mut self, slot: Slot, at_ms: u64, output: &mut Vec<Output>) -> bool {
        let Some(state) = &mut self.slots[slot.index()] else {
            return false;
        };
        if state.phase == SlotPhase::Departing {
            return false;
        }
        let end = StandbyRestartEnd::Disconnected;
        Self::finish_restart_watch(state, at_ms, end, output);
        state.phase = SlotPhase::Departing;
        state.depart_until_ms = Some(at_ms.saturating_add(DEPART_HOLD_MS));
        state.wifi_requested = false;
        state.client_waiting = false;
        state.client_attempt = None;
        state.role_generation = None;
        Self::log(output, at_ms, Some(state.target), LogKind::Departing);
        let setup_host_removed = self.setup_controls_slot(slot);
        if setup_host_removed {
            self.pending_setup_host = None;
        }
        if self
            .active_setup_host
            .is_some_and(|connection| connection.target.slot == slot)
        {
            self.active_setup_host = None;
        }
        if self.host.is_some_and(|host| host.slot == slot) {
            self.clear_host();
            self.replace_host(at_ms, output);
        } else if setup_host_removed && self.host.is_none() {
            self.replace_host(at_ms, output);
        } else if !self
            .slots
            .iter()
            .flatten()
            .any(|state| state.phase == SlotPhase::ChoosingHost)
        {
            self.pick_until_ms = None;
            self.pick_claims_only = false;
        }
        true
    }

    fn clear_connections(&mut self) {
        self.inherited_host = None;
        self.slots.fill_with(|| None);
        self.clear_host();
        self.pick_until_ms = None;
        self.pick_claims_only = false;
        self.pending_setup_host = None;
        self.active_setup_host = None;
    }

    fn wifi_connected(
        &mut self,
        slot: Slot,
        connected: bool,
        at_ms: u64,
        output: &mut Vec<Output>,
    ) {
        let Some(state) = &mut self.slots[slot.index()] else {
            return;
        };
        if connected {
            state.ever_wc1 = true;
            state.handover_wait = None;
            state.wifi_requested = false;
            state.client_waiting = false;
            state.wifi_failed_reported = false;
            if matches!(
                state.phase,
                SlotPhase::StartingClient | SlotPhase::WaitingForWifi
            ) {
                state.phase = SlotPhase::WaitingForMap;
            }
        } else {
            Self::log(
                output,
                at_ms,
                Some(state.target),
                LogKind::ClientWifiDisconnected,
            );
        }
        output.push(Output::Event(Event::ClientLink {
            tracker: slot.tracker_key(),
            connected,
        }));
    }

    fn pose(&mut self, slot: Slot, status: PoseStatus, output: &mut Vec<Output>) {
        let Some(state) = &mut self.slots[slot.index()] else {
            return;
        };
        if status == PoseStatus::Ok
            && matches!(state.phase, SlotPhase::Host | SlotPhase::WaitingForMap)
        {
            state.phase = SlotPhase::Tracking;
        }
        output.push(Output::Event(Event::Pose {
            tracker: slot.tracker_key(),
            status,
        }));
    }

    fn log(output: &mut Vec<Output>, at_ms: u64, target: Option<Target>, kind: LogKind) {
        output.push(Output::Log(RuntimeLog {
            at_ms,
            target,
            kind,
        }));
    }
}

impl Slot {
    fn tracker_key(self) -> openut_core::tracker::TrackerKey {
        openut_core::tracker::TrackerKey(u16::from(self.number()))
    }
}
