use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};

use openut_command::{Report, TrackerAddress};
use openut_runtime::{ConnId, SendSeq as IntentSeq};

use crate::dongle_send::FeatureSink;
use crate::dongle_send::gate::HookPoint;
use crate::run::send_safety::{SafetyReason, SendSafety};

use super::*;

const LIMIT: Duration = Duration::from_secs(5);

struct TestPower {
    pending: Vec<PowerSend>,
    receipts: Vec<(PowerSend, SendOutcome)>,
    current: bool,
}

impl TestPower {
    fn new(send: PowerSend) -> Self {
        Self {
            pending: vec![send],
            receipts: Vec::new(),
            current: true,
        }
    }
}

impl PowerSender for TestPower {
    fn take_sends(&mut self) -> Vec<PowerSend> {
        std::mem::take(&mut self.pending)
    }

    fn is_current(&self, _: PowerSend) -> bool {
        self.current
    }

    fn assemble(&self, send: PowerSend, _: &TrackerEvents) -> Result<Vec<Report>, DropReason> {
        send.build(TrackerAddress::from_bytes([0, 0, 0, 0, 1]))
            .map_err(|_| DropReason::Stopped)
    }

    fn outcome(&mut self, _: u64, send: PowerSend, outcome: SendOutcome) {
        self.receipts.push((send, outcome));
    }
}

fn connected() -> (TrackerEvents, PowerSend) {
    let mut tracker = TrackerEvents::trial();
    tracker.start(0);
    for report in fixture() {
        tracker.report(&report);
        if let Some(connection) = tracker
            .setup_connections()
            .into_iter()
            .flatten()
            .find(|connection| tracker.setup_address(*connection).is_some())
        {
            return (
                tracker,
                PowerSend {
                    seq: IntentSeq(0),
                    at_ms: 100,
                    target: connection.target,
                    conn: connection.conn,
                },
            );
        }
    }
    panic!("synthetic recording must connect a tracker");
}

fn finish(transport: &mut K4Transport, tracker: &mut TrackerEvents, power: &mut TestPower) {
    let deadline = Instant::now() + LIMIT;
    while transport.needs_tick() {
        assert!(
            Instant::now() < deadline,
            "fake power worker did not finish"
        );
        transport.step_with_power(101, 0, tracker, Vec::new(), power);
        thread::yield_now();
    }
}

struct CaptureSink {
    reports: mpsc::Sender<Vec<u8>>,
    succeeds: bool,
}

impl FeatureSink for CaptureSink {
    fn send(&mut self, report: &Report) -> bool {
        let bytes = report.as_bytes_for_transport();
        self.reports
            .send(bytes[12..12 + usize::from(bytes[11])].to_vec())
            .unwrap();
        self.succeeds
    }
}

#[test]
fn an_out_of_scope_power_intent_cannot_use_either_transport_entry() {
    struct UnbuildablePower(TestPower);

    impl PowerSender for UnbuildablePower {
        fn take_sends(&mut self) -> Vec<PowerSend> {
            self.0.take_sends()
        }

        fn is_current(&self, send: PowerSend) -> bool {
            self.0.is_current(send)
        }

        fn assemble(&self, _: PowerSend, _: &TrackerEvents) -> Result<Vec<Report>, DropReason> {
            panic!("scope rejection must precede power report assembly")
        }

        fn outcome(&mut self, at_ms: u64, send: PowerSend, outcome: SendOutcome) {
            self.0.outcome(at_ms, send, outcome);
        }
    }

    for generic_entry in [false, true] {
        let (mut tracker, intent) = connected();
        assert_eq!(
            intent.validity().check(intent.target, &tracker.current()),
            Ok(())
        );
        let mut power = UnbuildablePower(TestPower::new(intent));
        let outputs = if generic_entry {
            power.0.pending.clear();
            vec![Output::Send(Send {
                seq: intent.seq,
                kind: SendKind::Power(intent),
                reason: SendReason::UserPower,
                target: intent.target,
                valid: intent.validity(),
                at_ms: intent.at_ms,
            })]
        } else {
            Vec::new()
        };
        let gate = Arc::new(SendGate::with_features(
            tracker.current(),
            openut_command::FeatureSet::all().restricted_to(&[
                openut_command::Operation::Tracking,
                openut_command::Operation::Setup,
            ]),
        ));
        let (reports, observed) = mpsc::channel();
        let worker = SendWorker::spawn(Arc::clone(&gate), move || {
            Some(CaptureSink {
                reports,
                succeeds: true,
            })
        })
        .unwrap();
        let mut transport = K4Transport::with_worker(0, gate, worker, CameraRate::Hz50, *b"FR");
        transport.step_with_power(100, 0, &mut tracker, outputs, &mut power);
        assert!(!transport.needs_tick());
        assert_eq!(
            power.0.receipts,
            [(intent, SendOutcome::Dropped(DropReason::CommandNotAllowed))]
        );
        assert!(observed.try_iter().next().is_none());
        let logs = transport.take_logs();
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].id, CommandId::Tc41);
        assert_eq!(
            logs[0].action,
            LogAction::Dropped {
                reason: DropReason::CommandNotAllowed,
                site: crate::dongle_send::queue::CheckSite::Queue,
            }
        );
        assert!(logs[0].to_string().contains("許していない命令"));
        transport.stop_with_power(101, &mut tracker, &mut power);
    }
}

#[test]
fn power_receipt_retains_its_original_intent_when_runtime_sequences_overlap() {
    for succeeds in [true, false] {
        let (mut tracker, intent) = connected();
        let mut power = TestPower::new(intent);
        let gate = Arc::new(SendGate::with_features(
            tracker.current(),
            openut_command::FeatureSet::all().restricted_to(&[
                openut_command::Operation::Tracking,
                openut_command::Operation::Power,
            ]),
        ));
        let (reports, observed) = mpsc::channel();
        let worker = SendWorker::spawn(Arc::clone(&gate), move || {
            Some(CaptureSink { reports, succeeds })
        })
        .unwrap();
        let mut transport = K4Transport::with_worker(0, gate, worker, CameraRate::Hz50, *b"FR");
        // Power's logical sequence starts at zero independently of K4. Typed routing
        // must not mistake an ordinary receipt for the user's power operation.
        let ordinary = Send {
            seq: intent.seq,
            kind: SendKind::Atw,
            reason: SendReason::Initialize,
            target: intent.target,
            valid: intent.validity(),
            at_ms: intent.at_ms,
        };
        transport.step_with_power(
            100,
            0,
            &mut tracker,
            vec![Output::Send(ordinary)],
            &mut power,
        );
        finish(&mut transport, &mut tracker, &mut power);
        let outcome = if succeeds {
            SendOutcome::Sent
        } else {
            SendOutcome::Failed
        };
        assert_eq!(power.receipts, [(intent, outcome)]);
        assert_eq!(
            observed.try_iter().collect::<Vec<_>>(),
            [b"ATW".to_vec(), b"APF".to_vec()]
        );
        for at_ms in [200, 3_101, 60_101] {
            transport.step_with_power(at_ms, 0, &mut tracker, Vec::new(), &mut power);
        }
        assert_eq!(power.receipts, [(intent, outcome)]);
        assert!(
            observed.try_iter().next().is_none(),
            "TC-41 cannot retry automatically"
        );
        let power_logs: Vec<_> = transport
            .take_logs()
            .into_iter()
            .filter(|log| log.id == CommandId::Tc41)
            .collect();
        assert_eq!(power_logs.len(), 1);
        assert!(!power_logs[0].to_string().contains("枠"));
        transport.stop_with_power(60_102, &mut tracker, &mut power);
    }
}

#[test]
fn shadow_and_obsolete_power_intents_are_dropped_without_hid_or_success() {
    let (mut tracker, intent) = connected();
    let mut power = TestPower::new(intent);
    let mut shadow = K4Transport::shadow(
        0,
        tracker.current(),
        openut_command::FeatureSet::all().restricted_to(&[
            openut_command::Operation::Tracking,
            openut_command::Operation::Power,
        ]),
    );
    shadow.step_with_power(100, 0, &mut tracker, Vec::new(), &mut power);
    assert_eq!(
        power.receipts,
        [(intent, SendOutcome::Dropped(DropReason::Stopped))]
    );
    assert!(!shadow.needs_tick());
    // Even an intent entering through the generic output path cannot turn a
    // paced shadow completion into a physical power-off success.
    power.receipts.clear();
    let send = Send {
        seq: intent.seq,
        kind: SendKind::Power(intent),
        reason: SendReason::UserPower,
        target: intent.target,
        valid: intent.validity(),
        at_ms: intent.at_ms,
    };
    shadow.step_with_power(100, 0, &mut tracker, vec![Output::Send(send)], &mut power);
    assert_eq!(
        power.receipts,
        [(intent, SendOutcome::Dropped(DropReason::Stopped))]
    );

    let mut power = TestPower::new(intent);
    power.current = false;
    let gate = Arc::new(SendGate::with_features(
        tracker.current(),
        openut_command::FeatureSet::all().restricted_to(&[
            openut_command::Operation::Tracking,
            openut_command::Operation::Power,
        ]),
    ));
    let (reports, observed) = mpsc::channel();
    let worker = SendWorker::spawn(Arc::clone(&gate), move || {
        Some(CaptureSink {
            reports,
            succeeds: true,
        })
    })
    .unwrap();
    let mut transport = K4Transport::with_worker(0, gate, worker, CameraRate::Hz50, *b"FR");
    transport.step_with_power(100, 0, &mut tracker, Vec::new(), &mut power);
    finish(&mut transport, &mut tracker, &mut power);
    assert_eq!(
        power.receipts,
        [(intent, SendOutcome::Dropped(DropReason::Stopped))]
    );
    assert!(observed.try_iter().next().is_none());
}

struct Pause {
    entered: mpsc::SyncSender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl Pause {
    fn wait(&self) {
        self.entered.send(()).unwrap();
        self.release.lock().unwrap().recv_timeout(LIMIT).unwrap();
    }
}

struct HeldSink {
    calls: Arc<AtomicUsize>,
    pause: Option<Arc<Pause>>,
}

impl FeatureSink for HeldSink {
    fn send(&mut self, _: &Report) -> bool {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if let Some(pause) = &self.pause {
            pause.wait();
        }
        false
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Boundary {
    BeforeGate,
    AfterAcceptance,
    InHid,
}

#[test]
fn safety_stop_distinguishes_unstarted_power_from_possibly_delivered_power() {
    for boundary in [
        Boundary::BeforeGate,
        Boundary::AfterAcceptance,
        Boundary::InHid,
    ] {
        let (mut tracker, intent) = connected();
        let mut power = TestPower::new(intent);
        let calls = Arc::new(AtomicUsize::new(0));
        let (entered_tx, entered) = mpsc::sync_channel(1);
        let (release, release_rx) = mpsc::sync_channel(1);
        let pause = Arc::new(Pause {
            entered: entered_tx,
            release: Mutex::new(release_rx),
        });
        let gate_pause = Arc::clone(&pause);
        let gate = Arc::new(SendGate::with_hook(
            tracker.current(),
            openut_command::FeatureSet::all().restricted_to(&[
                openut_command::Operation::Tracking,
                openut_command::Operation::Power,
            ]),
            move |point| {
                if matches!(
                    (boundary, point),
                    (Boundary::BeforeGate, HookPoint::BeforeCheckLock)
                        | (Boundary::AfterAcceptance, HookPoint::AfterAccept)
                ) {
                    gate_pause.wait();
                }
            },
        ));
        let worker = SendWorker::spawn(Arc::clone(&gate), {
            let calls = Arc::clone(&calls);
            move || {
                Some(HeldSink {
                    calls,
                    pause: (boundary == Boundary::InHid).then_some(pause),
                })
            }
        })
        .unwrap();
        let safety = SendSafety::new(Arc::clone(&gate));
        let mut transport = K4Transport::with_worker(0, gate, worker, CameraRate::Hz50, *b"FR");
        transport.step_with_power(100, 0, &mut tracker, Vec::new(), &mut power);
        entered.recv_timeout(LIMIT).unwrap();
        safety.trip(101, SafetyReason::HubAppeared);
        transport.stop_after_notice_with_power(
            101,
            &mut tracker,
            safety.notice().unwrap(),
            &mut power,
        );
        assert!(power.receipts.is_empty());
        release.send(()).unwrap();
        finish(&mut transport, &mut tracker, &mut power);
        let called = boundary != Boundary::BeforeGate;
        assert_eq!(calls.load(Ordering::Relaxed), usize::from(called));
        assert_eq!(
            power.receipts,
            [(
                intent,
                if called {
                    SendOutcome::Failed
                } else {
                    SendOutcome::Dropped(DropReason::Stopped)
                }
            )]
        );
        transport.step_with_power(102, 0, &mut tracker, Vec::new(), &mut power);
        assert_eq!(power.receipts.len(), 1);
        assert_eq!(calls.load(Ordering::Relaxed), usize::from(called));
    }
}

#[test]
fn reconnected_slot_cannot_receive_the_previous_connections_power_intent() {
    let (mut tracker, intent) = connected();
    let mut power = TestPower::new(intent);
    let (entered_tx, entered) = mpsc::sync_channel(1);
    let (release, release_rx) = mpsc::sync_channel(1);
    let pause = Arc::new(Pause {
        entered: entered_tx,
        release: Mutex::new(release_rx),
    });
    let gate = Arc::new(SendGate::with_hook(
        tracker.current(),
        openut_command::FeatureSet::all().restricted_to(&[
            openut_command::Operation::Tracking,
            openut_command::Operation::Power,
        ]),
        move |point| {
            if point == HookPoint::BeforeCheckLock {
                pause.wait();
            }
        },
    ));
    let calls = Arc::new(AtomicUsize::new(0));
    let worker = SendWorker::spawn(Arc::clone(&gate), {
        let calls = Arc::clone(&calls);
        move || Some(HeldSink { calls, pause: None })
    })
    .unwrap();
    let mut transport =
        K4Transport::with_worker(0, Arc::clone(&gate), worker, CameraRate::Hz50, *b"FR");
    transport.step_with_power(100, 0, &mut tracker, Vec::new(), &mut power);
    entered.recv_timeout(LIMIT).unwrap();
    let mut replacement = tracker.current();
    replacement.connections[intent.target.slot.index()] = Some(ConnId(intent.conn.0 + 1));
    gate.publish(replacement, false).unwrap();
    release.send(()).unwrap();
    // Wait directly for the physical receipt: calling step first would republish the
    // old test tracker's facts, masking the gate's freshly observed new connection.
    let deadline = Instant::now() + LIMIT;
    let result = loop {
        assert!(Instant::now() < deadline);
        if let Some(result) = transport.worker.as_mut().unwrap().try_result().unwrap() {
            break result;
        }
        thread::yield_now();
    };
    assert_eq!(result.send.kind, SendKind::Power(intent));
    assert_eq!(
        result.outcome,
        SendOutcome::Dropped(DropReason::Disconnected)
    );
    let done = transport.queue.finish(result.seq, result.outcome, 101);
    transport.in_flight = None;
    transport.apply_results(
        101,
        &mut tracker,
        done,
        &mut Vec::new(),
        &mut None,
        &mut Some(&mut power),
    );
    assert_eq!(power.receipts, [(intent, result.outcome)]);
    assert_eq!(calls.load(Ordering::Relaxed), 0);
}

#[test]
fn stopping_an_all_off_queue_returns_one_dropped_receipt_for_every_original_target() {
    let mut tracker = TrackerEvents::trial();
    tracker.start(0);
    for report in fixture() {
        tracker.report(&report);
    }
    let intents: Vec<_> = tracker
        .setup_connections()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, connection)| PowerSend {
            seq: IntentSeq(index as u64),
            at_ms: 2_000,
            target: connection.target,
            conn: connection.conn,
        })
        .collect();
    assert_eq!(
        intents.len(),
        2,
        "synthetic recording has two connected trackers"
    );
    let mut power = TestPower {
        pending: intents.clone(),
        receipts: Vec::new(),
        current: true,
    };
    let (entered_tx, entered) = mpsc::sync_channel(1);
    let (release, release_rx) = mpsc::sync_channel(1);
    let pause = Arc::new(Pause {
        entered: entered_tx,
        release: Mutex::new(release_rx),
    });
    let gate = Arc::new(SendGate::with_hook(
        tracker.current(),
        openut_command::FeatureSet::all().restricted_to(&[
            openut_command::Operation::Tracking,
            openut_command::Operation::Power,
        ]),
        move |point| {
            if point == HookPoint::BeforeCheckLock {
                pause.wait();
            }
        },
    ));
    let calls = Arc::new(AtomicUsize::new(0));
    let worker = SendWorker::spawn(Arc::clone(&gate), {
        let calls = Arc::clone(&calls);
        move || Some(HeldSink { calls, pause: None })
    })
    .unwrap();
    let mut transport = K4Transport::with_worker(0, gate, worker, CameraRate::Hz50, *b"FR");
    transport.step_with_power(2_000, 0, &mut tracker, Vec::new(), &mut power);
    entered.recv_timeout(LIMIT).unwrap();
    transport.stop_with_power(2_001, &mut tracker, &mut power);
    assert_eq!(
        power.receipts,
        [(intents[1], SendOutcome::Dropped(DropReason::Stopped))]
    );
    release.send(()).unwrap();
    finish(&mut transport, &mut tracker, &mut power);
    assert_eq!(
        power.receipts,
        [
            (intents[1], SendOutcome::Dropped(DropReason::Stopped)),
            (intents[0], SendOutcome::Dropped(DropReason::Stopped)),
        ]
    );
    assert_eq!(calls.load(Ordering::Relaxed), 0);
}

#[test]
fn power_only_replay_sends_manual_apf_without_automatic_tracking_reports() {
    use openut_runtime::power::{PowerAction, PowerConfig, PowerState};

    use crate::run::power_io::PowerRuntime;
    use crate::run::send_safety::{operation_gate, operation_state, power_allowed};

    struct ObservedPower {
        runtime: PowerRuntime,
        intents: Vec<PowerSend>,
    }

    impl PowerSender for ObservedPower {
        fn take_sends(&mut self) -> Vec<PowerSend> {
            let sends = self.runtime.take_sends();
            self.intents.extend(sends.iter().copied());
            sends
        }

        fn is_current(&self, send: PowerSend) -> bool {
            PowerSender::is_current(&self.runtime, send)
        }

        fn assemble(
            &self,
            send: PowerSend,
            tracker: &TrackerEvents,
        ) -> Result<Vec<Report>, DropReason> {
            PowerSender::assemble(&self.runtime, send, tracker)
        }

        fn outcome(&mut self, at_ms: u64, send: PowerSend, outcome: SendOutcome) {
            PowerSender::outcome(&mut self.runtime, at_ms, send, outcome);
        }
    }

    let features =
        openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Power]);
    let mut tracker = TrackerEvents::with_features(openut_runtime::Config::default(), features);
    let gate = Arc::new(SendGate::with_features(tracker.current(), features));
    let (reports, observed) = mpsc::channel();
    let worker = SendWorker::spawn(Arc::clone(&gate), move || {
        Some(CaptureSink {
            reports,
            succeeds: true,
        })
    })
    .unwrap();
    let mut transport = K4Transport::with_worker(0, gate, worker, CameraRate::Hz50, *b"FR");
    let mut power = ObservedPower {
        runtime: PowerRuntime::new(PowerConfig::default()),
        intents: Vec::new(),
    };
    power
        .runtime
        .set_allowed(0, power_allowed(None, false, transport.active()));
    let initial = tracker.start(0);
    transport.step_with_power(0, 0, &mut tracker, initial, &mut power);
    let mut connection = None;
    for report in fixture() {
        let at_ms = report.mono_us / 1_000;
        let outputs = tracker.report(&report);
        power.runtime.update_connections(at_ms, &tracker);
        connection =
            connection.or_else(|| tracker.setup_connections().into_iter().flatten().next());
        transport.step_with_power(at_ms, 0, &mut tracker, outputs, &mut power);
    }
    let connection = connection.expect("synthetic replay connects a tracker");
    assert!(tracker.power_address(connection).is_some());
    assert!(tracker.setup_address(connection).is_none());
    assert!(transport.active());
    assert!(observed.try_iter().next().is_none());
    let automatic_logs = transport.take_logs();
    assert!(!automatic_logs.is_empty());
    assert!(automatic_logs.iter().all(|log| matches!(
        log.action,
        LogAction::Dropped {
            reason: DropReason::CommandNotAllowed,
            ..
        }
    )));

    let operations = operation_state(&tracker, None, Some(&power.runtime));
    let gate = operation_gate(
        crate::run::operation_scope(features),
        None,
        false,
        true,
        false,
        tracker.has_attached(),
    );
    power.runtime.action_checked(
        1_700,
        PowerAction::Off {
            slot: connection.target.slot,
            conn: connection.conn,
        },
        operations,
        gate,
    );
    assert_eq!(
        power.runtime.view().slots[connection.target.slot.index()],
        PowerState::Busy
    );
    transport.step_with_power(1_700, 0, &mut tracker, Vec::new(), &mut power);
    let [intent] = power.intents.as_slice() else {
        panic!("one real power intent must be queued");
    };
    let intent = *intent;
    let deadline = Instant::now() + LIMIT;
    // Each main-loop tick retires one rejected automatic intent before APF can
    // reach the worker. Continue ticking instead of blocking the sender queue.
    while transport.needs_tick() {
        assert!(
            Instant::now() < deadline,
            "power-only worker did not finish"
        );
        transport.step_with_power(1_701, 0, &mut tracker, Vec::new(), &mut power);
        thread::yield_now();
    }
    assert_eq!(observed.recv_timeout(LIMIT).unwrap(), b"APF");
    assert_eq!(
        transport
            .take_logs()
            .iter()
            .filter(|log| log.id == CommandId::Tc41 && log.action == LogAction::Sent)
            .count(),
        1
    );
    assert!(observed.try_iter().next().is_none());

    let mut leave = fixture().remove(0);
    leave.mono_us = 1_702_000;
    leave.bytes[5] = 1;
    let outputs = tracker.report(&leave);
    power.runtime.update_connections(1_702, &tracker);
    assert!(matches!(
        PowerSender::assemble(&power, intent, &tracker),
        Err(DropReason::Disconnected)
    ));
    transport.step_with_power(1_702, 0, &mut tracker, outputs, &mut power);
    leave.mono_us = 1_703_000;
    leave.bytes[5] = 0;
    tracker.report(&leave);
    let mut data = fixture().remove(1);
    data.mono_us = 1_703_000;
    tracker.report(&data);
    let replacement = tracker.setup_connections()[connection.target.slot.index()].unwrap();
    assert_ne!(replacement.conn, connection.conn);
    assert!(tracker.power_address(replacement).is_some());
    assert!(matches!(
        PowerSender::assemble(&power, intent, &tracker),
        Err(DropReason::Disconnected)
    ));
    power.runtime.update_connections(1_703, &tracker);
    let operations = operation_state(&tracker, None, Some(&power.runtime));
    power.runtime.action_checked(
        1_703,
        PowerAction::Off {
            slot: replacement.target.slot,
            conn: replacement.conn,
        },
        operations,
        gate,
    );
    let replacement_intents = PowerSender::take_sends(&mut power);
    let [replacement_intent] = replacement_intents.as_slice() else {
        panic!("reconnection must produce one real power intent");
    };
    let replacement_intent = *replacement_intent;
    assert!(PowerSender::assemble(&power, replacement_intent, &tracker).is_ok());
    transport.stop_with_power(1_704, &mut tracker, &mut power);
    assert!(matches!(
        PowerSender::assemble(&power, replacement_intent, &tracker),
        Err(DropReason::Disconnected)
    ));
    assert!(observed.try_iter().next().is_none());
}

#[test]
fn real_power_adapter_sends_apf_once_and_matches_disconnect_before_receipt() {
    use openut_runtime::power::{PowerAction, PowerConfig, PowerOutput, PowerState};

    use crate::run::power_io::PowerRuntime;

    let (mut tracker, connection) = connected();
    let mut power = PowerRuntime::new(PowerConfig::default());
    power.set_allowed(100, Ok(()));
    power.update_connections(100, &tracker);
    power.action(
        100,
        PowerAction::Off {
            slot: connection.target.slot,
            conn: connection.conn,
        },
    );
    assert_eq!(
        power.view().slots[connection.target.slot.index()],
        PowerState::Busy
    );
    let gate = Arc::new(SendGate::with_features(
        tracker.current(),
        openut_command::FeatureSet::all().restricted_to(&[
            openut_command::Operation::Tracking,
            openut_command::Operation::Power,
        ]),
    ));
    let (reports, observed) = mpsc::channel();
    let worker = SendWorker::spawn(Arc::clone(&gate), move || {
        Some(CaptureSink {
            reports,
            succeeds: true,
        })
    })
    .unwrap();
    let mut transport = K4Transport::with_worker(0, gate, worker, CameraRate::Hz50, *b"FR");
    transport.step_with_power(100, 0, &mut tracker, Vec::new(), &mut power);
    assert_eq!(observed.recv_timeout(LIMIT).unwrap(), b"APF");

    // The read thread can report a disconnect before the main thread reaps the
    // successful physical receipt. Keep both observations tied to the original conn.
    let mut leave = fixture().remove(0);
    leave.mono_us = 101_000;
    leave.bytes[5] = 1;
    let outputs = tracker.report(&leave);
    power.update_connections(101, &tracker);
    transport.step_with_power(102, 0, &mut tracker, outputs, &mut power);
    let deadline = Instant::now() + LIMIT;
    while transport.needs_tick() {
        assert!(
            Instant::now() < deadline,
            "real adapter did not receive its worker result"
        );
        transport.step_with_power(102, 0, &mut tracker, Vec::new(), &mut power);
        thread::yield_now();
    }
    let marks: Vec<_> = power
        .take_effects()
        .into_iter()
        .filter_map(|effect| match effect {
            PowerOutput::UserPowerOff(mark) => Some(mark),
            _ => None,
        })
        .collect();
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[0].slot, connection.target.slot);
    assert_eq!(marks[0].conn, connection.conn);
    assert_eq!(marks[0].at_ms, 101);
    assert_eq!(marks[0].ordered_at_ms, 102);
    assert_eq!(
        power.view().slots[connection.target.slot.index()],
        PowerState::Idle
    );
    transport.step_with_power(5_000, 0, &mut tracker, Vec::new(), &mut power);
    assert!(observed.try_iter().next().is_none());
    assert!(power.take_effects().is_empty());
}

#[test]
fn a_power_receipt_cannot_consume_a_queued_camera_rates_matching_logical_sequence() {
    use crate::hub_camera_rate::{CameraRate as SelectedRate, Source};
    use crate::paths::TestDirectory;

    struct HeldPowerSink {
        reports: mpsc::Sender<Vec<u8>>,
        resume: mpsc::Receiver<()>,
    }
    impl FeatureSink for HeldPowerSink {
        fn send(&mut self, report: &Report) -> bool {
            let bytes = report.as_bytes_for_transport();
            let command = bytes[12..12 + usize::from(bytes[11])].to_vec();
            self.reports.send(command.clone()).unwrap();
            command != b"APF" || self.resume.recv_timeout(LIMIT).is_ok()
        }
    }

    let directory = TestDirectory::new().unwrap();
    let frequency = FrequencySettings::new(
        Some(directory.0.join("config.toml")),
        SelectedRate::Hz60,
        Source::Hub,
    );
    let (mut tracker, intent) = connected();
    let mut power = TestPower::new(intent);
    let gate = Arc::new(SendGate::with_features(
        tracker.current(),
        openut_command::FeatureSet::all().restricted_to(&[
            openut_command::Operation::Tracking,
            openut_command::Operation::Power,
        ]),
    ));
    let (reports, observed) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let worker = SendWorker::spawn(Arc::clone(&gate), move || {
        Some(HeldPowerSink { reports, resume })
    })
    .unwrap();
    let mut transport = K4Transport::with_worker(0, gate, worker, CameraRate::Hz50, *b"FR")
        .with_frequency(frequency.clone());
    transport.step_with_power(100, 0, &mut tracker, Vec::new(), &mut power);
    assert_eq!(observed.recv_timeout(LIMIT).unwrap(), b"APF");
    let camera = Send {
        seq: intent.seq,
        kind: SendKind::CameraRate,
        reason: SendReason::Initialize,
        target: intent.target,
        valid: intent.validity(),
        at_ms: 101,
    };
    transport.step_with_power(101, 0, &mut tracker, vec![Output::Send(camera)], &mut power);
    frequency.select(50).unwrap();
    release.send(()).unwrap();
    finish(&mut transport, &mut tracker, &mut power);
    assert_eq!(power.receipts, [(intent, SendOutcome::Sent)]);
    assert_eq!(observed.try_iter().collect::<Vec<_>>(), [b"ACF60".to_vec()]);
    assert!(transport.camera_rates.is_empty());
    assert!(
        frequency.snapshot().pending,
        "the connection received the queued 60 Hz"
    );
}
