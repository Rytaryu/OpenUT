//! Owns the read-only dongle handle independently of the output consumer.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TrySendError};
use std::thread;

use openut_dongle::record::RawReport;
use openut_dongle::run::{Clock, ReportSource, SourceItem, Stamp, reader_loop};

const BUFFERED_ITEMS: usize = 64;

pub(super) enum CaptureItem {
    Report(RawReport),
    Idle(Stamp),
}

/// No report is read until all consumer startup work has succeeded.
pub(super) fn capture_prepared<State>(
    source: impl ReportSource + Send,
    clock: impl Clock + Send,
    stop: &AtomicBool,
    on_overflow: impl FnMut(Stamp) + Send,
    prepare: impl FnOnce() -> Result<State, String>,
    consume: impl FnOnce(State, Receiver<CaptureItem>, &AtomicU64) -> Result<(), String>,
) -> Result<(), String> {
    let prepared = prepare()?;
    capture(source, clock, stop, on_overflow, |stream, dropped| {
        consume(prepared, stream, dropped)
    })
}

/// Stop accepting new reads and consume the queued items in reader order.
pub(super) fn drain_after_stop(
    stop: &AtomicBool,
    stream: &Receiver<CaptureItem>,
    pending: Option<CaptureItem>,
    mut record: impl FnMut(&CaptureItem) -> Result<(), String>,
) -> Result<(), String> {
    stop.store(true, Ordering::Relaxed);
    for item in pending.into_iter().chain(stream) {
        record(&item)?;
    }
    Ok(())
}

/// The reader reports dropped reports to the overflow hook before updating the count.
pub(super) fn capture(
    source: impl ReportSource + Send,
    clock: impl Clock + Send,
    stop: &AtomicBool,
    mut on_overflow: impl FnMut(Stamp) + Send,
    consume: impl FnOnce(Receiver<CaptureItem>, &AtomicU64) -> Result<(), String>,
) -> Result<(), String> {
    let dropped = AtomicU64::new(0);
    let reader_dropped = &dropped;
    thread::scope(|scope| {
        let (sender, stream) = mpsc::sync_channel(BUFFERED_ITEMS);
        let reader = thread::Builder::new()
            .spawn_scoped(scope, move || {
                let mut result = Ok(());
                reader_loop(
                    source,
                    clock,
                    |item| {
                        // A terminal outcome is returned by the worker after
                        // the handle closes, even when the queue is full.
                        let item = match item {
                            SourceItem::Report(report) => CaptureItem::Report(report),
                            SourceItem::Idle(at) => CaptureItem::Idle(at),
                            SourceItem::Removed(_) => {
                                result = Err("ドングルとの接続が切れました。".to_owned());
                                return false;
                            }
                            SourceItem::ReadError { os_code, .. } => {
                                result = Err(format!(
                                    "ドングルの読み取りに失敗しました（エラーコード {os_code}）。"
                                ));
                                return false;
                            }
                        };
                        match sender.try_send(item) {
                            Ok(()) | Err(TrySendError::Full(CaptureItem::Idle(_))) => true,
                            Err(TrySendError::Full(CaptureItem::Report(report))) => {
                                on_overflow(Stamp {
                                    mono_us: report.mono_us,
                                    wall_ms: report.wall_ms,
                                });
                                reader_dropped.fetch_add(1, Ordering::Relaxed);
                                true
                            }
                            Err(TrySendError::Disconnected(_)) => false,
                        }
                    },
                    stop,
                );
                result
            })
            .map_err(|_| "ドングルの読み取りを開始できませんでした。".to_owned())?;
        let request_stop = StopOnDrop(stop);
        let result = consume(stream, &dropped);
        drop(request_stop);
        let read_result = reader
            .join()
            .unwrap_or_else(|_| Err("ドングルの読み取りが中断されました。".to_owned()));
        // Keep the cause of a reader shutdown if the output also fails.
        read_result.and(result)
    })
}

struct StopOnDrop<'a>(&'a AtomicBool);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use std::io::{self, Write};
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    use openut_dongle::run::{ReadOutcome, SystemClock};

    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(2);

    struct FakeSource {
        fail_after: Option<usize>,
        idle_at: Option<usize>,
        wait_for_writer: Option<Receiver<()>>,
        reads: Arc<AtomicUsize>,
        closed: mpsc::Sender<()>,
    }

    impl ReportSource for FakeSource {
        fn read_timeout(&mut self, _: Duration) -> ReadOutcome {
            let iteration = self.reads.fetch_add(1, Ordering::Relaxed) + 1;
            if iteration == 2
                && let Some(writer_blocked) = self.wait_for_writer.take()
            {
                writer_blocked
                    .recv_timeout(TIMEOUT)
                    .expect("blocked output");
            }
            if self.fail_after == Some(iteration) {
                return ReadOutcome::ReadError(42);
            }
            if self.idle_at == Some(iteration) {
                ReadOutcome::Idle
            } else if self.fail_after.is_some() {
                ReadOutcome::Report(Vec::new())
            } else {
                thread::sleep(Duration::from_millis(1));
                ReadOutcome::Idle
            }
        }
    }

    impl Drop for FakeSource {
        fn drop(&mut self) {
            let _ = self.closed.send(());
        }
    }

    struct StalledWriter {
        entered: mpsc::Sender<()>,
        release: Receiver<()>,
    }

    #[test]
    fn consumer_preparation_finishes_before_an_immediate_400_hz_stream_is_read() {
        struct PacedReports {
            prepared: Arc<AtomicBool>,
            reports: Arc<AtomicUsize>,
            consumed: Receiver<()>,
        }

        impl ReportSource for PacedReports {
            fn read_timeout(&mut self, _: Duration) -> ReadOutcome {
                assert!(
                    self.prepared.load(Ordering::Acquire),
                    "read before consumer preparation"
                );
                let reports = self.reports.load(Ordering::Relaxed);
                if reports >= 400 {
                    thread::sleep(Duration::from_millis(1));
                    return ReadOutcome::Idle;
                }
                // Wait for reports 1..399 to be consumed; the clock supplies
                // the 400 Hz cadence independently of thread scheduling.
                if reports > 0 {
                    self.consumed
                        .recv_timeout(TIMEOUT)
                        .expect("prior report consumed");
                }
                self.reports.fetch_add(1, Ordering::Relaxed);
                ReadOutcome::Report(Vec::new())
            }
        }

        struct ReportClock(u64);
        impl Clock for ReportClock {
            fn now(&mut self) -> Stamp {
                self.0 += 2500;
                Stamp {
                    mono_us: self.0,
                    wall_ms: i64::try_from(self.0 / 1000).unwrap(),
                }
            }
        }

        let prepared = Arc::new(AtomicBool::new(false));
        let reports = Arc::new(AtomicUsize::new(0));
        let (report_consumed, consumed) = mpsc::channel();
        let source = PacedReports {
            prepared: Arc::clone(&prepared),
            reports: Arc::clone(&reports),
            consumed,
        };
        let stop = AtomicBool::new(false);
        capture_prepared(
            source,
            ReportClock(0),
            &stop,
            |_| panic!("a ready consumer must keep up with the startup stream"),
            || {
                // At 400 Hz, this delay would exceed the 64-item queue if the
                // reader were started before SteamVR/output preparation.
                thread::sleep(Duration::from_millis(200));
                assert_eq!(reports.load(Ordering::Relaxed), 0);
                prepared.store(true, Ordering::Release);
                Ok(400)
            },
            |count, stream, dropped| {
                for index in 1..=count {
                    let CaptureItem::Report(report) = stream.recv_timeout(TIMEOUT).unwrap() else {
                        panic!("expected a report")
                    };
                    assert_eq!(report.mono_us, index * 2500);
                    report_consumed.send(()).unwrap();
                }
                stop.store(true, Ordering::Relaxed);
                assert_eq!(dropped.load(Ordering::Relaxed), 0);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(reports.load(Ordering::Relaxed), 400);
    }

    #[test]
    fn failed_consumer_preparation_does_not_start_the_reader() {
        let reads = Arc::new(AtomicUsize::new(0));
        let (closed, handle_closed) = mpsc::channel();
        let source = FakeSource {
            fail_after: None,
            idle_at: None,
            wait_for_writer: None,
            reads: Arc::clone(&reads),
            closed,
        };
        let error = capture_prepared(
            source,
            SystemClock::new(),
            &AtomicBool::new(false),
            |_| {},
            || Err::<(), _>("synthetic preparation failed".to_owned()),
            |(), _, _| panic!("consumer must not run after failed preparation"),
        )
        .unwrap_err();
        assert_eq!(error, "synthetic preparation failed");
        assert_eq!(reads.load(Ordering::Relaxed), 0);
        handle_closed.recv_timeout(TIMEOUT).unwrap();
    }

    impl Write for StalledWriter {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            self.entered.send(()).map_err(io::Error::other)?;
            self.release
                .recv_timeout(TIMEOUT)
                .map_err(io::Error::other)?;
            Err(io::Error::other("blocked output closed"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_read_handle_closes_while_output_is_blocked() {
        for fail_after in [None, Some(BUFFERED_ITEMS + 3)] {
            let (entered, writing) = mpsc::channel();
            let (release, released) = mpsc::channel();
            let (burst, writer_blocked) = mpsc::channel();
            let (closed, handle_closed) = mpsc::channel();
            let stop = Arc::new(AtomicBool::new(false));
            let reads = Arc::new(AtomicUsize::new(0));
            let source = FakeSource {
                fail_after,
                idle_at: None,
                wait_for_writer: fail_after.map(|_| writer_blocked),
                reads: Arc::clone(&reads),
                closed,
            };
            let reader_stop = Arc::clone(&stop);
            let runner = thread::spawn(move || {
                capture(
                    source,
                    SystemClock::new(),
                    &reader_stop,
                    |_| {},
                    |stream, _| {
                        let received = stream.recv_timeout(TIMEOUT).expect("first update");
                        let at = match (fail_after, received) {
                            (Some(_), CaptureItem::Report(report)) => report.mono_us,
                            (None, CaptureItem::Idle(at)) => at.mono_us,
                            _ => panic!("unexpected first update"),
                        };
                        StalledWriter {
                            entered,
                            release: released,
                        }
                        .write_all(format!("progress at {at}").as_bytes())
                        .map_err(|error| error.to_string())
                    },
                )
            });

            writing
                .recv_timeout(TIMEOUT)
                .expect("writer reached the blocked call");
            if fail_after.is_none() {
                stop.store(true, Ordering::Relaxed);
            } else {
                burst.send(()).unwrap();
            }
            handle_closed
                .recv_timeout(TIMEOUT)
                .expect("read handle closed before output was released");
            assert!(!runner.is_finished());
            if let Some(expected) = fail_after {
                assert_eq!(reads.load(Ordering::Relaxed), expected);
            }
            release.send(()).unwrap();
            let error = runner.join().unwrap().unwrap_err();
            match fail_after {
                Some(_) => assert!(error.contains("42")),
                None => assert_eq!(error, "blocked output closed"),
            }
        }
    }

    #[test]
    fn report_overflow_closes_the_gate_while_output_is_blocked() {
        use std::sync::Mutex;
        use std::time::Instant;

        use openut_command::{
            CommandId, FwStage, Report, TrackerAddress, TrackerCommand, tracker_builder,
        };
        use openut_dongle::record::TrackerLabel;
        use openut_runtime::{
            ConnId, Current, DropReason, Send, SendKind, SendOutcome, SendReason,
            SendSeq as IntentSeq, Slot, Target, Validity,
        };

        use crate::dongle_send::gate::HookPoint;
        use crate::dongle_send::{FeatureSink, Handed, SendGate, SendSeq, SendWorker};
        use crate::run::send_safety::{SafetyReason, SendSafety, StopNotice};

        struct StepClock(usize);

        impl Clock for StepClock {
            fn now(&mut self) -> Stamp {
                self.0 += 1;
                stamp(self.0)
            }
        }

        struct FakeSink(Arc<AtomicUsize>);

        impl FeatureSink for FakeSink {
            fn send(&mut self, _: &Report) -> bool {
                self.0.fetch_add(1, Ordering::Relaxed);
                true
            }
        }

        fn stamp(read: usize) -> Stamp {
            Stamp {
                mono_us: u64::try_from(read).unwrap() * 1_000,
                wall_ms: i64::try_from(read).unwrap() + 100,
            }
        }

        let (gate_check, checking) = mpsc::channel();
        let (permit_check, permission) = mpsc::channel();
        let permission = Mutex::new(permission);
        let mut current = Current::default();
        current.connections[0] = Some(ConnId(1));
        let gate = Arc::new(SendGate::with_hook(
            current,
            openut_command::FeatureSet::all(),
            move |point| {
                if point == HookPoint::BeforeCheckLock {
                    gate_check.send(()).unwrap();
                    permission.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
                }
            },
        ));
        let sink_calls = Arc::new(AtomicUsize::new(0));
        let calls = Arc::clone(&sink_calls);
        let mut worker =
            SendWorker::spawn(Arc::clone(&gate), move || Some(FakeSink(calls))).unwrap();
        let send = Send {
            seq: IntentSeq(1),
            at_ms: 0,
            kind: SendKind::Fw2,
            reason: SendReason::Initialize,
            target: Target {
                slot: Slot::new(0).unwrap(),
                label: TrackerLabel('A'),
            },
            valid: Validity::Connection {
                conn: ConnId(1),
                host: None,
                wifi: None,
            },
        };
        worker
            .try_submit(Handed {
                seq: SendSeq(1),
                send,
                report: tracker_builder(CommandId::Tc09)
                    .unwrap()
                    .build(
                        TrackerAddress::from_bytes([0, 0, 0, 0, 1]),
                        TrackerCommand::FwStage(FwStage::BeforeTracking),
                    )
                    .unwrap()
                    .remove(0),
            })
            .unwrap();
        checking.recv_timeout(TIMEOUT).expect("pending gate check");

        let (entered, writing) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let (burst, writer_blocked) = mpsc::channel();
        let (closed, handle_closed) = mpsc::channel();
        let (overflow, overflows) = mpsc::channel();
        let reads = Arc::new(AtomicUsize::new(0));
        let safety = Arc::new(SendSafety::new(gate));
        let reader_safety = Arc::clone(&safety);
        // The writer consumes one report, then 64 fill the queue. A full idle
        // update precedes two dropped reports and a terminal read error.
        let first_overflow = BUFFERED_ITEMS + 3;
        let terminal = first_overflow + 2;
        let source = FakeSource {
            fail_after: Some(terminal),
            idle_at: Some(first_overflow - 1),
            wait_for_writer: Some(writer_blocked),
            reads: Arc::clone(&reads),
            closed,
        };
        let runner = thread::spawn(move || {
            capture(
                source,
                StepClock(0),
                &AtomicBool::new(false),
                |at| {
                    reader_safety.trip(at.mono_us / 1_000, SafetyReason::CaptureOverflow);
                    overflow.send(at).unwrap();
                },
                |stream, dropped| {
                    assert!(matches!(
                        stream.recv_timeout(TIMEOUT).expect("first report"),
                        CaptureItem::Report(_)
                    ));
                    let error = StalledWriter {
                        entered,
                        release: released,
                    }
                    .write_all(b"progress")
                    .unwrap_err();
                    assert_eq!(dropped.load(Ordering::Relaxed), 2);
                    Err(error.to_string())
                },
            )
        });
        writing.recv_timeout(TIMEOUT).expect("blocked output");
        burst.send(()).unwrap();
        for read in first_overflow..terminal {
            assert_eq!(overflows.recv_timeout(TIMEOUT).unwrap(), stamp(read));
        }
        assert_eq!(
            safety.notice(),
            Some(StopNotice {
                at_ms: stamp(first_overflow).mono_us / 1_000,
                reason: SafetyReason::CaptureOverflow,
                started: None,
            })
        );
        handle_closed
            .recv_timeout(TIMEOUT)
            .expect("source continued after overflow");
        assert_eq!(reads.load(Ordering::Relaxed), terminal);

        permit_check.send(()).unwrap();
        let deadline = Instant::now() + TIMEOUT;
        let result = loop {
            if let Some(result) = worker.try_result().unwrap() {
                break result;
            }
            assert!(Instant::now() < deadline, "pending gate check timed out");
            thread::yield_now();
        };
        assert_eq!(result.outcome, SendOutcome::Dropped(DropReason::Stopped));
        assert_eq!(sink_calls.load(Ordering::Relaxed), 0);
        assert!(!runner.is_finished());

        release.send(()).unwrap();
        assert!(runner.join().unwrap().unwrap_err().contains("42"));
    }
}
