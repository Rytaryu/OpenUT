//! Startup and disconnect wake coordination with caller-supplied time and receipts.

use std::fmt;

mod refresh;

pub use refresh::{PAIR_REFRESH_AFTER_MS, PAIR_REFRESH_RETRY_MS, REWAKE_CHECK_MS};
use refresh::{RefreshRequest, RefreshState};

use openut_command::{CommandId, Report};
use openut_dongle::decode::SlotStatus;

use crate::pairing::PairingRefreshContext;
use crate::{ConnId, Current, DropReason, SendOutcome, SendSeq, Slot, Validity};

pub const REWAKE_DELAY_MS: u64 = 1_000;
pub const REWAKE_GAP_MS: u64 = 5_000;

const MAX_EARLY_STATUSES: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WakeConfig {
    pub enabled: bool,
    pub watch_ms: u64,
    pub reply_ms: u64,
}

impl Default for WakeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            watch_ms: 3_000,
            reply_ms: 1_000,
        }
    }
}

/// The startup sequence alone determines waiting guidance for this run.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum StartupWakeOutcome {
    Pending,
    Woken,
    NotNeeded,
    #[default]
    Unavailable,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WakeView {
    pub startup: StartupWakeOutcome,
    /// Any recorded slot in the latest received 0x1E report, or no report yet.
    pub recorded_slots: Option<bool>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WakeFacts {
    pub current: Current,
    pub unpairing: [bool; Slot::COUNT],
    pub permitted: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceivedSlots {
    pub received_at_us: u64,
    pub slots: [SlotStatus; Slot::COUNT],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeInput {
    Tick,
    /// A real connection-cut notice, after the runtime has processed the cut.
    Disconnected(Slot),
    /// Pairing (including its closing phase) or setup currently owns the dongle.
    RewakePaused(bool),
    /// Dialog changes and K5 query ownership, observed before ticking the clock.
    PairingRefresh(PairingRefreshContext),
    /// The exit flow entered its power-off stage; wake commands stay disabled.
    PowerExit,
    /// The runtime just changed this connection to Departing after APF or APR.
    Departing {
        slot: Slot,
        conn: ConnId,
    },
    Statuses(ReceivedSlots),
    /// All normal-reader input through this capture time has been processed.
    CapturedThrough(u64),
    QuerySent {
        seq: SendSeq,
        sent_at_us: u64,
        reply: Option<ReceivedSlots>,
    },
    Outcome {
        send: WakeSend,
        outcome: SendOutcome,
    },
    UnpairPressed(Slot),
    Stop,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WakeCycle {
    Startup,
    Rewake,
    Refresh(RefreshRequest),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WakeCommand {
    Query,
    Departing {
        slot: Slot,
        conn: ConnId,
    },
    Recorded {
        slots: [SlotStatus; Slot::COUNT],
        excluded: [bool; Slot::COUNT],
    },
}

/// A query or a wake authorized by its original decoded slot-status reply.
///
/// Callers can only narrow a wake through [`Wake::recheck`]. They cannot create
/// an arbitrary mask or turn a query into authorization to wake a slot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WakeSend {
    seq: SendSeq,
    at_ms: u64,
    command: WakeCommand,
    cycle: WakeCycle,
}

impl WakeSend {
    pub const fn seq(self) -> SendSeq {
        self.seq
    }

    pub const fn id(self) -> CommandId {
        match self.command {
            WakeCommand::Query => CommandId::Dc04w,
            WakeCommand::Departing { .. } => CommandId::Dc03p,
            WakeCommand::Recorded { .. } => CommandId::Dc03w,
        }
    }

    pub const fn departure(self) -> Option<(Slot, ConnId)> {
        match self.command {
            WakeCommand::Departing { slot, conn } => Some((slot, conn)),
            _ => None,
        }
    }

    pub const fn is_rewake(self) -> bool {
        matches!(self.cycle, WakeCycle::Rewake)
    }

    pub const fn is_refresh(self) -> bool {
        matches!(self.cycle, WakeCycle::Refresh(_))
    }

    pub const fn at_ms(self) -> u64 {
        self.at_ms
    }

    pub fn selected(self) -> [bool; Slot::COUNT] {
        match self.command {
            WakeCommand::Query => [false; Slot::COUNT],
            WakeCommand::Departing { slot, .. } => {
                std::array::from_fn(|index| index == slot.index())
            }
            WakeCommand::Recorded { slots, excluded } => std::array::from_fn(|index| {
                const RECORDED: u8 = 1 << 1;
                const ACCEPTING: u8 = 1 << 2;
                !excluded[index]
                    && slots[index].flags & RECORDED != 0
                    && slots[index].flags & ACCEPTING == 0
            }),
        }
    }

    /// Assemble only in a trial build, preserving the reply-derived slot type.
    pub fn build(self) -> Option<Report> {
        #[cfg(feature = "unverified-commands")]
        {
            match self.command {
                WakeCommand::Query => Some(openut_command::query_wake_slots()),
                WakeCommand::Departing { slot, .. } => {
                    let slot = openut_command::PairingSlot::new(slot.number())?;
                    Some(openut_command::wake_departing_slot(slot))
                }
                WakeCommand::Recorded { slots, excluded } => {
                    let recorded = openut_command::RecordedPairingSlots::from_statuses(
                        slots.map(Some),
                        excluded,
                    );
                    openut_command::wake_recorded_slots(&recorded)
                }
            }
        }
        #[cfg(not(feature = "unverified-commands"))]
        {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DepartureSkip {
    Disabled,
    Paused,
    PowerExit,
    Stopped,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeLog {
    Woke([bool; Slot::COUNT]),
    Rewoke([bool; Slot::COUNT]),
    RewakeNoTargets,
    RewakeReplyTimedOut,
    RewakeWaiting,
    DepartureWoke(Slot),
    DepartureSkipped { slot: Slot, reason: DepartureSkip },
    NoTargets,
    ReplyTimedOut,
    Disabled,
    Changed([bool; Slot::COUNT]),
    UnpairChanged([bool; Slot::COUNT]),
}

impl fmt::Display for WakeLog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Woke(selected) => {
                f.write_str("ドングルの記録のある枠を起こしました（枠 ")?;
                write_slots(f, selected)?;
                f.write_str("）")
            }
            Self::DepartureWoke(slot) => write!(
                f,
                "電源を切ったトラッカーの枠を起こしました（枠 {}）",
                slot.number()
            ),
            Self::DepartureSkipped { slot, reason } => {
                let reason = match reason {
                    DepartureSkip::Disabled => "設定で切っているため",
                    DepartureSkip::Paused => "ペアリングとセットアップの操作が終わるまで待つため",
                    DepartureSkip::PowerExit => "終了のため",
                    DepartureSkip::Stopped => "送信を止めたため",
                };
                write!(
                    f,
                    "{reason}、電源を切ったトラッカーの枠を起こしません（枠 {}）",
                    slot.number()
                )
            }
            Self::Rewoke(selected) => {
                f.write_str("切れたトラッカーの枠を起こしました（枠 ")?;
                write_slots(f, selected)?;
                f.write_str("）")
            }
            Self::RewakeNoTargets => f.write_str("起こし直す枠はありません"),
            Self::RewakeReplyTimedOut => {
                f.write_str("枠の状態が届かなかったため、起こし直しませんでした")
            }
            Self::RewakeWaiting => {
                f.write_str("ペアリングとセットアップの操作が終わるまで、起こし直しを待ちます")
            }
            Self::NoTargets => f.write_str("起こす枠はありません"),
            Self::ReplyTimedOut => {
                f.write_str("枠の状態が届かなかったため、ドングルの枠を起こしませんでした")
            }
            Self::Disabled => f.write_str("設定で切っているため、ドングルの枠を起こしません"),
            Self::UnpairChanged(selected) => {
                f.write_str("ペアリングを解除する操作があったため、起こすのをやめました（枠 ")?;
                write_slots(f, selected)?;
                f.write_str("）")
            }
            Self::Changed(selected) => {
                f.write_str("起こす前にトラッカーがつながったため、起こすのをやめました（枠 ")?;
                write_slots(f, selected)?;
                f.write_str("）")
            }
        }
    }
}

fn write_slots(f: &mut fmt::Formatter<'_>, selected: [bool; Slot::COUNT]) -> fmt::Result {
    let mut separator = "";
    for (index, selected) in selected.into_iter().enumerate() {
        if selected {
            write!(f, "{separator}{index}")?;
            separator = "、";
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeOutput {
    Send(WakeSend),
    Log(WakeLog),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Watching {
        until_ms: u64,
    },
    QueryQueued {
        seq: SendSeq,
        cycle: WakeCycle,
    },
    WaitingReply {
        cycle: WakeCycle,
        sent_at_us: u64,
        until_us: u64,
        first: Option<ReceivedSlots>,
    },
    Done,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct DisconnectMark {
    serial: u64,
    at_ms: u64,
}

pub struct Wake {
    refresh: RefreshState,
    enabled: bool,
    rewake_enabled: bool,
    rewake_paused: bool,
    power_exiting: bool,
    noticed_connections: [Option<ConnId>; Slot::COUNT],
    pending_departures: [Option<WakeSend>; Slot::COUNT],
    departure_outcomes: [Option<(ConnId, SendOutcome)>; Slot::COUNT],
    startup_done: bool,
    startup_outcome: StartupWakeOutcome,
    latest_records: Option<(u64, bool)>,
    next_seq: u64,
    next_disconnect: u64,
    pending_disconnects: [Option<DisconnectMark>; Slot::COUNT],
    cycle_disconnects: [Option<DisconnectMark>; Slot::COUNT],
    rewake_ready_ms: Option<u64>,
    gap_until_ms: u64,
    waiting_logged: bool,
    reply_ms: u64,
    now_ms: u64,
    captured_through_us: u64,
    phase: Phase,
    early_statuses: Vec<ReceivedSlots>,
    cancelled: bool,
    disabled_log_pending: bool,
    pending_wake: Option<WakeSend>,
    unpair_pressed: [bool; Slot::COUNT],
}

impl Wake {
    pub fn new(config: WakeConfig, opened_ms: u64) -> Self {
        Self {
            refresh: RefreshState::default(),
            enabled: config.enabled,
            rewake_enabled: config.enabled,
            rewake_paused: false,
            power_exiting: false,
            noticed_connections: [None; Slot::COUNT],
            pending_departures: [None; Slot::COUNT],
            departure_outcomes: [None; Slot::COUNT],
            startup_done: !config.enabled,
            startup_outcome: if config.enabled {
                StartupWakeOutcome::Pending
            } else {
                StartupWakeOutcome::Unavailable
            },
            latest_records: None,
            next_seq: 0,
            next_disconnect: 0,
            pending_disconnects: [None; Slot::COUNT],
            cycle_disconnects: [None; Slot::COUNT],
            rewake_ready_ms: None,
            gap_until_ms: opened_ms,
            waiting_logged: false,
            reply_ms: config.reply_ms,
            now_ms: opened_ms,
            captured_through_us: 0,
            phase: if config.enabled {
                Phase::Watching {
                    until_ms: opened_ms.saturating_add(config.watch_ms),
                }
            } else {
                Phase::Done
            },
            early_statuses: Vec::new(),
            cancelled: false,
            disabled_log_pending: !config.enabled,
            pending_wake: None,
            unpair_pressed: [false; Slot::COUNT],
        }
    }

    pub fn view(&self) -> WakeView {
        WakeView {
            startup: self.startup_outcome,
            recorded_slots: self.latest_records.map(|(_, recorded)| recorded),
        }
    }

    fn observe_records(&mut self, report: ReceivedSlots) {
        if self
            .latest_records
            .is_none_or(|(at, _)| report.received_at_us >= at)
        {
            self.latest_records = Some((
                report.received_at_us,
                report.slots.iter().any(|slot| slot.flags & (1 << 1) != 0),
            ));
        }
    }

    fn finish_startup(&mut self, outcome: StartupWakeOutcome) {
        if self.startup_outcome == StartupWakeOutcome::Pending {
            self.startup_outcome = outcome;
        }
    }

    /// Disable only reconnect wakes; the startup sequence remains unchanged.
    pub fn with_rewake(mut self, enabled: bool) -> Self {
        self.rewake_enabled = self.enabled && enabled;
        self
    }

    pub fn departure_outcome(&self, slot: Slot, conn: ConnId) -> Option<SendOutcome> {
        self.departure_outcomes[slot.index()]
            .filter(|(seen, _)| *seen == conn)
            .map(|(_, outcome)| outcome)
    }

    /// The caller may drive this deadline without further device input.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        if self.cancelled || self.power_exiting {
            return None;
        }
        let wake_deadline = match self.phase {
            Phase::Watching { until_ms } => Some(until_ms),
            Phase::WaitingReply { until_us, .. } => Some(until_us / 1_000 + 1),
            Phase::Done if self.can_begin_rewake() => self
                .rewake_ready_ms
                .map(|ready| ready.max(self.gap_until_ms)),
            _ => None,
        };
        wake_deadline
            .into_iter()
            .chain(
                self.can_begin_refresh()
                    .then(|| self.refresh.due_ms())
                    .flatten(),
            )
            .min()
    }

    /// A reply at the deadline is accepted. Only an actual query send starts it.
    pub fn apply(&mut self, at_ms: u64, input: WakeInput, facts: WakeFacts) -> Vec<WakeOutput> {
        self.now_ms = self.now_ms.max(at_ms);
        // Display evidence is independent of query authorization and survives stops.
        match input {
            WakeInput::Statuses(report)
            | WakeInput::QuerySent {
                reply: Some(report),
                ..
            } => self.observe_records(report),
            _ => {}
        }
        let mut output = Vec::new();
        if std::mem::take(&mut self.disabled_log_pending) {
            output.push(WakeOutput::Log(WakeLog::Disabled));
        }

        if let WakeInput::Outcome { send, outcome } = input
            && let Some((slot, conn)) = send.departure()
            && self.pending_departures[slot.index()].is_some_and(|pending| pending.seq == send.seq)
        {
            self.pending_departures[slot.index()] = None;
            self.departure_outcomes[slot.index()] = Some((conn, outcome));
            if outcome == SendOutcome::Sent {
                output.push(WakeOutput::Log(WakeLog::DepartureWoke(slot)));
            }
        }

        if matches!(input, WakeInput::PowerExit) {
            self.finish_startup(StartupWakeOutcome::Unavailable);
            self.refresh.cancel();
            self.power_exiting = true;
            self.phase = Phase::Done;
            self.early_statuses.clear();
            self.pending_disconnects = [None; Slot::COUNT];
        }

        if let WakeInput::UnpairPressed(slot) = input
            && self.pending_wake.is_some()
        {
            self.unpair_pressed[slot.index()] = true;
        }

        if let WakeInput::Outcome { send, outcome } = input
            && self
                .pending_wake
                .is_some_and(|pending| pending.seq == send.seq)
        {
            // A stopped or paused queue still owns its outstanding receipt.
            if send.cycle == WakeCycle::Startup
                && matches!(send.command, WakeCommand::Recorded { .. })
            {
                if outcome == SendOutcome::Sent {
                    // The receipt is physical evidence, even if stop arrived first.
                    self.startup_outcome = StartupWakeOutcome::Woken;
                } else {
                    self.finish_startup(StartupWakeOutcome::Unavailable);
                }
            }
            self.pending_wake = None;
            self.gap_until_ms = self.now_ms.saturating_add(REWAKE_GAP_MS);
            match outcome {
                SendOutcome::Sent => {
                    if !send.is_rewake() || self.rewake_enabled {
                        self.refresh.wake_sent(self.now_ms);
                    }
                    output.push(WakeOutput::Log(if send.is_rewake() {
                        WakeLog::Rewoke(send.selected())
                    } else {
                        WakeLog::Woke(send.selected())
                    }));
                    // A receipt can arrive after pause restored the in-flight cuts.
                    for (pending, covered) in self
                        .pending_disconnects
                        .iter_mut()
                        .zip(self.cycle_disconnects)
                    {
                        if *pending == covered {
                            *pending = None;
                        }
                    }
                }
                SendOutcome::Dropped(DropReason::SlotConnected) => {
                    output.push(WakeOutput::Log(WakeLog::Changed(send.selected())));
                }
                _ => {}
            }
            self.finish_cycle(send.cycle);
        }

        if matches!(input, WakeInput::Stop) || !facts.permitted {
            self.finish_startup(StartupWakeOutcome::Unavailable);
            self.refresh.cancel();
            self.cancelled = true;
            self.phase = Phase::Done;
            self.early_statuses.clear();
            self.pending_disconnects = [None; Slot::COUNT];
        }
        if let WakeInput::Departing { slot, conn } = input {
            self.departure_notice(slot, conn, facts, &mut output);
        }
        if self.cancelled || self.power_exiting {
            return output;
        }

        match input {
            WakeInput::PairingRefresh(context) => self.refresh.pairing(context),
            WakeInput::Disconnected(slot) if self.rewake_enabled => {
                self.next_disconnect = self.next_disconnect.saturating_add(1);
                self.pending_disconnects[slot.index()] = Some(DisconnectMark {
                    serial: self.next_disconnect,
                    at_ms: self.now_ms,
                });
                self.rewake_ready_ms = Some(self.now_ms.saturating_add(REWAKE_DELAY_MS));
            }
            WakeInput::RewakePaused(paused) if paused != self.rewake_paused => {
                self.rewake_paused = paused;
                if paused {
                    if self.active_cycle() == Some(WakeCycle::Rewake) {
                        self.restore_cycle_disconnects();
                        self.phase = Phase::Done;
                        self.early_statuses.clear();
                    }
                } else {
                    self.waiting_logged = false;
                    if self.pending_disconnects.iter().any(Option::is_some) {
                        self.rewake_ready_ms = Some(self.now_ms.saturating_add(REWAKE_DELAY_MS));
                    }
                }
            }
            _ => {}
        }
        if self.rewake_paused
            && !self.waiting_logged
            && self.pending_disconnects.iter().any(Option::is_some)
        {
            self.waiting_logged = true;
            output.push(WakeOutput::Log(WakeLog::RewakeWaiting));
        }

        // Control updates are published before the runtime's output is enqueued.
        // Only the notice poke belongs ahead of those commands; timed queries
        // wait for the subsequent tick/status input to preserve writer ordering.
        if matches!(
            input,
            WakeInput::RewakePaused(_) | WakeInput::Departing { .. }
        ) {
            return output;
        }

        if let Phase::Watching { until_ms } = self.phase
            && self.now_ms >= until_ms
        {
            self.begin_query(WakeCycle::Startup, until_ms, &mut output);
        } else if self.can_begin_rewake()
            && let Some(ready) = self.rewake_ready_ms
            && self.now_ms >= ready.max(self.gap_until_ms)
        {
            self.begin_query(WakeCycle::Rewake, ready.max(self.gap_until_ms), &mut output);
        } else if self.can_begin_refresh()
            && let Some(request) = self.refresh.take_due(self.now_ms)
        {
            self.begin_query(WakeCycle::Refresh(request), self.now_ms, &mut output);
        }

        match input {
            WakeInput::CapturedThrough(us) => {
                self.captured_through_us = self.captured_through_us.max(us);
            }
            WakeInput::Statuses(status) => {
                self.captured_through_us = self.captured_through_us.max(status.received_at_us);
                match &mut self.phase {
                    Phase::QueryQueued { cycle, .. }
                        if self.early_statuses.len() == MAX_EARLY_STATUSES =>
                    {
                        let cycle = *cycle;
                        self.early_statuses.clear();
                        self.finish_cycle(cycle);
                    }
                    Phase::QueryQueued { .. } => self.early_statuses.push(status),
                    Phase::WaitingReply {
                        sent_at_us,
                        until_us,
                        first,
                        ..
                    } => {
                        keep_first(first, status, *sent_at_us, *until_us);
                    }
                    _ => {}
                }
            }
            WakeInput::QuerySent {
                seq,
                sent_at_us,
                reply,
            } if matches!(self.phase, Phase::QueryQueued { seq: query, .. } if query == seq) => {
                let cycle = match self.phase {
                    Phase::QueryQueued { cycle, .. } => cycle,
                    _ => return output,
                };
                let until_us = sent_at_us.saturating_add(self.reply_ms.saturating_mul(1_000));
                let mut first = None;
                for status in std::mem::take(&mut self.early_statuses)
                    .into_iter()
                    .chain(reply)
                {
                    keep_first(&mut first, status, sent_at_us, until_us);
                }
                self.phase = Phase::WaitingReply {
                    cycle,
                    sent_at_us,
                    until_us,
                    first,
                };
            }
            WakeInput::Outcome { send, .. } if matches!(self.phase, Phase::QueryQueued { seq, .. } if seq == send.seq) =>
            {
                // An untimed/unsuccessful query cannot authorize any wake.
                self.early_statuses.clear();
                self.finish_cycle(send.cycle);
            }
            _ => {}
        }

        let Phase::WaitingReply {
            cycle,
            until_us,
            first,
            ..
        } = self.phase
        else {
            return output;
        };
        // Feature replies can arrive ahead of an older normal-reader report.
        let Some(reply) = first.filter(|reply| reply.received_at_us <= self.captured_through_us)
        else {
            if self.captured_through_us > until_us {
                self.finish_cycle(cycle);
                if matches!(cycle, WakeCycle::Refresh(_)) {
                    return output;
                }
                output.push(WakeOutput::Log(if cycle == WakeCycle::Rewake {
                    WakeLog::RewakeReplyTimedOut
                } else {
                    WakeLog::ReplyTimedOut
                }));
            }
            return output;
        };
        self.phase = Phase::Done;
        if let WakeCycle::Refresh(request) = cycle {
            self.refresh.finished(request, Some(reply), facts.current);
            return output;
        }
        // This status snapshot also covers cuts observed while its query was pending.
        for (pending, covered) in self
            .pending_disconnects
            .iter_mut()
            .zip(&mut self.cycle_disconnects)
        {
            if pending.is_some_and(|cut| cut.at_ms.saturating_mul(1_000) <= reply.received_at_us) {
                *covered = pending.take();
            }
        }
        let send = WakeSend {
            seq: self.allocate_seq(),
            at_ms: reply.received_at_us / 1_000,
            cycle,
            command: WakeCommand::Recorded {
                slots: reply.slots,
                excluded: std::array::from_fn(|index| {
                    facts.current.connections[index].is_some()
                        || facts.current.departing[index]
                        || facts.unpairing[index]
                }),
            },
        };
        if send.selected().contains(&true) {
            self.pending_wake = Some(send);
            self.unpair_pressed = [false; Slot::COUNT];
            output.push(WakeOutput::Send(send));
        } else {
            if cycle == WakeCycle::Startup {
                self.finish_startup(StartupWakeOutcome::NotNeeded);
            }
            self.finish_cycle(cycle);
            output.push(WakeOutput::Log(if cycle == WakeCycle::Rewake {
                WakeLog::RewakeNoTargets
            } else {
                WakeLog::NoTargets
            }));
        }
        output
    }

    fn departure_notice(
        &mut self,
        slot: Slot,
        conn: ConnId,
        facts: WakeFacts,
        output: &mut Vec<WakeOutput>,
    ) {
        let index = slot.index();
        if facts.current.connections[index] != Some(conn)
            || !facts.current.departing[index]
            || self.noticed_connections[index] == Some(conn)
        {
            return;
        }
        self.noticed_connections[index] = Some(conn);
        self.departure_outcomes[index] = None;
        let reason = if self.power_exiting {
            Some(DepartureSkip::PowerExit)
        } else if self.cancelled || !facts.permitted {
            Some(DepartureSkip::Stopped)
        } else if !self.rewake_enabled {
            Some(DepartureSkip::Disabled)
        } else if self.rewake_paused {
            Some(DepartureSkip::Paused)
        } else {
            None
        };
        if let Some(reason) = reason {
            output.push(WakeOutput::Log(WakeLog::DepartureSkipped { slot, reason }));
            return;
        }
        let send = WakeSend {
            seq: self.allocate_seq(),
            at_ms: self.now_ms,
            command: WakeCommand::Departing { slot, conn },
            cycle: WakeCycle::Startup,
        };
        self.pending_departures[index] = Some(send);
        output.push(WakeOutput::Send(send));
    }

    fn allocate_seq(&mut self) -> SendSeq {
        let seq = SendSeq(self.next_seq);
        self.next_seq = self.next_seq.saturating_add(1);
        seq
    }

    fn active_cycle(&self) -> Option<WakeCycle> {
        match self.phase {
            Phase::QueryQueued { cycle, .. } | Phase::WaitingReply { cycle, .. } => Some(cycle),
            _ => self.pending_wake.map(|send| send.cycle),
        }
    }

    fn can_begin_rewake(&self) -> bool {
        self.rewake_enabled
            && self.startup_done
            && !self.rewake_paused
            && !self.power_exiting
            && matches!(self.phase, Phase::Done)
            && self.pending_wake.is_none()
            && self.pending_disconnects.iter().any(Option::is_some)
    }

    fn can_begin_refresh(&self) -> bool {
        self.enabled
            && self.startup_done
            && !self.cancelled
            && !self.power_exiting
            && matches!(self.phase, Phase::Done)
            && self.pending_wake.is_none()
    }

    fn begin_query(&mut self, cycle: WakeCycle, at_ms: u64, output: &mut Vec<WakeOutput>) {
        let send = WakeSend {
            seq: self.allocate_seq(),
            at_ms,
            command: WakeCommand::Query,
            cycle,
        };
        if cycle == WakeCycle::Rewake {
            self.cycle_disconnects =
                std::mem::replace(&mut self.pending_disconnects, [None; Slot::COUNT]);
            self.rewake_ready_ms = None;
        } else if cycle == WakeCycle::Startup {
            self.cycle_disconnects = self.pending_disconnects;
        }
        self.early_statuses.clear();
        self.phase = Phase::QueryQueued {
            seq: send.seq,
            cycle,
        };
        output.push(WakeOutput::Send(send));
    }

    fn restore_cycle_disconnects(&mut self) {
        for (pending, covered) in self
            .pending_disconnects
            .iter_mut()
            .zip(self.cycle_disconnects)
        {
            if let Some(covered) = covered
                && pending.is_none_or(|current| current.serial < covered.serial)
            {
                *pending = Some(covered);
            }
        }
    }

    fn finish_cycle(&mut self, cycle: WakeCycle) {
        self.phase = Phase::Done;
        if let WakeCycle::Refresh(request) = cycle {
            self.refresh.finished(request, None, Current::default());
        }
        if cycle == WakeCycle::Startup {
            self.finish_startup(StartupWakeOutcome::Unavailable);
            self.startup_done = true;
            if self.pending_disconnects.iter().any(Option::is_some) {
                self.rewake_ready_ms = Some(self.now_ms.saturating_add(REWAKE_DELAY_MS));
            }
        }
        self.cycle_disconnects = [None; Slot::COUNT];
    }

    /// At (A), only remove original targets that have connected or been unpaired.
    /// The caller logs any removed mask, including the case where none remain.
    pub fn recheck(&mut self, mut send: WakeSend, facts: WakeFacts) -> Option<WakeSend> {
        if self.cancelled || self.power_exiting || !facts.permitted {
            return None;
        }
        if send.is_rewake() && self.rewake_paused {
            return None;
        }
        if let WakeCycle::Refresh(request) = send.cycle
            && !self.refresh.allowed(request)
        {
            return None;
        }
        match &mut send.command {
            WakeCommand::Departing { slot, conn } => {
                if self.pending_departures[slot.index()]
                    .is_some_and(|pending| pending.seq == send.seq)
                    && (Validity::DepartureSlot { conn: *conn })
                        .check_slot(*slot, &facts.current)
                        .is_ok()
                {
                    Some(send)
                } else {
                    None
                }
            }
            WakeCommand::Query => {
                matches!(self.phase, Phase::QueryQueued { seq, .. } if seq == send.seq)
                    .then_some(send)
            }
            WakeCommand::Recorded { excluded, .. } => {
                if !self
                    .pending_wake
                    .is_some_and(|pending| pending.seq == send.seq)
                {
                    return None;
                }
                for (index, excluded) in excluded.iter_mut().enumerate() {
                    *excluded |= facts.current.connections[index].is_some()
                        || facts.current.departing[index]
                        || facts.unpairing[index]
                        || self.unpair_pressed[index];
                }
                let selected = send.selected().contains(&true);
                if !selected && send.cycle == WakeCycle::Startup {
                    self.finish_startup(StartupWakeOutcome::NotNeeded);
                }
                selected.then_some(send)
            }
        }
    }
}

fn keep_first(
    first: &mut Option<ReceivedSlots>,
    status: ReceivedSlots,
    sent_at_us: u64,
    until_us: u64,
) {
    let at = status.received_at_us;
    if (sent_at_us..=until_us).contains(&at)
        && first.is_none_or(|previous| at < previous.received_at_us)
    {
        *first = Some(status);
    }
}
