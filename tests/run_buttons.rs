use std::num::NonZeroU32;
use std::time::Duration;

use openut::run::pipeline::{Pipeline, TrackerButton};
use openut_bridge::{Payload, TrackingState};
use openut_dongle::decode::Decoder;
use openut_dongle::record::RawReport;
use openut_space::{AxisMap, BodyRotation};

fn pipeline() -> Pipeline {
    Pipeline::new(
        NonZeroU32::new(1).unwrap(),
        0,
        AxisMap::IDENTITY,
        BodyRotation::IDENTITY,
    )
}

fn report(at_us: u64, endpoint: u8, buttons: u8, status: u8) -> RawReport {
    let mut pose = [0; 37];
    pose[1] = buttons;
    pose[20..22].copy_from_slice(&0x3c00_u16.to_le_bytes());
    pose[36] = status;
    // These endpoints are synthetic. Only their final byte distinguishes the devices.
    let mut bytes = vec![0x28, 0xa0, 0, 0, 0xa0, 0, 0, 0, endpoint, 0x10, 1, 37];
    bytes.extend(pose);
    RawReport {
        mono_us: at_us,
        wall_ms: 0,
        bytes,
    }
}

#[test]
fn button_values_use_report_time_and_do_not_depend_on_calibration_pose_validity() {
    let mut pipeline = pipeline();
    let report = report(42_001, 1, 0x81, 0);
    let (packets, sample) = pipeline.report_with_sample(&report, 90_000);
    assert!(sample.is_none());
    assert!(packets.iter().any(|packet| {
        matches!(&packet.payload, Payload::Pose(pose) if pose.state == TrackingState::Invalid)
    }));
    assert_eq!(
        pipeline.take_tracker_button(),
        Some(TrackerButton {
            tracker: 0,
            at: Duration::from_micros(42_001),
            pressed: true,
        })
    );
    assert_eq!(pipeline.take_tracker_button(), None);
}

#[test]
fn battery_poses_between_a_press_and_release_do_not_emit_button_changes() {
    let mut pipeline = pipeline();
    pipeline.report(&report(1, 1, 0x81, 2), 1);
    assert!(pipeline.take_tracker_button().unwrap().pressed);
    for (at, battery) in [(2, 0), (3, 25), (4, 50)] {
        let (_, sample) = pipeline.report_with_sample(&report(at, 1, battery, 2), at);
        assert!(sample.is_some());
        assert_eq!(pipeline.take_tracker_button(), None);
    }
    pipeline.report(&report(5, 1, 0x80, 2), 5);
    assert_eq!(
        pipeline.take_tracker_button(),
        Some(TrackerButton {
            tracker: 0,
            at: Duration::from_micros(5),
            pressed: false,
        })
    );
}

#[test]
fn interleaved_and_predecoded_reports_keep_the_bridge_device_number() {
    let mut pipeline = pipeline();
    let mut decoder = Decoder::default();
    for (at, endpoint, buttons, tracker, pressed) in [
        (10, 1, 0x81, 0, true),
        (20, 2, 0x81, 1, true),
        (30, 1, 0x80, 0, false),
    ] {
        let report = report(at, endpoint, buttons, 2);
        let event = decoder.decode(&report.bytes);
        let packets = pipeline.apply_event(at, at + 100, &event);
        let button = pipeline.take_tracker_button().unwrap();
        assert_eq!(button.tracker, tracker);
        assert_eq!(button.pressed, pressed);
        assert_eq!(button.at, Duration::from_micros(at));
        assert!(packets.iter().any(|packet| {
            matches!(&packet.payload, Payload::Pose(pose) if u32::from(pose.device) == tracker)
        }));
    }
}

#[test]
fn later_non_button_input_cannot_repeat_an_unconsumed_button_value() {
    let mut pipeline = pipeline();
    pipeline.report(&report(1, 1, 0x81, 2), 1);
    pipeline.report(&report(2, 1, 50, 2), 2);
    assert_eq!(pipeline.take_tracker_button(), None);
    pipeline.report(&report(3, 1, 0x81, 2), 3);
    pipeline.advance_to(4);
    assert_eq!(pipeline.take_tracker_button(), None);
    pipeline.report(&report(5, 1, 0x81, 2), 5);
    let malformed = RawReport {
        mono_us: 6,
        wall_ms: 0,
        bytes: Vec::new(),
    };
    pipeline.report(&malformed, 6);
    assert_eq!(pipeline.take_tracker_button(), None);
}
