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
use openut_space::{AxisMap, BodyOrigin, BodyRotation, Calibration, Pose, Quat, Vec3};

struct Trace {
    packets: Vec<Vec<u8>>,
    events: Vec<Est>,
    ready_before_reset: u64,
    ready_after_reset: u64,
    tracked_poses: usize,
    rotation_only_poses: usize,
    /// Packet index and received orientation of every report in state 3.
    state_three: Vec<(usize, [f32; 4])>,
    /// Device, frame, and what was sent for it.
    poses: Vec<(u8, u64, openut_bridge::Pose)>,
}

// This replay deliberately uses only pre-LE12 APIs. The same helper can be run
// against the parent revision to compare every encoded outgoing packet byte.
fn replay(config: RunConfig) -> Trace {
    replay_moved(config, |_, _| None)
}

/// `moved` is how far a device's position is off along x in a frame.
fn replay_moved(mut config: RunConfig, moved: fn(u8, u64) -> Option<f32>) -> Trace {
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
        state_three: Vec::new(),
        poses: Vec::new(),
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
            let mut sample = PoseSample {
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
            if let Some(moved) = moved(device, frame) {
                sample.position_m[0] += moved;
            }
            let rotation = sample.rotation_wxyz;
            let received = at + u64::from(device) * 1_000;
            let event = DongleEvent::Pose {
                tracker: TrackerLabel(char::from(b'A' + device)),
                sample,
            };
            for packet in pipeline.apply_event(received, received + 31, &event) {
                // Encoding is the exact boundary the datagram sink receives.
                trace.packets.push(openut_bridge::encode(&packet).unwrap());
                if let Payload::Pose(pose) = packet.payload {
                    trace.poses.push((device, frame, pose));
                    if status == 3 {
                        trace.state_three.push((trace.packets.len() - 1, rotation));
                    }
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

/// The packets with the received orientation in state 3, as sent before HO-1.
/// Every other byte is the one that went out.
fn with_received_state_three(trace: &Trace) -> Vec<Vec<u8>> {
    let mut packets = trace.packets.clone();
    for &(index, rotation) in &trace.state_three {
        let mut packet = openut_bridge::decode(&packets[index]).unwrap();
        let Payload::Pose(pose) = &mut packet.payload else {
            panic!("a state 3 report sends a pose");
        };
        let [w, x, y, z] = rotation.map(f64::from);
        let received = Quat::new(w, x, y, z).normalized().unwrap();
        // The transforms that `replay` configures.
        let sent = Calibration::IDENTITY.apply(Pose {
            position: Vec3::ZERO,
            rotation: BodyRotation::IDENTITY
                .apply_rotation(AxisMap::IDENTITY.apply_rotation(received)),
        });
        let Quat { w, x, y, z } = sent.rotation;
        pose.rotation = [w, x, y, z].map(|value| value as f32);
        packets[index] = openut_bridge::encode(&packet).unwrap();
    }
    packets
}

fn parsed(text: &str) -> RunConfig {
    let (config, warning) = RunConfig::parse_with_warning(text).unwrap();
    assert_eq!(warning, None);
    config
}

#[test]
fn omitted_method_and_gate_match_the_explicit_ridge_turn_replay() {
    let expected = replay(parsed("[estimate]\nmethod='ridge'\ngate='turn'\n"));
    let directory = crate::paths::TestDirectory::new().unwrap();
    assert!(expected.packets.len() >= 2_800);
    assert!(expected.ready_before_reset > 0);
    assert_eq!(expected.ready_after_reset, 0);
    assert!(expected.tracked_poses > 2_000);
    assert!(expected.rotation_only_poses > 0);
    assert!(
        expected
            .events
            .iter()
            .any(|e| e.event == "hold" && e.reason.as_deref() == Some("still"))
    );
    assert!(expected.events.iter().any(|e| e.event == "resume"));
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
        parsed("[estimate]\nmethod='ridge'\ngate='turn'\n"),
    ] {
        let actual = replay(config);
        assert_eq!(actual.packets, expected.packets);
        assert_eq!(actual.events, expected.events);
    }
}

// Captured from unchanged main e81751c before LE-20. This uses exactly the same
// synthetic input loop and encoded datagram boundary as the new-default replay.
#[test]
fn explicit_joint_score_preserves_the_pre_le20_encoded_wire() {
    let trace = replay(parsed("[estimate]\nmethod='joint'\ngate='score'\n"));
    let expected = replay(RunConfig {
        estimate: crate::config::EstimateSettings {
            mode: crate::config::EstimateMode::Estimate,
            report: crate::config::EstimateReport::Tracked,
            runaway: false,
            method: crate::config::EstimateMethod::Joint,
            gate: crate::config::EstimateGate::Score,
            history: true,
            turn_torso_deg: 5,
            turn_foot_deg: 10,
            turn_undecided_deg: 10,
        },
        ..RunConfig::default()
    });
    assert_eq!(trace.packets, expected.packets);
    assert_eq!(trace.events, expected.events);
    assert!(trace.ready_before_reset > 0);
    assert_eq!(trace.ready_after_reset, 0);
    for event in ["start", "hold", "recover"] {
        assert!(
            trace.events.iter().any(|item| item.event == event),
            "{event}"
        );
    }
    assert!(
        trace.events.iter().any(|event| {
            event.event == "reset" && event.reason.as_deref() == Some("calibration")
        })
    );

    // HO-1 changed the orientation of these ten poses. The baseline is older,
    // so it is compared with the received orientations put back.
    assert_eq!(trace.state_three.len(), 10);
    let packets = with_received_state_three(&trace);
    assert_ne!(packets, trace.packets);
    // The actual old/new raw bytes, framing, lengths and events are also
    // compared outside the test; the fixed hashes retain that known baseline.
    // std floating-point trigonometry is platform-dependent. Keep its captured
    // byte golden on Linux, while every platform checks the semantic coverage.
    #[cfg(target_os = "linux")]
    {
        use sha2::{Digest, Sha256};
        assert_eq!(trace.packets.len(), 2_941);
        assert_eq!(trace.packets.iter().map(Vec::len).sum::<usize>(), 214_655);
        assert_eq!(trace.tracked_poses, 2_766);
        assert_eq!(trace.rotation_only_poses, 30);
        let mut raw = Sha256::new();
        let mut framed = Sha256::new();
        for packet in &packets {
            raw.update(packet);
            framed.update((packet.len() as u32).to_le_bytes());
            framed.update(packet);
        }
        assert_eq!(
            raw.finalize()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>(),
            "7a556a280de9292e43d550fdcd7c2d97b7c5f6a56636ebe1f1ae56708d1a1881"
        );
        assert_eq!(
            framed
                .finalize()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>(),
            "1d22e463104c04599755c408031d9e3561a63d8be00e3e9282a4cf99cfdda26e"
        );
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

const RUNAWAY: std::ops::Range<u64> = 900..960;
const RUNAWAY_INTO_LOSS: std::ops::Range<u64> = 1_060..1_100;

/// Both devices run away at 1 m/s while tracked: the second one comes back by
/// itself, and the first one is lost where it ended.
fn runaways(device: u8, frame: u64) -> Option<f32> {
    let from = match device {
        0 => RUNAWAY_INTO_LOSS,
        _ => RUNAWAY,
    };
    from.contains(&frame)
        .then(|| (frame - from.start) as f32 * 0.1)
}

/// The farthest position sent from the HMD of `replay` in these frames.
fn farthest_m(trace: &Trace, device: u8, frames: std::ops::Range<u64>) -> f32 {
    trace
        .poses
        .iter()
        .filter(|(sent, frame, _)| *sent == device && frames.contains(frame))
        .map(|(_, _, pose)| {
            let [x, y, z] = pose.position;
            (x * x + (y - 1.7).powi(2) + z * z).sqrt()
        })
        .fold(0.0, f32::max)
}

#[test]
fn a_file_without_runaway_keeps_a_runaway_near_the_body() {
    let expected = replay_moved(parsed("[estimate]\nrunaway=true\n"), runaways);
    let directory = crate::paths::TestDirectory::new().unwrap();
    for config in [
        RunConfig::read(None).0,
        RunConfig::read(Some(&directory.0.join("missing.toml"))).0,
        parsed(""),
        parsed("[estimate]\n"),
        parsed("[estimate]\nmode='estimate'\n"),
    ] {
        let actual = replay_moved(config, runaways);
        assert_eq!(actual.packets, expected.packets);
        assert_eq!(actual.events, expected.events);
    }
    let stops = |reason: &str| {
        let stopped = expected
            .events
            .iter()
            .filter(|event| event.event == "runaway" && event.reason.as_deref() == Some(reason));
        stopped.map(|event| event.dev).collect::<Vec<_>>()
    };
    assert_eq!(stops("far"), [1, 0]);
    // The loss that follows does not end the stop of the first device.
    assert_eq!(stops("continued"), [0]);
    let off = replay_moved(parsed("[estimate]\nrunaway=false\n"), runaways);
    assert!(off.events.iter().all(|event| event.event != "runaway"));
    for (device, frames) in [(1, RUNAWAY), (0, RUNAWAY_INTO_LOSS)] {
        let stopped = farthest_m(&expected, device, frames.clone());
        let followed = farthest_m(&off, device, frames);
        assert!(stopped < 2.7, "{device}: {stopped}");
        assert!(followed > 3.5, "{device}: {followed}");
    }
}

#[test]
fn turning_only_runaway_off_restores_the_output_of_the_previous_default() {
    // The defaults of main 6734f51, before runaway was turned on.
    let previous = RunConfig {
        estimate: crate::config::EstimateSettings {
            mode: crate::config::EstimateMode::Estimate,
            report: crate::config::EstimateReport::Tracked,
            runaway: false,
            method: crate::config::EstimateMethod::Ridge,
            gate: crate::config::EstimateGate::Turn,
            history: true,
            turn_torso_deg: 5,
            turn_foot_deg: 10,
            turn_undecided_deg: 10,
        },
        ..RunConfig::default()
    };
    let expected = replay_moved(previous, runaways);
    let actual = replay_moved(parsed("[estimate]\nrunaway=false\n"), runaways);
    assert_eq!(actual.packets, expected.packets);
    assert_eq!(actual.events, expected.events);
}

#[test]
fn hold_mode_never_stops_a_runaway() {
    let expected = replay_moved(parsed("[estimate]\nmode='hold'\nrunaway=false\n"), runaways);
    for text in [
        "[estimate]\nmode='hold'\n",
        "[estimate]\nmode='hold'\nrunaway=true\n",
    ] {
        let actual = replay_moved(parsed(text), runaways);
        assert_eq!(actual.packets, expected.packets, "{text}");
        assert!(actual.events.is_empty());
        assert!(farthest_m(&actual, 1, RUNAWAY) > 5.0);
    }
}
