use openut_core::display::ConnectionAdvice;
use openut_dongle::decode::SlotStatus;

use super::{TrackerEvents, TrackingDisplay, fixture_report, pair, pose, text};
use crate::run::Trial;
use openut_runtime::{Output, Slot};

struct Replay {
    tracker: TrackerEvents,
    display: TrackingDisplay,
    trace: Vec<Output>,
    hub_running: bool,
}

impl Replay {
    fn new(trial: Option<Trial>, delay_ms: u64) -> Self {
        let mut tracker = TrackerEvents::new();
        #[cfg(feature = "unverified-commands")]
        if trial.is_some() {
            tracker = TrackerEvents::trial();
            tracker.enable_pairing();
        }
        let mut display = TrackingDisplay::new();
        display.configure_connection_advice(
            delay_ms,
            trial.is_some_and(|trial| trial.scope().operation_scope().pairing),
        );
        let trace = tracker.start(0);
        display.apply(0, trace.iter().cloned());
        let mut replay = Self {
            tracker,
            display,
            trace,
            hub_running: false,
        };
        replay.update(0);
        replay
    }

    fn update(&mut self, at_ms: u64) {
        let (connected, unknown_host_wifi) = self.tracker.connection_advice_state();
        self.display.update_connection_advice(
            at_ms,
            self.hub_running,
            connected,
            unknown_host_wifi,
        );
    }

    fn report(&mut self, raw: openut_dongle::record::RawReport) {
        let at_ms = raw.mono_us / 1_000;
        let output = self.tracker.report(&raw);
        self.display.apply(at_ms, output.iter().cloned());
        self.trace.extend(output);
        self.update(at_ms);
    }

    fn advance(&mut self, at_ms: u64) {
        let output = self.tracker.advance_to(at_ms);
        self.display.apply(at_ms, output.iter().cloned());
        self.trace.extend(output);
        self.update(at_ms);
    }

    fn advice(&self) -> Option<ConnectionAdvice> {
        self.display.model().connection_advice
    }
}

fn slots() -> [SlotStatus; Slot::COUNT] {
    [SlotStatus {
        status: 8,
        timeout_ms: 0,
        flags: 0x32,
    }; Slot::COUNT]
}

fn rf(at_ms: u64, slots: [SlotStatus; Slot::COUNT]) -> openut_dongle::record::RawReport {
    let mut bytes = vec![0x1e, 29, 0, 0, 0, 0, 0, 0, 0];
    for slot in slots {
        bytes.push(slot.status);
        bytes.extend(slot.timeout_ms.to_le_bytes());
        bytes.push(slot.flags);
    }
    fixture_report(at_ms, bytes)
}

#[test]
fn reconnect_advice_uses_runtime_connections_and_the_selected_scope_without_sending() {
    for trial in [
        None,
        Some(Trial::K4),
        Some(Trial::K5),
        Some(Trial::K6),
        Some(Trial::W14),
        Some(Trial::Mvp),
    ] {
        let mut replay = Replay::new(trial, 30_000);
        // Stale RF state 8 establishes no runtime connection and cannot stop the clock.
        replay.report(rf(1, slots()));
        replay.advance(29_999);
        assert_eq!(replay.advice(), None);
        assert!(!replay.display.lines().join("\n").contains("電源を入れ直し"));
        replay.advance(30_000);
        let expected = if trial.is_some_and(|trial| trial.scope().operation_scope().pairing) {
            ConnectionAdvice::Pair
        } else {
            ConnectionAdvice::Reconnect
        };
        assert_eq!(replay.advice(), Some(expected));
        assert_eq!(
            expected.message().contains("新規ペアリング"),
            expected == ConnectionAdvice::Pair
        );
        assert!(
            !replay
                .trace
                .iter()
                .any(|output| matches!(output, Output::Send(_)))
        );

        // A live pose without a connect notification is also a connection (Attached).
        replay.report(pose(30_001, 2, 1, 1, 2));
        assert_eq!(replay.advice(), None);
        replay.advance(60_001);
        assert_eq!(replay.advice(), None);
        assert!(
            !replay
                .trace
                .iter()
                .any(|output| matches!(output, Output::Send(_)))
        );
    }
}

#[test]
fn a_new_zero_connection_interval_waits_again_and_hub_or_missing_dongle_hides_advice() {
    let mut replay = Replay::new(None, 2_000);
    replay.advance(2_000);
    assert_eq!(replay.advice(), Some(ConnectionAdvice::Reconnect));
    replay.report(pair(2_001, 0, 1, false));
    assert_eq!(replay.advice(), None);
    replay.report(pair(2_002, 0, 1, true));
    replay.advance(4_001);
    assert_eq!(replay.advice(), None);
    replay.advance(4_002);
    assert_eq!(replay.advice(), Some(ConnectionAdvice::Reconnect));

    replay.hub_running = true;
    replay.update(4_003);
    assert_eq!(replay.advice(), None);
    replay.hub_running = false;
    replay.update(6_003);
    replay.update(8_002);
    assert_eq!(replay.advice(), None);
    replay.update(8_003);
    assert_eq!(replay.advice(), Some(ConnectionAdvice::Reconnect));
    replay.display.apply(
        8_004,
        [Output::Event(openut_core::event::Event::DongleRemoved)],
    );
    replay.update(10_004);
    assert_eq!(replay.advice(), None);
}

#[test]
fn inherited_wifi_request_shows_the_unknown_host_advice_until_a_host_is_known() {
    let mut replay = Replay::new(None, 30_000);
    replay.report(pose(1, 1, 1, 1, 2));
    assert_eq!(replay.advice(), None);
    replay.report(text(2, 1, 1, b"WS"));
    assert!(replay.trace.iter().any(|output| matches!(
        output,
        Output::Event(openut_core::event::Event::WifiRequestUnanswered { .. })
    )));
    assert_eq!(replay.advice(), Some(ConnectionAdvice::UnknownHost));
    assert!(
        !replay
            .trace
            .iter()
            .any(|output| matches!(output, Output::Send(_)))
    );
    assert!(
        replay
            .display
            .lines()
            .join("\n")
            .contains("すべてのトラッカーの電源を入れ直してください")
    );

    replay.report(pair(3, 2, 2, false));
    replay.report(text(4, 2, 2, b"WHsynthetic-network,synthetic-key,5975"));
    replay.report(text(5, 2, 2, b"NAZZ"));
    replay.advance(1_006);
    assert_eq!(replay.advice(), None);

    let mut departed = Replay::new(None, 30_000);
    departed.report(pose(1, 1, 1, 1, 2));
    departed.report(text(2, 1, 1, b"WS"));
    assert_eq!(departed.advice(), Some(ConnectionAdvice::UnknownHost));
    departed.report(pair(3, 1, 1, true));
    assert_eq!(departed.advice(), None);
}

#[test]
fn runtime_unknown_host_requests_do_not_use_the_watchers_r1_request_counting() {
    use openut_core::engine::{Engine, EngineConfig};
    use openut_core::event::Timed;
    use openut_core::rules::RuleId;
    use openut_core::time::{LogTime, UtcOffset};

    for trial in [None, Some(Trial::Mvp)] {
        let mut replay = Replay::new(trial, 30_000);
        let mut watcher = Engine::new(EngineConfig::default());
        for output in &replay.trace {
            if let Output::Event(event) = output {
                watcher.apply(Timed {
                    at: LogTime(0),
                    offset: UtcOffset(0),
                    event: event.clone(),
                });
            }
        }
        for report in std::iter::once(pose(1, 1, 1, 1, 2))
            .chain((0..=27).map(|index| text(2 + index * 7_500, 1, 1, b"WS")))
        {
            let at_ms = report.mono_us / 1_000;
            let previous = replay.trace.len();
            replay.report(report);
            // The same emitted runtime events still exercise M1's existing rule.
            for output in &replay.trace[previous..] {
                if let Output::Event(event) = output {
                    watcher.apply(Timed {
                        at: LogTime(at_ms as i64),
                        offset: UtcOffset(0),
                        event: event.clone(),
                    });
                }
            }
            assert!(
                !replay
                    .display
                    .model()
                    .faults
                    .iter()
                    .any(|fault| fault.rule == RuleId::R1)
            );
        }
        let view = replay.display.model();
        assert_eq!(replay.tracker.runtime.snapshot().host, None);
        assert_eq!(view.connection_advice, Some(ConnectionAdvice::UnknownHost));
        assert!(
            watcher
                .live_notices()
                .iter()
                .any(|notice| notice.rule == RuleId::R1)
        );
        assert_eq!(
            replay
                .trace
                .iter()
                .filter(|output| matches!(
                    output,
                    Output::Event(openut_core::event::Event::WifiRequestUnanswered { .. })
                ))
                .count(),
            28
        );
        assert!(
            !replay
                .trace
                .iter()
                .any(|output| matches!(output, Output::Send(_)))
        );
        println!(
            "unknown-host replay trial={trial:?}: 28 unanswered WS over 202500ms; M1 control R1=true, runtime display R1=false, UnknownHost=true; sends=0"
        );
    }
}

#[test]
fn an_exhausted_known_host_retry_still_raises_r1_in_the_runtime_display() {
    use openut_core::rules::RuleId;

    for trial in [None, Some(Trial::Mvp)] {
        let mut replay = Replay::new(trial, 30_000);
        replay.report(pair(1, 2, 1, false));
        replay.report(text(2, 2, 1, b"NADSsynthetic-host-1001"));
        replay.report(text(3, 2, 1, b"NAZZ"));
        for at_ms in [1_004, 4_005, 7_006] {
            replay.advance(at_ms);
        }
        let view = replay.display.model();
        assert_eq!(view.connection_advice, None);
        assert!(view.faults.iter().any(|fault| fault.rule == RuleId::R1));
        assert!(replay.trace.iter().any(|output| matches!(
            output,
            Output::Event(openut_core::event::Event::HostWifiTimedOut { .. })
        )));
    }
}

#[test]
fn a_prior_real_r1_remains_visible_until_its_normal_quiet_deadline() {
    use openut_core::rules::RuleId;

    let mut replay = Replay::new(None, 30_000);
    replay.report(pair(1, 2, 1, false));
    replay.report(text(2, 2, 1, b"NADSsynthetic-host-1001"));
    replay.report(text(3, 2, 1, b"NAZZ"));
    for at_ms in [1_004, 4_005, 7_006] {
        replay.advance(at_ms);
    }
    assert!(
        replay
            .display
            .model()
            .faults
            .iter()
            .any(|fault| fault.rule == RuleId::R1)
    );
    replay.report(pose(7_007, 1, 2, 1, 2));
    // A connection lasting over 30s also produces a genuine, independent R4.
    replay.advance(40_007);
    let sends_before = replay
        .trace
        .iter()
        .filter(|output| matches!(output, Output::Send(_)))
        .count();
    replay.report(pair(40_008, 2, 1, true));
    replay.report(text(40_009, 1, 2, b"WS"));
    replay.advance(45_010);
    let view = replay.display.model();
    assert_eq!(replay.tracker.runtime.snapshot().host, None);
    assert_eq!(view.connection_advice, Some(ConnectionAdvice::UnknownHost));
    // Design answer #449 keeps a genuine earlier failure visible until its
    // normal quiet deadline, even though the host is now unknown.
    assert!(view.faults.iter().any(|fault| fault.rule == RuleId::R1));
    assert!(view.faults.iter().any(|fault| fault.rule == RuleId::R4));
    assert!(
        replay
            .display
            .engine
            .live_notices()
            .iter()
            .any(|notice| notice.rule == RuleId::R1)
    );
    assert_eq!(
        replay
            .trace
            .iter()
            .filter(|output| matches!(output, Output::Send(_)))
            .count(),
        sends_before
    );
    assert!(
        replay
            .display
            .lines()
            .iter()
            .any(|line| line == &ConnectionAdvice::UnknownHost.message())
    );
    replay.advance(67_005);
    assert!(
        replay
            .display
            .model()
            .faults
            .iter()
            .any(|fault| fault.rule == RuleId::R1)
    );
    replay.advance(67_007);
    let ended = replay.display.model();
    assert!(!ended.faults.iter().any(|fault| fault.rule == RuleId::R1));
    assert_eq!(ended.connection_advice, Some(ConnectionAdvice::UnknownHost));
    println!(
        "prior genuine R1 remains visible beside UnknownHost until its unchanged 60s quiet deadline; independent R4 retained; no new sends"
    );
}

#[test]
fn console_connection_advice_joins_the_ux_heading_and_action_without_break_markers() {
    for (trial, expected) in [
        (
            None,
            "トラッカーがつながっていません。トラッカーの電源を入れ直してください",
        ),
        (
            Some(Trial::Mvp),
            "トラッカーがつながっていません。新規ペアリングを開いてから、トラッカーの電源ボタンを2秒長押ししてください",
        ),
    ] {
        let mut replay = Replay::new(trial, 30_000);
        replay.advance(30_000);
        let lines = replay.display.lines();
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.as_str() == expected)
                .count(),
            1
        );
        assert!(
            lines
                .iter()
                .all(|line| !line.contains('|') && !line.contains('\n'))
        );
    }
    let mut inherited = Replay::new(None, 30_000);
    inherited.report(pose(1, 1, 1, 1, 2));
    inherited.report(text(2, 1, 1, b"WS"));
    assert!(inherited.display.lines().iter().any(|line| line ==
        "OpenUTの起動前につながったトラッカーがあります。すべてのトラッカーの電源を入れ直してください"));
}

#[test]
fn raw_rf_logs_report_initial_slots_and_only_state_or_flags_changes_privately() {
    let mut replay = Replay::new(None, 30_000);
    let mut status = slots();
    replay.report(rf(1, status));
    let initial = replay.tracker.take_rf_status_logs();
    assert_eq!(initial.len(), Slot::COUNT);
    for (slot, line) in initial.iter().enumerate() {
        assert_eq!(
            line.to_string(),
            format!("1 ms 枠 {slot} の状態 state=8 flags=0x32")
        );
    }
    replay.report(rf(2, status));
    assert!(replay.tracker.take_rf_status_logs().is_empty());
    status[1].timeout_ms = 999;
    replay.report(rf(3, status));
    assert!(replay.tracker.take_rf_status_logs().is_empty());
    status[2].flags = 0x03;
    replay.report(rf(4, status));
    let changed = replay.tracker.take_rf_status_logs();
    assert_eq!(changed.len(), 1);
    assert_eq!(
        changed[0].to_string(),
        "4 ms 枠 2 の状態 state=8 flags=0x03"
    );
    status[2].status = 5;
    replay.report(rf(5, status));
    let changed = replay.tracker.take_rf_status_logs();
    assert_eq!(changed.len(), 1);
    assert_eq!(
        changed[0].to_string(),
        "5 ms 枠 2 の状態 state=5 flags=0x03"
    );

    replay.report(text(6, 1, 1, b"NADSsynthetic-private-serial-1234"));
    replay.report(rf(7, status));
    assert!(replay.tracker.take_rf_status_logs().is_empty());
    for log in initial.iter().chain(&changed) {
        let line = log.to_string();
        assert!(!line.contains("synthetic-private"));
        assert!(!line.contains("1234"));
    }
    assert!(
        !replay
            .trace
            .iter()
            .any(|output| matches!(output, Output::Send(_)))
    );
}
