use std::cell::Cell;
use std::sync::Arc;
use std::time::Duration;

use openut_runtime::Current;

use super::{SafetyReason, SendGate, SendSafety, StopNotice, monitor};

mod boundaries;

#[test]
fn monitor_stops_on_its_first_probe_if_the_server_is_running() {
    let safety = SendSafety::new(Arc::new(SendGate::with_features(
        Current::default(),
        openut_command::FeatureSet::all(),
    )));
    monitor(
        &safety,
        250,
        || 70,
        || true,
        |_| panic!("stop before waiting"),
    );
    assert_eq!(
        safety.notice(),
        Some(StopNotice {
            at_ms: 70,
            reason: SafetyReason::HubAppeared,
            started: None,
        })
    );
}

#[test]
fn monitor_probes_immediately_and_accounts_for_probe_time() {
    let safety = SendSafety::new(Arc::new(SendGate::with_features(
        Current::default(),
        openut_command::FeatureSet::all(),
    )));
    let clock = Cell::new(10);
    let mut probe_times = Vec::new();
    monitor(
        &safety,
        250,
        || clock.get(),
        || {
            probe_times.push(clock.get());
            clock.set(clock.get() + 6);
            false
        },
        |wait| {
            assert_eq!(wait, Duration::from_millis(244));
            clock.set(clock.get() + 244);
            clock.get() < 510
        },
    );
    assert_eq!(probe_times, [10, 260]);
    assert!(safety.notice().is_none());
}

#[test]
fn the_first_cause_survives_later_requests() {
    let safety = SendSafety::new(Arc::new(SendGate::with_features(
        Current::default(),
        openut_command::FeatureSet::all(),
    )));
    safety.trip(10, SafetyReason::CaptureOverflow);
    safety.trip(9, SafetyReason::HubAppeared);
    assert_eq!(
        safety.notice(),
        Some(StopNotice {
            at_ms: 10,
            reason: SafetyReason::CaptureOverflow,
            started: None,
        })
    );
}

#[test]
fn prepared_output_and_later_validity_updates_do_not_reopen_a_safety_stop() {
    for reason in [
        SafetyReason::CaptureOverflow,
        SafetyReason::HubAppeared,
        SafetyReason::DongleRemoved,
    ] {
        let gate = Arc::new(SendGate::with_features(
            Current::default(),
            openut_command::FeatureSet::all(),
        ));
        let safety = SendSafety::new(Arc::clone(&gate));
        safety.trip(10, reason);
        let stopped = safety.notice();
        // Receiving again, completing consumer preparation, and a later Hub
        // check may publish fresh validity facts, but cannot rearm this gate.
        assert!(gate.publish(Current::default(), false).unwrap().was_stopped);
        assert!(gate.publish(Current::default(), false).unwrap().was_stopped);
        assert_eq!(safety.notice(), stopped);
        assert_eq!(safety.notice().unwrap().reason, reason);
    }
}

#[test]
fn latched_actions_keep_the_cause_ahead_of_generic_blocks_and_current_hub_wins() {
    use openut_runtime::pairing::PairingBlock;
    use openut_runtime::power::PowerBlock;
    use openut_runtime::setup::Failure;

    use super::{pairing_allowed, power_allowed, setup_restart_required};

    for (reason, pairing, power, setup) in [
        (
            SafetyReason::CaptureOverflow,
            PairingBlock::CaptureOverflow,
            PowerBlock::CaptureOverflow,
            Failure::CaptureOverflow,
        ),
        (
            SafetyReason::HubAppeared,
            PairingBlock::HubAppeared,
            PowerBlock::HubAppeared,
            Failure::HubAppeared,
        ),
        (
            SafetyReason::DongleRemoved,
            PairingBlock::DongleStopped,
            PowerBlock::DongleStopped,
            Failure::DongleStopped,
        ),
    ] {
        let notice = Some(StopNotice {
            at_ms: 7,
            reason,
            started: None,
        });
        for active in [false, true] {
            assert_eq!(pairing_allowed(notice, false, active), Err(pairing));
            assert_eq!(power_allowed(notice, false, active), Err(power));
            assert_eq!(setup_restart_required(notice, false, active), Some(setup));
            assert_eq!(
                pairing_allowed(notice, true, active),
                Err(PairingBlock::HubAppeared)
            );
            assert_eq!(
                power_allowed(notice, true, active),
                Err(PowerBlock::HubAppeared)
            );
            assert_eq!(
                setup_restart_required(notice, true, active),
                Some(Failure::HubAppeared)
            );
        }
    }
    assert_eq!(
        pairing_allowed(None, true, false),
        Err(PairingBlock::HubRunning)
    );
    assert_eq!(
        power_allowed(None, true, false),
        Err(PowerBlock::HubRunning)
    );
    assert_eq!(
        pairing_allowed(None, false, false),
        Err(PairingBlock::FeatureUnavailable)
    );
    assert_eq!(
        power_allowed(None, false, false),
        Err(PowerBlock::FeatureUnavailable)
    );
    assert_eq!(pairing_allowed(None, false, true), Ok(()));
    assert_eq!(power_allowed(None, false, true), Ok(()));
    assert_eq!(setup_restart_required(None, false, true), None);
}

mod transport {
    use std::io::{self, Write};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::thread;
    use std::time::Instant;

    use openut_command::{Report, TrackerAddress, TrackerCommand, tracker_builder};
    use openut_dongle::record::TrackerLabel;
    use openut_runtime::{
        ConnId, DropReason, Send, SendKind, SendOutcome, SendReason, SendSeq as IntentSeq, Slot,
        Target, Validity,
    };

    use crate::dongle_send::gate::HookPoint;
    use crate::dongle_send::{FeatureSink, Handed, SendSeq, SendWorker, WorkerResult};

    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(5);
    const CONNECTION: ConnId = ConnId(7);

    struct BlockingOutput {
        blocked: Sender<()>,
        release: Receiver<()>,
    }

    impl Write for BlockingOutput {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            self.blocked.send(()).unwrap();
            self.release.recv_timeout(TIMEOUT).unwrap();
            Ok(buffer.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct Sink {
        calls: Arc<AtomicUsize>,
        entered: Option<Sender<()>>,
        release: Option<Receiver<()>>,
    }

    impl FeatureSink for Sink {
        fn send(&mut self, _: &Report) -> bool {
            self.calls.fetch_add(1, Ordering::Relaxed);
            if let (Some(entered), Some(release)) = (&self.entered, &self.release) {
                entered.send(()).unwrap();
                release.recv_timeout(TIMEOUT).unwrap();
            }
            true
        }
    }

    fn current() -> Current {
        let mut current = Current::default();
        current.connections[0] = Some(CONNECTION);
        current
    }

    fn handed() -> Handed {
        let send = Send {
            seq: IntentSeq(2),
            kind: SendKind::Atw,
            reason: SendReason::Initialize,
            at_ms: 0,
            target: Target {
                slot: Slot::new(0).unwrap(),
                label: TrackerLabel('A'),
            },
            valid: Validity::Connection {
                conn: CONNECTION,
                host: None,
                wifi: None,
            },
        };
        let report = tracker_builder(send.id())
            .unwrap()
            .build(
                TrackerAddress::from_bytes([0, 0, 0, 0, 1]),
                TrackerCommand::Atw,
            )
            .unwrap()
            .pop()
            .unwrap();
        Handed {
            seq: SendSeq(1),
            send,
            report,
        }
    }

    fn worker_result(worker: &mut SendWorker) -> WorkerResult {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(result) = worker.try_result().unwrap() {
                return result;
            }
            assert!(Instant::now() < deadline, "worker result timed out");
            thread::yield_now();
        }
    }

    #[test]
    fn hub_revokes_a_buffered_send_while_the_main_thread_is_blocked_on_output() {
        let (received, worker_before_check) = channel();
        let (resume_worker, may_check) = channel();
        let may_check = Mutex::new(may_check);
        let gate = Arc::new(SendGate::with_hook(
            current(),
            openut_command::FeatureSet::all(),
            move |point| {
                if point == HookPoint::BeforeCheckLock {
                    received.send(()).unwrap();
                    may_check.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
                }
            },
        ));
        let safety = Arc::new(SendSafety::new(Arc::clone(&gate)));
        let clock = Arc::new(AtomicU64::new(0));
        let (wait_interval, monitor_waiting) = channel();
        let (advance_clock, clock_advanced) = channel();
        let monitor_safety = Arc::clone(&safety);
        let monitor_clock = Arc::clone(&clock);
        let monitor = thread::spawn(move || {
            let now = || monitor_clock.load(Ordering::Acquire);
            monitor(
                &monitor_safety,
                250,
                now,
                || now() >= 1,
                |wait| {
                    wait_interval.send(wait).unwrap();
                    clock_advanced.recv_timeout(TIMEOUT).unwrap();
                    true
                },
            );
        });
        assert_eq!(
            monitor_waiting.recv_timeout(TIMEOUT).unwrap().as_millis(),
            250
        );

        let (output_blocked, main_in_output) = channel();
        let (release_output, output_release) = channel();
        let main = thread::spawn(move || {
            BlockingOutput {
                blocked: output_blocked,
                release: output_release,
            }
            .write_all(b"synthetic output")
            .unwrap();
        });
        main_in_output.recv_timeout(TIMEOUT).unwrap();

        let calls = Arc::new(AtomicUsize::new(0));
        let sink_calls = Arc::clone(&calls);
        let mut worker = SendWorker::spawn(gate, move || {
            Some(Sink {
                calls: sink_calls,
                entered: None,
                release: None,
            })
        })
        .unwrap();
        worker.try_submit(handed()).unwrap();
        worker_before_check.recv_timeout(TIMEOUT).unwrap();
        clock.store(250, Ordering::Release);
        advance_clock.send(()).unwrap();
        monitor.join().unwrap();

        assert_eq!(
            safety.notice(),
            Some(StopNotice {
                at_ms: 250,
                reason: SafetyReason::HubAppeared,
                started: None
            })
        );
        assert!(!main.is_finished());
        resume_worker.send(()).unwrap();
        assert_eq!(
            worker_result(&mut worker).outcome,
            SendOutcome::Dropped(DropReason::Stopped)
        );
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        release_output.send(()).unwrap();
        main.join().unwrap();
    }

    #[test]
    fn trip_keeps_the_accepted_marker_even_after_the_worker_clears_it() {
        let gate = Arc::new(SendGate::with_features(
            current(),
            openut_command::FeatureSet::all(),
        ));
        let safety = SendSafety::new(Arc::clone(&gate));
        let calls = Arc::new(AtomicUsize::new(0));
        let sink_calls = Arc::clone(&calls);
        let (entered, in_sink) = channel();
        let (release, resume) = channel();
        let mut worker = SendWorker::spawn(Arc::clone(&gate), move || {
            Some(Sink {
                calls: sink_calls,
                entered: Some(entered),
                release: Some(resume),
            })
        })
        .unwrap();
        let packet = handed();
        let seq = packet.seq;
        let send = packet.send;
        worker.try_submit(packet).unwrap();
        in_sink.recv_timeout(TIMEOUT).unwrap();

        safety.trip(10, SafetyReason::CaptureOverflow);
        release.send(()).unwrap();
        assert_eq!(worker_result(&mut worker).outcome, SendOutcome::Sent);
        assert!(gate.publish(current(), false).unwrap().started.is_none());
        safety.trip(11, SafetyReason::HubAppeared);
        let notice = safety.notice().unwrap();
        assert_eq!(
            (notice.at_ms, notice.reason),
            (10, SafetyReason::CaptureOverflow)
        );
        let started = notice.started.unwrap();
        assert_eq!(
            (started.seq, started.id, started.target, started.valid),
            (seq, send.id(), send.target, send.valid)
        );

        worker.try_submit(handed()).unwrap();
        assert_eq!(
            worker_result(&mut worker).outcome,
            SendOutcome::Dropped(DropReason::Stopped)
        );
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }
}

#[test]
fn actual_scope_and_latched_stop_do_not_depend_on_transport_activity() {
    use super::operation_gate;
    use openut_runtime::operations::{BlockReason, Decision, Operation, Operations};

    let scope = crate::run::operation_scope(openut_command::FeatureSet::all().restricted_to(&[
        openut_command::Operation::Tracking,
        openut_command::Operation::Power,
    ]));
    let slot = openut_runtime::Slot::new(0).unwrap();
    let gate = operation_gate(scope, None, false, false, false, false);
    assert_eq!(
        Operations::default().decide(Operation::Power(slot), gate),
        Decision::Block(BlockReason::DongleMissing)
    );
    let notice = Some(StopNotice {
        at_ms: 10,
        reason: SafetyReason::DongleRemoved,
        started: None,
    });
    // Replugging and an otherwise open gate preserve the original typed cause.
    for dongle_present in [false, true] {
        let gate = operation_gate(scope, notice, false, dongle_present, true, false);
        assert_eq!(
            Operations::default().decide(Operation::Power(slot), gate),
            Decision::Block(BlockReason::Stopped(SafetyReason::DongleRemoved))
        );
    }
    let gate = operation_gate(
        crate::run::operation_scope(
            openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
        ),
        None,
        false,
        true,
        true,
        false,
    );
    assert_eq!(
        Operations::default().decide(Operation::Power(slot), gate),
        Decision::Block(BlockReason::OutsideScope)
    );
}

#[test]
fn pairing_admission_uses_the_live_snapshot_without_replacing_continuation_safety() {
    use super::{operation_gate, operation_state};
    use crate::run::display::input::TrackerEvents;
    use openut_runtime::operations::{Conflict, Decision, Operation};
    use openut_runtime::pairing::{PairingAction, PairingBlock};

    let mut tracker = TrackerEvents::trial();
    tracker.enable_pairing();
    tracker.start(0);
    tracker.set_pairing_allowed(0, Ok(()));
    assert!(!tracker.has_attached());
    let gate = operation_gate(
        crate::run::operation_scope(openut_command::FeatureSet::all().restricted_to(&[
            openut_command::Operation::Tracking,
            openut_command::Operation::Pairing,
        ])),
        None,
        false,
        true,
        false,
        tracker.has_attached(),
    );
    assert_eq!(
        operation_state(&tracker, None, None).decide(Operation::Pair, gate),
        Decision::Allow
    );
    assert!(
        !tracker
            .pairing_action(1, PairingAction::Open, Ok(()))
            .is_empty()
    );
    let state = operation_state(&tracker, None, None);
    assert!(state.pairing);
    assert_eq!(state.decide(Operation::Pair, gate), Decision::Ignore);
    // Rejection changes the notice, while the accepted opening remains active.
    assert!(
        tracker
            .pairing_action(
                2,
                PairingAction::Open,
                Err(PairingBlock::Conflict(Conflict::Setup))
            )
            .is_empty()
    );
    assert!(operation_state(&tracker, None, None).pairing);
    tracker.pairing_action(3, PairingAction::Close, Ok(()));
    assert_eq!(
        tracker.pairing_view().state,
        openut_runtime::pairing::PairingState::Closed
    );
}

#[test]
fn source_exit_wait_rechecks_live_hub_without_replacing_or_rearming_the_latched_stop() {
    use openut_runtime::pairing::PairingBlock;
    use openut_runtime::power::PowerBlock;
    use openut_runtime::setup::Failure;

    use super::{missing_dongle_reason, pairing_block, power_block, setup_block};

    let gate = Arc::new(SendGate::with_features(
        Current::default(),
        openut_command::FeatureSet::all(),
    ));
    let safety = SendSafety::new(Arc::clone(&gate));
    safety.trip(10, SafetyReason::DongleRemoved);
    let original = safety.notice();
    // The Hub appears after source loss, and then exits before a later press.
    for hub_running in [false, true, false] {
        let reason = missing_dongle_reason(safety.notice(), hub_running);
        assert_eq!(
            (
                pairing_block(reason),
                power_block(reason),
                setup_block(reason)
            ),
            if hub_running {
                (
                    PairingBlock::HubAppeared,
                    PowerBlock::HubAppeared,
                    Failure::HubAppeared,
                )
            } else {
                (
                    PairingBlock::DongleStopped,
                    PowerBlock::DongleStopped,
                    Failure::DongleStopped,
                )
            }
        );
        assert_eq!(safety.notice(), original);
        assert!(gate.publish(Current::default(), false).unwrap().was_stopped);
    }

    // An absent source at startup has not tripped a safety latch.
    for hub_running in [false, true, false] {
        let reason = missing_dongle_reason(None, hub_running);
        assert_eq!(
            (
                pairing_block(reason),
                power_block(reason),
                setup_block(reason)
            ),
            if hub_running {
                (
                    PairingBlock::HubRunning,
                    PowerBlock::HubRunning,
                    Failure::HubRunning,
                )
            } else {
                (
                    PairingBlock::DongleMissing,
                    PowerBlock::DongleMissing,
                    Failure::DongleRemoved,
                )
            }
        );
    }
}
