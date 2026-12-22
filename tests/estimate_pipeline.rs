use std::num::NonZeroU32;

use openut::config::{
    AngularVelocity, EstimateGate, EstimateMethod, EstimateMode, EstimateReport, EstimateSettings,
    RunConfig,
};
use openut::motion_record::{DeviceClass, Est, Vr, VrDevice};
use openut::run::pipeline::Pipeline;
use openut_bridge::{Packet, Payload, Pose as BridgePose, TrackingState};
use openut_dongle::decode::{DongleEvent, PoseSample};
use openut_dongle::record::TrackerLabel;
use openut_space::{AxisMap, BodyOrigin, BodyRotation, Calibration, Pose, Quat, Vec3};

const TRAIN_SAMPLES: u64 = 3_000;

#[derive(Default)]
struct FakeBridge {
    sent: usize,
    last: Vec<u8>,
}

impl FakeBridge {
    fn send(&mut self, packet: &Packet) {
        self.last = openut_bridge::encode(packet).expect("valid synthetic bridge packet");
        assert_eq!(openut_bridge::decode(&self.last).unwrap(), *packet);
        self.sent += 1;
    }
}

fn settings(report: EstimateReport) -> EstimateSettings {
    EstimateSettings {
        mode: EstimateMode::Estimate,
        report,
        runaway: false,
        // Keep report and reference regressions on their original model path.
        method: EstimateMethod::Joint,
        gate: EstimateGate::Score,
        ..EstimateSettings::default()
    }
}

fn pipeline_with_settings(estimate: EstimateSettings, calibrated: bool) -> Pipeline {
    let mut pipeline = Pipeline::new(
        NonZeroU32::new(17).unwrap(),
        0,
        AxisMap::IDENTITY,
        BodyRotation::IDENTITY,
    )
    .with_body_origin(BodyOrigin::Dongle)
    .with_identify_wait_ms(0)
    .with_prediction(true, 0)
    .with_angular_velocity(AngularVelocity::Local)
    .with_estimation(estimate);
    if calibrated {
        pipeline.set_calibration(AxisMap::IDENTITY, Calibration::IDENTITY);
    }
    pipeline
}

fn rx(angle: f64) -> Quat {
    let (s, c) = (angle * 0.5).sin_cos();
    Quat::new(c, s, 0.0, 0.0)
}

// Independent head turns and modest torso bends identify the same synthetic
// neck/chest geometry used to qualify the pure estimator's production defaults.
fn body(t: f64) -> (Pose, Pose) {
    let torso = Quat::yaw(0.8 * (t * 0.12).sin())
        * rx(std::f64::consts::PI / 12.0 * (1.0 + (t * 0.23).sin()));
    let head = torso * Quat::yaw(0.9 * (t * 0.31).sin()) * rx(0.65 * (t * 0.19).sin());
    let p = Vec3::new(
        0.4 * (t * 0.18).sin(),
        1.65 + 0.2 * (t * 0.11).sin(),
        0.3 * (t * 0.15).sin(),
    );
    let tracker =
        p + head.rotate(Vec3::new(0.0, -0.10, 0.08)) + torso.rotate(Vec3::new(0.0, -0.25, 0.10));
    (
        Pose {
            position: tracker,
            rotation: torso,
        },
        Pose {
            position: p,
            rotation: head,
        },
    )
}

fn vr(at_us: u64, hmd: Pose) -> Vr {
    let mut hmd = VrDevice::new(0, DeviceClass::Hmd, None, true, true, 200).with_pose(
        [hmd.position.x, hmd.position.y, hmd.position.z].map(|v| v as f32),
        [
            hmd.rotation.w,
            hmd.rotation.x,
            hmd.rotation.y,
            hmd.rotation.z,
        ]
        .map(|v| v as f32),
    );
    hmd.worn = Some(true);
    Vr {
        t: at_us,
        dev: vec![hmd],
    }
}

fn event(label: char, sequence: u8, status: i8, value: Pose) -> DongleEvent {
    DongleEvent::Pose {
        tracker: TrackerLabel(label),
        sample: PoseSample {
            sequence,
            tracking_status: status,
            position_m: [value.position.x, value.position.y, value.position.z].map(|v| v as f32),
            rotation_wxyz: [
                value.rotation.w,
                value.rotation.x,
                value.rotation.y,
                value.rotation.z,
            ]
            .map(|v| v as f32),
            buttons_raw: 0,
            velocity_m_s: [0.04, 0.0, 0.0],
            angular_velocity_rad_s: [0.25, -0.5, 1.0],
            unknown_34_35: [0; 2],
            tracking_flags: 0,
            extra: Vec::new(),
        },
    }
}

fn send(
    pipeline: &mut Pipeline,
    bridge: &mut FakeBridge,
    at_us: u64,
    input: DongleEvent,
    learn: bool,
) -> (BridgePose, Vec<Est>) {
    let packets = pipeline.apply_event(at_us, at_us + 31, &input);
    let output = packets
        .iter()
        .find_map(|packet| match packet.payload {
            Payload::Pose(pose) => Some(pose),
            _ => None,
        })
        .expect("synthetic tracker has a routed pose");
    for packet in &packets {
        bridge.send(packet);
    }
    if learn {
        pipeline.learn_estimate_after_send();
    }
    (output, pipeline.take_estimate_events())
}

fn train(
    report: EstimateReport,
    calibrated: bool,
    learn: bool,
) -> (Pipeline, FakeBridge, BridgePose) {
    train_with_settings(settings(report), calibrated, learn)
}

fn train_with_settings(
    estimate: EstimateSettings,
    calibrated: bool,
    learn: bool,
) -> (Pipeline, FakeBridge, BridgePose) {
    let mut pipeline = pipeline_with_settings(estimate, calibrated);
    let mut bridge = FakeBridge::default();
    let mut last = None;
    for i in 0..TRAIN_SAMPLES {
        let at = i * 100_000;
        let (tracker, hmd) = body(at as f64 / 1_000_000.0);
        pipeline.observe_vr_references(vr(at, hmd));
        let (output, _) = send(
            &mut pipeline,
            &mut bridge,
            at,
            event('A', i as u8, 2, tracker),
            learn,
        );
        assert_eq!(output.state, TrackingState::Tracked);
        assert_eq!(output.angular_velocity, [0.25, -0.5, 1.0]);
        last = Some(output);
    }
    (pipeline, bridge, last.unwrap())
}

fn position(pose: BridgePose) -> Vec3 {
    let [x, y, z] = pose.position.map(f64::from);
    Vec3::new(x, y, z)
}

#[test]
fn preparing_poses_does_not_learn_until_the_bridge_send_has_completed() {
    let (prepared_only, sent_only, _) = train(EstimateReport::RotationOnly, true, false);
    assert!(sent_only.sent >= TRAIN_SAMPLES as usize);
    assert_eq!(prepared_only.estimate_counts().unwrap().ready_pairs, 0);
    let (learned, bridge, _) = train(EstimateReport::RotationOnly, true, true);
    assert!(bridge.sent >= TRAIN_SAMPLES as usize);
    assert!(learned.estimate_counts().unwrap().ready_pairs >= 1);
}

#[test]
fn hmd_motion_moves_loss_output_with_zero_velocity_and_recovers_smoothly() {
    for (estimate, expected_state) in [
        (
            settings(EstimateReport::RotationOnly),
            TrackingState::RotationOnly,
        ),
        (
            RunConfig::parse("").unwrap().estimate,
            TrackingState::Tracked,
        ),
    ] {
        let turn = estimate.gate == EstimateGate::Turn;
        let (mut pipeline, mut bridge, last) = train_with_settings(estimate, true, true);
        assert!(pipeline.estimate_counts().unwrap().ready_pairs >= 1);
        if turn {
            assert_eq!(estimate.method, EstimateMethod::Ridge);
            assert!(pipeline.estimate_counts().unwrap().ready_ridge_trackers >= 1);
        }
        let (mut tracker, hmd) = body(299.9);
        let loss_rotation = tracker.rotation;
        let mut first = None;
        let mut last_loss = last;
        let mut started = false;
        for i in 0..201 {
            let at = 300_000_000 + i * 10_000;
            if turn && i > 0 {
                tracker.rotation = Quat::yaw(0.2) * loss_rotation;
            }
            let shift = Vec3::new(i as f64 * 0.001, 0.0, 0.0);
            pipeline.observe_vr_references(vr(
                at,
                Pose {
                    position: hmd.position + shift,
                    ..hmd
                },
            ));
            let (output, events) = send(
                &mut pipeline,
                &mut bridge,
                at,
                event(
                    'A',
                    i as u8,
                    4,
                    Pose {
                        position: Vec3::new(99.0, 99.0, 99.0),
                        ..tracker
                    },
                ),
                true,
            );
            if turn {
                if i == 0 {
                    assert!(events.iter().any(|event| {
                        event.event == "hold" && event.reason.as_deref() == Some("still")
                    }));
                    assert_eq!(output.position, last.position);
                }
                started |= events.iter().any(|event| {
                    event.event == "resume"
                        && matches!(event.reference.as_deref(), Some("ridge" | "hmd"))
                });
            } else {
                started |= events.iter().any(|event| {
                    event.event == "start" && event.reference.as_deref() == Some("hmd")
                });
            }
            assert_eq!(
                output.state,
                if turn && i == 0 {
                    TrackingState::RotationOnly
                } else {
                    expected_state
                }
            );
            assert_eq!(output.velocity, [0.0; 3]);
            assert_eq!(output.angular_velocity, [0.25, -0.5, 1.0]);
            if turn {
                for (actual, expected) in output.rotation.into_iter().zip([
                    tracker.rotation.w,
                    tracker.rotation.x,
                    tracker.rotation.y,
                    tracker.rotation.z,
                ]) {
                    assert!((f64::from(actual) - expected).abs() < 1e-6);
                }
            } else {
                assert_eq!(output.rotation, last.rotation);
            }
            first.get_or_insert(output);
            last_loss = output;
        }
        assert!(started);
        assert!((position(first.unwrap()) - position(last)).norm() < 0.001);
        let displacement = position(last_loss) - position(last);
        assert!(
            displacement.x > 0.15 && displacement.x < 0.25,
            "{displacement:?}"
        );
        assert!(displacement.y.abs() < 0.03 && displacement.z.abs() < 0.03);

        let measured = Pose {
            position: tracker.position + Vec3::new(0.5, 0.0, 0.0),
            ..tracker
        };
        let mut recovered = false;
        let mut tracked = false;
        let mut previous = last_loss;
        let mut last_output = last_loss;
        for i in 0..121 {
            let at = 302_010_000 + i * 10_000;
            pipeline.observe_vr_references(vr(
                at,
                Pose {
                    position: hmd.position + Vec3::new(0.2, 0.0, 0.0),
                    ..hmd
                },
            ));
            let (output, events) = send(
                &mut pipeline,
                &mut bridge,
                at,
                event('A', i as u8, 2, measured),
                true,
            );
            recovered |= events.iter().any(|event| event.event == "recover");
            tracked |= events.iter().any(|event| event.event == "tracked");
            assert_eq!(output.state, TrackingState::Tracked);
            assert_eq!(output.angular_velocity, last.angular_velocity);
            if !tracked {
                assert_eq!(output.velocity, [0.0; 3]);
            }
            assert!(
                (position(output) - position(previous)).norm() <= 0.041,
                "recovery step jumped"
            );
            previous = output;
            last_output = output;
        }
        assert!(recovered && tracked);
        assert!((position(last_output) - measured.position).norm() < 1e-6);
        assert_eq!(pipeline.estimate_counts().unwrap().starts, u64::from(!turn));
        assert_eq!(
            pipeline.estimate_counts().unwrap().still_holds,
            u64::from(turn)
        );
        assert_eq!(
            pipeline.estimate_counts().unwrap().still_resumes,
            u64::from(turn)
        );
        assert_eq!(pipeline.estimate_counts().unwrap().recoveries, 1);
    }
}

#[test]
fn calibration_is_required_even_with_a_fresh_moving_hmd() {
    let (mut pipeline, mut bridge, last) =
        train_with_settings(RunConfig::parse("").unwrap().estimate, false, true);
    assert_eq!(pipeline.estimate_counts().unwrap().ready_pairs, 0);
    let (tracker, hmd) = body(299.9);
    for i in 0..101 {
        let at = 300_000_000 + i * 10_000;
        pipeline.observe_vr_references(vr(
            at,
            Pose {
                position: hmd.position + Vec3::new(i as f64 * 0.01, 0.0, 0.0),
                ..hmd
            },
        ));
        let (output, _) = send(
            &mut pipeline,
            &mut bridge,
            at,
            event('A', i as u8, 4, tracker),
            true,
        );
        assert_eq!(output.position, last.position);
        assert_eq!(output.velocity, [0.0; 3]);
        assert_eq!(output.state, TrackingState::RotationOnly);
    }
    assert_eq!(pipeline.estimate_counts().unwrap().starts, 0);
}

#[test]
fn a_future_vr_read_does_not_hide_the_latest_eligible_older_reference() {
    let (mut pipeline, mut bridge, _) = train(EstimateReport::RotationOnly, true, true);
    let (tracker, hmd) = body(299.9);
    pipeline.observe_vr_references(vr(300_000_000, hmd));
    pipeline.observe_vr_references(vr(
        300_100_000,
        Pose {
            position: hmd.position + Vec3::new(1.0, 0.0, 0.0),
            ..hmd
        },
    ));
    let (_, events) = send(
        &mut pipeline,
        &mut bridge,
        300_050_000,
        event('A', 1, 4, tracker),
        true,
    );
    assert!(
        events
            .iter()
            .any(|event| event.event == "start" && event.reference.as_deref() == Some("hmd"))
    );
    assert!(!events.iter().any(|event| event.event == "hold"));
}

#[test]
fn calibration_space_changes_and_reconnections_discard_learned_pairs() {
    for reason in ["calibration", "space_change", "reconnect"] {
        let (mut pipeline, mut bridge, _) = train(EstimateReport::RotationOnly, true, true);
        assert!(pipeline.estimate_counts().unwrap().ready_pairs >= 1);
        let previous = pipeline
            .estimate_counts()
            .unwrap()
            .resets
            .get(reason)
            .copied()
            .unwrap_or(0);
        match reason {
            "calibration" => pipeline.set_calibration(
                AxisMap::IDENTITY,
                Calibration {
                    translation: Vec3::new(0.01, 0.0, 0.0),
                    ..Calibration::IDENTITY
                },
            ),
            "space_change" => pipeline.mark_motion_space_change(),
            "reconnect" => {
                let _ = pipeline.apply_event(
                    300_000_000,
                    300_000_000,
                    &DongleEvent::Pair {
                        tracker: TrackerLabel('A'),
                        unpaired: true,
                    },
                );
                let _ = pipeline.apply_event(
                    300_000_001,
                    300_000_001,
                    &DongleEvent::Pair {
                        tracker: TrackerLabel('A'),
                        unpaired: false,
                    },
                );
            }
            _ => unreachable!(),
        }
        assert_eq!(
            pipeline.estimate_counts().unwrap().ready_pairs,
            0,
            "{reason}"
        );
        assert!(
            pipeline
                .estimate_counts()
                .unwrap()
                .resets
                .get(reason)
                .copied()
                .unwrap_or(0)
                > previous,
            "{reason}"
        );
        let (tracker, hmd) = body(299.9);
        pipeline.observe_vr_references(vr(300_010_000, hmd));
        let (_, events) = send(
            &mut pipeline,
            &mut bridge,
            300_010_000,
            event('A', 1, 4, tracker),
            true,
        );
        assert!(
            !events.iter().any(|event| event.event == "start"),
            "{reason}"
        );
    }
}

#[test]
fn an_estimated_tracker_is_never_a_reference_even_when_reported_as_tracked() {
    // Both trackers share the head joint but have independent body rotations.
    // A tracked A is therefore a usable reference for B; an estimated A must
    // never teach or supply that same pair even though its wire state is 0.
    let second_tracker = |t: f64, head: Pose| {
        let rotation = Quat::yaw(0.65 * (t * 0.17).sin()) * rx(0.55 * (t * 0.29).sin());
        Pose {
            position: head.position
                + head.rotation.rotate(Vec3::new(0.0, -0.10, 0.08))
                + rotation.rotate(Vec3::new(0.15, -0.18, 0.12)),
            rotation,
        }
    };
    for estimated_reference in [false, true] {
        // This isolates reference eligibility from Ridge subset selection and Turn gating.
        let (mut pipeline, mut bridge, _) = train_with_settings(
            RunConfig::parse("[estimate]\nmethod='joint'\ngate='score'\n")
                .unwrap()
                .estimate,
            true,
            true,
        );
        assert_eq!(pipeline.estimate_counts().unwrap().ready_pairs, 1);
        for i in 0..TRAIN_SAMPLES {
            let at = 300_000_000 + i * 100_000;
            let (tracker, hmd) = body(at as f64 / 1_000_000.0);
            pipeline.observe_vr_references(vr(at, hmd));
            let (a, _) = send(
                &mut pipeline,
                &mut bridge,
                at,
                event(
                    'A',
                    i as u8,
                    if estimated_reference { 4 } else { 2 },
                    tracker,
                ),
                true,
            );
            assert_eq!(a.state, TrackingState::Tracked);
            let (b, _) = send(
                &mut pipeline,
                &mut bridge,
                at + 1,
                event(
                    'B',
                    i as u8,
                    2,
                    second_tracker(at as f64 / 1_000_000.0, hmd),
                ),
                true,
            );
            assert_eq!(b.state, TrackingState::Tracked);
        }
        let counts = pipeline.estimate_counts().unwrap();
        if estimated_reference {
            assert!(counts.starts > 0);
            assert_eq!(counts.ready_pairs, 2, "only A/HMD and B/HMD may learn");
        } else {
            assert!(
                counts.ready_pairs > 2,
                "tracked A must teach the positive-control pair"
            );
        }
        let at = 600_010_000;
        let (tracker, hmd) = body(at as f64 / 1_000_000.0);
        pipeline.observe_vr_references(vr(at, hmd));
        let (a, _) = send(
            &mut pipeline,
            &mut bridge,
            at,
            event('A', 0, if estimated_reference { 4 } else { 2 }, tracker),
            true,
        );
        assert_eq!(a.state, TrackingState::Tracked);
        pipeline.observe_vr_references(Vr {
            t: at + 1,
            dev: Vec::new(),
        });
        let (b, events) = send(
            &mut pipeline,
            &mut bridge,
            at + 1,
            event('B', 0, 4, second_tracker(at as f64 / 1_000_000.0, hmd)),
            true,
        );
        if estimated_reference {
            assert_eq!(b.state, TrackingState::RotationOnly);
            assert!(events.iter().any(|event| event.event == "hold"));
            assert!(
                !events.iter().any(|event| event.event == "start"
                    || event.reference.as_deref() == Some("tracker:0"))
            );
        } else {
            assert_eq!(b.state, TrackingState::Tracked);
            assert!(
                events.iter().any(|event| event.event == "start"
                    && event.reference.as_deref() == Some("tracker:0"))
            );
        }
    }
}

fn default_wire(config: RunConfig) -> Vec<String> {
    let mut pipeline =
        Pipeline::from_config(NonZeroU32::new(17).unwrap(), 0, config).with_identify_wait_ms(0);
    pipeline.set_calibration(
        "-z+x+y".parse().unwrap(),
        Calibration {
            yaw_rad: 0.0,
            translation: Vec3::new(-0.125, 0.25, -0.0),
            scale: 1.25,
        },
    );
    let mut output = Vec::new();
    for (n, status) in [2, 2, 4, 3, 2, 0].into_iter().enumerate() {
        let received = 1_000_000 + n as u64 * 10_000;
        let sample = PoseSample {
            sequence: n as u8,
            tracking_status: status,
            position_m: if n == 0 {
                [-0.0, 0.75, -1.5]
            } else {
                [0.5, 1.0, -1.25]
            },
            rotation_wxyz: [0.5, -0.5, 0.5, 0.5],
            buttons_raw: 0,
            velocity_m_s: [0.125, -0.25, 0.5],
            angular_velocity_rad_s: [0.25, -0.5, 1.0],
            unknown_34_35: [0; 2],
            tracking_flags: 0,
            extra: Vec::new(),
        };
        let event = DongleEvent::Pose {
            tracker: TrackerLabel('A'),
            sample,
        };
        for packet in pipeline.apply_event(received, received + 25_000, &event) {
            let bytes = openut_bridge::encode(&packet).unwrap();
            output.push(bytes.iter().map(|byte| format!("{byte:02x}")).collect());
        }
        pipeline.learn_estimate_after_send();
    }
    assert!(pipeline.estimate_counts().is_none());
    output
}

#[test]
fn explicit_hold_matches_the_pre_change_wire_golden() {
    // Captured by compiling unmodified main 4f9ce53daa8b0585a3a5bd34d5638c98881820af.
    // The stream covers tracking, rotation-only, state 3, invalid input, packet
    // sequencing, measured age, axis/body/calibration/origin and velocity paths.
    let golden: Vec<_> = include_str!("fixtures/estimate/default-wire.hex")
        .lines()
        .map(str::to_owned)
        .collect();
    for config in [
        RunConfig::parse("[estimate]\nmode = 'hold'\n").unwrap(),
        RunConfig::parse("[record]\nmotion = false\n[estimate]\nmode = 'hold'\n").unwrap(),
    ] {
        assert_eq!(default_wire(config), golden);
    }
}

#[test]
fn default_report_keeps_untrained_loss_and_state_three_rotation_only() {
    let mut pipeline = pipeline_with_settings(RunConfig::parse("").unwrap().estimate, true);
    let mut bridge = FakeBridge::default();
    let (tracker, hmd) = body(0.0);
    pipeline.observe_vr_references(vr(0, hmd));
    let (invalid, _) = send(
        &mut pipeline,
        &mut bridge,
        0,
        event('A', 0, 4, tracker),
        true,
    );
    assert_eq!(invalid.state, TrackingState::Invalid);
    let (tracked, _) = send(
        &mut pipeline,
        &mut bridge,
        10_000,
        event('A', 1, 2, tracker),
        true,
    );
    let mut moved = tracker;
    moved.position.x += 2.0;
    for (i, status) in [4, 3].into_iter().enumerate() {
        let (held, _) = send(
            &mut pipeline,
            &mut bridge,
            20_000 + i as u64 * 10_000,
            event('A', i as u8 + 2, status, moved),
            true,
        );
        assert_eq!(held.state, TrackingState::RotationOnly);
        assert_eq!(held.position, tracked.position);
        assert_eq!(held.velocity, [0.0; 3]);
    }
}
