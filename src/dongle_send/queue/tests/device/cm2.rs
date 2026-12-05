//! Failure paths for the TC-12 / FW1 dependency, using synthetic data only.

use super::*;

#[derive(Default)]
struct RecordingSink {
    attempts: usize,
    written: Vec<Vec<u8>>,
    fail: bool,
}

impl FeatureSink for RecordingSink {
    fn send(&mut self, report: &Report) -> bool {
        self.attempts += 1;
        if self.fail {
            return false;
        }
        self.written.push(report.as_bytes_for_transport().to_vec());
        true
    }
}

impl RecordingSink {
    fn texts(&self) -> Vec<&str> {
        self.written
            .iter()
            .map(|bytes| std::str::from_utf8(&bytes[12..12 + usize::from(bytes[11])]).unwrap())
            .collect()
    }
}

fn queue_and_gate() -> (SendQueue, SendGate) {
    let features = FeatureSet::all();
    (
        SendQueue::new(10, Mode::Device, features),
        SendGate::with_features(current(), features),
    )
}

fn invalid_wifi_reports(send: Send) -> Result<Vec<Report>, PrepareError> {
    assert_eq!(send.kind, SendKind::ShareWifi);
    // Fourteen password bytes cannot fit after the two-byte Wp prefix.
    let wifi = WifiSecret::new(5170, SYNTHETIC_NETWORK, "00", "SYNTHETIC-KEY1");
    let built = tracker_builder(send.id()).unwrap().build(
        TrackerAddress::from_bytes(SYNTHETIC_ADDRESS),
        TrackerCommand::Wifi(&wifi),
    );
    assert_eq!(built.as_ref().unwrap_err(), &AssemblyError::TextTooLong);
    built.map_err(PrepareError::from)
}

fn transmit(
    queue: &mut SendQueue,
    gate: &SendGate,
    sink: &mut RecordingSink,
    now: u64,
    expected: Send,
) -> Option<SendResult> {
    let next = handed(queue.poll(gate, current(), now, reports));
    assert_eq!(next.send, expected);
    let seq = next.seq;
    let outcome = gate.send_checked(sink, next);
    queue.finish(seq, outcome, now)
}

fn handover(queue: &mut SendQueue, at_ms: u64) -> [Send; 5] {
    let mut sends = [
        intent(1, SendKind::Fw2),
        intent(2, SendKind::WifiHandover),
        intent(3, SendKind::WifiCountry),
        intent(4, SendKind::ShareWifi),
        intent(5, SendKind::Fw1),
    ];
    for send in &mut sends {
        send.reason = SendReason::WifiHandover;
        send.valid = intent(1, SendKind::ShareWifi).valid;
        send.at_ms = at_ms;
        assert_eq!(queue.enqueue(*send, at_ms), None);
    }
    sends
}

#[test]
fn actual_wifi_builder_failure_never_writes_wifi_or_fw1() {
    let (mut queue, gate) = queue_and_gate();
    let wifi = intent(1, SendKind::ShareWifi);
    let fw1 = intent(2, SendKind::Fw1);
    queue.enqueue(wifi, 0);
    queue.enqueue(fw1, 0);
    let mut sink = RecordingSink::default();

    let polled = queue.poll_prechecked(&gate, current(), 0, invalid_wifi_reports);
    let result = match polled {
        QueuePoll::Finished(result) => result,
        QueuePoll::Handoff(next) => {
            let seq = next.seq;
            let outcome = gate.send_checked(&mut sink, *next);
            queue.finish(seq, outcome, 0).into_iter().collect()
        }
        QueuePoll::Waiting => panic!("expected the invalid Wi-Fi request to fail"),
    };
    assert_eq!(
        result,
        [SendResult {
            send: wifi,
            outcome: SendOutcome::Failed
        }]
    );
    assert_eq!(
        finished(queue.poll(&gate, current(), 0, no_reports)),
        [SendResult {
            send: fw1,
            outcome: SendOutcome::Dropped(DropReason::WifiNotSent)
        }]
    );
    assert_eq!(sink.attempts, 0);
    assert!(sink.written.is_empty());
    assert!(queue.take_logs().iter().any(|log| {
        log.id == CommandId::Tc12
            && log.action == LogAction::AssemblyRejected(AssemblyError::TextTooLong)
    }));
}

#[test]
fn every_wifi_report_write_failure_stops_the_batch_and_its_fw1() {
    for failed_report in 0..4 {
        let (mut queue, gate) = queue_and_gate();
        let wifi = intent(1, SendKind::ShareWifi);
        let fw1 = intent(2, SendKind::Fw1);
        queue.enqueue(wifi, 0);
        queue.enqueue(fw1, 0);
        let mut sink = RecordingSink::default();

        for report in 0..=failed_report {
            sink.fail = report == failed_report;
            assert_eq!(
                transmit(&mut queue, &gate, &mut sink, report as u64 * 10, wifi),
                sink.fail.then_some(SendResult {
                    send: wifi,
                    outcome: SendOutcome::Failed
                }),
                "failure at report {}",
                failed_report + 1
            );
        }
        let now = (failed_report as u64 + 1) * 10;
        assert_eq!(
            finished(queue.poll(&gate, current(), now, no_reports)),
            [SendResult {
                send: fw1,
                outcome: SendOutcome::Dropped(DropReason::WifiNotSent)
            }]
        );
        waiting(queue.poll(&gate, current(), now + 10, no_reports));
        assert_eq!(sink.attempts, failed_report + 1);
        assert_eq!(sink.written.len(), failed_report);
        assert_redacted(&queue.take_logs());
    }
}

#[test]
fn invalidated_wifi_and_its_fw1_are_dropped_before_any_assembly() {
    for reason in [
        DropReason::Disconnected,
        DropReason::HostChanged,
        DropReason::WifiChanged,
    ] {
        let (mut queue, gate) = queue_and_gate();
        let wifi = intent(1, SendKind::ShareWifi);
        let fw1 = intent(2, SendKind::Fw1);
        queue.enqueue(wifi, 0);
        queue.enqueue(fw1, 0);
        let mut changed = current();
        match reason {
            DropReason::Disconnected => changed.connections[0] = Some(ConnId(10)),
            DropReason::HostChanged => changed.host = HostGen(10),
            DropReason::WifiChanged => changed.wifi = WifiGen(10),
            _ => unreachable!(),
        }
        for send in [wifi, fw1] {
            assert_eq!(
                finished(queue.poll(&gate, changed, 0, no_reports)),
                [SendResult {
                    send,
                    outcome: SendOutcome::Dropped(reason)
                }]
            );
        }
        waiting(queue.poll(&gate, changed, 10, no_reports));
    }
}

#[test]
fn handover_builder_failure_preserves_the_three_already_sent_commands() {
    let (mut queue, gate) = queue_and_gate();
    let sends = handover(&mut queue, 0);
    let mut sink = RecordingSink::default();
    for (index, send) in sends[..3].iter().enumerate() {
        assert_eq!(
            transmit(&mut queue, &gate, &mut sink, index as u64 * 10, *send),
            Some(SendResult {
                send: *send,
                outcome: SendOutcome::Sent
            })
        );
    }
    assert_eq!(
        finished(queue.poll_prechecked(&gate, current(), 30, invalid_wifi_reports)),
        [SendResult {
            send: sends[3],
            outcome: SendOutcome::Failed
        }]
    );
    assert_eq!(
        finished(queue.poll(&gate, current(), 30, no_reports)),
        [SendResult {
            send: sends[4],
            outcome: SendOutcome::Dropped(DropReason::WifiNotSent)
        }]
    );
    assert_eq!(sink.attempts, 3);
    assert_eq!(sink.texts(), ["FW2", "WS", "WcJP"]);
    let logs = queue.take_logs();
    assert!(
        logs.iter()
            .all(|log| log.reason == Some(SendReason::WifiHandover))
    );
    assert_redacted(&logs);
}

#[test]
fn replay_handover_failure_then_new_ws_response_recovers() {
    let fixture = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/commands/wifi-handover-recovery.csv"
    ));
    let (mut queue, gate) = queue_and_gate();
    let mut sink = RecordingSink::default();
    let mut sends = Vec::new();
    let mut previous = 0;
    for line in fixture
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split(',').collect();
        let now: u64 = fields[0].parse().unwrap();
        assert!(now >= previous, "the fixture must be chronological");
        previous = now;
        match fields[1] {
            "handover" => sends.extend(handover(&mut queue, now)),
            "ws_response" => {
                for (seq, kind) in [(6, SendKind::ShareWifi), (7, SendKind::Fw1)] {
                    let mut send = intent(seq, kind);
                    send.at_ms = now;
                    assert_eq!(queue.enqueue(send, now), None);
                    sends.push(send);
                }
            }
            action @ ("send" | "fail" | "drop") => {
                let seq: u64 = fields[2].parse().unwrap();
                let expected = sends
                    .iter()
                    .find(|send| send.seq == IntentSeq(seq))
                    .copied()
                    .unwrap();
                let result = if action == "drop" {
                    let dropped = finished(queue.poll(&gate, current(), now, no_reports));
                    assert_eq!(dropped.len(), 1);
                    Some(dropped[0])
                } else {
                    sink.fail = action == "fail";
                    transmit(&mut queue, &gate, &mut sink, now, expected)
                };
                let outcome = match fields[3] {
                    "pending" => None,
                    "sent" => Some(SendOutcome::Sent),
                    "failed" => Some(SendOutcome::Failed),
                    "wifi_not_sent" => Some(SendOutcome::Dropped(DropReason::WifiNotSent)),
                    _ => panic!("unknown fixture outcome"),
                };
                assert_eq!(
                    result,
                    outcome.map(|outcome| SendResult {
                        send: expected,
                        outcome
                    }),
                    "{line}"
                );
            }
            _ => panic!("unknown fixture event"),
        }
        assert_eq!(sink.attempts, fields[4].parse::<usize>().unwrap(), "{line}");
        assert_eq!(
            sink.written.len(),
            fields[5].parse::<usize>().unwrap(),
            "{line}"
        );
    }
    assert_eq!(
        sink.texts(),
        [
            "FW2",
            "WS",
            "WcJP",
            "Wf5170",
            "Wf5170",
            "WsTEST-NET-143",
            "Wt00",
            "WpTEST-KEY-143",
            "FW1"
        ]
    );
    waiting(queue.poll(&gate, current(), previous + 10, no_reports));
    assert_redacted(&queue.take_logs());
}
