//! HO-1 through the runtime pipeline: outputs, connections and app-log lines.

use std::io::Cursor;
use std::num::NonZeroU32;

use openut::config::{AngularVelocity, EstimateMode, RunConfig};
use openut::run::long_loss::EndReason;
use openut::run::pipeline::Pipeline;
use openut_bridge::{Payload, Pose, TrackingState};
use openut_dongle::decode::{DongleEvent, PoseSample, TrackerMessage, TrackerStatusSubject};
use openut_dongle::record::{Device, Header, Mode, RawReport, Record, RecordWriter, TrackerLabel};
use openut_dongle::replay::Replay;
use openut_space::{AxisMap, BodyOrigin, Calibration, Quat, Vec3};

const A: TrackerLabel = TrackerLabel('A');
const POSITION: Vec3 = Vec3::new(0.7, -0.4, 1.2);
const RATE: Vec3 = Vec3::new(0.7, -0.4, 1.1);

fn exp(vector: Vec3) -> Quat {
    let angle = vector.norm();
    let (sin, cos) = (angle * 0.5).sin_cos();
    let vector = vector * (sin / angle);
    Quat::new(cos, vector.x, vector.y, vector.z)
}

fn motion(step: u64) -> Quat {
    // RATE is constant in the tracker's own frame, 10 ms apart.
    exp(Vec3::new(0.4, -0.7, 0.2)) * exp(RATE * (0.01 * (step + 1) as f64))
}

fn event(status: i8, rotation: Quat) -> DongleEvent {
    DongleEvent::Pose {
        tracker: A,
        sample: PoseSample {
            sequence: 0,
            buttons_raw: 0,
            position_m: [POSITION.x as f32, POSITION.y as f32, POSITION.z as f32],
            rotation_wxyz: [rotation.w, rotation.x, rotation.y, rotation.z].map(|v| v as f32),
            velocity_m_s: [0.2, -0.3, 0.4],
            angular_velocity_rad_s: [RATE.x as f32, RATE.y as f32, RATE.z as f32],
            unknown_34_35: [0; 2],
            tracking_status: status,
            tracking_flags: 0,
            extra: Vec::new(),
        },
    }
}

fn apply(pipeline: &mut Pipeline, at_us: u64, event: &DongleEvent) -> Pose {
    let packets = pipeline.apply_event(at_us, at_us, event);
    let Payload::Pose(pose) = packets.last().expect("pose output").payload else {
        panic!("pose output");
    };
    pose
}

fn quat(value: [f32; 4]) -> Quat {
    let [w, x, y, z] = value.map(f64::from);
    Quat::new(w, x, y, z).normalized().unwrap()
}

fn vec(value: [f32; 3]) -> Vec3 {
    let [x, y, z] = value.map(f64::from);
    Vec3::new(x, y, z)
}

fn angle(first: Quat, second: Quat) -> f64 {
    let turn = first.conjugate() * second;
    2.0 * Vec3::new(turn.x, turn.y, turn.z).norm().atan2(turn.w.abs())
}

fn config(mode: EstimateMode, angular_velocity: AngularVelocity) -> RunConfig {
    let mut config = RunConfig::default();
    config.estimate.mode = mode;
    config.bridge.angular_velocity = angular_velocity;
    config
}

fn pipeline(config: RunConfig) -> Pipeline {
    Pipeline::from_config(NonZeroU32::new(17).unwrap(), 0, config)
}

fn lines(pipeline: &mut Pipeline) -> Vec<String> {
    pipeline
        .take_rotation_only_logs()
        .iter()
        .map(ToString::to_string)
        .collect()
}

#[test]
fn linked_orientation_drives_the_output_origin_and_body_rate() {
    let map: AxisMap = "+x+y-z".parse().unwrap();
    let calibration = Calibration::new(0.5, Vec3::new(1.0, 2.0, 3.0), 1.05);
    let basis = Quat::yaw(175_f64.to_radians());
    for mode in [EstimateMode::Hold, EstimateMode::Estimate] {
        for angular_velocity in [AngularVelocity::Local, AngularVelocity::Body] {
            let config = config(mode, angular_velocity);
            let mut pipeline = pipeline(config);
            pipeline.set_calibration(map, calibration);
            let expected_rotation = |rotation: Quat| {
                calibration
                    .apply(openut_space::Pose {
                        position: Vec3::ZERO,
                        rotation: config
                            .body_rotation
                            .apply_rotation(map.apply_rotation(rotation)),
                    })
                    .rotation
            };
            let mut poses = Vec::new();
            for step in 0..40 {
                let (status, rotation) = match step {
                    0..5 => (2, motion(step)),
                    5..10 => (4, motion(step)),
                    10..39 => (3, basis * motion(step)),
                    _ => (2, motion(step)),
                };
                poses.push(apply(
                    &mut pipeline,
                    step * 10_000,
                    &event(status, rotation),
                ));
            }
            let one_report = angle(motion(9), motion(10));
            assert!(angle(quat(poses[9].rotation), quat(poses[10].rotation)) < 1e-6);
            for (step, pose) in poses.iter().enumerate() {
                let turn = angle(quat(pose.rotation), expected_rotation(motion(step as u64)));
                let limit = if (10..39).contains(&step) {
                    one_report
                } else {
                    0.0
                };
                assert!(turn < limit + 1e-6, "step {step}: {turn} rad");
                assert_eq!(
                    pose.state,
                    if (5..39).contains(&step) {
                        TrackingState::RotationOnly
                    } else {
                        TrackingState::Tracked
                    }
                );
            }
            for step in 10..38 {
                let (pose, next) = (&poses[step], &poses[step + 1]);
                let rotation = quat(pose.rotation);
                if mode == EstimateMode::Hold {
                    // The held dongle point plus the offset, turned with the
                    // orientation that goes out.
                    let held = calibration.apply(openut_space::Pose {
                        position: map.apply_position(POSITION),
                        rotation: Quat::IDENTITY,
                    });
                    let raw = motion(step as u64 - 1);
                    let limit = one_report * openut_space::VIVE_HUB_BODY_ORIGIN_M.norm();
                    let offset = BodyOrigin::ViveHub.displacement(map, calibration, raw);
                    let error = (vec(pose.position) - held.position - offset).norm();
                    assert!(error < limit + 1e-6, "step {step}: {error} m");
                } else {
                    assert_eq!(pose.position, poses[4].position);
                }
                // Integrating the sent rate must reach the next sent orientation.
                let turn = vec(pose.angular_velocity) * 0.01;
                let advanced = if angular_velocity == AngularVelocity::Body {
                    exp(turn) * rotation
                } else {
                    assert_eq!(pose.angular_velocity, poses[0].angular_velocity);
                    rotation * exp(turn)
                };
                if step < 37 {
                    assert!(angle(advanced, quat(next.rotation)) < 1e-6, "step {step}");
                }
            }
        }
    }
}

#[test]
fn a_new_connection_never_uses_the_previous_link() {
    let basis = Quat::yaw(175_f64.to_radians());
    let pair = |unpaired| DongleEvent::Pair {
        tracker: A,
        unpaired,
    };
    let text = |message| DongleEvent::Text {
        tracker: A,
        message,
    };
    let endings: [(&[DongleEvent], &str); 4] = [
        (&[pair(true), pair(false)], "切断"),
        // A missed notice: the next pairing replaces the connection.
        (&[pair(false)], "切断"),
        (&[text(TrackerMessage::PowerOff), pair(false)], "切断"),
        (
            &[
                text(TrackerMessage::TrackerStatus {
                    subject: TrackerStatusSubject::ThisTracker,
                    code: 11,
                }),
                pair(true),
                pair(false),
            ],
            "スタンバイ",
        ),
    ];
    for (events, end) in &endings {
        let mut config = config(EstimateMode::Hold, AngularVelocity::Local);
        config.bridge.identify_wait_ms = 0;
        let mut pipeline = pipeline(config);
        for (step, status) in [2, 4, 3, 3].into_iter().enumerate() {
            let rotation = if status == 3 { basis } else { Quat::IDENTITY };
            apply(
                &mut pipeline,
                step as u64 * 10_000,
                &event(status, rotation),
            );
        }
        assert!(lines(&mut pipeline).is_empty(), "the loss is still open");
        for event in *events {
            pipeline.apply_event(1_000_000, 1_000_000, event);
        }
        // One line for the loss, although its connection ended in two notices.
        assert_eq!(
            lines(&mut pipeline),
            [format!(
                "状態 3 の向き: トラッカー A　状態 3 の合計 0.0 秒　始まりの差 175.0°　\
                 続く報告の差の最大 0.0°　終わり方 {end}"
            )]
        );
        // Not tracked yet on this connection: state 3 and 4 stay invalid.
        for (step, status) in [3, 4].into_iter().enumerate() {
            let pose = apply(
                &mut pipeline,
                2_000_000 + step as u64,
                &event(status, basis),
            );
            assert_eq!(pose.state, TrackingState::Invalid);
        }
        // Tracking and a plain state 4 carry no correction from before.
        let mut reference = None;
        for status in [2, 4] {
            let pose = apply(&mut pipeline, 3_000_000, &event(status, basis));
            assert_eq!(*reference.get_or_insert(pose.rotation), pose.rotation);
        }
        assert!(lines(&mut pipeline).is_empty());
    }
}

#[test]
fn losses_open_at_shutdown_are_logged_once_and_other_losses_are_not() {
    let basis = Quat::yaw(175_f64.to_radians());
    let mut pipeline = pipeline(config(EstimateMode::Estimate, AngularVelocity::Local));
    // Never tracked, then a loss without state 3.
    for (step, status) in [3, 3, 2, 4, 1, 4, 2].into_iter().enumerate() {
        let rotation = if status == 3 { basis } else { Quat::IDENTITY };
        apply(
            &mut pipeline,
            step as u64 * 10_000,
            &event(status, rotation),
        );
    }
    pipeline.finish_rotation_only_losses(EndReason::Shutdown);
    assert!(lines(&mut pipeline).is_empty());
    apply(&mut pipeline, 1_000_000, &event(3, basis));
    apply(&mut pipeline, 13_400_000, &event(4, basis));
    pipeline.finish_rotation_only_losses(EndReason::Shutdown);
    pipeline.finish_rotation_only_losses(EndReason::Shutdown);
    assert_eq!(
        lines(&mut pipeline),
        [
            "状態 3 の向き: トラッカー A　状態 3 の合計 12.4 秒　始まりの差 175.0°　\
             続く報告の差の最大 なし　終わり方 終了"
        ]
    );
}

/// One raw report. The serial and endpoint are synthetic.
fn raw(at_us: u64, tag: u8, payload: &[u8]) -> RawReport {
    let mut bytes = vec![0x28, 0xa0, 0, 0, 0xa0, 0, 0, 0, 1, tag, 1];
    bytes.push(payload.len() as u8);
    bytes.extend_from_slice(payload);
    RawReport {
        mono_us: at_us,
        wall_ms: 0,
        bytes,
    }
}

fn raw_pose(at_us: u64, status: u8, rotation: [u16; 4]) -> RawReport {
    let mut pose = [0_u8; 37];
    // Recognisable raw positions, to show that the log never repeats them.
    for (index, value) in [123.25_f32, -67.5, 10.125].into_iter().enumerate() {
        pose[2 + index * 4..6 + index * 4].copy_from_slice(&value.to_le_bytes());
    }
    for (index, half) in rotation.into_iter().enumerate() {
        pose[14 + index * 2..16 + index * 2].copy_from_slice(&half.to_le_bytes());
    }
    pose[36] = status;
    raw(at_us, 0x10, &pose)
}

#[test]
fn a_saved_recording_replays_flagged_state_three_and_logs_one_private_line() {
    const ONE: u16 = 0x3c00;
    const HALF: u16 = 0x3800;
    let upright = [ONE, 0, 0, 0];
    // Half a turn about Y away from `upright`, then a quarter turn about Y on.
    let other_basis = [0, 0, ONE, 0];
    let turned = [ONE, 0, ONE, 0];
    let header = Header {
        tool: "synthetic state-three replay".into(),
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
    // Statuses carry the upper flag bits that a resting tracker reports.
    for report in [
        raw(0, 0x01, b"NADSSYNTHETIC-SERIAL-0001"),
        raw_pose(10_000, 0x12, upright),
        raw_pose(20_000, 0x14, upright),
        raw_pose(30_000, 0x13, other_basis),
        raw_pose(1_030_000, 0x03, other_basis),
        raw_pose(2_030_000, 0x13, turned),
        raw_pose(2_530_000, 0x12, [HALF; 4]),
    ] {
        recording.write_record(&Record::Input(report)).unwrap();
    }
    let recording = recording.into_inner();
    for mode in [EstimateMode::Hold, EstimateMode::Estimate] {
        let mut replay = Replay::new(Cursor::new(&recording)).unwrap();
        let mut pipeline = pipeline(config(mode, AngularVelocity::Local));
        let mut poses = Vec::new();
        let mut log = Vec::new();
        while let Some(step) = replay.read_step().unwrap() {
            if let Some(event) = step.event {
                for packet in pipeline.apply_event(step.mono_us, step.mono_us, &event) {
                    let encoded = openut_bridge::encode(&packet).unwrap();
                    let packet = openut_bridge::decode(&encoded).unwrap();
                    if let Payload::Pose(pose) = packet.payload {
                        poses.push(pose);
                    }
                }
            }
            log.extend(lines(&mut pipeline));
        }
        assert_eq!(poses.len(), 6);
        let turns: Vec<_> = poses[1..5]
            .iter()
            .map(|pose| angle(quat(poses[0].rotation), quat(pose.rotation)))
            .collect();
        // The change of basis is not passed on. The quarter turn is.
        for turn in &turns[..3] {
            assert!(*turn < 1e-6, "{turns:?}");
        }
        assert!((turns[3] - 90_f64.to_radians()).abs() < 1e-6, "{turns:?}");
        assert_eq!(
            log,
            [
                "状態 3 の向き: トラッカー A　状態 3 の合計 2.5 秒　始まりの差 180.0°　\
                 続く報告の差の最大 90.0°　戻りの差 つないだ向き 180.0° 届いた向き 90.0°"
            ]
        );
        for private in ["SYNTHETIC", "0001", "123.2", "67.5", "10.1"] {
            assert!(!log[0].contains(private), "leaked {private}");
        }
    }
}
