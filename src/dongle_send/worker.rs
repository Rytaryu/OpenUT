//! Execute checked sends on the thread that owns the sender.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::thread;
use std::time::Instant;

use openut_command::CommandId;
use openut_runtime::wake::ReceivedSlots;
use openut_runtime::{Send, SendKind, SendOutcome};

use super::{FeatureSink, Handed, SendGate, SendSeq};

#[derive(Debug, Eq, PartialEq)]
pub enum WorkerStartError {
    Spawn,
    Open,
}

#[derive(Debug, Eq, PartialEq)]
pub enum SubmitError {
    Busy,
    Unavailable,
}

#[derive(Debug, Eq, PartialEq)]
pub struct WorkerClosed;

/// Only send metadata and the result cross back to the caller.
#[derive(Debug, Eq, PartialEq)]
pub struct WorkerResult {
    pub seq: SendSeq,
    pub send: Send,
    pub outcome: SendOutcome,
    pub wake_sent_at_us: Option<u64>,
    pub pairing_slots: Option<ReceivedSlots>,
}

/// Dropping the worker closes its request channel without waiting for HID I/O.
pub struct SendWorker {
    requests: SyncSender<Handed>,
    results: Receiver<WorkerResult>,
    in_flight: bool,
    closed: Arc<AtomicBool>,
}

struct CloseOnDrop(Arc<AtomicBool>);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

impl SendWorker {
    /// Wait for startup to open the sink. The sink is created and dropped on the worker thread.
    pub fn spawn<S>(
        gate: Arc<SendGate>,
        open: impl FnOnce() -> Option<S> + std::marker::Send + 'static,
    ) -> Result<Self, WorkerStartError>
    where
        S: FeatureSink,
    {
        let origin = Instant::now();
        Self::spawn_with_clock(
            gate,
            move || u64::try_from(origin.elapsed().as_micros()).unwrap_or(u64::MAX),
            open,
        )
    }

    /// The clock must have the same monotonic origin as the dongle reader.
    pub fn spawn_with_clock<S>(
        gate: Arc<SendGate>,
        now_us: impl Fn() -> u64 + std::marker::Send + 'static,
        open: impl FnOnce() -> Option<S> + std::marker::Send + 'static,
    ) -> Result<Self, WorkerStartError>
    where
        S: FeatureSink,
    {
        let (requests, incoming) = mpsc::sync_channel::<Handed>(1);
        let (outgoing, results) = mpsc::channel();
        let (ready, opening) = mpsc::sync_channel(0);
        let closed = Arc::new(AtomicBool::new(false));
        let worker_closed = Arc::clone(&closed);
        let thread = thread::Builder::new()
            .name("openut-dongle-send".into())
            .spawn(move || {
                // Declared before the sink so unwinding also closes the handle first.
                let _closed = CloseOnDrop(worker_closed);
                let Some(mut sink) = open() else {
                    return;
                };
                if ready.send(()).is_err() {
                    return;
                }
                while let Ok(handed) = incoming.recv() {
                    let seq = handed.seq;
                    let send = handed.send;
                    let wake_query = matches!(send.kind, SendKind::Wake(intent) if intent.id() == CommandId::Dc04w);
                    let mut wake_sent_at_us = None;
                    let outcome = gate.send_checked_observing(&mut sink, handed, || {
                        if wake_query {
                            wake_sent_at_us = Some(now_us());
                        }
                    });
                    let pairing_slots = (outcome == SendOutcome::Sent
                        && (wake_query || matches!(send.kind, SendKind::Pairing(intent) if intent.id == CommandId::Dc04)))
                    .then(|| sink.timed_pairing_slots(&now_us))
                    .flatten();
                    if outgoing
                        .send(WorkerResult {
                            seq,
                            send,
                            outcome,
                            wake_sent_at_us,
                            pairing_slots,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .map_err(|_| WorkerStartError::Spawn)?;
        drop(thread);
        opening.recv().map_err(|_| WorkerStartError::Open)?;
        Ok(Self {
            requests,
            results,
            in_flight: false,
            closed,
        })
    }

    /// Becomes true only after the owning thread has dropped its device handle.
    /// Keeping this signal does not make ordinary worker shutdown blocking.
    pub fn closed_signal(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.closed)
    }

    /// Accept at most one report until its result is taken.
    pub fn try_submit(&mut self, handed: Handed) -> Result<(), SubmitError> {
        if self.in_flight {
            return Err(SubmitError::Busy);
        }
        self.requests
            .try_send(handed)
            .map_err(|error| match error {
                TrySendError::Full(_) => SubmitError::Busy,
                TrySendError::Disconnected(_) => SubmitError::Unavailable,
            })?;
        self.in_flight = true;
        Ok(())
    }

    pub fn try_result(&mut self) -> Result<Option<WorkerResult>, WorkerClosed> {
        match self.results.try_recv() {
            Ok(result) => {
                self.in_flight = false;
                Ok(Some(result))
            }
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => {
                self.in_flight = false;
                Err(WorkerClosed)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;
    use std::thread::{self, ThreadId};
    use std::time::Duration;
    use std::time::Instant;

    use openut_command::Report;
    use openut_runtime::Current;

    use super::{FeatureSink, SendGate, SendWorker, WorkerStartError};

    struct NoSendSink {
        _thread_local: Rc<()>,
        closed: mpsc::Sender<ThreadId>,
    }

    impl Drop for NoSendSink {
        fn drop(&mut self) {
            self.closed.send(thread::current().id()).unwrap();
        }
    }

    impl FeatureSink for NoSendSink {
        fn send(&mut self, _: &Report) -> bool {
            panic!("lifecycle test must not send a report");
        }
    }

    #[test]
    fn opens_and_closes_even_a_non_send_sink_on_the_worker() {
        let (opened, open_thread) = mpsc::channel();
        let (closed, close_thread) = mpsc::channel();
        let gate = Arc::new(SendGate::with_features(
            Current::default(),
            openut_command::FeatureSet::all(),
        ));
        let worker = SendWorker::spawn(gate, move || {
            opened.send(thread::current().id()).unwrap();
            Some(NoSendSink {
                _thread_local: Rc::new(()),
                closed,
            })
        })
        .unwrap();

        drop(worker);
        let open_thread = open_thread.recv_timeout(Duration::from_secs(5)).unwrap();
        let close_thread = close_thread.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(open_thread, close_thread);
        assert_ne!(open_thread, thread::current().id());
    }

    #[test]
    fn open_failure_returns_only_a_startup_reason() {
        let gate = Arc::new(SendGate::with_features(
            Current::default(),
            openut_command::FeatureSet::all(),
        ));
        assert!(matches!(
            SendWorker::spawn(gate, || None::<NoSendSink>),
            Err(WorkerStartError::Open)
        ));
    }

    #[test]
    fn the_close_signal_waits_for_the_sink_destructor_without_blocking_drop() {
        struct ClosingSink {
            entered: mpsc::Sender<()>,
            release: mpsc::Receiver<()>,
        }
        impl FeatureSink for ClosingSink {
            fn send(&mut self, _: &Report) -> bool {
                panic!("lifecycle test does not send");
            }
        }
        impl Drop for ClosingSink {
            fn drop(&mut self) {
                self.entered.send(()).unwrap();
                self.release.recv().unwrap();
            }
        }
        let (entered, closing) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let worker = SendWorker::spawn(
            Arc::new(SendGate::with_features(
                Current::default(),
                openut_command::FeatureSet::all(),
            )),
            move || {
                Some(ClosingSink {
                    entered,
                    release: released,
                })
            },
        )
        .unwrap();
        let closed = worker.closed_signal();
        assert!(!closed.load(Ordering::Acquire));
        drop(worker);
        closing.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!closed.load(Ordering::Acquire), "handle is still closing");
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !closed.load(Ordering::Acquire) {
            assert!(Instant::now() < deadline, "worker failed to signal close");
            thread::yield_now();
        }
    }

    mod trial {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::mpsc;
        use std::thread;
        use std::time::{Duration, Instant};

        use openut_command::{
            CommandId, FwStage, Report, TrackerAddress, TrackerCommand, tracker_builder,
        };
        use openut_dongle::record::TrackerLabel;
        use openut_runtime::{
            ConnId, Current, DropReason, Send, SendKind, SendOutcome, SendReason,
            SendSeq as IntentSeq, Slot, Target, Validity,
        };

        use super::{FeatureSink, SendGate, SendWorker};
        use crate::dongle_send::{Handed, SendSeq, SubmitError, WorkerResult};

        struct FailingSink(Arc<AtomicUsize>);

        impl FeatureSink for FailingSink {
            fn send(&mut self, _: &Report) -> bool {
                self.0.fetch_add(1, Ordering::Relaxed);
                false
            }
        }

        struct BlockingSink {
            entered: mpsc::Sender<()>,
            release: mpsc::Receiver<()>,
        }

        impl FeatureSink for BlockingSink {
            fn send(&mut self, _: &Report) -> bool {
                self.entered.send(()).unwrap();
                self.release.recv().unwrap();
                true
            }
        }

        fn handed(seq: u64) -> Handed {
            let report = tracker_builder(CommandId::Tc09)
                .expect("offline command builder")
                .build(
                    TrackerAddress::from_bytes([0, 0, 0, 0, 1]),
                    TrackerCommand::FwStage(FwStage::BeforeTracking),
                )
                .expect("assemble synthetic report")
                .remove(0);
            Handed {
                seq: SendSeq(seq),
                send: Send {
                    seq: IntentSeq(seq),
                    at_ms: 0,
                    kind: SendKind::Fw2,
                    reason: SendReason::HostSelected,
                    target: Target {
                        slot: Slot::new(0).unwrap(),
                        label: TrackerLabel('A'),
                    },
                    valid: Validity::Connection {
                        conn: ConnId(1),
                        host: None,
                        wifi: None,
                    },
                },
                report,
            }
        }

        fn result(worker: &mut SendWorker) -> WorkerResult {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(result) = worker.try_result().unwrap() {
                    return result;
                }
                assert!(Instant::now() < deadline, "worker result timed out");
                thread::sleep(Duration::from_millis(1));
            }
        }

        #[test]
        fn returns_one_result_for_each_accepted_report_and_does_not_retry() {
            let mut current = Current::default();
            current.connections[0] = Some(ConnId(1));
            let gate = Arc::new(SendGate::with_features(
                current,
                openut_command::FeatureSet::all(),
            ));
            let calls = Arc::new(AtomicUsize::new(0));
            let sink_calls = Arc::clone(&calls);
            let mut worker =
                SendWorker::spawn(Arc::clone(&gate), move || Some(FailingSink(sink_calls)))
                    .unwrap();

            let first = handed(1);
            let first_send = first.send;
            worker.try_submit(first).unwrap();
            assert_eq!(worker.try_submit(handed(2)), Err(SubmitError::Busy));
            assert_eq!(
                result(&mut worker),
                WorkerResult {
                    seq: SendSeq(1),
                    send: first_send,
                    outcome: SendOutcome::Failed,
                    wake_sent_at_us: None,
                    pairing_slots: None,
                }
            );
            assert!(worker.try_result().unwrap().is_none());

            gate.publish(current, true).unwrap();
            worker.try_submit(handed(3)).unwrap();
            let stopped = result(&mut worker);
            assert_eq!(stopped.seq, SendSeq(3));
            assert_eq!(stopped.outcome, SendOutcome::Dropped(DropReason::Stopped));
            drop(worker);
            assert_eq!(calls.load(Ordering::Relaxed), 1);
        }

        #[test]
        fn dropping_worker_does_not_wait_for_a_blocked_sink() {
            let (entered, sending) = mpsc::channel();
            let (release, wait_for_release) = mpsc::channel();
            let first = handed(1);
            let mut current = Current::default();
            current.connections[0] = Some(ConnId(1));
            let gate = Arc::new(SendGate::with_features(
                current,
                openut_command::FeatureSet::all(),
            ));
            let mut worker = SendWorker::spawn(gate, move || {
                Some(BlockingSink {
                    entered,
                    release: wait_for_release,
                })
            })
            .unwrap();

            worker.try_submit(first).unwrap();
            sending.recv_timeout(Duration::from_secs(5)).unwrap();
            let closed = worker.closed_signal();
            let (dropped, wait_for_drop) = mpsc::channel();
            thread::spawn(move || {
                drop(worker);
                dropped.send(()).unwrap();
            });
            let result = wait_for_drop.recv_timeout(Duration::from_secs(5));
            assert!(!closed.load(Ordering::Acquire));
            release.send(()).unwrap();
            result.unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while !closed.load(Ordering::Acquire) {
                assert!(Instant::now() < deadline, "blocked sender failed to close");
                thread::yield_now();
            }
        }

        #[test]
        fn a_panicking_sender_signals_only_after_its_sink_is_dropped() {
            struct PanickingSink(Arc<AtomicBool>);
            impl FeatureSink for PanickingSink {
                fn send(&mut self, _: &Report) -> bool {
                    panic!("synthetic sender panic");
                }
            }
            impl Drop for PanickingSink {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Release);
                }
            }
            let sink_closed = Arc::new(AtomicBool::new(false));
            let closed_on_worker = Arc::clone(&sink_closed);
            let mut current = Current::default();
            current.connections[0] = Some(ConnId(1));
            let mut worker = SendWorker::spawn(
                Arc::new(SendGate::with_features(
                    current,
                    openut_command::FeatureSet::all(),
                )),
                move || Some(PanickingSink(closed_on_worker)),
            )
            .unwrap();
            let closed = worker.closed_signal();
            worker.try_submit(handed(1)).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while !closed.load(Ordering::Acquire) {
                assert!(
                    Instant::now() < deadline,
                    "panicking sender failed to close"
                );
                thread::yield_now();
            }
            assert!(sink_closed.load(Ordering::Acquire));
        }
    }
}
