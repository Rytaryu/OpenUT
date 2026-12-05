//! Synthetic admission → tracking → setup through one real adapter/worker session.

use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};

use openut_command::{CameraRate, CommandId, Report};
use openut_core::event::{Event, PoseStatus};
use openut_dongle::decode::SlotStatus;
use openut_dongle::record::RawReport;
use openut_runtime::operations::{Conflict, Decision, Operation};
use openut_runtime::pairing::{PairingAction, PairingState};
use openut_runtime::power::{PowerAction, PowerConfig, PowerOutput, PowerState};
use openut_runtime::setup::{Failure, SetupConfig, SetupGate, SetupInput, Stage};
use openut_runtime::{Output, Slot};

use crate::dongle_send::queue::{LogAction, Mode};
use crate::dongle_send::{FeatureSink, SendGate, SendWorker};
use crate::run::display::input::TrackerEvents;
use crate::run::power_io::PowerRuntime;
use crate::run::send_safety::{operation_gate, operation_state, pairing_block};
use crate::run::setup_io::{SetupRuntime, SetupStartError};

use super::{K4Transport, START_IDS};

struct FakeDongle {
    reports: mpsc::Sender<Vec<u8>>,
    connected: Arc<AtomicU8>,
    physical_calls: Arc<AtomicUsize>,
}

impl FeatureSink for FakeDongle {
    fn send(&mut self, report: &Report) -> bool {
        self.physical_calls.fetch_add(1, Ordering::Relaxed);
        self.reports
            .send(report.as_bytes_for_transport().to_vec())
            .unwrap();
        true
    }

    fn pairing_slots(&mut self) -> Option<[SlotStatus; Slot::COUNT]> {
        let connected = self.connected.load(Ordering::Relaxed);
        Some(std::array::from_fn(|index| {
            let paired = connected & (1 << index) != 0;
            SlotStatus {
                status: if paired { 8 } else { 3 },
                timeout_ms: 0,
                flags: if paired { 50 } else { 0 },
            }
        }))
    }
}

struct Replay {
    tracker: TrackerEvents,
    setup: SetupRuntime,
    power: PowerRuntime,
    transport: K4Transport,
    gate: Arc<SendGate>,
    connected: Arc<AtomicU8>,
    opened: Arc<AtomicUsize>,
    physical_calls: Arc<AtomicUsize>,
    reports: mpsc::Receiver<Vec<u8>>,
    output: Vec<Output>,
    features: openut_command::FeatureSet,
}

impl Replay {
    fn new(features: openut_command::FeatureSet) -> Self {
        let mut tracker = TrackerEvents::trial();
        tracker.enable_pairing();
        let initial = tracker.start(0);
        tracker.set_pairing_allowed(0, Ok(()));
        let gate = Arc::new(SendGate::with_features(tracker.current(), features));
        let connected = Arc::new(AtomicU8::new(0));
        let opened = Arc::new(AtomicUsize::new(0));
        let physical_calls = Arc::new(AtomicUsize::new(0));
        let (sent, reports) = mpsc::channel();
        let worker_connected = Arc::clone(&connected);
        let worker_opened = Arc::clone(&opened);
        let worker_calls = Arc::clone(&physical_calls);
        let worker = SendWorker::spawn(Arc::clone(&gate), move || {
            worker_opened.fetch_add(1, Ordering::Relaxed);
            Some(FakeDongle {
                reports: sent,
                connected: worker_connected,
                physical_calls: worker_calls,
            })
        })
        .unwrap();
        let mut setup = SetupRuntime::new(SetupConfig::default());
        setup.set_gate(
            0,
            SetupGate {
                feature_enabled: true,
                dongle_present: true,
                hub_running: false,
            },
        );
        let mut power = PowerRuntime::new(PowerConfig::default());
        power.set_allowed(0, Ok(()));
        let mut replay = Self {
            tracker,
            setup,
            power,
            transport: K4Transport::with_worker(
                0,
                Arc::clone(&gate),
                worker,
                CameraRate::Hz50,
                *b"FR",
            ),
            gate,
            connected,
            opened,
            physical_calls,
            reports,
            output: Vec::new(),
            features,
        };
        replay.flush(0, initial);
        replay
    }

    fn gate(&self) -> openut_runtime::operations::Gate {
        operation_gate(
            crate::run::operation_scope(self.features),
            None,
            false,
            true,
            self.setup.flow().has_trackers(),
            self.tracker.has_attached(),
        )
    }

    fn flush(&mut self, at_ms: u64, input: Vec<Output>) {
        self.output.extend(self.transport.step_with_operations(
            at_ms,
            1234,
            &mut self.tracker,
            input,
            Some(&mut self.setup),
            Some(&mut self.power),
        ));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while self.transport.needs_tick() {
            assert!(
                std::time::Instant::now() < deadline,
                "synthetic worker stalled"
            );
            self.output.extend(self.transport.step_with_operations(
                at_ms,
                1234,
                &mut self.tracker,
                Vec::new(),
                Some(&mut self.setup),
                Some(&mut self.power),
            ));
            std::thread::yield_now();
        }
    }

    fn feed(&mut self, raw: RawReport) {
        let at_ms = raw.mono_us / 1_000;
        let (output, measurement, button) = self.tracker.report_with_setup(&raw);
        self.power.update_connections(at_ms, &self.tracker);
        self.setup.update_connections(at_ms, &self.tracker);
        if let Some(measurement) = measurement {
            self.setup.apply(at_ms, measurement);
        }
        if let Some(button) = button {
            self.setup.observe_button(at_ms, button);
        }
        self.power
            .apply(at_ms, openut_runtime::power::PowerInput::Tick);
        self.setup.apply(at_ms, SetupInput::Tick);
        self.flush(at_ms, output);
    }

    fn pair_action(&mut self, at_ms: u64, action: PairingAction) {
        let allowed = match action {
            PairingAction::Open => {
                match operation_state(&self.tracker, Some(&self.setup), Some(&self.power))
                    .decide(Operation::Pair, self.gate())
                {
                    Decision::Allow => Ok(()),
                    Decision::Ignore => return,
                    Decision::Block(reason) => Err(pairing_block(reason)),
                }
            }
            PairingAction::Close => Ok(()),
            PairingAction::Unpair { .. } => unreachable!("no unpair in this replay"),
        };
        let output = self.tracker.pairing_action(at_ms, action, allowed);
        self.flush(at_ms, output);
    }

    fn start_setup(&mut self, at_ms: u64) -> Result<(), SetupStartError> {
        let state = operation_state(&self.tracker, Some(&self.setup), Some(&self.power));
        let result = self.setup.start_checked(at_ms, state, self.gate());
        self.flush(at_ms, Vec::new());
        result
    }
}

fn raw(at_ms: u64, bytes: Vec<u8>) -> RawReport {
    RawReport {
        mono_us: at_ms * 1_000,
        wall_ms: i64::try_from(at_ms).unwrap(),
        bytes,
    }
}

fn connected(at_ms: u64, slot: u8) -> RawReport {
    raw(
        at_ms,
        vec![0x18, 12, 0, 0, 0, 0, 0, 0xa0 | slot, 0, 0, 0, slot + 1],
    )
}

fn data(at_ms: u64, slot: u8, kind: u8, payload: &[u8]) -> RawReport {
    let mut bytes = vec![
        0x28,
        0,
        0,
        0,
        0xa0 | slot,
        0,
        0,
        0,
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

#[test]
fn mvp_pairs_three_tracks_then_starts_setup_on_the_same_worker_without_restarting() {
    let mut replay = Replay::new(openut_command::FeatureSet::all());
    assert_eq!(replay.physical_calls.load(Ordering::Relaxed), 0);
    replay.pair_action(1, PairingAction::Open);
    assert_eq!(replay.tracker.pairing_view().state, PairingState::Open);
    let opening = replay.transport.take_logs();
    assert_eq!(
        opening.iter().map(|line| line.id).collect::<Vec<_>>(),
        [CommandId::Dc04, CommandId::Dc03a]
    );
    for slot in 0..3 {
        let at_ms = 20 + u64::from(slot) * 30;
        replay.connected.fetch_or(1 << slot, Ordering::Relaxed);
        replay.feed(connected(at_ms, slot));
        replay.feed(text(
            at_ms + 1,
            slot,
            format!("NADSsynthetic-mvp-{}", 1001 + u16::from(slot)).as_bytes(),
        ));
        replay.feed(text(at_ms + 2, slot, b"NAZZ"));
    }
    let output = replay.tracker.advance_to(1_050);
    replay.flush(1_050, output);
    // All wireless values in this replay are synthetic, as in the existing K4 fixture.
    replay.feed(text(1_060, 0, b"WHtest-network-xy,test-password,5170"));
    replay.feed(text(1_070, 1, b"WS"));
    replay.feed(text(1_080, 2, b"WS"));
    replay.feed(text(1_090, 1, b"WC1"));
    replay.feed(text(1_100, 2, b"WC1"));
    for slot in 0..3 {
        replay.feed(pose(1_110 + 10 * u64::from(slot), slot));
    }
    assert!(!replay.tracker.has_attached());
    let connections = replay.tracker.current().connections;
    assert!(connections[..3].iter().all(Option::is_some));
    let tracking = replay.transport.take_logs();
    for slot in 0..3 {
        let expected = START_IDS
            .into_iter()
            .chain((slot != 0).then_some(CommandId::Tc12))
            .chain((slot != 0).then_some(CommandId::Tc09))
            .collect::<Vec<_>>();
        assert_eq!(
            tracking
                .iter()
                .filter(|line| line.target.slot.number() == slot)
                .map(|line| line.id)
                .collect::<Vec<_>>(),
            expected
        );
        assert!(replay.output.iter().any(|output| matches!(
            output,
            Output::Event(Event::Pose { tracker, status: PoseStatus::Ok })
                if tracker.0 == u16::from(slot)
        )));
    }
    let before_setup = replay.physical_calls.load(Ordering::Relaxed);
    assert_eq!(
        replay.start_setup(1_140),
        Err(SetupStartError::Blocked(Failure::Conflict(
            Conflict::Pairing
        )))
    );
    assert_eq!(replay.physical_calls.load(Ordering::Relaxed), before_setup);
    assert_eq!(replay.setup.flow().view().stage, Stage::Idle);

    replay.pair_action(1_150, PairingAction::Close);
    assert_eq!(replay.tracker.pairing_view().state, PairingState::Closed);
    let closing = replay.transport.take_logs();
    assert_eq!(
        closing.iter().map(|line| line.id).collect::<Vec<_>>(),
        [CommandId::Dc04, CommandId::Dc03c]
    );
    assert_eq!(replay.start_setup(1_160), Ok(()));
    assert_eq!(replay.setup.flow().view().stage, Stage::Identify);
    let identifying = replay.transport.take_logs();
    assert_eq!(identifying.len(), 3);
    assert!(identifying.iter().all(|line| line.id == CommandId::Tc50));
    assert_eq!(
        identifying
            .iter()
            .map(|line| line.target.slot.number())
            .collect::<Vec<_>>(),
        [0, 1, 2]
    );
    assert_eq!(replay.tracker.current().connections, connections);
    assert_eq!(replay.opened.load(Ordering::Relaxed), 1);
    assert_eq!(
        replay
            .output
            .iter()
            .filter(|output| matches!(output, Output::Event(Event::ServerStarted)))
            .count(),
        1
    );
    assert!(
        !replay
            .output
            .iter()
            .any(|output| matches!(output, Output::Event(Event::ServerStopped)))
    );

    let all = opening
        .iter()
        .chain(&tracking)
        .chain(&closing)
        .chain(&identifying);
    for line in all {
        assert_eq!(line.mode, Mode::Device);
        assert_eq!(line.action, LogAction::Sent);
        assert!(openut_command::FeatureSet::all().allows(line.id));
        assert_ne!(line.id, CommandId::Dc03e);
        assert_ne!(line.id, CommandId::Tc41);
        if line.id == CommandId::Tc50 {
            assert!(line.at_ms >= 1_160);
        }
    }

    // With both adapters present, a rejected power press cannot revoke setup's receipts.
    let slot = Slot::new(1).unwrap();
    let action = PowerAction::Off {
        slot,
        conn: connections[1].unwrap(),
    };
    let operations = operation_state(&replay.tracker, Some(&replay.setup), Some(&replay.power));
    replay
        .power
        .action_checked(1_170, action, operations, replay.gate());
    replay.flush(1_170, Vec::new());
    assert_eq!(
        replay
            .power
            .take_effects()
            .into_iter()
            .filter(|effect| matches!(effect, PowerOutput::Blocked(_)))
            .collect::<Vec<_>>(),
        [PowerOutput::Blocked(
            openut_runtime::power::PowerBlock::Conflict(Conflict::Setup)
        )]
    );
    assert!(replay.transport.take_logs().is_empty());
    assert_eq!(replay.setup.flow().view().stage, Stage::Identify);

    replay.setup.apply(1_180, SetupInput::Cancel);
    replay.flush(1_180, Vec::new());
    assert_eq!(replay.setup.flow().view().stage, Stage::Idle);
    let operations = operation_state(&replay.tracker, Some(&replay.setup), Some(&replay.power));
    replay
        .power
        .action_checked(1_190, action, operations, replay.gate());
    replay.flush(1_190, Vec::new());
    let powered_off = replay.transport.take_logs();
    assert_eq!(powered_off.len(), 1);
    assert_eq!(powered_off[0].id, CommandId::Tc41);
    assert_eq!(replay.power.view().slots[1], PowerState::Busy);
    replay.connected.fetch_and(!(1 << 1), Ordering::Relaxed);
    replay.feed(text(1_200, 1, b"APF"));
    assert_eq!(replay.power.view().slots[1], PowerState::Busy);
    let mut departure = connected(1_201, 1);
    departure.bytes[5] = 1;
    replay.feed(departure);
    assert_eq!(replay.power.view().slots[1], PowerState::Idle);
    assert_eq!(
        replay
            .power
            .take_effects()
            .into_iter()
            .filter(|effect| matches!(effect, PowerOutput::UserPowerOff(_)))
            .count(),
        1
    );

    let sent_before_quit = replay.physical_calls.load(Ordering::Relaxed);
    replay.power.stop(1_210, None);
    replay.transport.stop_with_operations(
        1_210,
        &mut replay.tracker,
        Some(&mut replay.setup),
        Some(&mut replay.power),
    );
    assert!(!replay.transport.active());
    assert_eq!(
        replay.physical_calls.load(Ordering::Relaxed),
        sent_before_quit
    );
    assert!(replay.transport.take_logs().is_empty());
    let reports = replay.reports.try_iter().collect::<Vec<_>>();
    assert_eq!(reports.len(), sent_before_quit);
    assert_eq!(replay.opened.load(Ordering::Relaxed), 1);
}

#[test]
fn exit_drops_each_queued_operation_but_keeps_the_pairing_close_on_the_same_worker() {
    let mut replay = Replay::new(openut_command::FeatureSet::all());
    replay.pair_action(1, PairingAction::Open);
    replay.connected.store(1, Ordering::Relaxed);
    replay.feed(connected(20, 0));
    replay.feed(text(21, 0, b"NADSsynthetic-mvp-exit-1001"));
    replay.feed(text(22, 0, b"NAZZ"));
    replay.feed(pose(23, 0));
    let before = replay.physical_calls.load(Ordering::Relaxed);
    replay.transport.take_logs();

    // Stage all three producers before the transport sees the quit. The exit
    // boundary must not depend on a caller having already cancelled each flow.
    replay.setup.apply(24, SetupInput::Start);
    assert_eq!(replay.setup.flow().view().stage, Stage::Identify);
    replay.power.apply(
        25,
        openut_runtime::power::PowerInput::Action(PowerAction::Off {
            slot: Slot::new(0).unwrap(),
            conn: replay.tracker.current().connections[0].unwrap(),
        }),
    );
    assert!(replay.power.busy_slots()[0]);
    let mut pending = replay.tracker.advance_to(1_050);
    assert!(
        pending
            .iter()
            .any(|output| matches!(output, Output::Send(_)))
    );
    replay.transport.begin_exit();
    pending.extend(
        replay
            .tracker
            .pairing_action(1_050, PairingAction::Close, Ok(())),
    );
    replay.flush(1_050, pending);

    assert_eq!(replay.tracker.pairing_view().state, PairingState::Closed);
    let logs = replay.transport.take_logs();
    let sent = logs
        .iter()
        .filter(|line| line.action == LogAction::Sent)
        .collect::<Vec<_>>();
    assert_eq!(
        sent.iter().map(|line| line.id).collect::<Vec<_>>(),
        [CommandId::Dc04, CommandId::Dc03c]
    );
    assert_eq!(replay.physical_calls.load(Ordering::Relaxed), before + 2);
    for id in [CommandId::Tc50, CommandId::Tc41, CommandId::Tc05] {
        let rejected = logs.iter().filter(|line| line.id == id).collect::<Vec<_>>();
        assert!(!rejected.is_empty(), "queued producer {id:?} was exercised");
        assert!(rejected.iter().all(|line| matches!(
            line.action,
            LogAction::Dropped {
                reason: openut_runtime::DropReason::Stopped,
                ..
            }
        )));
    }
    assert_eq!(replay.opened.load(Ordering::Relaxed), 1);
    replay.transport.stop_with_operations(
        1_051,
        &mut replay.tracker,
        Some(&mut replay.setup),
        Some(&mut replay.power),
    );
    assert!(!replay.transport.active());
    assert_eq!(replay.physical_calls.load(Ordering::Relaxed), before + 2);
}

#[test]
fn k4_keeps_passive_pairing_metadata_but_rejects_open_and_unpair_without_queries() {
    let mut replay = Replay::new(
        openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
    );
    replay.connected.store(1, Ordering::Relaxed);
    replay.feed(connected(10, 0));
    replay.feed(text(11, 0, b"NADSsynthetic-k4-passive-1001"));
    replay.feed(text(11, 0, b"NAZZ"));
    let connection = replay.tracker.current().connections[0].unwrap();
    let shown = replay
        .tracker
        .pairing_view()
        .trackers
        .into_iter()
        .find(|row| row.slot.number() == 0)
        .unwrap();
    let unpair = shown
        .unpair_action()
        .expect("passive identity keeps the row menu metadata");
    for (at_ms, operation, action) in [
        (12, Operation::Pair, PairingAction::Open),
        (13, Operation::Unpair(Slot::new(0).unwrap()), unpair),
    ] {
        let decision = operation_state(&replay.tracker, Some(&replay.setup), Some(&replay.power))
            .decide(operation, replay.gate());
        assert_eq!(
            decision,
            Decision::Block(openut_runtime::operations::BlockReason::OutsideScope)
        );
        let Decision::Block(reason) = decision else {
            unreachable!()
        };
        let output = replay
            .tracker
            .pairing_action(at_ms, action, Err(pairing_block(reason)));
        assert!(output.is_empty());
        replay.flush(at_ms, output);
        assert_eq!(
            replay
                .tracker
                .pairing_view()
                .trackers
                .into_iter()
                .find(|row| row.slot.number() == 0)
                .unwrap(),
            shown
        );
        assert_eq!(replay.tracker.current().connections[0], Some(connection));
        assert_eq!(
            replay.tracker.pairing_view().blocked,
            Some(openut_runtime::pairing::PairingBlock::FeatureUnavailable)
        );
        assert_eq!(replay.physical_calls.load(Ordering::Relaxed), 0);
        assert!(replay.transport.take_logs().is_empty());
    }
}

#[test]
fn a_safety_notice_stops_and_resolves_both_adapters_before_any_queued_report_is_sent() {
    use crate::run::send_safety::{SafetyReason, SendSafety};
    use openut_runtime::setup::StartSent;

    let mut replay = Replay::new(openut_command::FeatureSet::all());
    replay.connected.store(1, Ordering::Relaxed);
    replay.feed(connected(20, 0));
    replay.feed(text(21, 0, b"NADSsynthetic-mvp-safety-1001"));
    replay.feed(text(22, 0, b"NAZZ"));
    replay.feed(pose(23, 0));
    let connection = replay.tracker.setup_connections()[0].unwrap();
    replay.setup.apply(24, SetupInput::Start);
    replay.setup.apply(25, SetupInput::Button(connection));
    assert_eq!(replay.setup.flow().view().start_sent, StartSent::Pending);
    replay.power.apply(
        26,
        openut_runtime::power::PowerInput::Action(PowerAction::Off {
            slot: Slot::new(0).unwrap(),
            conn: connection.conn,
        }),
    );
    assert!(replay.power.busy_slots()[0]);
    let k4_pending = replay.tracker.advance_to(1_050);
    assert!(
        k4_pending
            .iter()
            .any(|output| matches!(output, Output::Send(_)))
    );

    let safety = SendSafety::new(Arc::clone(&replay.gate));
    safety.trip(1_050, SafetyReason::CaptureOverflow);
    let notice = safety.notice().unwrap();
    replay.transport.stop_after_notice_with_operations(
        1_050,
        &mut replay.tracker,
        notice,
        Some(&mut replay.setup),
        Some(&mut replay.power),
    );
    replay.flush(1_050, k4_pending);
    assert!(!replay.transport.active());
    assert_eq!(replay.setup.flow().view().start_sent, StartSent::No);
    assert!(!replay.power.busy_slots()[0]);
    assert_eq!(replay.physical_calls.load(Ordering::Relaxed), 0);
    assert_eq!(safety.notice(), Some(notice));
    assert!(
        replay
            .gate
            .publish(replay.tracker.current(), false)
            .unwrap()
            .was_stopped
    );
    let logs = replay.transport.take_logs();
    for id in [
        CommandId::Tc50,
        CommandId::Tc02m,
        CommandId::Tc41,
        CommandId::Tc05,
    ] {
        let rejected = logs.iter().filter(|line| line.id == id).collect::<Vec<_>>();
        assert!(!rejected.is_empty(), "queued producer {id:?} was exercised");
        assert!(rejected.iter().all(|line| matches!(
            line.action,
            LogAction::Dropped {
                reason: openut_runtime::DropReason::Stopped,
                ..
            }
        )));
    }
}
