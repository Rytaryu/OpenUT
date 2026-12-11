use std::io::Cursor;
use std::thread;
use std::time::{Duration, Instant};

use openut_command::CommandId;
use openut_core::event::Event;
use openut_dongle::record::{RawReport, Record, RecordReader};

use super::*;
use crate::dongle_send::queue::LogAction;

mod exit;

mod frequency;

mod mvp;

mod pairing;

mod power;

mod setup;

mod wake;

const RECORDING: &str =
    include_str!("../../../crates/openut-runtime/tests/fixtures/k4-host-wifi/dongle.jsonl");
const START_IDS: [CommandId; 8] = [
    CommandId::Tc05,
    CommandId::Tc08,
    CommandId::Tc07,
    CommandId::Tc06,
    CommandId::Tc11,
    CommandId::Tc09,
    CommandId::Tc02,
    CommandId::Tc10,
];

fn fixture() -> Vec<RawReport> {
    fixture_with_wifi(b"WHtest-network-xy,test-password,5170")
}

fn fixture_with_wifi(fields: &[u8]) -> Vec<RawReport> {
    let mut reader = RecordReader::new(Cursor::new(RECORDING)).expect("synthetic recording header");
    let mut reports = Vec::new();
    while let Some(Record::Input(mut report)) = reader.read_record().expect("synthetic input row") {
        if report.mono_us == 1_100_000 {
            // D-155: the synthetic name spans Ws and its alphabetic Wt continuation.
            report.bytes.truncate(11);
            report.bytes.push(u8::try_from(fields.len() + 1).unwrap());
            report.bytes.push(b'2');
            report.bytes.extend_from_slice(fields);
        }
        reports.push(report);
    }
    reports
}

fn replay(tracker: &mut TrackerEvents, transport: &mut K4Transport) -> (Vec<Output>, Vec<SendLog>) {
    replay_reports(tracker, transport, fixture(), |_, _, _| {})
}

fn replay_reports(
    tracker: &mut TrackerEvents,
    transport: &mut K4Transport,
    reports: impl IntoIterator<Item = RawReport>,
    mut observe: impl FnMut(u64, &RawReport, &[Output]),
) -> (Vec<Output>, Vec<SendLog>) {
    let initial = tracker.start(0);
    let mut outputs = transport.step(0, 1234, tracker, initial);
    for report in reports {
        let at_ms = report.mono_us / 1000;
        let input = tracker.report(&report);
        let mut batch = transport.step(at_ms, 1234, tracker, input);
        let deadline = Instant::now() + Duration::from_secs(5);
        while transport.needs_tick() {
            assert!(
                Instant::now() < deadline,
                "sender did not finish its synthetic reports"
            );
            thread::yield_now();
            batch.extend(transport.step(at_ms, 1234, tracker, Vec::new()));
        }
        observe(at_ms, &report, &batch);
        outputs.extend(batch);
    }
    let logs = transport.take_logs();
    assert!(
        outputs
            .iter()
            .all(|output| !matches!(output, Output::Send(_)))
    );
    for line in logs.iter().map(ToString::to_string) {
        assert!(!line.contains("test-network"));
        assert!(!line.contains("test-password"));
        assert!(!line.contains("a200000001"));
        assert!(!line.contains("a100000002"));
    }
    (outputs, logs)
}

#[test]
fn trial_recording_keeps_private_fields_out_of_console_logs_and_shared_output() {
    use std::fs;

    use openut_command::Report;
    use openut_dongle::anonymize::anonymize_recording;
    use openut_dongle::record::EndReason;
    use openut_dongle::run::Stamp;
    use openut_dongle::summary::write_summary;

    use crate::dongle_send::FeatureSink;
    use crate::paths::TestDirectory;
    use crate::run::display::TrackingDisplay;
    use crate::run::recording::{PRIVATE_RECORDING_NOTICE, Recording};

    struct FakeSink;
    impl FeatureSink for FakeSink {
        fn send(&mut self, _: &Report) -> bool {
            true
        }
    }

    const SERIAL: &str = "synthetic-full-serial-1001";
    let directory = TestDirectory::new().unwrap();
    let header = RecordReader::new(Cursor::new(RECORDING)).unwrap();
    let mut recording = Recording::open(
        &directory.0,
        Stamp {
            mono_us: 0,
            wall_ms: 0,
        },
        header.header().device,
        false,
    )
    .unwrap();
    let mut reports = fixture();
    // Preserve slot hints while making raw addresses distinct from export replacements.
    for report in &mut reports {
        let address = match report.bytes[0] {
            0x18 => 7,
            0x28 => 4,
            _ => panic!("unexpected synthetic report type"),
        };
        report.bytes[address + 1..address + 4].copy_from_slice(&[0xd1, 0xe2, 0xf3]);
    }
    let mut identity = reports[1].clone();
    identity.mono_us = 30_000;
    identity.wall_ms = 30;
    identity.bytes.truncate(11);
    let serial_message = format!("2NADS{SERIAL}");
    identity
        .bytes
        .push(u8::try_from(serial_message.len()).unwrap());
    identity.bytes.extend_from_slice(serial_message.as_bytes());
    reports.insert(1, identity);

    let mut tracker = TrackerEvents::trial();
    let gate = Arc::new(SendGate::with_features(
        tracker.current(),
        openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
    ));
    let worker = SendWorker::spawn(Arc::clone(&gate), || Some(FakeSink)).unwrap();
    let mut transport = K4Transport::with_worker(0, gate, worker, CameraRate::Hz50, *b"FR");
    let mut display = TrackingDisplay::new();
    let mut console = Vec::new();
    let (_, logs) = replay_reports(&mut tracker, &mut transport, reports, |at, raw, batch| {
        recording.capture(&crate::run::capture::CaptureItem::Report(raw.clone()), 0);
        console.extend(display.apply(at, batch.iter().cloned()));
        console.extend(display.lines());
    });
    assert_eq!(commands(&logs, Mode::Device), expected_commands());
    assert!(console.iter().any(|line| line.contains("…1001")));
    transport.stop(1601, &mut tracker);
    let recording_notices = recording.finish_and_join(
        Stamp {
            mono_us: 1_601_000,
            wall_ms: 1601,
        },
        EndReason::Complete,
    );
    assert!(
        recording_notices
            .iter()
            .any(|line| line.contains("記録を閉じました"))
    );
    console.push(PRIVATE_RECORDING_NOTICE.to_owned());
    assert!(console.last().unwrap().contains("export --anonymize"));

    let sessions = directory.0.join("OpenUT").join("dongle").join("sessions");
    let session = fs::read_dir(&sessions)
        .unwrap()
        .filter_map(Result::ok)
        .find(|entry| entry.file_type().unwrap().is_dir())
        .unwrap()
        .path();
    let mut input = openut_dongle::record::session::open_recording(&session).unwrap();
    let mut raw = Vec::new();
    std::io::Read::read_to_end(&mut input, &mut raw).unwrap();
    let mut summary = Vec::new();
    write_summary(Cursor::new(&raw), &mut summary, None).unwrap();
    let shared = anonymize_recording(Cursor::new(&raw), None).unwrap();
    let private_text = [
        SERIAL,
        "test-network",
        "test-password",
        "a2d1e2f301",
        "a1d1e2f302",
        "a2:d1:e2:f3:01",
        "a1:d1:e2:f3:02",
    ];
    for message in console
        .into_iter()
        .chain(logs.iter().map(ToString::to_string))
        .chain([String::from_utf8(summary).unwrap()])
    {
        let message = message.to_ascii_lowercase();
        for value in private_text {
            assert!(!message.contains(value));
        }
    }
    let private_bytes = [
        SERIAL.as_bytes(),
        b"test-network",
        b"test-password",
        &[0xa2, 0xd1, 0xe2, 0xf3, 1],
        &[0xa1, 0xd1, 0xe2, 0xf3, 2],
    ];
    for (recording, anonymized) in [(raw.as_slice(), false), (shared.as_bytes(), true)] {
        let mut reader = RecordReader::new(Cursor::new(recording)).unwrap();
        assert_eq!(reader.header().anonymized, anonymized);
        let mut observed = [false; 5];
        let mut last = None;
        while let Some(row) = reader.read_record().unwrap() {
            if let Record::Input(raw) = &row {
                for (found, private) in observed.iter_mut().zip(private_bytes) {
                    *found |= raw
                        .bytes
                        .windows(private.len())
                        .any(|bytes| bytes == private);
                }
            }
            last = Some(row);
        }
        assert_eq!(observed, [!anonymized; 5]);
        assert!(matches!(
            last,
            Some(Record::Footer {
                reason: EndReason::Complete,
                ..
            })
        ));
    }
}

fn commands(logs: &[SendLog], mode: Mode) -> Vec<CommandId> {
    logs.iter()
        .map(|log| {
            assert_eq!(log.mode, mode);
            assert_eq!(log.action, LogAction::Sent);
            log.id
        })
        .collect()
}

fn expected_commands() -> Vec<CommandId> {
    START_IDS
        .into_iter()
        .chain(START_IDS)
        .chain([CommandId::Tc12, CommandId::Tc09])
        .collect()
}

#[test]
fn shadow_replays_the_command_order_without_a_transport_or_physical_wifi_event() {
    let mut tracker = TrackerEvents::new();
    let mut transport = K4Transport::shadow(
        0,
        tracker.current(),
        openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
    );
    assert!(!transport.active());
    let (outputs, logs) = replay(&mut tracker, &mut transport);
    assert_eq!(commands(&logs, Mode::Shadow), expected_commands());
    assert!(
        logs.iter()
            .all(|entry| entry.to_string().contains("送信候補"))
    );
    assert!(
        !outputs
            .iter()
            .any(|output| matches!(output, Output::Event(Event::WifiAssigned { .. })))
    );
    transport.stop(1601, &mut tracker);
    assert!(!transport.needs_tick());
}

#[test]
fn trial_replays_the_same_logical_order_and_the_real_physical_reports() {
    use std::sync::mpsc::{self, Sender};

    use openut_command::Report;

    use crate::dongle_send::FeatureSink;

    struct RecordingSink(Sender<(u8, Vec<u8>)>);

    impl FeatureSink for RecordingSink {
        fn send(&mut self, report: &Report) -> bool {
            let bytes = report.as_bytes_for_transport();
            let end = 12 + usize::from(bytes[11]);
            self.0
                .send((bytes[4] & 0xf, bytes[12..end].to_vec()))
                .is_ok()
        }
    }

    let mut tracker = TrackerEvents::trial();
    let gate = Arc::new(SendGate::with_features(
        tracker.current(),
        openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
    ));
    let (report_tx, report_rx) = mpsc::channel();
    let worker = SendWorker::spawn(Arc::clone(&gate), move || Some(RecordingSink(report_tx)))
        .expect("create synthetic sender");
    let mut transport = K4Transport::with_worker(0, gate, worker, CameraRate::Hz50, *b"FR");
    assert!(transport.active());
    let (outputs, logs) = replay(&mut tracker, &mut transport);
    assert_eq!(commands(&logs, Mode::Device), expected_commands());
    assert_eq!(
        outputs
            .iter()
            .filter(|output| matches!(output, Output::Event(Event::WifiAssigned { .. })))
            .count(),
        1
    );

    let expected = [
        (2, "ANI2"),
        (2, "ATW"),
        (2, "ACF50"),
        (2, "ATS1234"),
        (2, "WcFR"),
        (2, "FW2"),
        (2, "ATM21"),
        (2, "pAS_TS0"),
        (1, "ANI1"),
        (1, "ATW"),
        (1, "ACF50"),
        (1, "ATS1234"),
        (1, "WcFR"),
        (1, "FW2"),
        (1, "ATM11"),
        (1, "pAS_TS0"),
        (1, "Wf5170"),
        (1, "Wstest-network-"),
        (1, "Wtxy"),
        (1, "Wptest-password"),
        (1, "FW1"),
    ];
    let actual: Vec<_> = report_rx.try_iter().collect();
    assert_eq!(actual.len(), expected.len());
    for ((slot, text), (expected_slot, expected_text)) in actual.iter().zip(expected) {
        assert_eq!(*slot, expected_slot);
        assert!(text == expected_text.as_bytes());
    }
    transport.stop(1601, &mut tracker);
    assert!(!transport.active());
}

#[test]
fn rejected_wifi_shape_logs_only_a_reason_and_does_not_send_the_wifi_tail() {
    use std::sync::mpsc::{self, Sender};

    use openut_command::{AssemblyError, Report};

    use crate::dongle_send::FeatureSink;

    struct RecordingSink(Sender<Vec<u8>>);
    impl FeatureSink for RecordingSink {
        fn send(&mut self, report: &Report) -> bool {
            let bytes = report.as_bytes_for_transport();
            self.0
                .send(bytes[12..12 + usize::from(bytes[11])].to_vec())
                .is_ok()
        }
    }

    let cases = [
        (
            format!("WH{},test-password,5170", "N".repeat(13)),
            AssemblyError::WifiNameLength,
        ),
        (
            format!("WH{},test-password,5170", "N".repeat(27)),
            AssemblyError::WifiNameLength,
        ),
        (
            format!("WHtest-network-xy,{},5170", "P".repeat(14)),
            AssemblyError::WifiPasswordLength,
        ),
        (
            "WHtest-network-xy,test-password,5170,07".to_owned(),
            AssemblyError::WifiFieldCount,
        ),
    ];
    let mut name_failure_line = None;
    for (fields, expected) in cases {
        let mut tracker = TrackerEvents::trial();
        let gate = Arc::new(SendGate::with_features(
            tracker.current(),
            openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
        ));
        let (report_tx, report_rx) = mpsc::channel();
        let worker = SendWorker::spawn(Arc::clone(&gate), move || Some(RecordingSink(report_tx)))
            .expect("create synthetic sender");
        let mut transport = K4Transport::with_worker(0, gate, worker, CameraRate::Hz50, *b"FR");
        let (outputs, logs) = replay_reports(
            &mut tracker,
            &mut transport,
            fixture_with_wifi(fields.as_bytes()),
            |_, _, _| {},
        );
        let wifi = logs
            .iter()
            .find(|entry| entry.id == CommandId::Tc12)
            .expect("Wi-Fi assembly was attempted");
        assert_eq!(wifi.action, LogAction::AssemblyRejected(expected));
        let line = wifi.to_string();
        assert!(line.contains(&expected.to_string()));
        let reason = line
            .split_once("組み立て失敗")
            .expect("assembly failure is visible")
            .1;
        assert!(!reason.bytes().any(|byte| byte.is_ascii_digit()));
        if expected == AssemblyError::WifiNameLength {
            if let Some(previous) = &name_failure_line {
                assert_eq!(&line, previous);
            } else {
                name_failure_line = Some(line);
            }
        }
        assert!(logs.iter().any(|entry| {
            entry.id == CommandId::Tc09
                && matches!(
                    entry.action,
                    LogAction::Dropped {
                        reason: DropReason::WifiNotSent,
                        ..
                    }
                )
        }));
        assert!(
            !outputs
                .iter()
                .any(|output| matches!(output, Output::Event(Event::WifiAssigned { .. })))
        );
        let actual: Vec<_> = report_rx.try_iter().collect();
        assert_eq!(actual.len(), START_IDS.len() * 2);
        assert!(actual.iter().all(|payload| {
            payload != b"FW1"
                && ![b"Wf", b"Ws", b"Wt", b"Wp"]
                    .iter()
                    .any(|prefix| payload.starts_with(*prefix))
        }));
        let public = format!(
            "{outputs:?} {logs:?} {}",
            logs.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        )
        .to_ascii_lowercase();
        // Check the three private WH fields, not a malformed legacy auxiliary
        // value whose short digits can also occur in public timestamps or IDs.
        for value in fields.strip_prefix("WH").unwrap().split(',').take(3) {
            assert!(!public.contains(&value.to_ascii_lowercase()));
        }
        transport.stop(1601, &mut tracker);
    }
}

#[test]
fn stopping_drains_the_accepted_receipt_without_waiting_or_submitting_the_tail() {
    check_saved_stop_boundary(StopPhase::DuringCall);
}

#[test]
fn delayed_notice_keeps_the_started_boundary_after_the_receipt_is_reaped() {
    check_saved_stop_boundary(StopPhase::AfterCall);
}

#[test]
fn earlier_safety_stop_owns_the_boundary_when_the_foreground_disconnects() {
    check_saved_stop_boundary(StopPhase::BeforeInvalidation);
}

#[test]
fn saved_stop_does_not_repeat_a_previously_logged_invalidation() {
    check_saved_stop_boundary(StopPhase::AfterInvalidation);
}

enum StopPhase {
    DuringCall,
    AfterCall,
    BeforeInvalidation,
    AfterInvalidation,
}

fn check_saved_stop_boundary(phase: StopPhase) {
    use std::sync::mpsc::{self, Receiver, Sender};

    use openut_command::Report;
    use openut_runtime::{Config, DropReason};

    use super::super::send_safety::{SafetyReason, SendSafety};
    use crate::dongle_send::FeatureSink;

    const LIMIT: Duration = Duration::from_secs(5);

    struct HeldSink {
        entered: Sender<()>,
        resume: Receiver<()>,
        closed: Sender<()>,
    }

    impl FeatureSink for HeldSink {
        fn send(&mut self, _: &Report) -> bool {
            self.entered.send(()).unwrap();
            self.resume.recv_timeout(LIMIT).is_ok()
        }
    }

    impl Drop for HeldSink {
        fn drop(&mut self) {
            let _ = self.closed.send(());
        }
    }

    let mut tracker = TrackerEvents::trial_with_config(Config {
        host_pick_ms: 100,
        ..Config::default()
    });
    let gate = Arc::new(SendGate::with_features(
        tracker.current(),
        openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
    ));
    let (entered, did_enter) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let (closed, did_close) = mpsc::channel();
    let worker = SendWorker::spawn(Arc::clone(&gate), move || {
        Some(HeldSink {
            entered,
            resume,
            closed,
        })
    })
    .unwrap();
    let mut transport =
        K4Transport::with_worker(0, Arc::clone(&gate), worker, CameraRate::Hz50, *b"FR");
    let initial = tracker.start(0);
    transport.step(0, 1234, &mut tracker, initial);
    for report in fixture().into_iter().take(2) {
        let output = tracker.report(&report);
        transport.step(report.mono_us / 1000, 1234, &mut tracker, output);
    }
    let start_host = tracker.advance_to(141);
    transport.step(141, 1234, &mut tracker, start_host);
    did_enter.recv_timeout(LIMIT).unwrap();

    let disconnect = |at_ms, tracker: &mut TrackerEvents, transport: &mut K4Transport| {
        let mut leave = fixture().remove(0);
        leave.mono_us = 1000 * at_ms;
        leave.bytes[5] = 1;
        let disconnected = tracker.report(&leave);
        transport.step(at_ms, 1234, tracker, disconnected);
    };
    let safety = SendSafety::new(Arc::clone(&gate));
    assert!(safety.notice().is_none());
    let (stop_at, boundary_reason) = if matches!(phase, StopPhase::AfterInvalidation) {
        disconnect(250, &mut tracker, &mut transport);
        (251, DropReason::Disconnected)
    } else {
        (250, DropReason::Stopped)
    };
    safety.trip(stop_at, SafetyReason::HubAppeared);
    if matches!(phase, StopPhase::BeforeInvalidation) {
        disconnect(251, &mut tracker, &mut transport);
        assert!(!transport.active());
    }
    let notice = safety.notice().unwrap();
    let started = notice.started.unwrap();
    let notice_after_hid = matches!(phase, StopPhase::AfterCall);
    if notice_after_hid {
        release.send(()).unwrap();
        let deadline = Instant::now() + LIMIT;
        while transport.needs_tick() {
            assert!(Instant::now() < deadline, "accepted receipt did not arrive");
            thread::yield_now();
            transport.step(251, 1234, &mut tracker, Vec::new());
        }
    }

    transport.stop(252, &mut tracker);
    transport.record_stop_notice(notice);
    transport.stop_after_notice(253, &mut tracker, notice);
    assert!(!transport.active());
    assert_eq!(transport.needs_tick(), !notice_after_hid);
    if !notice_after_hid {
        assert_eq!(did_close.try_recv(), Err(mpsc::TryRecvError::Empty));
    }
    let logs = transport.take_logs();
    let boundary: Vec<_> = logs
        .iter()
        .filter_map(|entry| match entry.action {
            LogAction::StartedBeforeChange(reason) => {
                Some((entry.at_ms, entry.id, entry.target, entry.reason, reason))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        boundary,
        [(
            250,
            started.id,
            started.target,
            Some(started.reason),
            boundary_reason
        )]
    );
    let sent_before_notice: Vec<_> = logs
        .iter()
        .filter(|entry| entry.action == LogAction::Sent)
        .map(|entry| entry.id)
        .collect();

    if !notice_after_hid {
        transport.step(254, 1234, &mut tracker, Vec::new());
        assert!(transport.needs_tick());
        assert!(transport.take_logs().is_empty());
        release.send(()).unwrap();
    }
    let deadline = Instant::now() + LIMIT;
    while transport.needs_tick() {
        assert!(Instant::now() < deadline, "accepted receipt did not arrive");
        thread::yield_now();
        transport.step(255, 1234, &mut tracker, Vec::new());
    }
    did_close.recv_timeout(LIMIT).unwrap();
    assert_eq!(
        did_enter.recv_timeout(LIMIT),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    let sent_after_notice = commands(&transport.take_logs(), Mode::Device);
    if notice_after_hid {
        assert_eq!(sent_before_notice, [CommandId::Tc05]);
        assert!(sent_after_notice.is_empty());
    } else {
        assert!(sent_before_notice.is_empty());
        assert_eq!(sent_after_notice, [CommandId::Tc05]);
    }
    transport.step(256, 1234, &mut tracker, Vec::new());
    assert!(transport.take_logs().is_empty());
}

#[test]
fn a_transport_without_a_startup_wake_keeps_its_guidance_unavailable() {
    let transport = K4Transport::shadow(
        0,
        Current::default(),
        openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
    );
    assert_eq!(
        transport.wake_view(),
        openut_runtime::wake::WakeView {
            startup: openut_runtime::wake::StartupWakeOutcome::Unavailable,
            recorded_slots: None,
        }
    );
}
