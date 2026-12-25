//! HO-1 (5): compares the pipeline with the orientation handling before HO-1.

use super::*;
use crate::config::{EstimateMode, EstimateSettings};
use crate::motion_record::{DeviceClass, Vr, VrDevice};
use crate::run::estimate::RuntimeEstimate;

const STEP_US: u64 = 50_000;

/// The conversion as it was before HO-1: the received orientation goes out in
/// every state. Everything after it uses the same estimator as the runtime.
struct Before {
    config: RunConfig,
    mapping: (AxisMap, Calibration),
    tracked_position: Option<Vec3>,
    last_state: TrackingState,
    estimate: Option<RuntimeEstimate>,
}

impl Before {
    fn new(config: RunConfig, map: AxisMap, calibration: Calibration) -> Self {
        let estimate = (config.estimate.mode == EstimateMode::Estimate).then(|| {
            let mut estimate = RuntimeEstimate::new(config.estimate);
            estimate.calibrated(true, 0);
            estimate.reset_tracker(0, 0);
            estimate
        });
        Self {
            config,
            mapping: (map, calibration),
            tracked_position: None,
            last_state: TrackingState::Invalid,
            estimate,
        }
    }

    fn pose(&mut self, at_us: u64, sample: &PoseSample) -> BridgePose {
        let (map, calibration) = self.mapping;
        let status = sample.tracking_status;
        let mut pose = BridgePose {
            device: 0,
            state: TrackingState::Invalid,
            age_us: 0,
            position: [0.0; 3],
            rotation: [1.0, 0.0, 0.0, 0.0],
            velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
        };
        let [w, x, y, z] = sample.rotation_wxyz.map(f64::from);
        let rotation = Quat::new(w, x, y, z).normalized().unwrap();
        let vector = |[x, y, z]: [f32; 3]| Vec3::new(f64::from(x), f64::from(y), f64::from(z));
        let rate = vector(sample.angular_velocity_rad_s);
        if status == 2 {
            self.tracked_position = Some(vector(sample.position_m));
        }
        if let Some(position) = self.tracked_position.filter(|_| matches!(status, 2..=4)) {
            let value = calibration.apply(Pose {
                position: map.apply_position(position),
                rotation: self
                    .config
                    .body_rotation
                    .apply_rotation(map.apply_rotation(rotation)),
            });
            let position = value.position
                + self
                    .config
                    .body_origin
                    .displacement(map, calibration, rotation);
            pose.position = [position.x as f32, position.y as f32, position.z as f32];
            pose.rotation = [
                value.rotation.w as f32,
                value.rotation.x as f32,
                value.rotation.y as f32,
                value.rotation.z as f32,
            ];
            pose.state = if status == 2 {
                TrackingState::Tracked
            } else {
                TrackingState::RotationOnly
            };
            let angular = match self.config.bridge.angular_velocity {
                AngularVelocity::Body => body_angular_velocity(map, calibration, rotation, rate),
                AngularVelocity::Local => {
                    local_angular_velocity(map, self.config.body_rotation, rate)
                }
                AngularVelocity::Off => Vec3::ZERO,
            };
            pose.angular_velocity = [angular.x as f32, angular.y as f32, angular.z as f32];
        }
        if pose.state == TrackingState::Tracked && self.last_state == TrackingState::Tracked {
            let velocity = calibration
                .apply_velocity(map.apply_position(vector(sample.velocity_m_s)))
                + self
                    .config
                    .body_origin
                    .velocity(map, calibration, rotation, rate);
            pose.velocity = [velocity.x as f32, velocity.y as f32, velocity.z as f32];
        }
        self.last_state = pose.state;
        if let Some(estimate) = &mut self.estimate {
            estimate.prepare(at_us, status, &mut pose);
            estimate.learn_after_send();
        }
        pose
    }
}

fn about(axis: Vec3, radians: f64) -> Quat {
    let (sin, cos) = (radians * 0.5).sin_cos();
    let axis = axis * (sin / axis.norm());
    Quat::new(cos, axis.x, axis.y, axis.z)
}

/// A torso tracker and headset that turn and lean, so that a joint model fits.
fn scene(at_us: u64) -> (Pose, Pose) {
    let t = at_us as f64 / 1e6;
    let pitch = |angle| about(Vec3::new(1.0, 0.0, 0.0), angle);
    let torso = Quat::yaw(0.7 * (t * 0.12).sin()) * pitch(0.24 * (1.0 + (t * 0.23).sin()));
    let head = Pose {
        position: Vec3::new(
            0.4 * (t * 0.18).sin(),
            1.7 + 0.2 * (t * 0.11).sin(),
            0.3 * (t * 0.15).sin(),
        ),
        rotation: torso * Quat::yaw(0.9 * (t * 0.31).sin()) * pitch(0.65 * (t * 0.19).sin()),
    };
    let tracker = Pose {
        position: head.position
            + head.rotation.rotate(Vec3::new(0.0, -0.10, 0.08))
            + torso.rotate(Vec3::new(0.0, -0.25, 0.10)),
        rotation: torso,
    };
    (tracker, head)
}

fn sample(status: i8, pose: Pose) -> PoseSample {
    let Pose { position, rotation } = pose;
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
        velocity_m_s: [0.04, -0.03, 0.02],
        angular_velocity_rad_s: [0.25, -0.5, 1.0],
        unknown_34_35: [0; 2],
        tracking_status: status,
        tracking_flags: 0,
        extra: Vec::new(),
    }
}

fn vr(at_us: u64, head: Pose) -> Vr {
    let Pose { position, rotation } = head;
    let mut hmd = VrDevice::new(0, DeviceClass::Hmd, None, true, true, 200).with_pose(
        [position.x as f32, position.y as f32, position.z as f32],
        [
            rotation.w as f32,
            rotation.x as f32,
            rotation.y as f32,
            rotation.z as f32,
        ],
    );
    hmd.worn = Some(true);
    Vr {
        t: at_us,
        dev: vec![hmd],
    }
}

fn encoded(pose: BridgePose) -> Vec<u8> {
    openut_bridge::encode(&Packet {
        session: 1,
        seq: 0,
        payload: Payload::Pose(pose),
    })
    .unwrap()
}

/// Tracks for 90 s, then goes through `losses`: (status, reports) each.
/// Returns what went out before and after HO-1, with the received status.
fn compare(
    config: RunConfig,
    losses: &[(i8, usize)],
    basis: Quat,
) -> (Vec<(i8, BridgePose, BridgePose)>, Pipeline) {
    let map: AxisMap = "+x+y-z".parse().unwrap();
    let calibration = Calibration::new(0.5, Vec3::new(1.0, 0.1, -2.0), 1.02);
    let mut pipeline = Pipeline::from_config(NonZeroU32::MIN, 0, config);
    pipeline.set_calibration(map, calibration);
    let mut before = Before::new(config, map, calibration);
    let statuses = std::iter::repeat_n(2, 1_800).chain(
        losses
            .iter()
            .flat_map(|&(status, count)| std::iter::repeat_n(status, count)),
    );
    let poses = statuses
        .enumerate()
        .map(|(index, status)| {
            let at_us = index as u64 * STEP_US;
            let (mut tracker, head) = scene(at_us);
            // The headset lives in SteamVR space, where the pipeline's output is.
            let head = calibration.apply(Pose {
                position: map.apply_position(head.position),
                rotation: map.apply_rotation(head.rotation),
            });
            // Losses begin with a turn that lets the default gate estimate.
            if index >= 1_805 {
                tracker.rotation = Quat::yaw(0.5) * tracker.rotation;
            }
            if status == 3 {
                tracker.rotation = basis * tracker.rotation;
            }
            let sample = sample(status, tracker);
            pipeline.observe_vr_references(vr(at_us, head));
            if let Some(estimate) = &mut before.estimate {
                estimate.reference_snapshot(vr(at_us, head));
            }
            let expected = before.pose(at_us, &sample);
            let packets = pipeline.apply_event(
                at_us,
                at_us,
                &DongleEvent::Pose {
                    tracker: TrackerLabel('A'),
                    sample,
                },
            );
            pipeline.learn_estimate_after_send();
            let Payload::Pose(actual) = packets.last().unwrap().payload else {
                panic!("a routed report must send a pose");
            };
            (status, expected, actual)
        })
        .collect();
    (poses, pipeline)
}

fn configs() -> Vec<RunConfig> {
    let mut configs = Vec::new();
    for mode in [EstimateMode::Hold, EstimateMode::Estimate] {
        for angular_velocity in [AngularVelocity::Local, AngularVelocity::Body] {
            let mut config = RunConfig::default();
            config.estimate = EstimateSettings {
                mode,
                ..config.estimate
            };
            config.bridge.angular_velocity = angular_velocity;
            config.bridge.identify_wait_ms = 0;
            configs.push(config);
        }
    }
    configs
}

#[test]
fn packets_without_state_three_keep_every_byte_in_both_modes() {
    let losses = [
        (4, 200),
        (2, 40),
        (4, 3),
        (1, 2),
        (4, 30),
        (0, 2),
        (-1, 2),
        (2, 60),
        (4, 40),
        (2, 20),
    ];
    for config in configs() {
        let (poses, mut pipeline) = compare(config, &losses, Quat::IDENTITY);
        for (index, (status, before, after)) in poses.into_iter().enumerate() {
            assert_eq!(
                encoded(after),
                encoded(before),
                "report {index}, status {status}: {after:?} != {before:?}"
            );
        }
        if config.estimate.mode == EstimateMode::Estimate {
            // The corpus is only useful if it reaches estimation and recovery.
            let counts = pipeline.estimate_counts().unwrap();
            assert!(
                counts.ridge_starts > 0 && counts.recoveries > 0,
                "{counts:?}"
            );
        }
        assert!(pipeline.take_rotation_only_logs().is_empty());
    }
}

#[test]
fn state_three_changes_only_the_orientation_and_what_follows_from_it() {
    let losses = [
        (4, 30),
        (3, 40),
        (4, 40),
        (2, 60),
        (3, 20),
        (1, 3),
        (3, 5),
        (2, 40),
        (4, 30),
        (2, 20),
    ];
    for mut config in configs() {
        // In "hold" the origin offset turns with the orientation. Leave it out
        // here; the integration tests cover it.
        if config.estimate.mode == EstimateMode::Hold {
            config.body_origin = BodyOrigin::Dongle;
        }
        let (poses, mut pipeline) = compare(config, &losses, Quat::yaw(3.0));
        let mut linked = false;
        let mut changed = 0;
        for (index, (status, before, after)) in poses.into_iter().enumerate() {
            linked = match status {
                2 => false,
                3 => true,
                _ => linked,
            };
            let mut expected = before;
            if linked {
                changed += usize::from(after.rotation != before.rotation);
                expected.rotation = after.rotation;
                if config.bridge.angular_velocity == AngularVelocity::Body {
                    expected.angular_velocity = after.angular_velocity;
                }
            }
            assert_eq!(
                encoded(after),
                encoded(expected),
                "report {index}, status {status}: {after:?} != {before:?}"
            );
        }
        // Every report of state 3, and of the state 4 that follows it.
        assert_eq!(changed, 40 + 40 + 20 + 5);
        assert_eq!(pipeline.take_rotation_only_logs().len(), 2);
    }
}
