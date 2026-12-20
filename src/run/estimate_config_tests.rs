//! Replay acceptance tests for the experimental estimator configuration.

use std::num::NonZeroU32;

use crate::config::{EstimateMode, RunConfig};
use crate::motion_record::{DeviceClass, Est, Vr, VrDevice};
use crate::run::pipeline::Pipeline;
use openut_bridge::{Payload, TrackingState};
use openut_dongle::{
    decode::{DongleEvent, PoseSample},
    record::TrackerLabel,
};
use openut_space::{AxisMap, BodyOrigin, BodyRotation, Calibration};

struct Trace {
    packets: Vec<Vec<u8>>,
    events: Vec<Est>,
    ready_before_reset: u64,
    ready_after_reset: u64,
    tracked_poses: usize,
    rotation_only_poses: usize,
}

// This replay deliberately uses only pre-LE12 APIs. The same helper can be run
// against the parent revision to compare every encoded outgoing packet byte.
fn replay(mut config: RunConfig) -> Trace {
    config.body_rotation = BodyRotation::IDENTITY;
    config.body_origin = BodyOrigin::Dongle;
    config.bridge.identify_wait_ms = 0;
    let mut pipeline = Pipeline::from_config(NonZeroU32::new(19).unwrap(), 0, config);
    pipeline.set_calibration(AxisMap::IDENTITY, Calibration::IDENTITY);
    let mut trace = Trace {
        packets: Vec::new(),
        events: Vec::new(),
        ready_before_reset: 0,
        ready_after_reset: 0,
        tracked_poses: 0,
        rotation_only_poses: 0,
    };
    for frame in 0..1_400_u64 {
        let at = 1_000_000 + frame * 100_000;
        if frame == 1_250 {
            trace.ready_before_reset = pipeline.estimate_counts().map_or(0, |v| v.ready_pairs);
            // Reapplying an identical calibration still starts a new epoch.
            pipeline.set_calibration(AxisMap::IDENTITY, Calibration::IDENTITY);
            trace.ready_after_reset = pipeline.estimate_counts().map_or(0, |v| v.ready_pairs);
        }
        pipeline.observe_vr_references(Vr {
            t: at,
            dev: vec![
                VrDevice::new(0, DeviceClass::Hmd, None, true, true, 200)
                    .with_pose([0.0, 1.7, -0.0], [1.0, 0.0, 0.0, 0.0]),
            ],
        });
        for device in 0..2_u8 {
            let phase = frame as f64 * 0.025 + f64::from(device) * 0.7;
            let angle = 0.65 * phase.sin();
            let status = match (device, frame) {
                (0, 1_100..1_140 | 1_350..1_370) => 4,
                (1, 1_140..1_150) => 3,
                (1, 1_200..1_204) => 0,
                _ => 2,
            };
            let sample = PoseSample {
                sequence: frame as u8,
                buttons_raw: 0,
                position_m: [
                    (0.2 * angle.sin() + f64::from(device) * 0.3) as f32,
                    (1.0 + 0.2 * angle.cos()) as f32,
                    -0.0,
                ],
                rotation_wxyz: [
                    (angle * 0.5).cos() as f32,
                    0.0,
                    0.0,
                    (angle * 0.5).sin() as f32,
                ],
                velocity_m_s: [-0.0, 0.01, 0.0],
                angular_velocity_rad_s: [0.0, 0.0, 0.1],
                unknown_34_35: [0; 2],
                tracking_status: status,
                tracking_flags: 0,
                extra: Vec::new(),
            };
            let received = at + u64::from(device) * 1_000;
            let event = DongleEvent::Pose {
                tracker: TrackerLabel(char::from(b'A' + device)),
                sample,
            };
            for packet in pipeline.apply_event(received, received + 31, &event) {
                // Encoding is the exact boundary the datagram sink receives.
                trace.packets.push(openut_bridge::encode(&packet).unwrap());
                if let Payload::Pose(pose) = packet.payload {
                    match pose.state {
                        TrackingState::Tracked => trace.tracked_poses += 1,
                        TrackingState::RotationOnly => trace.rotation_only_poses += 1,
                        TrackingState::Invalid => {}
                    }
                    pipeline.note_pose_delivered(&pose);
                }
            }
            pipeline.learn_estimate_after_send();
            trace.events.extend(pipeline.take_estimate_events());
        }
    }
    trace
}

fn parsed(text: &str) -> RunConfig {
    let (config, warning) = RunConfig::parse_with_warning(text).unwrap();
    assert_eq!(warning, None);
    config
}

#[test]
fn omitted_method_and_gate_preserve_the_encoded_default_replay() {
    let expected = replay(RunConfig::default());
    let directory = crate::paths::TestDirectory::new().unwrap();
    assert!(expected.packets.len() >= 2_800);
    assert!(expected.ready_before_reset > 0);
    assert_eq!(expected.ready_after_reset, 0);
    assert!(expected.tracked_poses > 2_000);
    assert!(expected.rotation_only_poses > 0);
    assert!(expected.events.iter().any(|e| e.event == "start"));
    assert!(expected.events.iter().any(|e| e.event == "recover"));
    assert!(
        expected
            .events
            .iter()
            .any(|e| { e.event == "reset" && e.reason.as_deref() == Some("calibration") })
    );
    for config in [
        RunConfig::read(None).0,
        RunConfig::read(Some(&directory.0.join("missing.toml"))).0,
        parsed(""),
        parsed("[estimate]\n"),
        parsed("[estimate]\nmethod='joint'\ngate='score'\n"),
    ] {
        let actual = replay(config);
        assert_eq!(actual.packets, expected.packets);
        assert_eq!(actual.events, expected.events);
    }
}

#[test]
fn hold_mode_ignores_every_experimental_method_and_gate_combination() {
    let expected = replay(parsed("[estimate]\nmode='hold'\n"));
    assert!(expected.events.is_empty());
    assert!(expected.rotation_only_poses > 0);
    for method in ["joint", "ridge"] {
        for gate in ["score", "turn"] {
            let config = parsed(&format!(
                "[estimate]\nmode='hold'\nmethod='{method}'\ngate='{gate}'\n"
            ));
            assert_eq!(config.estimate.mode, EstimateMode::Hold);
            let actual = replay(config);
            assert_eq!(actual.packets, expected.packets, "{method}/{gate}");
            assert!(actual.events.is_empty());
            assert_eq!(actual.ready_before_reset, 0);
        }
    }
}
