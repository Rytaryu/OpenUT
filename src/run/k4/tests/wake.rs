//! Startup wake through the real decoder, shared queue, worker, and final send gate.

mod reconnect;

#[path = "wake_view.rs"]
mod view;

#[path = "wake_refresh.rs"]
mod refresh;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use openut_command::{CameraRate, CommandId, Report};
use openut_dongle::decode::SlotStatus;
use openut_dongle::record::RawReport;
use openut_runtime::pairing::{PairingAction, PairingState};
use openut_runtime::wake::{WakeConfig, WakeLog};
use openut_runtime::{Output, Slot};

use crate::dongle_send::gate::HookPoint;
use crate::dongle_send::queue::{CheckSite, LogAction};
use crate::dongle_send::{FeatureSink, SendGate, SendWorker};
use crate::run::display::input::TrackerEvents;
use crate::run::send_safety::{SafetyReason, SendSafety};

use super::{K4Transport, START_IDS};

const WAIT: Duration = Duration::from_secs(5);
const PRIVATE_SERIAL: &str = "synthetic-wake-private-1001";

type Slots = [SlotStatus; Slot::COUNT];

fn p0() -> [SlotStatus; Slot::COUNT] {
    std::array::from_fn(|index| SlotStatus {
        status: if (1..=3).contains(&index) { 8 } else { 3 },
        timeout_ms: 0,
        flags: if (1..=3).contains(&index) { 0x33 } else { 0x01 },
    })
}

fn empty() -> [SlotStatus; Slot::COUNT] {
    [SlotStatus {
        status: 3,
        timeout_ms: 0,
        flags: 1,
    }; Slot::COUNT]
}

struct FakeDongle {
    reports: Arc<Mutex<Vec<Vec<u8>>>>,
    replies: Arc<Mutex<VecDeque<Option<Slots>>>>,
    queries: Arc<AtomicUsize>,
    clock_us: Arc<AtomicU64>,
    blocked_read: Arc<Mutex<Option<BlockedRead>>>,
}

struct BlockedRead {
    entered: mpsc::Sender<()>,
    release: mpsc::Receiver<(u64, Option<Slots>)>,
}

struct QueryRead {
    entered: mpsc::Receiver<()>,
    release: mpsc::Sender<(u64, Option<Slots>)>,
}

impl QueryRead {
    fn wait_until_reading(&self) {
        self.entered.recv_timeout(WAIT).unwrap();
    }

    fn complete(self, at_ms: u64, reply: Option<Slots>) {
        self.complete_us(at_ms * 1_000, reply);
    }

    fn complete_us(self, at_us: u64, reply: Option<Slots>) {
        self.release.send((at_us, reply)).unwrap();
    }
}

impl FeatureSink for FakeDongle {
    fn send(&mut self, report: &Report) -> bool {
        self.reports
            .lock()
            .unwrap()
            .push(report.as_bytes_for_transport().to_vec());
        true
    }

    fn pairing_slots(&mut self) -> Option<Slots> {
        self.queries.fetch_add(1, Ordering::Relaxed);
        let blocked_read = self.blocked_read.lock().unwrap().take();
        if let Some(read) = blocked_read {
            read.entered.send(()).unwrap();
            let (received_us, reply) = read.release.recv_timeout(WAIT).unwrap();
            self.clock_us.store(received_us, Ordering::Relaxed);
            return reply;
        }
        self.replies.lock().unwrap().pop_front().flatten()
    }
}

struct Replay {
    tracking: TrackerEvents,
    transport: K4Transport,
    gate: Arc<SendGate>,
    reports: Arc<Mutex<Vec<Vec<u8>>>>,
    replies: Arc<Mutex<VecDeque<Option<Slots>>>>,
    queries: Arc<AtomicUsize>,
    clock_us: Arc<AtomicU64>,
    blocked_read: Arc<Mutex<Option<BlockedRead>>>,
}

impl Replay {
    fn new(
        features: openut_command::FeatureSet,
        gap_ms: u64,
        opened_ms: u64,
        config: WakeConfig,
    ) -> Self {
        Self::with_gate(
            gap_ms,
            opened_ms,
            config,
            Arc::new(SendGate::with_features(Default::default(), features)),
        )
    }

    fn with_gate(gap_ms: u64, opened_ms: u64, config: WakeConfig, gate: Arc<SendGate>) -> Self {
        let mut tracking = TrackerEvents::trial();
        tracking.enable_pairing();
        tracking.start(opened_ms);
        tracking.set_pairing_allowed(opened_ms, Ok(()));
        let reports = Arc::new(Mutex::new(Vec::new()));
        let replies = Arc::new(Mutex::new(VecDeque::new()));
        let queries = Arc::new(AtomicUsize::new(0));
        let clock_us = Arc::new(AtomicU64::new(opened_ms * 1_000));
        let blocked_read = Arc::new(Mutex::new(None));
        let worker_reports = Arc::clone(&reports);
        let worker_replies = Arc::clone(&replies);
        let worker_queries = Arc::clone(&queries);
        let worker_read = Arc::clone(&blocked_read);
        let worker_clock = Arc::clone(&clock_us);
        let sink_clock = Arc::clone(&clock_us);
        let worker = SendWorker::spawn_with_clock(
            Arc::clone(&gate),
            move || worker_clock.load(Ordering::Relaxed),
            move || {
                Some(FakeDongle {
                    reports: worker_reports,
                    replies: worker_replies,
                    queries: worker_queries,
                    clock_us: sink_clock,
                    blocked_read: worker_read,
                })
            },
        )
        .unwrap();
        Self {
            transport: K4Transport::with_worker(
                gap_ms,
                Arc::clone(&gate),
                worker,
                CameraRate::Hz50,
                *b"FR",
            )
            .with_wake(opened_ms, config),
            tracking,
            gate,
            reports,
            replies,
            queries,
            clock_us,
            blocked_read,
        }
    }

    fn block_next_query_read(&self) -> QueryRead {
        let (entered, reading) = mpsc::channel();
        let (complete, release) = mpsc::channel();
        assert!(
            self.blocked_read
                .lock()
                .unwrap()
                .replace(BlockedRead { entered, release })
                .is_none()
        );
        QueryRead {
            entered: reading,
            release: complete,
        }
    }

    fn set_clock(&self, at_ms: u64) {
        self.clock_us.store(at_ms * 1_000, Ordering::Relaxed);
    }

    fn step(&mut self, at_ms: u64, output: Vec<Output>) {
        self.set_clock(at_ms);
        self.transport.step(at_ms, 1234, &mut self.tracking, output);
    }

    fn settle(&mut self, at_ms: u64, output: Vec<Output>) {
        self.set_clock(at_ms);
        self.settle_with_capture(at_ms, output, Some(at_ms * 1_000));
    }

    fn step_with_capture(&mut self, at_ms: u64, output: Vec<Output>, captured_us: Option<u64>) {
        self.transport
            .step_with_capture(at_ms, 1234, &mut self.tracking, output, captured_us);
    }

    fn settle_with_capture(&mut self, at_ms: u64, output: Vec<Output>, captured_us: Option<u64>) {
        self.step_with_capture(at_ms, output, captured_us);
        let deadline = Instant::now() + WAIT;
        // A future queued send is intentionally left pending; only finish the current handoff.
        while self.transport.in_flight.is_some() {
            assert!(Instant::now() < deadline, "synthetic wake writer stalled");
            self.step_with_capture(at_ms, Vec::new(), captured_us);
            thread::yield_now();
        }
    }

    fn tick(&mut self, at_ms: u64) {
        let output = self.tracking.advance_to(at_ms);
        self.settle(at_ms, output);
    }

    fn feed(&mut self, report: RawReport) {
        let at_ms = report.mono_us / 1_000;
        let output = self.tracking.report(&report);
        self.settle(at_ms, output);
    }

    fn frames(&self) -> Vec<Vec<u8>> {
        self.reports.lock().unwrap().clone()
    }
}

fn raw(at_ms: u64, bytes: Vec<u8>) -> RawReport {
    RawReport {
        mono_us: at_ms * 1_000,
        wall_ms: i64::try_from(at_ms).unwrap(),
        bytes,
    }
}

fn statuses(at_ms: u64, slots: [SlotStatus; Slot::COUNT]) -> RawReport {
    let mut bytes = vec![0x1e, 29, 0, 0, 0, 0, 0, 0, 0];
    for slot in slots {
        bytes.push(slot.status);
        bytes.extend(slot.timeout_ms.to_le_bytes());
        bytes.push(slot.flags);
    }
    raw(at_ms, bytes)
}

fn connection(at_ms: u64, slot: u8) -> RawReport {
    raw(
        at_ms,
        vec![
            0x18,
            12,
            0,
            0,
            0,
            0,
            0,
            0xa0 | slot,
            0xc1,
            0xd2,
            0xe3,
            slot + 1,
        ],
    )
}

fn data(at_ms: u64, slot: u8, kind: u8, payload: &[u8]) -> RawReport {
    let mut bytes = vec![
        0x28,
        0,
        0,
        0,
        0xa0 | slot,
        0xc1,
        0xd2,
        0xe3,
        slot + 1,
        kind,
        1,
        u8::try_from(payload.len()).unwrap(),
    ];
    bytes.extend(payload);
    raw(at_ms, bytes)
}

fn text(at_ms: u64, slot: u8, payload: &[u8]) -> RawReport {
    data(at_ms, slot, 1, payload)
}

fn pose(at_ms: u64, slot: u8) -> RawReport {
    let mut payload = [0; 37];
    payload[0] = 1;
    payload[20..22].copy_from_slice(&0x3c00_u16.to_le_bytes());
    payload[36] = 2;
    data(at_ms, slot, 0x10, &payload)
}

fn assert_mask(report: &[u8], selected: [bool; Slot::COUNT]) {
    let mut expected = [0; 64];
    expected[..4].copy_from_slice(&[0x1d, 9, 2, 1]);
    for (field, selected) in expected[4..9].iter_mut().zip(selected) {
        *field = u8::from(selected);
    }
    assert_eq!(report, expected);
}

const RECORDED: [bool; Slot::COUNT] = [false, true, true, true, false];

fn last_slot_recorded() -> Slots {
    let mut slots = empty();
    slots[4].flags = 2;
    slots
}

fn assert_wake_result(replay: &mut Replay, should_wake: bool) {
    let frames = replay.frames();
    assert_eq!(frames.len(), if should_wake { 2 } else { 1 });
    assert_eq!(&frames[0][..2], &[0x1e, 1]);
    let logs = replay.transport.take_wake_logs();
    if should_wake {
        assert_mask(&frames[1], RECORDED);
        assert_eq!(logs, [WakeLog::Woke(RECORDED)]);
    } else {
        assert_eq!(logs, [WakeLog::ReplyTimedOut]);
    }
}

#[test]
fn synchronous_reply_deadline_uses_send_and_receive_times_even_when_main_is_late() {
    for (received_us, handled_ms, should_wake) in [
        (3_999_000, 3_999, true),
        (4_000_000, 4_000, true),
        (4_000_001, 4_001, false),
        (4_001_000, 4_001, false),
        (5_001_000, 5_001, false),
        (3_999_000, 5_001, true),
    ] {
        let mut replay = Replay::new(
            openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
            0,
            0,
            WakeConfig::default(),
        );
        let read = replay.block_next_query_read();
        replay.step(3_000, Vec::new());
        read.wait_until_reading();
        read.complete_us(received_us, Some(p0()));
        replay.settle_with_capture(handled_ms, Vec::new(), Some(handled_ms * 1_000));
        assert_wake_result(&mut replay, should_wake);
    }
}

#[test]
fn first_reader_reply_after_send_survives_until_query_completion() {
    for synchronous in [None, Some(last_slot_recorded())] {
        let mut replay = Replay::new(
            openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
            0,
            0,
            WakeConfig::default(),
        );
        let read = replay.block_next_query_read();
        replay.step(3_000, Vec::new());
        read.wait_until_reading();

        let mut before_send = statuses(3_000, empty());
        before_send.mono_us -= 1;
        for report in [
            before_send,
            statuses(3_001, p0()),
            statuses(3_002, last_slot_recorded()),
        ] {
            let output = replay.tracking.report(&report);
            replay.step_with_capture(3_003, output, Some(report.mono_us));
        }
        read.complete(3_500, synchronous);
        replay.settle_with_capture(3_500, Vec::new(), Some(3_500_000));
        assert_wake_result(&mut replay, true);
    }
}

#[test]
fn reader_reports_outside_the_window_cannot_authorize_wake_while_read_is_blocked() {
    let mut replay = Replay::new(
        openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
        0,
        0,
        WakeConfig::default(),
    );
    let read = replay.block_next_query_read();
    replay.step(3_000, Vec::new());
    read.wait_until_reading();

    let mut before_send = statuses(3_000, p0());
    before_send.mono_us -= 1;
    for report in [before_send, statuses(4_001, p0())] {
        let output = replay.tracking.report(&report);
        replay.step_with_capture(4_002, output, Some(report.mono_us));
    }
    read.complete(5_001, None);
    replay.settle_with_capture(5_001, Vec::new(), Some(5_001_000));
    assert_wake_result(&mut replay, false);
}

#[test]
fn worker_result_cannot_overtake_an_earlier_report_in_the_reader_queue() {
    let mut replay = Replay::new(
        openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
        0,
        0,
        WakeConfig::default(),
    );
    let read = replay.block_next_query_read();
    replay.step(3_000, Vec::new());
    read.wait_until_reading();
    read.complete(3_500, Some(last_slot_recorded()));

    // Main has the worker receipt, but the reader queue has only been
    // consumed through 3000 ms. An earlier response may still be pending.
    replay.settle_with_capture(5_001, Vec::new(), Some(3_000_000));
    assert_eq!(replay.frames().len(), 1);
    assert!(replay.transport.take_wake_logs().is_empty());

    let report = statuses(3_001, p0());
    let output = replay.tracking.report(&report);
    replay.settle_with_capture(5_002, output, Some(report.mono_us));
    assert_wake_result(&mut replay, true);
}

#[test]
fn time_queued_at_the_worker_gate_does_not_use_up_the_reply_window() {
    let (paused, reached) = mpsc::channel();
    let (resume, resumed) = mpsc::channel();
    let resumed = Mutex::new(Some(resumed));
    let gate = Arc::new(SendGate::with_hook(
        Default::default(),
        openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
        move |point| {
            if point == HookPoint::BeforeCheckLock
                && let Some(resumed) = resumed.lock().unwrap().take()
            {
                paused.send(()).unwrap();
                resumed.recv_timeout(WAIT).unwrap();
            }
        },
    ));
    let mut replay = Replay::with_gate(0, 0, WakeConfig::default(), gate);
    let read = replay.block_next_query_read();
    replay.step(3_000, Vec::new());
    reached.recv_timeout(WAIT).unwrap();
    replay.step_with_capture(4_501, Vec::new(), Some(4_501_000));
    assert!(replay.frames().is_empty());
    assert!(replay.transport.take_wake_logs().is_empty());

    replay.set_clock(5_000);
    resume.send(()).unwrap();
    read.wait_until_reading();
    read.complete(5_999, Some(p0()));
    replay.settle_with_capture(6_001, Vec::new(), Some(6_001_000));
    assert_wake_result(&mut replay, true);
}

#[test]
fn every_tracking_feature_subset_wakes_once_at_startup_then_uses_the_existing_tracking_flow() {
    for features in [
        openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
        openut_command::FeatureSet::all().restricted_to(&[
            openut_command::Operation::Tracking,
            openut_command::Operation::Pairing,
        ]),
        openut_command::FeatureSet::all().restricted_to(&[
            openut_command::Operation::Tracking,
            openut_command::Operation::Setup,
        ]),
        openut_command::FeatureSet::all().restricted_to(&[
            openut_command::Operation::Tracking,
            openut_command::Operation::Power,
        ]),
        openut_command::FeatureSet::all(),
    ] {
        let mut replay = Replay::new(features, 0, 20_000, WakeConfig::default());
        replay.feed(statuses(20_500, empty()));
        replay.tick(22_999);
        assert!(replay.frames().is_empty());
        replay.tick(23_000);
        assert_eq!(replay.frames().len(), 1);
        assert_eq!(&replay.frames()[0][..2], &[0x1e, 1]);
        // Processing an older capture after the write receipt cannot turn it
        // into a reply to the startup query.
        replay.feed(statuses(22_999, p0()));
        assert_eq!(replay.frames().len(), 1);
        replay.feed(statuses(23_001, p0()));
        let frames = replay.frames();
        assert_eq!(frames.len(), 2);
        assert_mask(&frames[1], [false, true, true, true, false]);
        let logs = replay.transport.take_logs();
        assert_eq!(
            logs.iter().map(|line| line.id).collect::<Vec<_>>(),
            [CommandId::Dc04w, CommandId::Dc03w]
        );
        assert!(logs.iter().all(|line| line.action == LogAction::Sent));
        assert!(
            replay
                .transport
                .take_wake_logs()
                .contains(&WakeLog::Woke([false, true, true, true, false]))
        );

        replay.feed(connection(23_100, 2));
        replay.feed(text(23_101, 2, format!("NADS{PRIVATE_SERIAL}").as_bytes()));
        replay.feed(text(23_102, 2, b"NAZZ"));
        replay.tick(24_103);
        let logs = replay.transport.take_logs();
        assert_eq!(
            logs.iter().map(|line| line.id).collect::<Vec<_>>(),
            START_IDS
                .into_iter()
                .chain([CommandId::Dc04w])
                .collect::<Vec<_>>()
        );
        assert_eq!(replay.frames().len(), 3 + START_IDS.len());
        replay.feed(statuses(24_200, p0()));
        replay.tick(24_201);
        assert!(replay.transport.take_logs().is_empty());
        assert_eq!(replay.queries.load(Ordering::Relaxed), 2);
    }
}

#[test]
fn default_desktop_start_exposes_pairing_and_setup_and_wakes_recorded_trackers() {
    let options = crate::run::prepare_options(crate::run::RunOptions {
        integrated: true,
        ..Default::default()
    });
    let features = crate::run::enabled_features(&options);
    let controls = crate::run::operation_scope(features);
    assert!(controls.pairing && controls.setup && controls.power);
    let mut replay = Replay::new(features, 0, 20_000, WakeConfig::default());
    replay.feed(statuses(20_500, empty()));
    replay.tick(23_000);
    replay.feed(statuses(23_001, p0()));
    assert_wake_result(&mut replay, true);
}

#[test]
fn watching_live_pose_or_text_preserves_connections_and_only_wakes_missing_slots_privately() {
    for live in [vec![1, 3], vec![1, 2, 3]] {
        let mut replay = Replay::new(
            openut_command::FeatureSet::all(),
            0,
            0,
            WakeConfig::default(),
        );
        for (offset, slot) in live.iter().copied().enumerate() {
            replay.feed(pose(1_000 + offset as u64 * 10, slot));
            replay.feed(text(
                1_001 + offset as u64 * 10,
                slot,
                format!("NADS{PRIVATE_SERIAL}").as_bytes(),
            ));
        }
        let connections = replay.tracking.current().connections;
        assert!(replay.tracking.has_attached());
        replay.tick(3_000);
        replay.feed(statuses(3_001, p0()));
        let frames = replay.frames();
        let wake_logs = replay.transport.take_wake_logs();
        if live.len() == 2 {
            assert_eq!(frames.len(), 2);
            assert_mask(&frames[1], [false, false, true, false, false]);
            assert!(wake_logs.contains(&WakeLog::Woke([false, false, true, false, false])));
        } else {
            assert_eq!(frames.len(), 1);
            assert!(wake_logs.contains(&WakeLog::NoTargets));
        }
        assert_eq!(replay.tracking.current().connections, connections);
        let lines = replay
            .transport
            .take_logs()
            .into_iter()
            .map(|line| line.to_string())
            .chain(wake_logs.into_iter().map(|line| line.to_string()))
            .collect::<Vec<_>>();
        for line in lines {
            for private in [
                PRIVATE_SERIAL,
                "a1c1d2e302",
                "a1:c1:d2:e3:02",
                "a3c1d2e304",
                "a3:c1:d2:e3:04",
            ] {
                assert!(
                    !line.contains(private),
                    "private field reached a shared log"
                );
            }
        }
    }
}

#[test]
fn missing_reply_disabled_config_and_shadow_mode_cannot_send_or_retry_a_wake() {
    let mut replay = Replay::new(
        openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
        0,
        0,
        WakeConfig::default(),
    );
    replay.tick(3_000);
    replay.tick(4_001);
    assert!(
        replay
            .transport
            .take_wake_logs()
            .contains(&WakeLog::ReplyTimedOut)
    );
    for at_ms in [4_002, 10_000, 600_000] {
        replay.feed(statuses(at_ms, p0()));
    }
    assert_eq!(replay.frames().len(), 1);
    assert_eq!(replay.queries.load(Ordering::Relaxed), 1);

    let mut disabled = Replay::new(
        openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
        0,
        0,
        WakeConfig {
            enabled: false,
            ..WakeConfig::default()
        },
    );
    disabled.tick(3_000);
    disabled.feed(statuses(3_001, p0()));
    disabled.tick(600_000);
    assert!(disabled.frames().is_empty());
    assert_eq!(disabled.transport.take_wake_logs(), [WakeLog::Disabled]);

    let mut tracking = TrackerEvents::new();
    tracking.start(0);
    let mut shadow = K4Transport::shadow(
        0,
        tracking.current(),
        openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
    )
    .with_wake(0, WakeConfig::default());
    for at_ms in [3_000, 3_001, 600_000] {
        let output = tracking.report(&statuses(at_ms, p0()));
        shadow.step(at_ms, 0, &mut tracking, output);
    }
    assert!(!shadow.active());
    assert!(shadow.take_logs().is_empty());
}

#[test]
fn assembly_rechecks_connection_and_post_reply_unpair_without_losing_remaining_targets() {
    for excluded in [[true, false, false], [true, true, true]] {
        let mut replay = Replay::new(
            openut_command::FeatureSet::all(),
            100,
            0,
            WakeConfig::default(),
        );
        replay.tick(3_000);
        replay.feed(statuses(3_001, p0()));
        assert_eq!(
            replay.frames().len(),
            1,
            "wake remains queued behind the send gap"
        );
        for (index, excluded) in excluded.into_iter().enumerate() {
            if excluded {
                replay.feed(connection(3_002 + index as u64, (index + 1) as u8));
            }
        }
        replay.tick(3_100);
        let frames = replay.frames();
        let logs = replay.transport.take_wake_logs();
        if excluded == [true, false, false] {
            assert_eq!(frames.len(), 2);
            assert_mask(&frames[1], [false, false, true, true, false]);
            assert!(logs.contains(&WakeLog::Woke([false, false, true, true, false])));
        } else {
            assert_eq!(frames.len(), 1);
        }
        assert!(logs.iter().any(|log| matches!(log, WakeLog::Changed(_))));
        replay.feed(statuses(3_101, p0()));
        assert_eq!(replay.frames().len(), frames.len());
    }

    let mut replay = Replay::new(
        openut_command::FeatureSet::all(),
        100,
        0,
        WakeConfig::default(),
    );
    replay.tick(3_000);
    replay.feed(statuses(3_001, p0()));
    // Exercise the transport exclusion independently of offline cleanup visibility.
    let action = PairingAction::Unpair {
        slot: Slot::new(2).unwrap(),
        rev: replay.tracking.current().slot_revisions[2],
        kind: openut_runtime::pairing::UnpairKind::Unnamed,
    };
    let output = replay.tracking.pairing_action(3_002, action, Ok(()));
    replay.transport.note_unpair(3_002, Slot::new(2).unwrap());
    replay.settle(3_002, output);
    replay.tick(3_100);
    assert_mask(&replay.frames()[1], [false, true, false, true, false]);
}

#[test]
fn a_connection_before_the_worker_check_drops_the_whole_wake_without_retrying() {
    let checks = Arc::new(AtomicUsize::new(0));
    let worker_checks = Arc::clone(&checks);
    let (paused, reached) = mpsc::channel();
    let (resume, resumed) = mpsc::channel();
    let resumed = Mutex::new(resumed);
    let gate = Arc::new(SendGate::with_hook(
        Default::default(),
        openut_command::FeatureSet::all(),
        move |point| {
            if point == HookPoint::BeforeCheckLock
                && worker_checks.fetch_add(1, Ordering::Relaxed) == 1
            {
                paused.send(()).unwrap();
                resumed.lock().unwrap().recv_timeout(WAIT).unwrap();
            }
        },
    ));
    let mut replay = Replay::with_gate(0, 0, WakeConfig::default(), gate);
    replay.tick(3_000);
    let output = replay.tracking.report(&statuses(3_001, p0()));
    replay.step(3_001, output);
    reached.recv_timeout(WAIT).unwrap();
    let output = replay.tracking.report(&connection(3_002, 2));
    replay.step(3_002, output);
    resume.send(()).unwrap();
    replay.settle(3_003, Vec::new());
    assert_eq!(replay.frames().len(), 1);
    let logs = replay.transport.take_logs();
    assert!(logs.iter().any(|line| line.id == CommandId::Dc03w
        && matches!(
            line.action,
            LogAction::Dropped {
                site: CheckSite::Worker,
                ..
            }
        )));
    assert!(
        replay
            .transport
            .take_wake_logs()
            .iter()
            .any(|log| matches!(log, WakeLog::Changed(_)))
    );
    replay.feed(statuses(3_004, p0()));
    assert_eq!(replay.frames().len(), 1);
}

#[test]
fn hub_or_dongle_safety_stop_cannot_be_rearmed_by_later_reports_or_reconfiguration() {
    for reason in [
        SafetyReason::HubAppeared,
        SafetyReason::CaptureOverflow,
        SafetyReason::DongleRemoved,
    ] {
        let mut replay = Replay::new(
            openut_command::FeatureSet::all(),
            0,
            0,
            WakeConfig::default(),
        );
        replay.tick(2_999);
        let safety = SendSafety::new(Arc::clone(&replay.gate));
        safety.trip(2_999, reason);
        replay
            .transport
            .stop_after_notice(2_999, &mut replay.tracking, safety.notice().unwrap());
        assert!(
            replay
                .gate
                .publish(replay.tracking.current(), false)
                .unwrap()
                .was_stopped
        );
        replay.transport = replay.transport.with_wake(3_000, WakeConfig::default());
        replay.feed(statuses(6_001, p0()));
        replay.tick(600_000);
        assert!(replay.frames().is_empty());
        assert!(!replay.transport.active());
    }
}

#[test]
fn pairing_and_startup_queries_share_one_writer_without_consuming_the_other_reply() {
    let mut replay = Replay::new(
        openut_command::FeatureSet::all(),
        0,
        0,
        WakeConfig::default(),
    );
    let mut wake_reply = empty();
    wake_reply[2] = SlotStatus {
        status: 8,
        timeout_ms: 0,
        flags: 2,
    };
    replay
        .replies
        .lock()
        .unwrap()
        .extend([Some(empty()), Some(wake_reply)]);
    // Pairing requests its query in the same frame as the startup watch expires.
    let output = replay
        .tracking
        .pairing_action(3_000, PairingAction::Open, Ok(()));
    replay.settle(3_000, output);
    assert_eq!(replay.tracking.pairing_view().state, PairingState::Open);
    replay.tick(3_000);
    let frames = replay.frames();
    assert_eq!(frames.len(), 4);
    assert_mask(&frames[3], [false, false, true, false, false]);
    assert_eq!(replay.queries.load(Ordering::Relaxed), 2);
    let ids = replay
        .transport
        .take_logs()
        .iter()
        .map(|line| line.id)
        .collect::<Vec<_>>();
    assert_eq!(ids.len(), 4);
    assert_eq!(
        ids.iter()
            .filter(|id| matches!(id, CommandId::Dc04 | CommandId::Dc04w))
            .copied()
            .collect::<Vec<_>>(),
        [CommandId::Dc04, CommandId::Dc04w]
    );
    assert_eq!(ids.iter().filter(|id| **id == CommandId::Dc03a).count(), 1);
    assert_eq!(ids.last(), Some(&CommandId::Dc03w));
}

#[test]
fn exit_cancels_a_queued_wake_without_inventing_a_connection_or_unpair_cause() {
    let mut replay = Replay::new(
        openut_command::FeatureSet::all(),
        100,
        0,
        WakeConfig::default(),
    );
    replay.tick(3_000);
    replay.feed(statuses(3_001, p0()));
    assert_eq!(replay.frames().len(), 1);
    replay.transport.take_logs();
    replay.transport.take_wake_logs();

    replay.transport.begin_exit();
    replay.tick(3_100);
    assert_eq!(replay.frames().len(), 1);
    let logs = replay.transport.take_logs();
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].id, CommandId::Dc03w);
    assert!(matches!(
        logs[0].action,
        LogAction::Dropped {
            reason: openut_runtime::DropReason::Stopped,
            site: CheckSite::Queue,
        }
    ));
    assert!(
        replay
            .transport
            .take_wake_logs()
            .iter()
            .all(|log| !matches!(
                log,
                WakeLog::Changed(_) | WakeLog::UnpairChanged(_) | WakeLog::Woke(_)
            ))
    );

    replay.transport = replay.transport.with_wake(3_101, WakeConfig::default());
    replay.feed(statuses(3_102, p0()));
    replay.tick(600_000);
    assert_eq!(replay.frames().len(), 1);
    assert_eq!(replay.queries.load(Ordering::Relaxed), 1);
    assert!(replay.transport.take_logs().is_empty());
}
