//! Connect live tracker observations and checked transport receipts to pairing.

use openut_command::CommandId;
use openut_core::event::Event;
use openut_core::tracker::TrackerKey;
use openut_dongle::record::TrackerLabel;
use openut_runtime::pairing::{
    PairingAction, PairingBlock, PairingInput, PairingNotice, PairingOutput, PairingSend,
    PairingView,
};
use openut_runtime::{ConnId, Input, LogKind, Output, SendOutcome, Slot, Target};

use super::{TrackerEvents, WifiObservation};

pub(super) struct PairingTracking {
    allowed: Result<(), PairingBlock>,
    unpair: [Option<PendingUnpair>; Slot::COUNT],
    departed: [Option<TrackerLabel>; Slot::COUNT],
}

impl PairingTracking {
    pub(super) fn defers_slot(&self, index: usize) -> bool {
        self.unpair[index]
            .as_ref()
            .is_some_and(|pending| pending.early_removal.is_some())
    }
}

struct PendingUnpair {
    send: PairingSend,
    conn: Option<ConnId>,
    sent: bool,
    early_removal: Option<Output>,
    replacement_events: Vec<Output>,
}

impl PendingUnpair {
    fn release_early_removal(&mut self, output: &mut Vec<Output>) {
        output.extend(self.early_removal.take());
        output.append(&mut self.replacement_events);
    }
}

impl TrackerEvents {
    pub(crate) fn enable_pairing(&mut self) {
        if self.pairing.is_none() {
            self.pairing = Some(PairingTracking {
                allowed: Err(PairingBlock::DongleMissing),
                unpair: std::array::from_fn(|_| None),
                departed: [None; Slot::COUNT],
            });
        }
    }

    pub(crate) fn pairing_view(&self) -> PairingView {
        self.runtime.pairing_view()
    }

    pub(in crate::run) fn pairing_operations(&self) -> (bool, [bool; Slot::COUNT]) {
        let pairing = self.runtime.pairing();
        (pairing.admission_active(), pairing.unpairing_slots())
    }

    pub(in crate::run) fn pairing_refresh_context(
        &self,
    ) -> openut_runtime::pairing::PairingRefreshContext {
        self.runtime.pairing().refresh_context()
    }

    pub(in crate::run) fn pairing_action(
        &mut self,
        at_ms: u64,
        action: PairingAction,
        allowed: Result<(), PairingBlock>,
    ) -> Vec<Output> {
        if let Err(reason) = allowed {
            self.runtime.pairing_mut().reject_action(reason);
            return Vec::new();
        }
        self.pairing_input(at_ms, PairingInput::Action(action))
    }

    pub(super) fn pairing_send_allowed(&self) -> bool {
        self.trial
            && self
                .pairing
                .as_ref()
                .is_some_and(|state| state.allowed.is_ok())
    }

    pub(crate) fn set_pairing_allowed(
        &mut self,
        at_ms: u64,
        allowed: Result<(), PairingBlock>,
    ) -> Vec<Output> {
        let Some(state) = &mut self.pairing else {
            return Vec::new();
        };
        let allowed = if allowed.is_ok() && !self.trial {
            Err(PairingBlock::FeatureUnavailable)
        } else {
            allowed
        };
        if state.allowed == allowed {
            return Vec::new();
        }
        state.allowed = allowed;
        match allowed {
            Err(PairingBlock::HubRunning | PairingBlock::HubAppeared) => {
                self.pairing_input(at_ms, PairingInput::HubAppeared)
            }
            Err(PairingBlock::DongleMissing | PairingBlock::DongleStopped) => {
                let mut output = self.pairing_input(at_ms, PairingInput::DongleRemoved);
                if let Some(state) = &mut self.pairing {
                    for pending in state.unpair.iter_mut().flatten() {
                        pending.replacement_events.clear();
                    }
                }
                self.slots.fill_with(|| None);
                self.decoder = Default::default();
                output.extend(self.runtime.apply(at_ms, Input::DongleRemoved));
                output
            }
            _ => self.advance_pairing_to(at_ms),
        }
    }

    pub(crate) fn pairing_input(&mut self, at_ms: u64, input: PairingInput) -> Vec<Output> {
        if let PairingInput::Slots(slots) | PairingInput::QueryReply { slots, .. } = &input {
            self.observe_rf_status(at_ms, *slots);
        }
        let Some(state) = &self.pairing else {
            return Vec::new();
        };
        let failed_or_dropped = if let PairingInput::SendOutcome { send, outcome } = &input {
            (*outcome != SendOutcome::Sent).then_some(*send)
        } else {
            None
        };
        let events = self
            .runtime
            .pairing_mut()
            .apply(at_ms, input, state.allowed);
        let mut output = self.route_pairing(at_ms, events);
        if let Some(send) = failed_or_dropped
            && let Some(slot) = send.slot
            && let Some(state) = &mut self.pairing
            && state.unpair[slot.index()]
                .as_ref()
                .is_some_and(|pending| pending.send == send)
            && let Some(mut pending) = state.unpair[slot.index()].take()
        {
            pending.release_early_removal(&mut output);
        }
        output
    }

    pub(super) fn advance_pairing_to(&mut self, at_ms: u64) -> Vec<Output> {
        let Some(state) = &self.pairing else {
            return Vec::new();
        };
        let events = self.runtime.pairing_mut().advance_to(at_ms, state.allowed);
        self.route_pairing(at_ms, events)
    }

    fn route_pairing(&mut self, at_ms: u64, events: Vec<PairingOutput>) -> Vec<Output> {
        let Some(state) = &mut self.pairing else {
            return Vec::new();
        };
        let mut output = Vec::new();
        for event in events {
            match event {
                PairingOutput::Send(send) => {
                    if send.id == CommandId::Dc03e
                        && let Some(slot) = send.slot
                    {
                        state.unpair[slot.index()] = Some(PendingUnpair {
                            send,
                            conn: self.runtime.current().connections[slot.index()],
                            sent: false,
                            early_removal: None,
                            replacement_events: Vec::new(),
                        });
                    }
                    output.push(Output::Send(send.into()));
                }
                PairingOutput::UserUnpaired { slot, conn } => {
                    if let Some(pending) = &mut state.unpair[slot.index()]
                        && pending.send.slot == Some(slot)
                        && conn.is_none_or(|conn| pending.conn == Some(conn))
                    {
                        pending.sent = true;
                        if pending.early_removal.is_some() {
                            output.push(unpair_evidence(slot));
                            pending.release_early_removal(&mut output);
                        }
                    }
                }
            }
        }
        let finished: Vec<_> = state
            .unpair
            .iter()
            .flatten()
            .filter(|pending| pending.sent)
            .filter_map(|pending| {
                let slot = pending.send.slot?;
                self.runtime
                    .pairing()
                    .unpair_notice(slot)
                    .map(|notice| (slot, notice))
            })
            .collect();
        for (slot, notice) in finished {
            match notice {
                PairingNotice::Unpaired => {
                    output.extend(self.finish_confirmed_unpair(at_ms, slot));
                }
                PairingNotice::UnpairFailed | PairingNotice::TrackerChanged => {
                    if let Some(state) = &mut self.pairing {
                        state.unpair[slot.index()] = None;
                    }
                }
                _ => {}
            }
        }
        output
    }

    fn finish_confirmed_unpair(&mut self, at_ms: u64, slot: Slot) -> Vec<Output> {
        let Some(pending) = self
            .pairing
            .as_mut()
            .and_then(|state| state.unpair[slot.index()].take())
        else {
            return Vec::new();
        };
        if pending.conn.is_none()
            || self.runtime.current().connections[slot.index()] != pending.conn
        {
            return Vec::new();
        }
        let mut output = vec![unpair_evidence(slot)];
        output.extend(self.detach_pairing_tracker(at_ms, slot));
        output
    }

    pub(super) fn pairing_report(
        &mut self,
        at_ms: u64,
        target: Target,
        bound: Option<TrackerLabel>,
        unpaired: bool,
    ) -> Vec<Output> {
        let slot = target.slot;
        let index = slot.index();
        if !unpaired {
            let mut output = Vec::new();
            if let Some(state) = &mut self.pairing {
                state.departed[index] = None;
            }
            // A positive notification establishes a new connection, even if the
            // endpoint has the same label as a previous or inferred connection.
            if bound == Some(target.label) {
                self.slots[index] = None;
                output.extend(self.runtime.apply(at_ms, Input::Disconnected(slot)));
            }
            output.extend(self.connect(at_ms, target));
            if let Some(conn) = self.runtime.current().connections[index] {
                output.extend(self.pairing_input(at_ms, PairingInput::Connected { slot, conn }));
            }
            return output;
        }

        // A late detach for a previous occupant must not clear the current one.
        if bound.is_some_and(|label| label != target.label) || self.ignore_pairing_departure(target)
        {
            return Vec::new();
        }
        let conn = self.runtime.current().connections[index];
        let mut output = self.pairing_input(at_ms, PairingInput::Unpaired(slot));
        if let Some(state) = &mut self.pairing {
            state.departed[index] = Some(target.label);
        }
        if bound == Some(target.label)
            && conn.is_some()
            && self.runtime.current().connections[index] == conn
        {
            let mut disconnected = self.detach_pairing_tracker(at_ms, slot);
            if let Some(pending) = self
                .pairing
                .as_mut()
                .and_then(|state| state.unpair[slot.index()].as_mut())
                && pending.send.slot == Some(slot)
                && pending.conn == conn
                && let Some(index) = disconnected.iter().position(|output| {
                    matches!(output, Output::Event(Event::TrackerRemoved { .. }))
                })
            {
                if pending.sent {
                    output.push(unpair_evidence(slot));
                } else {
                    // Receive may hand us the detach before the send worker can
                    // return its receipt. Check the slot revision immediately,
                    // but wait to classify the cut as user initiated.
                    pending.early_removal = Some(disconnected.remove(index));
                }
            }
            output.extend(disconnected);
        }
        output
    }

    pub(super) fn defer_pairing_replacement_events(&mut self, output: &mut Vec<Output>) {
        let Some(state) = &mut self.pairing else {
            return;
        };
        for pending in state.unpair.iter_mut().flatten() {
            let Some(slot) = pending
                .send
                .slot
                .filter(|_| pending.early_removal.is_some())
            else {
                continue;
            };
            // Core events use the slot as the tracker key. A replacement becomes
            // current for the send gate immediately, but its display events must
            // follow the previous occupant's removal.
            let tracker = TrackerKey(u16::from(slot.number()));
            pending
                .replacement_events
                .extend(output.extract_if(.., |output| belongs_to(output, tracker)));
        }
    }

    fn detach_pairing_tracker(&mut self, at_ms: u64, slot: Slot) -> Vec<Output> {
        let index = slot.index();
        if let Some(observed) = self.slots[index].take()
            && let Some(state) = &mut self.pairing
        {
            state.departed[index] = Some(observed.label);
        }
        self.runtime.apply(at_ms, Input::Disconnected(slot))
    }

    pub(super) fn ignore_pairing_departure(&self, target: Target) -> bool {
        self.pairing
            .as_ref()
            .is_some_and(|state| state.departed[target.slot.index()] == Some(target.label))
    }

    pub(super) fn observe_pairing_identity(
        &mut self,
        at_ms: u64,
        input: &Input<WifiObservation>,
    ) -> Vec<Output> {
        if self.pairing.is_none() {
            return Vec::new();
        }
        let connections = self.runtime.current().connections;
        let input = match input {
            Input::Serial { slot, serial }
                if self.runtime.snapshot().slots[slot.index()]
                    != openut_runtime::SlotPhase::Identifying
                    && (self.runtime.has_connection_notice(*slot)
                        || self.slots[slot.index()]
                            .as_ref()
                            .is_some_and(|observation| observation.handoff_used)) =>
            {
                connections[slot.index()].map(|conn| PairingInput::Serial {
                    slot: *slot,
                    conn,
                    serial: serial.clone(),
                })
            }
            _ => None,
        };
        input.map_or_else(Vec::new, |input| self.pairing_input(at_ms, input))
    }

    pub(super) fn observe_pairing_attachment(&mut self, at_ms: u64, slot: Slot) -> Vec<Output> {
        if !self.runtime.is_attached(slot) {
            return Vec::new();
        }
        let Some(conn) = self.runtime.current().connections[slot.index()] else {
            return Vec::new();
        };
        // Data proves a live connection, but only a fresh pairing notification
        // can establish a trusted identity. Do not wait for a missing announcement.
        let mut output = self.pairing_input(at_ms, PairingInput::Pose { slot, conn });
        output.extend(self.pairing_input(at_ms, PairingInput::IdentityComplete { slot, conn }));
        output
    }

    pub(super) fn observe_pairing_pose(&mut self, at_ms: u64, slot: Slot) -> Vec<Output> {
        self.runtime.current().connections[slot.index()].map_or_else(Vec::new, |conn| {
            self.pairing_input(at_ms, PairingInput::Pose { slot, conn })
        })
    }

    pub(super) fn observe_pairing_departure(&mut self, at_ms: u64, target: Target) -> Vec<Output> {
        let slot = target.slot;
        self.runtime.current().connections[slot.index()].map_or_else(Vec::new, |conn| {
            self.pairing_input(at_ms, PairingInput::Departing { slot, conn })
        })
    }

    pub(super) fn complete_pairing_identification(&mut self, outputs: &mut Vec<Output>) {
        if self.pairing.is_none() {
            return;
        }
        let deadlines: Vec<_> = outputs
            .iter()
            .filter_map(|output| match output {
                Output::Log(log) if matches!(log.kind, LogKind::IdentifyCompleted { .. }) => {
                    log.target.map(|target| (log.at_ms, target.slot))
                }
                _ => None,
            })
            .collect();
        for (at_ms, slot) in deadlines {
            let Some(conn) = self.runtime.current().connections[slot.index()] else {
                continue;
            };
            if let Some(serial) = self.slots[slot.index()]
                .as_ref()
                .and_then(|observation| observation.serial.clone())
            {
                outputs
                    .extend(self.pairing_input(at_ms, PairingInput::Serial { slot, conn, serial }));
            }
            outputs
                .extend(self.pairing_input(at_ms, PairingInput::IdentityComplete { slot, conn }));
        }
    }
}

fn belongs_to(output: &Output, key: TrackerKey) -> bool {
    let Output::Event(event) = output else {
        return false;
    };
    match event {
        Event::TrackerAdded { tracker, .. }
        | Event::TrackerRemoved { tracker, .. }
        | Event::SerialKnown { tracker, .. }
        | Event::HostAssigned { tracker }
        | Event::WifiAssigned { tracker }
        | Event::ClientLink { tracker, .. }
        | Event::ClientWifiFailed { tracker }
        | Event::IdentifyStalled { tracker }
        | Event::Standby { tracker }
        | Event::Status { tracker, .. }
        | Event::Pose { tracker, .. }
        | Event::Oet { tracker, .. }
        | Event::PowerOffNotice { tracker } => *tracker == key,
        Event::HostWifiQueried { host } | Event::HostWifiTimedOut { host } => *host == key,
        Event::HostWifiObtained { host }
        | Event::WifiRequestUnanswered { tracker: host }
        | Event::PcCommand { tracker: host, .. } => *host == Some(key),
        _ => false,
    }
}

fn unpair_evidence(slot: Slot) -> Output {
    Output::Event(Event::PcCommand {
        tracker: Some(TrackerKey(u16::from(slot.number()))),
        kind: "unpair".to_owned(),
    })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod view_tests;
