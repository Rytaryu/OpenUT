//! Read-only connection guidance; it never emits runtime inputs or commands.

use openut_core::display::ConnectionAdvice;

#[derive(Clone, Copy)]
pub(super) struct ConnectionFacts {
    pub dongle_present: bool,
    pub hub_running: bool,
    pub connected: bool,
    pub unknown_host_wifi: bool,
}

pub(super) struct ConnectionGuidance {
    delay_ms: u64,
    pairing: bool,
    now_ms: u64,
    zero_since_ms: Option<u64>,
    pub advice: Option<ConnectionAdvice>,
}

impl ConnectionGuidance {
    pub fn new(delay_ms: u64, pairing: bool) -> Self {
        Self {
            delay_ms,
            pairing,
            now_ms: 0,
            zero_since_ms: None,
            advice: None,
        }
    }

    pub fn update(&mut self, at_ms: u64, facts: ConnectionFacts) {
        self.now_ms = self.now_ms.max(at_ms);
        if !facts.dongle_present || facts.hub_running {
            self.zero_since_ms = None;
            self.advice = None;
        } else if facts.connected {
            self.zero_since_ms = None;
            self.advice = facts
                .unknown_host_wifi
                .then_some(ConnectionAdvice::UnknownHost);
        } else {
            let since = *self.zero_since_ms.get_or_insert(self.now_ms);
            self.advice =
                (self.now_ms.saturating_sub(since) >= self.delay_ms).then_some(if self.pairing {
                    ConnectionAdvice::Pair
                } else {
                    ConnectionAdvice::Reconnect
                });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_zero_connection_clock_is_monotonic_and_uses_saturating_elapsed_time() {
        let mut guidance = ConnectionGuidance::new(1_000, true);
        let empty = ConnectionFacts {
            dongle_present: true,
            hub_running: false,
            connected: false,
            unknown_host_wifi: false,
        };
        guidance.update(2_000, empty);
        guidance.update(1_000, empty);
        assert_eq!(guidance.advice, None);
        guidance.update(2_999, empty);
        assert_eq!(guidance.advice, None);
        guidance.update(3_000, empty);
        assert_eq!(guidance.advice, Some(ConnectionAdvice::Pair));

        let mut near_limit = ConnectionGuidance::new(1_000, false);
        near_limit.update(u64::MAX - 500, empty);
        near_limit.update(u64::MAX, empty);
        assert_eq!(near_limit.advice, None);
    }
}
