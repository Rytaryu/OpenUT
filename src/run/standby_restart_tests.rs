//! SB-3 through the coordinator, the send queue, the estimator and the motion
//! record: a long loss, the repeated start commands, and what follows them.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use openut_command::{CameraRate, CommandId, FeatureSet};
use openut_runtime::{Config, DropReason, SendReason, StandbyRestartEnd};
use openut_space::{Pose, Quat, Vec3};

use super::display::{TrackingDisplay, input::TrackerEvents};
use super::host_change_tests::{
    LEARNED, LOST, ROTATION_ONLY, S, SLOTS, Session, Sink, TRACKED, pose, text,
};
use super::k4::K4Transport;
use crate::config::RunConfig;
use crate::dongle_send::gate::HookPoint;
use crate::dongle_send::queue::{CheckSite, LogAction};
use crate::dongle_send::{SendGate, SendWorker};
use crate::motion_record::{Restart, Row};

const DUE: u64 = LEARNED + 870 * S;
/// The loss is due at a frame. The first report after it finds it overdue.
const FOUND: u64 = DUE + 100_000;

fn config() -> Config {
    RunConfig::parse("[k4]\nstandby_restart_s = 870\n")
        .unwrap()
        .k4
        .runtime
}

fn physical() -> Session {
    Session::with(TrackerEvents::trial_with_config(config()), true)
}

/// One tracker is lost from `LEARNED` until its commands were repeated.
fn lost(session: &mut Session, slot: u8) {
    session.connect(true);
    session.frames(4 * S, LEARNED, &SLOTS.map(|slot| (slot, TRACKED)));
    let statuses = SLOTS.map(|other| (other, if other == slot { LOST } else { TRACKED }));
    for at_us in (LEARNED..DUE - S).step_by(1_000_000) {
        session.frame(at_us, &statuses);
    }
    session.commands.try_iter().for_each(drop);
    session.frames(DUE - S, FOUND, &statuses);
    assert_eq!(session.commands.try_iter().count(), 0);
    session.frame(FOUND, &statuses);
}

/// The tracker restarts: no pose for 6 seconds, then state 3 for 2 seconds.
fn restarted(session: &mut Session, slot: u8) {
    let others: Vec<_> = SLOTS
        .into_iter()
        .filter(|other| *other != slot)
        .map(|other| (other, TRACKED))
        .collect();
    session.frames(FOUND + 100_000, FOUND + 6 * S, &others);
    let with = |status| [&[(slot, status)], &others[..]].concat();
    session.frames(FOUND + 6 * S, FOUND + 8 * S, &with(ROTATION_ONLY));
}

fn repeats(session: &Session) -> Vec<&Row> {
    session
        .rows
        .iter()
        .filter(|row| matches!(row, Row::Restart(_)))
        .collect()
}

fn commands(session: &Session) -> Vec<(u8, String)> {
    session.commands.try_iter().collect()
}

fn to(slot: u8, texts: &[&str]) -> Vec<(u8, String)> {
    texts.iter().map(|text| (slot, (*text).into())).collect()
}

#[test]
fn a_lost_client_is_started_again_recorded_and_keeps_its_learning() {
    let mut session = physical();
    lost(&mut session, 1);
    assert_eq!(commands(&session), to(1, &["FW2", "ATM11", "pAS_TS0"]));
    let restart = Row::Restart(Restart { t: FOUND, dev: 1 });
    assert_eq!(repeats(&session), [&restart]);
    let index = |found: &dyn Fn(&Row) -> bool| session.rows.iter().position(found).unwrap();
    assert!(
        index(&|row| *row == restart)
            < index(&|row| matches!(row, Row::Pose(pose) if pose.t >= FOUND)),
        "a replay marks the same state"
    );

    restarted(&mut session, 1);
    let events = session.events(1, FOUND);
    assert_eq!(events[0], ("hold", Some("state3")), "{events:?}");
    assert!(!events.contains(&("reset", Some("state3"))), "{events:?}");
    assert!(session.hosts().is_empty(), "the host stays the same");
    assert_eq!(session.host(), Some(0));
    assert_eq!(
        session.restart_logs(),
        [
            "位置の推定: トラッカー #2 が開始の命令の送り直しから 6.0 秒後に状態 3 になりました。学習を残します。"
        ]
    );
    assert!(commands(&session).is_empty());

    // The result reaches the log at the end of the session at the latest.
    let end = StandbyRestartEnd::Shutdown;
    let at_ms = (FOUND + 8 * S) / 1_000;
    let result = session.tracking.finish_standby_restarts(at_ms, end);
    super::record_runtime_logs(&result, |line| session.logs.push(line.to_string()));
    let lines: Vec<_> = session
        .logs
        .iter()
        .filter(|line| line.contains("開始の命令を"))
        .map(|line| line.split_once('（').unwrap().1)
        .collect();
    assert_eq!(
        lines,
        [
            "B） トラッキングの喪失が続いているため、開始の命令を送り直します（クライアント、1 回目）",
            "B） 開始の命令を送り直した結果です（OpenUT の終了、送信から 8.0 秒、姿勢の最長の途切れ 6.00 秒、途切れた直後の状態 3、自身の p83:0:0 なし、p83:0:11 なし）",
        ]
    );
}

#[test]
fn a_lost_host_is_started_as_the_host_and_shares_its_next_wifi_once() {
    let mut session = physical();
    lost(&mut session, 0);
    assert_eq!(commands(&session), to(0, &["FW2", "ATM21", "pAS_TS0"]));
    let restart = Row::Restart(Restart { t: FOUND, dev: 0 });
    assert_eq!(repeats(&session), [&restart]);

    // No Wi-Fi for a while: nothing is sent, and the host is not started again.
    restarted(&mut session, 0);
    session.frames(FOUND + 8 * S, FOUND + 30 * S, &[(0, LOST), (1, TRACKED)]);
    assert!(commands(&session).is_empty());
    let wifi = |at_us| text(at_us, 0, b"WHtest-network-zz,test-password,5170");
    session.report(wifi(FOUND + 30 * S));
    let sent = commands(&session);
    for slot in [1, 2] {
        let texts: Vec<_> = sent
            .iter()
            .filter(|(to, _)| *to == slot)
            .map(|(_, text)| text.as_str())
            .collect();
        assert_eq!(texts[..3], ["FW2", "WS", "WcFR"]);
        assert_eq!(texts.last(), Some(&"FW1"));
        assert_eq!(texts.len(), 8, "the new information takes four reports");
    }
    assert_eq!(sent.len(), 16);
    session.report(wifi(FOUND + 31 * S));
    assert!(commands(&session).is_empty());
}

#[test]
fn nothing_is_repeated_without_the_setting_or_while_openut_must_not_send() {
    let default = RunConfig::parse("").unwrap().k4.runtime;
    // VIVE Hub controls the dongle from the start, so OpenUT only reads.
    let passive = Session::with(TrackerEvents::with_config(config()), false);
    // The sender was stopped, which happens when VIVE Hub appears or the
    // dongle fails, during the loss.
    let mut stopped = physical();
    stopped.connect(true);
    stopped.frames(4 * S, 6 * S, &SLOTS.map(|slot| (slot, TRACKED)));
    stopped.transport.stop(6_000, &mut stopped.tracking);
    let unset = Session::with(TrackerEvents::trial_with_config(default), true);
    for (name, mut session, connected) in [
        ("unset", unset, false),
        ("passive", passive, false),
        ("stopped", stopped, true),
    ] {
        if !connected {
            session.connect(true);
            session.frames(4 * S, 6 * S, &SLOTS.map(|slot| (slot, TRACKED)));
        }
        session.commands.try_iter().for_each(drop);
        session.transport.take_logs();
        for at_us in (6 * S..1_000 * S).step_by(1_000_000) {
            session.frame(at_us, &SLOTS.map(|slot| (slot, LOST)));
        }
        assert!(commands(&session).is_empty(), "{name}");
        assert!(session.transport.take_logs().is_empty(), "{name}");
        assert!(repeats(&session).is_empty(), "{name}");
        assert!(
            session.logs.iter().all(|line| !line.contains("送り直し")),
            "{name}"
        );
    }
}

#[test]
fn a_shadow_queue_records_no_restart() {
    let mut session = Session::with(TrackerEvents::trial_with_config(config()), false);
    session.connect(true);
    session.frames(4 * S, 6 * S, &SLOTS.map(|slot| (slot, TRACKED)));
    for at_us in (6 * S..900 * S).step_by(1_000_000) {
        session.frame(at_us, &[(0, TRACKED), (1, LOST), (2, TRACKED)]);
    }
    assert!(commands(&session).is_empty());
    assert!(repeats(&session).is_empty());
}

#[test]
fn a_loss_which_setup_causes_starts_counting_when_setup_is_over() {
    let mut session = physical();
    session.connect(true);
    session.frames(4 * S, 6 * S, &SLOTS.map(|slot| (slot, TRACKED)));
    session.commands.try_iter().for_each(drop);
    let client_lost = [(0, TRACKED), (1, LOST), (2, TRACKED)];
    let mut display = TrackingDisplay::new();
    let mut lose = |session: &mut Session, from: u64, to: u64, setup: bool| {
        super::suppress_setup_sync(&mut session.pipeline, &mut display, from / 1_000, setup);
        for at_us in (from..to).step_by(1_000_000) {
            session.frame(at_us, &client_lost);
        }
    };
    lose(&mut session, 6 * S, 100 * S, false);
    lose(&mut session, 100 * S, 1_100 * S, true);
    let released = 1_100 * S;
    lose(&mut session, released, released + 870 * S, false);
    assert!(commands(&session).is_empty());
    lose(&mut session, released + 870 * S, released + 873 * S, false);
    assert_eq!(commands(&session), to(1, &["FW2", "ATM11", "pAS_TS0"]));
}

/// One physical sender with the default pause between two commands.
struct Wire {
    tracking: TrackerEvents,
    transport: K4Transport,
    commands: mpsc::Receiver<(u8, String)>,
    pause_next_check: Arc<AtomicBool>,
    check_reached: mpsc::Receiver<()>,
    resume_check: mpsc::Sender<()>,
}

impl Wire {
    const LOST_MS: u64 = 20_000;
    const DUE_MS: u64 = Self::LOST_MS + 870_000;

    fn new() -> Self {
        let mut tracking = TrackerEvents::trial_with_config(config());
        let pause_next_check = Arc::new(AtomicBool::new(false));
        let worker_pause = Arc::clone(&pause_next_check);
        let (reached, check_reached) = mpsc::channel();
        let (resume_check, resumed) = mpsc::channel();
        let resumed = Mutex::new(resumed);
        let gate = Arc::new(SendGate::with_hook(
            tracking.current(),
            FeatureSet::all(),
            move |point| {
                if point == HookPoint::BeforeCheckLock
                    && worker_pause.swap(false, Ordering::Relaxed)
                {
                    reached.send(()).unwrap();
                    resumed
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap();
                }
            },
        ));
        let (sink, commands) = mpsc::channel();
        let worker = SendWorker::spawn(Arc::clone(&gate), move || Some(Sink(sink))).unwrap();
        let mut transport = K4Transport::with_worker(10, gate, worker, CameraRate::Hz50, *b"FR");
        let initial = tracking.start(0);
        transport.step(0, 1234, &mut tracking, initial);
        let mut wire = Self {
            tracking,
            transport,
            commands,
            pause_next_check,
            check_reached,
            resume_check,
        };
        for slot in SLOTS {
            let mut pair = text(100, slot, b"");
            pair.bytes = vec![0x18, 12, 0, 0, 0, 0, 0, 0xa0 | slot, 0, 0, 0, slot + 1];
            wire.report(100, pair);
            wire.report(110, text(110_000, slot, b"NAZZ"));
        }
        wire.settle(1_200);
        wire.report(
            2_000,
            text(2_000_000, 0, b"WHtest-network-xy,test-password,5170"),
        );
        for slot in SLOTS {
            if slot != 0 {
                wire.report(2_100, text(2_100_000, slot, b"WC1"));
            }
            wire.pose(3_000, slot, TRACKED);
        }
        wire.settle(4_000);
        wire.pose(Self::LOST_MS, 1, LOST);
        wire.settle(Self::LOST_MS);
        wire.pose(Self::DUE_MS, 1, LOST);
        wire.commands.try_iter().for_each(drop);
        wire.transport.take_logs();
        wire
    }

    /// A handoff is asynchronous. Establish physical delivery before changing
    /// the tracker; the worker receipt and remaining commands can still wait.
    fn first_command(&mut self) -> (u8, String) {
        self.tick(Self::DUE_MS + 1);
        let first = self
            .commands
            .recv_timeout(Duration::from_secs(5))
            .expect("first standby restart command did not reach the sink");
        assert_eq!(first, (1, "FW2".to_owned()));
        first
    }

    fn report(&mut self, at_ms: u64, mut report: openut_dongle::record::RawReport) {
        report.mono_us = at_ms * 1_000;
        let events = self.tracking.report(&report);
        self.transport.step(at_ms, 1234, &mut self.tracking, events);
    }

    fn pose(&mut self, at_ms: u64, slot: u8, status: u8) {
        let value = Pose {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        };
        self.report(at_ms, pose(at_ms * 1_000, slot, status, value));
    }

    fn tick(&mut self, at_ms: u64) {
        let events = self.tracking.advance_to(at_ms);
        self.transport.step(at_ms, 1234, &mut self.tracking, events);
    }

    /// Lets the queue run dry while the session clock goes on.
    fn settle(&mut self, mut at_ms: u64) {
        let deadline = Instant::now() + Duration::from_secs(5);
        self.tick(at_ms);
        while self.transport.needs_tick() {
            assert!(Instant::now() < deadline, "synthetic worker stalled");
            std::thread::yield_now();
            at_ms += 1;
            self.tick(at_ms);
        }
    }

    fn repeats(&mut self) -> Vec<(CommandId, LogAction)> {
        self.transport
            .take_logs()
            .iter()
            .inspect(|line| assert_eq!(line.reason, Some(SendReason::StandbyRestart)))
            .map(|line| (line.id, line.action))
            .collect()
    }
}

#[test]
fn queued_commands_are_dropped_once_tracking_returns_or_the_tracker_leaves() {
    let mut wire = Wire::new();
    let first = wire.first_command();
    wire.settle(Wire::DUE_MS + 2);
    let ids = [CommandId::Tc09, CommandId::Tc02, CommandId::Tc10];
    assert_eq!(wire.repeats(), ids.map(|id| (id, LogAction::Sent)));
    let sent: Vec<_> = std::iter::once(first)
        .chain(wire.commands.try_iter())
        .collect();
    assert_eq!(sent, to(1, &["FW2", "ATM11", "pAS_TS0"]));

    for (tracked, reason) in [
        (true, DropReason::LossEnded),
        (false, DropReason::Disconnected),
    ] {
        let mut wire = Wire::new();
        let first = wire.first_command();
        if tracked {
            wire.pose(Wire::DUE_MS + 2, 1, TRACKED);
        } else {
            let mut pair = text(0, 1, b"");
            pair.bytes = vec![0x18, 12, 0, 0, 0, 1, 0, 0xa1, 0, 0, 0, 2];
            wire.report(Wire::DUE_MS + 2, pair);
        }
        wire.settle(Wire::DUE_MS + 3);
        let logs = wire.repeats();
        assert!(
            logs.contains(&(CommandId::Tc09, LogAction::Sent)),
            "{logs:?}"
        );
        let dropped = |id| {
            logs.iter().any(|(found, action)| {
                *found == id
                    && matches!(action, LogAction::Dropped { reason: found, .. } if *found == reason)
            })
        };
        assert!(
            dropped(CommandId::Tc02) && dropped(CommandId::Tc10),
            "{logs:?}"
        );
        let sent: Vec<_> = std::iter::once(first)
            .chain(wire.commands.try_iter())
            .collect();
        assert_eq!(sent, to(1, &["FW2"]), "{reason:?}");
    }
}

#[test]
fn a_disconnect_before_the_worker_check_drops_the_first_command_as_well() {
    let mut wire = Wire::new();
    wire.pause_next_check.store(true, Ordering::Relaxed);
    wire.tick(Wire::DUE_MS + 1);
    wire.check_reached
        .recv_timeout(Duration::from_secs(5))
        .unwrap();

    // The command was handed over but has not passed its final validity check.
    let mut pair = text(0, 1, b"");
    pair.bytes = vec![0x18, 12, 0, 0, 0, 1, 0, 0xa1, 0, 0, 0, 2];
    wire.report(Wire::DUE_MS + 2, pair);
    wire.resume_check.send(()).unwrap();
    wire.settle(Wire::DUE_MS + 3);

    assert!(wire.commands.try_iter().next().is_none());
    let expected = [
        (CommandId::Tc09, CheckSite::Worker),
        (CommandId::Tc02, CheckSite::Queue),
        (CommandId::Tc10, CheckSite::Queue),
    ]
    .map(|(id, site)| {
        (
            id,
            LogAction::Dropped {
                reason: DropReason::Disconnected,
                site,
            },
        )
    });
    assert_eq!(wire.repeats(), expected);
}
