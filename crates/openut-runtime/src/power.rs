//! User-requested power-off coordination. Time and transport are supplied by the caller.

use std::collections::VecDeque;
use std::fmt;

use openut_command::CommandId;
use openut_core::event::Event;

use crate::{ConnId, SendOutcome, SendSeq, Slot, Target, Validity};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PowerConfig {
    pub off_wait_ms: u64,
    pub all_gap_ms: u64,
    pub fail_show_s: u64,
}

impl Default for PowerConfig {
    fn default() -> Self {
        Self {
            off_wait_ms: 3_000,
            all_gap_ms: 100,
            fail_show_s: 60,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PowerBlock {
    HubRunning,
    HubAppeared,
    CaptureOverflow,
    DongleStopped,
    DongleMissing,
    TrialDisabled,
    Conflict(crate::operations::Conflict),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PowerAction {
    Off { slot: Slot, conn: ConnId },
    AllOff,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PowerInput {
    Action(PowerAction),
    Connected {
        target: Target,
        conn: ConnId,
        host: bool,
        usb: bool,
    },
    Disconnected {
        slot: Slot,
        conn: ConnId,
    },
    SendOutcome {
        send: PowerSend,
        outcome: SendOutcome,
    },
    HubAppeared,
    DongleRemoved,
    Stopped,
    Tick,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PowerSend {
    pub seq: SendSeq,
    pub at_ms: u64,
    pub target: Target,
    pub conn: ConnId,
}

impl PowerSend {
    pub const fn id(self) -> CommandId {
        CommandId::Tc41
    }

    pub const fn validity(self) -> Validity {
        Validity::Connection {
            conn: self.conn,
            host: None,
            wifi: None,
        }
    }

    #[cfg(feature = "unverified-commands")]
    pub fn build(
        self,
        address: openut_command::TrackerAddress,
    ) -> Result<Vec<openut_command::Report>, openut_command::AssemblyError> {
        openut_command::tracker_builder(self.id())
            .ok_or(openut_command::AssemblyError::CommandMismatch)?
            .build(address, openut_command::TrackerCommand::PowerOff)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PowerOffMark {
    pub slot: Slot,
    pub conn: ConnId,
    /// The exact timestamp used for this connection's TrackerRemoved event.
    pub at_ms: u64,
    /// The time at which the result and disconnect have both been observed.
    pub ordered_at_ms: u64,
}

impl PowerOffMark {
    pub fn event(self) -> Event {
        Event::UserPowerOff {
            tracker: self.slot.tracker_key(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PowerState {
    Idle,
    Busy,
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PowerView {
    pub slots: [PowerState; Slot::COUNT],
    pub all_off_enabled: bool,
    pub blocked: Option<PowerBlock>,
    pub failures: [bool; Slot::COUNT],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PowerLogKind {
    Pressed,
    Queued,
    SendOutcome { outcome: SendOutcome, matched: bool },
    TimedOut,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PowerLog {
    pub at_ms: u64,
    pub seq: SendSeq,
    pub target: Target,
    pub kind: PowerLogKind,
}

impl fmt::Display for PowerLog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ms TC-41 seq={} 枠 {}（{}） {:?}",
            self.at_ms,
            self.seq.0,
            self.target.slot.number(),
            self.target.label.0,
            self.kind
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PowerOutput {
    Send(PowerSend),
    UserPowerOff(PowerOffMark),
    Blocked(PowerBlock),
    Log(PowerLog),
}

#[derive(Clone, Copy)]
struct Connection {
    target: Target,
    conn: ConnId,
    host: bool,
    usb: bool,
}

#[derive(Clone, Copy, Default)]
enum Phase {
    #[default]
    Idle,
    Queued {
        send: PowerSend,
        ended_at_ms: Option<u64>,
    },
    Sending {
        send: PowerSend,
        sent_at_ms: u64,
    },
    Failed {
        conn: ConnId,
        until_ms: u64,
    },
}

impl Phase {
    fn view(self) -> PowerState {
        match self {
            Self::Idle => PowerState::Idle,
            Self::Queued { .. } | Self::Sending { .. } => PowerState::Busy,
            Self::Failed { .. } => PowerState::Failed,
        }
    }
}

pub struct Power {
    config: PowerConfig,
    now_ms: u64,
    next_seq: u64,
    connections: [Option<Connection>; Slot::COUNT],
    phases: [Phase; Slot::COUNT],
    scheduled: VecDeque<PowerSend>,
    blocked: Option<PowerBlock>,
}

impl Power {
    pub fn new(config: PowerConfig) -> Self {
        Self {
            config,
            now_ms: 0,
            next_seq: 0,
            connections: [None; Slot::COUNT],
            phases: [Phase::Idle; Slot::COUNT],
            scheduled: VecDeque::new(),
            blocked: None,
        }
    }

    /// An input exactly at a wait deadline is accepted before that timeout.
    pub fn apply(
        &mut self,
        at_ms: u64,
        input: PowerInput,
        allowed: Result<(), PowerBlock>,
    ) -> Vec<PowerOutput> {
        self.apply_with_selection(at_ms, input, allowed, [true; Slot::COUNT])
    }

    /// Restrict only the targets of this user action, without revoking earlier actions.
    pub fn apply_with_selection(
        &mut self,
        at_ms: u64,
        input: PowerInput,
        allowed: Result<(), PowerBlock>,
        selection: [bool; Slot::COUNT],
    ) -> Vec<PowerOutput> {
        let at_ms = self.now_ms.max(at_ms);
        self.now_ms = at_ms;
        let mut output = Vec::new();
        self.expire(at_ms, &mut output);
        // Stop signals supersede any scheduled send at this timestamp.
        match input {
            PowerInput::HubAppeared | PowerInput::DongleRemoved | PowerInput::Stopped => {
                let active = self
                    .phases
                    .iter()
                    .any(|phase| phase.view() == PowerState::Busy);
                self.scheduled.clear();
                self.phases.fill(Phase::Idle);
                if matches!(input, PowerInput::DongleRemoved | PowerInput::Stopped) {
                    self.connections.fill(None);
                }
                if active && input != PowerInput::Stopped {
                    self.block(
                        if input == PowerInput::HubAppeared {
                            allowed.err().unwrap_or(PowerBlock::HubRunning)
                        } else if allowed == Err(PowerBlock::DongleStopped) {
                            PowerBlock::DongleStopped
                        } else {
                            PowerBlock::DongleMissing
                        },
                        &mut output,
                    );
                }
                return output;
            }
            _ => {}
        }
        match input {
            PowerInput::Connected {
                target,
                conn,
                host,
                usb,
            } => {
                let index = target.slot.index();
                if self.connections[index].is_none_or(|old| old.conn.0 <= conn.0) {
                    if self.connections[index].is_some_and(|old| old.conn != conn)
                        && !matches!(
                            self.phases[index],
                            Phase::Queued {
                                ended_at_ms: Some(_),
                                ..
                            }
                        )
                    {
                        self.phases[index] = Phase::Idle;
                        self.scheduled
                            .retain(|send| send.target.slot != target.slot);
                    }
                    self.connections[index] = Some(Connection {
                        target,
                        conn,
                        host,
                        usb,
                    });
                }
            }
            PowerInput::Disconnected { slot, conn } => {
                self.disconnected(slot, conn, at_ms, &mut output)
            }
            PowerInput::SendOutcome { send, outcome } => {
                self.outcome(send, outcome, at_ms, allowed, &mut output)
            }
            PowerInput::Action(action) => {
                self.blocked = None;
                if let Err(reason) = allowed {
                    self.block(reason, &mut output);
                } else {
                    self.action(action, at_ms, selection, &mut output);
                }
            }
            PowerInput::Tick => {}
            PowerInput::HubAppeared | PowerInput::DongleRemoved | PowerInput::Stopped => {}
        }
        self.dispatch(at_ms, allowed, &mut output);
        output
    }

    pub fn view(&self) -> PowerView {
        let slots = self.phases.map(Phase::view);
        PowerView {
            all_off_enabled: self
                .connections
                .iter()
                .enumerate()
                .any(|(index, connection)| {
                    connection.is_some_and(|connection| !connection.usb)
                        && slots[index] != PowerState::Busy
                }),
            failures: slots.map(|state| state == PowerState::Failed),
            slots,
            blocked: self.blocked,
        }
    }

    pub fn busy_slots(&self) -> [bool; Slot::COUNT] {
        self.phases.map(|phase| phase.view() == PowerState::Busy)
    }

    fn block(&mut self, reason: PowerBlock, output: &mut Vec<PowerOutput>) {
        if self.blocked != Some(reason) {
            output.push(PowerOutput::Blocked(reason));
        }
        self.blocked = Some(reason);
    }

    fn action(
        &mut self,
        action: PowerAction,
        at_ms: u64,
        selection: [bool; Slot::COUNT],
        output: &mut Vec<PowerOutput>,
    ) {
        let mut selected = match action {
            PowerAction::Off { slot, conn } => self.connections[slot.index()]
                .filter(|connection| {
                    selection[slot.index()] && connection.conn == conn && !connection.usb
                })
                .into_iter()
                .collect::<Vec<_>>(),
            PowerAction::AllOff => self
                .connections
                .iter()
                .flatten()
                .filter(|connection| selection[connection.target.slot.index()] && !connection.usb)
                .copied()
                .collect(),
        };
        selected.sort_by_key(|connection| (connection.host, connection.target.slot));
        let mut delay = 0_u64;
        for connection in selected {
            let index = connection.target.slot.index();
            if self.phases[index].view() == PowerState::Busy {
                continue;
            }
            let Some(seq) = self.next_seq.checked_add(1) else {
                break;
            };
            self.next_seq = seq;
            let send = PowerSend {
                seq: SendSeq(seq),
                at_ms: at_ms.saturating_add(delay),
                target: connection.target,
                conn: connection.conn,
            };
            self.phases[index] = Phase::Queued {
                send,
                ended_at_ms: None,
            };
            self.scheduled.push_back(send);
            output.push(PowerOutput::Log(PowerLog {
                at_ms,
                seq: send.seq,
                target: send.target,
                kind: PowerLogKind::Pressed,
            }));
            delay = delay.saturating_add(self.config.all_gap_ms);
        }
    }

    fn dispatch(
        &mut self,
        at_ms: u64,
        allowed: Result<(), PowerBlock>,
        output: &mut Vec<PowerOutput>,
    ) {
        if let Err(reason) = allowed {
            while let Some(send) = self.scheduled.pop_front() {
                let phase = &mut self.phases[send.target.slot.index()];
                if matches!(*phase, Phase::Queued { send: current, .. } if current == send) {
                    *phase = Phase::Idle;
                    self.block(reason, output);
                }
            }
            return;
        }
        // Different row presses can add an immediate command behind an all-off deadline.
        self.scheduled
            .make_contiguous()
            .sort_by_key(|send| (send.at_ms, send.seq.0));
        while self
            .scheduled
            .front()
            .is_some_and(|send| send.at_ms <= at_ms)
        {
            let mut send = self
                .scheduled
                .pop_front()
                .expect("checked scheduled command");
            let index = send.target.slot.index();
            if !matches!(self.phases[index], Phase::Queued { send: current, ended_at_ms: None } if current == send)
            {
                continue;
            }
            if self.connections[index]
                .is_none_or(|connection| connection.conn != send.conn || connection.usb)
            {
                self.phases[index] = Phase::Idle;
                continue;
            }
            send.at_ms = at_ms;
            self.phases[index] = Phase::Queued {
                send,
                ended_at_ms: None,
            };
            output.push(PowerOutput::Send(send));
            output.push(PowerOutput::Log(PowerLog {
                at_ms: send.at_ms,
                seq: send.seq,
                target: send.target,
                kind: PowerLogKind::Queued,
            }));
            // A late tick must not collapse client and host sends into one burst.
            let mut earliest = at_ms.saturating_add(self.config.all_gap_ms);
            for queued in &mut self.scheduled {
                let old = *queued;
                queued.at_ms = queued.at_ms.max(earliest);
                earliest = queued.at_ms.saturating_add(self.config.all_gap_ms);
                if let Phase::Queued { send, .. } = &mut self.phases[queued.target.slot.index()]
                    && *send == old
                {
                    *send = *queued;
                }
            }
        }
    }

    fn disconnected(
        &mut self,
        slot: Slot,
        conn: ConnId,
        at_ms: u64,
        output: &mut Vec<PowerOutput>,
    ) {
        let index = slot.index();
        if self.connections[index].is_some_and(|connection| connection.conn == conn) {
            self.connections[index] = None;
        }
        match self.phases[index] {
            Phase::Queued {
                send,
                ended_at_ms: None,
            } if send.conn == conn => {
                if self.scheduled.iter().any(|queued| *queued == send) {
                    self.phases[index] = Phase::Idle;
                    self.scheduled.retain(|queued| *queued != send);
                } else {
                    self.phases[index] = Phase::Queued {
                        send,
                        ended_at_ms: Some(at_ms),
                    };
                }
            }
            Phase::Sending { send, .. } if send.conn == conn => {
                self.mark(send, at_ms, at_ms, output)
            }
            Phase::Failed { conn: failed, .. } if failed == conn => {
                self.phases[index] = Phase::Idle
            }
            _ => {}
        }
    }

    fn outcome(
        &mut self,
        send: PowerSend,
        outcome: SendOutcome,
        at_ms: u64,
        allowed: Result<(), PowerBlock>,
        output: &mut Vec<PowerOutput>,
    ) {
        let index = send.target.slot.index();
        let matched =
            matches!(self.phases[index], Phase::Queued { send: current, .. } if current == send);
        output.push(PowerOutput::Log(PowerLog {
            at_ms,
            seq: send.seq,
            target: send.target,
            kind: PowerLogKind::SendOutcome { outcome, matched },
        }));
        if !matched {
            return;
        }
        let Phase::Queued { ended_at_ms, .. } = self.phases[index] else {
            return;
        };
        match outcome {
            SendOutcome::Sent | SendOutcome::Failed => {
                if let Some(ended_at_ms) = ended_at_ms {
                    self.mark(send, ended_at_ms, at_ms, output);
                } else {
                    self.phases[index] = Phase::Sending {
                        send,
                        sent_at_ms: at_ms,
                    };
                }
            }
            SendOutcome::Dropped(_) => {
                self.phases[index] = Phase::Idle;
                if let Err(reason) = allowed {
                    self.block(reason, output);
                }
            }
        }
    }

    fn mark(
        &mut self,
        send: PowerSend,
        at_ms: u64,
        ordered_at_ms: u64,
        output: &mut Vec<PowerOutput>,
    ) {
        self.phases[send.target.slot.index()] = Phase::Idle;
        output.push(PowerOutput::UserPowerOff(PowerOffMark {
            slot: send.target.slot,
            conn: send.conn,
            at_ms,
            ordered_at_ms,
        }));
    }

    fn expire(&mut self, at_ms: u64, output: &mut Vec<PowerOutput>) {
        for phase in &mut self.phases {
            match *phase {
                Phase::Queued {
                    ended_at_ms: Some(ended),
                    ..
                } if ended.saturating_add(self.config.off_wait_ms) < at_ms => *phase = Phase::Idle,
                Phase::Sending { send, sent_at_ms }
                    if sent_at_ms.saturating_add(self.config.off_wait_ms) < at_ms =>
                {
                    let deadline = sent_at_ms.saturating_add(self.config.off_wait_ms);
                    *phase = Phase::Failed {
                        conn: send.conn,
                        until_ms: deadline
                            .saturating_add(self.config.fail_show_s.saturating_mul(1_000)),
                    };
                    output.push(PowerOutput::Log(PowerLog {
                        at_ms: deadline,
                        seq: send.seq,
                        target: send.target,
                        kind: PowerLogKind::TimedOut,
                    }));
                }
                _ => {}
            }
            if matches!(*phase, Phase::Failed { until_ms, .. } if until_ms <= at_ms) {
                *phase = Phase::Idle;
            }
        }
    }
}
