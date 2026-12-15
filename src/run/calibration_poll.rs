//! The calibration poll's existing cadence, with display inputs evaluated lazily.

use std::time::Duration;

const POLL_INTERVAL: Duration = Duration::from_millis(33);

pub(crate) fn due(next_poll: &mut Duration, now: Duration) -> bool {
    if now < *next_poll {
        return false;
    }
    *next_poll = now.saturating_add(POLL_INTERVAL);
    true
}

pub(crate) fn devices<R>(connected: bool, board: bool, build: impl FnOnce() -> R) -> Option<R> {
    (connected && board).then(build)
}

#[cfg(test)]
mod tests;
