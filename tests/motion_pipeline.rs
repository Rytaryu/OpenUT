use std::num::NonZeroU32;

use openut::motion_record::{BodyOrigin as WireOrigin, SpaceCause};
use openut::run::pipeline::Pipeline;
use openut_bridge::Payload;
use openut_dongle::decode::{DongleEvent, PoseSample};
use openut_dongle::record::{RawReport, TrackerLabel};
use openut_space::{AxisMap, BodyOrigin, BodyRotation, Calibration, Vec3};

fn pipeline() -> Pipeline {
    Pipeline::new(
        NonZeroU32::MIN,
        0,
        AxisMap::IDENTITY,
        BodyRotation::IDENTITY,
    )
    .with_identify_wait_ms(0)
    .with_body_origin(BodyOrigin::ViveHub)
}

fn sample(state: i8, seq: u8) -> DongleEvent {
    DongleEvent::Pose {
        tracker: TrackerLabel('A'),
        sample: PoseSample {
            sequence: seq,
            tracking_status: state,
            tracking_flags: 0x90,
            position_m: [1.234567, -7.654321, 0.1],
            rotation_wxyz: [1.0, 0.0, 0.0, 0.0],
            velocity_m_s: [0.1, 0.0, 0.0],
            angular_velocity_rad_s: [0.0, 0.1, 0.0],
            unknown_34_35: [0x34, 0x12],
            buttons_raw: 0,
            extra: vec![0x91, 0x92],
        },
    }
}

#[test]
fn motion_collection_preserves_every_bridge_packet_and_all_raw_tracking_states() {
    let mut enabled = pipeline();
    let mut disabled = pipeline();
    enabled.enable_motion_recording();
    for (i, state) in [2, 4, 3, 2, 1, 0, -1, 15, 2].into_iter().enumerate() {
        let at = 20_000 + i as u64 * 8_000;
        let event = sample(state, i as u8);
        if i == 3 {
            let calibration = Calibration::new(0.37, Vec3::new(0.21, 0.33, -0.45), 1.02);
            enabled.set_calibration(AxisMap::IDENTITY, calibration);
            disabled.set_calibration(AxisMap::IDENTITY, calibration);
        }
        let a = enabled.apply_event(at, at + 500, &event);
        let b = disabled.apply_event(at, at + 500, &event);
        assert_eq!(a.len(), b.len());
        for (a, b) in a.iter().zip(&b) {
            assert_eq!(
                openut_bridge::encode(a).unwrap(),
                openut_bridge::encode(b).unwrap()
            );
        }
        assert!(disabled.take_motion_pose().is_none());
        let row = enabled.take_motion_pose().unwrap();
        assert_eq!(row.t, at);
        assert_eq!(row.slot, 'A');
        assert_eq!(row.seq, i as u8);
        assert_eq!(row.st, state);
        assert_eq!(row.fl, 0x90);
        assert_eq!(row.tt, 0x1234);
        assert_eq!(row.p, Some([1.234567, -7.654321, 0.1]));
        assert!(
            row.out.is_none(),
            "only the actual bridge call can fill output"
        );
        let routed = a.iter().find_map(|packet| match &packet.payload {
            Payload::Pose(pose) => Some(pose.device),
            _ => None,
        });
        assert_eq!(row.dev, routed);
        assert!(enabled.take_motion_pose().is_none());
    }
    enabled.advance_to(200_000);
    assert!(enabled.take_motion_pose().is_none());
}

#[test]
fn identification_wait_retains_raw_pose_with_no_device_or_output() {
    let mut p = pipeline().with_identify_wait_ms(10_000);
    p.enable_motion_recording();
    p.apply_event(
        10_000,
        10_000,
        &DongleEvent::Pair {
            tracker: TrackerLabel('A'),
            unpaired: false,
        },
    );
    let packets = p.apply_event(12_345, 12_555, &sample(2, 7));
    assert!(
        !packets
            .iter()
            .any(|p| matches!(p.payload, Payload::Pose(_)))
    );
    let row = p.take_motion_pose().unwrap();
    assert_eq!(row.t, 12_345);
    assert!(row.dev.is_none());
    assert!(row.out.is_none());
    assert_eq!(row.seq, 7);
}

#[test]
fn motion_transform_snapshots_keep_exact_values_and_change_causes_without_identity() {
    let mut p = pipeline();
    p.enable_motion_recording();
    let initial = p.motion_space(0, SpaceCause::Start);
    assert!(initial.calibration.is_none());
    assert_eq!(initial.body_origin, WireOrigin::ViveHub);
    assert_eq!(initial.origin_offset, [-0.017, 0.0095, 0.0155]);
    let calibration = Calibration::new(0.123456789012345, Vec3::new(-0.21, 0.31, 0.41), 1.03456789);
    let axis = "+x-z+y".parse().unwrap();
    p.set_calibration(axis, calibration);
    let row = p.take_motion_space(30).unwrap();
    assert_eq!(row.t, 30);
    assert_eq!(row.cause, SpaceCause::Calibration);
    assert_eq!(row.axis_map, "+x-z+y");
    assert_eq!(row.calibration, Some(calibration.into()));
    p.set_calibration(axis, calibration);
    assert!(p.take_motion_space(31).is_none());
    p.mark_motion_space_change();
    p.set_recorded_calibration(AxisMap::IDENTITY, None);
    let changed = p.take_motion_space(40).unwrap();
    assert_eq!(changed.cause, SpaceCause::SpaceChange);
    assert!(changed.calibration.is_none());
    p.set_calibration(AxisMap::IDENTITY, Calibration::IDENTITY);
    assert!(p.take_motion_space(41).unwrap().calibration.is_some());
    p.set_calibration(
        AxisMap::IDENTITY,
        Calibration::new(-0.0, Vec3::new(-0.0, 0.0, 0.0), 1.0),
    );
    let signed = p.take_motion_space(42).unwrap().calibration.unwrap();
    assert_eq!(signed.yaw_rad.to_bits(), (-0.0f64).to_bits());
    assert_eq!(signed.translation[0].to_bits(), (-0.0f64).to_bits());
    let encoded = serde_json::to_string(&changed).unwrap();
    assert!(!encoded.contains("fingerprint"));
    assert!(!encoded.contains("universe_hash"));
}

#[test]
fn motion_rows_retain_invalid_raw_fields_as_null_without_changing_rejection() {
    let mut p = pipeline();
    p.enable_motion_recording();
    let mut event = sample(2, 1);
    let DongleEvent::Pose { sample, .. } = &mut event else {
        unreachable!()
    };
    sample.position_m[1] = f32::NAN;
    sample.angular_velocity_rad_s[0] = f32::INFINITY;
    let packets = p.apply_event(55, 66, &event);
    let row = p.take_motion_pose().unwrap();
    assert!(row.p.is_none());
    assert!(row.w.is_none());
    assert!(row.q.is_some());
    assert!(packets.iter().any(|p| matches!(&p.payload, Payload::Pose(pose) if pose.state == openut_bridge::TrackingState::Invalid)));
}

fn raw_report(endpoint: u8, at: u64, seq: u8) -> RawReport {
    let mut value = [0u8; 37];
    value[0] = seq;
    for (chunk, number) in value[2..14]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip([0.1f32, 0.2, 0.3])
    {
        chunk.copy_from_slice(&number.to_le_bytes());
    }
    value[14..16].copy_from_slice(&0x3c00u16.to_le_bytes());
    value[36] = 2;
    let mut bytes = vec![0x28, 0xa0, 0, 0, 0xa0, 0, 0, 0, endpoint, 0x10, 1, 37];
    bytes.extend(value);
    RawReport {
        mono_us: at,
        wall_ms: 1_700_000_000_000,
        bytes,
    }
}

#[test]
fn stopped_drain_preserves_live_endpoint_labels_without_routing_extra_packets() {
    let mut p = pipeline();
    p.enable_motion_recording();
    p.report(&raw_report(1, 100, 1), 100);
    let first = p.take_motion_pose().unwrap();
    p.report(&raw_report(2, 200, 2), 200);
    let second = p.take_motion_pose().unwrap();
    assert_ne!(first.slot, second.slot);
    let stats = p.stats();
    let row = p.unrouted_motion_report(&raw_report(2, 300, 3)).unwrap();
    assert_eq!(row.slot, second.slot);
    assert_eq!(row.t, 300);
    assert_eq!(row.seq, 3);
    assert!(row.dev.is_none());
    assert!(row.out.is_none());
    assert_eq!(p.stats(), stats);
}
