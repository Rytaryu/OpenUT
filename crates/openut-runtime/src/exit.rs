//! Pure decisions for user-requested shutdown and application restart.

use std::fmt;

use crate::power::PowerBlock;
use crate::{ConnId, DropReason, Slot, Target};

pub const EXIT_MARGIN_MS: u64 = 2_000;
pub const RESTART_CLOSE_MS: u64 = 10_000;
pub const RESTART_EXIT: i32 = 75;
pub const RESTART_FAILURE_EXIT: i32 = 1;

/// Only dongle connections count; callers include adopted, still-unnamed trackers.
pub const fn should_confirm_exit(
    tc41_allowed: bool,
    blocked: Option<PowerBlock>,
    stopped: bool,
    dongle_trackers: usize,
) -> bool {
    tc41_allowed && blocked.is_none() && !stopped && dongle_trackers > 0
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExitNotSentReason {
    Identifying,
    Unpairing,
    Blocked(PowerBlock),
    Disconnected,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExitFailureReason {
    Failed,
    Dropped(DropReason),
    Deadline,
    NotSent(ExitNotSentReason),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExitFailure {
    pub target: Target,
    pub conn: ConnId,
    pub reason: ExitFailureReason,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExitSuccess {
    Disconnected,
    Notice,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExitResult {
    pub successes: [Option<ExitSuccess>; Slot::COUNT],
    pub failures: [Option<ExitFailure>; Slot::COUNT],
}

impl ExitResult {
    pub fn failed_count(&self) -> usize {
        self.failures.iter().flatten().count()
    }

    pub fn all_off(&self) -> bool {
        self.failed_count() == 0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExitProgress {
    pub t0_ms: u64,
    pub deadline_ms: Option<u64>,
    pub send_count: usize,
    pub wait_count: usize,
    pub skipped_count: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExitLogKind {
    Started(ExitProgress),
    Finished(ExitResult),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExitLog {
    pub at_ms: u64,
    pub kind: ExitLogKind,
}

impl fmt::Display for ExitLog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ms 終了の電源操作 ", self.at_ms)?;
        match self.kind {
            ExitLogKind::Started(progress) => write!(
                f,
                "T0 送る={} 待つ={} 送らなかった={} 上限まで={} ms",
                progress.send_count,
                progress.wait_count,
                progress.skipped_count,
                progress
                    .deadline_ms
                    .map_or(0, |deadline| deadline.saturating_sub(progress.t0_ms))
            ),
            ExitLogKind::Finished(result) => {
                write!(f, "切れなかった={}", result.failed_count())?;
                for failure in result.failures.into_iter().flatten() {
                    if failure.reason == ExitFailureReason::NotSent(ExitNotSentReason::Identifying)
                    {
                        write!(f, " 枠{}:名乗り待ち", failure.target.slot.number())?;
                        continue;
                    }
                    write!(
                        f,
                        " 枠{}:{:?}",
                        failure.target.slot.number(),
                        failure.reason
                    )?;
                }
                Ok(())
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestartInput {
    /// All runtime, sender and SteamVR handles have been closed.
    Closed,
    Tick,
    SpawnResult(bool),
    ChildExited(i32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestartFailure {
    CloseTimedOut,
    SpawnFailed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestartOutput {
    Spawn,
    Exit(i32),
    Failure(RestartFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RestartPhase {
    Closing,
    Launching,
    Waiting,
    Finished,
}

pub struct Restart {
    deadline_ms: u64,
    now_ms: u64,
    restarted: bool,
    phase: RestartPhase,
}

impl Restart {
    pub fn new(selected_at_ms: u64, restarted: bool) -> Self {
        Self {
            deadline_ms: selected_at_ms.saturating_add(RESTART_CLOSE_MS),
            now_ms: selected_at_ms,
            restarted,
            phase: RestartPhase::Closing,
        }
    }

    pub fn apply(&mut self, at_ms: u64, input: RestartInput) -> Vec<RestartOutput> {
        let at_ms = self.now_ms.max(at_ms);
        self.now_ms = at_ms;
        if self.phase == RestartPhase::Closing && at_ms > self.deadline_ms {
            return self.fail(RestartFailure::CloseTimedOut);
        }
        match (self.phase, input) {
            (RestartPhase::Closing, RestartInput::Closed) if self.restarted => {
                self.phase = RestartPhase::Finished;
                vec![RestartOutput::Exit(RESTART_EXIT)]
            }
            (RestartPhase::Closing, RestartInput::Closed)
            | (RestartPhase::Waiting, RestartInput::ChildExited(RESTART_EXIT)) => {
                self.phase = RestartPhase::Launching;
                vec![RestartOutput::Spawn]
            }
            (RestartPhase::Launching, RestartInput::SpawnResult(true)) => {
                self.phase = RestartPhase::Waiting;
                Vec::new()
            }
            (RestartPhase::Launching, RestartInput::SpawnResult(false)) => {
                self.fail(RestartFailure::SpawnFailed)
            }
            (RestartPhase::Waiting, RestartInput::ChildExited(code)) => {
                self.phase = RestartPhase::Finished;
                vec![RestartOutput::Exit(code)]
            }
            _ => Vec::new(),
        }
    }

    fn fail(&mut self, reason: RestartFailure) -> Vec<RestartOutput> {
        self.phase = RestartPhase::Finished;
        vec![
            RestartOutput::Failure(reason),
            RestartOutput::Exit(RESTART_FAILURE_EXIT),
        ]
    }
}
