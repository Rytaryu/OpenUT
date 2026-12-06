//! User-requested power-off coordination. Time and transport are supplied by the caller.

use std::collections::VecDeque;
use std::fmt;

use openut_command::CommandId;
use openut_core::event::Event;

use crate::exit::{
    EXIT_MARGIN_MS, ExitFailure, ExitFailureReason, ExitLog, ExitLogKind, ExitNotSentReason,
    ExitProgress, ExitResult, ExitSuccess,
};
use crate::{ConnId, DropReason, SendOutcome, SendSeq, Slot, Target, Validity};

pub const NOTICE_CUT_MS: u64 = 10_000;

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
    FeatureUnavailable,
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
        identified: bool,
    },
    Disconnected {
        slot: Slot,
        conn: ConnId,
    },
    PowerOffNotice {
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
    pub identifying: [bool; Slot::COUNT],
    pub all_off_enabled: bool,
    pub blocked: Option<PowerBlock>,
    pub failures: [bool; Slot::COUNT],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PowerLogKind {
    IgnoredIdentifying,
    Pressed,
    Queued,
    SendOutcome { outcome: SendOutcome, matched: bool },
    Confirmed,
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
        if self.kind == PowerLogKind::IgnoredIdentifying {
            return write!(
                f,
                "{} ms TC-41 枠 {}（{}） 名乗り待ちのため送らなかった",
                self.at_ms,
                self.target.slot.number(),
                self.target.label.0
            );
        }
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
    ExitLog(ExitLog),
}

#[derive(Clone, Copy)]
struct ExitMember {
    target: Target,
    conn: ConnId,
    seq: Option<SendSeq>,
    issued: bool,
    disconnected: bool,
    result: Option<Result<ExitSuccess, ExitFailureReason>>,
}

struct ExitSession {
    progress: ExitProgress,
    members: [Option<ExitMember>; Slot::COUNT],
    result: Option<ExitResult>,
}

#[derive(Clone, Copy)]
struct RetiredAttempt {
    send: PowerSend,
    ended_at_ms: u64,
}

#[derive(Clone, Copy)]
struct Connection {
    target: Target,
    conn: ConnId,
    host: bool,
    usb: bool,
    identified: bool,
}

#[derive(Clone, Copy, Default)]
enum Phase {
    #[default]
    Idle,
    Queued {
        send: PowerSend,
        ended_at_ms: Option<u64>,
        noticed_at_ms: Option<u64>,
    },
    Sending {
        send: PowerSend,
        sent_at_ms: u64,
    },
    Confirmed {
        send: PowerSend,
        noticed_at_ms: u64,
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
            Self::Queued { .. } | Self::Sending { .. } | Self::Confirmed { .. } => PowerState::Busy,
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
    exit_preparing: bool,
    exit: Option<ExitSession>,
    retired: Vec<RetiredAttempt>,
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
            exit_preparing: false,
            exit: None,
            retired: Vec::new(),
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
        // Earlier power wait deadlines take precedence over the outer exit limit.
        // Neither this step nor the outer limit processes a late result first.
        self.observe_exit(at_ms, PowerInput::Tick, allowed, &mut output);
        self.expire_exit(at_ms, &mut output);
        // Stop signals supersede any scheduled send at this timestamp.
        match input {
            PowerInput::HubAppeared | PowerInput::DongleRemoved | PowerInput::Stopped => {
                let active = self
                    .phases
                    .iter()
                    .any(|phase| phase.view() == PowerState::Busy);
                self.scheduled.clear();
                self.retired.clear();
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
                self.observe_exit(at_ms, input, allowed, &mut output);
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
                identified,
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
                        identified: identified
                            || self.connections[index]
                                .is_some_and(|old| old.conn == conn && old.identified),
                    });
                }
            }
            PowerInput::Disconnected { slot, conn } => {
                self.disconnected(slot, conn, at_ms, &mut output)
            }
            PowerInput::PowerOffNotice { slot, conn } => {
                self.notice(slot, conn, at_ms, &mut output)
            }
            PowerInput::SendOutcome { send, outcome } => {
                self.outcome(send, outcome, at_ms, allowed, &mut output)
            }
            PowerInput::Action(action) => {
                if self.exit_preparing || self.exit.is_some() {
                    self.observe_exit(at_ms, input, allowed, &mut output);
                    return output;
                }
                self.blocked = None;
                if let PowerAction::Off { slot, conn } = action
                    && self.is_identifying(slot, conn)
                {
                    self.log_identifying(at_ms, slot, &mut output);
                } else if let Err(reason) = allowed {
                    self.block(reason, &mut output);
                } else {
                    self.action(action, at_ms, selection, &mut output);
                }
            }
            PowerInput::Tick => {}
            PowerInput::HubAppeared | PowerInput::DongleRemoved | PowerInput::Stopped => {}
        }
        self.dispatch(at_ms, allowed, &mut output);
        self.observe_exit(at_ms, input, allowed, &mut output);
        output
    }

    /// Record the irreversible user choice before pairing/setup cleanup. No command is made here.
    pub fn prepare_exit(&mut self) -> bool {
        if self.exit_preparing || self.exit.is_some() {
            return false;
        }
        self.exit_preparing = true;
        true
    }

    /// Enter T0 after pairing/setup cleanup finishes (including its own timeout).
    /// The current dongle connections, rather than the earlier dialog snapshot, are selected.
    pub fn begin_exit(
        &mut self,
        at_ms: u64,
        allowed: Result<(), PowerBlock>,
        unpairing: [bool; Slot::COUNT],
    ) -> Vec<PowerOutput> {
        if self.exit.is_some() {
            return Vec::new();
        }
        let at_ms = self.now_ms.max(at_ms);
        self.now_ms = at_ms;
        let mut output = Vec::new();
        self.expire(at_ms, &mut output);
        let mut selection = [false; Slot::COUNT];
        let mut send_count = 0;
        let mut wait_count = 0;
        let mut skipped_count = 0;
        // A disconnected old connection can still be awaiting its HID result while
        // a new tracker owns this slot. Keep that old reconciliation independently;
        // it must neither suppress a new tracker request nor mark that tracker off.
        for (index, connection) in self.connections.iter().enumerate() {
            if let Some(connection) = connection
                && let Phase::Queued {
                    send,
                    ended_at_ms: Some(ended_at_ms),
                    ..
                } = self.phases[index]
                && send.conn != connection.conn
            {
                self.retired.push(RetiredAttempt { send, ended_at_ms });
                self.phases[index] = Phase::Idle;
            }
        }
        let mut members = std::array::from_fn(|index| {
            let connection = self.connections[index].filter(|connection| !connection.usb)?;
            let (seq, issued) = match self.phases[index] {
                Phase::Queued { send, .. } => (
                    Some(send.seq),
                    !self.scheduled.iter().any(|queued| *queued == send),
                ),
                Phase::Sending { send, .. } | Phase::Confirmed { send, .. } => {
                    (Some(send.seq), true)
                }
                Phase::Idle | Phase::Failed { .. } => (None, false),
            };
            let result = if !connection.identified {
                skipped_count += 1;
                Some(Err(ExitFailureReason::NotSent(
                    ExitNotSentReason::Identifying,
                )))
            } else if let Err(reason) = allowed {
                skipped_count += 1;
                Some(Err(ExitFailureReason::NotSent(ExitNotSentReason::Blocked(
                    reason,
                ))))
            } else if unpairing[index] {
                skipped_count += 1;
                Some(Err(ExitFailureReason::NotSent(
                    ExitNotSentReason::Unpairing,
                )))
            } else if matches!(self.phases[index], Phase::Confirmed { .. }) {
                wait_count += 1;
                Some(Ok(ExitSuccess::Notice))
            } else if seq.is_some() {
                wait_count += 1;
                None
            } else {
                selection[index] = true;
                send_count += 1;
                None
            };
            Some(ExitMember {
                target: connection.target,
                conn: connection.conn,
                seq,
                issued,
                disconnected: false,
                result,
            })
        });
        // A pre-existing, not-yet-issued request must not collide with an unpair.
        self.scheduled
            .retain(|send| !unpairing[send.target.slot.index()]);
        if allowed.is_ok() {
            self.action(PowerAction::AllOff, at_ms, selection, &mut output);
        }
        for (index, member) in members.iter_mut().enumerate() {
            let Some(member) = member else { continue };
            if !selection[index] {
                continue;
            }
            if let Phase::Queued { send, .. } = self.phases[index] {
                member.seq = Some(send.seq);
            } else {
                member.result = Some(Err(ExitFailureReason::NotSent(
                    ExitNotSentReason::Unavailable,
                )));
                send_count -= 1;
                skipped_count += 1;
            }
        }
        let count = send_count + wait_count;
        let progress = ExitProgress {
            t0_ms: at_ms,
            deadline_ms: (count > 0).then(|| {
                at_ms.saturating_add(
                    ((count - 1) as u64)
                        .saturating_mul(self.config.all_gap_ms)
                        .saturating_add(self.config.off_wait_ms)
                        .saturating_add(EXIT_MARGIN_MS),
                )
            }),
            send_count,
            wait_count,
            skipped_count,
        };
        self.exit_preparing = false;
        self.exit = Some(ExitSession {
            progress,
            members,
            result: None,
        });
        output.push(PowerOutput::ExitLog(ExitLog {
            at_ms,
            kind: ExitLogKind::Started(progress),
        }));
        self.dispatch(at_ms, allowed, &mut output);
        self.observe_exit(at_ms, PowerInput::Tick, allowed, &mut output);
        output
    }

    pub fn exit_progress(&self) -> Option<ExitProgress> {
        self.exit.as_ref().map(|session| session.progress)
    }

    pub fn exit_result(&self) -> Option<&ExitResult> {
        self.exit
            .as_ref()
            .and_then(|session| session.result.as_ref())
    }

    fn expire_exit(&mut self, at_ms: u64, output: &mut Vec<PowerOutput>) {
        let Some(session) = &mut self.exit else {
            return;
        };
        if session.result.is_some()
            || !session
                .progress
                .deadline_ms
                .is_some_and(|deadline| deadline < at_ms)
        {
            return;
        }
        for member in session.members.iter_mut().flatten() {
            if member.result.is_none() {
                member.result = Some(Err(ExitFailureReason::Deadline));
            }
        }
        // Stop not-yet-issued commands, but keep live phases for late outcomes and marks.
        self.scheduled.retain(|send| {
            !session.members[send.target.slot.index()]
                .is_some_and(|member| member.seq == Some(send.seq))
        });
        Self::finish_exit(session, at_ms, output);
    }

    fn observe_exit(
        &mut self,
        at_ms: u64,
        input: PowerInput,
        allowed: Result<(), PowerBlock>,
        output: &mut Vec<PowerOutput>,
    ) {
        let Some(session) = &mut self.exit else {
            return;
        };
        if session.result.is_some() {
            return;
        }
        for item in output.iter() {
            match *item {
                PowerOutput::Send(send) => {
                    if let Some(member) = &mut session.members[send.target.slot.index()]
                        && member.seq == Some(send.seq)
                    {
                        member.issued = true;
                    }
                }
                PowerOutput::UserPowerOff(mark) => {
                    if let Some(member) = &mut session.members[mark.slot.index()]
                        && member.conn == mark.conn
                        && member.result.is_none()
                    {
                        member.result = Some(Ok(ExitSuccess::Disconnected));
                    }
                }
                PowerOutput::Log(log) => {
                    if let Some(member) = &mut session.members[log.target.slot.index()]
                        && member.seq == Some(log.seq)
                        && member.result.is_none()
                    {
                        match log.kind {
                            PowerLogKind::SendOutcome {
                                outcome: SendOutcome::Dropped(reason),
                                matched: true,
                            } => {
                                member.result = Some(Err(ExitFailureReason::Dropped(reason)));
                            }
                            PowerLogKind::Confirmed => {
                                member.result = Some(Ok(ExitSuccess::Notice));
                            }
                            PowerLogKind::TimedOut => {
                                member.result = Some(Err(ExitFailureReason::Failed))
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        for (index, member) in session.members.iter_mut().enumerate() {
            let Some(member) = member else { continue };
            if let PowerInput::Disconnected { slot, conn } = input
                && slot.index() == index
                && conn == member.conn
            {
                member.disconnected = true;
            }
            if member.result.is_some() {
                continue;
            }
            let current_attempt = match self.phases[index] {
                Phase::Queued { send, .. }
                | Phase::Sending { send, .. }
                | Phase::Confirmed { send, .. } => Some(send.seq),
                _ => None,
            };
            if current_attempt == member.seq {
                continue;
            }
            let reason = if let Err(reason) = allowed {
                ExitFailureReason::NotSent(ExitNotSentReason::Blocked(reason))
            } else if member.disconnected && member.issued {
                ExitFailureReason::Failed
            } else if member.issued {
                ExitFailureReason::Dropped(DropReason::Disconnected)
            } else {
                ExitFailureReason::NotSent(ExitNotSentReason::Disconnected)
            };
            member.result = Some(Err(reason));
        }
        Self::finish_exit(session, at_ms, output);
    }

    fn finish_exit(session: &mut ExitSession, at_ms: u64, output: &mut Vec<PowerOutput>) {
        if session.result.is_some()
            || session
                .members
                .iter()
                .flatten()
                .any(|member| member.result.is_none())
        {
            return;
        }
        let result = ExitResult {
            successes: session
                .members
                .map(|member| member.and_then(|member| member.result.and_then(Result::ok))),
            failures: session.members.map(|member| {
                member.and_then(|member| match member.result {
                    Some(Err(reason)) => Some(ExitFailure {
                        target: member.target,
                        conn: member.conn,
                        reason,
                    }),
                    _ => None,
                })
            }),
        };
        session.result = Some(result);
        output.push(PowerOutput::ExitLog(ExitLog {
            at_ms,
            kind: ExitLogKind::Finished(result),
        }));
    }

    pub fn view(&self) -> PowerView {
        let slots = self.phases.map(Phase::view);
        PowerView {
            all_off_enabled: self
                .connections
                .iter()
                .enumerate()
                .any(|(index, connection)| {
                    connection.is_some_and(|connection| !connection.usb && connection.identified)
                        && slots[index] != PowerState::Busy
                }),
            failures: slots.map(|state| state == PowerState::Failed),
            slots,
            identifying: self
                .connections
                .map(|connection| connection.is_some_and(|connection| !connection.identified)),
            blocked: self.blocked,
        }
    }

    pub fn busy_slots(&self) -> [bool; Slot::COUNT] {
        self.phases.map(|phase| phase.view() == PowerState::Busy)
    }

    pub fn is_identifying(&self, slot: Slot, conn: ConnId) -> bool {
        self.connections[slot.index()]
            .is_some_and(|connection| connection.conn == conn && !connection.identified)
    }

    fn log_identifying(&self, at_ms: u64, slot: Slot, output: &mut Vec<PowerOutput>) {
        if let Some(connection) = self.connections[slot.index()] {
            output.push(PowerOutput::Log(PowerLog {
                at_ms,
                seq: SendSeq(self.next_seq),
                target: connection.target,
                kind: PowerLogKind::IgnoredIdentifying,
            }));
        }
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
        if action == PowerAction::AllOff {
            for connection in self.connections.iter().flatten() {
                if selection[connection.target.slot.index()]
                    && !connection.usb
                    && !connection.identified
                {
                    self.log_identifying(at_ms, connection.target.slot, output);
                }
            }
        }
        let mut selected = match action {
            PowerAction::Off { slot, conn } => self.connections[slot.index()]
                .filter(|connection| {
                    selection[slot.index()]
                        && connection.conn == conn
                        && !connection.usb
                        && connection.identified
                })
                .into_iter()
                .collect::<Vec<_>>(),
            PowerAction::AllOff => self
                .connections
                .iter()
                .flatten()
                .filter(|connection| {
                    selection[connection.target.slot.index()]
                        && !connection.usb
                        && connection.identified
                })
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
                noticed_at_ms: None,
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
        // Pairing/setup cleanup finishes before either old or new TC-41 requests issue.
        if self.exit_preparing && self.exit.is_none() {
            return;
        }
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
            if !matches!(self.phases[index], Phase::Queued { send: current, ended_at_ms: None, .. } if current == send)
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
                noticed_at_ms: None,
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
                noticed_at_ms,
            } if send.conn == conn => {
                if self.scheduled.iter().any(|queued| *queued == send) {
                    self.phases[index] = Phase::Idle;
                    self.scheduled.retain(|queued| *queued != send);
                } else {
                    self.phases[index] = Phase::Queued {
                        send,
                        ended_at_ms: Some(at_ms),
                        noticed_at_ms,
                    };
                }
            }
            Phase::Sending { send, .. } | Phase::Confirmed { send, .. } if send.conn == conn => {
                self.mark(send, at_ms, at_ms, output)
            }
            Phase::Failed { conn: failed, .. } if failed == conn => {
                self.phases[index] = Phase::Idle
            }
            _ => {}
        }
    }

    fn notice(&mut self, slot: Slot, conn: ConnId, at_ms: u64, output: &mut Vec<PowerOutput>) {
        let index = slot.index();
        match self.phases[index] {
            Phase::Queued {
                send,
                ended_at_ms,
                noticed_at_ms,
            } if send.conn == conn => {
                self.phases[index] = Phase::Queued {
                    send,
                    ended_at_ms,
                    noticed_at_ms: noticed_at_ms.or(Some(at_ms)),
                };
            }
            Phase::Sending { send, .. } if send.conn == conn => {
                self.confirm(send, at_ms, at_ms, output);
            }
            _ => {}
        }
    }

    fn confirm(
        &mut self,
        send: PowerSend,
        noticed_at_ms: u64,
        at_ms: u64,
        output: &mut Vec<PowerOutput>,
    ) {
        self.phases[send.target.slot.index()] = Phase::Confirmed {
            send,
            noticed_at_ms,
        };
        output.push(PowerOutput::Log(PowerLog {
            at_ms,
            seq: send.seq,
            target: send.target,
            kind: PowerLogKind::Confirmed,
        }));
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
        let retired = self.retired.iter().position(|attempt| attempt.send == send);
        let matched = retired.is_some()
            || matches!(self.phases[index], Phase::Queued { send: current, .. } if current == send);
        output.push(PowerOutput::Log(PowerLog {
            at_ms,
            seq: send.seq,
            target: send.target,
            kind: PowerLogKind::SendOutcome { outcome, matched },
        }));
        if !matched {
            return;
        }
        if let Some(index) = retired {
            let attempt = self.retired.remove(index);
            if matches!(outcome, SendOutcome::Sent | SendOutcome::Failed) {
                output.push(PowerOutput::UserPowerOff(PowerOffMark {
                    slot: send.target.slot,
                    conn: send.conn,
                    at_ms: attempt.ended_at_ms,
                    ordered_at_ms: at_ms,
                }));
            }
            return;
        }
        let Phase::Queued {
            ended_at_ms,
            noticed_at_ms,
            ..
        } = self.phases[index]
        else {
            return;
        };
        match outcome {
            SendOutcome::Sent | SendOutcome::Failed => {
                if let Some(ended_at_ms) = ended_at_ms {
                    self.mark(send, ended_at_ms, at_ms, output);
                } else if let Some(noticed_at_ms) = noticed_at_ms
                    && at_ms <= noticed_at_ms.saturating_add(self.config.off_wait_ms)
                {
                    self.confirm(send, noticed_at_ms, at_ms, output);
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
        self.retired
            .retain(|attempt| attempt.ended_at_ms.saturating_add(self.config.off_wait_ms) >= at_ms);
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
                Phase::Confirmed {
                    send,
                    noticed_at_ms,
                } if noticed_at_ms.saturating_add(NOTICE_CUT_MS) < at_ms => {
                    let deadline = noticed_at_ms.saturating_add(NOTICE_CUT_MS);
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
