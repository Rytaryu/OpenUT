use super::TrialGuard;

const CHECK_MS: u64 = 250;

#[test]
fn refuses_to_start_if_the_server_is_running() {
    let mut probes = 0;
    assert!(
        TrialGuard::start(70, CHECK_MS, || {
            probes += 1;
            true
        })
        .is_none()
    );
    assert_eq!(probes, 1);
}

#[test]
fn checks_on_the_clock_and_revokes_only_once() {
    let mut guard = TrialGuard::start(70, CHECK_MS, || false).unwrap();
    assert_eq!(guard.ms_until_check(319), 1);
    assert!(!guard.poll(319, || panic!("check is not due")));
    assert!(!guard.poll(320, || false));

    let appeared_at_ms = 321;
    let detected_at_ms = 570;
    assert!(!guard.poll(detected_at_ms - 1, || panic!("check is not due")));
    assert_eq!(guard.ms_until_check(detected_at_ms), 0);
    assert!(guard.poll(detected_at_ms, || detected_at_ms >= appeared_at_ms));
    assert!(detected_at_ms - appeared_at_ms <= CHECK_MS);
    assert!(!guard.poll(820, || panic!("trial sending already stopped")));
}

#[cfg(feature = "unverified-commands")]
mod races {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use openut_command::{Report, TrackerAddress, TrackerCommand, tracker_builder};
    use openut_dongle::record::TrackerLabel;
    use openut_runtime::{
        ConnId, Current, DropReason, Send, SendKind, SendOutcome, SendReason, SendSeq, Slot,
        Target, Validity,
    };

    use crate::dongle_send::gate::{HookPoint, Started};
    use crate::dongle_send::queue::{LogAction, Mode, QueuePoll, SendResult};
    use crate::dongle_send::{FeatureSink, SendGate, SendQueue};

    use super::{CHECK_MS, TrialGuard};

    const TIMEOUT: Duration = Duration::from_secs(5);

    struct TestControl {
        reached: Receiver<()>,
        resume: Sender<()>,
    }

    impl TestControl {
        fn wait(&self) {
            self.reached.recv_timeout(TIMEOUT).unwrap();
        }

        fn resume(&self) {
            self.resume.send(()).unwrap();
        }
    }

    struct Checkpoint {
        reached: Sender<()>,
        resume: Mutex<Option<Receiver<()>>>,
    }

    impl Checkpoint {
        fn pair() -> (TestControl, Self) {
            let (signal, reached) = channel();
            let (resume, wait) = channel();
            (
                TestControl { reached, resume },
                Self {
                    reached: signal,
                    resume: Mutex::new(Some(wait)),
                },
            )
        }

        fn pause_once(&self) {
            let resume = self.resume.lock().unwrap().take();
            if let Some(resume) = resume {
                self.reached.send(()).unwrap();
                resume.recv_timeout(TIMEOUT).unwrap();
            }
        }
    }

    #[derive(Default)]
    struct Sink {
        entry: Option<Checkpoint>,
        calls: usize,
    }

    impl FeatureSink for Sink {
        fn send(&mut self, _: &Report) -> bool {
            if let Some(entry) = &self.entry {
                entry.pause_once();
            }
            self.calls += 1;
            true
        }
    }

    fn intent(seq: u64) -> Send {
        Send {
            seq: SendSeq(seq),
            kind: SendKind::Atw,
            reason: SendReason::Initialize,
            at_ms: 0,
            target: Target {
                slot: Slot::new(0).unwrap(),
                label: TrackerLabel('A'),
            },
            valid: Validity {
                conn: ConnId(7),
                host: None,
                wifi: None,
            },
        }
    }

    fn assemble(send: Send) -> Option<Vec<Report>> {
        tracker_builder(send.id())?
            .build(
                TrackerAddress::from_bytes([0, 0, 0, 0, 1]),
                TrackerCommand::Atw,
            )
            .ok()
    }

    #[derive(Clone, Copy, Debug)]
    enum Boundary {
        BeforeCheck,
        WithLock,
        ClearFirst,
        BeforeHid,
    }

    fn exercise(boundary: Boundary, expect_started: bool, expect_calls: usize) {
        let (check_control, check) = Checkpoint::pair();
        let (clear_control, clear) = Checkpoint::pair();
        let (publish_control, publish) = Checkpoint::pair();
        let (sink_control, sink_entry) = Checkpoint::pair();
        let current = Current {
            connections: [Some(ConnId(7)), None, None, None, None],
            ..Current::default()
        };
        let publishing_stop = Arc::new(AtomicBool::new(false));
        let hook_is_stopping = Arc::clone(&publishing_stop);
        let gate = Arc::new(SendGate::with_hook(current, move |point| match point {
            HookPoint::BeforeCheckLock if matches!(boundary, Boundary::BeforeCheck) => {
                check.pause_once();
            }
            HookPoint::BeforeCheck
                if matches!(boundary, Boundary::WithLock | Boundary::ClearFirst) =>
            {
                check.pause_once();
            }
            HookPoint::AfterClear if matches!(boundary, Boundary::ClearFirst) => {
                clear.pause_once();
            }
            HookPoint::BeforePublishLock if hook_is_stopping.load(Ordering::Relaxed) => {
                publish.pause_once();
            }
            _ => {}
        }));

        let mut guard = TrialGuard::start(0, CHECK_MS, || false).unwrap();
        let mut queue = SendQueue::new(10, Mode::Device);
        let first = intent(1);
        let second = intent(2);
        assert_eq!(queue.enqueue(first, 0), None);
        assert_eq!(queue.enqueue(second, 0), None);
        let QueuePoll::Handoff(handed) = queue.poll(&gate, current, 0, assemble) else {
            panic!("first report should be handed off");
        };
        let seq = handed.seq;

        let check_gate = Arc::clone(&gate);
        let worker = thread::spawn(move || {
            let mut sink = Sink {
                entry: matches!(boundary, Boundary::WithLock | Boundary::BeforeHid)
                    .then_some(sink_entry),
                calls: 0,
            };
            let outcome = check_gate.send_checked(&mut sink, handed);
            (outcome, sink.calls)
        });
        if matches!(boundary, Boundary::BeforeHid) {
            sink_control.wait();
        } else {
            check_control.wait();
        }

        let publish_gate = Arc::clone(&gate);
        let (result, stopped) = channel();
        let publisher = thread::spawn(move || {
            let appeared_at_ms = 1;
            assert!(!guard.poll(CHECK_MS - 1, || panic!("check is not due")));
            assert!(guard.poll(CHECK_MS, || CHECK_MS >= appeared_at_ms));
            publishing_stop.store(true, Ordering::Relaxed);
            // The run loop publishes the stop immediately when the probe revokes permission.
            let dropped = queue.publish(&publish_gate, current, true, CHECK_MS);
            // The worker is still at the same boundary, so this second publication observes
            // exactly the marker used by the first one to write its log.
            let started = publish_gate.publish(current, true).unwrap().started;
            assert!(result.send((queue, dropped, started)).is_ok());
        });

        publish_control.wait();
        if matches!(boundary, Boundary::ClearFirst) {
            check_control.resume();
            clear_control.wait();
        }
        publish_control.resume();
        if matches!(boundary, Boundary::WithLock) {
            check_control.resume();
            sink_control.wait();
        }

        let (mut queue, dropped, started) = stopped.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(
            dropped,
            [SendResult {
                send: second,
                outcome: SendOutcome::Dropped(DropReason::Stopped),
            }],
        );
        assert_eq!(started.is_some(), expect_started, "{boundary:?}");
        if let Some(Started {
            seq: started_seq,
            id,
            target,
            valid,
            ..
        }) = started
        {
            assert_eq!(
                (started_seq, id, target, valid),
                (seq, first.id(), first.target, first.valid)
            );
        }
        let logs = queue.take_logs();
        let lines: Vec<_> = logs
            .iter()
            .filter(|log| log.action == LogAction::StartedBeforeChange(DropReason::Stopped))
            .collect();
        assert_eq!(lines.len(), usize::from(expect_started), "{boundary:?}");
        if let [line] = lines.as_slice() {
            assert_eq!(line.id, first.id());
            assert_eq!(line.target, first.target);
            assert_eq!(line.reason, Some(first.reason));
        }
        assert!(matches!(
            queue.poll(&gate, current, CHECK_MS, |_| panic!("queue is stopped")),
            QueuePoll::Waiting
        ));

        match boundary {
            Boundary::BeforeCheck => check_control.resume(),
            Boundary::WithLock | Boundary::BeforeHid => sink_control.resume(),
            Boundary::ClearFirst => clear_control.resume(),
        }
        let (outcome, calls) = worker.join().unwrap();
        assert_eq!(calls, expect_calls, "{boundary:?}");
        let expected = if expect_calls == 0 {
            SendOutcome::Dropped(DropReason::Stopped)
        } else {
            SendOutcome::Sent
        };
        assert_eq!(
            queue.finish(seq, outcome, CHECK_MS),
            Some(SendResult {
                send: first,
                outcome: expected
            })
        );
        publisher.join().unwrap();
    }

    #[test]
    fn hub_detection_closes_the_gate_at_each_send_boundary() {
        exercise(Boundary::BeforeCheck, false, 0);
        exercise(Boundary::WithLock, true, 1);
        exercise(Boundary::ClearFirst, false, 1);
        exercise(Boundary::BeforeHid, true, 1);
    }
}
