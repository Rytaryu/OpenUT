use std::fs;
use std::sync::mpsc::{self, Sender};

use openut_command::Report;
use openut_runtime::Config;

use super::*;
use crate::dongle_send::FeatureSink;
use crate::hub_camera_rate::{CameraRate as SelectedRate, Source};
use crate::paths::TestDirectory;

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

fn drain(transport: &mut K4Transport, tracker: &mut TrackerEvents, at_ms: u64) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while transport.needs_tick() {
        assert!(Instant::now() < deadline, "synthetic sender did not finish");
        transport.step(at_ms, 1234, tracker, Vec::new());
        thread::yield_now();
    }
}

#[test]
fn a_saved_choice_does_not_resend_and_each_new_connection_gets_its_queued_value() {
    let directory = TestDirectory::new().unwrap();
    let path = directory.0.join("config.toml");
    fs::write(&path, "[notify]\nsteamvr = true\n").unwrap();
    let frequency = FrequencySettings::new(Some(path), SelectedRate::Hz60, Source::Hub);
    let mut tracker = TrackerEvents::trial_with_config(Config {
        host_pick_ms: 100,
        ..Config::default()
    });
    let gate = Arc::new(SendGate::with_features(
        tracker.current(),
        openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
    ));
    let (sender, received) = mpsc::channel();
    let worker = SendWorker::spawn(Arc::clone(&gate), move || Some(RecordingSink(sender))).unwrap();
    let mut transport = K4Transport::with_worker(0, gate, worker, CameraRate::Hz50, *b"FR")
        .with_frequency(frequency.clone());
    let initial = tracker.start(0);
    transport.step(0, 1234, &mut tracker, initial);
    for report in fixture().into_iter().take(2) {
        let input = tracker.report(&report);
        transport.step(report.mono_us / 1000, 1234, &mut tracker, input);
    }
    let output = tracker.advance_to(141);
    transport.step(141, 1234, &mut tracker, output);
    assert_eq!(
        transport.camera_rates.values().copied().collect::<Vec<_>>(),
        [SelectedRate::Hz60]
    );
    assert!(!frequency.snapshot().pending);

    // TC-07 is queued behind the outstanding initial command. Saving must not change it.
    frequency.select(50).unwrap();
    assert_eq!(frequency.snapshot().rate, SelectedRate::Hz50);
    assert_eq!(
        transport.camera_rates.values().copied().collect::<Vec<_>>(),
        [SelectedRate::Hz60]
    );
    drain(&mut transport, &mut tracker, 141);
    assert!(transport.camera_rates.is_empty());
    assert!(
        frequency.snapshot().pending,
        "the current connection received the queued 60 Hz"
    );
    let mut reports: Vec<_> = received.try_iter().collect();
    assert_eq!(
        reports
            .iter()
            .filter(|(_, bytes)| bytes.starts_with(b"ACF"))
            .collect::<Vec<_>>(),
        [&(2, b"ACF60".to_vec())]
    );

    transport.step(150, 1234, &mut tracker, Vec::new());
    assert!(
        received.try_iter().next().is_none(),
        "a saved preference does not generate any command"
    );
    for report in fixture().into_iter().skip(2) {
        let input = tracker.report(&report);
        let at_ms = report.mono_us / 1000;
        transport.step(at_ms, 1234, &mut tracker, input);
        drain(&mut transport, &mut tracker, at_ms);
    }
    reports.extend(received.try_iter());
    let camera: Vec<_> = reports
        .iter()
        .filter(|(_, bytes)| bytes.starts_with(b"ACF"))
        .cloned()
        .collect();
    assert_eq!(camera, [(2, b"ACF60".to_vec()), (1, b"ACF50".to_vec())]);
    assert!(
        frequency.snapshot().pending,
        "the old 60 Hz connection is still present"
    );

    let old_connection = tracker.current().connections[2].unwrap();
    let mut disconnected = fixture().remove(0);
    disconnected.mono_us = 1_700_000;
    disconnected.bytes[5] = 1;
    let input = tracker.report(&disconnected);
    transport.step(1700, 1234, &mut tracker, input);
    drain(&mut transport, &mut tracker, 1700);
    assert!(
        !frequency.snapshot().pending,
        "all remaining connections received 50 Hz"
    );

    for (mut report, at_ms) in fixture().into_iter().take(2).zip([1800, 1850]) {
        report.mono_us = at_ms * 1000;
        let input = tracker.report(&report);
        transport.step(at_ms, 1234, &mut tracker, input);
        drain(&mut transport, &mut tracker, at_ms);
    }
    assert_ne!(tracker.current().connections[2], Some(old_connection));
    let output = tracker.advance_to(1951);
    transport.step(1951, 1234, &mut tracker, output);
    drain(&mut transport, &mut tracker, 1951);
    let later: Vec<_> = received
        .try_iter()
        .filter(|(_, bytes)| bytes.starts_with(b"ACF"))
        .collect();
    assert_eq!(later, [(2, b"ACF50".to_vec())]);
    assert!(!frequency.snapshot().pending);
    transport.stop(2000, &mut tracker);
}

#[test]
fn shadow_camera_rate_completions_never_claim_a_tracker_received_a_preference() {
    let directory = TestDirectory::new().unwrap();
    let frequency = FrequencySettings::new(
        Some(directory.0.join("config.toml")),
        SelectedRate::Hz60,
        Source::Default,
    );
    let mut tracker = TrackerEvents::new();
    let mut transport = K4Transport::shadow(
        0,
        tracker.current(),
        openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
    )
    .with_frequency(frequency.clone());
    let initial = tracker.start(0);
    transport.step(0, 1234, &mut tracker, initial);
    for report in fixture().into_iter().take(2) {
        let input = tracker.report(&report);
        transport.step(report.mono_us / 1000, 1234, &mut tracker, input);
    }
    let output = tracker.advance_to(1041);
    transport.step(1041, 1234, &mut tracker, output);
    frequency.select(50).unwrap();
    drain(&mut transport, &mut tracker, 1041);
    assert!(!frequency.snapshot().pending);
    assert!(transport.camera_rates.is_empty());
}

#[test]
fn an_in_flight_camera_rate_receipt_cannot_apply_to_a_reused_slot() {
    struct HeldCameraSink {
        reports: Sender<(u8, Vec<u8>)>,
        entered: Sender<()>,
        resume: mpsc::Receiver<()>,
        held: bool,
    }
    impl FeatureSink for HeldCameraSink {
        fn send(&mut self, report: &Report) -> bool {
            let bytes = report.as_bytes_for_transport();
            let end = 12 + usize::from(bytes[11]);
            let command = bytes[12..end].to_vec();
            self.reports
                .send((bytes[4] & 0xf, command.clone()))
                .unwrap();
            if !self.held && command.starts_with(b"ACF") {
                self.held = true;
                self.entered.send(()).unwrap();
                self.resume.recv_timeout(Duration::from_secs(5)).is_ok()
            } else {
                true
            }
        }
    }

    let directory = TestDirectory::new().unwrap();
    let frequency = FrequencySettings::new(
        Some(directory.0.join("config.toml")),
        SelectedRate::Hz60,
        Source::Default,
    );
    let mut tracker = TrackerEvents::trial_with_config(Config {
        host_pick_ms: 100,
        ..Config::default()
    });
    let gate = Arc::new(SendGate::with_features(
        tracker.current(),
        openut_command::FeatureSet::all().restricted_to(&[openut_command::Operation::Tracking]),
    ));
    let (reports, received) = mpsc::channel();
    let (entered, did_enter) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let worker = SendWorker::spawn(Arc::clone(&gate), move || {
        Some(HeldCameraSink {
            reports,
            entered,
            resume,
            held: false,
        })
    })
    .unwrap();
    let mut transport = K4Transport::with_worker(0, gate, worker, CameraRate::Hz60, *b"FR")
        .with_frequency(frequency.clone());
    let initial = tracker.start(0);
    transport.step(0, 1234, &mut tracker, initial);
    for report in fixture().into_iter().take(2) {
        let input = tracker.report(&report);
        transport.step(report.mono_us / 1000, 1234, &mut tracker, input);
    }
    let output = tracker.advance_to(141);
    transport.step(141, 1234, &mut tracker, output);
    frequency.select(50).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while did_enter.try_recv().is_err() {
        assert!(
            Instant::now() < deadline,
            "camera rate never reached the fake HID call"
        );
        transport.step(141, 1234, &mut tracker, Vec::new());
        thread::yield_now();
    }
    let previous = tracker.current().connections[2].unwrap();
    let mut disconnected = fixture().remove(0);
    disconnected.mono_us = 200_000;
    disconnected.bytes[5] = 1;
    let input = tracker.report(&disconnected);
    transport.step(200, 1234, &mut tracker, input);
    for (mut report, at_ms) in fixture().into_iter().take(2).zip([250, 275]) {
        report.mono_us = at_ms * 1000;
        let input = tracker.report(&report);
        transport.step(at_ms, 1234, &mut tracker, input);
    }
    assert_ne!(tracker.current().connections[2], Some(previous));
    release.send(()).unwrap();
    drain(&mut transport, &mut tracker, 300);
    assert!(
        !frequency.snapshot().pending,
        "the old 60 Hz receipt belongs only to the old connection"
    );
    let output = tracker.advance_to(376);
    transport.step(376, 1234, &mut tracker, output);
    drain(&mut transport, &mut tracker, 376);
    let camera: Vec<_> = received
        .try_iter()
        .filter(|(_, command)| command.starts_with(b"ACF"))
        .collect();
    assert_eq!(camera, [(2, b"ACF60".to_vec()), (2, b"ACF50".to_vec())]);
    assert!(!frequency.snapshot().pending);
    transport.stop(400, &mut tracker);
}
