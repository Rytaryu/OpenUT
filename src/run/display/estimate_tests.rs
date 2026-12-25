//! Acceptance tests replaying synthetic reports through the live display path.

use std::cell::RefCell;
use std::io::{self, Cursor};
use std::num::NonZeroU32;
use std::rc::Rc;

use crate::bridge_out::{BridgeOut, DatagramSink};
use crate::config::{
    AngularVelocity, EstimateGate, EstimateMethod, EstimateMode, EstimateReport, EstimateSettings,
};
use crate::motion_record::{DeviceClass, Vr, VrDevice};
use crate::run::{latency::PoseLatency, pipeline::Pipeline, send_measured_packet};
use openut_bridge::{Payload, Pose as BridgePose};
use openut_core::display::{DeviceRow, Overall, UserState};
use openut_dongle::record::{Device, Header, Mode, RawReport, Record, RecordReader, RecordWriter};
use openut_space::{AxisMap, BodyOrigin, BodyRotation, Calibration, Pose, Quat, Vec3};

use super::{TrackingDisplay, input::TrackerEvents};

const SEED: &str =
    include_str!("../../../crates/openut-runtime/tests/fixtures/k4-host-wifi/dongle.jsonl");
const CLIENT_SERIAL: &str = "SYNTHETIC_Z_CLIENT_9002";
const HOST_SERIAL: &str = "SYNTHETIC_A_HOST_1001";
const START_US: u64 = 2_000_000;
const TRAIN_SAMPLES: u64 = 3_000;
const LOSS_US: u64 = START_US + TRAIN_SAMPLES * 100_000;

#[derive(Clone, Default)]
struct FakeSink(Rc<RefCell<Vec<Vec<u8>>>>, Rc<RefCell<Vec<&'static str>>>);

impl DatagramSink for FakeSink {
    fn try_send(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let packet = openut_bridge::decode(bytes).expect("valid synthetic outgoing packet");
        self.0.borrow_mut().push(bytes.to_vec());
        if matches!(packet.payload, Payload::Pose(_)) {
            self.1.borrow_mut().push("send");
        }
        Ok(bytes.len())
    }
}

struct Session {
    pipeline: Pipeline,
    input: TrackerEvents,
    display: TrackingDisplay,
    bridge: BridgeOut<FakeSink>,
    sink: FakeSink,
    latency: PoseLatency,
    project: bool,
    last: Option<BridgePose>,
}

impl Session {
    fn new(mode: EstimateMode, project: bool, runaway: bool) -> Self {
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
        .with_estimation(EstimateSettings {
            mode,
            report: EstimateReport::RotationOnly,
            runaway,
            // Display projection is independent of the estimator's default variant.
            method: EstimateMethod::Joint,
            gate: EstimateGate::Score,
            ..EstimateSettings::default()
        });
        pipeline.set_calibration(AxisMap::IDENTITY, Calibration::IDENTITY);
        let sink = FakeSink::default();
        let mut input = TrackerEvents::new();
        input.enable_pairing();
        let mut display = TrackingDisplay::new();
        display.apply(0, input.start(0));
        input.set_pairing_allowed(0, Ok(()));
        let mut session = Self {
            pipeline,
            input,
            display,
            bridge: BridgeOut::with_sink(sink.clone()),
            sink,
            latency: PoseLatency::new(0),
            project,
            last: None,
        };
        for report in seed_reports() {
            session.report(&report);
        }
        let mut host = pose_report(1_700_000, 2, body(0.0).0);
        host.bytes[4] = 0xa2;
        host.bytes[8] = 1;
        session.report(&host);
        session
    }

    fn report(&mut self, report: &RawReport) {
        let packets = self.pipeline.report(report, report.mono_us + 31);
        self.display
            .apply(report.mono_us / 1_000, self.input.report(report));
        for packet in packets {
            let before = self.sink.0.borrow().len();
            send_measured_packet(
                &mut self.bridge,
                &packet,
                report.mono_us,
                &mut self.pipeline,
                &mut self.latency,
                None,
                self.project.then_some(&mut self.display),
            );
            assert_eq!(self.sink.0.borrow().len(), before + 1);
            if let Payload::Pose(pose) = packet.payload {
                self.last = Some(pose);
            }
        }
        if self.project {
            self.display.update_estimation(
                self.pipeline.estimating_slots(),
                self.pipeline.runaway_slots(),
            );
        }
    }

    fn frame(&mut self, at_us: u64, status: u8, tracker: Pose, head: Pose) {
        self.reference(at_us, head, true);
        self.report(&pose_report(at_us, status, tracker));
    }

    fn reference(&mut self, at_us: u64, head: Pose, valid: bool) {
        self.pipeline
            .observe_vr_references(reference(at_us, head, valid));
    }

    fn train(&mut self) {
        for i in 0..TRAIN_SAMPLES {
            let (tracker, head) = body(i as f64 / 10.0);
            self.frame(START_US + i * 100_000, 2, tracker, head);
            self.pipeline.take_estimate_events();
        }
        assert!(self.pipeline.estimate_counts().unwrap().ready_pairs > 0);
        assert!(!self.client().position_estimated);
    }

    fn client(&self) -> DeviceRow {
        self.display
            .model()
            .devices
            .into_iter()
            .find(|row| row.serial.as_ref().is_some_and(|s| s.0 == CLIENT_SERIAL))
            .expect("raw reports produced the client row")
    }

    fn assert_status(&self, estimated: bool, status: &str) {
        assert_eq!(self.client().position_estimated, estimated);
        assert!(
            self.display
                .lines()
                .iter()
                .any(|line| { line.contains("9002") && line.ends_with(status) }),
            "expected {status}, got {:?}",
            self.display.lines()
        );
    }
}

fn seed_reports() -> Vec<RawReport> {
    let mut reader = RecordReader::new(Cursor::new(SEED)).unwrap();
    let mut reports = Vec::new();
    while let Some(record) = reader.read_record().unwrap() {
        let Record::Input(report) = record else {
            panic!("synthetic seed contains received reports only")
        };
        let serial = match report.mono_us {
            40_000 => Some((30_000, HOST_SERIAL)),
            1_250_000 => Some((1_220_000, CLIENT_SERIAL)),
            _ => None,
        };
        if let Some((at, serial)) = serial {
            let text = format!("NADS{serial}");
            let mut bytes = report.bytes[..11].to_vec();
            bytes.push(u8::try_from(text.len()).unwrap());
            bytes.extend_from_slice(text.as_bytes());
            reports.push(RawReport {
                mono_us: at,
                wall_ms: (at / 1_000) as i64,
                bytes,
            });
        }
        reports.push(report);
    }
    reports
}

// All input endpoints and identities are synthetic. This encoder exists only
// to exercise Decoder -> Pipeline and TrackerEvents with the same raw bytes.
fn pose_report(at_us: u64, status: u8, pose: Pose) -> RawReport {
    let mut sample = [0_u8; 37];
    sample[0] = (at_us / 10_000) as u8;
    for (i, value) in [pose.position.x, pose.position.y, pose.position.z]
        .map(|v| v as f32)
        .into_iter()
        .enumerate()
    {
        sample[2 + i * 4..6 + i * 4].copy_from_slice(&value.to_le_bytes());
    }
    for (i, value) in [
        pose.rotation.x,
        pose.rotation.y,
        pose.rotation.z,
        pose.rotation.w,
    ]
    .into_iter()
    .enumerate()
    {
        sample[14 + i * 2..16 + i * 2].copy_from_slice(&half(value as f32).to_le_bytes());
    }
    sample[36] = status;
    let mut bytes = vec![0x28, 0, 0, 0, 0xa1, 0, 0, 0, 2, 0x10, 1, 37];
    bytes.extend_from_slice(&sample);
    RawReport {
        mono_us: at_us,
        wall_ms: (at_us / 1_000) as i64,
        bytes,
    }
}

fn half(value: f32) -> u16 {
    // Synthetic rotations are finite and within [-1, 1]. Round by searching
    // the binary16 magnitude lattice, using the production decoder's converter.
    assert!(value.is_finite() && value.abs() <= 1.0);
    let sign = if value.is_sign_negative() { 0x8000 } else { 0 };
    let magnitude = value.abs();
    let mut low = 0_u16;
    let mut high = 0x3c00_u16;
    while low < high {
        let middle = low + (high - low) / 2;
        if openut_dongle::half::to_f32(middle) < magnitude {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    let rounded = if low > 0
        && (magnitude - openut_dongle::half::to_f32(low - 1)).abs()
            < (openut_dongle::half::to_f32(low) - magnitude).abs()
    {
        low - 1
    } else {
        low
    };
    sign | rounded
}

fn reference(at_us: u64, head: Pose, valid: bool) -> Vr {
    let mut head = VrDevice::new(0, DeviceClass::Hmd, None, true, valid, 200).with_pose(
        [head.position.x, head.position.y, head.position.z].map(|v| v as f32),
        [
            head.rotation.w,
            head.rotation.x,
            head.rotation.y,
            head.rotation.z,
        ]
        .map(|v| v as f32),
    );
    head.worn = Some(true);
    Vr {
        t: at_us,
        dev: vec![head],
    }
}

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

#[test]
fn first_loss_updates_only_its_row_after_send_and_recovery_does_not_wait_for_blending() {
    let mut session = Session::new(EstimateMode::Estimate, true, false);
    session.train();
    let before = session.display.model();
    let other_before = before
        .devices
        .iter()
        .find(|r| r.serial.as_ref().unwrap().0 == HOST_SERIAL)
        .unwrap();
    let (tracker, head) = body(299.9);
    session.frame(LOSS_US, 4, tracker, head);
    session.assert_status(true, "位置を推定中");
    let first = session.display.model();
    assert_eq!(session.client().state, Some(UserState::Waiting));
    assert_eq!(first.overall, Overall::Waiting);
    assert_eq!(session.client().tracking_loss_ms, None);
    assert_eq!(
        first
            .devices
            .iter()
            .find(|r| r.serial.as_ref().unwrap().0 == HOST_SERIAL)
            .unwrap(),
        other_before
    );
    assert_eq!(session.pipeline.estimating_slots().collect::<Vec<_>>(), [1]);
    let calibration = session
        .display
        .calibration_rows(&session.input.pairing_view());
    assert_eq!(
        calibration
            .iter()
            .find(|r| r.slot == Some(1))
            .unwrap()
            .state,
        Some(UserState::Waiting)
    );
    for i in 1..=600 {
        session.frame(LOSS_US + i * 100_000, 4, tracker, head);
    }
    assert_eq!(session.client().tracking_loss_ms, Some(60_000));
    session.assert_status(true, "位置を推定中");
    let mut measured = tracker;
    measured.position.x += 0.8;
    session.pipeline.take_estimate_events();
    session.frame(LOSS_US + 60_010_000, 2, measured, head);
    session.assert_status(false, "接続済み");
    assert_eq!(session.client().state, Some(UserState::Ok));
    assert_eq!(session.client().tracking_loss_ms, None);
    assert!(
        session
            .pipeline
            .take_estimate_events()
            .iter()
            .any(|event| event.event == "recover")
    );
    assert!(
        (f64::from(session.last.unwrap().position[0]) - measured.position.x).abs() > 0.3,
        "the row recovers while the outgoing pose is still being blended"
    );
}

#[test]
fn actual_send_helper_publishes_the_phase_between_the_sink_and_learning() {
    let mut session = Session::new(EstimateMode::Estimate, true, false);
    session.train();
    let trace = Rc::clone(&session.sink.1);
    // The existing estimator learning probe requires Send. Keep its trace in
    // a separate synchronization primitive and join it at publication below.
    let learned = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let learn_flag = std::sync::Arc::clone(&learned);
    session.pipeline.set_estimate_learn_probe(move || {
        learn_flag.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let publish_learned = std::sync::Arc::clone(&learned);
    let publish_trace = Rc::clone(&trace);
    session.display.estimation_probe = Some(Box::new(move || {
        let before_learning = !publish_learned.load(std::sync::atomic::Ordering::SeqCst);
        publish_trace.borrow_mut().push(if before_learning {
            "publish"
        } else {
            "refresh"
        });
    }));
    trace.borrow_mut().clear();
    let (tracker, head) = body(299.9);
    session.frame(LOSS_US, 4, tracker, head);
    assert_eq!(*trace.borrow(), ["send", "publish", "refresh"]);
    assert!(learned.load(std::sync::atomic::Ordering::SeqCst));
    session.assert_status(true, "位置を推定中");
}

#[test]
fn missing_reference_state_three_and_live_switches_never_claim_a_frozen_position_is_estimated() {
    let mut session = Session::new(EstimateMode::Estimate, true, false);
    let (tracker, head) = body(0.0);
    session.frame(START_US, 4, tracker, head);
    session.assert_status(false, "同期中");
    session.train();
    let (tracker, head) = body(299.9);
    session.frame(LOSS_US, 4, tracker, head);
    session.assert_status(true, "位置を推定中");
    session.reference(LOSS_US + 10_000, head, false);
    session.report(&pose_report(LOSS_US + 10_000, 4, tracker));
    session.assert_status(false, "同期中");
    session.frame(LOSS_US + 20_000, 4, tracker, head);
    session.assert_status(true, "位置を推定中");
    assert!(
        session
            .pipeline
            .set_estimate_mode(EstimateMode::Hold, LOSS_US + 20_001)
    );
    session.frame(LOSS_US + 30_000, 4, tracker, head);
    session.assert_status(false, "同期中");
    assert!(
        session
            .pipeline
            .set_estimate_mode(EstimateMode::Estimate, LOSS_US + 30_001)
    );
    session.frame(LOSS_US + 40_000, 4, tracker, head);
    session.assert_status(false, "同期中");
    assert_eq!(session.pipeline.estimate_counts().unwrap().ready_pairs, 0);

    let mut state_three = Session::new(EstimateMode::Estimate, true, false);
    state_three.train();
    state_three.frame(LOSS_US, 4, tracker, head);
    state_three.assert_status(true, "位置を推定中");
    state_three.frame(LOSS_US + 10_000, 3, tracker, head);
    state_three.assert_status(false, "同期中");
    assert_eq!(
        state_three.pipeline.estimate_counts().unwrap().ready_pairs,
        0
    );
    state_three.frame(LOSS_US + 20_000, 4, tracker, head);
    state_three.assert_status(false, "同期中");
}

#[test]
fn raw_state_two_runaway_is_waiting_without_starting_the_loss_clock_and_recovers_immediately() {
    let mut session = Session::new(EstimateMode::Estimate, true, true);
    session.train();
    let (base, head) = body(299.9);
    let mut detected = false;
    for i in 0..=150 {
        let tracker = Pose {
            position: base.position + Vec3::new(i as f64 * 0.02, 0.0, 0.0),
            ..base
        };
        session.frame(LOSS_US + i * 10_000, 2, tracker, head);
        detected |= session
            .pipeline
            .take_estimate_events()
            .iter()
            .any(|event| event.event == "runaway");
        if detected {
            session.assert_status(true, "位置を推定中");
            assert_eq!(session.client().state, Some(UserState::Waiting));
            assert_eq!(session.display.model().overall, Overall::Waiting);
            assert_eq!(session.pipeline.estimating_slots().collect::<Vec<_>>(), [1]);
            assert_eq!(session.pipeline.runaway_slots().collect::<Vec<_>>(), [1]);
        } else {
            session.assert_status(false, "接続済み");
        }
    }
    assert!(detected, "synthetic drift must actually exercise runaway");
    assert!(session.pipeline.estimate_counts().unwrap().runaways > 0);
    let far = Pose {
        position: base.position + Vec3::new(3.0, 0.0, 0.0),
        ..base
    };
    session.reference(LOSS_US + 1_510_000, head, false);
    session.report(&pose_report(LOSS_US + 1_510_000, 2, far));
    session.assert_status(false, "同期中");
    assert_eq!(session.pipeline.runaway_slots().collect::<Vec<_>>(), [1]);
    assert_eq!(session.client().state, Some(UserState::Waiting));
    session.frame(LOSS_US + 1_520_000, 2, far, head);
    session.assert_status(true, "位置を推定中");
    for i in 1..=650 {
        session.frame(LOSS_US + 1_500_000 + i * 100_000, 2, far, head);
    }
    session.assert_status(true, "位置を推定中");
    assert_eq!(session.client().tracking_loss_ms, None);
    assert_eq!(
        session
            .display
            .model()
            .devices
            .iter()
            .filter(|row| row.state == Some(UserState::Ok))
            .count(),
        1,
        "only the unaffected host counts as tracking"
    );
    assert_eq!(
        session
            .display
            .calibration_rows(&session.input.pairing_view())
            .iter()
            .find(|row| row.slot == Some(1))
            .unwrap()
            .state,
        Some(UserState::Waiting)
    );

    session.pipeline.take_estimate_events();
    let mut recovered = false;
    for i in 1..=20 {
        session.frame(LOSS_US + 66_520_000 + i * 100_000, 2, base, head);
        if session
            .pipeline
            .take_estimate_events()
            .iter()
            .any(|event| event.event == "recover" && event.reason.as_deref() == Some("agreed"))
        {
            recovered = true;
            session.assert_status(false, "接続済み");
            assert_eq!(session.client().state, Some(UserState::Ok));
            assert!(session.pipeline.runaway_slots().next().is_none());
            break;
        }
    }
    assert!(recovered, "the row must recover on the first recovery pose");
    assert_eq!(
        session.pipeline.estimate_counts().unwrap().runaway_agreed,
        1
    );
}

#[test]
fn a_runaway_without_a_model_is_syncing_until_the_next_pose_after_switching_off() {
    let mut session = Session::new(EstimateMode::Estimate, true, true);
    let (base, head) = body(0.0);
    session.frame(START_US, 2, base, head);
    let far = Pose {
        position: base.position + Vec3::new(3.0, 0.0, 0.0),
        ..base
    };
    session.frame(START_US + 100_000, 2, far, head);
    session.assert_status(false, "同期中");
    assert_eq!(session.client().state, Some(UserState::Waiting));
    assert_eq!(session.display.model().overall, Overall::Waiting);
    assert!(session.pipeline.estimating_slots().next().is_none());
    assert_eq!(session.pipeline.runaway_slots().collect::<Vec<_>>(), [1]);
    assert_eq!(session.client().tracking_loss_ms, None);
    assert_eq!(session.pipeline.estimate_counts().unwrap().runaway_loss, 0);
    assert!(session.pipeline.take_estimate_events().iter().any(|event| {
        event.event == "hold" && matches!(event.reason.as_deref(), Some("no_model" | "not_ready"))
    }));

    assert!(
        session
            .pipeline
            .set_estimate_mode(EstimateMode::Hold, START_US + 100_001)
    );
    session.frame(START_US + 110_000, 2, far, head);
    session.assert_status(false, "接続済み");
    assert_eq!(session.client().state, Some(UserState::Ok));
    assert!(session.pipeline.runaway_slots().next().is_none());
    assert_eq!(session.pipeline.estimate_counts(), None);
    assert_eq!(
        session.last.unwrap().position,
        [
            far.position.x as f32,
            far.position.y as f32,
            far.position.z as f32
        ]
    );
}

#[test]
fn a_runaway_stays_waiting_through_its_losses_until_tracking_resumes() {
    for trained in [false, true] {
        let mut session = Session::new(EstimateMode::Estimate, true, true);
        let at = if trained { LOSS_US } else { START_US };
        if trained {
            session.train();
        }
        let (base, head) = body(if trained { 299.9 } else { 0.0 });
        session.frame(at, 2, base, head);
        let far = Pose {
            position: base.position + Vec3::new(3.0, 0.0, 0.0),
            ..base
        };
        session.frame(at + 100_000, 2, far, head);
        assert_eq!(session.pipeline.runaway_slots().collect::<Vec<_>>(), [1]);
        assert_eq!(
            session.pipeline.estimating_slots().next().is_some(),
            trained
        );
        assert_eq!(session.pipeline.estimate_counts().unwrap().runaway_loss, 0);
        session.pipeline.take_estimate_events();

        // These raw state-4 reports are not losses of the stop: one is older
        // than the detection, and one has no finite observed rotation.
        session.frame(at + 90_000, 4, far, head);
        assert_eq!(session.pipeline.estimate_counts().unwrap().runaway_loss, 0);
        let mut invalid = pose_report(at + 110_000, 4, far);
        invalid.bytes[26..28].copy_from_slice(&0x7e00_u16.to_le_bytes());
        session.report(&invalid);
        assert_eq!(session.pipeline.estimate_counts().unwrap().runaway_loss, 0);
        assert_eq!(session.pipeline.runaway_slots().collect::<Vec<_>>(), [1]);
        session.pipeline.take_estimate_events();

        let status = if trained {
            "位置を推定中"
        } else {
            "同期中"
        };
        for loss in 1..=2 {
            let from = at + loss * 200_000;
            for step in 0..=1 {
                session.frame(from + step * 10_000, 4, far, head);
                session.assert_status(trained, status);
                assert_eq!(session.pipeline.runaway_slots().collect::<Vec<_>>(), [1]);
                assert_eq!(
                    session.pipeline.estimate_counts().unwrap().runaway_loss,
                    loss
                );
                let starts = session
                    .pipeline
                    .take_estimate_events()
                    .into_iter()
                    .filter(|event| {
                        event.event == "start" && event.reason.as_deref() == Some("runaway")
                    })
                    .count();
                assert_eq!(starts, usize::from(trained && step == 0));
            }
            // Raw tracking is back, but still far away: the stop goes on, and
            // neither the row nor the number of stops may say otherwise.
            session.frame(from + 100_000, 2, far, head);
            session.assert_status(trained, status);
            assert_eq!(session.client().state, Some(UserState::Waiting));
            assert_eq!(session.client().tracking_loss_ms, None);
            let events = session.pipeline.take_estimate_events();
            assert!(events.iter().any(|event| {
                event.event == "runaway" && event.reason.as_deref() == Some("continued")
            }));
            assert_eq!(session.pipeline.estimate_counts().unwrap().runaways, 1);
        }
        let mut recovered = false;
        for i in 1..=30 {
            session.frame(at + 600_000 + i * 50_000, 2, base, head);
            if session
                .pipeline
                .take_estimate_events()
                .iter()
                .any(|event| event.event == "recover")
            {
                recovered = true;
                session.assert_status(false, "接続済み");
                assert_eq!(session.client().state, Some(UserState::Ok));
                assert!(session.pipeline.runaway_slots().next().is_none());
                break;
            }
            session.assert_status(trained, status);
        }
        assert!(recovered);
        let counts = session.pipeline.estimate_counts().unwrap();
        assert_eq!(counts.runaway_near + counts.runaway_agreed, 1);
        assert_eq!(counts.runaway_loss, 2);
    }
}

#[test]
fn switching_off_during_a_continued_runaway_forgets_the_stop_and_its_return_position() {
    let mut session = Session::new(EstimateMode::Estimate, true, true);
    let (base, head) = body(0.0);
    session.frame(START_US, 2, base, head);
    let far = Pose {
        position: base.position + Vec3::new(3.0, 0.0, 0.0),
        ..base
    };
    session.frame(START_US + 100_000, 2, far, head);
    session.frame(START_US + 200_000, 4, far, head);
    session.frame(START_US + 300_000, 2, far, head);
    session.assert_status(false, "同期中");
    let raw = [
        far.position.x as f32,
        far.position.y as f32,
        far.position.z as f32,
    ];
    assert_ne!(session.last.unwrap().position, raw);
    assert!(
        session
            .pipeline
            .set_estimate_mode(EstimateMode::Hold, START_US + 300_001)
    );
    session.frame(START_US + 310_000, 2, far, head);
    session.assert_status(false, "接続済み");
    assert_eq!(session.last.unwrap().position, raw);
    // Back on, the tracker is not known to have ever been near the body.
    assert!(
        session
            .pipeline
            .set_estimate_mode(EstimateMode::Estimate, START_US + 310_001)
    );
    session.frame(START_US + 320_000, 2, far, head);
    session.assert_status(false, "接続済み");
    assert_eq!(session.last.unwrap().position, raw);
    assert!(session.pipeline.runaway_slots().next().is_none());
}

fn saved_reports() -> Vec<u8> {
    let header = Header {
        tool: "synthetic-estimation-display".into(),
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
    let mut writer = RecordWriter::new(Vec::new(), &header).unwrap();
    for i in 0..TRAIN_SAMPLES {
        writer
            .write_record(&Record::Input(pose_report(
                START_US + i * 100_000,
                2,
                body(i as f64 / 10.0).0,
            )))
            .unwrap();
    }
    let (tracker, _) = body(299.9);
    for (i, status) in [4, 4, 3, 4, 2, 2].into_iter().enumerate() {
        writer
            .write_record(&Record::Input(pose_report(
                LOSS_US + i as u64 * 10_000,
                status,
                tracker,
            )))
            .unwrap();
    }
    writer.into_inner()
}

#[test]
fn saved_raw_reports_have_identical_wire_with_and_without_display_projection() {
    let recording = saved_reports();
    let mut reader = RecordReader::new(Cursor::new(recording)).unwrap();
    let mut projected = Session::new(EstimateMode::Estimate, true, false);
    let mut baseline = Session::new(EstimateMode::Estimate, false, false);
    let mut loss_flags = Vec::new();
    while let Some(record) = reader.read_record().unwrap() {
        let Record::Input(report) = record else {
            panic!("input-only synthetic recording")
        };
        let elapsed = report.mono_us - START_US;
        let time = if report.mono_us < LOSS_US {
            elapsed as f64 / 1e6
        } else {
            299.9
        };
        let (_, head) = body(time);
        for session in [&mut projected, &mut baseline] {
            session.reference(report.mono_us, head, true);
            session.report(&report);
            session.pipeline.take_estimate_events();
        }
        let expected = baseline.display.model();
        let mut actual = projected.display.model();
        for row in &mut actual.devices {
            row.position_estimated = false;
        }
        assert_eq!(
            actual, expected,
            "projection changes no original display state"
        );
        if report.mono_us >= LOSS_US {
            loss_flags.push(projected.client().position_estimated);
        }
    }
    assert_eq!(loss_flags, [true, true, false, false, false, false]);
    assert_eq!(
        *projected.sink.0.borrow(),
        *baseline.sink.0.borrow(),
        "every actual encoded bridge packet stays byte-identical"
    );
    assert_eq!(projected.bridge.stats(), baseline.bridge.stats());
}

#[test]
fn startup_hold_projection_is_inert_and_unknown_slots_and_reversed_time_are_safe() {
    let mut projected = Session::new(EstimateMode::Hold, true, false);
    let mut baseline = Session::new(EstimateMode::Hold, false, false);
    for (at, status) in [
        (START_US, 2),
        (START_US + 10_000, 4),
        (START_US + 20_000, 3),
        (START_US + 30_000, 2),
        (START_US + 1_000, 4),
    ] {
        let (tracker, head) = body(1.0);
        for session in [&mut projected, &mut baseline] {
            session.frame(at, status, tracker, head);
        }
        assert_eq!(projected.display.model(), baseline.display.model());
        assert_eq!(projected.display.lines(), baseline.display.lines());
        assert!(projected.pipeline.estimating_slots().next().is_none());
        projected.display.update_estimation([u8::MAX], []);
        assert_eq!(projected.display.model(), baseline.display.model());
    }
    assert_eq!(*projected.sink.0.borrow(), *baseline.sink.0.borrow());
}

#[test]
fn replacing_an_estimated_identity_in_the_same_slot_does_not_mark_the_new_frozen_row() {
    const NEW_SERIAL: &str = "SYNTHETIC_NEW_CLIENT_8003";
    let mut session = Session::new(EstimateMode::Estimate, true, false);
    session.train();
    let (tracker, head) = body(299.9);
    session.frame(LOSS_US, 4, tracker, head);
    session.assert_status(true, "位置を推定中");
    let mut pair = seed_reports()
        .into_iter()
        .find(|report| report.mono_us == 1_200_000)
        .unwrap();
    pair.mono_us = LOSS_US + 10_000;
    pair.wall_ms = (pair.mono_us / 1_000) as i64;
    pair.bytes[11] = 3;
    session.report(&pair);
    let mut identity = seed_reports()
        .into_iter()
        .find(|report| report.mono_us == 1_220_000)
        .unwrap();
    identity.mono_us = LOSS_US + 20_000;
    identity.wall_ms = (identity.mono_us / 1_000) as i64;
    identity.bytes[8] = 3;
    let text = format!("NADS{NEW_SERIAL}");
    identity.bytes.truncate(11);
    identity.bytes.push(u8::try_from(text.len()).unwrap());
    identity.bytes.extend_from_slice(text.as_bytes());
    session.report(&identity);
    let mut replacement = pose_report(LOSS_US + 30_000, 4, tracker);
    replacement.bytes[8] = 3;
    session.reference(replacement.mono_us, head, true);
    session.report(&replacement);
    let replacement_row = || {
        session
            .display
            .model()
            .devices
            .into_iter()
            .find(|row| {
                row.serial
                    .as_ref()
                    .is_some_and(|serial| serial.0 == NEW_SERIAL)
            })
            .expect("replacement raw identity is visible")
    };
    let new_row = replacement_row();
    assert_eq!(new_row.state, Some(UserState::Waiting));
    assert!(
        !new_row.position_estimated,
        "the new identity has no learned model"
    );
    // A delayed report from the old address must not transfer its old phase
    // onto the replacement row in the same runtime slot.
    session.frame(LOSS_US + 40_000, 4, tracker, head);
    let row = session
        .display
        .model()
        .devices
        .into_iter()
        .find(|row| {
            row.serial
                .as_ref()
                .is_some_and(|serial| serial.0 == NEW_SERIAL)
        })
        .unwrap();
    assert!(!row.position_estimated);
    assert_eq!(row.state, Some(UserState::Waiting));
    let before_delayed_unpair = session.display.model();
    let mut old_unpair = seed_reports()
        .into_iter()
        .find(|report| report.mono_us == 1_200_000)
        .unwrap();
    old_unpair.mono_us = LOSS_US + 50_000;
    old_unpair.wall_ms = (old_unpair.mono_us / 1_000) as i64;
    old_unpair.bytes[5] = 1;
    session.report(&old_unpair);
    assert_eq!(session.display.model(), before_delayed_unpair);
}
