use std::collections::VecDeque;
use std::rc::Rc;

use openut_space::{Quat, Vec3};

use super::*;

const TEST_TIMEOUT: Duration = Duration::from_secs(3);
const POSE: Pose = Pose {
    position: Vec3::ZERO,
    rotation: Quat::IDENTITY,
};
const MATRIX: [[f32; 4]; 3] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
];

type PoseScript = dyn Fn(usize) -> Vec<TrackedPose>;

#[derive(Default)]
struct MockBackend {
    failures: usize,
    connects: usize,
    disconnects: usize,
    pose_reads: usize,
    pending: VecDeque<SteamVrEvent>,
    poses: Vec<TrackedPose>,
    scripted_poses: Option<Box<PoseScript>>,
    fingerprint: Option<SpaceFingerprint>,
    dashboard_created: bool,
    notice_created: bool,
}

impl Backend for MockBackend {
    fn connect(&mut self) -> Result<(), String> {
        self.connects += 1;
        if self.failures > 0 {
            self.failures -= 1;
            Err("unavailable".to_owned())
        } else {
            Ok(())
        }
    }

    fn disconnect(&mut self) {
        self.disconnects += 1;
    }

    fn poll_event(&mut self) -> Option<SteamVrEvent> {
        self.pending.pop_front()
    }

    fn raw_poses(&mut self) -> Vec<TrackedPose> {
        self.pose_reads += 1;
        self.scripted_poses
            .as_ref()
            .map_or_else(|| self.poses.clone(), |script| script(self.pose_reads))
    }

    fn fingerprint(&mut self) -> Option<SpaceFingerprint> {
        self.fingerprint
    }

    fn overlay(&mut self, command: OverlayCommand) -> OverlayResult {
        match command {
            OverlayCommand::CreateDashboard { .. } => {
                self.dashboard_created = true;
                Ok(Some(CreatedOverlay::Dashboard(OverlayHandles {
                    dashboard: 1,
                    thumbnail: 2,
                })))
            }
            OverlayCommand::CreateNotice { .. } => {
                self.notice_created = true;
                Ok(Some(CreatedOverlay::Notice(3)))
            }
            OverlayCommand::SetImage { handle: 1 | 2, .. } if self.dashboard_created => Ok(None),
            OverlayCommand::SetImage { handle: 3, .. } if self.notice_created => {
                self.pending
                    .push_back(SteamVrEvent::OverlayImageFailed { handle: 3 });
                Ok(None)
            }
            OverlayCommand::Show { handle: 3 } | OverlayCommand::Hide { handle: 3 }
                if self.notice_created =>
            {
                Ok(None)
            }
            OverlayCommand::Destroy { handle: 3 } if self.notice_created => {
                self.notice_created = false;
                Ok(None)
            }
            _ => Err("unexpected overlay request".to_owned()),
        }
    }
}

fn outbox(capacity: usize) -> (Outbox, Receiver<ClientEvent>, Receiver<CalibrationBatch>) {
    let (events, event_rx) = mpsc::sync_channel(capacity);
    let (samples, sample_rx) = mpsc::sync_channel(capacity);
    (Outbox { events, samples }, event_rx, sample_rx)
}

fn detached_client() -> (Client, Outbox, Receiver<OverlayRequest>) {
    detached_client_with_capacity(EVENT_CAPACITY)
}

fn detached_client_with_capacity(capacity: usize) -> (Client, Outbox, Receiver<OverlayRequest>) {
    let (outbox, events, samples) = outbox(capacity);
    let (commands, requests) = mpsc::sync_channel(OVERLAY_CAPACITY);
    let client = Client {
        control: Arc::new(Control::default()),
        commands,
        events,
        samples,
        thread: None,
    };
    (client, outbox, requests)
}

fn poll(worker: &mut Worker<MockBackend>, now: Instant, control: &Control, outbox: &Outbox) {
    worker.poll(now, || now, control, outbox);
}

#[test]
fn retries_unavailable_runtime_every_ten_seconds() {
    let now = Instant::now();
    let origin = now - Duration::from_secs(1);
    let control = Control::default();
    let (outbox, events, _samples) = outbox(EVENT_CAPACITY);
    let mut worker = Worker::new(
        MockBackend {
            failures: 2,
            ..Default::default()
        },
        origin,
        now,
    );

    for attempt in 0..2 {
        let at = now + RECONNECT_INTERVAL * attempt;
        poll(&mut worker, at, &control, &outbox);
        assert_eq!(
            events.try_recv(),
            Ok(ClientEvent::ConnectionFailed("unavailable".to_owned()))
        );
        assert_eq!(worker.wait(at, None), RECONNECT_INTERVAL);
        poll(
            &mut worker,
            at + Duration::from_millis(9_999),
            &control,
            &outbox,
        );
        assert!(events.try_recv().is_err());
        assert_eq!(worker.backend.connects, attempt as usize + 1);
    }

    let at = now + RECONNECT_INTERVAL * 2;
    poll(&mut worker, at, &control, &outbox);
    assert_eq!(
        events.try_iter().collect::<Vec<_>>(),
        [ClientEvent::Connected, ClientEvent::Fingerprint(None)]
    );
    assert_eq!(worker.wait(at, None), EVENT_INTERVAL);
    assert_eq!(worker.backend.connects, 3);
    assert_eq!(worker.backend.pose_reads, 0);
}

#[test]
fn calibration_reads_only_valid_running_hmd_and_controllers_at_30_hz() {
    let origin = Instant::now();
    let now = origin + Duration::from_secs(1);
    let control = Control::default();
    let (outbox, _events, samples) = outbox(EVENT_CAPACITY);
    let controller = controller_at_x(0.0);
    let hmd = Pose {
        position: Vec3::new(1.0, 2.0, 3.0),
        ..POSE
    };
    let backend = MockBackend {
        poses: vec![
            TrackedPose {
                device: 0,
                class: Some(TrackedDeviceClass::Hmd),
                pose: Some(hmd),
                ..controller
            },
            controller,
            TrackedPose {
                device: 3,
                valid: false,
                ..controller
            },
            TrackedPose {
                device: 4,
                tracking_result: 201,
                ..controller
            },
            TrackedPose {
                device: 5,
                class: Some(TrackedDeviceClass::Other),
                ..controller
            },
        ],
        ..Default::default()
    };
    let mut worker = Worker::new(backend, origin, now);

    poll(&mut worker, now, &control, &outbox);
    assert_eq!(worker.backend.pose_reads, 0);
    control.set_calibration(true);
    poll(&mut worker, now, &control, &outbox);
    let at = now.duration_since(origin);
    let sample = ControllerSample {
        device: controller.device,
        sample: TimedSample { at, pose: POSE },
    };
    assert_eq!(
        samples.try_recv().unwrap().batch,
        SampleBatch {
            connection_epoch: 1,
            hmd: Some(TimedSample { at, pose: hmd }),
            controllers: vec![sample]
        }
    );

    assert_eq!(
        worker.wait(now, control.calibration_trial()),
        SAMPLE_INTERVAL
    );
    poll(
        &mut worker,
        now + SAMPLE_INTERVAL - Duration::from_nanos(1),
        &control,
        &outbox,
    );
    assert_eq!(worker.backend.pose_reads, 1);
    poll(&mut worker, now + SAMPLE_INTERVAL, &control, &outbox);
    assert_eq!(worker.backend.pose_reads, 2);
    assert_eq!(
        samples.try_recv().unwrap().batch.controllers[0].sample.at,
        at + SAMPLE_INTERVAL
    );
    control.set_calibration(false);
    poll(&mut worker, now + EVENT_INTERVAL, &control, &outbox);
    assert_eq!(worker.backend.pose_reads, 2);
    assert!(samples.try_recv().is_err());
}

#[test]
fn polls_space_changes_and_quit_even_when_notifications_are_full() {
    let now = Instant::now();
    let control = Control::default();
    let (outbox, events, _samples) = outbox(1);
    let initial = SpaceFingerprint::new(1, POSE, None);
    let changed = SpaceFingerprint::new(2, POSE, Some([2.0, 3.0]));
    let backend = MockBackend {
        fingerprint: initial,
        ..Default::default()
    };
    let mut worker = Worker::new(backend, now, now);
    poll(&mut worker, now, &control, &outbox);
    let state = || *control.state.lock().unwrap();
    assert_eq!(
        state(),
        ClientState {
            connected: true,
            connection_epoch: 1,
            fingerprint: initial
        }
    );

    worker.backend.fingerprint = changed;
    worker.backend.pending.push_back(SteamVrEvent::SpaceChanged);
    poll(
        &mut worker,
        now + Duration::from_millis(499),
        &control,
        &outbox,
    );
    assert_eq!(state().fingerprint, initial);
    poll(&mut worker, now + EVENT_INTERVAL, &control, &outbox);
    assert_eq!(state().fingerprint, changed);

    worker.backend.pending.push_back(SteamVrEvent::Quit);
    let quit_at = now + EVENT_INTERVAL * 2;
    poll(&mut worker, quit_at, &control, &outbox);
    assert_eq!(worker.backend.disconnects, 1);
    assert_eq!(
        state(),
        ClientState {
            connected: false,
            connection_epoch: 1,
            fingerprint: None
        }
    );
    poll(
        &mut worker,
        quit_at + RECONNECT_INTERVAL - Duration::from_millis(1),
        &control,
        &outbox,
    );
    assert_eq!(worker.backend.connects, 1);
    poll(&mut worker, quit_at + RECONNECT_INTERVAL, &control, &outbox);
    assert_eq!(
        state(),
        ClientState {
            connected: true,
            connection_epoch: 2,
            fingerprint: changed
        }
    );
    assert_eq!(
        events.try_iter().collect::<Vec<_>>(),
        [ClientEvent::Connected]
    );
}

#[test]
fn retries_missing_fingerprint_without_repeated_notifications() {
    let now = Instant::now();
    let control = Control::default();
    let (outbox, events, _samples) = outbox(EVENT_CAPACITY);
    let mut worker = Worker::new(MockBackend::default(), now, now);
    poll(&mut worker, now, &control, &outbox);
    assert_eq!(events.try_recv(), Ok(ClientEvent::Connected));
    assert_eq!(events.try_recv(), Ok(ClientEvent::Fingerprint(None)));

    poll(&mut worker, now + EVENT_INTERVAL, &control, &outbox);
    assert!(events.try_recv().is_err());
    let fingerprint = SpaceFingerprint::new(1, POSE, None);
    worker.backend.fingerprint = fingerprint;
    poll(&mut worker, now + EVENT_INTERVAL * 2, &control, &outbox);
    assert_eq!(control.state().fingerprint, fingerprint);
    assert_eq!(events.try_recv(), Ok(ClientEvent::Fingerprint(fingerprint)));
    poll(&mut worker, now + EVENT_INTERVAL * 3, &control, &outbox);
    assert!(events.try_recv().is_err());
}

#[test]
fn reconnect_discards_samples_and_commands_from_previous_connection() {
    let now = Instant::now();
    let (client, outbox, requests) = detached_client();
    let backend = MockBackend {
        poses: vec![controller_at_x(0.0)],
        ..Default::default()
    };
    let mut worker = Worker::new(backend, now, now);
    client.set_calibration(true);
    poll(&mut worker, now, &client.control, &outbox);
    assert_eq!(worker.backend.pose_reads, 1);
    let stale_response = client
        .overlay(OverlayCommand::Destroy { handle: 1 })
        .unwrap();

    worker.backend.pending.push_back(SteamVrEvent::Quit);
    poll(&mut worker, now + EVENT_INTERVAL, &client.control, &outbox);
    let reconnect_at = now + EVENT_INTERVAL + RECONNECT_INTERVAL;
    poll(&mut worker, reconnect_at, &client.control, &outbox);
    assert_eq!(worker.backend.pose_reads, 2);
    assert_eq!(client.state().connection_epoch, 2);

    let mut batches = client.samples();
    let batch = batches.next().unwrap();
    assert_eq!(batch.connection_epoch, 2);
    assert_eq!(
        batch.controllers[0].sample.at,
        reconnect_at.duration_since(now)
    );
    assert!(batches.next().is_none());
    assert_eq!(client.end_calibration().epoch_dropped, 1);

    worker.overlay(requests.try_recv().unwrap(), &client.control);
    assert_eq!(
        stale_response.try_recv(),
        Ok(Err("SteamVR の接続が変わりました。".to_owned()))
    );
}

#[test]
fn counts_late_controller_poses_still_queued_when_the_trial_ends() {
    let origin = Instant::now();
    let deadline = Duration::from_millis(50);
    let (client, outbox, _requests) = detached_client();
    let controller = controller_at_x(0.0);
    let backend = MockBackend {
        poses: vec![
            controller,
            TrackedPose {
                device: 0,
                class: Some(TrackedDeviceClass::Hmd),
                ..controller
            },
        ],
        ..Default::default()
    };
    let mut worker = Worker::new(backend, origin, origin);

    client.set_calibration(true);
    poll(&mut worker, origin, &client.control, &outbox);
    assert_eq!(client.samples().count(), 1);
    assert!(client.samples().next().is_none());

    // The worker queues both batches after the runtime's final drain. The
    // sample at the deadline is in range; only the later controller is late.
    poll(&mut worker, origin + deadline, &client.control, &outbox);
    poll(
        &mut worker,
        origin + deadline + SAMPLE_INTERVAL,
        &client.control,
        &outbox,
    );

    let diagnostics = client.end_calibration_in(Duration::ZERO..=deadline);
    assert_eq!(worker.backend.pose_reads, 3);
    assert_eq!(diagnostics.classes[&TrackedDeviceClass::Controller], 1);
    assert_eq!(diagnostics.time_dropped, 1);
    assert_eq!(diagnostics.epoch_dropped, 0);
    assert_eq!(diagnostics.queue_dropped, 0);
}

fn controller_at_x(x: f64) -> TrackedPose {
    let mut matrix = MATRIX;
    matrix[0][3] = x as f32;
    TrackedPose {
        device: 2,
        class: Some(TrackedDeviceClass::Controller),
        connected: true,
        valid: true,
        tracking_result: TRACKING_RUNNING_OK,
        matrix,
        pose: Some(Pose {
            position: Vec3::new(x, 0.0, 0.0),
            ..POSE
        }),
    }
}

pub(crate) fn fake_pose_diagnostics() -> PoseDiagnostics {
    let origin = Instant::now();
    let now = origin + Duration::from_secs(1);
    let (client, outbox, _requests) = detached_client_with_capacity(1);
    let controller = controller_at_x(0.0);
    let mut bad_matrix = MATRIX;
    bad_matrix[0][0] = f32::NAN;
    bad_matrix[0][1] = f32::INFINITY;
    bad_matrix[0][2] = f32::NEG_INFINITY;
    let backend = MockBackend {
        poses: vec![
            controller,
            TrackedPose {
                device: 0,
                class: Some(TrackedDeviceClass::Hmd),
                ..controller
            },
            TrackedPose {
                device: 1,
                class: Some(TrackedDeviceClass::Hmd),
                connected: false,
                ..controller
            },
            TrackedPose {
                device: 3,
                matrix: bad_matrix,
                pose: None,
                ..controller
            },
            TrackedPose {
                device: 4,
                valid: false,
                ..controller
            },
            TrackedPose {
                device: 5,
                tracking_result: 201,
                ..controller
            },
            TrackedPose {
                device: 6,
                class: Some(TrackedDeviceClass::Other),
                ..controller
            },
        ],
        ..Default::default()
    };
    let mut worker = Worker::new(backend, origin, now);

    client.set_calibration(true);
    poll(&mut worker, now, &client.control, &outbox);
    poll(&mut worker, now + SAMPLE_INTERVAL, &client.control, &outbox);
    client.control.state.lock().unwrap().connection_epoch += 1;
    client.end_calibration()
}

#[test]
fn pose_diagnostics_retain_rejections_even_if_the_sample_queue_is_full() {
    let diagnostics = fake_pose_diagnostics();
    assert_eq!(
        diagnostics.classes,
        BTreeMap::from([
            (TrackedDeviceClass::Hmd, 2),
            (TrackedDeviceClass::Controller, 4),
            (TrackedDeviceClass::Other, 1),
        ])
    );
    assert_eq!(diagnostics.disconnected, 2);
    assert_eq!(diagnostics.invalid_matrix, 2);
    assert_eq!(diagnostics.unsupported_class, 2);
    assert_eq!(
        diagnostics.invalid_tracking,
        BTreeMap::from([(200, 2), (201, 2)])
    );
    assert_eq!(diagnostics.queue_dropped, 2);
    assert_eq!(diagnostics.epoch_dropped, 2);
    assert_eq!(diagnostics.rejected_controllers.len(), 6);
    let rejected = &diagnostics.rejected_controllers;
    assert_eq!(rejected[0].reason, PoseRejection::InvalidMatrix);
    assert_eq!(rejected[0].at_ms, 1_000);
    assert_eq!(rejected[1].reason, PoseRejection::InvalidTracking);
    assert!(!rejected[1].valid);
    assert_eq!(rejected[1].tracking_result, TRACKING_RUNNING_OK);
    assert!(rejected[2].valid);
    assert_eq!(rejected[2].tracking_result, 201);
    let encoded = serde_json::to_value(&diagnostics).unwrap();
    assert_eq!(
        encoded["rejected_controllers"][0]["matrix"][0],
        serde_json::json!(["NaN", "Infinity", "-Infinity", 0.0])
    );
    assert_eq!(
        serde_json::from_value::<PoseDiagnostics>(encoded).unwrap(),
        diagnostics
    );
}

#[test]
fn rejected_controller_snapshots_are_bounded_and_reset_between_trials() {
    let now = Instant::now();
    let (client, outbox, _requests) = detached_client();
    let backend = MockBackend {
        poses: vec![TrackedPose {
            valid: false,
            ..controller_at_x(0.0)
        }],
        ..Default::default()
    };
    let mut worker = Worker::new(backend, now, now);
    let poll_count = REJECTED_CONTROLLER_CAPACITY + 3;

    client.set_calibration(true);
    for index in 0..poll_count {
        let at = now + SAMPLE_INTERVAL * index as u32;
        poll(&mut worker, at, &client.control, &outbox);
    }
    let diagnostics = client.end_calibration();
    assert_eq!(
        diagnostics.rejected_controllers.len(),
        REJECTED_CONTROLLER_CAPACITY
    );
    assert_eq!(
        diagnostics.invalid_tracking[&TRACKING_RUNNING_OK],
        poll_count as u64
    );

    client.set_calibration(true);
    assert_eq!(client.end_calibration(), PoseDiagnostics::default());
}

#[test]
fn restarting_calibration_drops_an_in_flight_pose_from_the_old_attempt() {
    let (entered, reads) = mpsc::sync_channel(1);
    let (release, complete) = mpsc::sync_channel(1);
    let mut client = Client::start(Instant::now(), move || MockBackend {
        scripted_poses: Some(Box::new(move |read| {
            let pose = match read {
                1 => Some(controller_at_x(1.0)),
                2 => Some(controller_at_x(2.0)),
                _ => None,
            };
            if read <= 3 {
                entered.send(read).unwrap();
            }
            if pose.is_some() {
                complete.recv_timeout(TEST_TIMEOUT).unwrap();
            }
            pose.into_iter().collect()
        })),
        ..Default::default()
    })
    .unwrap();

    client.set_calibration(true);
    assert_eq!(reads.recv_timeout(TEST_TIMEOUT), Ok(1));
    // The first pose is still in the backend when both switches occur.
    client.set_calibration(false);
    client.set_calibration(true);
    release.send(()).unwrap();
    assert_eq!(reads.recv_timeout(TEST_TIMEOUT), Ok(2));
    release.send(()).unwrap();
    // Entry to the next read proves that both earlier results were processed.
    assert_eq!(reads.recv_timeout(TEST_TIMEOUT), Ok(3));

    let positions: Vec<_> = client
        .samples()
        .flat_map(|batch| batch.controllers)
        .map(|controller| controller.sample.pose.position.x)
        .collect();
    client.shutdown();
    assert_eq!(positions, [2.0]);
}

#[test]
fn restarting_calibration_discards_buffered_samples_and_invalidates_the_old_iterator() {
    for read_while_disabled in [false, true] {
        let now = Instant::now();
        let (client, outbox, _requests) = detached_client();
        let mut worker = Worker::new(
            MockBackend {
                poses: vec![controller_at_x(1.0)],
                ..Default::default()
            },
            now,
            now,
        );
        client.set_calibration(true);
        poll(&mut worker, now, &client.control, &outbox);
        let mut old_attempt = client.samples();
        client.set_calibration(false);
        if read_while_disabled {
            assert!(client.samples().next().is_none());
        }
        client.set_calibration(true);
        worker.backend.poses = vec![controller_at_x(2.0)];
        poll(&mut worker, now + SAMPLE_INTERVAL, &client.control, &outbox);

        assert!(old_attempt.next().is_none());
        let mut samples = client.samples();
        assert_eq!(
            samples.next().unwrap().controllers[0]
                .sample
                .pose
                .position
                .x,
            2.0
        );
        assert!(samples.next().is_none());
    }
}

struct ThreadBackend {
    _local_only: Rc<()>,
    owner: thread::ThreadId,
    entered: SyncSender<thread::ThreadId>,
    release: Receiver<()>,
    disconnected: SyncSender<thread::ThreadId>,
}

impl Backend for ThreadBackend {
    fn connect(&mut self) -> Result<(), String> {
        self.entered.send(thread::current().id()).unwrap();
        self.release
            .recv_timeout(TEST_TIMEOUT)
            .map_err(|error| error.to_string())
    }

    fn disconnect(&mut self) {
        assert_eq!(thread::current().id(), self.owner);
        self.disconnected.send(thread::current().id()).unwrap();
    }

    fn poll_event(&mut self) -> Option<SteamVrEvent> {
        panic!("stopping must prevent event calls");
    }

    fn raw_poses(&mut self) -> Vec<TrackedPose> {
        panic!("stopping must prevent pose calls");
    }

    fn fingerprint(&mut self) -> Option<SpaceFingerprint> {
        panic!("stopping must prevent fingerprint calls");
    }

    fn overlay(&mut self, _command: OverlayCommand) -> OverlayResult {
        panic!("stopping must discard pending commands");
    }
}

#[test]
fn shutdown_cancels_queued_commands_and_drops_connection_on_owning_thread() {
    let (entered, is_entered) = mpsc::sync_channel(1);
    let (go, release) = mpsc::sync_channel(1);
    let (disconnected, was_disconnected) = mpsc::sync_channel(1);
    let mut client = Client::start(Instant::now(), move || ThreadBackend {
        _local_only: Rc::new(()),
        owner: thread::current().id(),
        entered,
        release,
        disconnected,
    })
    .unwrap();
    let owner = is_entered.recv_timeout(TEST_TIMEOUT).unwrap();
    assert_ne!(owner, thread::current().id());

    let command = OverlayCommand::Destroy { handle: 1 };
    let responses: Vec<_> = (0..OVERLAY_CAPACITY)
        .map(|_| client.overlay(command.clone()).unwrap())
        .collect();
    assert_eq!(client.overlay(command.clone()).unwrap_err(), command);
    let control = Arc::clone(&client.control);
    let (done, finished) = mpsc::sync_channel(1);
    let shutdown = thread::spawn(move || {
        client.shutdown();
        done.send(()).unwrap();
    });
    let until = Instant::now() + TEST_TIMEOUT;
    while !control.stopping.load(Ordering::Acquire) {
        assert!(Instant::now() < until, "shutdown did not publish stop");
        thread::yield_now();
    }
    go.send(()).unwrap();
    finished.recv_timeout(TEST_TIMEOUT).unwrap();
    shutdown.join().unwrap();
    assert_eq!(was_disconnected.try_recv(), Ok(owner));
    for response in responses {
        assert_eq!(response.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }
}

#[test]
fn dashboard_and_notice_commands_share_one_connected_worker() {
    let mut client = Client::start(Instant::now(), MockBackend::default).unwrap();
    assert_eq!(
        client.events.recv_timeout(TEST_TIMEOUT),
        Ok(ClientEvent::Connected)
    );
    assert!(client.state().connected);
    let epoch = client.state().connection_epoch;
    let request = |command| {
        client
            .overlay_for_epoch(epoch, command)
            .unwrap()
            .recv_timeout(TEST_TIMEOUT)
            .unwrap()
    };
    assert_eq!(
        request(OverlayCommand::CreateDashboard {
            key: "openut.test".to_owned(),
            name: "OpenUT test".to_owned(),
        }),
        Ok(Some(CreatedOverlay::Dashboard(OverlayHandles {
            dashboard: 1,
            thumbnail: 2,
        })))
    );
    assert_eq!(
        request(OverlayCommand::CreateNotice {
            key: "openut.test.notice".to_owned(),
            name: "OpenUT test notice".to_owned(),
            width_m: 0.64,
            transform: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 0.98303, 0.18344, -0.28],
                [0.0, -0.18344, 0.98303, -1.5],
            ],
        }),
        Ok(Some(CreatedOverlay::Notice(3)))
    );
    let upload = |handle| OverlayCommand::SetImage {
        handle,
        width: 1,
        height: 1,
        rgba: vec![0, 0, 0, 255],
    };
    for command in [
        upload(2),
        upload(3),
        OverlayCommand::Show { handle: 3 },
        upload(1),
        OverlayCommand::Hide { handle: 3 },
        OverlayCommand::Destroy { handle: 3 },
        upload(1),
    ] {
        assert_eq!(request(command), Ok(None));
    }
    assert_eq!(
        client.events.recv_timeout(TEST_TIMEOUT),
        Ok(ClientEvent::Fingerprint(None))
    );
    assert_eq!(
        client.events.recv_timeout(TEST_TIMEOUT),
        Ok(ClientEvent::OverlayImageFailed {
            handle: 3,
            connection_epoch: epoch,
        })
    );
    client.shutdown();
    assert!(!client.state().connected);
}
