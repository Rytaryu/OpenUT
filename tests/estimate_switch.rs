//! Synthetic motion and accepted bridge sends; no device or room recordings.

use std::num::NonZeroU32;

use openut::config::{
    AngularVelocity, EstimateGate, EstimateMethod, EstimateMode, EstimateReport, EstimateSettings,
    RunConfig,
};
use openut::motion_record::{DeviceClass, Est, Vr, VrDevice};
use openut::run::pipeline::Pipeline;
use openut_bridge::{Packet, Payload, Pose as BridgePose, TrackingState};
use openut_dongle::{decode::DongleEvent, decode::PoseSample, record::TrackerLabel};
use openut_space::{AxisMap, BodyOrigin, BodyRotation, Calibration, Pose, Quat, Vec3};

const TRAINING: u64 = 3_000;
const LOSS_AT: u64 = TRAINING * 100_000;

struct Session {
    pipeline: Pipeline,
    wire: Vec<Vec<u8>>,
    last: Option<BridgePose>,
    gate: EstimateGate,
}

impl Session {
    fn new(report: EstimateReport) -> Self {
        Self::with_settings(EstimateSettings {
            mode: EstimateMode::Estimate,
            report,
            runaway: true,
            // Retain the report-specific regressions on their original variant.
            method: EstimateMethod::Joint,
            gate: EstimateGate::Score,
            ..EstimateSettings::default()
        })
    }

    fn defaults() -> Self {
        let estimate = RunConfig::parse("[estimate]\nrunaway = true\n")
            .unwrap()
            .estimate;
        assert_eq!(estimate.method, EstimateMethod::Ridge);
        assert_eq!(estimate.gate, EstimateGate::Turn);
        Self::with_settings(estimate)
    }

    fn with_settings(estimate: EstimateSettings) -> Self {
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
        pipeline.set_calibration(AxisMap::IDENTITY, Calibration::IDENTITY);
        Self {
            pipeline,
            wire: Vec::new(),
            last: None,
            gate: estimate.gate,
        }
    }

    fn accept(&mut self, packets: Vec<Packet>) -> BridgePose {
        let mut output = None;
        for packet in packets {
            let bytes = openut_bridge::encode(&packet).unwrap();
            assert_eq!(openut_bridge::decode(&bytes).unwrap(), packet);
            self.wire.push(bytes);
            if let Payload::Pose(pose) = packet.payload {
                // Production acknowledges only an accepted bridge send.
                self.pipeline.note_pose_delivered(&pose);
                self.last = Some(pose);
                output = Some(pose);
            }
        }
        self.pipeline.learn_estimate_after_send();
        output.expect("synthetic tracker is routed")
    }

    fn frame(&mut self, at: u64, status: i8, tracker: Pose, head: Option<Pose>) -> BridgePose {
        self.pipeline.observe_vr_references(snapshot(at, head));
        let packets = self
            .pipeline
            .apply_event(at, at + 31, &event(at, status, tracker));
        self.accept(packets)
    }

    fn events(&mut self) -> Vec<Est> {
        self.pipeline.take_estimate_events()
    }

    fn switch(&mut self, mode: EstimateMode, at: u64) {
        assert!(self.pipeline.set_estimate_mode(mode, at));
        assert!(!self.pipeline.set_estimate_mode(mode, at));
    }

    fn learn(&mut self, start: u64) {
        for i in 0..TRAINING {
            let at = start + i * 100_000;
            let (tracker, head) = body(at as f64 / 1e6);
            assert_eq!(
                self.frame(at, 2, tracker, Some(head)).state,
                TrackingState::Tracked
            );
            self.events();
        }
        assert!(self.pipeline.estimate_counts().unwrap().ready_pairs > 0);
    }

    fn trained(report: EstimateReport) -> Self {
        let mut session = Self::new(report);
        session.learn(0);
        session
    }

    fn trained_defaults() -> Self {
        let mut session = Self::defaults();
        session.learn(0);
        session
    }

    fn moving_loss(&mut self) -> (Pose, Pose) {
        let (mut tracker, mut head) = body(299.9);
        let loss_rotation = tracker.rotation;
        let before = self.last.unwrap();
        for i in 0..=100 {
            if self.gate == EstimateGate::Turn && i > 0 {
                tracker.rotation = Quat::yaw(0.2) * loss_rotation;
            }
            let mut moved = head;
            moved.position.x += i as f64 * 0.002;
            let output = self.frame(LOSS_AT + i * 10_000, 4, tracker, Some(moved));
            let events = self.events();
            if self.gate == EstimateGate::Turn && i == 0 {
                assert_eq!(output.state, TrackingState::RotationOnly);
                assert_eq!(output.position, before.position);
                assert!(events.iter().any(|event| {
                    event.event == "hold" && event.reason.as_deref() == Some("still")
                }));
            }
        }
        assert!(self.last.unwrap().position[0] - before.position[0] > 0.15);
        let counts = self.pipeline.estimate_counts().unwrap();
        if self.gate == EstimateGate::Turn {
            assert_eq!(counts.still_holds, 1);
            assert_eq!(counts.still_resumes, 1);
        } else {
            assert!(counts.starts > 0);
        }
        head.position.x += 0.2;
        (tracker, head)
    }
}

fn snapshot(t: u64, head: Option<Pose>) -> Vr {
    let dev = head
        .into_iter()
        .map(|head| {
            let mut device = VrDevice::new(0, DeviceClass::Hmd, None, true, true, 200)
                .with_pose(position(head), rotation(head.rotation));
            device.worn = Some(true);
            device
        })
        .collect();
    Vr { t, dev }
}

fn position(pose: Pose) -> [f32; 3] {
    [pose.position.x, pose.position.y, pose.position.z].map(|v| v as f32)
}

fn rotation(q: Quat) -> [f32; 4] {
    [q.w, q.x, q.y, q.z].map(|v| v as f32)
}

fn event(at: u64, status: i8, tracker: Pose) -> DongleEvent {
    DongleEvent::Pose {
        tracker: TrackerLabel('A'),
        sample: PoseSample {
            sequence: (at / 10_000) as u8,
            tracking_status: status,
            position_m: position(tracker),
            rotation_wxyz: rotation(tracker.rotation),
            buttons_raw: 0,
            velocity_m_s: [0.04, 0.0, 0.0],
            angular_velocity_rad_s: [0.25, -0.5, 1.0],
            unknown_34_35: [0; 2],
            tracking_flags: 0,
            extra: Vec::new(),
        },
    }
}

// Two independently moving rotations excite the neck and chest joint model.
fn body(t: f64) -> (Pose, Pose) {
    let pitch = |angle: f64| {
        let (s, c) = (angle * 0.5).sin_cos();
        Quat::new(c, s, 0.0, 0.0)
    };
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

fn assert_held(output: BridgePose, last: BridgePose, input: Pose) {
    assert_eq!(
        output.position, last.position,
        "switch must freeze the accepted pose"
    );
    assert_eq!(output.state, TrackingState::RotationOnly);
    assert_eq!(output.velocity, [0.0; 3]);
    assert_eq!(output.angular_velocity, [0.25, -0.5, 1.0]);
    for (actual, expected) in output.rotation.into_iter().zip(rotation(input.rotation)) {
        assert!((actual - expected).abs() < 1e-6);
    }
    assert_ne!(
        output.rotation, last.rotation,
        "rotation continues during Hold"
    );
}

#[test]
fn disabling_during_tracking_keeps_measured_position_and_following_loss_fixed() {
    let mut session = Session::defaults();
    let (mut tracker, head) = body(1.0);
    let before = session.frame(1_000_000, 2, tracker, Some(head));
    session.switch(EstimateMode::Hold, 1_001_000);
    assert!(session.pipeline.estimate_counts().is_none());
    tracker.rotation = Quat::yaw(0.7);
    let after = session.frame(1_010_000, 2, tracker, Some(head));
    assert_eq!(after.position, before.position);
    assert_eq!(after.position, position(tracker));
    assert_eq!(after.state, TrackingState::Tracked);
    tracker.position.x += 3.0;
    tracker.rotation = Quat::yaw(0.8);
    assert_held(
        session.frame(1_020_000, 4, tracker, Some(head)),
        after,
        tracker,
    );
}

#[test]
fn disabling_estimation_or_reference_hold_freezes_the_last_accepted_send() {
    for (report, lose_reference) in [
        (Some(EstimateReport::RotationOnly), false),
        (Some(EstimateReport::Tracked), false),
        (Some(EstimateReport::RotationOnly), true),
        (None, false),
        (None, true),
    ] {
        let mut session = report.map_or_else(Session::trained_defaults, Session::trained);
        let (mut tracker, mut head) = session.moving_loss();
        if lose_reference {
            let held = session.frame(301_010_000, 4, tracker, None);
            assert_eq!(held.state, TrackingState::RotationOnly);
            assert_eq!(held.velocity, [0.0; 3]);
            assert!(session.events().iter().any(|event| event.event == "hold"));
        }
        let accepted = session.last.unwrap();
        // A prepared packet whose send failed must never become the anchor.
        head.position.x += 0.04;
        session
            .pipeline
            .observe_vr_references(snapshot(301_020_000, Some(head)));
        let unsent =
            session
                .pipeline
                .apply_event(301_020_000, 301_020_031, &event(301_020_000, 4, tracker));
        if !lose_reference {
            let prepared = unsent
                .iter()
                .find_map(|packet| match packet.payload {
                    Payload::Pose(pose) => Some(pose),
                    _ => None,
                })
                .unwrap();
            assert!((prepared.position[0] - accepted.position[0]).abs() > 0.01);
        }
        // A returning reference or available Ridge subset can change the model
        // while preparing this unsent pose. Drain those transitions before OFF.
        let prepared_events = session.events();
        assert!(
            prepared_events.iter().all(|event| {
                session.gate == EstimateGate::Turn
                    && event.t == 301_020_000
                    && event.dev == 0
                    && matches!(event.event.as_str(), "resume" | "switch")
                    && matches!(event.reference.as_deref(), Some("ridge" | "hmd"))
                    && event.reason.is_none()
            }),
            "{prepared_events:?}"
        );
        session.switch(EstimateMode::Hold, 301_021_000);
        assert!(session.pipeline.estimate_counts().is_none());
        tracker.position.x += 8.0;
        tracker.rotation = Quat::yaw(0.7);
        assert_held(
            session.frame(301_030_000, 4, tracker, Some(head)),
            accepted,
            tracker,
        );
        tracker.rotation = Quat::yaw(0.8);
        assert_held(
            session.frame(301_040_000, 4, tracker, Some(head)),
            accepted,
            tracker,
        );
        // Entering state 3 keeps the orientation of the report before it.
        let previous = tracker;
        tracker.rotation = Quat::yaw(0.85);
        assert_held(
            session.frame(301_045_000, 3, tracker, Some(head)),
            accepted,
            previous,
        );
        let restored = session.frame(301_050_000, 2, tracker, Some(head));
        assert_eq!(
            restored.position,
            position(tracker),
            "Hold restores raw state 2 without a blend"
        );
        assert_eq!(restored.state, TrackingState::Tracked);
        assert!(session.events().is_empty());
    }
}

#[test]
fn disabling_runaway_or_raw_two_hold_immediately_matches_normal_hold() {
    for (lose_reference, rapid_toggle) in
        [(false, false), (false, true), (true, false), (true, true)]
    {
        let mut session = Session::trained_defaults();
        let (base, head) = body(299.9);
        let mut runaway = None;
        for i in 0..151 {
            let at = LOSS_AT + i * 10_000;
            let tracker = Pose {
                position: base.position + Vec3::new(i as f64 * 0.02, 0.0, 0.0),
                ..base
            };
            session.frame(at, 2, tracker, Some(head));
            if session
                .events()
                .iter()
                .any(|event| event.event == "runaway")
            {
                runaway = Some((at, tracker));
                break;
            }
        }
        let (mut at, mut tracker) = runaway.expect("synthetic drift reaches the runaway phase");
        assert!(session.pipeline.estimate_counts().unwrap().runaways > 0);
        // The detection frame starts at its input position. Advance the drift
        // so the last estimator output is visibly different from raw tracking.
        assert_eq!(session.last.unwrap().state, TrackingState::Tracked);
        assert_eq!(session.last.unwrap().velocity, [0.0; 3]);
        at += 10_000;
        tracker.position.x += 0.2;
        let estimated = session.frame(at, 2, tracker, Some(head));
        assert_eq!(estimated.state, TrackingState::Tracked);
        assert_eq!(estimated.velocity, [0.0; 3]);
        session.events();
        if lose_reference {
            at += 10_000;
            session.frame(at, 2, tracker, None);
            let events = session.events();
            assert!(events.iter().any(|event| event.event == "hold"));
            assert!(
                events
                    .iter()
                    .any(|event| event.reason.as_deref() == Some("ref_lost"))
            );
            // A stop without a model keeps the state of the estimate.
            assert_eq!(session.last.unwrap().state, TrackingState::Tracked);
        }
        let accepted = session.last.unwrap();
        assert!((accepted.position[0] - position(tracker)[0]).abs() > 0.1);
        // An independent ordinary Hold pipeline defines the expected result.
        let mut baseline = Session::new(EstimateReport::RotationOnly);
        baseline.switch(EstimateMode::Hold, 0);
        baseline.frame(at, 2, tracker, None);
        session.switch(EstimateMode::Hold, at + 1);
        if rapid_toggle {
            session.switch(EstimateMode::Estimate, at + 2);
            assert_eq!(session.pipeline.estimate_counts().unwrap().ready_pairs, 0);
            session.switch(EstimateMode::Hold, at + 3);
        }
        assert!(session.pipeline.estimate_counts().is_none());
        // OFF follows raw state 2 immediately, including a runaway or a Hold
        // caused by reference loss. No old estimator phase may pin these poses.
        for i in 0..=1_000 {
            let next_at = at + 10_000 + i * 10_000;
            tracker.position.x += 0.002;
            tracker.rotation = Quat::yaw(0.7 + i as f64 * 0.002);
            let actual = session.frame(next_at, 2, tracker, None);
            let expected = baseline.frame(next_at, 2, tracker, None);
            assert_eq!(
                actual, expected,
                "first and continuing raw-2 poses use ordinary Hold"
            );
            assert_eq!(actual.position, position(tracker));
            assert_eq!(actual.state, TrackingState::Tracked);
            assert_eq!(actual.velocity, [0.04, 0.0, 0.0]);
        }
        let last_tracked = session.last.unwrap();
        tracker.position.x += 8.0;
        tracker.rotation = Quat::yaw(2.8);
        let held = session.frame(at + 10_020_000, 4, tracker, None);
        assert_eq!(held, baseline.frame(at + 10_020_000, 4, tracker, None));
        assert_held(held, last_tracked, tracker);
    }
}

#[test]
fn rapid_off_on_off_before_another_pose_preserves_the_estimated_anchor() {
    let mut session = Session::trained_defaults();
    let (mut tracker, head) = session.moving_loss();
    let accepted = session.last.unwrap();
    assert!((accepted.position[0] - position(tracker)[0]).abs() > 0.15);
    session.switch(EstimateMode::Hold, 301_001_000);
    session.switch(EstimateMode::Estimate, 301_002_000);
    assert_eq!(session.pipeline.estimate_counts().unwrap().ready_pairs, 0);
    session.switch(EstimateMode::Hold, 301_003_000);
    assert!(session.pipeline.estimate_counts().is_none());
    tracker.rotation = Quat::yaw(0.9);
    assert_held(
        session.frame(301_010_000, 4, tracker, Some(head)),
        accepted,
        tracker,
    );
    let restored = session.frame(301_020_000, 2, tracker, Some(head));
    assert_eq!(restored.position, position(tracker));
    assert_eq!(restored.state, TrackingState::Tracked);
}

#[test]
fn disabling_during_recovery_immediately_uses_the_measured_pose() {
    let mut session = Session::trained_defaults();
    let (mut tracker, head) = session.moving_loss();
    tracker.position.x += 0.8;
    let blended = session.frame(301_010_000, 2, tracker, Some(head));
    assert!(
        session
            .events()
            .iter()
            .any(|event| event.event == "recover")
    );
    assert!((blended.position[0] - position(tracker)[0]).abs() > 0.3);
    assert_eq!(blended.state, TrackingState::Tracked);
    assert_eq!(blended.velocity, [0.0; 3]);
    session.switch(EstimateMode::Hold, 301_011_000);
    let output = session.frame(301_020_000, 2, tracker, Some(head));
    assert_eq!(output.position, position(tracker));
    assert_eq!(output.state, TrackingState::Tracked);
    assert_eq!(output.velocity, [0.04, 0.0, 0.0]);
}

#[test]
fn enabling_during_loss_starts_with_no_models_and_relearns_before_estimating() {
    let mut session = Session::trained_defaults();
    let (mut tracker, mut head) = session.moving_loss();
    let accepted = session.last.unwrap();
    session.switch(EstimateMode::Hold, 301_001_000);
    tracker.rotation = Quat::yaw(0.9);
    assert_held(
        session.frame(301_010_000, 4, tracker, Some(head)),
        accepted,
        tracker,
    );
    session.switch(EstimateMode::Estimate, 301_011_000);
    assert_eq!(session.pipeline.estimate_counts().unwrap().ready_pairs, 0);
    head.position.x += 0.5;
    tracker.rotation = Quat::yaw(1.0);
    let output = session.frame(301_020_000, 4, tracker, Some(head));
    assert_held(output, accepted, tracker);
    assert!(!session.events().iter().any(|event| event.event == "start"));
    assert_eq!(session.pipeline.estimate_counts().unwrap().ready_pairs, 0);
    session.learn(302_000_000);
    let (mut tracker, head) = body(601.9);
    let before_loss = session.last.unwrap();
    let held = session.frame(602_000_000, 4, tracker, Some(head));
    assert_eq!(held.state, TrackingState::RotationOnly);
    assert_eq!(held.position, before_loss.position);
    assert!(
        session
            .events()
            .iter()
            .any(|event| { event.event == "hold" && event.reason.as_deref() == Some("still") })
    );
    tracker.rotation = Quat::yaw(0.2) * tracker.rotation;
    let resumed = session.frame(602_010_000, 4, tracker, Some(head));
    assert_eq!(resumed.state, TrackingState::Tracked);
    assert!(session.events().iter().any(|event| {
        event.event == "resume" && matches!(event.reference.as_deref(), Some("ridge" | "hmd"))
    }));
}

fn record_frame(
    session: &mut Session,
    rows: &mut Vec<openut::motion_record::Row>,
    at: u64,
    status: i8,
    tracker_pose: Pose,
    head: Pose,
) -> BridgePose {
    use openut::motion_record::{Pose as RecordedPose, Row};
    rows.push(Row::Vr(snapshot(at, Some(head))));
    let output = session.frame(at, status, tracker_pose, Some(head));
    let DongleEvent::Pose { tracker, sample } = event(at, status, tracker_pose) else {
        unreachable!("synthetic pose event")
    };
    rows.push(Row::Pose(RecordedPose::from_sample(
        at,
        tracker,
        Some(output.device),
        &sample,
        Some(&output),
    )));
    session.events();
    output
}

fn replay_recording(bytes: &[u8]) -> Vec<Vec<u8>> {
    use openut::motion_record::{Reader, Row};
    let mut reader = Reader::from_reader(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut session = Session::new(EstimateReport::RotationOnly);
    let mut settings = 0;
    let mut poses = 0;
    for record in reader.by_ref() {
        let record = record.unwrap();
        match record.row {
            Row::Header(header) => {
                assert_eq!(header.version, 1);
                assert_eq!(header.settings.estimate_mode, EstimateMode::Estimate);
                session = Session::with_settings(EstimateSettings {
                    history: true,
                    mode: header.settings.estimate_mode,
                    report: header.settings.estimate_report,
                    runaway: header.settings.estimate_runaway,
                    method: header.settings.estimate_method,
                    gate: header.settings.estimate_gate,
                    turn_torso_deg: header.settings.estimate_turn_torso_deg,
                    turn_foot_deg: header.settings.estimate_turn_foot_deg,
                    turn_undecided_deg: header.settings.estimate_turn_undecided_deg,
                });
            }
            Row::Vr(vr) => session.pipeline.observe_vr_references(vr),
            Row::Setting(setting) => {
                session.switch(setting.estimate_mode, setting.t);
                if setting.estimate_mode == EstimateMode::Estimate {
                    assert_eq!(session.pipeline.estimate_counts().unwrap().ready_pairs, 0);
                }
                settings += 1;
            }
            Row::Pose(pose) => {
                assert!(
                    record.space.is_some(),
                    "replayed poses retain their transform"
                );
                let sample = PoseSample {
                    sequence: pose.seq,
                    tracking_status: pose.st,
                    position_m: pose.p.unwrap(),
                    rotation_wxyz: pose.q.unwrap(),
                    buttons_raw: 0,
                    velocity_m_s: pose.v.unwrap(),
                    angular_velocity_rad_s: pose.w.unwrap(),
                    unknown_34_35: pose.tt.to_le_bytes(),
                    tracking_flags: pose.fl,
                    extra: Vec::new(),
                };
                let packets = session.pipeline.apply_event(
                    pose.t,
                    pose.t + 31,
                    &DongleEvent::Pose {
                        tracker: TrackerLabel(pose.slot),
                        sample,
                    },
                );
                let output = session.accept(packets);
                let recorded = pose.out.unwrap();
                assert_eq!(recorded.p, Some(output.position));
                assert_eq!(recorded.q, Some(output.rotation));
                assert_eq!(recorded.s, output.state as u8);
                session.events();
                poses += 1;
            }
            Row::Space(_) => {}
            _ => panic!("unexpected row in the synthetic recording"),
        }
    }
    assert_eq!(settings, 2);
    assert_eq!(poses, TRAINING + 103);
    assert_eq!(reader.stats().malformed_lines, 0);
    assert_eq!(reader.stats().unknown_types, 0);
    assert_eq!(reader.stats().unknown_fields, 0);
    assert_eq!(reader.stats().unknown_transform_poses, 0);
    session.wire
}

fn recorded_switch_wire(source: &str, expected_report: EstimateReport) -> Vec<Vec<u8>> {
    use openut::motion_record::{Header, Row, Setting, Settings, SpaceCause};
    let config = RunConfig::parse(source).unwrap();
    let mut session = Session::with_settings(config.estimate);
    let mut rows = vec![
        Row::Header(Header::new(
            "synthetic",
            "synthetic".into(),
            0,
            None,
            Settings {
                send_velocity: true,
                angular_velocity: openut::motion_record::AngularVelocity::Local,
                extra_prediction_ms: 0,
                stop_horizon_ms: 0,
                estimate_mode: config.estimate.mode,
                estimate_report: config.estimate.report,
                estimate_runaway: config.estimate.runaway,
                estimate_method: config.estimate.method,
                estimate_gate: config.estimate.gate,
                estimate_turn_torso_deg: config.estimate.turn_torso_deg,
                estimate_turn_foot_deg: config.estimate.turn_foot_deg,
                estimate_turn_undecided_deg: config.estimate.turn_undecided_deg,
            },
        )),
        Row::Space(session.pipeline.motion_space(0, SpaceCause::Start)),
    ];
    let header = serde_json::to_value(&rows[0]).unwrap();
    assert_eq!(
        header["settings"]["estimate_method"],
        if config.estimate.method == EstimateMethod::Ridge {
            "ridge"
        } else {
            "joint"
        }
    );
    assert_eq!(
        header["settings"]["estimate_gate"],
        if config.estimate.gate == EstimateGate::Turn {
            "turn"
        } else {
            "score"
        }
    );
    assert_eq!(
        header["settings"]["estimate_report"],
        match expected_report {
            EstimateReport::Tracked => "tracked",
            EstimateReport::RotationOnly => "rotation_only",
        }
    );
    for i in 0..TRAINING {
        let at = i * 100_000;
        let (tracker, head) = body(at as f64 / 1e6);
        record_frame(&mut session, &mut rows, at, 2, tracker, head);
    }
    assert!(session.pipeline.estimate_counts().unwrap().ready_pairs > 0);
    let (mut tracker, mut head) = body(299.9);
    let loss_rotation = tracker.rotation;
    let tracked = session.last.unwrap();
    for i in 0..=100 {
        if config.estimate.gate == EstimateGate::Turn && i > 0 {
            tracker.rotation = Quat::yaw(0.2) * loss_rotation;
        }
        let mut moved = head;
        moved.position.x += i as f64 * 0.002;
        record_frame(
            &mut session,
            &mut rows,
            LOSS_AT + i * 10_000,
            4,
            tracker,
            moved,
        );
    }
    let recorded_loss: Vec<_> = rows
        .iter()
        .filter_map(|row| match row {
            Row::Pose(pose) if pose.st == 4 => Some(pose),
            _ => None,
        })
        .collect();
    assert_eq!(recorded_loss.len(), 101);
    for (i, pose) in recorded_loss.into_iter().enumerate() {
        assert_eq!(
            pose.out.as_ref().unwrap().s,
            match (
                config.estimate.gate == EstimateGate::Turn && i == 0,
                expected_report
            ) {
                (true, _) => 1,
                (false, EstimateReport::Tracked) => 0,
                (false, EstimateReport::RotationOnly) => 1,
            }
        );
    }
    let anchor = session.last.unwrap();
    assert!(anchor.position[0] - tracked.position[0] > 0.15);
    for (i, mode) in [EstimateMode::Hold, EstimateMode::Estimate]
        .into_iter()
        .enumerate()
    {
        let at = 301_010_000 + i as u64 * 10_000;
        rows.push(Row::Setting(Setting {
            t: at,
            estimate_mode: mode,
        }));
        session.switch(mode, at);
        tracker.rotation = Quat::yaw(0.7 + i as f64 * 0.1);
        head.position.x += 0.3;
        let output = record_frame(&mut session, &mut rows, at, 4, tracker, head);
        assert_held(output, anchor, tracker);
    }
    let mut bytes = Vec::new();
    for row in rows {
        serde_json::to_writer(&mut bytes, &row).unwrap();
        bytes.push(b'\n');
    }
    assert_eq!(replay_recording(&bytes), session.wire);
    assert_eq!(replay_recording(&bytes), session.wire);
    session.wire
}

#[test]
fn recorded_switches_replay_through_the_reader_and_pipeline_with_identical_wire() {
    for (source, expected_report) in [
        ("[estimate]\nrunaway = true\n", EstimateReport::Tracked),
        (
            "[estimate]\nrunaway = true\nreport = 'rotation_only'\nmethod = 'joint'\ngate = 'score'\n",
            EstimateReport::RotationOnly,
        ),
    ] {
        recorded_switch_wire(source, expected_report);
    }
}
