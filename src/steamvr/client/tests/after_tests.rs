use super::*;
use crate::pose_compare::sample::{DisplayTiming, StringProperty, prediction_horizon};

fn backend() -> MockBackend {
    let mut tracker = distance_pose(3, TrackedDeviceClass::GenericTracker, [1.0, 2.0, 3.0]);
    tracker.velocity_mps = Vec3::new(1.25, -2.5, 3.75);
    tracker.angular_velocity_rps = Vec3::new(-0.2, 0.3, 0.4);
    let poses = vec![
        controller_at_x(0.25),
        tracker,
        TrackedPose {
            device: 4,
            ..tracker
        },
        TrackedPose {
            device: 5,
            ..tracker
        },
        TrackedPose {
            device: 6,
            class: Some(TrackedDeviceClass::Hmd),
            ..tracker
        },
    ];
    let predicted_poses = poses
        .iter()
        .map(|input| TrackedPose {
            pose: input.pose.map(|pose| Pose {
                position: pose.position + Vec3::new(0.125, 0.0, 0.0),
                ..pose
            }),
            ..*input
        })
        .collect();
    MockBackend {
        dashboard_hidden: true,
        poses,
        after_properties: BTreeMap::from([
            (3, ("openut", "OpenUT-tracker-7")),
            (4, ("openut", "OpenUT-tracker-18")),
            (5, ("other", "not-to-be-read")),
            (6, ("openut", "not-a-tracker")),
        ]),
        display_timing: Some(DisplayTiming {
            frequency_hz: 90.0,
            seconds_to_photons: 0.003,
        }),
        since_vsync_s: Some(0.002),
        predicted_poses,
        ..MockBackend::default()
    }
}

fn active_control() -> Control {
    let control = Control::default();
    *control.after_deadline.lock().unwrap() = Some(Duration::from_secs(61));
    *control.after_pair.lock().unwrap() = Some((0, 2, Some(7)));
    control
}

#[test]
fn after_capture_reuses_current_array_and_matches_only_openut_numeric_identity() {
    let origin = Instant::now();
    let control = active_control();
    let (outbox, _events, samples) = outbox(EVENT_CAPACITY);
    let mut worker = Worker::new(backend(), origin, origin);
    poll(
        &mut worker,
        origin + Duration::from_secs(1),
        &control,
        &outbox,
    );
    let batch = samples.try_recv().unwrap().batch;
    assert_eq!(
        worker.backend.pose_reads, 1,
        "now tracker must reuse the controller's array"
    );
    let current = batch.steamvr_tracker.unwrap();
    assert_eq!(current.device, 0);
    assert_eq!(current.sample.pose, worker.backend.poses[1].pose.unwrap());
    assert_eq!(current.velocity_mps, Vec3::new(1.25, -2.5, 3.75));
    assert_eq!(current.angular_velocity_rps, Vec3::new(-0.2, 0.3, 0.4));
    assert_eq!(batch.controllers.len(), 1);
    assert_eq!(batch.hmd, None);
    let expected_h = prediction_horizon(worker.backend.display_timing, 0.002).unwrap();
    assert_eq!(worker.backend.display_reads, vec![expected_h]);
    let display_controller = batch.controller_display.unwrap();
    assert_eq!(display_controller.device, 2);
    assert_eq!(display_controller.horizon_s, expected_h);
    assert_eq!(display_controller.sample.at, current.sample.at);
    assert_eq!(
        display_controller.sample.pose,
        worker.backend.predicted_poses[0].pose.unwrap()
    );
    let display_tracker = batch.steamvr_tracker_display.unwrap();
    assert_eq!(display_tracker.device, 0);
    assert_eq!(display_tracker.horizon_s, expected_h);
    assert_eq!(
        display_tracker.sample.pose,
        worker.backend.predicted_poses[1].pose.unwrap()
    );
    assert!(
        !worker
            .backend
            .property_reads
            .contains(&(5, StringProperty::SerialNumber))
    );
    assert!(
        !worker
            .backend
            .property_reads
            .iter()
            .any(|&(device, _)| device == 6)
    );
}

#[test]
fn after_capture_missing_or_invalid_tracker_preserves_controller_streams() {
    for invalid in 0..6 {
        let origin = Instant::now();
        let control = active_control();
        let (outbox, _events, samples) = outbox(EVENT_CAPACITY);
        let mut backend = backend();
        match invalid {
            0 => {
                backend.after_properties.remove(&3);
            }
            1 => backend.poses[1].connected = false,
            2 => backend.poses[1].valid = false,
            3 => backend.poses[1].tracking_result = 201,
            4 => backend.poses[1].pose = None,
            5 => backend.poses[1].velocity_mps.x = f64::NAN,
            _ => unreachable!(),
        }
        let mut worker = Worker::new(backend, origin, origin);
        poll(
            &mut worker,
            origin + Duration::from_secs(1),
            &control,
            &outbox,
        );
        let batch = samples.try_recv().unwrap().batch;
        assert_eq!(batch.steamvr_tracker, None, "case {invalid}");
        assert_eq!(batch.controllers.len(), 1);
        assert!(batch.controller_display.is_some());
        assert_eq!(worker.backend.pose_reads, 1);
        assert_eq!(worker.backend.display_reads.len(), 1);
    }
}

#[test]
fn after_capture_unavailable_or_out_of_range_h_skips_only_display_events_and_read() {
    let cases = [
        (None, Some(0.002)),
        (
            Some(DisplayTiming {
                frequency_hz: 0.0,
                seconds_to_photons: 0.003,
            }),
            Some(0.002),
        ),
        (
            Some(DisplayTiming {
                frequency_hz: 90.0,
                seconds_to_photons: 0.003,
            }),
            None,
        ),
        (
            Some(DisplayTiming {
                frequency_hz: 90.0,
                seconds_to_photons: 0.003,
            }),
            Some(0.1),
        ),
        (
            Some(DisplayTiming {
                frequency_hz: 90.0,
                seconds_to_photons: 0.2,
            }),
            Some(0.0),
        ),
        (
            Some(DisplayTiming {
                frequency_hz: 90.0,
                seconds_to_photons: f64::NAN,
            }),
            Some(0.0),
        ),
    ];
    for (display_timing, since_vsync_s) in cases {
        let origin = Instant::now();
        let control = active_control();
        let (outbox, _events, samples) = outbox(EVENT_CAPACITY);
        let mut worker = Worker::new(
            MockBackend {
                display_timing,
                since_vsync_s,
                ..backend()
            },
            origin,
            origin,
        );
        poll(
            &mut worker,
            origin + Duration::from_secs(1),
            &control,
            &outbox,
        );
        let batch = samples.try_recv().unwrap().batch;
        assert!(batch.steamvr_tracker.is_some());
        assert_eq!(batch.controllers.len(), 1);
        assert!(worker.backend.display_reads.is_empty());
        assert_eq!(batch.controller_display, None);
        assert_eq!(batch.steamvr_tracker_display, None);
    }
}

#[test]
fn additional_pose_read_runs_only_in_completed_capture_and_stops_at_exact_deadline() {
    let origin = Instant::now();
    let (client, outbox, _requests) = detached_client();
    client.set_calibration(true);
    let mut worker = Worker::new(backend(), origin, origin);
    poll(&mut worker, origin, &client.control, &outbox);
    assert_eq!(worker.backend.pose_reads, 1);
    assert!(worker.backend.display_reads.is_empty());
    assert!(worker.backend.property_reads.is_empty());
    client.end_calibration();
    client.set_after_capture(Some(Duration::from_secs(61)), Some((0, 2)), Some(7));
    poll(
        &mut worker,
        origin + Duration::from_secs(1),
        &client.control,
        &outbox,
    );
    assert_eq!(worker.backend.display_reads.len(), 1);
    poll(
        &mut worker,
        origin + Duration::from_secs(61) - Duration::from_nanos(1),
        &client.control,
        &outbox,
    );
    assert_eq!(worker.backend.display_reads.len(), 2);
    let reads = worker.backend.pose_reads;
    poll(
        &mut worker,
        origin + Duration::from_secs(61),
        &client.control,
        &outbox,
    );
    poll(
        &mut worker,
        origin + Duration::from_secs(62),
        &client.control,
        &outbox,
    );
    assert_eq!(worker.backend.pose_reads, reads);
    assert_eq!(worker.backend.display_reads.len(), 2);
}

#[test]
fn timing_property_read_crossing_deadline_cannot_start_additional_pose_read() {
    let origin = Instant::now();
    let control = active_control();
    let (outbox, _events, samples) = outbox(EVENT_CAPACITY);
    let clock = Rc::new(std::cell::Cell::new(origin + Duration::from_secs(1)));
    let mut worker = Worker::new(
        MockBackend {
            after_timing_clock: Some(Rc::clone(&clock)),
            ..backend()
        },
        origin,
        origin,
    );
    worker.poll(clock.get(), || clock.get(), &control, &outbox);
    let batch = samples.try_recv().unwrap().batch;
    assert!(batch.steamvr_tracker.is_some());
    assert_eq!(batch.controllers.len(), 1);
    assert!(worker.backend.display_reads.is_empty());
    assert_eq!(batch.controller_display, None);
}

#[test]
fn letter_named_tracker_has_no_inferred_numeric_match_but_controller_display_remains() {
    let origin = Instant::now();
    let control = active_control();
    *control.after_pair.lock().unwrap() = Some((0, 2, None));
    let (outbox, _events, samples) = outbox(EVENT_CAPACITY);
    let mut worker = Worker::new(backend(), origin, origin);
    poll(
        &mut worker,
        origin + Duration::from_secs(1),
        &control,
        &outbox,
    );
    let batch = samples.try_recv().unwrap().batch;
    assert_eq!(batch.steamvr_tracker, None);
    assert_eq!(batch.steamvr_tracker_display, None);
    assert_eq!(batch.controllers.len(), 1);
    assert!(batch.controller_display.is_some());
    assert!(worker.backend.property_reads.is_empty());
    assert_eq!(worker.backend.display_reads.len(), 1);
}

#[test]
fn invalid_display_poses_do_not_remove_valid_current_samples() {
    let origin = Instant::now();
    let control = active_control();
    let (outbox, _events, samples) = outbox(EVENT_CAPACITY);
    let mut backend = backend();
    backend.predicted_poses[0].valid = false;
    backend.predicted_poses[1].tracking_result = 201;
    let mut worker = Worker::new(backend, origin, origin);
    poll(
        &mut worker,
        origin + Duration::from_secs(1),
        &control,
        &outbox,
    );
    let batch = samples.try_recv().unwrap().batch;
    assert!(batch.steamvr_tracker.is_some());
    assert_eq!(batch.controllers.len(), 1);
    assert_eq!(batch.controller_display, None);
    assert_eq!(batch.steamvr_tracker_display, None);
    assert_eq!(worker.backend.display_reads.len(), 1);
}
