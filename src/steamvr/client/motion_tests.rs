use std::cell::Cell;
use std::rc::Rc;

use super::*;
use crate::motion_record::{GapReason, GapSource, Row, SteamVrCause};
use crate::run::motion::ClientProducer;

#[derive(Default)]
struct BackendScript {
    connected: bool,
    reads: usize,
    discoveries: usize,
    devices: Vec<MotionDevice>,
    poses: Vec<TrackedPose>,
    pending: VecDeque<SteamVrEvent>,
    read_clock: Option<Rc<Cell<Instant>>>,
    worn: Option<bool>,
}

impl Backend for BackendScript {
    fn connect(&mut self) -> Result<(), String> {
        self.connected = true;
        Ok(())
    }
    fn disconnect(&mut self) {
        self.connected = false;
    }
    fn poll_event(&mut self) -> Option<SteamVrEvent> {
        self.pending.pop_front()
    }
    fn hmd_worn(&mut self) -> Option<bool> {
        self.worn
    }
    fn raw_poses(&mut self) -> Vec<TrackedPose> {
        self.reads += 1;
        if let Some(clock) = &self.read_clock {
            clock.set(clock.get() + Duration::from_millis(5));
        }
        self.poses.clone()
    }
    fn motion_devices(&mut self) -> Vec<MotionDevice> {
        self.discoveries += 1;
        self.devices.clone()
    }
    fn fingerprint(&mut self) -> Option<SpaceFingerprint> {
        SpaceFingerprint::new(
            8_888_888_888,
            Pose {
                position: Vec3::new(1.234567, -7.654321, 0.0),
                rotation: openut_space::Quat::IDENTITY,
            },
            None,
        )
    }
    fn overlay(&mut self, _command: OverlayCommand) -> OverlayResult {
        Ok(None)
    }
}

fn outbox() -> Outbox {
    let (events, _) = mpsc::sync_channel(EVENT_CAPACITY);
    let (samples, _) = mpsc::sync_channel(SAMPLE_CAPACITY);
    Outbox { events, samples }
}

fn device(i: u32, class: TrackedDeviceClass) -> MotionDevice {
    MotionDevice {
        device: i,
        class,
        hand: None,
        openut: false,
    }
}

fn pose(i: u32) -> TrackedPose {
    TrackedPose {
        device: i,
        class: Some(TrackedDeviceClass::Hmd),
        connected: true,
        valid: true,
        tracking_result: 200,
        matrix: [
            [1.0, 0.0, 0.0, 0.25],
            [0.0, 1.0, 0.0, 1.5],
            [0.0, 0.0, 1.0, -0.75],
        ],
        pose: Some(Pose {
            position: Vec3::new(0.25, 1.5, -0.75),
            rotation: openut_space::Quat::IDENTITY,
        }),
        velocity_mps: Vec3::ZERO,
        angular_velocity_rps: Vec3::ZERO,
    }
}

#[test]
fn disabled_recording_adds_neither_pose_reads_nor_device_queries() {
    let origin = Instant::now();
    let mut worker = Worker::new(BackendScript::default(), origin, origin);
    let control = Control::default();
    for millis in 0..=1_000 {
        let now = origin + Duration::from_millis(millis);
        worker.poll(now, || now, &control, &outbox());
    }
    assert_eq!(worker.backend.reads, 0);
    assert_eq!(worker.backend.discoveries, 0);
}

fn reference_client(control: Arc<Control>, references: Receiver<ReferenceEnvelope>) -> Client {
    Client {
        control,
        commands: mpsc::sync_channel(OVERLAY_CAPACITY).0,
        events: mpsc::sync_channel(EVENT_CAPACITY).1,
        samples: mpsc::sync_channel(SAMPLE_CAPACITY).1,
        references,
        thread: None,
    }
}

#[test]
fn hot_estimation_subscription_stops_only_when_recording_is_also_off() {
    for recording in [false, true] {
        let origin = Instant::now();
        let control = Arc::new(Control::default());
        let (sender, received) = mpsc::sync_channel(256);
        let client = reference_client(Arc::clone(&control), received);
        let mut worker = Worker::new(BackendScript::default(), origin, origin);
        worker.reference_sender = Some(sender);
        let (producer, recorded) = ClientProducer::test_channel(256);
        worker.motion = recording.then_some(producer);
        client.set_estimate_enabled(true);
        for n in 0..60 {
            let now = origin + RECORD_INTERVAL * n;
            worker.poll(now, || now, &control, &outbox());
        }
        let enabled_reads = worker.backend.reads;
        assert!((59..=61).contains(&enabled_reads));
        assert_eq!(
            client
                .reference_updates()
                .filter(|row| matches!(row, ReferenceUpdate::Snapshot(_)))
                .count(),
            enabled_reads
        );
        client.set_estimate_enabled(false);
        for n in 60..120 {
            let now = origin + RECORD_INTERVAL * n;
            worker.poll(now, || now, &control, &outbox());
        }
        assert_eq!(
            worker.backend.reads - enabled_reads,
            if recording { 60 } else { 0 }
        );
        assert!(client.reference_updates().next().is_none());
        let before_restart = worker.backend.reads;
        client.set_estimate_enabled(true);
        for n in 120..180 {
            let now = origin + RECORD_INTERVAL * n;
            worker.poll(now, || now, &control, &outbox());
        }
        assert_eq!(worker.backend.reads - before_restart, 60);
        assert_eq!(
            client
                .reference_updates()
                .filter(|row| matches!(row, ReferenceUpdate::Snapshot(_)))
                .count(),
            60
        );
        let recorded_reads = recorded
            .try_iter()
            .filter(|row| matches!(row, Row::Vr(_)))
            .count();
        assert_eq!(
            recorded_reads,
            if recording { worker.backend.reads } else { 0 }
        );
    }
}

#[test]
fn rapid_off_on_discards_queued_and_in_flight_old_generation_samples_and_resets() {
    let origin = Instant::now();
    let control = Arc::new(Control::default());
    let (sender, received) = mpsc::sync_channel(4);
    let client = reference_client(Arc::clone(&control), received);
    let mut worker = Worker::new(BackendScript::default(), origin, origin);
    worker.reference_sender = Some(sender.clone());
    client.set_estimate_enabled(true);
    worker.poll(origin, || origin, &control, &outbox());
    let old_generation = worker.reference_generation;
    worker.pending_reference_reset = Some((0, ReferenceReset::SpaceChanged));
    client.set_estimate_enabled(false);
    client.set_estimate_enabled(true);
    // Simulate a native call which began before OFF but finished after ON.
    sender
        .try_send(ReferenceEnvelope {
            generation: old_generation,
            update: ReferenceUpdate::Snapshot(crate::motion_record::Vr { t: 0, dev: vec![] }),
        })
        .unwrap();
    sender
        .try_send(ReferenceEnvelope {
            generation: old_generation,
            update: ReferenceUpdate::Reset {
                at_us: 0,
                reason: ReferenceReset::SpaceChanged,
            },
        })
        .unwrap();
    assert!(client.reference_updates().next().is_none());
    let now = origin + RECORD_INTERVAL;
    worker.poll(now, || now, &control, &outbox());
    assert_ne!(worker.reference_generation, old_generation);
    assert!(worker.pending_reference_reset.is_none());
    let updates: Vec<_> = client.reference_updates().collect();
    assert_eq!(updates.len(), 1);
    assert!(matches!(&updates[0], ReferenceUpdate::Snapshot(sample) if sample.t > 0));
}

#[test]
fn recording_waits_for_sixty_hz_deadlines_and_refreshes_metadata_once_per_second() {
    let origin = Instant::now();
    let (producer, rows) = ClientProducer::test_channel(256);
    let mut worker = Worker::new(BackendScript::default(), origin, origin);
    worker.motion = Some(producer);
    let control = Control::default();
    let mut now = origin;
    let end = origin + Duration::from_secs(1);
    while now < end {
        worker.poll(now, || now, &control, &outbox());
        let wait = worker.wait(now, None);
        assert!(!wait.is_zero());
        assert!(wait <= RECORD_INTERVAL);
        now += wait;
    }
    worker.poll(end, || end, &control, &outbox());
    let rows: Vec<_> = rows.try_iter().collect();
    let samples: Vec<_> = rows
        .iter()
        .filter_map(|row| match row {
            Row::Vr(row) => Some(row),
            _ => None,
        })
        .collect();
    assert!(
        (59..=61).contains(&samples.len()),
        "{} samples",
        samples.len()
    );
    assert!(samples.iter().all(|row| row.dev.is_empty()));
    assert_eq!(worker.backend.reads, samples.len());
    assert_eq!(worker.backend.discoveries, 2);
}

#[test]
fn recording_filters_classes_and_openut_and_retains_invalid_finite_values() {
    let origin = Instant::now();
    let (producer, rows) = ClientProducer::test_channel(16);
    let mut controller = device(1, TrackedDeviceClass::Controller);
    controller.hand = Some(ControllerHand::Left);
    let mut own = device(3, TrackedDeviceClass::GenericTracker);
    own.openut = true;
    let backend = BackendScript {
        devices: vec![
            device(0, TrackedDeviceClass::Hmd),
            controller,
            device(2, TrackedDeviceClass::GenericTracker),
            own,
            device(4, TrackedDeviceClass::Other),
        ],
        poses: vec![
            TrackedPose {
                valid: false,
                tracking_result: 300,
                ..pose(0)
            },
            TrackedPose {
                connected: false,
                ..pose(1)
            },
            TrackedPose {
                matrix: [[f32::NAN; 4]; 3],
                ..pose(2)
            },
            pose(3),
            pose(4),
        ],
        ..BackendScript::default()
    };
    let mut worker = Worker::new(backend, origin, origin);
    worker.motion = Some(producer);
    worker.poll(origin, || origin, &Control::default(), &outbox());
    let sample = rows
        .try_iter()
        .find_map(|row| match row {
            Row::Vr(row) => Some(row),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        sample.dev.iter().map(|dev| dev.i).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    assert!(!sample.dev[0].ok);
    assert_eq!(sample.dev[0].r, 300);
    assert!(sample.dev[0].p.is_some());
    assert_eq!(sample.dev[1].hand, Some(crate::motion_record::Hand::Left));
    assert!(!sample.dev[1].on);
    assert_eq!((sample.dev[1].p, sample.dev[1].q), (None, None));
    assert_eq!((sample.dev[2].p, sample.dev[2].q), (None, None));
    let json = serde_json::to_value(Row::Vr(sample)).unwrap();
    assert!(json["dev"][1].get("p").is_none());
    assert!(json["dev"][2].get("q").is_none());
}

#[test]
fn newly_discovered_devices_enter_the_recording_within_one_second() {
    let origin = Instant::now();
    let (producer, rows) = ClientProducer::test_channel(256);
    let mut worker = Worker::new(BackendScript::default(), origin, origin);
    worker.motion = Some(producer);
    let control = Control::default();
    worker.poll(origin, || origin, &control, &outbox());
    worker
        .backend
        .devices
        .push(device(9, TrackedDeviceClass::Controller));
    worker.backend.poses.push(pose(9));
    let before = origin + Duration::from_millis(999);
    worker.poll(before, || before, &control, &outbox());
    assert_eq!(worker.backend.discoveries, 1);
    let after = origin + Duration::from_secs(1);
    worker.poll(after, || after, &control, &outbox());
    let rows: Vec<_> = rows
        .try_iter()
        .filter_map(|row| match row {
            Row::Vr(row) => Some(row),
            _ => None,
        })
        .collect();
    assert!(rows[0].dev.is_empty());
    assert!(rows[1].dev.is_empty());
    assert_eq!(rows.last().unwrap().dev[0].i, 9);
    assert_eq!(worker.backend.discoveries, 2);
}

#[test]
fn connection_events_are_typed_without_space_identity_and_disconnect_stops_samples() {
    let origin = Instant::now();
    let (producer, rows) = ClientProducer::test_channel(16);
    let backend = BackendScript {
        pending: [
            SteamVrEvent::SpaceChangedBy(SpaceChangeCause::ChaperoneUniverseHasChanged),
            SteamVrEvent::Quit,
        ]
        .into(),
        ..BackendScript::default()
    };
    let mut worker = Worker::new(backend, origin, origin);
    worker.motion = Some(producer);
    let control = Control::default();
    worker.poll(origin, || origin, &control, &outbox());
    let rows: Vec<_> = rows.try_iter().collect();
    let events: Vec<_> = rows
        .iter()
        .filter_map(|row| match row {
            Row::SteamVr(row) => Some(*row),
            _ => None,
        })
        .collect();
    assert_eq!(events.len(), 3);
    assert_eq!(
        events[0].event,
        crate::motion_record::SteamVrEvent::Connected
    );
    assert_eq!(
        events[1].event,
        crate::motion_record::SteamVrEvent::SpaceChanged
    );
    assert_eq!(
        events[1].cause,
        Some(SteamVrCause::ChaperoneUniverseHasChanged)
    );
    assert_eq!(
        events[2].event,
        crate::motion_record::SteamVrEvent::Disconnected
    );
    assert_eq!(worker.backend.reads, 0);
    let json = serde_json::to_string(&rows).unwrap();
    assert!(!json.contains("universe_hash"));
    assert!(!json.contains("8888888888"));
    assert!(!json.contains("1.234567"));
    let later = origin + Duration::from_secs(1);
    worker.poll(later, || later, &control, &outbox());
    assert_eq!(worker.backend.reads, 0);
    assert!(rows.iter().all(|row| !matches!(row, Row::Vr(_))));
}

#[test]
fn sample_timestamps_are_read_before_native_reads_on_the_shared_runtime_clock() {
    let origin = Instant::now();
    let now = origin + Duration::from_secs(3);
    let clock = Rc::new(Cell::new(now));
    let backend = BackendScript {
        read_clock: Some(Rc::clone(&clock)),
        ..BackendScript::default()
    };
    let (producer, rows) = ClientProducer::test_channel(16);
    let mut worker = Worker::new(backend, origin, now);
    worker.motion = Some(producer);
    worker.poll(now, || clock.get(), &Control::default(), &outbox());
    let sample = rows
        .try_iter()
        .find_map(|row| match row {
            Row::Vr(row) => Some(row),
            _ => None,
        })
        .unwrap();
    assert_eq!(sample.t, 3_000_000);
    assert_eq!(
        clock.get().duration_since(origin),
        Duration::from_millis(3_005)
    );
}

#[test]
fn a_full_queue_does_not_block_reads_and_reports_client_gaps() {
    let origin = Instant::now();
    let (producer, rows) = ClientProducer::test_channel(1);
    let mut worker = Worker::new(BackendScript::default(), origin, origin);
    worker.motion = Some(producer);
    let control = Control::default();
    // The connected event occupies the sole slot. All following reads continue.
    for n in 0..120 {
        let now = origin + RECORD_INTERVAL * n;
        worker.poll(now, || now, &control, &outbox());
    }
    assert_eq!(worker.backend.reads, 120);
    assert!(matches!(rows.try_recv().unwrap(), Row::SteamVr(_)));
    let now = origin + RECORD_INTERVAL * 120;
    worker.poll(now, || now, &control, &outbox());
    let Row::Gap(gap) = rows.try_recv().unwrap() else {
        panic!("missing client gap")
    };
    assert_eq!(gap.items, 120);
    assert_eq!(gap.reason, GapReason::Queue);
    assert_eq!(gap.src, Some(GapSource::Client));
    assert_eq!(gap.space_lost, None);
}

#[test]
fn recording_constructor_is_available_without_changing_the_default_client() {
    let origin = Instant::now();
    let mut client = Client::start_with_motion(origin, BackendScript::default, None).unwrap();
    client.shutdown();
}

#[test]
fn estimation_only_and_shared_recording_read_the_same_sixty_hz_samples_once() {
    for recording in [false, true] {
        let origin = Instant::now();
        let (producer, recorded) = ClientProducer::test_channel(256);
        let (references, received) = mpsc::sync_channel(256);
        let backend = BackendScript {
            devices: vec![device(0, TrackedDeviceClass::Hmd)],
            poses: vec![pose(0)],
            worn: Some(false),
            ..BackendScript::default()
        };
        let mut worker = Worker::new(backend, origin, origin);
        worker.references = Some(references);
        worker.motion = recording.then_some(producer);
        let control = Control::default();
        let mut now = origin;
        let end = origin + Duration::from_secs(1);
        while now < end {
            worker.poll(now, || now, &control, &outbox());
            let wait = worker.wait(now, None);
            assert!(!wait.is_zero());
            assert!(wait <= RECORD_INTERVAL);
            now += wait;
        }
        worker.poll(end, || end, &control, &outbox());
        let references: Vec<_> = received
            .try_iter()
            .filter_map(|update| match update.update {
                ReferenceUpdate::Snapshot(sample) => Some(sample),
                ReferenceUpdate::Reset { .. } => None,
            })
            .collect();
        assert!((59..=61).contains(&references.len()));
        assert_eq!(worker.backend.reads, references.len());
        assert_eq!(worker.backend.discoveries, 2);
        assert!(
            references
                .iter()
                .all(|sample| sample.dev[0].worn == Some(false))
        );
        let recorded: Vec<_> = recorded
            .try_iter()
            .filter_map(|row| match row {
                Row::Vr(sample) => Some(sample),
                _ => None,
            })
            .collect();
        if recording {
            assert_eq!(references, recorded);
        } else {
            assert!(recorded.is_empty());
        }
    }
}

#[test]
fn hmd_worn_is_not_added_to_controller_or_tracker_reference_rows() {
    let origin = Instant::now();
    let (references, received) = mpsc::sync_channel(4);
    let backend = BackendScript {
        devices: vec![
            device(0, TrackedDeviceClass::Hmd),
            device(1, TrackedDeviceClass::Controller),
            device(2, TrackedDeviceClass::GenericTracker),
        ],
        poses: vec![pose(0), pose(1), pose(2)],
        worn: Some(true),
        ..BackendScript::default()
    };
    let mut worker = Worker::new(backend, origin, origin);
    worker.references = Some(references);
    worker.poll(origin, || origin, &Control::default(), &outbox());
    let sample = received
        .try_iter()
        .find_map(|update| match update.update {
            ReferenceUpdate::Snapshot(sample) => Some(sample),
            ReferenceUpdate::Reset { .. } => None,
        })
        .unwrap();
    assert_eq!(sample.dev[0].worn, Some(true));
    assert_eq!(sample.dev[1].worn, None);
    assert_eq!(sample.dev[2].worn, None);
}

#[test]
fn a_full_reference_queue_does_not_wait_or_delay_independent_recording() {
    let origin = Instant::now();
    let (producer, recorded) = ClientProducer::test_channel(256);
    let (references, received) = mpsc::sync_channel(1);
    let mut worker = Worker::new(BackendScript::default(), origin, origin);
    worker.references = Some(references);
    worker.motion = Some(producer);
    let control = Control::default();
    // The connection reset fills the reference channel for the whole replay.
    for n in 0..120 {
        let now = origin + RECORD_INTERVAL * n;
        worker.poll(now, || now, &control, &outbox());
    }
    assert_eq!(worker.backend.reads, 120);
    assert_eq!(
        recorded
            .try_iter()
            .filter(|row| matches!(row, Row::Vr(_)))
            .count(),
        120
    );
    assert!(matches!(
        received.try_recv().unwrap().update,
        ReferenceUpdate::Reset {
            reason: ReferenceReset::Connected,
            ..
        }
    ));
    let now = origin + RECORD_INTERVAL * 120;
    worker.poll(now, || now, &control, &outbox());
    let ReferenceUpdate::Snapshot(sample) = received.try_recv().unwrap().update else {
        panic!("missing latest reference snapshot")
    };
    assert_eq!(sample.t, 2_000_000);
    assert!(received.try_recv().is_err());
}

#[test]
fn a_reset_marker_survives_a_full_queue_before_new_reference_snapshots() {
    let origin = Instant::now();
    let (references, received) = mpsc::sync_channel(1);
    let mut worker = Worker::new(BackendScript::default(), origin, origin);
    worker.references = Some(references);
    let control = Control::default();
    worker.poll(origin, || origin, &control, &outbox());
    worker.backend.pending.push_back(SteamVrEvent::SpaceChanged);
    let changed = origin + EVENT_INTERVAL;
    worker.poll(changed, || changed, &control, &outbox());
    assert!(matches!(
        received.try_recv().unwrap().update,
        ReferenceUpdate::Reset {
            reason: ReferenceReset::Connected,
            ..
        }
    ));
    let resumed = changed + Duration::from_millis(1);
    worker.poll(resumed, || resumed, &control, &outbox());
    assert_eq!(
        received.try_recv().unwrap().update,
        ReferenceUpdate::Reset {
            at_us: 500_000,
            reason: ReferenceReset::SpaceChanged,
        }
    );
    let later = changed + RECORD_INTERVAL;
    worker.poll(later, || later, &control, &outbox());
    assert!(matches!(
        received.try_recv().unwrap().update,
        ReferenceUpdate::Snapshot(_)
    ));
    worker.backend.pending.push_back(SteamVrEvent::Quit);
    let stopped = origin + EVENT_INTERVAL * 2;
    let before = stopped - RECORD_INTERVAL;
    worker.poll(before, || before, &control, &outbox());
    worker.poll(stopped, || stopped, &control, &outbox());
    // Draining a full channel must still allow the retained disconnect marker
    // to arrive before the delayed reconnect is attempted.
    assert!(matches!(
        received.try_recv().unwrap().update,
        ReferenceUpdate::Snapshot(_)
    ));
    let later = stopped + Duration::from_millis(1);
    worker.poll(later, || later, &control, &outbox());
    assert!(matches!(
        received.try_recv().unwrap().update,
        ReferenceUpdate::Reset {
            reason: ReferenceReset::Disconnected,
            ..
        }
    ));
}

#[test]
fn reference_constructor_and_empty_main_thread_drain_do_not_require_recording() {
    let origin = Instant::now();
    let mut client =
        Client::start_with_estimation(origin, BackendScript::default, None, true).unwrap();
    // A drain always ends immediately, including while the worker is starting.
    assert!(client.reference_updates().count() <= REFERENCE_CAPACITY);
    client.shutdown();
}

#[test]
fn repeated_pending_resets_preserve_the_earliest_capture_time_boundary() {
    let origin = Instant::now();
    let (references, received) = mpsc::sync_channel(1);
    let mut worker = Worker::new(BackendScript::default(), origin, origin);
    worker.references = Some(references);
    let control = Control::default();
    worker.poll(origin, || origin, &control, &outbox());
    worker.motion_event(
        origin + Duration::from_millis(100),
        crate::motion_record::SteamVrEvent::SpaceChanged,
        None,
    );
    worker.motion_event(
        origin + Duration::from_millis(200),
        crate::motion_record::SteamVrEvent::Disconnected,
        None,
    );
    assert!(matches!(
        received.try_recv().unwrap().update,
        ReferenceUpdate::Reset {
            reason: ReferenceReset::Connected,
            ..
        }
    ));
    let flushed = origin + Duration::from_millis(210);
    worker.poll(flushed, || flushed, &control, &outbox());
    assert_eq!(
        received.try_recv().unwrap().update,
        ReferenceUpdate::Reset {
            at_us: 100_000,
            reason: ReferenceReset::SpaceChanged
        }
    );
}
