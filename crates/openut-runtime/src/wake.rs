//! One-shot startup wake coordination. The caller supplies time and transport outcomes.

use std::fmt;

use openut_command::{CommandId, Report};
use openut_dongle::decode::SlotStatus;

use crate::{Current, DropReason, SendOutcome, SendSeq, Slot};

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
enum WakeCommand {
    Query,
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
}

impl WakeSend {
    pub const fn seq(self) -> SendSeq {
        self.seq
    }

    pub const fn id(self) -> CommandId {
        match self.command {
            WakeCommand::Query => CommandId::Dc04w,
            WakeCommand::Recorded { .. } => CommandId::Dc03w,
        }
    }

    pub const fn at_ms(self) -> u64 {
        self.at_ms
    }

    pub fn selected(self) -> [bool; Slot::COUNT] {
        match self.command {
            WakeCommand::Query => [false; Slot::COUNT],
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
pub enum WakeLog {
    Woke([bool; Slot::COUNT]),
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
    },
    WaitingReply {
        sent_at_us: u64,
        until_us: u64,
        first: Option<ReceivedSlots>,
    },
    Done,
}

pub struct Wake {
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

    /// A reply at the deadline is accepted. Only an actual query send starts it.
    pub fn apply(&mut self, at_ms: u64, input: WakeInput, facts: WakeFacts) -> Vec<WakeOutput> {
        self.now_ms = self.now_ms.max(at_ms);
        let mut output = Vec::new();
        if std::mem::take(&mut self.disabled_log_pending) {
            output.push(WakeOutput::Log(WakeLog::Disabled));
        }

        if let WakeInput::UnpairPressed(slot) = input
            && self.pending_wake.is_some()
        {
            // A completed unpair operation must still exclude this original reply.
            self.unpair_pressed[slot.index()] = true;
        }

        if let WakeInput::Outcome { send, outcome } = input
            && self
                .pending_wake
                .is_some_and(|pending| pending.seq == send.seq)
        {
            // Rechecking at (A) changes the mask, but not the logical send's identity.
            // Preserve this receipt path even after a global stop.
            self.pending_wake = None;
            match outcome {
                SendOutcome::Sent => output.push(WakeOutput::Log(WakeLog::Woke(send.selected()))),
                SendOutcome::Dropped(DropReason::SlotConnected) => {
                    output.push(WakeOutput::Log(WakeLog::Changed(send.selected())));
                }
                _ => {}
            }
        }

        if matches!(input, WakeInput::Stop) || !facts.permitted {
            self.cancelled = true;
            self.phase = Phase::Done;
            self.early_statuses.clear();
        }
        if self.cancelled {
            return output;
        }

        if let Phase::Watching { until_ms } = self.phase
            && self.now_ms >= until_ms
        {
            let send = WakeSend {
                seq: SendSeq(0),
                at_ms: until_ms,
                command: WakeCommand::Query,
            };
            self.phase = Phase::QueryQueued { seq: send.seq };
            output.push(WakeOutput::Send(send));
        }

        match input {
            WakeInput::CapturedThrough(us) => {
                self.captured_through_us = self.captured_through_us.max(us);
            }
            WakeInput::Statuses(status) => {
                self.captured_through_us = self.captured_through_us.max(status.received_at_us);
                match &mut self.phase {
                    Phase::QueryQueued { .. }
                        if self.early_statuses.len() == MAX_EARLY_STATUSES =>
                    {
                        // Losing any of these could hide the first valid reply. Abandon this
                        // one-shot wake rather than using a later status on a stalled receipt.
                        self.early_statuses.clear();
                        self.phase = Phase::Done;
                    }
                    Phase::QueryQueued { .. } => self.early_statuses.push(status),
                    Phase::WaitingReply {
                        sent_at_us,
                        until_us,
                        first,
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
            } if matches!(self.phase, Phase::QueryQueued { seq: query } if query == seq) => {
                let until_us = sent_at_us.saturating_add(self.reply_ms.saturating_mul(1_000));
                let mut first = None;
                for status in std::mem::take(&mut self.early_statuses)
                    .into_iter()
                    .chain(reply)
                {
                    keep_first(&mut first, status, sent_at_us, until_us);
                }
                self.phase = Phase::WaitingReply {
                    sent_at_us,
                    until_us,
                    first,
                };
            }
            WakeInput::Outcome { send, .. } if matches!(self.phase, Phase::QueryQueued { seq } if seq == send.seq) =>
            {
                // A generic outcome without a successful, timed query cannot authorize wake.
                self.early_statuses.clear();
                self.phase = Phase::Done;
            }
            _ => {}
        }

        let Phase::WaitingReply {
            until_us, first, ..
        } = self.phase
        else {
            return output;
        };

        // A feature reply may be handled ahead of an earlier report already in the reader queue.
        let Some(reply) = first.filter(|reply| reply.received_at_us <= self.captured_through_us)
        else {
            if self.captured_through_us > until_us {
                self.phase = Phase::Done;
                output.push(WakeOutput::Log(WakeLog::ReplyTimedOut));
            }
            return output;
        };
        self.phase = Phase::Done;
        let send = WakeSend {
            seq: SendSeq(1),
            at_ms: reply.received_at_us / 1_000,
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
            output.push(WakeOutput::Send(send));
        } else {
            output.push(WakeOutput::Log(WakeLog::NoTargets));
        }
        output
    }

    /// At (A), only remove original targets that have connected or been unpaired.
    /// The caller logs any removed mask, including the case where none remain.
    pub fn recheck(&self, mut send: WakeSend, facts: WakeFacts) -> Option<WakeSend> {
        if self.cancelled || !facts.permitted {
            return None;
        }
        match &mut send.command {
            WakeCommand::Query => {
                matches!(self.phase, Phase::QueryQueued { seq } if seq == send.seq).then_some(send)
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
                send.selected().contains(&true).then_some(send)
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
