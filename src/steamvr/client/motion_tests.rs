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
