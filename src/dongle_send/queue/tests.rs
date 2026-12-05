use openut_dongle::record::TrackerLabel;
use openut_runtime::{ConnId, HostGen, SendSeq as IntentSeq, Slot, Validity, WifiGen};

use super::*;

fn current() -> Current {
    Current {
        connections: [Some(ConnId(7)), None, None, None, None],
        host: HostGen(8),
        wifi: WifiGen(9),
        ..Current::default()
    }
}

fn intent(seq: u64, kind: SendKind) -> Send {
    let now = current();
    let wifi = kind == SendKind::ShareWifi || kind == SendKind::Fw1;
    Send {
        seq: IntentSeq(seq),
        kind,
        reason: if wifi {
            SendReason::WifiRequested
        } else {
            SendReason::Initialize
        },
        target: Target {
            slot: Slot::new(0).unwrap(),
            label: TrackerLabel('A'),
        },
        valid: Validity::Connection {
            conn: now.connections[0].unwrap(),
            host: wifi.then_some(now.host),
            wifi: wifi.then_some(now.wifi),
        },
        at_ms: 0,
    }
}

fn no_reports(_: Send) -> Option<Vec<Report>> {
    panic!("the assembler must stay unused")
}

fn waiting(poll: QueuePoll) {
    assert!(matches!(poll, QueuePoll::Waiting));
}

fn finished(poll: QueuePoll) -> Vec<SendResult> {
    match poll {
        QueuePoll::Finished(results) => results,
        _ => panic!("expected logical completion"),
    }
}

#[test]
fn host_wifi_query_prefix_and_request_require_both_features_before_assembly() {
    use openut_command::{FeatureSet, FwStage, Operation, TrackerAddress, TrackerCommand};

    for operations in [
        &[][..],
        &[Operation::Tracking][..],
        &[Operation::HostWifiQuery][..],
        &[Operation::Tracking, Operation::HostWifiQuery][..],
    ] {
        let features = FeatureSet::all().restricted_to(operations);
        let permitted =
            features.contains(Operation::Tracking) && features.contains(Operation::HostWifiQuery);
        for kind in [SendKind::Fw2, SendKind::QueryHostWifi] {
            for mode in [Mode::Device, Mode::Shadow] {
                let send = Send {
                    reason: SendReason::HostWifiQuery,
                    ..intent(200, kind)
                };
                let gate = SendGate::with_features(current(), FeatureSet::all());
                let mut queue = SendQueue::new(0, mode, features);
                assert_eq!(queue.enqueue(send, 0), None);
                let mut assemblies = 0;
                let poll = queue.poll(&gate, current(), 0, |_| {
                    assemblies += 1;
                    let command = if kind == SendKind::Fw2 {
                        TrackerCommand::FwStage(FwStage::BeforeTracking)
                    } else {
                        TrackerCommand::HostWifiQuery
                    };
                    openut_command::tracker_builder(command.id())
                        .unwrap()
                        .build(TrackerAddress::from_bytes([0xa2, 1, 2, 3, 4]), command)
                        .ok()
                });
                let results = match poll {
                    QueuePoll::Finished(results) => results,
                    QueuePoll::Handoff(handed) => {
                        assert!(permitted);
                        vec![queue.finish(handed.seq, SendOutcome::Sent, 1).unwrap()]
                    }
                    QueuePoll::Waiting => panic!("query permission is decided immediately"),
                };
                assert_eq!(
                    results,
                    [SendResult {
                        send,
                        outcome: if permitted {
                            SendOutcome::Sent
                        } else {
                            SendOutcome::Dropped(DropReason::CommandNotAllowed)
                        },
                    }],
                    "{operations:?} {kind:?} {mode:?}",
                );
                assert_eq!(assemblies, usize::from(permitted && mode == Mode::Device));
            }
        }
    }
    let features = FeatureSet::all().restricted_to(&[Operation::Tracking]);
    let gate = SendGate::with_features(current(), features);
    let mut queue = SendQueue::new(0, Mode::Shadow, features);
    let send = intent(201, SendKind::Fw2);
    assert_eq!(queue.enqueue(send, 0), None);
    assert_eq!(
        finished(queue.poll(&gate, current(), 0, no_reports)),
        [SendResult {
            send,
            outcome: SendOutcome::Sent
        }]
    );
}

#[test]
fn selection_leaves_a_deferred_power_intent_unchanged_while_later_work_completes() {
    let mut queue = SendQueue::new(0, Mode::Shadow, openut_command::FeatureSet::all());
    let gate = SendGate::with_features(current(), openut_command::FeatureSet::all());
    let mut power = intent(41, SendKind::Atw);
    power.at_ms = 123;
    power.reason = SendReason::UserPower;
    power.kind = SendKind::Power(openut_runtime::power::PowerSend {
        seq: power.seq,
        at_ms: power.at_ms,
        target: power.target,
        conn: ConnId(7),
    });
    let later = intent(42, SendKind::Atw);
    assert!(queue.enqueue(power, 500).is_none());
    assert!(queue.enqueue(later, 500).is_none());
    let selectable = |send: Send| !matches!(send.kind, SendKind::Power(_));
    let results =
        finished(
            queue.poll_rechecked_selecting(&gate, current(), 500, selectable, Ok, |_| {
                panic!("a shadow poll does not assemble")
            }),
        );
    assert_eq!(
        results,
        [SendResult {
            send: later,
            outcome: SendOutcome::Sent
        }]
    );
    waiting(
        queue.poll_rechecked_selecting(&gate, current(), 600, selectable, Ok, |_| {
            panic!("deferred work does not assemble")
        }),
    );
    assert!(queue.has_work());
    assert!(
        queue
            .take_logs()
            .iter()
            .all(|row| row.id != CommandId::Tc41)
    );
    let resumed = finished(queue.poll(&gate, current(), 700, no_reports));
    assert_eq!(
        resumed,
        [SendResult {
            send: power,
            outcome: SendOutcome::Sent
        }]
    );
    assert!(!queue.has_work());
}

#[test]
fn the_existing_poll_wrapper_preserves_fifo_and_stopping_also_retires_deferred_work() {
    let gate = SendGate::with_features(current(), openut_command::FeatureSet::all());
    let mut queue = SendQueue::new(0, Mode::Shadow, openut_command::FeatureSet::all());
    let sends = [intent(3, SendKind::Atw), intent(1, SendKind::Fw2)];
    for send in sends {
        assert!(queue.enqueue(send, 0).is_none());
    }
    for send in sends {
        assert_eq!(
            finished(queue.poll(&gate, current(), 0, no_reports)),
            [SendResult {
                send,
                outcome: SendOutcome::Sent
            }]
        );
    }
    let deferred = intent(8, SendKind::Atw);
    queue.enqueue(deferred, 1);
    waiting(queue.poll_rechecked_selecting(
        &gate,
        current(),
        1,
        |_| false,
        Ok,
        |_| panic!("all work deferred"),
    ));
    assert_eq!(
        queue.publish(&gate, current(), true, 2),
        [SendResult {
            send: deferred,
            outcome: SendOutcome::Dropped(DropReason::Stopped)
        }]
    );
    assert!(!queue.has_work());
}

#[test]
fn startup_wake_command_lines_omit_the_dummy_target_for_sent_and_dropped_commands() {
    for id in [CommandId::Dc04w, CommandId::Dc03w] {
        for (action, suffix) in [
            (LogAction::Sent, "送信"),
            (
                LogAction::Dropped {
                    reason: DropReason::SlotConnected,
                    site: CheckSite::Worker,
                },
                "破棄 Worker SlotConnected",
            ),
            (
                LogAction::Dropped {
                    reason: DropReason::CommandNotAllowed,
                    site: CheckSite::Queue,
                },
                "破棄 許していない命令",
            ),
        ] {
            let log = SendLog {
                at_ms: 3_001,
                id,
                target: Target {
                    slot: Slot::new(0).unwrap(),
                    label: TrackerLabel('?'),
                },
                reason: Some(SendReason::StartupWake),
                mode: Mode::Device,
                action,
            };
            assert_eq!(
                log.to_string(),
                format!("3001 ms {} [実送信] {suffix}", id.as_str())
            );
        }
    }
}

#[test]
fn commands_outside_each_feature_set_are_retired_before_assembly_or_handoff() {
    use openut_runtime::pairing::{Pairing, PairingAction, PairingInput, PairingOutput};
    use openut_runtime::power::PowerSend;
    use openut_runtime::setup::SetupSendKind;

    let mut pairing = Pairing::new(Default::default());
    let query = pairing
        .apply(0, PairingInput::Action(PairingAction::Open), Ok(()))
        .into_iter()
        .find_map(|output| match output {
            PairingOutput::Send(send) => Some(send),
            _ => None,
        })
        .expect("a user opening pairing first requests the live slot table");
    let seed = intent(1, SendKind::Atw);
    let pair = Send {
        target: seed.target,
        ..query.into()
    };
    let setup = Send {
        kind: SendKind::Setup(SetupSendKind::SaveMap),
        reason: SendReason::Setup,
        ..seed
    };
    let power = Send {
        kind: SendKind::Power(PowerSend {
            seq: seed.seq,
            at_ms: seed.at_ms,
            target: seed.target,
            conn: ConnId(7),
        }),
        reason: SendReason::UserPower,
        ..seed
    };

    for (features, send) in [
        (
            openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
            pair,
        ),
        (
            openut_command::FeatureSet::all().restricted_to(&[
                openut_command::Operation::Tracking,
                openut_command::Operation::Pairing,
            ]),
            setup,
        ),
        (
            openut_command::FeatureSet::all().restricted_to(&[
                openut_command::Operation::Tracking,
                openut_command::Operation::Setup,
            ]),
            power,
        ),
    ] {
        for mode in [Mode::Device, Mode::Shadow] {
            let facts = current();
            assert_eq!(send.valid.check(send.target, &facts), Ok(()));
            let gate = SendGate::with_features(facts, openut_command::FeatureSet::all());
            let mut queue = SendQueue::new(0, mode, features);
            assert_eq!(queue.enqueue(send, 0), None);
            let mut handoffs = 0;
            let results = match queue.poll(&gate, facts, 0, no_reports) {
                QueuePoll::Finished(results) => results,
                QueuePoll::Handoff(_) => {
                    handoffs += 1;
                    Vec::new()
                }
                QueuePoll::Waiting => panic!("a forbidden command must finish immediately"),
            };
            assert_eq!(handoffs, 0, "no report may reach a physical sender");
            assert_eq!(
                results,
                [SendResult {
                    send,
                    outcome: SendOutcome::Dropped(DropReason::CommandNotAllowed),
                }]
            );
            assert!(!queue.has_work());
            assert!(!queue.is_stopped());
            let logs = queue.take_logs();
            assert_eq!(logs.len(), 1);
            assert_eq!(
                logs[0],
                SendLog {
                    at_ms: 0,
                    id: send.id(),
                    target: send.target,
                    reason: Some(send.reason),
                    mode,
                    action: LogAction::Dropped {
                        reason: DropReason::CommandNotAllowed,
                        site: CheckSite::Queue,
                    },
                }
            );
            let line = logs[0].to_string();
            assert!(line.contains(send.id().as_str()));
            assert!(line.contains("枠 0 (A)"));
            assert!(line.contains("許していない命令"));
        }
    }
}

#[test]
fn shadow_paces_wifi_packets_and_discards_stale_intents_without_assembly() {
    let mut queue = SendQueue::new(
        10,
        Mode::Shadow,
        openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
    );
    let mut facts = current();
    let gate = SendGate::with_features(facts, openut_command::FeatureSet::all());
    let wifi = intent(1, SendKind::ShareWifi);
    let obsolete = intent(2, SendKind::Fw1);
    let independent = intent(3, SendKind::Atw);
    for send in [wifi, obsolete, independent] {
        assert_eq!(queue.enqueue(send, 0), None);
    }

    for now in [0, 9, 10, 19, 20, 29] {
        waiting(queue.poll(&gate, facts, now, no_reports));
    }
    assert_eq!(
        finished(queue.poll(&gate, facts, 30, no_reports)),
        [SendResult {
            send: wifi,
            outcome: SendOutcome::Sent
        }],
    );

    facts.wifi = WifiGen(10);
    assert!(queue.publish(&gate, facts, false, 35).is_empty());
    waiting(queue.poll(&gate, facts, 39, no_reports));
    assert_eq!(
        finished(queue.poll(&gate, facts, 40, no_reports)),
        [SendResult {
            send: obsolete,
            outcome: SendOutcome::Dropped(DropReason::WifiChanged)
        }],
    );
    assert_eq!(
        finished(queue.poll(&gate, facts, 40, no_reports)),
        [SendResult {
            send: independent,
            outcome: SendOutcome::Sent
        }],
    );
    assert_eq!(
        queue
            .take_logs()
            .iter()
            .map(|log| log.action)
            .collect::<Vec<_>>(),
        [
            LogAction::Sent,
            LogAction::Dropped {
                reason: DropReason::WifiChanged,
                site: CheckSite::Queue
            },
            LogAction::Sent
        ]
    );
}

#[test]
fn stop_cancels_waiting_and_future_intents() {
    let mut queue = SendQueue::new(
        5,
        Mode::Shadow,
        openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
    );
    let facts = current();
    let gate = SendGate::with_features(facts, openut_command::FeatureSet::all());
    let wifi = intent(1, SendKind::ShareWifi);
    let queued = intent(2, SendKind::Atw);
    queue.enqueue(wifi, 0);
    queue.enqueue(queued, 0);
    waiting(queue.poll(&gate, facts, 0, no_reports));

    let dropped = |send| SendResult {
        send,
        outcome: SendOutcome::Dropped(DropReason::Stopped),
    };
    assert_eq!(
        queue.publish(&gate, facts, true, 1),
        [dropped(wifi), dropped(queued)]
    );
    assert!(queue.publish(&gate, facts, false, 2).is_empty());
    assert_eq!(
        queue.enqueue(intent(3, SendKind::Atw), 3),
        Some(dropped(intent(3, SendKind::Atw)))
    );
    waiting(queue.poll(&gate, facts, 30, no_reports));
}

#[test]
fn shadow_requires_the_immediately_preceding_wifi_request() {
    let mut queue = SendQueue::new(
        10,
        Mode::Shadow,
        openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
    );
    let facts = current();
    let gate = SendGate::with_features(facts, openut_command::FeatureSet::all());
    let wifi = intent(3, SendKind::ShareWifi);
    let fw1 = intent(4, SendKind::Fw1);
    let orphan = intent(2, SendKind::Fw1);
    let wrong_request = Send { at_ms: 9, ..fw1 };
    for send in [orphan, wifi, wrong_request, fw1] {
        queue.enqueue(send, 0);
    }

    let dropped = |send| SendResult {
        send,
        outcome: SendOutcome::Dropped(DropReason::WifiNotSent),
    };
    assert_eq!(
        finished(queue.poll(&gate, facts, 0, no_reports)),
        [dropped(orphan)]
    );
    for now in [0, 10, 20] {
        waiting(queue.poll(&gate, facts, now, no_reports));
    }
    assert_eq!(
        finished(queue.poll(&gate, facts, 30, no_reports)),
        [SendResult {
            send: wifi,
            outcome: SendOutcome::Sent,
        }],
    );
    assert_eq!(
        finished(queue.poll(&gate, facts, 40, no_reports)),
        [dropped(wrong_request)]
    );
    assert_eq!(
        finished(queue.poll(&gate, facts, 40, no_reports)),
        [dropped(fw1)]
    );

    let next_wifi = intent(5, SendKind::ShareWifi);
    let next_fw1 = intent(6, SendKind::Fw1);
    queue.enqueue(next_wifi, 50);
    queue.enqueue(next_fw1, 50);
    for now in [50, 60, 70] {
        waiting(queue.poll(&gate, facts, now, no_reports));
    }
    assert_eq!(
        finished(queue.poll(&gate, facts, 80, no_reports))[0].send,
        next_wifi
    );
    assert_eq!(
        finished(queue.poll(&gate, facts, 90, no_reports)),
        [SendResult {
            send: next_fw1,
            outcome: SendOutcome::Sent,
        }]
    );
}

mod device {
    mod cm2;

    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::thread;
    use std::time::Duration;

    use openut_command::{FwStage, TrackerAddress, TrackerCommand, WifiSecret, tracker_builder};

    use super::*;
    use crate::dongle_send::FeatureSink;

    const SYNTHETIC_NETWORK: &str = "TEST-NET-143";
    const SYNTHETIC_PASSWORD: &str = "TEST-KEY-143";
    const SYNTHETIC_ADDRESS: [u8; 5] = [0x03, 0xa1, 0xb2, 0xc3, 0xd4];
    const TEST_WAIT: Duration = Duration::from_secs(5);

    fn reports(send: Send) -> Option<Vec<Report>> {
        let wifi = WifiSecret::new(5170, SYNTHETIC_NETWORK, "00", SYNTHETIC_PASSWORD);
        let command = match send.kind {
            SendKind::ShareWifi => TrackerCommand::Wifi(&wifi),
            SendKind::Fw1 => TrackerCommand::FwStage(FwStage::AfterWifi),
            SendKind::Fw2 => TrackerCommand::FwStage(FwStage::BeforeTracking),
            SendKind::WifiHandover => TrackerCommand::WifiHandover,
            SendKind::WifiCountry => TrackerCommand::WifiCountry(*b"JP"),
            SendKind::Atw => TrackerCommand::Atw,
            _ => panic!("unsupported intent in the test"),
        };
        tracker_builder(send.id())?
            .build(TrackerAddress::from_bytes(SYNTHETIC_ADDRESS), command)
            .ok()
    }

    fn assert_redacted(logs: &[SendLog]) {
        // The runtime's Send and Target types have no serial field. Fixtures with synthetic
        // serial numbers are covered by the runtime's privacy tests.
        for log in logs {
            for rendered in [format!("{log:?}"), log.to_string()] {
                assert!(!rendered.contains(SYNTHETIC_NETWORK));
                assert!(!rendered.contains(SYNTHETIC_PASSWORD));
                let rendered = rendered.to_ascii_lowercase();
                for address in [
                    "03a1b2c3d4",
                    "03:a1:b2:c3:d4",
                    "03-a1-b2-c3-d4",
                    "03, a1, b2, c3, d4",
                    "3, 161, 178, 195, 212",
                ] {
                    assert!(!rendered.contains(address));
                }
            }
        }
    }

    fn handed(poll: QueuePoll) -> Handed {
        match poll {
            QueuePoll::Handoff(handed) => *handed,
            _ => panic!("expected a device report"),
        }
    }

    #[derive(Default)]
    struct FakeSink {
        calls: usize,
        fail: bool,
    }

    impl FeatureSink for FakeSink {
        fn send(&mut self, _report: &Report) -> bool {
            self.calls += 1;
            !self.fail
        }
    }

    struct BlockingSink {
        entered: Sender<()>,
        finish: Receiver<()>,
    }

    impl FeatureSink for BlockingSink {
        fn send(&mut self, _report: &Report) -> bool {
            self.entered.send(()).unwrap();
            self.finish.recv_timeout(TEST_WAIT).is_ok()
        }
    }

    #[test]
    fn fifo_waits_for_the_matching_worker_result_and_enforces_the_gap() {
        let mut queue = SendQueue::new(
            10,
            Mode::Device,
            openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
        );
        let facts = current();
        let gate = SendGate::with_features(facts, openut_command::FeatureSet::all());
        let first = intent(1, SendKind::Atw);
        let second = intent(2, SendKind::Atw);
        let third = intent(3, SendKind::Atw);
        for send in [first, second, third] {
            queue.enqueue(send, 0);
        }

        let next = handed(queue.poll(&gate, facts, 0, reports));
        assert_eq!(next.send, first);
        assert_eq!(queue.finish(SendSeq(99), SendOutcome::Sent, 25), None);
        waiting(queue.poll(&gate, facts, 300, no_reports));
        let seq = next.seq;
        let mut sink = FakeSink::default();
        let result = gate.send_checked(&mut sink, next);
        assert_eq!(
            queue.finish(seq, result, 310),
            Some(SendResult {
                send: first,
                outcome: SendOutcome::Sent
            }),
        );

        waiting(queue.poll(&gate, facts, 319, no_reports));
        let next = handed(queue.poll(&gate, facts, 320, reports));
        assert_eq!(next.send, second);
        assert_eq!(queue.finish(seq, SendOutcome::Sent, 325), None);

        let seq = next.seq;
        sink.fail = true;
        let result = gate.send_checked(&mut sink, next);
        assert_eq!(
            queue.finish(seq, result, 330),
            Some(SendResult {
                send: second,
                outcome: SendOutcome::Failed
            }),
        );

        waiting(queue.poll(&gate, facts, 339, no_reports));
        let next = handed(queue.poll(&gate, facts, 340, reports));
        assert_eq!(next.send, third);
        assert_eq!(sink.calls, 2);
    }

    #[test]
    fn stale_wifi_is_dropped_before_assembly_and_after_handoff() {
        let mut queue = SendQueue::new(
            10,
            Mode::Device,
            openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
        );
        let mut facts = current();
        let gate = SendGate::with_features(facts, openut_command::FeatureSet::all());
        let stale = intent(1, SendKind::ShareWifi);
        queue.enqueue(stale, 0);
        facts.host = HostGen(77);
        assert_eq!(
            finished(queue.poll(&gate, facts, 0, no_reports)),
            [SendResult {
                send: stale,
                outcome: SendOutcome::Dropped(DropReason::HostChanged)
            }],
        );
        let send = Send {
            valid: Validity::Connection {
                conn: ConnId(7),
                host: Some(facts.host),
                wifi: Some(facts.wifi),
            },
            ..intent(2, SendKind::ShareWifi)
        };
        queue.enqueue(send, 1);
        let fw1 = Send {
            seq: IntentSeq(3),
            kind: SendKind::Fw1,
            ..send
        };
        queue.enqueue(fw1, 1);
        let first = handed(queue.poll(&gate, facts, 1, reports));
        let seq = first.seq;
        let mut sink = FakeSink::default();
        let outcome = gate.send_checked(&mut sink, first);
        assert_eq!(queue.finish(seq, outcome, 1), None);
        let second = handed(queue.poll(&gate, facts, 11, reports));
        assert_eq!(second.send, send);
        assert_ne!(second.seq, seq);
        let seq = second.seq;

        facts.wifi = WifiGen(99);
        assert!(queue.publish(&gate, facts, false, 12).is_empty());
        let outcome = gate.send_checked(&mut sink, second);
        assert_eq!(
            queue.finish(seq, outcome, 12),
            Some(SendResult {
                send,
                outcome: SendOutcome::Dropped(DropReason::WifiChanged)
            }),
        );
        assert_eq!(
            finished(queue.poll(&gate, facts, 22, no_reports)),
            [SendResult {
                send: fw1,
                outcome: SendOutcome::Dropped(DropReason::WifiChanged),
            }]
        );
        waiting(queue.poll(&gate, facts, 50, no_reports));
        assert_eq!(sink.calls, 1);
        let logs = queue.take_logs();
        assert_eq!(
            logs.iter().map(|log| log.action).collect::<Vec<_>>(),
            [
                LogAction::Dropped {
                    reason: DropReason::HostChanged,
                    site: CheckSite::Queue
                },
                LogAction::Dropped {
                    reason: DropReason::WifiChanged,
                    site: CheckSite::Worker
                },
                LogAction::Dropped {
                    reason: DropReason::WifiChanged,
                    site: CheckSite::Queue
                },
            ]
        );
        assert_redacted(&logs);
    }

    #[test]
    fn stale_wifi_is_checked_again_by_the_queue_between_reports() {
        let mut queue = SendQueue::new(
            10,
            Mode::Device,
            openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
        );
        let mut facts = current();
        let gate = SendGate::with_features(facts, openut_command::FeatureSet::all());
        let send = intent(1, SendKind::ShareWifi);
        queue.enqueue(send, 0);
        let first = handed(queue.poll(&gate, facts, 0, reports));
        let seq = first.seq;
        let mut sink = FakeSink::default();
        let outcome = gate.send_checked(&mut sink, first);
        assert_eq!(queue.finish(seq, outcome, 2), None);

        facts.wifi = WifiGen(15);
        assert!(queue.publish(&gate, facts, false, 3).is_empty());
        waiting(queue.poll(&gate, facts, 11, no_reports));
        assert_eq!(
            finished(queue.poll(&gate, facts, 12, no_reports)),
            [SendResult {
                send,
                outcome: SendOutcome::Dropped(DropReason::WifiChanged)
            }],
        );
        waiting(queue.poll(&gate, facts, 30, no_reports));
        assert_eq!(sink.calls, 1);
        assert_eq!(
            queue.take_logs()[0].action,
            LogAction::Dropped {
                reason: DropReason::WifiChanged,
                site: CheckSite::Queue,
            }
        );
    }

    #[test]
    fn stopping_after_handoff_discards_one_logical_command() {
        let mut queue = SendQueue::new(
            10,
            Mode::Device,
            openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
        );
        let facts = current();
        let gate = SendGate::with_features(facts, openut_command::FeatureSet::all());
        let send = intent(1, SendKind::ShareWifi);
        queue.enqueue(send, 0);
        let first = handed(queue.poll(&gate, facts, 0, reports));
        let seq = first.seq;
        assert!(queue.publish(&gate, facts, true, 1).is_empty());
        assert!(queue.take_logs().is_empty());

        let mut sink = FakeSink::default();
        let outcome = gate.send_checked(&mut sink, first);
        assert_eq!(
            queue.finish(seq, outcome, 2),
            Some(SendResult {
                send,
                outcome: SendOutcome::Dropped(DropReason::Stopped)
            }),
        );
        assert_eq!(sink.calls, 0);
        assert_eq!(
            queue
                .take_logs()
                .iter()
                .map(|log| log.action)
                .collect::<Vec<_>>(),
            [LogAction::Dropped {
                reason: DropReason::Stopped,
                site: CheckSite::Worker,
            }]
        );
    }

    #[test]
    fn missing_report_fails_without_retry() {
        let mut queue = SendQueue::new(
            10,
            Mode::Device,
            openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
        );
        let facts = current();
        let gate = SendGate::with_features(facts, openut_command::FeatureSet::all());
        let send = intent(1, SendKind::Atw);
        queue.enqueue(send, 0);
        assert_eq!(
            finished(queue.poll(&gate, facts, 0, |_| None)),
            [SendResult {
                send,
                outcome: SendOutcome::Failed
            }],
        );
        waiting(queue.poll(&gate, facts, 1, no_reports));
        assert_eq!(queue.take_logs()[0].action, LogAction::AssemblyFailed);
    }

    #[test]
    fn fw1_waits_for_all_four_wifi_reports_and_the_send_gap() {
        let mut queue = SendQueue::new(
            10,
            Mode::Device,
            openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
        );
        let facts = current();
        let gate = SendGate::with_features(facts, openut_command::FeatureSet::all());
        let wifi = intent(1, SendKind::ShareWifi);
        let fw1 = intent(2, SendKind::Fw1);
        for send in [wifi, fw1, fw1] {
            queue.enqueue(send, 0);
        }

        let mut sink = FakeSink::default();
        for now in [0, 11, 22, 33] {
            let next = handed(queue.poll(&gate, facts, now, reports));
            assert_eq!(next.send, wifi);
            waiting(queue.poll(&gate, facts, now + 1, no_reports));
            let seq = next.seq;
            let outcome = gate.send_checked(&mut sink, next);
            assert_eq!(
                queue.finish(seq, outcome, now + 1),
                (now == 33).then_some(SendResult {
                    send: wifi,
                    outcome: SendOutcome::Sent
                })
            );
            waiting(queue.poll(&gate, facts, now + 10, no_reports));
        }

        let next = handed(queue.poll(&gate, facts, 44, reports));
        assert_eq!(next.send, fw1);
        let seq = next.seq;
        let outcome = gate.send_checked(&mut sink, next);
        assert_eq!(
            queue.finish(seq, outcome, 44),
            Some(SendResult {
                send: fw1,
                outcome: SendOutcome::Sent
            })
        );
        assert_eq!(sink.calls, 5);
        assert_eq!(
            finished(queue.poll(&gate, facts, 54, no_reports)),
            [SendResult {
                send: fw1,
                outcome: SendOutcome::Dropped(DropReason::WifiNotSent),
            }]
        );
    }

    #[test]
    fn wifi_failure_discards_only_its_fw1_and_allows_a_later_request() {
        for build_fails in [false, true] {
            let mut queue = SendQueue::new(
                10,
                Mode::Device,
                openut_command::FeatureSet::all()
                    .restricted_to(&[openut_command::Operation::Tracking]),
            );
            let facts = current();
            let gate = SendGate::with_features(facts, openut_command::FeatureSet::all());
            let wifi = intent(1, SendKind::ShareWifi);
            let fw1 = intent(2, SendKind::Fw1);
            let later_wifi = intent(3, SendKind::ShareWifi);
            let later_fw1 = intent(4, SendKind::Fw1);
            for send in [wifi, fw1, later_wifi, later_fw1] {
                queue.enqueue(send, 0);
            }

            let mut sink = FakeSink::default();
            let next = handed(queue.poll(&gate, facts, 0, reports));
            let seq = next.seq;
            let outcome = gate.send_checked(&mut sink, next);
            assert_eq!(queue.finish(seq, outcome, 0), None);

            let failure = if build_fails {
                finished(queue.poll(&gate, facts, 10, |_| None))[0]
            } else {
                let next = handed(queue.poll(&gate, facts, 10, reports));
                let seq = next.seq;
                sink.fail = true;
                let outcome = gate.send_checked(&mut sink, next);
                sink.fail = false;
                queue.finish(seq, outcome, 10).unwrap()
            };
            assert_eq!(
                failure,
                SendResult {
                    send: wifi,
                    outcome: SendOutcome::Failed
                }
            );
            assert_eq!(
                finished(queue.poll(&gate, facts, 20, no_reports)),
                [SendResult {
                    send: fw1,
                    outcome: SendOutcome::Dropped(DropReason::WifiNotSent)
                }]
            );

            for now in [20, 30, 40, 50, 60] {
                let next = handed(queue.poll(&gate, facts, now, reports));
                let expected = if now < 60 { later_wifi } else { later_fw1 };
                assert_eq!(next.send, expected);
                let seq = next.seq;
                let outcome = gate.send_checked(&mut sink, next);
                let completed = matches!(now, 50 | 60).then_some(SendResult {
                    send: expected,
                    outcome: SendOutcome::Sent,
                });
                assert_eq!(queue.finish(seq, outcome, now), completed);
            }
            assert_eq!(sink.calls, if build_fails { 6 } else { 7 });
            assert_redacted(&queue.take_logs());
        }
    }

    #[test]
    fn shadow_and_device_logs_distinguish_mode_and_preserve_trace_metadata() {
        let mut device = SendQueue::new(
            10,
            Mode::Device,
            openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
        );
        let mut shadow = SendQueue::new(
            10,
            Mode::Shadow,
            openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
        );
        let facts = current();
        let real_gate = SendGate::with_features(facts, openut_command::FeatureSet::all());
        let shadow_gate = SendGate::with_features(facts, openut_command::FeatureSet::all());
        let wifi = intent(1, SendKind::ShareWifi);
        let successor = intent(2, SendKind::Atw);
        for send in [wifi, successor] {
            device.enqueue(send, 0);
            shadow.enqueue(send, 0);
        }

        let mut sink = FakeSink::default();
        let expected = reports(wifi)
            .unwrap()
            .into_iter()
            .chain(reports(successor).unwrap());
        let mut assembly_calls = 0;
        for (now, expected) in [0, 10, 20, 30, 40].into_iter().zip(expected) {
            let handoff = handed(device.poll(&real_gate, facts, now, |send| {
                assembly_calls += 1;
                reports(send)
            }));
            assert!(handoff.report.as_bytes_for_transport() == expected.as_bytes_for_transport());
            let seq = handoff.seq;
            let outcome = real_gate.send_checked(&mut sink, handoff);
            let real = device.finish(seq, outcome, now);
            match real {
                Some(result) => assert_eq!(
                    finished(shadow.poll(&shadow_gate, facts, now, no_reports)),
                    [result],
                ),
                None => waiting(shadow.poll(&shadow_gate, facts, now, no_reports)),
            }
        }
        assert_eq!(assembly_calls, 5);
        assert_eq!(sink.calls, 5);
        let device_logs = device.take_logs();
        let shadow_logs = shadow.take_logs();
        assert_redacted(&device_logs);
        assert_redacted(&shadow_logs);
        assert_eq!(device_logs.len(), 2);
        assert_eq!(device_logs.len(), shadow_logs.len());
        for (real, simulated) in device_logs.into_iter().zip(shadow_logs) {
            assert_eq!(real.mode, Mode::Device);
            assert_eq!(simulated.mode, Mode::Shadow);
            assert_eq!(
                real,
                SendLog {
                    mode: Mode::Device,
                    ..simulated
                }
            );
            assert!(real.to_string().ends_with("[実送信] 送信"));
            assert!(simulated.to_string().ends_with("[影運転] 送信候補"));
        }
    }

    #[test]
    fn stopping_while_sink_is_blocked_logs_one_started_send_and_drains_the_tail() {
        let mut queue = SendQueue::new(
            10,
            Mode::Device,
            openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
        );
        let mut facts = current();
        let gate = SendGate::with_features(facts, openut_command::FeatureSet::all());
        let wifi = intent(1, SendKind::ShareWifi);
        let queued = intent(2, SendKind::Atw);
        queue.enqueue(wifi, 0);
        queue.enqueue(queued, 0);
        let first = handed(queue.poll(&gate, facts, 0, reports));
        let seq = first.seq;

        thread::scope(|scope| {
            let (entered, started) = channel();
            let (resume, finish) = channel();
            let gate = &gate;
            let worker = scope
                .spawn(move || gate.send_checked(&mut BlockingSink { entered, finish }, first));
            started.recv_timeout(TEST_WAIT).unwrap();

            facts.wifi = WifiGen(42);
            assert!(queue.publish(gate, facts, false, 5).is_empty());
            assert!(queue.publish(gate, facts, false, 6).is_empty());
            waiting(queue.poll(gate, facts, 100, no_reports));
            assert_eq!(
                queue.publish(gate, facts, true, 101),
                [SendResult {
                    send: queued,
                    outcome: SendOutcome::Dropped(DropReason::Stopped)
                }],
            );
            waiting(queue.poll(gate, facts, 110, no_reports));
            resume.send(()).unwrap();
            let outcome = worker.join().unwrap();
            assert_eq!(outcome, SendOutcome::Sent);
            assert_eq!(
                queue.finish(seq, outcome, 111),
                Some(SendResult {
                    send: wifi,
                    outcome: SendOutcome::Dropped(DropReason::Stopped)
                }),
            );
        });

        let logs = queue.take_logs();
        assert_eq!(
            logs.iter().map(|log| log.action).collect::<Vec<_>>(),
            [
                LogAction::StartedBeforeChange(DropReason::WifiChanged),
                LogAction::Dropped {
                    reason: DropReason::Stopped,
                    site: CheckSite::Queue
                },
                LogAction::Dropped {
                    reason: DropReason::Stopped,
                    site: CheckSite::Queue
                }
            ],
        );
        assert_redacted(&logs);
    }

    #[test]
    fn latched_gate_retires_a_queued_command_without_building_a_report() {
        let mut queue = SendQueue::new(
            10,
            Mode::Device,
            openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
        );
        let facts = current();
        let gate = SendGate::with_features(facts, openut_command::FeatureSet::all());
        let send = intent(1, SendKind::Atw);
        queue.enqueue(send, 0);
        gate.latch_stop().unwrap();

        assert_eq!(
            finished(queue.poll(&gate, facts, 1, no_reports)),
            [SendResult {
                send,
                outcome: SendOutcome::Dropped(DropReason::Stopped),
            }]
        );
        assert!(queue.is_stopped());
    }

    #[test]
    fn an_untracked_started_report_blocks_the_next_handoff_and_stops_the_gate() {
        let mut queue = SendQueue::new(
            10,
            Mode::Device,
            openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
        );
        let facts = current();
        let gate = SendGate::with_features(facts, openut_command::FeatureSet::all());
        let started_send = intent(1, SendKind::Atw);
        let candidate = intent(2, SendKind::Atw);
        queue.enqueue(candidate, 0);

        thread::scope(|scope| {
            let (entered, started) = channel();
            let (resume, finish) = channel();
            let gate = &gate;
            let report = reports(started_send).unwrap().pop().unwrap();
            let worker = scope.spawn(move || {
                gate.send_checked(
                    &mut BlockingSink { entered, finish },
                    Handed {
                        seq: SendSeq(77),
                        send: started_send,
                        report,
                    },
                )
            });
            started.recv_timeout(TEST_WAIT).unwrap();
            assert_eq!(
                finished(queue.poll(gate, facts, 1, no_reports)),
                [SendResult {
                    send: candidate,
                    outcome: SendOutcome::Dropped(DropReason::Stopped)
                }],
            );
            resume.send(()).unwrap();
            assert_eq!(worker.join().unwrap(), SendOutcome::Sent);
            let mut sink = FakeSink::default();
            let report = reports(candidate).unwrap().pop().unwrap();
            assert_eq!(
                gate.send_checked(
                    &mut sink,
                    Handed {
                        seq: SendSeq(78),
                        send: candidate,
                        report
                    }
                ),
                SendOutcome::Dropped(DropReason::Stopped),
            );
            assert_eq!(sink.calls, 0);
        });

        assert_eq!(
            queue
                .take_logs()
                .iter()
                .map(|log| log.action)
                .collect::<Vec<_>>(),
            [
                LogAction::HandoffWhileStarted,
                LogAction::StartedBeforeChange(DropReason::Stopped),
                LogAction::Dropped {
                    reason: DropReason::Stopped,
                    site: CheckSite::Queue
                }
            ],
        );
    }
}
