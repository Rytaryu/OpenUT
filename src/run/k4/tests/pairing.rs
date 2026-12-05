use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use openut_command::{CommandId, Report};
use openut_core::tracker::Serial;
use openut_dongle::decode::SlotStatus;
use openut_runtime::pairing::{
    Pairing, PairingAction, PairingInput, PairingNotice, PairingOutput, PairingState,
};
use openut_runtime::{ConnId, Current, DropReason, Send, SendKind, SendOutcome, Slot};

use crate::dongle_send::gate::HookPoint;
use crate::dongle_send::queue::{CheckSite, LogAction, Mode, QueuePoll};
use crate::dongle_send::{FeatureSink, SendGate, SendQueue, SendWorker, WorkerResult};
use crate::run::display::input::TrackerEvents;
use crate::run::k4::K4Transport;

const WAIT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
enum SlotChange {
    NewConnection,
    StatusOnly,
}

#[derive(Clone, Copy, PartialEq)]
enum Boundary {
    BeforeAcceptance,
    AfterAcceptance,
}

fn detached_pairing() -> (Pairing, Send, Slot) {
    let slot = Slot::new(2).unwrap();
    let conn = ConnId(1);
    let mut pairing = Pairing::new(Default::default());
    for (at, input) in [
        (0, PairingInput::Connected { slot, conn }),
        (
            1,
            PairingInput::Serial {
                slot,
                conn,
                serial: Serial("SYNTHETIC-TRACKER".into()),
            },
        ),
        (2, PairingInput::Disconnected { slot, conn }),
    ] {
        assert!(pairing.apply(at, input, Ok(())).is_empty());
    }
    let action = pairing
        .view()
        .row_unpair_action(&Serial("SYNTHETIC-TRACKER".into()))
        .unwrap();
    let output = pairing.apply(3, PairingInput::Action(action), Ok(()));
    let [PairingOutput::Send(intent)] = output.as_slice() else {
        panic!("expected an unpair intent");
    };
    (pairing, (*intent).into(), slot)
}

fn changed_current(pairing: &mut Pairing, slot: Slot, change: SlotChange) -> Current {
    let mut current = Current::default();
    let input = match change {
        SlotChange::NewConnection => {
            let conn = ConnId(2);
            current.connections[slot.index()] = Some(conn);
            PairingInput::Connected { slot, conn }
        }
        SlotChange::StatusOnly => {
            let mut slots = [SlotStatus {
                status: 3,
                timeout_ms: 0,
                flags: 0,
            }; Slot::COUNT];
            slots[slot.index()] = SlotStatus {
                status: 8,
                timeout_ms: 0,
                flags: 1 << 1,
            };
            PairingInput::Slots(slots)
        }
    };
    assert!(pairing.apply(4, input, Ok(())).is_empty());
    current.with_slot_revisions(pairing.slot_revisions())
}

struct Checkpoint {
    arrived: Sender<()>,
    resume: Receiver<()>,
}

impl Checkpoint {
    fn wait(self) {
        self.arrived.send(()).unwrap();
        self.resume.recv_timeout(WAIT).unwrap();
    }
}

struct UnpairSink {
    after_acceptance: Option<Checkpoint>,
    sent: Sender<()>,
}

impl FeatureSink for UnpairSink {
    fn send(&mut self, report: &Report) -> bool {
        if let Some(checkpoint) = self.after_acceptance.take() {
            checkpoint.wait();
        }
        assert_eq!(report.as_bytes_for_transport()[4..9], [0, 0, 1, 0, 0]);
        self.sent.send(()).unwrap();
        true
    }
}

fn worker_result(worker: &mut SendWorker) -> WorkerResult {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(result) = worker.try_result().unwrap() {
            return result;
        }
        assert!(Instant::now() < deadline, "worker must return its receipt");
        thread::yield_now();
    }
}

#[test]
fn unpair_checks_live_slot_revision_at_the_worker_boundary() {
    for change in [SlotChange::NewConnection, SlotChange::StatusOnly] {
        for boundary in [Boundary::BeforeAcceptance, Boundary::AfterAcceptance] {
            let (mut pairing, send, slot) = detached_pairing();
            assert_eq!(send.id(), CommandId::Dc03e);
            let current = Current::default().with_slot_revisions(pairing.slot_revisions());
            let (arrived_tx, arrived_rx) = mpsc::channel();
            let (resume, resume_rx) = mpsc::channel();
            let checkpoint = Checkpoint {
                arrived: arrived_tx,
                resume: resume_rx,
            };
            let (gate, after_acceptance) = if boundary == Boundary::BeforeAcceptance {
                let before_acceptance = Mutex::new(Some(checkpoint));
                let gate = SendGate::with_hook(
                    current,
                    openut_command::FeatureSet::all().restricted_to(&[
                        openut_command::Operation::Tracking,
                        openut_command::Operation::Pairing,
                    ]),
                    move |point| {
                        if point == HookPoint::BeforeCheckLock {
                            before_acceptance.lock().unwrap().take().unwrap().wait();
                        }
                    },
                );
                (gate, None)
            } else {
                (
                    SendGate::with_features(
                        current,
                        openut_command::FeatureSet::all().restricted_to(&[
                            openut_command::Operation::Tracking,
                            openut_command::Operation::Pairing,
                        ]),
                    ),
                    Some(checkpoint),
                )
            };
            let gate = Arc::new(gate);
            let (sent, physical_calls) = mpsc::channel();
            let mut worker = SendWorker::spawn(Arc::clone(&gate), move || {
                Some(UnpairSink {
                    after_acceptance,
                    sent,
                })
            })
            .unwrap();
            let mut queue = SendQueue::new(
                0,
                Mode::Device,
                openut_command::FeatureSet::all().restricted_to(&[
                    openut_command::Operation::Tracking,
                    openut_command::Operation::Pairing,
                ]),
            );
            assert!(queue.enqueue(send, 3).is_none());
            let QueuePoll::Handoff(request) = queue.poll(&gate, current, 3, |send| {
                let SendKind::Pairing(intent) = send.kind else {
                    return None;
                };
                intent.build().map(|report| vec![report])
            }) else {
                panic!("expected a checked handoff");
            };
            worker.try_submit(*request).unwrap();
            arrived_rx.recv_timeout(WAIT).unwrap();

            let updated = changed_current(&mut pairing, slot, change);
            assert_ne!(updated.slot_revisions, current.slot_revisions);
            assert_eq!(
                updated.connections != current.connections,
                matches!(change, SlotChange::NewConnection)
            );
            assert!(queue.publish(&gate, updated, false, 4).is_empty());
            // Repeat the publication while the same report is paused to test deduplication.
            assert!(queue.publish(&gate, updated, false, 5).is_empty());
            resume.send(()).unwrap();
            let receipt = worker_result(&mut worker);
            let result = queue.finish(receipt.seq, receipt.outcome, 6).unwrap();
            let SendKind::Pairing(intent) = result.send.kind else {
                panic!("expected the original pairing intent");
            };
            pairing.apply(
                6,
                PairingInput::SendOutcome {
                    send: intent,
                    outcome: result.outcome,
                },
                Ok(()),
            );
            let logs = queue.take_logs();
            let actions: Vec<_> = logs.iter().map(|log| log.action).collect();
            if boundary == Boundary::BeforeAcceptance {
                assert!(physical_calls.try_recv().is_err());
                assert_eq!(
                    result.outcome,
                    SendOutcome::Dropped(DropReason::SlotChanged)
                );
                assert_eq!(pairing.view().notice, Some(PairingNotice::TrackerChanged));
                assert_eq!(
                    actions,
                    [LogAction::Dropped {
                        reason: DropReason::SlotChanged,
                        site: CheckSite::Worker,
                    }]
                );
            } else {
                physical_calls.try_recv().unwrap();
                assert!(physical_calls.try_recv().is_err());
                assert_eq!(result.outcome, SendOutcome::Sent);
                assert_eq!(
                    actions,
                    [
                        LogAction::StartedBeforeChange(DropReason::SlotChanged),
                        LogAction::Sent,
                    ]
                );
                assert_eq!(logs[0].at_ms, 4);
            }
            for log in logs {
                let line = log.to_string();
                assert!(line.starts_with(&format!("{} ms DC-03e", log.at_ms)));
                assert!(!line.contains("枠"));
                assert!(!line.contains('?'));
                assert!(!line.contains("SYNTHETIC-TRACKER"));
            }
        }
    }
}

struct QuerySink {
    sent: Sender<[u8; 9]>,
    previous_opcode: Option<u8>,
}

impl FeatureSink for QuerySink {
    fn send(&mut self, report: &Report) -> bool {
        let prefix = report.as_bytes_for_transport()[..9].try_into().unwrap();
        self.previous_opcode = Some(report.as_bytes_for_transport()[0]);
        self.sent.send(prefix).unwrap();
        true
    }

    fn pairing_slots(&mut self) -> Option<[SlotStatus; Slot::COUNT]> {
        assert_eq!(self.previous_opcode.take(), Some(0x1e));
        Some(std::array::from_fn(|index| {
            let paired = index != 1 && index != 4;
            SlotStatus {
                status: if paired { 5 } else { 3 },
                timeout_ms: 0,
                flags: u8::from(paired) << 1,
            }
        }))
    }
}

#[test]
fn pairing_feature_reply_completes_the_original_request_on_the_shared_worker() {
    let mut tracker = TrackerEvents::trial();
    tracker.start(0);
    tracker.enable_pairing();
    assert!(tracker.set_pairing_allowed(0, Ok(())).is_empty());
    let gate = Arc::new(SendGate::with_features(
        tracker.current(),
        openut_command::FeatureSet::all().restricted_to(&[
            openut_command::Operation::Tracking,
            openut_command::Operation::Pairing,
        ]),
    ));
    let (sent, receipts) = mpsc::channel();
    let worker = SendWorker::spawn(Arc::clone(&gate), move || {
        Some(QuerySink {
            sent,
            previous_opcode: None,
        })
    })
    .unwrap();
    let mut transport =
        K4Transport::with_worker(0, gate, worker, openut_command::CameraRate::Hz50, *b"FR");
    let outputs = tracker.pairing_input(1, PairingInput::Action(PairingAction::Open));
    transport.step(1, 0, &mut tracker, outputs);
    let deadline = Instant::now() + WAIT;
    while transport.needs_tick() {
        assert!(Instant::now() < deadline, "pairing did not finish opening");
        transport.step(2, 0, &mut tracker, Vec::new());
        thread::yield_now();
    }
    assert_eq!(tracker.pairing_view().state, PairingState::Open);
    assert!(tracker.pairing_view().waiting);
    assert_eq!(tracker.pairing_view().free, 2);
    assert_eq!(receipts.try_recv().unwrap()[..2], [0x1e, 1]);
    assert_eq!(receipts.try_recv().unwrap(), [0x1d, 9, 0, 1, 0, 1, 0, 0, 1]);
    assert!(receipts.try_recv().is_err());
    let logs = transport.take_logs();
    assert_eq!(
        logs.iter().map(|log| log.id).collect::<Vec<_>>(),
        [CommandId::Dc04, CommandId::Dc03a]
    );
    assert!(logs.iter().all(|log| !log.to_string().contains("枠")));
}
