use std::{collections::VecDeque, fmt};

use openut_command::{AssemblyError, CommandId, FeatureSet, Report};
use openut_runtime::{Current, DropReason, Send, SendKind, SendOutcome, SendReason, Target};

use super::gate::{Applied, GateBroken, Handed, SendGate, SendSeq, Started, command_allowed};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Device,
    Shadow,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckSite {
    Queue,
    Worker,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LogAction {
    Sent,
    AssemblyFailed,
    AssemblyRejected(AssemblyError),
    WorkerFailed,
    Dropped { reason: DropReason, site: CheckSite },
    StartedBeforeChange(DropReason),
    HandoffWhileStarted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SendLog {
    pub at_ms: u64,
    pub id: CommandId,
    pub target: Target,
    pub reason: Option<SendReason>,
    pub mode: Mode,
    pub action: LogAction,
}

impl fmt::Display for SendLog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ms {}", self.at_ms, self.id.as_str())?;
        if !matches!(
            self.reason,
            Some(SendReason::StartupWake | SendReason::ReconnectWake)
        ) && (matches!(
            self.action,
            LogAction::Dropped {
                reason: DropReason::CommandNotAllowed,
                ..
            }
        ) || !matches!(
            self.reason,
            Some(
                SendReason::UserPairing
                    | SendReason::UserPower
                    | SendReason::StartupWake
                    | SendReason::ReconnectWake
            )
        )) {
            let label = self.target.label.0;
            let alias = if label.is_ascii_uppercase() {
                label
            } else {
                '?'
            };
            write!(f, " 枠 {} ({alias})", self.target.slot.number())?;
            if let Some(reason) = self.reason {
                write!(f, " {reason:?}")?;
            }
        }
        let mode = match self.mode {
            Mode::Device => "実送信",
            Mode::Shadow => "影運転",
        };
        write!(f, " [{mode}]")?;
        match self.action {
            LogAction::Sent if self.mode == Mode::Shadow => write!(f, " 送信候補"),
            LogAction::Sent => write!(f, " 送信"),
            LogAction::AssemblyFailed => write!(f, " 組み立て失敗"),
            LogAction::AssemblyRejected(reason) => write!(f, " 組み立て失敗: {reason}"),
            LogAction::WorkerFailed => write!(f, " 送信失敗"),
            LogAction::Dropped {
                reason: DropReason::CommandNotAllowed,
                ..
            } => write!(f, " 破棄 許していない命令"),
            LogAction::Dropped { reason, site } => write!(f, " 破棄 {site:?} {reason:?}"),
            LogAction::StartedBeforeChange(reason) => write!(f, " 変更前に開始 {reason:?}"),
            LogAction::HandoffWhileStarted => write!(f, " 前の送信が残っているため停止"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SendResult {
    pub send: Send,
    pub outcome: SendOutcome,
}

pub enum QueuePoll {
    Waiting,
    Handoff(Box<Handed>),
    Finished(Vec<SendResult>),
}

/// Distinguishes stale authorization from a static, data-free assembly reason.
pub(crate) enum PrepareError {
    Dropped(DropReason),
    Assembly(AssemblyError),
}

impl From<DropReason> for PrepareError {
    fn from(reason: DropReason) -> Self {
        Self::Dropped(reason)
    }
}

impl From<AssemblyError> for PrepareError {
    fn from(reason: AssemblyError) -> Self {
        Self::Assembly(reason)
    }
}

#[derive(Clone, Copy)]
struct Batch {
    send: Send,
    next_report: usize,
    cancelled_tail: Option<DropReason>,
}

impl Batch {
    fn report_count(&self) -> usize {
        if self.send.kind == SendKind::ShareWifi {
            4
        } else {
            1
        }
    }

    fn has_tail(&self) -> bool {
        self.next_report < self.report_count()
    }
}

/// Main-thread scheduler. Only one report can be outstanding, including within TC-12.
pub struct SendQueue {
    mode: Mode,
    features: FeatureSet,
    gap_ms: u64,
    next_at_ms: u64,
    next_seq: u64,
    stopped: Option<DropReason>,
    pending: VecDeque<Send>,
    active: Option<Batch>,
    in_flight: Option<SendSeq>,
    completed_wifi: Option<Send>,
    last_reported_start: Option<SendSeq>,
    logs: Vec<SendLog>,
}

impl SendQueue {
    pub fn new(gap_ms: u64, mode: Mode, features: FeatureSet) -> Self {
        Self {
            mode,
            features,
            gap_ms,
            next_at_ms: 0,
            next_seq: 0,
            stopped: None,
            pending: VecDeque::new(),
            active: None,
            in_flight: None,
            completed_wifi: None,
            last_reported_start: None,
            logs: Vec::new(),
        }
    }

    pub fn enqueue(&mut self, send: Send, now_ms: u64) -> Option<SendResult> {
        if let Some(reason) = self.stopped {
            Some(self.drop_queued(send, reason, now_ms))
        } else {
            self.pending.push_back(send);
            None
        }
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.is_some()
    }

    pub fn has_work(&self) -> bool {
        !self.is_stopped() && (self.active.is_some() || !self.pending.is_empty())
    }

    /// Apply a runtime change, or stop and discard queued commands. An outstanding report
    /// still gets its worker result. Once stopped, this queue cannot start again.
    pub fn publish(
        &mut self,
        gate: &SendGate,
        current: Current,
        stopped: bool,
        now_ms: u64,
    ) -> Vec<SendResult> {
        let stopped = stopped || self.stopped.is_some();
        match self.publish_to_gate(gate, &current, stopped, now_ms) {
            Err(_) => self.stop(DropReason::GateBroken, now_ms),
            Ok(applied) if stopped || applied.is_some_and(|applied| applied.was_stopped) => {
                self.stop(DropReason::Stopped, now_ms)
            }
            Ok(_) => Vec::new(),
        }
    }

    /// Try one step using the caller's clock and current runtime state. Each device report is
    /// assembled after verifying and publishing the current facts. No encoded payload is queued.
    /// Keep the handoff's sequence to complete it with `finish` if the worker rejects it or
    /// returns a result. Publish a stop before dropping the queue and worker so a buffered
    /// handoff cannot be accepted during shutdown.
    pub fn poll(
        &mut self,
        gate: &SendGate,
        current: Current,
        now_ms: u64,
        assemble: impl FnOnce(Send) -> Option<Vec<Report>>,
    ) -> QueuePoll {
        self.poll_prechecked(gate, current, now_ms, |send| {
            assemble(send).ok_or_else(|| AssemblyError::Unavailable.into())
        })
    }

    /// Distinguishes a rejection before the worker gate from an assembly failure.
    pub(crate) fn poll_prechecked(
        &mut self,
        gate: &SendGate,
        current: Current,
        now_ms: u64,
        assemble: impl FnOnce(Send) -> Result<Vec<Report>, PrepareError>,
    ) -> QueuePoll {
        self.poll_rechecked(gate, current, now_ms, Ok, assemble)
    }

    /// Refresh an intent at boundary A before checking its exact handoff validity.
    pub(crate) fn poll_rechecked(
        &mut self,
        gate: &SendGate,
        current: Current,
        now_ms: u64,
        recheck: impl FnOnce(Send) -> Result<Send, DropReason>,
        assemble: impl FnOnce(Send) -> Result<Vec<Report>, PrepareError>,
    ) -> QueuePoll {
        self.poll_rechecked_selecting(gate, current, now_ms, |_| true, recheck, assemble)
    }

    /// Leave temporarily deferred intents queued without manufacturing a result for them.
    /// An active batch still owns the sender until its outstanding report is completed.
    pub(crate) fn poll_rechecked_selecting(
        &mut self,
        gate: &SendGate,
        current: Current,
        now_ms: u64,
        selectable: impl Fn(Send) -> bool,
        recheck: impl FnOnce(Send) -> Result<Send, DropReason>,
        assemble: impl FnOnce(Send) -> Result<Vec<Report>, PrepareError>,
    ) -> QueuePoll {
        if self.stopped.is_some() || self.in_flight.is_some() || now_ms < self.next_at_ms {
            return QueuePoll::Waiting;
        }

        let (mut batch, completed_wifi) = match self.active {
            Some(batch) => (batch, None),
            None => {
                let Some(index) = self.pending.iter().position(|send| selectable(*send)) else {
                    return QueuePoll::Waiting;
                };
                let send = self.pending.remove(index).expect("selected pending intent");
                (
                    Batch {
                        send,
                        next_report: 0,
                        cancelled_tail: None,
                    },
                    self.completed_wifi.take(),
                )
            }
        };
        let send = batch.send;

        if !command_allowed(self.features, send) {
            self.active = None;
            return QueuePoll::Finished(vec![self.drop_queued(
                send,
                DropReason::CommandNotAllowed,
                now_ms,
            )]);
        }

        let send = match recheck(send) {
            Ok(send) => send,
            Err(reason) => {
                self.active = None;
                return QueuePoll::Finished(vec![self.drop_queued(send, reason, now_ms)]);
            }
        };
        batch.send = send;

        if let Err(reason) = send.valid.check(send.target, &current) {
            self.active = None;
            return QueuePoll::Finished(vec![self.drop_queued(send, reason, now_ms)]);
        }
        if send.kind == SendKind::Fw1
            && !completed_wifi.is_some_and(|wifi| Self::is_wifi_pair(wifi, send))
        {
            return QueuePoll::Finished(vec![self.drop_queued(
                send,
                DropReason::WifiNotSent,
                now_ms,
            )]);
        }

        if self.mode == Mode::Shadow {
            return self.advance_shadow(batch, now_ms);
        }

        self.active = Some(batch);
        match self.publish_to_gate(gate, &current, false, now_ms) {
            Ok(Some(applied)) if applied.was_stopped => {
                return QueuePoll::Finished(self.stop(DropReason::Stopped, now_ms));
            }
            Ok(Some(applied)) if applied.started.is_some() => {
                self.log(send, now_ms, LogAction::HandoffWhileStarted);
                return QueuePoll::Finished(self.publish(gate, current, true, now_ms));
            }
            Ok(_) => {}
            Err(_) => return QueuePoll::Finished(self.stop(DropReason::GateBroken, now_ms)),
        }
        let Some(next_seq) = self.next_seq.checked_add(1) else {
            return QueuePoll::Finished(self.publish(gate, current, true, now_ms));
        };
        let reports = match assemble(send) {
            Ok(reports) => reports,
            Err(PrepareError::Dropped(reason)) => {
                self.active = None;
                return QueuePoll::Finished(vec![self.drop_queued(send, reason, now_ms)]);
            }
            Err(PrepareError::Assembly(reason)) => {
                self.active = None;
                self.log(
                    send,
                    now_ms,
                    if reason == AssemblyError::Unavailable {
                        LogAction::AssemblyFailed
                    } else {
                        LogAction::AssemblyRejected(reason)
                    },
                );
                return QueuePoll::Finished(vec![SendResult {
                    send,
                    outcome: SendOutcome::Failed,
                }]);
            }
        };
        let Some(report) = (reports.len() == batch.report_count())
            .then_some(reports)
            .and_then(|reports| reports.into_iter().nth(batch.next_report))
        else {
            self.active = None;
            self.log(send, now_ms, LogAction::AssemblyFailed);
            return QueuePoll::Finished(vec![SendResult {
                send,
                outcome: SendOutcome::Failed,
            }]);
        };
        let seq = SendSeq(self.next_seq);
        self.next_seq = next_seq;
        self.in_flight = Some(seq);
        self.active = Some(Batch {
            next_report: batch.next_report + 1,
            ..batch
        });
        QueuePoll::Handoff(Box::new(Handed { seq, send, report }))
    }

    /// Complete a handed report. A stale or duplicate worker receipt has no effect.
    /// TC-12 returns a successful logical result and permits its paired FW1 only after all four
    /// reports succeed.
    pub fn finish(
        &mut self,
        seq: SendSeq,
        outcome: SendOutcome,
        now_ms: u64,
    ) -> Option<SendResult> {
        if self.in_flight != Some(seq) {
            return None;
        }
        self.in_flight = None;
        self.next_at_ms = now_ms.saturating_add(self.gap_ms);
        let batch = self.active.as_ref()?;
        if outcome == SendOutcome::Sent && batch.has_tail() && batch.cancelled_tail.is_none() {
            return None;
        }

        let batch = self.active.take()?;
        if let (SendOutcome::Sent, Some(reason)) = (outcome, batch.cancelled_tail) {
            return Some(self.drop_queued(batch.send, reason, now_ms));
        }

        let action = match outcome {
            SendOutcome::Sent => return Some(self.complete_sent(batch.send, now_ms)),
            SendOutcome::Failed => LogAction::WorkerFailed,
            SendOutcome::Dropped(reason) => LogAction::Dropped {
                reason,
                site: CheckSite::Worker,
            },
        };
        self.log(batch.send, now_ms, action);
        Some(SendResult {
            send: batch.send,
            outcome,
        })
    }

    pub fn take_logs(&mut self) -> Vec<SendLog> {
        std::mem::take(&mut self.logs)
    }

    /// Log the accepted report observed at a gate update, even after the worker clears it.
    pub(crate) fn record_started_before_change(
        &mut self,
        started: Started,
        reason: DropReason,
        at_ms: u64,
    ) {
        if self.mode == Mode::Shadow || self.last_reported_start == Some(started.seq) {
            return;
        }
        self.last_reported_start = Some(started.seq);
        self.logs.push(SendLog {
            at_ms,
            id: started.id,
            target: started.target,
            reason: Some(started.reason),
            mode: self.mode,
            action: LogAction::StartedBeforeChange(reason),
        });
    }

    fn advance_shadow(&mut self, mut batch: Batch, now_ms: u64) -> QueuePoll {
        batch.next_report += 1;
        self.next_at_ms = now_ms.saturating_add(self.gap_ms);
        if batch.has_tail() {
            self.active = Some(batch);
            QueuePoll::Waiting
        } else {
            self.active = None;
            QueuePoll::Finished(vec![self.complete_sent(batch.send, now_ms)])
        }
    }

    fn complete_sent(&mut self, send: Send, now_ms: u64) -> SendResult {
        if send.kind == SendKind::ShareWifi && self.stopped.is_none() {
            self.completed_wifi = Some(send);
        }
        self.log(send, now_ms, LogAction::Sent);
        SendResult {
            send,
            outcome: SendOutcome::Sent,
        }
    }

    fn is_wifi_pair(wifi: Send, fw1: Send) -> bool {
        // The runtime emits TC-12 and FW1 consecutively for each WS (or a deferred WH).
        // A success belongs to that request only, even when a later WS uses the same generations.
        wifi.seq.0.checked_add(1) == Some(fw1.seq.0)
            && wifi.target == fw1.target
            && wifi.valid == fw1.valid
            && wifi.reason == fw1.reason
            && wifi.at_ms == fw1.at_ms
    }

    fn publish_to_gate(
        &mut self,
        gate: &SendGate,
        current: &Current,
        stopped: bool,
        now_ms: u64,
    ) -> Result<Option<Applied>, GateBroken> {
        if self.mode == Mode::Shadow {
            return Ok(None);
        }
        let applied = gate.publish(*current, stopped)?;
        // A latched stop owns the boundary. A later publication must leave its saved
        // start to the stop notice, even if the new validity facts also invalidate it.
        if !applied.was_stopped
            && let Some(started) = applied.started
        {
            let reason = if stopped {
                Some(DropReason::Stopped)
            } else {
                started.valid.check(started.target, current).err()
            };
            if let Some(reason) = reason {
                self.record_started_before_change(started, reason, now_ms);
            }
        }
        Ok(Some(applied))
    }

    fn stop(&mut self, reason: DropReason, now_ms: u64) -> Vec<SendResult> {
        let reason = *self.stopped.get_or_insert(reason);
        self.completed_wifi = None;
        let mut results = Vec::new();
        if self.in_flight.is_some() {
            if let Some(batch) = self.active.as_mut()
                && batch.has_tail()
            {
                batch.cancelled_tail = Some(reason);
            }
        } else if let Some(batch) = self.active.take() {
            results.push(self.drop_queued(batch.send, reason, now_ms));
        }
        while let Some(send) = self.pending.pop_front() {
            results.push(self.drop_queued(send, reason, now_ms));
        }
        results
    }

    fn log(&mut self, send: Send, now_ms: u64, action: LogAction) {
        self.logs.push(SendLog {
            at_ms: now_ms,
            id: send.id(),
            target: send.target,
            reason: Some(send.reason),
            mode: self.mode,
            action,
        });
    }

    fn drop_queued(&mut self, send: Send, reason: DropReason, now_ms: u64) -> SendResult {
        self.log(
            send,
            now_ms,
            LogAction::Dropped {
                reason,
                site: CheckSite::Queue,
            },
        );
        SendResult {
            send,
            outcome: SendOutcome::Dropped(reason),
        }
    }
}

#[cfg(test)]
mod tests;
