use std::collections::VecDeque;
use std::rc::Rc;

use openut_space::{Quat, Vec3};

use super::*;

mod space;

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
    fingerprint_reads: usize,
    fingerprint_script: VecDeque<Option<SpaceFingerprint>>,
    dashboard_hidden: bool,
    hmd_worn: Option<bool>,
    controller_hands: BTreeMap<u32, ControllerHand>,
    dashboard_created: bool,
    notice_created: bool,
    upload_receipts: VecDeque<Option<ImageUpload>>,
    image_upload: Option<ImageUpload>,
    after_properties: BTreeMap<u32, (&'static str, &'static str)>,
    property_reads: Vec<(u32, crate::pose_compare::sample::StringProperty)>,
    display_timing: Option<crate::pose_compare::sample::DisplayTiming>,
    since_vsync_s: Option<f64>,
    predicted_poses: Vec<TrackedPose>,
    display_reads: Vec<f64>,
    after_timing_clock: Option<Rc<std::cell::Cell<Instant>>>,
}

impl Backend for MockBackend {
    fn hmd_worn(&mut self) -> Option<bool> {
        self.hmd_worn
    }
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

    fn calibration_visible(&mut self) -> bool {
        !self.dashboard_hidden
    }

    fn raw_poses(&mut self) -> Vec<TrackedPose> {
        self.pose_reads += 1;
        self.scripted_poses
            .as_ref()
            .map_or_else(|| self.poses.clone(), |script| script(self.pose_reads))
    }

    fn after_devices(&mut self) -> Vec<(u32, u32)> {
        use crate::pose_compare::sample::{Driver, discover_devices};
        discover_devices(self, 64)
            .into_iter()
            .filter(|device| device.driver == Driver::OpenUt)
            .filter_map(|device| device.name_number.map(|number| (device.index, number)))
            .collect()
    }

    fn display_horizon(&mut self) -> Option<f64> {
        if let Some(clock) = &self.after_timing_clock {
            clock.set(clock.get() + Duration::from_secs(60));
        }
        crate::pose_compare::sample::prediction_horizon(self.display_timing, self.since_vsync_s?)
    }

    fn raw_display_poses(&mut self, horizon_s: f64) -> Vec<TrackedPose> {
        self.display_reads.push(horizon_s);
        self.predicted_poses.clone()
    }

    fn controller_hand(&mut self, device: u32) -> Option<ControllerHand> {
        self.controller_hands.get(&device).copied()
    }

    fn fingerprint(&mut self) -> Option<SpaceFingerprint> {
        self.fingerprint_reads += 1;
        self.fingerprint_script
            .pop_front()
            .unwrap_or(self.fingerprint)
    }

    fn overlay(&mut self, command: OverlayCommand) -> OverlayResult {
        self.image_upload = self.upload_receipts.pop_front().flatten();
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
                Ok(Some(CreatedOverlay::Notice {
                    handle: 3,
                    layer_error: None,
                }))
            }
            OverlayCommand::SetImage { handle: 1 | 2, .. } if self.dashboard_created => Ok(None),
            OverlayCommand::SetTextureImage { handle: 1, .. } if self.dashboard_created => Ok(None),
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

    fn take_image_upload(&mut self) -> Option<ImageUpload> {
        self.image_upload.take()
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
        references: mpsc::sync_channel(REFERENCE_CAPACITY).1,
        thread: None,
    };
    (client, outbox, requests)
}

#[test]
fn post_calibration_reads_hidden_controllers_until_the_deadline_without_hmd_or_new_diagnostics() {
    let origin = Instant::now();
    let control = Control::default();
    *control.after_deadline.lock().unwrap() = Some(Duration::from_secs(60));
    let (outbox, _events, samples) = outbox(EVENT_CAPACITY);
    let controller = controller_at_x(0.25);
    let backend = MockBackend {
        dashboard_hidden: true,
        poses: vec![
            controller,
            TrackedPose {
                device: 0,
                class: Some(TrackedDeviceClass::Hmd),
                ..controller
            },
            TrackedPose {
                device: 4,
                valid: false,
                ..controller
            },
            TrackedPose {
                device: 5,
                connected: false,
                ..controller
            },
            TrackedPose {
                device: 6,
                tracking_result: 201,
                ..controller
            },
            TrackedPose {
                device: 7,
                pose: None,
                ..controller
            },
        ],
        ..Default::default()
    };
    let mut worker = Worker::new(backend, origin, origin);
    poll(&mut worker, origin, &control, &outbox);
    let first = samples.try_recv().unwrap();
    assert_eq!(first.batch.controllers.len(), 1);
    assert_eq!(first.batch.controllers[0].device, controller.device);
    assert_eq!(first.batch.hmd, None);
    assert_eq!(worker.backend.pose_reads, 1);
    assert_eq!(
        control.calibration.lock().unwrap().diagnostics,
        PoseDiagnostics::default()
    );
    poll(
        &mut worker,
        origin + SAMPLE_INTERVAL - Duration::from_nanos(1),
        &control,
        &outbox,
    );
    assert_eq!(worker.backend.pose_reads, 1);
    poll(&mut worker, origin + SAMPLE_INTERVAL, &control, &outbox);
    assert_eq!(worker.backend.pose_reads, 2);
    assert!(samples.try_recv().is_ok());
    assert_eq!(control.sampling_trial(Duration::from_secs(60)), None);
    poll(
        &mut worker,
        origin + Duration::from_secs(60),
        &control,
        &outbox,
    );
    assert_eq!(worker.backend.pose_reads, 2);
    assert!(samples.try_recv().is_err());
    // Once recording expires, ordinary dashboard visibility controls reads again.
    worker.backend.dashboard_hidden = false;
    poll(
        &mut worker,
        origin + Duration::from_secs(61),
        &control,
        &outbox,
    );
    assert_eq!(worker.backend.pose_reads, 3);
    assert!(samples.try_recv().is_err());
}

#[test]
fn post_calibration_delivery_keeps_the_previous_trial_and_ignores_its_old_queue_after_a_new_start()
{
    let (client, outbox, _requests) = detached_client();
    client.set_calibration(true);
    let trial = client.control.calibration_trial().unwrap();
    client.end_calibration();
    client.set_after_deadline(Some(Duration::from_secs(60)));
    client.control.state.lock().unwrap().connected = true;
    let state = client.state();
    outbox
        .samples
        .send(CalibrationBatch {
            trial,
            batch: SampleBatch {
                connection_epoch: state.connection_epoch,
                controllers: vec![ControllerSample {
                    device: 8,
                    sample: TimedSample {
                        at: Duration::from_secs(1),
                        pose: POSE,
                    },
                    hand: None,
                    moving: false,
                }],
                ..SampleBatch::default()
            },
        })
        .unwrap();
    assert_eq!(
        client
            .after_samples(state.connection_epoch)
            .next()
            .unwrap()
            .controllers
            .len(),
        1
    );
    assert_eq!(client.control.calibration.lock().unwrap().trial, trial);
    outbox
        .samples
        .send(CalibrationBatch {
            trial,
            batch: SampleBatch::default(),
        })
        .unwrap();
    client.set_after_deadline(None);
    client.set_calibration(true);
    assert!(client.samples().next().is_none());
}

#[test]
fn a_late_consumer_can_drain_predeadline_samples_from_the_recorded_connection() {
    let (client, outbox, _requests) = detached_client();
    client.set_after_deadline(Some(Duration::from_secs(60)));
    let trial = client.control.calibration.lock().unwrap().trial;
    *client.control.state.lock().unwrap() = ClientState {
        connected: false,
        connection_epoch: 10,
        ..ClientState::default()
    };
    for connection_epoch in [8, 9] {
        outbox
            .samples
            .send(CalibrationBatch {
                trial,
                batch: SampleBatch {
                    connection_epoch,
                    controllers: vec![ControllerSample {
                        device: 5,
                        sample: TimedSample {
                            at: Duration::from_millis(59_990),
                            pose: POSE,
                        },
                        hand: None,
                        moving: false,
                    }],
                    ..SampleBatch::default()
                },
            })
            .unwrap();
    }
    assert!(!client.control.after_active(Duration::from_millis(60_010)));
    let batch = client.after_samples(9).next().unwrap();
    assert_eq!(batch.connection_epoch, 9);
    assert_eq!(
        batch.controllers[0].sample.at,
        Duration::from_millis(59_990)
    );
    assert!(client.after_samples(9).next().is_none());
    assert_eq!(
        client.control.calibration.lock().unwrap().diagnostics,
        PoseDiagnostics::default()
    );
}

fn poll(worker: &mut Worker<MockBackend>, now: Instant, control: &Control, outbox: &Outbox) {
    worker.poll(now, || now, control, outbox);
}

#[derive(Default)]
struct RunningOnlyBackend {
    server_running: Option<bool>,
    initializations: usize,
    disconnects: usize,
}

impl Backend for RunningOnlyBackend {
    fn connect(&mut self) -> Result<(), String> {
        crate::steamvr::connect_running(self.server_running, || {
            // This stands in for OpenVR initialization, which could launch SteamVR.
            self.initializations += 1;
            Ok(())
        })
    }

    fn disconnect(&mut self) {
        self.disconnects += 1;
    }

    fn poll_event(&mut self) -> Option<SteamVrEvent> {
        (self.server_running == Some(false)).then_some(SteamVrEvent::Quit)
    }

    fn raw_poses(&mut self) -> Vec<TrackedPose> {
        Vec::new()
    }

    fn fingerprint(&mut self) -> Option<SpaceFingerprint> {
        None
    }

    fn overlay(&mut self, _command: OverlayCommand) -> OverlayResult {
        Ok(None)
    }
}

#[test]
fn running_only_retries_user_start_exit_and_restart_without_initializing_while_absent() {
    let origin = Instant::now();
    let control = Control::default();
    let (outbox, events, _samples) = outbox(EVENT_CAPACITY);
    let mut worker = Worker::new(
        RunningOnlyBackend {
            server_running: Some(false),
            ..Default::default()
        },
        origin,
        origin,
    );
    let poll = |worker: &mut Worker<RunningOnlyBackend>, at: Duration| {
        let now = origin + at;
        worker.poll(now, || now, &control, &outbox);
    };

    poll(&mut worker, Duration::ZERO);
    assert_eq!(worker.backend.initializations, 0);
    assert!(!control.state().connected);
    assert!(matches!(
        events.try_recv(),
        Ok(ClientEvent::ConnectionFailed(_))
    ));

    // The user starts SteamVR later; the existing retry deadline still applies.
    worker.backend.server_running = Some(true);
    poll(&mut worker, RECONNECT_INTERVAL - Duration::from_millis(1));
    assert_eq!(worker.backend.initializations, 0);
    poll(&mut worker, RECONNECT_INTERVAL);
    assert!(control.state().connected);
    assert_eq!(worker.backend.initializations, 1);

    // A user exit or lost server disconnects the session. Retries cannot launch it.
    let quit_at = RECONNECT_INTERVAL + EVENT_INTERVAL;
    worker.backend.server_running = Some(false);
    poll(&mut worker, quit_at);
    assert!(!control.state().connected);
    assert_eq!(worker.backend.disconnects, 1);
    poll(&mut worker, quit_at + RECONNECT_INTERVAL);
    assert_eq!(worker.backend.initializations, 1);
    assert!(!control.state().connected);

    // A failed process check is also closed, even after a previous connection.
    worker.backend.server_running = None;
    poll(&mut worker, quit_at + RECONNECT_INTERVAL * 2);
    assert_eq!(worker.backend.initializations, 1);
    assert!(!control.state().connected);

    worker.backend.server_running = Some(true);
    poll(&mut worker, quit_at + RECONNECT_INTERVAL * 3);
    assert!(control.state().connected);
    assert_eq!(control.state().connection_epoch, 2);
    assert_eq!(worker.backend.initializations, 2);
    assert_eq!(
        events
            .try_iter()
            .filter(|event| matches!(event, ClientEvent::Connected))
            .count(),
        2
    );
}

#[test]
fn running_only_does_not_initialize_when_the_initial_process_check_fails() {
    let mut initializations = 0;
    for status in [Some(false), None] {
        assert!(
            crate::steamvr::connect_running(status, || {
                initializations += 1;
                Ok(())
            })
            .is_err()
        );
    }
    assert_eq!(initializations, 0);
    let error = crate::steamvr::connect_running(Some(true), || {
        initializations += 1;
        Err::<(), _>("initialization failed".to_owned())
    });
    assert_eq!(error, Err("initialization failed".to_owned()));
    assert_eq!(initializations, 1);
}

fn distance_pose(device: u32, class: TrackedDeviceClass, position: [f64; 3]) -> TrackedPose {
    TrackedPose {
        device,
        class: Some(class),
        connected: true,
        valid: true,
        tracking_result: TRACKING_RUNNING_OK,
        matrix: MATRIX,
        velocity_mps: Vec3::ZERO,
        angular_velocity_rps: Vec3::ZERO,
        pose: Some(Pose {
            position: Vec3::new(position[0], position[1], position[2]),
            ..POSE
        }),
    }
}

#[test]
fn watcher_distance_opt_in_reads_at_one_hz_and_only_retains_generic_tracker_metrics() {
    let origin = Instant::now();
    let (client, outbox, _requests) = detached_client();
    let mut invalid = distance_pose(4, TrackedDeviceClass::GenericTracker, [0.0; 3]);
    invalid.valid = false;
    let mut worker = Worker::new(
        MockBackend {
            dashboard_hidden: true,
            poses: vec![
                distance_pose(0, TrackedDeviceClass::Hmd, [1.234567, 2.345678, -3.456789]),
                distance_pose(1, TrackedDeviceClass::Controller, [0.0; 3]),
                distance_pose(
                    3,
                    TrackedDeviceClass::GenericTracker,
                    [1.534567, 1.145678, -3.056789],
                ),
                invalid,
                distance_pose(5, TrackedDeviceClass::Other, [0.0; 3]),
            ],
            ..Default::default()
        },
        origin,
        origin,
    );
    for seconds in 0..=3 {
        poll(
            &mut worker,
            origin + Duration::from_secs(seconds),
            &client.control,
            &outbox,
        );
    }
    assert_eq!(
        worker.backend.pose_reads, 0,
        "the default watcher never reads poses"
    );
    assert!(client.take_hmd_distances().is_none());
    client.set_hmd_distance(true);
    let enabled_at = origin + Duration::from_secs(3);
    poll(&mut worker, enabled_at, &client.control, &outbox);
    assert_eq!(worker.backend.pose_reads, 1);
    for offset in [Duration::from_millis(999), Duration::from_micros(999_999)] {
        poll(&mut worker, enabled_at + offset, &client.control, &outbox);
        assert_eq!(worker.backend.pose_reads, 1);
    }
    poll(
        &mut worker,
        enabled_at + Duration::from_secs(1),
        &client.control,
        &outbox,
    );
    assert_eq!(worker.backend.pose_reads, 2);
    let batch = client.take_hmd_distances().unwrap();
    assert_eq!(batch.at, Duration::from_secs(4));
    let lines: Vec<_> = batch.rows.iter().map(ToString::to_string).collect();
    assert_eq!(
        lines,
        [
            "tracker=3 valid=true distance_m=1.30 horizontal_m=0.50 height_m=-1.20",
            "tracker=4 valid=false",
        ]
    );
    assert!(
        client.take_hmd_distances().is_none(),
        "a batch is delivered once"
    );
    client.set_hmd_distance(false);
    poll(
        &mut worker,
        enabled_at + Duration::from_secs(2),
        &client.control,
        &outbox,
    );
    assert_eq!(worker.backend.pose_reads, 2);
    assert!(client.take_hmd_distances().is_none());
}

#[test]
fn invalid_hmd_and_connection_changes_cannot_replay_old_distance_rows() {
    let origin = Instant::now();
    let (client, outbox, _requests) = detached_client();
    client.set_hmd_distance(true);
    let mut worker = Worker::new(
        MockBackend {
            dashboard_hidden: true,
            poses: vec![
                distance_pose(0, TrackedDeviceClass::Hmd, [0.0; 3]),
                distance_pose(3, TrackedDeviceClass::GenericTracker, [1.0, 0.0, 0.0]),
            ],
            ..Default::default()
        },
        origin,
        origin,
    );
    poll(&mut worker, origin, &client.control, &outbox);
    worker.backend.poses[0].valid = false;
    poll(
        &mut worker,
        origin + Duration::from_secs(1),
        &client.control,
        &outbox,
    );
    assert!(client.take_hmd_distances().unwrap().rows.is_empty());
    worker.backend.poses[0].valid = true;
    poll(
        &mut worker,
        origin + Duration::from_secs(2),
        &client.control,
        &outbox,
    );
    worker.backend.pending.push_back(SteamVrEvent::Quit);
    poll(
        &mut worker,
        origin + Duration::from_secs(3),
        &client.control,
        &outbox,
    );
    assert!(client.take_hmd_distances().is_none());
    let reads = worker.backend.pose_reads;
    poll(
        &mut worker,
        origin + Duration::from_secs(12),
        &client.control,
        &outbox,
    );
    assert_eq!(
        worker.backend.pose_reads, reads,
        "no reads while SteamVR is absent"
    );
    poll(
        &mut worker,
        origin + Duration::from_secs(13),
        &client.control,
        &outbox,
    );
    assert_eq!(worker.backend.pose_reads, reads + 1);
    assert_eq!(
        client.take_hmd_distances().unwrap().at,
        Duration::from_secs(13)
    );
    poll(
        &mut worker,
        origin + Duration::from_secs(14),
        &client.control,
        &outbox,
    );
    client.set_hmd_distance(false);
    assert!(
        client.take_hmd_distances().is_none(),
        "disabling clears a queued batch"
    );
    let mut diagnostics = Calibration::default();
    assert!(
        diagnostics
            .accepted_pose(worker.backend.poses[1], Duration::ZERO)
            .is_none()
    );
    assert_eq!(
        diagnostics.diagnostics.classes[&TrackedDeviceClass::Other],
        1
    );
    assert!(
        !diagnostics
            .diagnostics
            .classes
            .contains_key(&TrackedDeviceClass::GenericTracker)
    );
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
            dashboard_hidden: true,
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

    control.set_calibration(true);
    poll(&mut worker, now, &control, &outbox);
    let at = now.duration_since(origin);
    let sample = ControllerSample {
        device: controller.device,
        sample: TimedSample { at, pose: POSE },
        hand: None,
        moving: false,
    };
    assert_eq!(
        samples.try_recv().unwrap().batch,
        SampleBatch {
            connection_epoch: 1,
            hmd: Some(TimedSample { at, pose: hmd }),
            controllers: vec![sample],
            ..SampleBatch::default()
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
    assert_eq!(worker.backend.pose_reads, 3);
    assert!(samples.try_recv().is_err());
}

#[test]
fn dashboard_motion_and_attempt_delivery_are_independent() {
    let origin = Instant::now();
    let (client, outbox, _requests) = detached_client();
    let controller = controller_at_x(0.0);
    let backend = MockBackend {
        dashboard_hidden: true,
        scripted_poses: Some(Box::new(move |reads| {
            vec![
                controller_at_x(reads as f64 * 0.005),
                TrackedPose {
                    device: controller.device + 1,
                    valid: false,
                    ..controller
                },
            ]
        })),
        ..Default::default()
    };
    let mut worker = Worker::new(backend, origin, origin);
    let poll = |worker: &mut Worker<_>, at| poll(worker, origin + at, &client.control, &outbox);
    let moving = |at| client.controller_moving(controller.device, at);

    // Hidden and idle: leave pose reads, motion, and delivery idle.
    poll(&mut worker, Duration::ZERO);
    assert_eq!(worker.backend.pose_reads, 0);
    assert!(!moving(Duration::ZERO));
    assert!(client.samples.try_recv().is_err());

    // Visible before a trial: sample at 30 Hz and publish motion only.
    worker.backend.dashboard_hidden = false;
    poll(&mut worker, EVENT_INTERVAL);
    assert_eq!(worker.wait(origin + EVENT_INTERVAL, None), SAMPLE_INTERVAL);
    poll(
        &mut worker,
        EVENT_INTERVAL + SAMPLE_INTERVAL - Duration::from_nanos(1),
    );
    assert_eq!(worker.backend.pose_reads, 1);
    for tick in 1..=4 {
        poll(&mut worker, EVENT_INTERVAL + SAMPLE_INTERVAL * tick);
    }
    assert_eq!(worker.backend.pose_reads, 5);
    let before_trial = EVENT_INTERVAL + SAMPLE_INTERVAL * 4;
    assert!(moving(before_trial));
    assert!(client.samples.try_recv().is_err());
    assert_eq!(client.end_calibration(), PoseDiagnostics::default());

    // Visible and active: publish motion and deliver samples and diagnostics.
    client.set_calibration(true);
    let active = EVENT_INTERVAL + SAMPLE_INTERVAL * 5;
    poll(&mut worker, active);
    assert_eq!(worker.backend.pose_reads, 6);
    assert!(moving(active));
    let batch = client.samples().next().unwrap();
    assert_eq!(batch.controllers.len(), 1);
    assert!(batch.controllers[0].moving);

    // Hiding resets visual motion, while collection keeps reading the trial.
    worker.backend.dashboard_hidden = true;
    let hidden = EVENT_INTERVAL + SAMPLE_INTERVAL * 6;
    poll(&mut worker, hidden);
    assert_eq!(worker.backend.pose_reads, 7);
    assert!(!moving(hidden));
    assert_eq!(client.samples().next().unwrap().controllers.len(), 1);
    let diagnostics = client.end_calibration();
    assert_eq!(diagnostics.invalid_tracking[&TRACKING_RUNNING_OK], 2);

    // Showing it after the trial builds fresh motion history without delivery.
    worker.backend.dashboard_hidden = false;
    let after_trial = EVENT_INTERVAL * 2;
    poll(&mut worker, after_trial);
    assert!(!moving(after_trial));
    for tick in 1..=4 {
        poll(&mut worker, after_trial + SAMPLE_INTERVAL * tick);
    }
    assert_eq!(worker.backend.pose_reads, 12);
    assert!(moving(after_trial + SAMPLE_INTERVAL * 4));
    assert!(client.samples.try_recv().is_err());
    assert_eq!(client.end_calibration(), PoseDiagnostics::default());
}

#[test]
fn active_collection_reads_hidden_poses_and_visible_samples_include_controller_hands() {
    let origin = Instant::now();
    let control = Control::default();
    let (outbox, _events, samples) = outbox(EVENT_CAPACITY);
    let left = controller_at_x(0.0);
    let right = TrackedPose {
        device: left.device + 1,
        ..left
    };
    let unassigned = TrackedPose {
        device: right.device + 1,
        ..left
    };
    let backend = MockBackend {
        dashboard_hidden: true,
        scripted_poses: Some(Box::new(move |reads| {
            vec![
                TrackedPose {
                    pose: Some(Pose {
                        position: Vec3::new(reads as f64 * 0.005, 0.0, 0.0),
                        ..POSE
                    }),
                    ..left
                },
                right,
                unassigned,
            ]
        })),
        controller_hands: BTreeMap::from([
            (left.device, ControllerHand::Left),
            (right.device, ControllerHand::Right),
        ]),
        ..Default::default()
    };
    let mut worker = Worker::new(backend, origin, origin);
    control.set_calibration(true);
    poll(&mut worker, origin, &control, &outbox);
    assert_eq!(worker.backend.pose_reads, 1);
    assert_eq!(samples.try_recv().unwrap().batch.controllers.len(), 3);

    worker.backend.dashboard_hidden = false;
    poll(&mut worker, origin + SAMPLE_INTERVAL, &control, &outbox);
    assert_eq!(worker.backend.pose_reads, 2);
    let hands: Vec<_> = samples
        .try_recv()
        .unwrap()
        .batch
        .controllers
        .into_iter()
        .map(|sample| sample.hand)
        .collect();
    assert_eq!(
        hands,
        [
            Some(ControllerHand::Left),
            Some(ControllerHand::Right),
            None
        ]
    );

    for tick in 2..=5 {
        poll(
            &mut worker,
            origin + SAMPLE_INTERVAL * tick,
            &control,
            &outbox,
        );
    }
    let latest = samples.try_iter().last().unwrap();
    assert!(latest.batch.controllers[0].moving);
    assert!(!latest.batch.controllers[1].moving);

    worker.backend.dashboard_hidden = true;
    poll(&mut worker, origin + SAMPLE_INTERVAL * 6, &control, &outbox);
    assert_eq!(worker.backend.pose_reads, 7);
    assert!(samples.try_recv().is_ok());
}

fn moving_sample(ms: u64, x: f64, degrees_per_second: f64) -> TimedSample {
    let at = Duration::from_millis(ms);
    TimedSample {
        at,
        pose: Pose {
            position: Vec3::new(x, 0.0, 0.0),
            rotation: Quat::yaw(degrees_per_second.to_radians() * at.as_secs_f64()),
        },
    }
}

#[test]
fn linear_motion_and_exact_quiet_boundary_drive_the_moving_flag() {
    let mut detector = MotionDetector::default();
    for ms in [0, 30, 60, 90] {
        assert!(!detector.observe(moving_sample(ms, ms as f64 * 0.000_15, 10.0)));
    }
    // The beginning of the 100 ms window falls between the 0 and 30 ms poses.
    assert!(detector.observe(moving_sample(110, 0.0165, 10.0)));
    assert!(detector.observe(moving_sample(130, 0.0165, 10.0)));
    // At 150 ms the 100 ms displacement is first below 0.01 m.
    for ms in (150..=430).step_by(20) {
        assert!(detector.observe(moving_sample(ms, 0.0165, 10.0)));
    }
    assert!(detector.observe(moving_sample(440, 0.0165, 10.0)));
    assert!(!detector.observe(moving_sample(450, 0.0165, 10.0)));
}

#[test]
fn angular_motion_uses_the_shorter_quaternion_arc_and_expires_without_poses() {
    let mut detector = MotionDetector::default();
    let sample = moving_sample(0, 0.0, 0.0);
    assert!(!detector.observe(sample));
    let opposite_sign = TimedSample {
        at: Duration::from_millis(30),
        pose: Pose {
            rotation: Quat::new(-1.0, 0.0, 0.0, 0.0),
            ..sample.pose
        },
    };
    assert!(!detector.observe(opposite_sign));
    assert!(detector.observe(moving_sample(60, 0.0, 60.0)));
    assert!(detector.moving_at(Duration::from_millis(110)));
    assert!(!detector.moving_at(Duration::from_millis(111)));
    assert!(!detector.observe(moving_sample(111, 0.0, 60.0)));
}

#[test]
fn rotation_only_motion_observes_the_rate_and_exact_quiet_boundary() {
    for (rate, expected) in [(40.0, true), (25.0, false)] {
        let mut detector = MotionDetector::default();
        for ms in (0..=200).step_by(10) {
            let moving = detector.observe_rotation(moving_sample(ms, 0.0, rate));
            if ms > 0 {
                assert_eq!(moving, expected, "rate={rate} ms={ms}");
            }
        }
        if expected {
            let stopped = moving_sample(200, 0.0, rate).pose;
            for ms in (210..=500).step_by(10) {
                assert!(detector.observe_rotation(TimedSample {
                    at: Duration::from_millis(ms),
                    pose: stopped,
                }));
            }
            assert!(!detector.observe_rotation(TimedSample {
                at: Duration::from_millis(510),
                pose: stopped,
            }));
        }
    }
}

#[test]
fn rotation_only_ignores_positions_and_mode_changes_discard_position_jumps() {
    let mut detector = MotionDetector::default();
    for ms in (0..=200).step_by(10) {
        assert!(!detector.observe_rotation(moving_sample(ms, ms as f64, 0.0)));
    }
    assert!(!detector.observe_rotation(moving_sample(210, f64::NAN, 0.0)));

    let mut detector = MotionDetector::default();
    for ms in (0..=100).step_by(10) {
        assert!(!detector.observe(moving_sample(ms, 10.0, 0.0)));
    }
    for ms in (110..=200).step_by(10) {
        assert!(!detector.observe_rotation(moving_sample(ms, 0.0, 0.0)));
    }
    for ms in (210..=420).step_by(10) {
        assert!(!detector.observe(moving_sample(ms, 10.5, 0.0)));
    }
}

#[test]
fn rotation_only_motion_is_visible_only_and_invalid_input_clears_immediately() {
    let origin = Instant::now();
    let (client, outbox, _requests) = detached_client();
    client.observe_tracker_rotation(0, moving_sample(0, 0.0, 40.0));
    client.observe_tracker_rotation(0, moving_sample(10, 0.0, 40.0));
    assert!(!client.tracker_moving(0, Duration::from_millis(10)));

    let mut worker = Worker::new(MockBackend::default(), origin, origin);
    poll(&mut worker, origin, &client.control, &outbox);
    client.observe_tracker_rotation(0, moving_sample(20, 0.0, 40.0));
    client.observe_tracker_rotation(0, moving_sample(30, 0.0, 40.0));
    assert!(client.tracker_moving(0, Duration::from_millis(30)));
    assert!(!client.tracker_moving(1, Duration::from_millis(30)));
    client.clear_tracker_motion(0);
    assert!(!client.tracker_moving(0, Duration::from_millis(30)));
    client.clear_tracker_motion(u32::MAX);
}

#[test]
fn tracker_motion_is_per_device_and_cleared_after_hide_or_disconnect() {
    let origin = Instant::now();
    let (client, outbox, _requests) = detached_client();
    let mut worker = Worker::new(MockBackend::default(), origin, origin);
    let push = |visible| {
        for ms in [0, 40, 80, 120] {
            assert_eq!(
                client.observe_tracker_motion(0, moving_sample(ms, ms as f64 * 0.000_15, 10.0)),
                visible
            );
            client.observe_tracker_motion(1, moving_sample(ms, 0.0, 10.0));
            assert_eq!(
                client.observe_tracker_motion(u32::MAX, moving_sample(ms, 0.0, 90.0)),
                visible
            );
        }
    };
    let at = Duration::from_millis(120);
    push(false);
    assert!(!client.tracker_moving(0, at));

    poll(&mut worker, origin, &client.control, &outbox);
    assert!(client.calibration_visible());
    push(true);
    assert!(client.tracker_moving(0, at));
    assert!(!client.tracker_moving(1, at));
    assert!(!client.tracker_moving(u32::MAX, at));

    worker.backend.dashboard_hidden = true;
    poll(
        &mut worker,
        origin + EVENT_INTERVAL,
        &client.control,
        &outbox,
    );
    assert!(!client.calibration_visible());
    assert!(!client.tracker_moving(0, at));
    worker.backend.dashboard_hidden = false;
    poll(
        &mut worker,
        origin + EVENT_INTERVAL * 2,
        &client.control,
        &outbox,
    );
    push(true);
    assert!(client.tracker_moving(0, at));
    worker.disconnect(origin + EVENT_INTERVAL * 3, &client.control);
    assert!(!client.calibration_visible());
    assert!(!client.tracker_moving(0, at));
}

#[test]
fn retains_exact_origin_event_cause_when_notifications_are_full() {
    let now = Instant::now();
    let control = Control::default();
    let (outbox, _events, _samples) = outbox(1);
    let backend = MockBackend {
        fingerprint: SpaceFingerprint::new(1, POSE, None),
        ..Default::default()
    };
    let mut worker = Worker::new(backend, now, now);
    poll(&mut worker, now, &control, &outbox);
    assert_eq!(
        control.state().fingerprint_cause,
        SpaceChangeCause::Connection
    );
    for (index, cause) in [
        SpaceChangeCause::ChaperoneUniverseHasChanged,
        SpaceChangeCause::ChaperoneRoomSetupCommitted,
        SpaceChangeCause::StandingZeroPoseReset,
    ]
    .into_iter()
    .enumerate()
    {
        let changed = SpaceFingerprint::new(2 + index as u64, POSE, None);
        worker.backend.fingerprint = changed;
        worker
            .backend
            .pending
            .push_back(SteamVrEvent::SpaceChangedBy(cause));
        poll(
            &mut worker,
            now + EVENT_INTERVAL * (index as u32 + 1),
            &control,
            &outbox,
        );
        assert_eq!(control.state().fingerprint, changed);
        assert_eq!(control.state().fingerprint_cause, cause);
    }

    worker
        .backend
        .pending
        .push_back(SteamVrEvent::SpaceChangedBy(
            SpaceChangeCause::ChaperoneRoomSetupCommitted,
        ));
    poll(&mut worker, now + EVENT_INTERVAL * 4, &control, &outbox);
    assert_eq!(
        control.state().fingerprint_cause,
        SpaceChangeCause::StandingZeroPoseReset
    );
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
            since_connection: Some(Duration::ZERO),
            fingerprint: initial,
            calibration_visible: true,
            fingerprint_cause: SpaceChangeCause::Connection,
            ..ClientState::default()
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
            fingerprint: None,
            fingerprint_cause: SpaceChangeCause::Connection,
            ..ClientState::default()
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
            since_connection: Some(Duration::ZERO),
            fingerprint: changed,
            calibration_visible: true,
            fingerprint_cause: SpaceChangeCause::Connection,
            ..ClientState::default()
        }
    );
    assert_eq!(
        events.try_iter().collect::<Vec<_>>(),
        [ClientEvent::Connected]
    );
}

#[test]
fn hmd_activity_and_dashboard_state_are_retained_when_events_are_full() {
    let now = Instant::now();
    let control = Control::default();
    let (outbox, _events, _samples) = outbox(1);
    let backend = MockBackend {
        dashboard_hidden: true,
        hmd_worn: Some(false),
        ..Default::default()
    };
    let mut worker = Worker::new(backend, now, now);
    poll(&mut worker, now, &control, &outbox);
    assert_eq!(control.state().hmd_worn, Some(false));
    worker.backend.hmd_worn = Some(true);
    worker.backend.dashboard_hidden = false;
    poll(&mut worker, now + EVENT_INTERVAL, &control, &outbox);
    assert_eq!(control.state().hmd_worn, Some(true));
    assert!(control.state().calibration_visible);
    worker.backend.hmd_worn = None;
    poll(&mut worker, now + EVENT_INTERVAL * 2, &control, &outbox);
    assert_eq!(control.state().hmd_worn, None);
    worker.backend.pending.push_back(SteamVrEvent::Quit);
    poll(&mut worker, now + EVENT_INTERVAL * 3, &control, &outbox);
    assert_eq!(control.state().hmd_worn, None);
    assert!(!control.state().calibration_visible);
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
    assert_eq!(
        events.try_recv(),
        Ok(ClientEvent::CalibrationVisibility {
            visible: true,
            at: Duration::ZERO,
            connection_epoch: 1
        })
    );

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
        velocity_mps: Vec3::ZERO,
        angular_velocity_rps: Vec3::ZERO,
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
    let (start, ready) = mpsc::sync_channel(1);
    let mut client = Client::start(Instant::now(), move || {
        ready.recv_timeout(TEST_TIMEOUT).unwrap();
        MockBackend {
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
        }
    })
    .unwrap();

    client.set_calibration(true);
    start.send(()).unwrap();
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
            sort_order: u32::MAX,
            visible_in_dashboard: true,
        }),
        Ok(Some(CreatedOverlay::Notice {
            handle: 3,
            layer_error: None,
        }))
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
    assert!(matches!(
        client.events.recv_timeout(TEST_TIMEOUT),
        Ok(ClientEvent::CalibrationVisibility {
            visible: true,
            connection_epoch,
            ..
        }) if connection_epoch == epoch
    ));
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

#[test]
fn controller_card_snapshots_include_invalid_and_disconnected_slots_without_a_trial() {
    let origin = Instant::now();
    let (client, outbox, _requests) = detached_client();
    let first = controller_at_x(0.0);
    let second = TrackedPose {
        device: first.device + 1,
        connected: false,
        ..first
    };
    let third = TrackedPose {
        device: first.device + 2,
        valid: false,
        tracking_result: 201,
        ..first
    };
    let mut worker = Worker::new(
        MockBackend {
            poses: vec![first, second, third],
            controller_hands: BTreeMap::from([
                (first.device, ControllerHand::Left),
                (second.device, ControllerHand::Right),
            ]),
            ..Default::default()
        },
        origin,
        origin,
    );
    poll(&mut worker, origin, &client.control, &outbox);
    let devices = client.controller_devices(Duration::ZERO);
    assert_eq!(devices.len(), 3);
    assert_eq!(
        (
            devices[0].device,
            devices[0].hand,
            devices[0].connected,
            devices[0].valid
        ),
        (first.device, Some(ControllerHand::Left), true, true)
    );
    assert_eq!(
        (devices[1].hand, devices[1].connected),
        (Some(ControllerHand::Right), false)
    );
    assert_eq!(
        (
            devices[2].hand,
            devices[2].valid,
            devices[2].tracking_result
        ),
        (None, false, 201)
    );
    assert!(
        client.samples.try_recv().is_err(),
        "card snapshots do not start a trial"
    );
    worker.disconnect(origin + EVENT_INTERVAL, &client.control);
    assert!(client.controller_devices(Duration::ZERO).is_empty());
}

#[test]
fn overlay_visibility_events_update_retained_state_even_when_the_event_queue_is_full() {
    let origin = Instant::now();
    let (client, outbox, _requests) = detached_client_with_capacity(1);
    let mut worker = Worker::new(
        MockBackend {
            dashboard_hidden: true,
            ..Default::default()
        },
        origin,
        origin,
    );
    poll(&mut worker, origin, &client.control, &outbox);
    assert!(!client.calibration_visible());
    assert_eq!(client.calibration_visibility(), (false, Duration::ZERO, 0));
    worker.backend.dashboard_hidden = false;
    worker
        .backend
        .pending
        .push_back(SteamVrEvent::CalibrationVisibility(true));
    poll(
        &mut worker,
        origin + EVENT_INTERVAL,
        &client.control,
        &outbox,
    );
    assert!(
        client.calibration_visible(),
        "full notification queue cannot lose visibility"
    );
    assert_eq!(client.calibration_visibility(), (true, EVENT_INTERVAL, 1));
    assert_eq!(client.events.try_recv(), Ok(ClientEvent::Connected));
    assert!(client.events.try_recv().is_err());
    worker.backend.dashboard_hidden = true;
    worker
        .backend
        .pending
        .push_back(SteamVrEvent::CalibrationVisibility(false));
    poll(
        &mut worker,
        origin + EVENT_INTERVAL * 2,
        &client.control,
        &outbox,
    );
    assert!(!client.calibration_visible());
    assert_eq!(
        client.calibration_visibility(),
        (false, EVENT_INTERVAL * 2, 2)
    );
    assert_eq!(
        client.events.try_recv(),
        Ok(ClientEvent::CalibrationVisibility {
            visible: false,
            at: EVENT_INTERVAL * 2,
            connection_epoch: 1
        })
    );
    assert_eq!(
        worker.backend.pose_reads, 1,
        "hidden idle state does not read poses"
    );
}

#[test]
fn hidden_and_shown_again_keeps_a_new_generation_even_when_both_notifications_are_lost() {
    let origin = Instant::now();
    let initial = Duration::from_secs(42);
    let (client, outbox, _requests) = detached_client_with_capacity(1);
    let mut worker = Worker::new(MockBackend::default(), origin, origin + initial);
    poll(&mut worker, origin + initial, &client.control, &outbox);
    assert_eq!(client.calibration_visibility(), (true, initial, 1));

    worker.backend.pending.extend([
        SteamVrEvent::CalibrationVisibility(false),
        SteamVrEvent::CalibrationVisibility(true),
    ]);
    let shown_again = initial + EVENT_INTERVAL;
    poll(&mut worker, origin + shown_again, &client.control, &outbox);
    assert_eq!(client.calibration_visibility(), (true, shown_again, 3));
    assert_eq!(client.events.try_recv(), Ok(ClientEvent::Connected));
    assert!(
        client.events.try_recv().is_err(),
        "both visibility notifications were dropped"
    );

    // An unchanged observation and trial/motion activity preserve the transition metadata.
    poll(
        &mut worker,
        origin + initial + EVENT_INTERVAL * 2,
        &client.control,
        &outbox,
    );
    client.set_calibration(true);
    client.observe_tracker_motion(0, moving_sample(0, 0.0, 0.0));
    client.end_calibration();
    assert_eq!(client.calibration_visibility(), (true, shown_again, 3));

    let disconnected = initial + EVENT_INTERVAL * 3;
    worker.backend.pending.push_back(SteamVrEvent::Quit);
    poll(&mut worker, origin + disconnected, &client.control, &outbox);
    assert_eq!(client.calibration_visibility(), (false, disconnected, 4));
    assert_eq!(client.events.try_recv(), Ok(ClientEvent::Disconnected));
    worker.disconnect(origin + disconnected + EVENT_INTERVAL, &client.control);
    assert_eq!(client.calibration_visibility(), (false, disconnected, 4));
}

fn texture_upload(handle: u64) -> OverlayCommand {
    OverlayCommand::SetTextureImage {
        handle,
        width: 1,
        height: 1,
        rgba: vec![0, 0, 0, 255],
    }
}

#[test]
fn dashboard_upload_durations_include_failures_and_reset_after_a_report() {
    let texture = |elapsed| ImageUpload {
        path: ImagePath::Texture,
        elapsed,
    };
    let mut uploads = DashboardUploads::default();
    uploads.start();
    uploads.record(1, texture(Duration::from_micros(100)), false);
    uploads.record(
        1,
        ImageUpload {
            path: ImagePath::Raw,
            elapsed: Duration::from_micros(300),
        },
        true,
    );
    uploads.record(99, texture(Duration::from_secs(10)), false);
    let report = uploads.take();
    assert_eq!(report.uploads, 2);
    assert_eq!(report.failed, 1);
    assert_eq!(report.texture_uploads, 1);
    assert_eq!(report.raw_uploads, 1);
    assert_eq!(report.total_elapsed, Duration::from_micros(400));
    assert_eq!(report.max_elapsed, Duration::from_micros(300));
    assert_eq!(report.average_ms(), 0.2);

    // A late backend completion belongs to the closed report, not the next one.
    uploads.record(1, texture(Duration::from_millis(2)), false);
    assert_eq!(uploads.take(), DashboardUploadDiagnostics::default());
    uploads.start();
    uploads.record(1, texture(Duration::from_millis(2)), false);
    uploads.record(2, texture(Duration::from_micros(50)), false);
    assert_eq!(uploads.take().uploads, 1);
    assert_eq!(uploads.take().average_ms(), 0.0);
}

#[test]
fn dashboard_metrics_count_only_executed_texture_uploads_from_the_current_attempt() {
    let now = Instant::now();
    let (client, outbox, requests) = detached_client();
    let mut worker = Worker::new(
        MockBackend {
            dashboard_created: true,
            ..Default::default()
        },
        now,
        now,
    );
    poll(&mut worker, now, &client.control, &outbox);

    // Initial setup outside an attempt is deliberately excluded.
    let initial = client.overlay(texture_upload(1)).unwrap();
    worker.overlay(
        requests.recv_timeout(TEST_TIMEOUT).unwrap(),
        &client.control,
    );
    assert!(matches!(
        initial.recv_timeout(TEST_TIMEOUT).unwrap(),
        Ok(Some(CreatedOverlay::ImageUploaded { .. }))
    ));
    assert_eq!(
        client.take_dashboard_upload_diagnostics(),
        DashboardUploadDiagnostics::default()
    );

    client.set_calibration(true);
    let queued_old = client.overlay(texture_upload(1)).unwrap();
    client.set_calibration(false);
    client.set_calibration(true);
    worker.overlay(
        requests.recv_timeout(TEST_TIMEOUT).unwrap(),
        &client.control,
    );
    assert!(matches!(
        queued_old.recv_timeout(TEST_TIMEOUT).unwrap(),
        Ok(Some(CreatedOverlay::ImageUploaded { .. }))
    ));

    for command in [
        texture_upload(1),
        texture_upload(99),
        OverlayCommand::SetImage {
            handle: 2,
            width: 1,
            height: 1,
            rgba: vec![0, 0, 0, 255],
        },
    ] {
        let response = client.overlay(command).unwrap();
        worker.overlay(
            requests.recv_timeout(TEST_TIMEOUT).unwrap(),
            &client.control,
        );
        let _ = response.recv_timeout(TEST_TIMEOUT).unwrap();
    }
    client.set_calibration(false);
    let report = client.take_dashboard_upload_diagnostics();
    assert_eq!(report.uploads, 2);
    assert_eq!(report.failed, 1);
    assert_eq!(report.texture_uploads, 2);
    assert_eq!(report.raw_uploads, 0);
    assert!(report.total_elapsed >= report.max_elapsed);
    assert!(report.average_ms().is_finite());

    // A cancelled attempt that has not uploaded anything still has a zero report.
    client.set_calibration(true);
    client.set_calibration(false);
    assert_eq!(
        client.take_dashboard_upload_diagnostics(),
        DashboardUploadDiagnostics::default()
    );
}

#[test]
fn dashboard_reply_and_diagnostics_share_the_executed_backend_duration() {
    let now = Instant::now();
    let (client, outbox, requests) = detached_client();
    let mut worker = Worker::new(
        MockBackend {
            dashboard_created: true,
            ..Default::default()
        },
        now,
        now,
    );
    poll(&mut worker, now, &client.control, &outbox);
    client.set_calibration(true);
    let response = client.overlay(texture_upload(1)).unwrap();
    worker.overlay(
        requests.recv_timeout(TEST_TIMEOUT).unwrap(),
        &client.control,
    );
    let Ok(Some(CreatedOverlay::ImageUploaded { elapsed, path })) =
        response.recv_timeout(TEST_TIMEOUT).unwrap()
    else {
        panic!("a successful dashboard reply includes its backend duration");
    };
    let report = client.take_dashboard_upload_diagnostics();
    assert_eq!(report.uploads, 1);
    assert_eq!(report.failed, 0);
    assert_eq!(report.total_elapsed, elapsed);
    assert_eq!(report.max_elapsed, elapsed);
    assert_eq!(path, ImagePath::Texture);
    assert_eq!(report.texture_uploads, 1);
    assert_eq!(report.raw_uploads, 0);
}

#[test]
fn dashboard_metrics_use_exact_native_durations_and_actual_fallback_paths() {
    let now = Instant::now();
    let (client, outbox, requests) = detached_client();
    let upload = |path, micros| {
        Some(ImageUpload {
            path,
            elapsed: Duration::from_micros(micros),
        })
    };
    let mut worker = Worker::new(
        MockBackend {
            dashboard_created: true,
            upload_receipts: VecDeque::from([
                upload(ImagePath::Texture, 500_000), // Prior attempt, received late.
                upload(ImagePath::Texture, 2_000),
                upload(ImagePath::Raw, 3_000), // Texture request fell back to raw.
                upload(ImagePath::Raw, 4_000), // A failed raw upload still has a duration.
                upload(ImagePath::Raw, 900_000), // Thumbnail; drained, never counted.
            ]),
            ..Default::default()
        },
        now,
        now,
    );
    poll(&mut worker, now, &client.control, &outbox);
    client.set_calibration(true);
    let old = client.overlay(texture_upload(1)).unwrap();
    client.set_calibration(false);
    client.set_calibration(true);
    worker.overlay(
        requests.recv_timeout(TEST_TIMEOUT).unwrap(),
        &client.control,
    );
    assert_eq!(
        old.recv_timeout(TEST_TIMEOUT).unwrap(),
        Ok(Some(CreatedOverlay::ImageUploaded {
            elapsed: Duration::from_millis(500),
            path: ImagePath::Texture,
        }))
    );

    for (command, expected) in [
        (
            texture_upload(1),
            Ok(Some(CreatedOverlay::ImageUploaded {
                elapsed: Duration::from_millis(2),
                path: ImagePath::Texture,
            })),
        ),
        (
            texture_upload(1),
            Ok(Some(CreatedOverlay::ImageUploaded {
                elapsed: Duration::from_millis(3),
                path: ImagePath::Raw,
            })),
        ),
        (
            texture_upload(99),
            Err("unexpected overlay request".to_owned()),
        ),
        (
            OverlayCommand::SetImage {
                handle: 2,
                width: 1,
                height: 1,
                rgba: vec![0, 0, 0, 255],
            },
            Ok(None),
        ),
    ] {
        let response = client.overlay(command).unwrap();
        worker.overlay(
            requests.recv_timeout(TEST_TIMEOUT).unwrap(),
            &client.control,
        );
        assert_eq!(response.recv_timeout(TEST_TIMEOUT).unwrap(), expected);
        assert!(
            worker.backend.take_image_upload().is_none(),
            "each backend receipt is drained immediately"
        );
    }
    let report = client.take_dashboard_upload_diagnostics();
    assert_eq!(report.uploads, 3);
    assert_eq!(report.texture_uploads, 1);
    assert_eq!(report.raw_uploads, 2);
    assert_eq!(report.failed, 1);
    assert_eq!(report.total_elapsed, Duration::from_millis(9));
    assert_eq!(report.max_elapsed, Duration::from_millis(4));
    assert_eq!(report.average_ms(), 3.0);
}

impl crate::pose_compare::sample::DeviceProperties for MockBackend {
    fn is_tracker(&mut self, device: u32) -> bool {
        self.poses.iter().any(|pose| {
            pose.device == device && pose.class == Some(TrackedDeviceClass::GenericTracker)
        })
    }

    fn string_property(
        &mut self,
        device: u32,
        property: crate::pose_compare::sample::StringProperty,
    ) -> Option<String> {
        use crate::pose_compare::sample::StringProperty;
        self.property_reads.push((device, property));
        let &(system, serial) = self.after_properties.get(&device)?;
        Some(
            match property {
                StringProperty::TrackingSystemName => system,
                StringProperty::SerialNumber => serial,
            }
            .to_owned(),
        )
    }
}

mod after_tests;
