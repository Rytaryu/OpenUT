//! RC-3 raw-report acceptance through the shared physical worker and both send gates.

use super::*;

use openut_runtime::wake::DepartureSkip;
use openut_runtime::{DropReason, SendOutcome, SendSeq};

use crate::run::k4::SetupSender;
use openut_runtime::setup::SetupSend;

fn disconnected(at_ms: u64, slot: u8) -> RawReport {
    let mut report = connection(at_ms, slot);
    report.bytes[5] = 1;
    report
}

fn initialize_three(replay: &mut Replay) {
    replay.tick(3_000);
    replay.feed(statuses(3_001, empty()));
    for (offset, slot) in [0, 1, 4].into_iter().enumerate() {
        let at_ms = 4_000 + offset as u64 * 30;
        replay.feed(connection(at_ms, slot));
        replay.feed(text(
            at_ms + 1,
            slot,
            format!("NADSsynthetic-reconnect-{}", 1001 + u16::from(slot)).as_bytes(),
        ));
        replay.feed(text(at_ms + 2, slot, b"NAZZ"));
    }
    replay.tick(5_100);
    // Only synthetic values enter the private wire fixture.
    replay.feed(text(5_101, 0, b"WHtest-network-xy,test-password,5170"));
    for (at, slot) in [(5_102, 1), (5_103, 4)] {
        replay.feed(text(at, slot, b"WS"));
    }
    for (at, slot) in [(5_112, 1), (5_113, 4)] {
        replay.feed(text(at, slot, b"WC1"));
    }
    for (at, slot) in [(5_122, 1), (5_123, 4)] {
        replay.feed(pose(at, slot));
    }
    assert!(replay.tracking.current().connections[0].is_some());
    assert!(replay.tracking.current().connections[1].is_some());
    assert!(replay.tracking.current().connections[4].is_some());
    replay.transport.take_logs();
    replay.transport.take_wake_logs();
    replay.reports.lock().unwrap().clear();
}

fn group() -> Replay {
    let mut replay = Replay::new(
        openut_command::FeatureSet::all(),
        0,
        0,
        WakeConfig::default(),
    );
    initialize_three(&mut replay);
    replay
}

fn sent_ids(replay: &mut Replay) -> Vec<CommandId> {
    replay
        .transport
        .take_logs()
        .into_iter()
        .filter_map(|line| (line.action == LogAction::Sent).then_some(line.id))
        .collect()
}

fn tracker_text(report: &[u8]) -> &[u8] {
    let end = 12 + usize::from(report[11]);
    &report[12..end]
}

#[test]
fn power_off_and_reset_notices_poke_the_host_before_the_replacement_tracker_commands() {
    for notice in [b"APF".as_slice(), b"APR".as_slice()] {
        let mut replay = group();
        replay.feed(text(12_000, 0, notice));
        assert_eq!(
            sent_ids(&mut replay),
            [
                CommandId::Dc03p,
                CommandId::Tc09,
                CommandId::Tc02,
                CommandId::Tc10
            ]
        );
        let frames = replay.frames();
        assert_eq!(frames.len(), 4);
        assert_mask(&frames[0], [true, false, false, false, false]);
        for (frame, expected) in frames[1..]
            .iter()
            .zip([b"FW2".as_slice(), b"ATM21", b"pAS_TS0"])
        {
            assert_eq!(
                frame[4] & 0x0f,
                1,
                "the remaining tracking client becomes host"
            );
            assert_eq!(tracker_text(frame), expected);
        }
        assert!(replay.tracking.current().departing[0]);
        assert!(
            replay
                .transport
                .take_wake_logs()
                .contains(&WakeLog::DepartureWoke(Slot::new(0).unwrap()))
        );
        replay.feed(text(12_001, 0, notice));
        assert!(
            sent_ids(&mut replay).is_empty(),
            "a repeated notice never repeats DC-03p"
        );
        assert_eq!(replay.frames().len(), 4);
    }
}

#[test]
fn client_notice_fast_cut_and_recorded_connecting_reply_rewake_only_that_slot() {
    let mut replay = group();
    replay.feed(text(12_035, 4, b"APF"));
    assert_eq!(sent_ids(&mut replay), [CommandId::Dc03p]);
    assert_mask(&replay.frames()[0], [false, false, false, false, true]);
    replay.feed(disconnected(12_043, 4));
    assert!(replay.tracking.current().connections[4].is_none());
    assert!(sent_ids(&mut replay).is_empty());
    replay.tick(13_042);
    assert!(sent_ids(&mut replay).is_empty());
    replay.tick(13_043);
    assert_eq!(sent_ids(&mut replay), [CommandId::Dc04w]);
    let mut reply = empty();
    for slot in [0, 1] {
        reply[slot].status = 8;
        reply[slot].flags = 0x32;
    }
    reply[4].status = 5;
    reply[4].flags = 0x0a;
    replay.feed(statuses(13_044, reply));
    assert_eq!(sent_ids(&mut replay), [CommandId::Dc03w]);
    let frames = replay.frames();
    assert_eq!(frames.len(), 3);
    assert_mask(&frames[2], [false, false, false, false, true]);
    assert!(
        replay
            .transport
            .take_wake_logs()
            .contains(&WakeLog::Rewoke([false, false, false, false, true]))
    );
}

#[test]
fn power_exit_stage_suppresses_the_notice_poke_without_changing_the_power_flow() {
    let mut replay = group();
    replay.transport.begin_power_exit();
    replay.feed(text(12_035, 4, b"APF"));
    replay.feed(disconnected(12_043, 4));
    replay.tick(30_000);
    assert!(sent_ids(&mut replay).is_empty());
    assert!(replay.frames().is_empty());
    assert!(
        replay
            .transport
            .take_wake_logs()
            .contains(&WakeLog::DepartureSkipped {
                slot: Slot::new(4).unwrap(),
                reason: DepartureSkip::PowerExit,
            })
    );
}

struct SetupPause(bool);
impl SetupSender for SetupPause {
    fn blocks_rewake(&self) -> bool {
        self.0
    }
    fn take_sends(&mut self) -> Vec<SetupSend> {
        Vec::new()
    }
    fn is_current(&self, _: SetupSend) -> bool {
        false
    }
    fn assemble(
        &self,
        _: SetupSend,
        _: &TrackerEvents,
        _: [u8; 2],
    ) -> Result<Vec<Report>, DropReason> {
        Err(DropReason::Stopped)
    }
    fn outcome(&mut self, _: u64, _: SendSeq, _: SendOutcome) {}
}

fn settle_setup(replay: &mut Replay, setup: &mut SetupPause, at_ms: u64, output: Vec<Output>) {
    replay.set_clock(at_ms);
    replay.transport.observe_wake_capture(at_ms * 1_000);
    replay
        .transport
        .step_with_setup(at_ms, 1234, &mut replay.tracking, output, setup);
    let deadline = Instant::now() + WAIT;
    while replay.transport.in_flight.is_some() {
        assert!(Instant::now() < deadline);
        replay.transport.observe_wake_capture(at_ms * 1_000);
        replay
            .transport
            .step_with_setup(at_ms, 1234, &mut replay.tracking, Vec::new(), setup);
        thread::yield_now();
    }
}

#[test]
fn active_setup_skips_the_notice_poke_and_defers_cut_rewake_until_setup_finishes() {
    let mut replay = group();
    let mut setup = SetupPause(true);
    let output = replay.tracking.report(&text(12_035, 4, b"APR"));
    settle_setup(&mut replay, &mut setup, 12_035, output);
    assert!(sent_ids(&mut replay).is_empty());
    let output = replay.tracking.report(&disconnected(12_043, 4));
    settle_setup(&mut replay, &mut setup, 12_043, output);
    settle_setup(&mut replay, &mut setup, 20_000, Vec::new());
    assert!(sent_ids(&mut replay).is_empty());
    assert!(
        replay
            .transport
            .take_wake_logs()
            .contains(&WakeLog::DepartureSkipped {
                slot: Slot::new(4).unwrap(),
                reason: DepartureSkip::Paused,
            })
    );
    setup.0 = false;
    settle_setup(&mut replay, &mut setup, 21_000, Vec::new());
    settle_setup(&mut replay, &mut setup, 21_999, Vec::new());
    assert!(sent_ids(&mut replay).is_empty());
    settle_setup(&mut replay, &mut setup, 22_000, Vec::new());
    assert_eq!(sent_ids(&mut replay), [CommandId::Dc04w]);
}

#[test]
fn rewake_opt_out_skips_notice_and_cut_commands_while_startup_still_works() {
    let mut replay = Replay::new(
        openut_command::FeatureSet::all(),
        0,
        0,
        WakeConfig::default(),
    );
    replay.transport = replay.transport.with_rewake(false);
    initialize_three(&mut replay);
    assert_eq!(replay.queries.load(Ordering::Relaxed), 1);
    replay.feed(text(12_035, 4, b"APF"));
    replay.feed(disconnected(12_043, 4));
    replay.tick(30_000);
    assert!(sent_ids(&mut replay).is_empty());
    assert!(replay.frames().is_empty());
    assert!(
        replay
            .transport
            .take_wake_logs()
            .contains(&WakeLog::DepartureSkipped {
                slot: Slot::new(4).unwrap(),
                reason: DepartureSkip::Disabled,
            })
    );
}

#[test]
fn pairing_closing_skips_notice_and_cut_rewake_waits_for_the_close_receipt() {
    let mut replay = group();
    let mut live = empty();
    for slot in [0, 1, 4] {
        live[slot].status = 8;
        live[slot].flags = 0x32;
    }
    replay.replies.lock().unwrap().push_back(Some(live));
    let output = replay
        .tracking
        .pairing_action(6_000, PairingAction::Open, Ok(()));
    replay.settle(6_000, output);
    assert_eq!(replay.tracking.pairing_view().state, PairingState::Open);
    replay.transport.take_logs();
    replay.reports.lock().unwrap().clear();

    let read = replay.block_next_query_read();
    let output = replay
        .tracking
        .pairing_action(7_000, PairingAction::Close, Ok(()));
    replay.step(7_000, output);
    read.wait_until_reading();
    assert_eq!(replay.tracking.pairing_view().state, PairingState::Closing);
    let output = replay.tracking.report(&text(7_035, 4, b"APF"));
    replay.step(7_035, output);
    let output = replay.tracking.report(&disconnected(7_043, 4));
    replay.step(7_043, output);
    replay.step(8_500, Vec::new());
    assert_eq!(
        replay.frames().len(),
        1,
        "only K5's blocked closing query was sent"
    );
    assert!(
        replay
            .transport
            .take_wake_logs()
            .contains(&WakeLog::DepartureSkipped {
                slot: Slot::new(4).unwrap(),
                reason: DepartureSkip::Paused,
            })
    );

    read.complete(9_000, Some(live));
    replay.settle_with_capture(9_000, Vec::new(), Some(9_000_000));
    assert_eq!(replay.tracking.pairing_view().state, PairingState::Closed);
    assert!(
        sent_ids(&mut replay)
            .iter()
            .all(|id| matches!(id, CommandId::Dc04 | CommandId::Dc03c))
    );
    replay.tick(9_999);
    assert!(sent_ids(&mut replay).is_empty());
    replay.tick(10_000);
    assert_eq!(sent_ids(&mut replay), [CommandId::Dc04w]);
}

#[test]
fn worker_recheck_rejects_departure_after_a_new_connection_even_if_it_has_cut_again() {
    use std::sync::atomic::AtomicBool;
    for cut_new_connection in [false, true] {
        let armed = Arc::new(AtomicBool::new(false));
        let worker_armed = Arc::clone(&armed);
        let (paused, reached) = mpsc::channel();
        let (resume, resumed) = mpsc::channel();
        let resumed = Mutex::new(resumed);
        let gate = Arc::new(SendGate::with_hook(
            Default::default(),
            openut_command::FeatureSet::all(),
            move |point| {
                if point == HookPoint::BeforeCheckLock
                    && worker_armed.swap(false, Ordering::Relaxed)
                {
                    paused.send(()).unwrap();
                    resumed.lock().unwrap().recv_timeout(WAIT).unwrap();
                }
            },
        ));
        let mut replay = Replay::with_gate(0, 0, WakeConfig::default(), gate);
        initialize_three(&mut replay);
        armed.store(true, Ordering::Relaxed);
        let output = replay.tracking.report(&text(12_000, 4, b"APF"));
        replay.step(12_000, output);
        reached.recv_timeout(WAIT).unwrap();
        let output = replay.tracking.report(&connection(12_001, 4));
        replay.step(12_001, output);
        if cut_new_connection {
            let output = replay.tracking.report(&disconnected(12_002, 4));
            replay.step(12_002, output);
        }
        resume.send(()).unwrap();
        replay.settle(12_003, Vec::new());
        assert!(replay.frames().is_empty());
        let logs = replay.transport.take_logs();
        assert!(
            logs.iter().any(|line| line.id == CommandId::Dc03p
                && matches!(
                    line.action,
                    LogAction::Dropped {
                        site: CheckSite::Worker,
                        reason: DropReason::Disconnected
                    }
                )),
            "the last connection generation must reject an old departure after a second cut"
        );
    }
}

#[test]
fn assembly_recheck_rejects_departure_after_new_connection_and_a_second_cut() {
    let mut replay = Replay::new(
        openut_command::FeatureSet::all(),
        100,
        0,
        WakeConfig::default(),
    );
    initialize_three(&mut replay);
    for at in (5_200..=10_000).step_by(100) {
        replay.tick(at);
    }
    replay.transport.take_logs();
    replay.reports.lock().unwrap().clear();
    // A client Wi-Fi response occupies the shared queue and starts its 100 ms gap.
    replay.feed(text(11_950, 1, b"WS"));
    replay.feed(text(12_000, 4, b"APF"));
    replay.feed(connection(12_001, 4));
    replay.feed(disconnected(12_002, 4));
    for at in (12_050..=12_650).step_by(100) {
        replay.tick(at);
    }
    assert!(!replay.frames().iter().any(|frame| frame[0] == 0x1d));
    let logs = replay.transport.take_logs();
    assert!(
        logs.iter().any(|line| line.id == CommandId::Dc03p
            && matches!(
                line.action,
                LogAction::Dropped {
                    site: CheckSite::Queue,
                    reason: DropReason::Disconnected | DropReason::SlotChanged
                }
            )),
        "logs={logs:?}"
    );
}
