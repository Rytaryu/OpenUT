//! Repeats the start commands shortly before a long loss ends in standby.
//!
//! A tracker which reports states 3 and 4 for 900 seconds enters standby by
//! itself, and only its power button brings it back. Whether repeating the
//! commands of its current role restarts that count is unknown, so this is off
//! unless the user configures it.

use openut_core::event::PoseStatus;

use crate::host::HostWifi;
use crate::slot::SlotState;
use crate::{
    LogKind, Output, Runtime, Send, SendKind, SendReason, Slot, SlotPhase, StandbyRestartEnd,
};

/// A repeat which had no effect is followed by standby 900 seconds into the
/// loss. The result is written one minute after that at the latest.
const RESULT_LOSS_MS: u64 = 960_000;
/// Bounds how long a tracker which was put away is kept awake.
const MAX_RESTARTS: u8 = 3;

/// The loss count of one connection.
#[derive(Default)]
pub(crate) struct LossCount {
    /// State 2 has been received on this connection.
    tracked: bool,
    /// The first state 3 or 4, or the last start command since then.
    since_ms: Option<u64>,
    /// Repeats since the tracker was last tracked.
    restarts: u8,
    /// The repeat whose role command has reached the tracker.
    sent_ms: Option<u64>,
    last_pose_ms: Option<u64>,
    watch: Option<RestartWatch>,
}

/// What a tracker does after its start commands were repeated.
struct RestartWatch {
    sent_ms: u64,
    until_ms: u64,
    longest_pause_ms: u64,
    status_after_pause: Option<PoseStatus>,
    lost_notice: bool,
}

impl LossCount {
    /// A start command restarts tracking, so the count begins again with it.
    pub(crate) fn role_started(&mut self, at_ms: u64) {
        if self.since_ms.is_some() {
            self.since_ms = Some(at_ms);
        }
    }

    /// The start commands were repeated, and tracking has not recovered since.
    pub(crate) fn restarted(&self) -> bool {
        self.restarts > 0
    }

    pub(crate) fn result_deadline(&self) -> Option<u64> {
        self.watch.as_ref().map(|watch| watch.until_ms)
    }

    fn observe_pose(&mut self, at_ms: u64, status: PoseStatus, excluded: bool) {
        let last = self.last_pose_ms.replace(at_ms).unwrap_or(at_ms);
        if let Some(watch) = &mut self.watch {
            watch.observe_pause(at_ms.saturating_sub(last), Some(status));
        }
        match status {
            PoseStatus::Lost | PoseStatus::RecentlyLost => {
                if self.tracked && !excluded {
                    self.since_ms.get_or_insert(at_ms);
                }
            }
            PoseStatus::Ok => {
                self.tracked = true;
                self.since_ms = None;
                self.restarts = 0;
            }
            // Tracking has not recovered, so the number of repeats still counts.
            PoseStatus::Other(_) => self.since_ms = None,
        }
    }
}

impl RestartWatch {
    fn observe_pause(&mut self, pause_ms: u64, status: Option<PoseStatus>) {
        if pause_ms > self.longest_pause_ms {
            self.longest_pause_ms = pause_ms;
            self.status_after_pause = status;
        }
    }
}

impl<W> Runtime<W> {
    /// Setup replaces the map, so the losses it causes are not counted.
    pub fn set_losses_excluded(&mut self, excluded: bool) {
        self.losses_excluded = excluded;
        if excluded {
            for state in self.slots.iter_mut().flatten() {
                state.loss.since_ms = None;
            }
        }
    }

    /// The adapter has stopped sending commands to trackers.
    pub fn disable_standby_restart(&mut self) {
        self.config.standby_restart_ms = 0;
    }

    fn standby_restart_allowed(&self, state: &SlotState) -> bool {
        self.config.standby_restart_ms > 0
            && !self.losses_excluded
            && !state.standby
            && (state.phase.is_client()
                || matches!(state.phase, SlotPhase::StartingHost | SlotPhase::Host))
            && self.pending_setup_host.is_none()
            && self.active_setup_host.is_none()
            && !self.pairing.admission_active()
    }

    /// A count which ran out while commands were held is due immediately.
    pub(crate) fn standby_restart_deadline(&self, state: &SlotState) -> Option<u64> {
        let since_ms = state.loss.since_ms?;
        (state.loss.restarts < MAX_RESTARTS && self.standby_restart_allowed(state)).then(|| {
            since_ms
                .saturating_add(self.config.standby_restart_ms)
                .max(self.now_ms)
        })
    }

    /// Keeps the role, the host's Wi-Fi information and every wait as they are.
    pub(crate) fn restart_before_standby(
        &mut self,
        slot: Slot,
        at_ms: u64,
        output: &mut Vec<Output>,
    ) {
        let host = self.host.is_some_and(|host| host.slot == slot);
        let Some(state) = &mut self.slots[slot.index()] else {
            return;
        };
        state.loss.restarts = state.loss.restarts.saturating_add(1);
        state.loss.sent_ms = None;
        Self::log(
            output,
            at_ms,
            Some(state.target),
            LogKind::StandbyRestarted {
                host,
                attempt: state.loss.restarts,
            },
        );
        self.emit_role(slot, at_ms, SendReason::StandbyRestart, output);
    }

    /// The loss which caused a queued repeat must still be going on. After the
    /// role command, the last command follows in any case to complete the start.
    pub(crate) fn standby_restart_is_current(&self, send: &Send) -> bool {
        self.slots[send.target.slot.index()]
            .as_ref()
            .is_some_and(|state| {
                (state.loss.since_ms == Some(send.at_ms) && self.standby_restart_allowed(state))
                    || (send.kind == SendKind::DisableAutoSleep
                        && state.loss.sent_ms == Some(send.at_ms))
            })
    }

    pub(crate) fn standby_restart_sent(&mut self, send: &Send, at_ms: u64) {
        let slot = send.target.slot;
        if send.kind == SendKind::StartHost {
            // The host may set up its Wi-Fi again. Its next WH reaches the joined
            // clients once, as after a change of host. No wait depends on it.
            let clients = self.joined_clients(Some(slot));
            if let Some(host) = self
                .host
                .as_mut()
                .filter(|host| host.slot == slot && host.wifi != HostWifi::Failed)
            {
                host.handover_clients = Some(clients);
            }
        }
        let until_ms =
            at_ms.saturating_add(RESULT_LOSS_MS.saturating_sub(self.config.standby_restart_ms));
        if let Some(state) = &mut self.slots[slot.index()] {
            state.loss.sent_ms = Some(send.at_ms);
            state.loss.watch = Some(RestartWatch {
                sent_ms: at_ms,
                until_ms,
                longest_pause_ms: 0,
                status_after_pause: None,
                lost_notice: false,
            });
        }
    }

    pub(crate) fn observe_loss(
        &mut self,
        slot: Slot,
        at_ms: u64,
        status: PoseStatus,
        output: &mut Vec<Output>,
    ) {
        let excluded = self.losses_excluded;
        let Some(state) = &mut self.slots[slot.index()] else {
            return;
        };
        state.loss.observe_pose(at_ms, status, excluded);
        if status == PoseStatus::Ok {
            Self::finish_restart_watch(state, at_ms, StandbyRestartEnd::Recovered, output);
        }
    }

    pub(crate) fn observe_lost_notice(state: &mut SlotState) {
        if let Some(watch) = &mut state.loss.watch {
            watch.lost_notice = true;
        }
    }

    pub(crate) fn finish_restart_watch(
        state: &mut SlotState,
        at_ms: u64,
        end: StandbyRestartEnd,
        output: &mut Vec<Output>,
    ) {
        let Some(mut watch) = state.loss.watch.take() else {
            return;
        };
        let last = state.loss.last_pose_ms.unwrap_or(at_ms);
        watch.observe_pause(at_ms.saturating_sub(last), None);
        Self::log(
            output,
            at_ms,
            Some(state.target),
            LogKind::StandbyRestartResult {
                end,
                elapsed_ms: at_ms.saturating_sub(watch.sent_ms),
                longest_pause_ms: watch.longest_pause_ms,
                status_after_pause: watch.status_after_pause,
                lost_notice: watch.lost_notice,
            },
        );
    }

    /// Writes the results which are still open when the session ends.
    pub fn finish_standby_restarts(&mut self, at_ms: u64, end: StandbyRestartEnd) -> Vec<Output> {
        let at_ms = at_ms.max(self.now_ms);
        let mut output = Vec::new();
        for state in self.slots.iter_mut().flatten() {
            Self::finish_restart_watch(state, at_ms, end, &mut output);
        }
        output
    }
}
