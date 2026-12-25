//! BO-1 exercises the same resolved-config constructor as the live runtime.

use std::io::Cursor;
use std::num::NonZeroU32;

use openut::config::{AngularVelocity, ConfigWarning, RunConfig};
use openut::run::pipeline::Pipeline;
use openut_bridge::{Payload, Pose, TrackingState};
use openut_dongle::decode::{DongleEvent, PoseSample};
use openut_dongle::record::{Record, RecordReader, TrackerLabel};
use openut_space::{AxisMap, BodyOrigin, BodyRotation, Calibration, Mat3, Quat, Vec3};

const OFFSET: Vec3 = Vec3::new(-0.017, 0.0095, 0.0155);

fn exp(vector: Vec3) -> Quat {
    let angle = vector.norm();
    let (sin, cos) = (angle * 0.5).sin_cos();
    let vector = vector * (sin / angle);
    Quat::new(cos, vector.x, vector.y, vector.z)
}

fn rotations() -> [Quat; 3] {
    [
        exp(Vec3::new(0.4, -0.7, 0.2)),
        exp(Vec3::new(-0.8, 0.3, 0.6)),
        Quat::yaw(0.9) * exp(Vec3::new(0.2, 0.6, -0.5)),
    ]
}

fn sample(status: i8, position: Vec3, rotation: Quat) -> PoseSample {
    PoseSample {
        sequence: 0,
        buttons_raw: 0,
        position_m: [position.x as f32, position.y as f32, position.z as f32],
        rotation_wxyz: [
            rotation.w as f32,
            rotation.x as f32,
            rotation.y as f32,
            rotation.z as f32,
        ],
        velocity_m_s: [0.2, -0.3, 0.4],
        angular_velocity_rad_s: [0.7, -0.4, 1.1],
        unknown_34_35: [0; 2],
        tracking_status: status,
        tracking_flags: 0,
        extra: Vec::new(),
    }
}

fn vec(value: [f32; 3]) -> Vec3 {
    let [x, y, z] = value.map(f64::from);
    Vec3::new(x, y, z)
}

fn quat(value: [f32; 4]) -> Quat {
    let [w, x, y, z] = value.map(f64::from);
    Quat::new(w, x, y, z).normalized().unwrap()
}

fn configured(config: RunConfig, map: AxisMap, calibration: Calibration) -> Pipeline {
    let mut pipeline = Pipeline::from_config(NonZeroU32::new(17).unwrap(), 0, config);
    pipeline.set_calibration(map, calibration);
    pipeline
}

fn apply(pipeline: &mut Pipeline, at: u64, sample: PoseSample) -> Pose {
    let packets = pipeline.apply_event(
        at,
        at,
        &DongleEvent::Pose {
            tracker: TrackerLabel('A'),
            sample,
        },
    );
    let Payload::Pose(pose) = &packets.last().unwrap().payload else {
        panic!("pose output")
    };
    *pose
}

fn close(actual: Vec3, expected: Vec3, tolerance: f64) {
    assert!(
        (actual - expected).norm() < tolerance,
        "{actual:?} != {expected:?}"
    );
}

fn close_matrix(actual: Mat3, expected: Mat3) {
    for (actual, expected) in actual
        .rows
        .into_iter()
        .flatten()
        .zip(expected.rows.into_iter().flatten())
    {
        assert!((actual - expected).abs() < 1e-5, "{actual} != {expected}");
    }
}

#[test]
fn defaults_and_explicit_compatibility_settings_reach_the_runtime_constructor() {
    for config in [
        RunConfig::read(None).0,
        RunConfig::parse("").unwrap(),
        RunConfig::parse("[space]").unwrap(),
        RunConfig::parse("[bridge]\nport=27316\n[space]\naxis_map='+x+y+z'").unwrap(),
    ] {
        assert_eq!(config.body_rotation, BodyRotation::VIVE_HUB);
        assert_eq!(config.body_origin, BodyOrigin::ViveHub);
        let pose = apply(
            &mut configured(config, AxisMap::IDENTITY, Calibration::IDENTITY),
            1,
            sample(2, Vec3::ZERO, Quat::IDENTITY),
        );
        close(vec(pose.position), OFFSET, 1e-8);
        close_matrix(
            quat(pose.rotation).to_matrix(),
            BodyRotation::VIVE_HUB.matrix(),
        );
    }
    let old = RunConfig::parse("[space]\nbody_rotation='+x+y+z'\nbody_origin='dongle'").unwrap();
    assert_eq!(old.body_rotation, BodyRotation::IDENTITY);
    assert_eq!(old.body_origin, BodyOrigin::Dongle);
    let pose = apply(
        &mut configured(old, AxisMap::IDENTITY, Calibration::IDENTITY),
        1,
        sample(2, Vec3::ZERO, Quat::IDENTITY),
    );
    assert_eq!(pose.position, [0.0; 3]);
    assert_eq!(pose.rotation, [1.0, 0.0, 0.0, 0.0]);
    for value in ["'hub'", "42", "''", "false", "['dongle']"] {
        let config = format!("[space]\nbody_origin={value}");
        assert_eq!(RunConfig::parse(&config), Err(ConfigWarning::BodyOrigin));
        assert_eq!(
            ConfigWarning::BodyOrigin.message(),
            "space.body_origin を読み取れません。既定値を使います。"
        );
    }
}

#[test]
fn calibrated_positions_and_orientations_match_all_bases_and_both_body_settings() {
    let calibration = Calibration::new(30_f64.to_radians(), Vec3::new(1.0, 2.0, 3.0), 1.05);
    let yaw = Quat::yaw(calibration.yaw_rad).to_matrix();
    for axes in ["+x+y+z", "+z+y-x", "+x+y-z"] {
        let map: AxisMap = axes.parse().unwrap();
        for rotation in rotations() {
            let input = sample(2, Vec3::new(0.7, -0.4, 1.2), rotation);
            let rotation = quat(input.rotation_wxyz).to_matrix();
            let old_position =
                yaw * map.matrix() * vec(input.position_m) * 1.05 + calibration.translation;
            for body_rotation in [BodyRotation::IDENTITY, BodyRotation::VIVE_HUB] {
                for body_origin in [BodyOrigin::Dongle, BodyOrigin::ViveHub] {
                    let config = RunConfig {
                        body_rotation,
                        body_origin,
                        ..RunConfig::default()
                    };
                    let pose = apply(&mut configured(config, map, calibration), 1, input.clone());
                    let expected_offset = if body_origin == BodyOrigin::ViveHub {
                        yaw * map.matrix() * rotation * OFFSET
                    } else {
                        Vec3::ZERO
                    };
                    close(vec(pose.position), old_position + expected_offset, 1e-5);
                    close_matrix(
                        quat(pose.rotation).to_matrix(),
                        yaw * map.matrix()
                            * rotation
                            * map.matrix().transpose()
                            * body_rotation.matrix(),
                    );
                }
            }
        }
    }
}

#[test]
fn hub_model_relation_is_a_half_turn_and_the_rotated_physical_offset() {
    let calibration = Calibration::new(30_f64.to_radians(), Vec3::new(1.0, 2.0, 3.0), 1.05);
    for rotation in rotations() {
        let input = sample(2, Vec3::new(0.7, -0.4, 1.2), rotation);
        let old_config = RunConfig {
            body_rotation: BodyRotation::IDENTITY,
            body_origin: BodyOrigin::Dongle,
            ..RunConfig::default()
        };
        let old = apply(
            &mut configured(old_config, AxisMap::IDENTITY, calibration),
            1,
            input.clone(),
        );
        let hub = apply(
            &mut configured(RunConfig::default(), AxisMap::IDENTITY, calibration),
            1,
            input,
        );
        let hub_rotation = quat(hub.rotation).to_matrix();
        close_matrix(
            hub_rotation,
            quat(old.rotation).to_matrix() * Quat::new(0.0, 1.0, 0.0, 0.0).to_matrix(),
        );
        close(
            vec(hub.position),
            vec(old.position) + hub_rotation * Vec3::new(-0.017, -0.0095, -0.0155),
            1e-5,
        );
    }
}

#[test]
fn rotation_only_holds_the_dongle_point_but_uses_the_current_rotated_origin() {
    let calibration = Calibration::new(30_f64.to_radians(), Vec3::new(1.0, 2.0, 3.0), 1.05);
    let map: AxisMap = "+x+y-z".parse().unwrap();
    // BO-1's compatibility baseline bypasses estimation: hold the dongle point
    // before applying the current orientation's physical-origin displacement.
    let config = RunConfig::parse("[estimate]\nmode = 'hold'\n").unwrap();
    let mut pipeline = configured(config, map, calibration);
    let position = Vec3::new(0.7, -0.4, 1.2);
    let held = Quat::yaw(calibration.yaw_rad).rotate(map.apply_position(position)) * 1.05
        + calibration.translation;
    for (at, rotation) in rotations().into_iter().enumerate() {
        let input = sample(
            if at == 0 { 2 } else { 4 },
            if at == 0 {
                position
            } else {
                Vec3::new(f64::NAN, 7.0, 9.0)
            },
            rotation,
        );
        let expected_offset = Quat::yaw(calibration.yaw_rad)
            .rotate(map.apply_position(quat(input.rotation_wxyz).rotate(OFFSET)));
        let pose = apply(&mut pipeline, at as u64 + 1, input);
        close(vec(pose.position) - expected_offset, held, 1e-5);
        assert_eq!(
            pose.state,
            if at == 0 {
                TrackingState::Tracked
            } else {
                TrackingState::RotationOnly
            }
        );
        assert_eq!(pose.velocity, [0.0; 3]);
    }
}

#[test]
fn default_estimation_without_models_holds_the_outgoing_hub_origin_position() {
    let calibration = Calibration::new(30_f64.to_radians(), Vec3::new(1.0, 2.0, 3.0), 1.05);
    let map: AxisMap = "+x+y-z".parse().unwrap();
    let config = RunConfig::default();
    assert_eq!(config.estimate.mode, openut::config::EstimateMode::Estimate);
    let mut pipeline = configured(config, map, calibration);
    let position = Vec3::new(0.7, -0.4, 1.2);
    let [initial, changed, final_rotation] = rotations();
    let tracked = apply(&mut pipeline, 1, sample(2, position, initial));
    let yaw = Quat::yaw(calibration.yaw_rad);
    close(
        vec(tracked.position),
        yaw.rotate(map.apply_position(position)) * 1.05
            + calibration.translation
            + yaw.rotate(
                map.apply_position(quat(sample(2, position, initial).rotation_wxyz).rotate(OFFSET)),
            ),
        1e-5,
    );
    // LE-3 operates on the outgoing SteamVR-space position after BO-1's origin
    // displacement. With no model, that final position stays fixed as it turns.
    // Entering state 3 keeps the orientation that state 4 passed on.
    for (at, status, rotation, passed_on) in
        [(2, 4, changed, changed), (3, 3, final_rotation, changed)]
    {
        let input = sample(status, Vec3::new(f64::NAN, 7.0, 9.0), rotation);
        let expected_rotation = yaw.to_matrix()
            * map.matrix()
            * passed_on.to_matrix()
            * map.matrix().transpose()
            * BodyRotation::VIVE_HUB.matrix();
        let pose = apply(&mut pipeline, at, input);
        assert_eq!(pose.position, tracked.position);
        assert_eq!(pose.state, TrackingState::RotationOnly);
        assert_eq!(pose.velocity, [0.0; 3]);
        close_matrix(quat(pose.rotation).to_matrix(), expected_rotation);
        assert_ne!(pose.rotation, tracked.rotation);
        assert_eq!(pipeline.estimate_counts().unwrap().ready_pairs, 0);
    }
}

#[test]
fn sent_linear_velocity_matches_finite_difference_independent_of_angular_output_mode() {
    let dt = 1e-4;
    // Near-zero output positions keep f32 wire quantization below 1e-3 m/s.
    let calibration = Calibration::new(30_f64.to_radians(), Vec3::ZERO, 1.05);
    for axes in ["+x+y+z", "+z+y-x", "+x+y-z"] {
        let map = axes.parse().unwrap();
        for rotation in rotations() {
            let mut velocities = Vec::new();
            for mode in [
                AngularVelocity::Off,
                AngularVelocity::Body,
                AngularVelocity::Local,
            ] {
                let mut config = RunConfig::default();
                config.bridge.angular_velocity = mode;
                let mut pipeline = configured(config, map, calibration);
                let input = sample(2, Vec3::ZERO, rotation);
                apply(&mut pipeline, 1, input.clone());
                let before = apply(&mut pipeline, 2, input.clone());
                let next = sample(
                    2,
                    vec(input.velocity_m_s) * dt,
                    quat(input.rotation_wxyz) * exp(vec(input.angular_velocity_rad_s) * dt),
                );
                let after = apply(&mut pipeline, 102, next);
                close(
                    vec(before.velocity),
                    (vec(after.position) - vec(before.position)) * dt.recip(),
                    1e-3,
                );
                velocities.push(before.velocity);
            }
            assert_eq!(velocities[0], velocities[1]);
            assert_eq!(velocities[1], velocities[2]);
        }
    }
}

#[test]
fn invalid_origin_rates_are_omitted_without_zeroing_linear_velocity_or_counting_again() {
    for mode in [
        AngularVelocity::Off,
        AngularVelocity::Body,
        AngularVelocity::Local,
    ] {
        let mut config = RunConfig::default();
        config.bridge.angular_velocity = mode;
        let mut pipeline = configured(config, AxisMap::IDENTITY, Calibration::IDENTITY);
        apply(&mut pipeline, 1, sample(2, Vec3::ZERO, rotations()[0]));
        for (at, angular) in [
            [f32::NAN, 0.0, 0.0],
            [f32::INFINITY, 0.0, 0.0],
            [f32::NEG_INFINITY, 0.0, 0.0],
            [20.01, 0.0, 0.0],
            [15.0, 15.0, 0.0],
        ]
        .into_iter()
        .enumerate()
        {
            let mut input = sample(2, Vec3::ZERO, rotations()[0]);
            input.angular_velocity_rad_s = angular;
            let pose = apply(&mut pipeline, at as u64 + 2, input);
            close(vec(pose.velocity), Vec3::new(0.2, -0.3, 0.4), 1e-6);
        }
        assert_eq!(pipeline.stats().zeroed_velocity_samples, 0);
        assert_eq!(
            pipeline.stats().zeroed_angular_velocity_samples,
            if mode == AngularVelocity::Off { 0 } else { 5 }
        );
    }
}

#[test]
fn origin_velocity_obeys_the_existing_state_and_prediction_gates() {
    for enabled in [true, false] {
        for origin in [BodyOrigin::Dongle, BodyOrigin::ViveHub] {
            let mut config = RunConfig {
                body_origin: origin,
                ..RunConfig::default()
            };
            config.bridge.send_velocity = enabled;
            let mut pipeline = configured(config, AxisMap::IDENTITY, Calibration::IDENTITY);
            for (at, status) in [3, 2, 2, 3, 4, 2, 2, 0, 2].into_iter().enumerate() {
                let input = sample(status, Vec3::ZERO, rotations()[0]);
                let expected = if enabled && [2, 6].contains(&at) {
                    let linear = vec(input.velocity_m_s);
                    if origin == BodyOrigin::Dongle {
                        linear
                    } else {
                        linear
                            + origin.velocity(
                                AxisMap::IDENTITY,
                                Calibration::IDENTITY,
                                quat(input.rotation_wxyz),
                                vec(input.angular_velocity_rad_s),
                            )
                    }
                } else {
                    Vec3::ZERO
                };
                let pose = apply(&mut pipeline, at as u64 + 1, input);
                close(vec(pose.velocity), expected, 1e-6);
            }
        }
    }
}

#[test]
fn linear_safety_limit_applies_before_the_origin_term_and_keeps_boundary_rates() {
    let mut pipeline = configured(
        RunConfig::default(),
        AxisMap::IDENTITY,
        Calibration::IDENTITY,
    );
    let mut input = sample(2, Vec3::ZERO, Quat::IDENTITY);
    input.velocity_m_s = [10.0, 0.0, 0.0];
    input.angular_velocity_rad_s = [0.0, 20.0, 0.0];
    apply(&mut pipeline, 1, input.clone());
    let pose = apply(&mut pipeline, 2, input.clone());
    close(vec(pose.velocity), Vec3::new(10.31, 0.0, 0.34), 1e-6);
    input.velocity_m_s = [10.01, 0.0, 0.0];
    assert_eq!(apply(&mut pipeline, 3, input).velocity, [0.0; 3]);
    assert_eq!(pipeline.stats().zeroed_velocity_samples, 1);
    assert_eq!(pipeline.stats().zeroed_angular_velocity_samples, 0);
}

#[test]
fn body_angular_output_is_unchanged_and_local_output_uses_the_new_body_default() {
    let calibration = Calibration::new(30_f64.to_radians(), Vec3::new(1.0, 2.0, 3.0), 1.05);
    for axes in ["+x+y+z", "+z+y-x", "+x+y-z"] {
        let map: AxisMap = axes.parse().unwrap();
        for rotation in rotations() {
            let input = sample(2, Vec3::ZERO, rotation);
            let omega = vec(input.angular_velocity_rad_s);
            let world = Quat::yaw(calibration.yaw_rad).to_matrix()
                * map.matrix()
                * quat(input.rotation_wxyz).to_matrix()
                * omega
                * map.matrix().determinant();
            for body_rotation in [BodyRotation::IDENTITY, BodyRotation::VIVE_HUB] {
                for body_origin in [BodyOrigin::Dongle, BodyOrigin::ViveHub] {
                    for mode in [AngularVelocity::Body, AngularVelocity::Local] {
                        let mut config = RunConfig {
                            body_rotation,
                            body_origin,
                            ..RunConfig::default()
                        };
                        config.bridge.angular_velocity = mode;
                        let pose =
                            apply(&mut configured(config, map, calibration), 1, input.clone());
                        let expected = if mode == AngularVelocity::Body {
                            world
                        } else {
                            body_rotation.matrix().transpose()
                                * map.matrix()
                                * omega
                                * map.matrix().determinant()
                        };
                        close(vec(pose.angular_velocity), expected, 1e-6);
                    }
                }
            }
        }
    }
}

#[test]
fn calibration_inputs_and_raw_motion_do_not_depend_on_output_body_settings() {
    let input = sample(2, Vec3::new(0.7, -0.4, 1.2), rotations()[0]);
    let mut baseline = None;
    for body_rotation in [BodyRotation::IDENTITY, BodyRotation::VIVE_HUB] {
        for body_origin in [BodyOrigin::Dongle, BodyOrigin::ViveHub] {
            let config = RunConfig {
                body_rotation,
                body_origin,
                ..RunConfig::default()
            };
            let mut pipeline = Pipeline::from_config(NonZeroU32::new(17).unwrap(), 0, config);
            let (_, sample) = pipeline.apply_event_with_sample(
                1,
                1,
                &DongleEvent::Pose {
                    tracker: TrackerLabel('A'),
                    sample: input.clone(),
                },
            );
            let motion = pipeline.take_tracker_motion().unwrap();
            let sample = sample.unwrap();
            assert_eq!(sample.1.pose.position, vec(input.position_m));
            assert_eq!(sample.1.pose.rotation, quat(input.rotation_wxyz));
            assert_eq!(motion.sample, Some(sample.1));
            assert_eq!(motion.velocity_mps, vec(input.velocity_m_s));
            assert_eq!(
                motion.angular_velocity_rps,
                vec(input.angular_velocity_rad_s)
            );
            if let Some(baseline) = baseline {
                assert_eq!(sample, baseline);
            } else {
                baseline = Some(sample);
            }
        }
    }
}

#[test]
fn saved_reports_replay_with_the_hub_origin_and_identical_raw_calibration_samples() {
    let recording = include_str!("fixtures/dongle/m2-3-three-trackers.jsonl");
    let old_config = RunConfig {
        body_origin: BodyOrigin::Dongle,
        body_rotation: BodyRotation::IDENTITY,
        ..RunConfig::default()
    };
    let mut old = Pipeline::from_config(NonZeroU32::new(17).unwrap(), 0, old_config);
    let mut hub = Pipeline::from_config(NonZeroU32::new(17).unwrap(), 0, RunConfig::default());
    let mut reader = RecordReader::new(Cursor::new(recording)).unwrap();
    let mut poses = 0;
    while let Some(record) = reader.read_record().unwrap() {
        let at = record.mono_us();
        let (old_packets, hub_packets) = match record {
            Record::Input(report) => {
                let (old_packets, old_sample) = old.report_with_sample(&report, at);
                let (hub_packets, hub_sample) = hub.report_with_sample(&report, at);
                assert_eq!(old_sample, hub_sample);
                (old_packets, hub_packets)
            }
            Record::Omitted {
                tracker: Some(tracker),
                ..
            } => (
                old.receive_omitted(at, tracker),
                hub.receive_omitted(at, tracker),
            ),
            _ => (old.advance_to(at), hub.advance_to(at)),
        };
        assert_eq!(old_packets.len(), hub_packets.len());
        for (old, hub) in old_packets.into_iter().zip(hub_packets) {
            assert_eq!((old.session, old.seq), (hub.session, hub.seq));
            match (old.payload, hub.payload) {
                (Payload::Pose(old), Payload::Pose(hub)) => {
                    assert_eq!(old.state, hub.state);
                    assert_eq!(old.age_us, hub.age_us);
                    if old.state != TrackingState::Invalid {
                        close(
                            vec(hub.position),
                            vec(old.position) + quat(old.rotation).rotate(OFFSET),
                            1e-5,
                        );
                        close_matrix(
                            quat(hub.rotation).to_matrix(),
                            quat(old.rotation).to_matrix() * BodyRotation::VIVE_HUB.matrix(),
                        );
                        poses += 1;
                    } else {
                        assert_eq!(old.position, hub.position);
                        assert_eq!(old.velocity, hub.velocity);
                    }
                    // The live bridge still round-trips its public wire format.
                    let packet = openut_bridge::Packet {
                        session: 17,
                        seq: 0,
                        payload: Payload::Pose(hub),
                    };
                    assert_eq!(
                        openut_bridge::decode(&openut_bridge::encode(&packet).unwrap()).unwrap(),
                        packet
                    );
                }
                (old, hub) => assert_eq!(old, hub),
            }
        }
    }
    assert!(
        poses > 0,
        "the saved report must exercise a routed tracked pose"
    );
}
