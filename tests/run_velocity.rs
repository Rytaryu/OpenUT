use std::io::Cursor;
use std::num::NonZeroU32;

use openut::config::RunConfig;
use openut::run::pipeline::Pipeline;
use openut_bridge::{Packet, Payload, Pose, TrackingState};
use openut_dongle::decode::{DongleEvent, PoseSample};
use openut_dongle::record::{Device, Header, Mode, RawReport, Record, RecordWriter, TrackerLabel};
use openut_dongle::replay::Replay;
use openut_space::{AxisMap, BodyRotation, Calibration, Vec3};

fn pipeline(enabled: bool, prediction_ms: u8) -> Pipeline {
    Pipeline::new(
        NonZeroU32::new(17).unwrap(),
        0,
        AxisMap::IDENTITY,
        BodyRotation::IDENTITY,
    )
    .with_prediction(enabled, prediction_ms)
}

fn event(tracker: char, status: i8, velocity: [f32; 3]) -> DongleEvent {
    DongleEvent::Pose {
        tracker: TrackerLabel(tracker),
        sample: PoseSample {
            sequence: 0,
            buttons_raw: 0,
            position_m: [0.0; 3],
            rotation_wxyz: [1.0, 0.0, 0.0, 0.0],
            velocity_m_s: velocity,
            angular_velocity_rad_s: [f32::NAN, f32::INFINITY, 9.0],
            unknown_34_35: [0; 2],
            tracking_status: status,
            tracking_flags: 0,
            extra: Vec::new(),
        },
    }
}

fn last_pose(packets: &[Packet]) -> Pose {
    let Payload::Pose(pose) = &packets.last().unwrap().payload else {
        panic!("pose output")
    };
    *pose
}

fn apply(pipeline: &mut Pipeline, at: u64, tracker: char, status: i8, velocity: [f32; 3]) -> Pose {
    last_pose(&pipeline.apply_event(at, at, &event(tracker, status, velocity)))
}

fn assert_velocity(actual: [f32; 3], expected: [f32; 3]) {
    for (actual, expected) in actual.into_iter().zip(expected) {
        assert!((actual - expected).abs() < 1e-5, "{actual} != {expected}");
    }
}

#[test]
fn mapped_velocity_shares_the_position_transform_without_body_rotation_or_translation() {
    for body in [BodyRotation::IDENTITY, "+z+y-x".parse().unwrap()] {
        let mut pipeline = Pipeline::new(
            NonZeroU32::new(17).unwrap(),
            0,
            "-z+x+y".parse().unwrap(),
            body,
        )
        .with_prediction(true, 0);
        pipeline.set_calibration(
            "+x+z-y".parse().unwrap(),
            Calibration::new(30_f64.to_radians(), Vec3::new(1.0, 2.0, 3.0), 1.05),
        );
        assert_eq!(
            apply(&mut pipeline, 1, 'A', 2, [1.0, 2.0, 3.0]).velocity,
            [0.0; 3]
        );
        let second = apply(&mut pipeline, 2, 'A', 2, [1.0, 2.0, 3.0]);
        assert_velocity(second.velocity, [-0.140_673_32, 3.15, -2.343_653_4]);
        assert_eq!(second.angular_velocity, [0.0; 3]);
    }
    let mut fallback = Pipeline::new(
        NonZeroU32::new(17).unwrap(),
        0,
        "-z+x+y".parse().unwrap(),
        BodyRotation::IDENTITY,
    )
    .with_prediction(true, 0);
    apply(&mut fallback, 1, 'A', 2, [1.0, 2.0, 3.0]);
    assert_eq!(
        apply(&mut fallback, 2, 'A', 2, [1.0, 2.0, 3.0]).velocity,
        [-3.0, 1.0, 2.0]
    );
}

#[test]
fn each_tracker_needs_consecutive_emitted_tracked_frames_and_loss_never_predicts_position() {
    let mut pipeline = pipeline(true, 0);
    for (index, (status, moving)) in [
        (2, false),
        (2, true),
        (3, false),
        (2, false),
        (2, true),
        (0, false),
        (2, false),
        (2, true),
        (4, false),
        (2, false),
        (2, true),
    ]
    .into_iter()
    .enumerate()
    {
        let pose = apply(
            &mut pipeline,
            index as u64 + 1,
            'A',
            status,
            [1.0, 2.0, 3.0],
        );
        assert_eq!(
            pose.velocity,
            if moving { [1.0, 2.0, 3.0] } else { [0.0; 3] }
        );
        assert_eq!(pose.angular_velocity, [0.0; 3]);
        assert_eq!(
            pose.state,
            match status {
                2 => TrackingState::Tracked,
                3 | 4 => TrackingState::RotationOnly,
                _ => TrackingState::Invalid,
            }
        );
    }
    assert_eq!(
        apply(&mut pipeline, 12, 'B', 2, [1.0; 3]).velocity,
        [0.0; 3]
    );
    assert_eq!(
        apply(&mut pipeline, 13, 'A', 2, [1.0; 3]).velocity,
        [1.0; 3]
    );
    pipeline.apply_event(
        14,
        14,
        &DongleEvent::Pair {
            tracker: TrackerLabel('A'),
            unpaired: true,
        },
    );
    assert_eq!(
        apply(&mut pipeline, 15, 'A', 2, [1.0; 3]).velocity,
        [0.0; 3]
    );
    apply(&mut pipeline, 16, 'A', 2, [1.0; 3]);
    for (path, at) in [2_000_020, 4_000_040, 6_000_060].into_iter().enumerate() {
        match path {
            0 => {
                pipeline.advance_to(at);
            }
            1 => {
                pipeline.receive_omitted(at, TrackerLabel('A'));
            }
            _ => {}
        }
        assert_eq!(
            apply(&mut pipeline, at + 1, 'A', 2, [1.0; 3]).velocity,
            [0.0; 3]
        );
        assert_eq!(
            apply(&mut pipeline, at + 2, 'A', 2, [1.0; 3]).velocity,
            [1.0; 3]
        );
    }
    assert_eq!(pipeline.stats().zeroed_velocity_samples, 0);
}

#[test]
fn safety_checks_use_the_transformed_vector_and_only_count_rejected_velocity_values() {
    let config = RunConfig::default();
    let mut pipeline = pipeline(
        config.bridge.send_velocity,
        config.bridge.extra_prediction_ms,
    );
    apply(&mut pipeline, 1, 'A', 2, [0.0; 3]);
    for (index, velocity) in [
        [f32::NAN, 0.0, 0.0],
        [f32::INFINITY, 0.0, 0.0],
        [8.0, 8.0, 0.0],
        [10.01, 0.0, 0.0],
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            apply(&mut pipeline, index as u64 + 2, 'A', 2, velocity).velocity,
            [0.0; 3]
        );
    }
    assert_eq!(pipeline.stats().zeroed_velocity_samples, 4);
    assert_eq!(
        apply(&mut pipeline, 6, 'A', 2, [10.0, 0.0, 0.0]).velocity,
        [10.0, 0.0, 0.0]
    );
    pipeline.set_calibration(AxisMap::IDENTITY, Calibration::new(0.0, Vec3::ZERO, 0.9));
    assert_velocity(
        apply(&mut pipeline, 7, 'A', 2, [10.1, 0.0, 0.0]).velocity,
        [9.09, 0.0, 0.0],
    );
    pipeline.set_calibration(AxisMap::IDENTITY, Calibration::new(0.0, Vec3::ZERO, 2.0));
    assert_eq!(
        apply(&mut pipeline, 8, 'A', 2, [3.0, 4.0, 0.0]).velocity,
        [6.0, 8.0, 0.0]
    );
    assert_eq!(
        apply(&mut pipeline, 9, 'A', 2, [3.0, 4.01, 0.0]).velocity,
        [0.0; 3]
    );
    assert_eq!(pipeline.stats().zeroed_velocity_samples, 5);
}

#[test]
fn prediction_adds_to_age_with_saturation_while_unconfigured_and_disabled_pipelines_stay_zero() {
    for mut pipeline in [
        Pipeline::new(
            NonZeroU32::new(17).unwrap(),
            0,
            AxisMap::IDENTITY,
            BodyRotation::IDENTITY,
        ),
        pipeline(false, 0),
    ] {
        for at in 1..=2 {
            let pose = apply(&mut pipeline, at, 'A', 2, [1.0; 3]);
            assert_eq!(pose.velocity, [0.0; 3]);
            assert_eq!(pose.angular_velocity, [0.0; 3]);
            assert_eq!(pose.age_us, 0);
        }
    }
    let mut predicted = pipeline(false, 50);
    assert_eq!(
        last_pose(&predicted.apply_event(1, 8, &event('A', 2, [1.0; 3]))).age_us,
        50_007
    );
    assert_eq!(
        last_pose(&predicted.apply_event(2, u64::MAX, &event('A', 2, [1.0; 3]))).age_us,
        u32::MAX
    );
    let mut invalid = pipeline(true, 51);
    assert_eq!(apply(&mut invalid, 1, 'A', 2, [1.0; 3]).age_us, 0);
}

#[test]
fn refreshing_age_before_send_preserves_prediction_once_through_bridge_encoding() {
    for (prediction_ms, initial_age, sent_age, near_limit_age, backward_age) in [
        (0, 7, 17, u32::MAX - 1, 0),
        (50, 50_007, 50_017, u32::MAX, 50_000),
    ] {
        let mut pipeline = pipeline(false, prediction_ms);
        let mut packet = pipeline
            .apply_event(1, 8, &event('A', 2, [1.0; 3]))
            .pop()
            .expect("the pipeline emits a pose");
        assert_eq!(last_pose(std::slice::from_ref(&packet)).age_us, initial_age);
        for (received_us, now_us, expected_age) in [
            (1, 18, sent_age),
            (1, u64::from(u32::MAX), near_limit_age),
            (1, u64::MAX, u32::MAX),
            (2, 1, backward_age),
        ] {
            for _ in 0..2 {
                let Payload::Pose(pose) = &mut packet.payload else {
                    panic!("pose output")
                };
                pipeline.update_pose_age(pose, received_us, now_us);
                assert_eq!(pose.age_us, expected_age);
                let encoded = openut_bridge::encode(&packet).unwrap();
                let decoded = openut_bridge::decode(&encoded).unwrap();
                assert_eq!(
                    last_pose(std::slice::from_ref(&decoded)).age_us,
                    expected_age
                );
                assert_eq!(decoded, packet);
            }
        }
    }
}

#[test]
fn synthetic_recording_replays_default_disabled_and_invalid_velocity_settings_through_bridge() {
    let header = Header {
        tool: "synthetic velocity replay".into(),
        mode: Mode::Record,
        started_wall_ms: 0,
        device: Device {
            vid: 0,
            pid: 0,
            interface: 0,
            usage_page: 0,
            usage: 0,
        },
        server_running_at_start: false,
        anonymized: false,
    };
    let mut recording = RecordWriter::new(Vec::new(), &header).unwrap();
    for (sequence, status) in [18_u8, 18, 19, 18, 18].into_iter().enumerate() {
        let mut pose = [0_u8; 37];
        pose[0] = sequence as u8;
        pose[20..22].copy_from_slice(&0x3c00_u16.to_le_bytes()); // w = 1 in x,y,z,w order.
        for (index, half) in [0x3c00_u16, 0x4000, 0x4200].into_iter().enumerate() {
            pose[22 + index * 2..24 + index * 2].copy_from_slice(&half.to_le_bytes());
        }
        pose[36] = status;
        // Explicitly synthetic RF endpoint; no real device identifiers are used.
        let mut bytes = vec![0x28, 0xa0, 0, 0, 0xa0, 0, 0, 0, 1, 0x10, 1, 37];
        bytes.extend(pose);
        recording
            .write_record(&Record::Input(RawReport {
                mono_us: sequence as u64 * 8_000,
                wall_ms: 0,
                bytes,
            }))
            .unwrap();
    }
    let recording = recording.into_inner();
    let (default, warning) = RunConfig::read(None);
    assert_eq!(warning, None);
    for (config, enabled, prediction_ms) in [
        (default, true, 0),
        (
            RunConfig::parse("[bridge]\nsend_velocity = false\n").unwrap(),
            false,
            0,
        ),
        (
            RunConfig::parse("[bridge]\nsend_velocity = 'invalid'\n").unwrap(),
            true,
            0,
        ),
        (
            RunConfig::parse("[bridge]\nsend_velocity = true\nextra_prediction_ms = 10\n").unwrap(),
            true,
            10,
        ),
    ] {
        let mut replay = Replay::new(Cursor::new(&recording)).unwrap();
        let mut pipeline = Pipeline::new(
            NonZeroU32::new(17).unwrap(),
            0,
            config.axis_map,
            config.body_rotation,
        )
        .with_prediction(
            config.bridge.send_velocity,
            config.bridge.extra_prediction_ms,
        )
        .with_angular_velocity(config.bridge.angular_velocity);
        let mut poses = Vec::new();
        while let Some(step) = replay.read_step().unwrap() {
            if let Some(event) = step.event {
                let packets = pipeline.apply_event(step.mono_us, step.mono_us + 12, &event);
                for packet in packets {
                    let bytes = openut_bridge::encode(&packet).unwrap();
                    let packet = openut_bridge::decode(&bytes).unwrap();
                    if let Payload::Pose(pose) = packet.payload {
                        poses.push(pose);
                    }
                }
            }
        }
        assert_eq!(poses.len(), 5);
        for (pose, moving) in poses.into_iter().zip([false, true, false, false, true]) {
            assert_eq!(
                pose.velocity,
                if enabled && moving {
                    [1.0, 2.0, 3.0]
                } else {
                    [0.0; 3]
                }
            );
            assert_eq!(pose.angular_velocity, [0.0; 3]);
            assert_eq!(pose.age_us, prediction_ms * 1_000 + 12);
        }
        assert_eq!(pipeline.stats().zeroed_velocity_samples, 0);
    }
}
