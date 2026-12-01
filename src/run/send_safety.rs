//! Closes the send gate without depending on the main thread's output progress.

use std::sync::{Arc, Mutex, PoisonError};
#[cfg(any(feature = "unverified-commands", test))]
use std::time::Duration;

use crate::dongle_send::{SendGate, Started};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SafetyReason {
    HubAppeared,
    CaptureOverflow,
    #[cfg(all(windows, feature = "unverified-commands"))]
    DongleRemoved,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct StopNotice {
    pub at_ms: u64,
    pub reason: SafetyReason,
    pub started: Option<Started>,
}

pub(super) struct SendSafety {
    gate: Arc<SendGate>,
    notice: Mutex<Option<StopNotice>>,
}

impl SendSafety {
    pub(super) fn new(gate: Arc<SendGate>) -> Self {
        Self {
            gate,
            notice: Mutex::new(None),
        }
    }

    pub(super) fn trip(&self, at_ms: u64, reason: SafetyReason) {
        let mut notice = self.notice.lock().unwrap_or_else(PoisonError::into_inner);
        if notice.is_none() {
            let started = self
                .gate
                .latch_stop()
                .ok()
                .filter(|applied| !applied.was_stopped)
                .and_then(|applied| applied.started);
            *notice = Some(StopNotice {
                at_ms,
                reason,
                started,
            });
        }
    }

    pub(super) fn notice(&self) -> Option<StopNotice> {
        *self.notice.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Probe immediately, then begin each subsequent probe one interval from the last.
/// `wait` returns false when the caller requests termination.
#[cfg(any(feature = "unverified-commands", test))]
pub(super) fn monitor(
    safety: &SendSafety,
    interval_ms: u64,
    mut now_ms: impl FnMut() -> u64,
    mut server_running: impl FnMut() -> bool,
    mut wait: impl FnMut(Duration) -> bool,
) {
    while safety.notice().is_none() {
        let started = now_ms();
        if server_running() {
            safety.trip(now_ms(), SafetyReason::HubAppeared);
            return;
        }
        let remaining = interval_ms.saturating_sub(now_ms().saturating_sub(started));
        if !wait(Duration::from_millis(remaining)) {
            return;
        }
    }
}

#[cfg(test)]
mod tests;
