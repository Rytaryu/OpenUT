use std::num::NonZeroU32;

use openut_bridge::{Payload, TrackingState};
use openut_dongle::decode::{DongleEvent, PoseSample};
use openut_dongle::record::TrackerLabel;
use openut_space::{AxisMap, BodyOrigin, BodyRotation, Calibration, Vec3};

use super::{Row, header, mr, q32, replay};
use crate::run::pipeline::Pipeline;

fn pipeline() -> Pipeline {
    Pipeline::new(
        NonZeroU32::MIN,
        0,
        AxisMap::IDENTITY,
        BodyRotation::IDENTITY,
    )
    .with_identify_wait_ms(0)
    .with_prediction(true, 0)
}

fn replay_context(pipeline: &mut Pipeline) -> (replay::Context, mr::Space) {
    pipeline.enable_motion_recording();
    let space = pipeline.motion_space(0, mr::SpaceCause::Start);
    let Row::Header(mut header) = header() else {
        unreachable!()
    };
    header.settings.send_velocity = true;
    let mut context = replay::Context::default();
    context.observe_row(&Row::Header(header));
    (context, space)
}

fn compare_sample(
    pipeline: &mut Pipeline,
    context: &mut replay::Context,
    space: &mr::Space,
    sequence: u8,
    velocity: [f32; 3],
    angular: [f32; 3],
) -> ([f32; 3], [f32; 3]) {
    let at = u64::from(sequence) * 8_000;
    let event = DongleEvent::Pose {
        tracker: TrackerLabel('A'),
        sample: PoseSample {
            sequence,
            tracking_status: 2,
            tracking_flags: 0,
            position_m: [1.234567, -0.234567, 0.345678],
            rotation_wxyz: q32(openut_space::Quat::yaw(0.65)),
            velocity_m_s: velocity,
            angular_velocity_rad_s: angular,
            unknown_34_35: [0; 2],
            buttons_raw: 0,
            extra: Vec::new(),
        },
    };
    let packets = pipeline.apply_event(at, at, &event);
    let output = packets
        .iter()
        .find_map(|packet| match &packet.payload {
            Payload::Pose(pose) => Some(pose),
            _ => None,
        })
        .unwrap();
    let recorded = pipeline.take_motion_pose().unwrap();
    let converted = context.convert(&recorded, Some(space), false).unwrap();
    assert_eq!(output.state, TrackingState::Tracked);
    assert_eq!(converted.sample.state, 0);
    assert_eq!(converted.sample.dev, u32::from(output.device));
    assert_eq!(
        converted.sample.position,
        Vec3::new(
            f64::from(output.position[0]),
            f64::from(output.position[1]),
            f64::from(output.position[2]),
        ),
    );
    assert_eq!(
        [
            converted.sample.rotation.w,
            converted.sample.rotation.x,
            converted.sample.rotation.y,
            converted.sample.rotation.z,
        ],
        output.rotation.map(f64::from),
    );
    let velocity = converted.sample.velocity;
    // Compare the evaluator's f64 input with the actual f32 bridge output.
    // Casting the evaluator back to f32 would hide missing quantization.
    assert_eq!(velocity.x, f64::from(velocity.x as f32));
    assert_eq!(velocity.y, f64::from(velocity.y as f32));
    assert_eq!(velocity.z, f64::from(velocity.z as f32));
    (
        output.velocity,
        [velocity.x as f32, velocity.y as f32, velocity.z as f32],
    )
}

#[test]
fn replay_velocity_matches_runtime_at_the_linear_speed_boundary() {
    let mut pipeline = pipeline();
    let (mut context, space) = replay_context(&mut pipeline);
    let just_above_ten = f32::from_bits(10.0_f32.to_bits() + 1);
    let cases = [
        ([0.0; 3], [0.0; 3]),
        ([10.0, 0.0, 0.0], [10.0, 0.0, 0.0]),
        ([just_above_ten, 0.0, 0.0], [0.0; 3]),
        ([10.01, 0.0, 0.0], [0.0; 3]),
        ([12.0, 0.0, 0.0], [0.0; 3]),
        ([20.01, 0.0, 0.0], [0.0; 3]),
        ([-10.0, 0.0, 0.0], [-10.0, 0.0, 0.0]),
        ([-12.0, 0.0, 0.0], [0.0; 3]),
        ([6.0, 8.0, 0.0], [6.0, 8.0, 0.0]),
        ([6.0, 8.01, 0.0], [0.0; 3]),
    ];
    let mut mismatches = Vec::new();
    for (sequence, (raw, expected)) in cases.into_iter().enumerate() {
        let (runtime, replayed) = compare_sample(
            &mut pipeline,
            &mut context,
            &space,
            sequence as u8,
            raw,
            [0.0; 3],
        );
        assert_eq!(runtime, expected, "raw velocity {raw:?}");
        if replayed != runtime {
            mismatches.push((raw, runtime, replayed));
        }
    }
    assert!(
        mismatches.is_empty(),
        "(raw, runtime, replay) velocity mismatches: {mismatches:?}"
    );
}

#[test]
fn replay_velocity_matches_scaled_runtime_with_axis_body_and_origin_transforms() {
    let axis = "+z+x+y".parse().unwrap();
    let mut pipeline = Pipeline::new(NonZeroU32::MIN, 0, axis, "+x-y-z".parse().unwrap())
        .with_identify_wait_ms(0)
        .with_prediction(true, 0)
        .with_body_origin(BodyOrigin::ViveHub);
    pipeline.set_calibration(
        axis,
        Calibration::new(0.37, Vec3::new(0.21, 0.33, -0.45), 2.0),
    );
    let (mut context, space) = replay_context(&mut pipeline);
    let mut mismatches = Vec::new();
    for (sequence, raw) in [[0.0; 3], [0.0; 3], [4.5, 0.0, 0.0], [6.0, 0.0, 0.0]]
        .into_iter()
        .enumerate()
    {
        let (runtime, replayed) = compare_sample(
            &mut pipeline,
            &mut context,
            &space,
            sequence as u8,
            raw,
            [0.3, -0.4, 0.2],
        );
        match sequence {
            0 | 3 => assert_eq!(runtime, [0.0; 3]),
            // Angular output is off, but the physical origin still contributes
            // linear velocity after the initial tracked sample.
            1 | 2 => assert_ne!(runtime, [0.0; 3]),
            _ => unreachable!(),
        }
        if replayed != runtime {
            mismatches.push((raw, runtime, replayed));
        }
    }
    assert!(
        mismatches.is_empty(),
        "(raw, runtime, replay) transformed velocity mismatches: {mismatches:?}"
    );
}
