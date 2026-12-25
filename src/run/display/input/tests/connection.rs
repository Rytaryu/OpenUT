use openut_core::display::ConnectionAdvice;
use openut_dongle::decode::SlotStatus;

use crate::run::display::advice_line;

use super::{TrackerEvents, TrackingDisplay, fixture_report, pair, pose, text};
use openut_command::FeatureSet;
use openut_runtime::{Output, Slot};

struct Replay {
    tracker: TrackerEvents,
    display: TrackingDisplay,
    trace: Vec<Output>,
    notices: Vec<String>,
    hub_running: bool,
}

impl Replay {
    fn new(features: Option<FeatureSet>, delay_ms: u64) -> Self {
        let mut tracker = TrackerEvents::new();

        if features.is_some() {
            tracker = TrackerEvents::trial();
            tracker.enable_pairing();
        }
        let mut display = TrackingDisplay::new();
        display.configure_connection_advice(
            delay_ms,
            features.is_some_and(|features| features.contains(openut_command::Operation::Pairing)),
        );
        let trace = tracker.start(0);
        display.apply(0, trace.iter().cloned());
        let mut replay = Self {
            tracker,
            display,
            trace,
            notices: Vec::new(),
            hub_running: false,
        };
        replay.update(0);
        replay
    }

    fn update(&mut self, at_ms: u64) {
        self.display
            .update_connection_runtime(self.tracker.connection_runtime_view());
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
        self.apply(at_ms, output);
    }

    fn advance(&mut self, at_ms: u64) {
        let output = self.tracker.advance_to(at_ms);
        self.apply(at_ms, output);
    }

    fn apply(&mut self, at_ms: u64, output: Vec<Output>) {
        self.display
            .update_connection_runtime(self.tracker.connection_runtime_view());
        let (connected, unknown_host_wifi) = self.tracker.connection_advice_state();
        self.notices
            .extend(self.display.apply_with_connection_advice(
                at_ms,
                output.iter().cloned(),
                self.hub_running,
                connected,
                unknown_host_wifi,
            ));
        self.trace.extend(output);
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

#[test]
fn slot_record_guidance_replay_uses_latest_receipt_and_does_not_adopt_rf_connections() {
    use openut_runtime::wake::ReceivedSlots;
    let mut replay = Replay::new(Some(FeatureSet::all()), 30_000);
    assert_eq!(
        replay.tracker.connection_runtime_view().recorded_slots,
        None
    );
    replay.advance(30_000);
    assert_eq!(replay.advice(), Some(ConnectionAdvice::Pair));
    let mut empty = slots();
    for slot in &mut empty {
        slot.flags &= !2;
    }
    // Status 8 with no record bit still neither connects nor counts as a pairing record.
    replay.report(rf(30_001, empty));
    assert_eq!(replay.advice(), Some(ConnectionAdvice::FirstPair));
    assert!(
        !replay
            .tracker
            .current()
            .connections
            .iter()
            .any(Option::is_some)
    );
    replay.tracker.observe_received_slots(ReceivedSlots {
        received_at_us: 30_002_000,
        slots: slots(),
    });
    replay.update(30_002);
    assert_eq!(replay.advice(), Some(ConnectionAdvice::Pair));
    replay.tracker.observe_received_slots(ReceivedSlots {
        received_at_us: 30_000_000,
        slots: empty,
    });
    replay.update(30_003);
    assert_eq!(
        replay.tracker.connection_runtime_view().recorded_slots,
        Some(true)
    );
    replay.report(rf(30_004, empty));
    assert_eq!(replay.advice(), Some(ConnectionAdvice::FirstPair));
    assert!(
        !replay
            .trace
            .iter()
            .any(|output| matches!(output, Output::Send(_)))
    );
    assert!(replay.notices.is_empty());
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
    for features in [
        None,
        Some(FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking])),
        Some(FeatureSet::all().restricted_to(&[
            openut_command::Operation::Tracking,
            openut_command::Operation::Pairing,
        ])),
        Some(FeatureSet::all().restricted_to(&[
            openut_command::Operation::Tracking,
            openut_command::Operation::Setup,
        ])),
        Some(FeatureSet::all().restricted_to(&[
            openut_command::Operation::Tracking,
            openut_command::Operation::Power,
        ])),
        Some(FeatureSet::all()),
    ] {
        let mut replay = Replay::new(features, 30_000);
        // Stale RF state 8 establishes no runtime connection and cannot stop the clock.
        replay.report(rf(1, slots()));
        replay.advance(29_999);
        assert_eq!(replay.advice(), None);
        assert!(!replay.display.lines().join("\n").contains("電源を入れ直し"));
        replay.advance(30_000);
        let expected = if features
            .is_some_and(|features| features.contains(openut_command::Operation::Pairing))
        {
            ConnectionAdvice::Pair
        } else {
            ConnectionAdvice::Reconnect
        };
        assert_eq!(replay.advice(), Some(expected));
        assert_eq!(
            advice_line(expected).contains("新規ペアリング"),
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
    assert!(!replay.trace.iter().any(|output| matches!(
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

    for features in [None, Some(FeatureSet::all())] {
        let mut replay = Replay::new(features, 30_000);
        let mut watcher = Engine::new(EngineConfig::default());
        for report in std::iter::once(pose(1, 1, 1, 1, 2))
            .chain((0..=27).map(|index| text(2 + index * 7_500, 1, 1, b"WS")))
        {
            replay.report(report);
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
        // The log watcher's original unanswered-request rule is unchanged.
        // Runtime's unknown-host requests no longer enter that rule at all.
        for index in 0..=27 {
            watcher.apply(Timed {
                at: LogTime(2 + index * 7_500),
                offset: UtcOffset(0),
                event: openut_core::event::Event::WifiRequestUnanswered {
                    tracker: Some(openut_core::tracker::TrackerKey(1)),
                },
            });
        }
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
            0
        );
        assert!(
            !replay
                .trace
                .iter()
                .any(|output| matches!(output, Output::Send(_)))
        );
        println!(
            "unknown-host replay features={features:?}: 28 WS over 202500ms; runtime unanswered=0, M1 control R1=true, runtime display R1=false, UnknownHost=true; sends=0"
        );
    }
}

#[test]
fn an_exhausted_known_host_retry_still_raises_r1_in_the_runtime_display() {
    use openut_core::rules::RuleId;

    for features in [None, Some(FeatureSet::all())] {
        let mut replay = Replay::new(features, 30_000);
        replay.report(pair(1, 2, 1, false));
        replay.report(text(2, 2, 1, b"NADSsynthetic-host-1001"));
        // This fixture models a host that advertised its existing host role.
        let claim = replay.tracker.runtime.apply(
            2,
            openut_runtime::Input::HostClaim {
                slot: Slot::new(2).unwrap(),
                host: true,
            },
        );
        replay.apply(2, claim);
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
fn a_prior_real_r1_is_hidden_only_in_the_unknown_host_presentation() {
    use openut_core::display::{Line, Overall, UserState};
    use openut_core::rules::RuleId;

    for features in [None, Some(FeatureSet::all())] {
        let mut replay = failed_host(features);
        replay.report(pose(7_007, 1, 2, 1, 2));
        // A connection lasting over 30s also produces a genuine, independent R4.
        replay.advance(40_007);
        let sends_before = sends(&replay);
        replay.report(pair(40_008, 2, 1, true));
        replay.report(text(40_009, 1, 2, b"WS"));
        let view = replay.display.model();
        assert_eq!(replay.tracker.runtime.snapshot().host, None);
        assert_eq!(view.connection_advice, Some(ConnectionAdvice::UnknownHost));
        // The attached tracker still reports a good pose. The UI's connection
        // advice supplies its waiting state; R1 must not make this model Fault.
        assert_eq!(view.overall, Overall::Ok);
        assert_eq!(view.line, None);
        assert!(view.faults.is_empty());
        assert!(
            view.devices
                .iter()
                .all(|row| row.state != Some(UserState::Fault))
        );
        let lines = replay.display.lines();
        assert!(lines.contains(&advice_line(ConnectionAdvice::UnknownHost)));
        assert!(lines.iter().all(|line| !line.contains("異常")));
        assert!(live_r1(&replay).is_some());

        replay.advance(45_010);
        let view = replay.display.model();
        assert_eq!(view.overall, Overall::Fault);
        assert!(matches!(view.line, Some(Line::Fault(ref row)) if row.rule == RuleId::R4));
        assert!(view.faults.iter().all(|fault| fault.rule != RuleId::R1));
        assert!(view.faults.iter().any(|fault| fault.rule == RuleId::R4));
        assert!(live_r1(&replay).is_some());
        replay.advance(67_005);
        assert!(live_r1(&replay).is_some());
        replay.advance(67_007);
        assert!(live_r1(&replay).is_none());
        assert_eq!(replay.advice(), Some(ConnectionAdvice::UnknownHost));
        assert_eq!(sends(&replay), sends_before);
        println!(
            "prior R1 replay features={features:?}: hidden only in UnknownHost presentation, independent R4 retained, normal 60s quiet expiry, sends unchanged"
        );
    }
}

#[test]
fn an_r1_escalation_on_the_unknown_host_transition_is_hidden_and_can_resolve_later() {
    use openut_core::rules::{RuleId, Step};

    for features in [None, Some(FeatureSet::all())] {
        let mut replay = failed_host(features);
        let episode = live_r1(&replay).unwrap().episode;
        replay.report(pose(7_007, 1, 2, 1, 2));
        // A second inherited tracker becomes this run's Wi-Fi-waiting client
        // on WS; a newly identified tracker waits while this host has Failed.
        replay.report(pose(7_008, 0, 3, 1, 2));
        for at_ms in [8_012, 38_012, 68_012, 98_012, 128_012, 158_012, 180_006] {
            replay.report(text(at_ms, 0, 3, b"WS"));
            assert_eq!(live_r1(&replay).unwrap().episode, episode);
        }
        assert_eq!(
            replay
                .trace
                .iter()
                .filter(|output| matches!(
                    output,
                    Output::Event(openut_core::event::Event::WifiRequestUnanswered { .. })
                ))
                .count(),
            7
        );
        replay.report(pair(187_004, 0, 3, true));
        replay.report(pair(187_005, 2, 1, true));
        assert_eq!(replay.advice(), None);
        let sends_before = sends(&replay);
        let notices_before = replay.notices.len();
        let pushes_before = replay.display.engine.stats().pushes;

        // This report activates UnknownHost on the first tick past R1's
        // 187006ms deadline (engine timers are strict). Its current facts must
        // reach the presentation before the escalation's notices drain.
        replay.report(text(187_007, 1, 2, b"WS"));
        assert_eq!(replay.advice(), Some(ConnectionAdvice::UnknownHost));
        assert_eq!(replay.notices.len(), notices_before);
        let r1 = live_r1(&replay).unwrap();
        assert_eq!((r1.episode, r1.step), (episode, Step::Escalated));
        assert_eq!(replay.display.engine.stats().pushes, pushes_before + 1);
        assert!(
            replay
                .display
                .model()
                .faults
                .iter()
                .all(|row| row.rule != RuleId::R1)
        );
        replay.advance(200_000);
        assert_eq!(sends(&replay), sends_before);

        let r1_pushes_before = r1_push_count(&replay);
        replay.report(pair(200_001, 3, 4, false));
        // Supply the runtime's is-host claim without a WH observation. Passive
        // raw decoding treats every WH as obtained information, even an empty one.
        let claim = replay.tracker.runtime.apply(
            200_002,
            openut_runtime::Input::HostClaim {
                slot: Slot::new(3).unwrap(),
                host: true,
            },
        );
        replay.apply(200_002, claim);
        replay.report(text(200_003, 3, 4, b"NADSsynthetic-host-1004"));
        replay.report(text(200_004, 3, 4, b"NAZZ"));
        replay.advance(201_005);
        assert_eq!(replay.advice(), None);
        assert!(
            replay
                .display
                .model()
                .faults
                .iter()
                .any(|row| row.rule == RuleId::R1)
        );
        assert_eq!(live_r1(&replay).unwrap().episode, episode);
        assert_eq!(r1_push_count(&replay), r1_pushes_before);

        replay.report(text(
            201_006,
            3,
            4,
            b"WHsynthetic-network,synthetic-key,5975",
        ));
        assert!(live_r1(&replay).is_none());
        assert!(
            replay
                .notices
                .iter()
                .any(|line| line == "トラッキングが始まりました。")
        );
        assert_eq!(r1_push_count(&replay), r1_pushes_before);
        println!(
            "R1 escalation replay features={features:?}: transition-tick push hidden, engine episode retained, R1 returns without push, later host WH resolves normally"
        );
    }
}

fn r1_push_count(replay: &Replay) -> usize {
    replay
        .notices
        .iter()
        .filter(|line| {
            line.starts_with("トラッキングが始まりません。")
                || line.starts_with("まだトラッキングが始まりません。")
        })
        .count()
}

fn failed_host(features: Option<FeatureSet>) -> Replay {
    let mut replay = Replay::new(features, 30_000);
    replay.report(pair(1, 2, 1, false));
    replay.report(text(2, 2, 1, b"NADSsynthetic-host-1001"));
    // This fixture models a host that advertised its existing host role.
    let claim = replay.tracker.runtime.apply(
        2,
        openut_runtime::Input::HostClaim {
            slot: Slot::new(2).unwrap(),
            host: true,
        },
    );
    replay.apply(2, claim);
    replay.report(text(3, 2, 1, b"NAZZ"));
    for at_ms in [1_004, 4_005, 7_006] {
        replay.advance(at_ms);
    }
    assert!(live_r1(&replay).is_some());
    replay
}

fn live_r1(replay: &Replay) -> Option<openut_core::notice::Notice> {
    replay
        .display
        .engine
        .live_notices()
        .into_iter()
        .find(|notice| notice.rule == openut_core::rules::RuleId::R1)
}

fn sends(replay: &Replay) -> Vec<openut_runtime::Send> {
    replay
        .trace
        .iter()
        .filter_map(|output| match output {
            Output::Send(send) => Some(*send),
            _ => None,
        })
        .collect()
}

#[test]
fn console_connection_advice_joins_the_ux_heading_and_action_without_break_markers() {
    for (features, expected) in [
        (
            None,
            "トラッカーがつながっていません。トラッカーの電源を入れ直してください",
        ),
        (
            Some(FeatureSet::all()),
            "トラッカーがつながっていません。新規ペアリングを開いてから、トラッカーの電源ボタンを2秒長押ししてください",
        ),
    ] {
        let mut replay = Replay::new(features, 30_000);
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
