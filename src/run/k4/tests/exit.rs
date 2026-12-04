//! Replay explicit exit boundaries through the same physical sender used in a trial.

use std::sync::atomic::Ordering;
use std::sync::mpsc;

use openut_command::Report;
use openut_dongle::decode::SlotStatus;
use openut_runtime::pairing::{PairingAction, PairingState};
use openut_runtime::power::{PowerAction, PowerConfig};

use crate::dongle_send::FeatureSink;
use crate::run::power_io::PowerRuntime;

use super::*;

struct ReplaySink {
    reports: mpsc::Sender<Vec<u8>>,
    connected: [bool; openut_runtime::Slot::COUNT],
}

impl FeatureSink for ReplaySink {
    fn send(&mut self, report: &Report) -> bool {
        self.reports
            .send(report.as_bytes_for_transport().to_vec())
            .unwrap();
        true
    }

    fn pairing_slots(&mut self) -> Option<[SlotStatus; openut_runtime::Slot::COUNT]> {
        Some(self.connected.map(|connected| SlotStatus {
            status: if connected { 8 } else { 3 },
            timeout_ms: 0,
            flags: if connected { 50 } else { 0 },
        }))
    }
}

fn flush(
    transport: &mut K4Transport,
    tracker: &mut TrackerEvents,
    power: &mut PowerRuntime,
    at_ms: u64,
    output: Vec<Output>,
) {
    transport.step_with_power(at_ms, 0, tracker, output, power);
    let deadline = Instant::now() + Duration::from_secs(5);
    while transport.needs_tick() {
        assert!(Instant::now() < deadline, "synthetic exit sender stalled");
        transport.step_with_power(at_ms, 0, tracker, Vec::new(), power);
        thread::yield_now();
    }
}

#[test]
fn only_an_explicit_power_exit_keeps_power_reports_beyond_the_exit_boundary() {
    for mode in 0..5 {
        let mut tracker = TrackerEvents::trial();
        tracker.enable_pairing();
        tracker.start(0);
        for report in fixture() {
            tracker.report(&report);
        }
        tracker.set_pairing_allowed(2_000, Ok(()));
        let connection = tracker
            .setup_connections()
            .into_iter()
            .flatten()
            .next()
            .unwrap();
        let connected = tracker.current().connections.map(|conn| conn.is_some());
        let gate = Arc::new(SendGate::new(tracker.current()));
        let (sent, reports) = mpsc::channel();
        let worker = SendWorker::spawn(Arc::clone(&gate), move || {
            Some(ReplaySink {
                reports: sent,
                connected,
            })
        })
        .unwrap();
        let closed = worker.closed_signal();
        let mut transport = K4Transport::with_worker(
            0,
            gate,
            worker,
            CameraRate::Hz50,
            *b"FR",
            Trial::Mvp.scope(),
        );
        assert!(Arc::ptr_eq(&closed, &transport.closed_signal().unwrap()));
        let mut power = PowerRuntime::new(PowerConfig::default());
        power.set_allowed(2_000, Ok(()));
        power.update_connections(2_000, &tracker);
        let opening = tracker.pairing_action(2_000, PairingAction::Open, Ok(()));
        flush(&mut transport, &mut tracker, &mut power, 2_000, opening);
        assert_eq!(tracker.pairing_view().state, PairingState::Open);
        transport.take_logs();
        reports.try_iter().for_each(drop);

        if mode == 0 {
            transport.begin_exit();
        } else if mode >= 3 {
            transport.prepare_power_exit();
        } else {
            transport.begin_power_exit();
            if mode == 2 {
                // A later quit/restart cannot inherit power-exit's permission.
                transport.begin_exit();
            }
        }
        power.action(
            2_100,
            PowerAction::Off {
                slot: connection.target.slot,
                conn: connection.conn,
            },
        );
        if mode >= 3 {
            // This request has already left Power and reached the shared queue
            // before admission close. It must be delayed, not failed or resent.
            let sends = power.take_sends();
            assert_eq!(sends.len(), 1);
            for intent in sends {
                assert!(
                    transport
                        .queue
                        .enqueue(
                            Send {
                                seq: intent.seq,
                                at_ms: intent.at_ms,
                                kind: SendKind::Power(intent),
                                reason: SendReason::UserPower,
                                target: intent.target,
                                valid: intent.validity(),
                            },
                            2_100
                        )
                        .is_none()
                );
            }
        }
        let mut output = tracker.pairing_action(2_100, PairingAction::Close, Ok(()));
        output.push(Output::Send(Send {
            seq: openut_runtime::SendSeq(99_001),
            at_ms: 2_100,
            kind: SendKind::Atw,
            reason: SendReason::Initialize,
            target: connection.target,
            valid: Validity::Connection {
                conn: connection.conn,
                host: None,
                wifi: None,
            },
        }));
        let mut logs = Vec::new();
        if mode >= 3 {
            transport.step_with_power(2_100, 0, &mut tracker, output, &mut power);
            let deadline = Instant::now() + Duration::from_secs(5);
            while tracker.pairing_view().state != PairingState::Closed {
                assert!(
                    Instant::now() < deadline,
                    "admission close was blocked by deferred power"
                );
                transport.step_with_power(2_100, 0, &mut tracker, Vec::new(), &mut power);
                thread::yield_now();
            }
            logs.extend(transport.take_logs());
            assert!(logs.iter().all(|row| row.id != CommandId::Tc41));
            assert!(
                transport.needs_tick(),
                "the original power request is retained"
            );
            if mode == 3 {
                transport.begin_power_exit();
            } else {
                // Cancellation/normal quit must retire deferred work, not hang.
                transport.begin_exit();
            }
            flush(&mut transport, &mut tracker, &mut power, 2_200, Vec::new());
        } else {
            flush(&mut transport, &mut tracker, &mut power, 2_100, output);
        }
        logs.extend(transport.take_logs());
        let power_permitted = mode == 1 || mode == 3;
        let sent = logs
            .iter()
            .filter(|row| row.action == LogAction::Sent)
            .map(|row| row.id)
            .collect::<Vec<_>>();
        assert!(sent.contains(&CommandId::Dc03c));
        assert!(
            sent.iter()
                .all(|id| matches!(id, CommandId::Dc04 | CommandId::Dc03c)
                    || power_permitted && *id == CommandId::Tc41)
        );
        assert_eq!(
            sent.iter().filter(|id| **id == CommandId::Tc41).count(),
            usize::from(power_permitted)
        );
        assert_eq!(tracker.pairing_view().state, PairingState::Closed);
        assert!(logs.iter().any(|row| row.id == CommandId::Tc08
            && matches!(
                row.action,
                LogAction::Dropped {
                    reason: DropReason::Stopped,
                    ..
                }
            )));
        assert!(
            !reports
                .try_iter()
                .any(|bytes| bytes.windows(3).any(|part| part == b"ATW"))
        );

        transport.stop_with_power(2_101, &mut tracker, &mut power);
        assert!(Arc::ptr_eq(&closed, &transport.closed_signal().unwrap()));
        drop(transport);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !closed.load(Ordering::Acquire) {
            assert!(Instant::now() < deadline, "physical sender failed to close");
            thread::yield_now();
        }
    }
}

#[test]
fn a_shadow_transport_has_no_physical_handle_to_wait_for() {
    let transport = K4Transport::shadow(0, Current::default(), Trial::Mvp.scope());
    assert!(transport.closed_signal().is_none());
}
