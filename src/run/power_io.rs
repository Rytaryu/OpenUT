//! Bind explicit power actions to connection observations and the shared send queue.

use openut_runtime::power::{
    Power, PowerAction, PowerBlock, PowerConfig, PowerInput, PowerOutput, PowerSend, PowerView,
};
use openut_runtime::setup::SetupConnection;
use openut_runtime::{SendOutcome, Slot};

use super::display::input::TrackerEvents;

#[cfg(test)]
mod tests;
#[cfg(any(windows, test))]
mod ui;
#[cfg(any(windows, test))]
pub use ui::PowerSnapshot;
#[cfg(windows)]
pub(in crate::run) use ui::PowerUiRuntime;
#[cfg(any(windows, test))]
pub(in crate::run) use ui::{PowerUiControl, channel};

pub(super) struct PowerRuntime {
    flow: Power,
    connections: [Option<SetupConnection>; Slot::COUNT],
    allowed: Result<(), PowerBlock>,
    sends: Vec<PowerSend>,
    effects: Vec<PowerOutput>,
    now_ms: u64,
}

impl PowerRuntime {
    pub(super) fn new(config: PowerConfig) -> Self {
        Self {
            flow: Power::new(config),
            connections: [None; Slot::COUNT],
            allowed: Err(PowerBlock::FeatureUnavailable),
            sends: Vec::new(),
            effects: Vec::new(),
            now_ms: 0,
        }
    }

    pub(super) fn apply(&mut self, at_ms: u64, input: PowerInput) {
        self.apply_selection(at_ms, input, [true; Slot::COUNT]);
    }

    fn apply_selection(&mut self, at_ms: u64, input: PowerInput, selected: [bool; Slot::COUNT]) {
        self.now_ms = self.effective_at(at_ms);
        for output in self
            .flow
            .apply_with_selection(self.now_ms, input, self.allowed, selected)
        {
            match output {
                PowerOutput::Send(send) => self.sends.push(send),
                _ => self.effects.push(output),
            }
        }
    }

    /// Match the flow's monotonic input clock when capture arrives behind a UI/receipt tick.
    pub(super) fn effective_at(&self, at_ms: u64) -> u64 {
        self.now_ms.max(at_ms)
    }

    pub(super) fn set_allowed(&mut self, at_ms: u64, allowed: Result<(), PowerBlock>) {
        if self.allowed == allowed {
            return;
        }
        self.allowed = allowed;
        if matches!(
            allowed,
            Err(PowerBlock::DongleMissing | PowerBlock::DongleStopped)
        ) {
            self.connections.fill(None);
        }
        let input = match allowed {
            Err(PowerBlock::HubRunning | PowerBlock::HubAppeared) => PowerInput::HubAppeared,
            Err(PowerBlock::DongleMissing | PowerBlock::DongleStopped) => PowerInput::DongleRemoved,
            _ => PowerInput::Tick,
        };
        self.apply(at_ms, input);
    }

    /// Use only notices already tied to a live tracking connection by the report adapter.
    pub(super) fn observe_events(&mut self, at_ms: u64, events: &[openut_runtime::Output]) {
        for event in events {
            let openut_runtime::Output::Event(openut_core::event::Event::PowerOffNotice {
                tracker,
            }) = event
            else {
                continue;
            };
            let Some(slot) = u8::try_from(tracker.0).ok().and_then(Slot::new) else {
                continue;
            };
            if let Some(connection) = self.connections[slot.index()] {
                self.apply(
                    at_ms,
                    PowerInput::PowerOffNotice {
                        slot,
                        conn: connection.conn,
                    },
                );
            }
        }
    }

    /// Call at the report timestamp, before consuming any later worker receipt.
    pub(super) fn update_connections(&mut self, at_ms: u64, tracking: &TrackerEvents) {
        let connections = tracking.setup_connections();
        for (previous, new) in self.connections.into_iter().zip(connections) {
            if previous != new
                && let Some(previous) = previous
            {
                self.apply(
                    at_ms,
                    PowerInput::Disconnected {
                        slot: previous.target.slot,
                        conn: previous.conn,
                    },
                );
            }
            if let Some(connection) = new {
                self.apply(
                    at_ms,
                    PowerInput::Connected {
                        target: connection.target,
                        conn: connection.conn,
                        host: tracking.setup_current_host() == Some(connection),
                        // K4 exposes only wireless dongle slots; USB devices have no slot here.
                        usb: false,
                        identified: tracking.power_identified(connection),
                    },
                );
            }
        }
        self.connections = connections;
    }

    #[cfg(test)]
    pub(super) fn action(&mut self, at_ms: u64, action: PowerAction) {
        self.apply(at_ms, PowerInput::Action(action));
    }

    /// Admission affects only this press, never an operation already in progress.
    pub(super) fn action_checked(
        &mut self,
        at_ms: u64,
        action: PowerAction,
        operations: openut_runtime::operations::Operations,
        gate: openut_runtime::operations::Gate,
    ) {
        use openut_runtime::operations::{Decision, Operation};
        if let PowerAction::Off { slot, conn } = action
            && self.flow.is_identifying(slot, conn)
        {
            self.apply(at_ms, PowerInput::Action(action));
            return;
        }
        let selected = match action {
            PowerAction::Off { slot, .. } => {
                match operations.decide(Operation::Power(slot), gate) {
                    Decision::Allow => [true; Slot::COUNT],
                    Decision::Ignore => return,
                    Decision::Block(reason) => {
                        self.effects
                            .push(PowerOutput::Blocked(super::send_safety::power_block(
                                reason,
                            )));
                        return;
                    }
                }
            }
            PowerAction::AllOff => match operations.power_targets(gate) {
                Ok(selected) => selected,
                Err(reason) => {
                    self.effects
                        .push(PowerOutput::Blocked(super::send_safety::power_block(
                            reason,
                        )));
                    return;
                }
            },
        };
        self.apply_selection(at_ms, PowerInput::Action(action), selected);
    }

    pub(super) fn busy_slots(&self) -> [bool; Slot::COUNT] {
        self.flow.busy_slots()
    }

    pub(super) fn prepare_exit(&mut self) {
        self.flow.prepare_exit();
    }

    pub(super) fn begin_exit(&mut self, at_ms: u64, unpairing: [bool; Slot::COUNT]) {
        self.now_ms = self.effective_at(at_ms);
        for output in self.flow.begin_exit(self.now_ms, self.allowed, unpairing) {
            match output {
                PowerOutput::Send(send) => self.sends.push(send),
                _ => self.effects.push(output),
            }
        }
    }

    pub(super) fn exit_result(&self) -> Option<&openut_runtime::exit::ExitResult> {
        self.flow.exit_result()
    }

    pub(super) fn exit_started(&self) -> bool {
        self.flow.exit_progress().is_some()
    }

    pub(super) fn stop(&mut self, at_ms: u64, reason: Option<PowerBlock>) {
        // A reader failure can end capture before its latched safety notice reaches a tick.
        // Preserve the one blocked-action result before stopping clears the busy phases.
        if let Some(reason) = reason {
            self.set_allowed(at_ms, Err(reason));
        }
        self.apply(at_ms, PowerInput::Stopped);
    }

    pub(super) fn view(&self) -> PowerView {
        self.flow.view()
    }

    #[cfg(windows)]
    pub(super) fn actions(&self) -> [Option<PowerAction>; Slot::COUNT] {
        self.connections.map(|connection| {
            connection.map(|connection| PowerAction::Off {
                slot: connection.target.slot,
                conn: connection.conn,
            })
        })
    }

    pub(super) fn take_effects(&mut self) -> Vec<PowerOutput> {
        std::mem::take(&mut self.effects)
    }

    pub(super) fn take_sends(&mut self) -> Vec<PowerSend> {
        std::mem::take(&mut self.sends)
    }

    pub(super) fn outcome(&mut self, at_ms: u64, send: PowerSend, outcome: SendOutcome) {
        self.apply(at_ms, PowerInput::SendOutcome { send, outcome });
    }
}

impl super::k4::PowerSender for PowerRuntime {
    fn take_sends(&mut self) -> Vec<PowerSend> {
        self.take_sends()
    }

    fn is_current(&self, send: PowerSend) -> bool {
        self.allowed.is_ok()
            && self.connections[send.target.slot.index()]
                == Some(SetupConnection {
                    target: send.target,
                    conn: send.conn,
                })
    }

    fn assemble(
        &self,
        send: PowerSend,
        tracking: &TrackerEvents,
    ) -> Result<Vec<openut_command::Report>, openut_runtime::DropReason> {
        let address = tracking
            .power_address(SetupConnection {
                target: send.target,
                conn: send.conn,
            })
            .ok_or(openut_runtime::DropReason::Disconnected)?;
        send.build(address)
            .map_err(|_| openut_runtime::DropReason::Stopped)
    }

    fn outcome(&mut self, at_ms: u64, send: PowerSend, outcome: SendOutcome) {
        self.outcome(at_ms, send, outcome);
    }
}
