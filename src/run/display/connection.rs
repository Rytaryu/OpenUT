//! Read-only connection guidance; it never emits runtime inputs or commands.

use openut_core::display::ConnectionAdvice;
use openut_runtime::wake::StartupWakeOutcome;

#[derive(Clone, Copy)]
pub(super) struct ConnectionFacts {
    pub dongle_present: bool,
    pub hub_running: bool,
    pub connected: bool,
    pub unknown_host_wifi: bool,
    pub startup_wake: StartupWakeOutcome,
    pub recorded_slots: Option<bool>,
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
        if facts.unknown_host_wifi {
            self.zero_since_ms = None;
            self.advice = Some(ConnectionAdvice::UnknownHost);
        } else if !facts.dongle_present || facts.hub_running || facts.connected {
            self.zero_since_ms = None;
            self.advice = None;
        } else {
            let since = *self.zero_since_ms.get_or_insert(self.now_ms);
            let elapsed = self.now_ms.saturating_sub(since) >= self.delay_ms;
            self.advice = if facts.recorded_slots == Some(false) {
                Some(if self.pairing {
                    ConnectionAdvice::FirstPair
                } else {
                    ConnectionAdvice::FirstPairHub
                })
            } else if matches!(
                facts.startup_wake,
                StartupWakeOutcome::Woken | StartupWakeOutcome::NotNeeded
            ) && facts.recorded_slots == Some(true)
            {
                Some(if !elapsed {
                    ConnectionAdvice::PowerOn
                } else if self.pairing {
                    ConnectionAdvice::Retry
                } else {
                    ConnectionAdvice::Reconnect
                })
            } else if facts.startup_wake == StartupWakeOutcome::Pending
                && facts.recorded_slots.is_some()
            {
                None
            } else {
                elapsed.then_some(if self.pairing {
                    ConnectionAdvice::Pair
                } else {
                    ConnectionAdvice::Reconnect
                })
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty(startup_wake: StartupWakeOutcome, recorded_slots: Option<bool>) -> ConnectionFacts {
        ConnectionFacts {
            dongle_present: true,
            hub_running: false,
            connected: false,
            unknown_host_wifi: false,
            startup_wake,
            recorded_slots,
        }
    }

    #[test]
    fn approved_waiting_guidance_matrix_uses_startup_result_records_and_pairing_scope() {
        use ConnectionAdvice::*;
        use StartupWakeOutcome::*;
        for (startup, records, pairing, before, after) in [
            (Pending, Some(true), true, None, None),
            (Pending, None, true, None, Some(Pair)),
            (Pending, None, false, None, Some(Reconnect)),
            (Pending, Some(false), true, Some(FirstPair), Some(FirstPair)),
            (
                Pending,
                Some(false),
                false,
                Some(FirstPairHub),
                Some(FirstPairHub),
            ),
            (Woken, Some(true), true, Some(PowerOn), Some(Retry)),
            (NotNeeded, Some(true), true, Some(PowerOn), Some(Retry)),
            (Woken, Some(true), false, Some(PowerOn), Some(Reconnect)),
            (NotNeeded, Some(true), false, Some(PowerOn), Some(Reconnect)),
            (Unavailable, Some(true), true, None, Some(Pair)),
            (Unavailable, Some(true), false, None, Some(Reconnect)),
            (Unavailable, None, true, None, Some(Pair)),
            (Unavailable, None, false, None, Some(Reconnect)),
            (Woken, None, true, None, Some(Pair)),
            (
                Unavailable,
                Some(false),
                true,
                Some(FirstPair),
                Some(FirstPair),
            ),
            (
                Unavailable,
                Some(false),
                false,
                Some(FirstPairHub),
                Some(FirstPairHub),
            ),
        ] {
            let mut guidance = ConnectionGuidance::new(30_000, pairing);
            let facts = empty(startup, records);
            guidance.update(0, facts);
            guidance.update(29_999, facts);
            assert_eq!(guidance.advice, before, "{startup:?} {records:?} {pairing}");
            guidance.update(30_000, facts);
            assert_eq!(guidance.advice, after, "{startup:?} {records:?} {pairing}");
        }
    }

    #[test]
    fn empty_records_follow_pairing_permission_instead_of_a_build_feature() {
        for (pairing, expected) in [
            (true, ConnectionAdvice::FirstPair),
            (false, ConnectionAdvice::FirstPairHub),
        ] {
            let mut guidance = ConnectionGuidance::new(30_000, pairing);
            let facts = empty(StartupWakeOutcome::Unavailable, Some(false));
            guidance.update(0, facts);
            assert_eq!(guidance.advice, Some(expected));
            guidance.update(30_000, facts);
            assert_eq!(guidance.advice, Some(expected));
            if !pairing {
                let message = crate::run::display::advice_line(guidance.advice.unwrap());
                assert_eq!(
                    message,
                    "ペアリング済みのトラッカーがありません。VIVE Hubでペアリングしてから、OpenUTを起動し直してください"
                );
                assert!(!message.contains("--try"));
            }
        }
    }

    #[test]
    fn chronological_zero_connection_replay_keeps_the_clock_across_late_wake_results() {
        use ConnectionAdvice::*;
        use StartupWakeOutcome::*;
        let mut guidance = ConnectionGuidance::new(30_000, true);
        for (at, startup, records, connected, expected) in [
            (0, Pending, None, false, None),
            (500, Pending, Some(true), false, None),
            (900, Woken, Some(true), false, Some(PowerOn)),
            (29_999, Woken, Some(true), false, Some(PowerOn)),
            (30_000, Woken, Some(true), false, Some(Retry)),
            (30_001, Woken, Some(true), true, None),
            (40_000, Woken, Some(true), false, Some(PowerOn)),
            (40_001, Woken, Some(false), false, Some(FirstPair)),
            (40_002, Woken, Some(true), false, Some(PowerOn)),
            (69_999, Woken, Some(true), false, Some(PowerOn)),
            (70_000, Woken, Some(true), false, Some(Retry)),
        ] {
            let mut facts = empty(startup, records);
            facts.connected = connected;
            guidance.update(at, facts);
            assert_eq!(guidance.advice, expected, "at {at}");
        }
    }

    #[test]
    fn connected_and_unavailable_states_hide_waiting_guidance_but_unknown_host_has_priority() {
        let mut guidance = ConnectionGuidance::new(0, true);
        for (dongle_present, hub_running, connected) in [
            (false, false, false),
            (true, true, false),
            (true, false, true),
        ] {
            let mut facts = empty(StartupWakeOutcome::Unavailable, Some(false));
            facts.dongle_present = dongle_present;
            facts.hub_running = hub_running;
            facts.connected = connected;
            guidance.update(0, facts);
            assert_eq!(guidance.advice, None);
        }
        let mut facts = empty(StartupWakeOutcome::Unavailable, Some(false));
        facts.connected = true;
        facts.unknown_host_wifi = true;
        guidance.update(1, facts);
        assert_eq!(guidance.advice, Some(ConnectionAdvice::UnknownHost));
    }

    #[test]
    fn the_zero_connection_clock_is_monotonic_and_uses_saturating_elapsed_time() {
        let mut guidance = ConnectionGuidance::new(1_000, true);
        let empty = ConnectionFacts {
            dongle_present: true,
            hub_running: false,
            connected: false,
            unknown_host_wifi: false,
            startup_wake: StartupWakeOutcome::Unavailable,
            recorded_slots: None,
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
