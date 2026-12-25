use std::io::Cursor;
use std::num::NonZeroU32;

use openut::config::{AngularVelocity, RunConfig};
use openut::run::pipeline::Pipeline;
use openut_bridge::{Payload, Pose, TrackingState};
use openut_dongle::decode::{DongleEvent, PoseSample};
use openut_dongle::record::{Device, Header, Mode, RawReport, Record, RecordWriter, TrackerLabel};
use openut_dongle::replay::Replay;
use openut_space::{AxisMap, BodyRotation, Calibration, Vec3};

fn pipeline(mode: AngularVelocity) -> Pipeline {
    Pipeline::new(
        NonZeroU32::new(17).unwrap(),
        0,
        AxisMap::IDENTITY,
        BodyRotation::IDENTITY,
    )
    .with_angular_velocity(mode)
}

fn configured_pipeline(config: RunConfig) -> Pipeline {
    Pipeline::from_config(NonZeroU32::new(17).unwrap(), 0, config)
}

fn sample(status: i8, angular_velocity: [f32; 3]) -> PoseSample {
    PoseSample {
        sequence: 0,
        buttons_raw: 0,
        position_m: [1.0, 2.0, 3.0],
        rotation_wxyz: [1.0, 0.0, 0.0, 0.0],
        velocity_m_s: [1.0, 2.0, 3.0],
        angular_velocity_rad_s: angular_velocity,
        unknown_34_35: [0; 2],
        tracking_status: status,
        tracking_flags: 0,
        extra: Vec::new(),
    }
}

fn apply(pipeline: &mut Pipeline, at: u64, tracker: char, sample: PoseSample) -> Pose {
    let packets = pipeline.apply_event(
        at,
        at,
        &DongleEvent::Pose {
            tracker: TrackerLabel(tracker),
            sample,
        },
    );
    let Payload::Pose(pose) = &packets.last().expect("pose output").payload else {
        panic!("pose output")
    };
    *pose
}

fn close(actual: [f32; 3], expected: [f32; 3]) {
    for (actual, expected) in actual.into_iter().zip(expected) {
        assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
    }
}

#[test]
fn body_velocity_uses_current_raw_orientation_mapping_and_yaw_without_scale_or_body_offset() {
    for body in [BodyRotation::IDENTITY, "+z+y-x".parse().unwrap()] {
        let mut pipeline = Pipeline::new(
            NonZeroU32::new(17).unwrap(),
            0,
            "-z+x+y".parse().unwrap(),
            body,
        )
        .with_angular_velocity(AngularVelocity::Body);
        for (at, scale) in [1.05, 7.0].into_iter().enumerate() {
            pipeline.set_calibration(
                "+x+z+y".parse().unwrap(),
                Calibration::new(30_f64.to_radians(), Vec3::new(1.0, 2.0, 3.0), scale),
            );
            let mut sample = sample(2, [1.0, 2.0, 3.0]);
            // This raw rotation cycles x -> y -> z -> x; the body offset is separate.
            sample.rotation_wxyz = [0.5; 4];
            let pose = apply(&mut pipeline, at as u64 + 1, 'A', sample);
            close(pose.angular_velocity, [-3.098_076, -2.0, 0.633_974_6]);
            assert_eq!(
                pose.velocity, [0.0; 3],
                "angular opt-in does not enable linear prediction"
            );
        }
        assert_eq!(pipeline.stats().zeroed_angular_velocity_samples, 0);
    }
    let mut fallback = Pipeline::new(
        NonZeroU32::new(17).unwrap(),
        0,
        "-z+x+y".parse().unwrap(),
        BodyRotation::IDENTITY,
    )
    .with_angular_velocity(AngularVelocity::Body);
    close(
        apply(&mut fallback, 1, 'A', sample(2, [1.0, 2.0, 3.0])).angular_velocity,
        [3.0, -1.0, -2.0],
    );
}

#[test]
fn body_velocity_is_sent_on_first_tracking_and_current_orientation_only_but_never_invalid() {
    let mut pipeline = pipeline(AngularVelocity::Body);
    assert_eq!(
        apply(&mut pipeline, 1, 'B', sample(3, [1.0, 2.0, 3.0])).angular_velocity,
        [0.0; 3],
        "rotation-only without a tracked position is invalid",
    );
    // State 3 continues from the orientation that state 4 passed on.
    for (index, status) in [2, 4, 3, 4, 0, 2].into_iter().enumerate() {
        let mut input = sample(status, [1.0, 2.0, 3.0]);
        if matches!(status, 3 | 4) {
            input.rotation_wxyz = [0.5; 4];
            input.position_m = [f32::NAN; 3];
        }
        let pose = apply(&mut pipeline, index as u64 + 2, 'A', input);
        let (state, angular) = match status {
            2 => (TrackingState::Tracked, [1.0, 2.0, 3.0]),
            3 | 4 => (TrackingState::RotationOnly, [3.0, 1.0, 2.0]),
            _ => (TrackingState::Invalid, [0.0; 3]),
        };
        assert_eq!(pose.state, state);
        close(pose.angular_velocity, angular);
        assert_eq!(pose.velocity, [0.0; 3]);
    }
    let mut invalid = sample(2, [1.0; 3]);
    invalid.rotation_wxyz = [0.0; 4];
    let pose = apply(&mut pipeline, 10, 'A', invalid);
    assert_eq!(pose.state, TrackingState::Invalid);
    assert_eq!(pose.angular_velocity, [0.0; 3]);
    assert_eq!(pipeline.stats().invalid_pose_samples, 1);
    assert_eq!(pipeline.stats().zeroed_angular_velocity_samples, 0);
}

#[test]
fn angular_safety_checks_count_only_eligible_nonfinite_or_over_twenty_vectors() {
    let mut pipeline = configured_pipeline(RunConfig::read(None).0);
    for (index, angular) in [
        [f32::NAN, 0.0, 0.0],
        [f32::INFINITY, 0.0, 0.0],
        [f32::NEG_INFINITY, 0.0, 0.0],
        [20.01, 0.0, 0.0],
        [15.0, 15.0, 0.0],
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            apply(&mut pipeline, index as u64 + 1, 'A', sample(2, angular)).angular_velocity,
            [0.0; 3],
        );
    }
    assert_eq!(pipeline.stats().zeroed_angular_velocity_samples, 5);
    pipeline.set_calibration(
        AxisMap::IDENTITY,
        Calibration::new(0.0, Vec3::new(1.0, 2.0, 3.0), 7.0),
    );
    assert_eq!(
        apply(&mut pipeline, 6, 'A', sample(2, [20.0, 0.0, 0.0])).angular_velocity,
        [20.0, 0.0, 0.0],
        "the limit is inclusive and calibration scale does not affect angular speed",
    );
    assert_eq!(
        apply(&mut pipeline, 7, 'A', sample(3, [0.0; 3])).angular_velocity,
        [0.0; 3],
    );
    apply(&mut pipeline, 8, 'B', sample(4, [f32::NAN; 3]));
    apply(&mut pipeline, 9, 'A', sample(0, [f32::NAN; 3]));
    assert_eq!(pipeline.stats().zeroed_angular_velocity_samples, 5);
}

#[test]
fn twenty_rad_per_second_survives_rotation_and_reflection_roundoff() {
    let mut pipeline = pipeline(AngularVelocity::Body);
    pipeline.set_calibration(
        "+x+z+y".parse().unwrap(),
        Calibration::new(30_f64.to_radians(), Vec3::new(1.0, 2.0, 3.0), 7.0),
    );
    let mut at = 0;
    for rotation in [
        [0.1, 0.2, 0.3, 0.4],
        [1.0, 0.2, 0.3, 0.4],
        [0.7, 0.2, 0.3, 0.6],
        [0.5; 4],
    ] {
        for angular in [[20.0, 0.0, 0.0], [0.0, 20.0, 0.0], [0.0, 0.0, 20.0]] {
            at += 1;
            let mut input = sample(2, angular);
            input.rotation_wxyz = rotation;
            let pose = apply(&mut pipeline, at, 'A', input);
            let [x, y, z] = pose.angular_velocity.map(f64::from);
            assert!(
                (Vec3::new(x, y, z).norm() - 20.0).abs() < 1e-5,
                "an exact input limit must not be rejected: rotation={rotation:?}, angular={angular:?}",
            );
        }
    }
    assert_eq!(pipeline.stats().zeroed_angular_velocity_samples, 0);
}

#[test]
fn bare_pipeline_and_explicit_off_modes_leave_angular_output_and_rejection_counts_zero() {
    for mut pipeline in [
        Pipeline::new(
            NonZeroU32::new(17).unwrap(),
            0,
            AxisMap::IDENTITY,
            BodyRotation::IDENTITY,
        ),
        configured_pipeline(RunConfig::parse("[bridge]\nangular_velocity = 'off'\n").unwrap()),
    ] {
        for (index, status) in [2, 3, 4, 0].into_iter().enumerate() {
            let pose = apply(
                &mut pipeline,
                index as u64 + 1,
                'A',
                sample(status, [f32::NAN; 3]),
            );
            assert_eq!(pose.angular_velocity, [0.0; 3]);
            assert_eq!(pose.velocity, [0.0; 3]);
        }
        assert_eq!(pipeline.stats().zeroed_angular_velocity_samples, 0);
    }
}

#[test]
fn synthetic_recording_replays_default_and_explicit_angular_modes_through_bridge_encoding() {
    let header = Header {
        tool: "synthetic body angular replay".into(),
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
    for (sequence, status) in [18_u8, 18, 19, 20, 0, 18].into_iter().enumerate() {
        let mut pose = [0_u8; 37];
        pose[0] = sequence as u8;
        for index in 0..4 {
            pose[14 + index * 2..16 + index * 2].copy_from_slice(&0x3800_u16.to_le_bytes());
        }
        for (index, half) in [0x3c00_u16, 0x4000, 0x4200].into_iter().enumerate() {
            pose[22 + index * 2..24 + index * 2].copy_from_slice(&half.to_le_bytes());
            pose[28 + index * 2..30 + index * 2].copy_from_slice(&half.to_le_bytes());
        }
        pose[36] = status;
        // Explicitly synthetic endpoint bytes; no real device identifiers are used.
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
    for (config, mode, prediction_ms) in [
        (RunConfig::read(None).0, AngularVelocity::Local, 0),
        (
            RunConfig::parse("[bridge]\nport = 27316\n").unwrap(),
            AngularVelocity::Local,
            0,
        ),
        (
            RunConfig::parse("[bridge]\nangular_velocity = 'local'\n").unwrap(),
            AngularVelocity::Local,
            0,
        ),
        (
            RunConfig::parse("[bridge]\nangular_velocity = 'body'\n").unwrap(),
            AngularVelocity::Body,
            0,
        ),
        (
            RunConfig::parse("[bridge]\nangular_velocity = 'off'\n").unwrap(),
            AngularVelocity::Off,
            0,
        ),
        (
            RunConfig::parse("[bridge]\nangular_velocity = 'invalid'\n").unwrap(),
            AngularVelocity::Local,
            0,
        ),
        (
            RunConfig::parse("[bridge]\nangular_velocity = 'body'\nextra_prediction_ms = 10\n")
                .unwrap(),
            AngularVelocity::Body,
            10,
        ),
        (
            RunConfig::parse("[bridge]\nangular_velocity = 'local'\nextra_prediction_ms = 10\n")
                .unwrap(),
            AngularVelocity::Local,
            10,
        ),
        (
            RunConfig::parse("[bridge]\nangular_velocity = 'off'\nextra_prediction_ms = 10\n")
                .unwrap(),
            AngularVelocity::Off,
            10,
        ),
    ] {
        assert_eq!(config.bridge.angular_velocity, mode);
        assert!(config.bridge.send_velocity);
        assert_eq!(config.bridge.extra_prediction_ms, prediction_ms);
        let mut replay = Replay::new(Cursor::new(&recording)).unwrap();
        let mut pipeline = configured_pipeline(config);
        let mut poses = Vec::new();
        while let Some(step) = replay.read_step().unwrap() {
            if let Some(event) = step.event {
                for packet in pipeline.apply_event(step.mono_us, step.mono_us + 12, &event) {
                    let encoded = openut_bridge::encode(&packet).unwrap();
                    let decoded = openut_bridge::decode(&encoded).unwrap();
                    if let Payload::Pose(pose) = decoded.payload {
                        poses.push(pose);
                    }
                }
            }
        }
        assert_eq!(poses.len(), 6);
        for (index, pose) in poses.into_iter().enumerate() {
            assert_eq!(pose.age_us, u32::from(prediction_ms) * 1_000 + 12);
            close(
                pose.velocity,
                if index == 1 {
                    // R*origin=(0.0155,-0.017,0.0095), world omega=(3,1,2).
                    // Add their cross product to the received linear velocity.
                    [1.0435, 2.0025, 2.9335]
                } else {
                    [0.0; 3]
                },
            );
            assert_eq!(
                pose.angular_velocity,
                if index == 4 {
                    [0.0; 3]
                } else {
                    // The raw rotation cycles x -> y -> z -> x. The Hub body
                    // rotation flips device-local y/z; world omega is unchanged.
                    match mode {
                        AngularVelocity::Body => [3.0, 1.0, 2.0],
                        AngularVelocity::Local => [1.0, -2.0, -3.0],
                        AngularVelocity::Off => [0.0; 3],
                    }
                }
            );
        }
        assert_eq!(pipeline.stats().zeroed_angular_velocity_samples, 0);
    }
}
