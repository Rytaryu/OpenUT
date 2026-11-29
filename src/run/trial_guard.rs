//! Periodic permission check for trial hardware sending.

pub(super) struct TrialGuard {
    interval_ms: u64,
    checked_at_ms: u64,
    revoked: bool,
}

impl TrialGuard {
    pub(super) fn start(
        at_ms: u64,
        interval_ms: u64,
        server_running: impl FnOnce() -> bool,
    ) -> Option<Self> {
        if server_running() {
            return None;
        }
        Some(Self {
            interval_ms,
            checked_at_ms: at_ms,
            revoked: false,
        })
    }

    /// Returns true once, when the caller must stop the send transport.
    pub(super) fn poll(&mut self, at_ms: u64, server_running: impl FnOnce() -> bool) -> bool {
        if self.revoked || self.ms_until_check(at_ms) > 0 {
            return false;
        }
        self.checked_at_ms = at_ms;
        self.revoked = server_running();
        self.revoked
    }

    pub(super) fn ms_until_check(&self, at_ms: u64) -> u64 {
        self.interval_ms
            .saturating_sub(at_ms.saturating_sub(self.checked_at_ms))
    }
}

#[cfg(test)]
mod tests;
