use std::{io::Cursor, num::NonZeroU32};

use openut::run::{
    long_loss::{Detector, EndReason, RecordKind, Role},
    pipeline::Pipeline,
};
use openut_bridge::{Payload, TrackingState};
use openut_dongle::{
    decode::{DongleEvent, PoseSample, TrackerMessage, TrackerStatusSubject},
    record::{RawReport, Record, RecordReader, TrackerLabel},
    replay::Replay,
};
use openut_space::{AxisMap, BodyRotation, Quat, Vec3};

const SAVED_LOSS: &str = include_str!("fixtures/long_loss/synthetic-ninety-seconds.jsonl");

fn pipeline() -> Pipeline {
    Pipeline::new(
        NonZeroU32::new(17).unwrap(),
        0,
        AxisMap::IDENTITY,
        BodyRotation::IDENTITY,
    )
}

fn event(status: i8) -> DongleEvent {
    DongleEvent::Pose {
        tracker: TrackerLabel('A'),
        sample: PoseSample {
            sequence: 0,
            buttons_raw: 0,
            position_m: [1.25, 2.5, 3.75],
            rotation_wxyz: [1.0, 0.0, 0.0, 0.0],
            velocity_m_s: [0.0; 3],
            angular_velocity_rad_s: [0.0; 3],
            unknown_34_35: [0; 2],
            tracking_status: status,
            tracking_flags: 0,
            extra: Vec::new(),
        },
    }
}

fn at(pipeline: &mut Pipeline, ms: u64, event: &DongleEvent) {
    pipeline.apply_event(ms * 1_000, ms * 1_000, event);
}

fn status(code: u16, subject: TrackerStatusSubject) -> DongleEvent {
    DongleEvent::Text {
        tracker: TrackerLabel('A'),
        message: TrackerMessage::TrackerStatus { subject, code },
    }
}

fn start(pipeline: &mut Pipeline) {
    at(pipeline, 0, &event(2));
    at(pipeline, 1_000, &event(3));
    at(pipeline, 61_000, &event(4));
    assert_eq!(pipeline.take_long_loss_logs().len(), 1);
}

#[test]
fn saved_raw_replay_logs_only_aggregate_loss_evidence_without_changing_bridge_packets() {
    let mut reader = RecordReader::new(Cursor::new(SAVED_LOSS)).unwrap();
    let mut diagnostic = pipeline();
    diagnostic.set_long_loss_host_slot(Some(2));
    let mut control = pipeline();
    let mut logs = Vec::new();
    let mut poses = Vec::new();
    while let Some(record) = reader.read_record().unwrap() {
        if let Record::Input(report) = record {
            let actual = diagnostic.report(&report, report.mono_us);
            assert_eq!(actual, control.report(&report, report.mono_us));
            for packet in actual {
                if let Payload::Pose(pose) = packet.payload {
                    poses.push(pose);
                }
            }
            logs.extend(diagnostic.take_long_loss_logs());
        }
    }
    assert_eq!(logs.len(), 2);
    assert_eq!(logs[0].kind, RecordKind::Started);
    assert_eq!(logs[0].elapsed_ms, 60_000);
    assert_eq!(logs[0].role, Role::Host);
    assert_eq!(logs[0].stationary, Some(false));
    assert!((logs[0].max_angle_deg.unwrap() - 20.0).abs() < 0.02);
    assert_eq!(logs[1].kind, RecordKind::Ended(EndReason::Recovered));
    assert_eq!(logs[1].elapsed_ms, 90_000);
    assert!(logs[1].own_loss_reported);
    assert!((logs[1].distance_m.unwrap() - 0.05).abs() < 0.000_01);
    assert_eq!(poses.len(), 6);
    assert_eq!(poses[0].state, TrackingState::Tracked);
    for pose in &poses[1..5] {
        assert_eq!(pose.state, TrackingState::RotationOnly);
        assert_eq!(
            pose.position, poses[0].position,
            "raw loss positions must remain held"
        );
    }
    assert_eq!(poses[5].state, TrackingState::Tracked);
    let text = logs
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("トラッカー A（ホスト）"));
    assert!(text.contains("復帰時の位置の距離 0.05 m"));
    for private in [
        "SYNTHETIC-SERIAL-0001",
        "123.45",
        "67.89",
        "10.11",
        "999.25",
        "888.25",
        "777.25",
    ] {
        assert!(!text.contains(private), "private input leaked: {private}");
    }
}

#[test]
fn the_saved_recording_also_replays_through_the_decoded_event_detector() {
    let mut replay = Replay::new(Cursor::new(SAVED_LOSS)).unwrap();
    let mut detector = Detector::new(TrackerLabel('A'));
    let mut logs = Vec::new();
    while let Some(step) = replay.read_step().unwrap() {
        match step.event {
            Some(DongleEvent::Pose { sample, .. }) => {
                let [w, x, y, z] = sample.rotation_wxyz.map(f64::from);
                let [px, py, pz] = sample.position_m.map(f64::from);
                logs.extend(detector.observe_pose(
                    step.mono_us / 1_000,
                    sample.tracking_status,
                    Quat::new(w, x, y, z),
                    Vec3::new(px, py, pz),
                    Role::Host,
                ));
            }
            Some(DongleEvent::Text {
                message: TrackerMessage::TrackerStatus { subject, code },
                ..
            }) => {
                logs.extend(detector.observe_status(
                    step.mono_us / 1_000,
                    subject == TrackerStatusSubject::ThisTracker,
                    code,
                ));
            }
            _ => {}
        }
    }
    assert_eq!(logs.len(), 2);
    assert_eq!(logs[0].at_ms, 61_000);
    assert_eq!(logs[1].at_ms, 91_000);
    assert!(logs[1].own_loss_reported);
}

#[test]
fn standby_unpair_and_runtime_stop_close_records_once_and_reconnect_resets_eligibility() {
    for reason in [EndReason::Disconnected, EndReason::Shutdown] {
        let mut pipeline = pipeline();
        start(&mut pipeline);
        pipeline.finish_long_losses(91_000, reason);
        let logs = pipeline.take_long_loss_logs();
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].kind, RecordKind::Ended(reason));
        assert_eq!(logs[0].distance_m, None);
        pipeline.finish_long_losses(92_000, reason);
        assert!(pipeline.take_long_loss_logs().is_empty());
        at(&mut pipeline, 93_000, &event(3));
        pipeline.advance_to(153_000_000);
        assert!(pipeline.take_long_loss_logs().is_empty());
    }
    let mut pipeline = pipeline();
    start(&mut pipeline);
    at(
        &mut pipeline,
        91_000,
        &status(11, TrackerStatusSubject::ThisTracker),
    );
    let logs = pipeline.take_long_loss_logs();
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].kind, RecordKind::Ended(EndReason::Standby));
    at(&mut pipeline, 92_000, &event(2));
    at(&mut pipeline, 93_000, &event(3));
    pipeline.advance_to(153_000_000);
    assert!(
        pipeline.take_long_loss_logs().is_empty(),
        "standby survives this connection"
    );
    at(
        &mut pipeline,
        154_000,
        &DongleEvent::Pair {
            tracker: TrackerLabel('A'),
            unpaired: false,
        },
    );
    at(&mut pipeline, 155_000, &event(3));
    pipeline.advance_to(215_000_000);
    assert!(pipeline.take_long_loss_logs().is_empty());
    at(&mut pipeline, 216_000, &event(2));
    at(&mut pipeline, 217_000, &event(3));
    at(&mut pipeline, 277_000, &event(4));
    assert_eq!(pipeline.take_long_loss_logs().len(), 1);
    at(
        &mut pipeline,
        278_000,
        &DongleEvent::Pair {
            tracker: TrackerLabel('A'),
            unpaired: true,
        },
    );
    let logs = pipeline.take_long_loss_logs();
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].kind, RecordKind::Ended(EndReason::Disconnected));
}

#[test]
fn only_the_trackers_own_loss_status_is_attached_to_its_episode() {
    let mut pipeline = pipeline();
    start(&mut pipeline);
    at(
        &mut pipeline,
        62_000,
        &status(0, TrackerStatusSubject::OtherTracker),
    );
    at(
        &mut pipeline,
        63_000,
        &status(8, TrackerStatusSubject::ThisTracker),
    );
    at(
        &mut pipeline,
        64_000,
        &status(11, TrackerStatusSubject::OtherTracker),
    );
    assert!(pipeline.take_long_loss_logs().is_empty());
    at(&mut pipeline, 91_000, &event(2));
    assert!(!pipeline.take_long_loss_logs()[0].own_loss_reported);
}

fn raw_pose(ms: u64, endpoint: u8, status: u8) -> RawReport {
    let mut bytes = vec![0x28, 0, 0, 0, 0xa2, 0, 0, 0, endpoint, 0x10, 1, 37];
    let mut payload = [0; 37];
    payload[20..22].copy_from_slice(&0x3c00_u16.to_le_bytes());
    payload[36] = status;
    bytes.extend(payload);
    RawReport {
        mono_us: ms * 1_000,
        wall_ms: ms as i64,
        bytes,
    }
}

fn raw_pair(ms: u64, endpoint: u8, unpaired: bool) -> RawReport {
    RawReport {
        mono_us: ms * 1_000,
        wall_ms: ms as i64,
        bytes: vec![
            0x18,
            12,
            0,
            0,
            0,
            u8::from(unpaired),
            0,
            0xa2,
            0,
            0,
            0,
            endpoint,
        ],
    }
}

#[test]
fn replacement_and_stale_endpoint_reports_follow_the_runtime_connection_rules() {
    let mut reader = RecordReader::new(Cursor::new(SAVED_LOSS)).unwrap();
    let mut pipeline = pipeline();
    while let Some(record) = reader.read_record().unwrap() {
        if let Record::Input(report) = record {
            if report.mono_us > 61_000_000 {
                break;
            }
            pipeline.report(&report, report.mono_us);
        }
    }
    assert_eq!(pipeline.take_long_loss_logs().len(), 1);
    // Data from a different endpoint cannot replace an occupied runtime slot.
    let report = raw_pose(62_000, 2, 3);
    pipeline.report(&report, report.mono_us);
    assert!(pipeline.take_long_loss_logs().is_empty());
    // A pairing notice establishes the new connection and ends the old loss.
    let report = raw_pair(63_000, 2, false);
    pipeline.report(&report, report.mono_us);
    let logs = pipeline.take_long_loss_logs();
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].kind, RecordKind::Ended(EndReason::Disconnected));
    let report = raw_pose(64_000, 2, 3);
    pipeline.report(&report, report.mono_us);
    pipeline.advance_to(124_000_000);
    assert!(
        pipeline.take_long_loss_logs().is_empty(),
        "a new connection must track first"
    );
    for (ms, state) in [(125_000, 2), (126_000, 3), (186_000, 4)] {
        let report = raw_pose(ms, 2, state);
        pipeline.report(&report, report.mono_us);
    }
    let logs = pipeline.take_long_loss_logs();
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].kind, RecordKind::Started);
    // The previous endpoint's delayed teardown and data must not end/reset this loss.
    for report in [raw_pair(187_000, 1, true), raw_pose(188_000, 1, 2)] {
        pipeline.report(&report, report.mono_us);
        assert!(pipeline.take_long_loss_logs().is_empty());
    }
    let report = raw_pose(216_000, 2, 2);
    pipeline.report(&report, report.mono_us);
    let logs = pipeline.take_long_loss_logs();
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].kind, RecordKind::Ended(EndReason::Recovered));
    assert_eq!(logs[0].elapsed_ms, 90_000);
}

#[test]
fn role_changes_before_a_non_pose_end_are_recorded_without_changing_the_loss() {
    for standby in [false, true] {
        let mut reader = RecordReader::new(Cursor::new(SAVED_LOSS)).unwrap();
        let mut pipeline = pipeline();
        pipeline.set_long_loss_host_slot(Some(2));
        while let Some(record) = reader.read_record().unwrap() {
            if let Record::Input(report) = record {
                if report.mono_us > 61_000_000 {
                    break;
                }
                pipeline.report(&report, report.mono_us);
            }
        }
        assert_eq!(pipeline.take_long_loss_logs()[0].role, Role::Host);
        pipeline.set_long_loss_host_slot(Some(3));
        if standby {
            at(
                &mut pipeline,
                62_000,
                &status(11, TrackerStatusSubject::ThisTracker),
            );
        } else {
            pipeline.finish_long_losses(62_000, EndReason::Shutdown);
        }
        let logs = pipeline.take_long_loss_logs();
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].role, Role::Client);
        assert_eq!(logs[0].elapsed_ms, 61_000);
        assert_eq!(
            logs[0].kind,
            RecordKind::Ended(if standby {
                EndReason::Standby
            } else {
                EndReason::Shutdown
            })
        );
    }
}

#[derive(Clone, Copy, Debug)]
enum BoundaryEnd {
    Recovery,
    NonTracking,
    Standby,
    Unpair,
    Disconnect,
    Shutdown,
}

impl BoundaryEnd {
    fn reason(self) -> EndReason {
        match self {
            Self::Recovery => EndReason::Recovered,
            Self::NonTracking => EndReason::NonTracking(1),
            Self::Standby => EndReason::Standby,
            Self::Unpair | Self::Disconnect => EndReason::Disconnected,
            Self::Shutdown => EndReason::Shutdown,
        }
    }

    fn apply(self, pipeline: &mut Pipeline, at_ms: u64) {
        match self {
            Self::Recovery => at(pipeline, at_ms, &event(2)),
            Self::NonTracking => at(pipeline, at_ms, &event(1)),
            Self::Standby => at(
                pipeline,
                at_ms,
                &status(11, TrackerStatusSubject::ThisTracker),
            ),
            Self::Unpair => at(
                pipeline,
                at_ms,
                &DongleEvent::Pair {
                    tracker: TrackerLabel('A'),
                    unpaired: true,
                },
            ),
            Self::Disconnect | Self::Shutdown => {
                pipeline.finish_long_losses(at_ms, self.reason());
            }
        }
    }
}

const BOUNDARY_ENDINGS: [BoundaryEnd; 6] = [
    BoundaryEnd::Recovery,
    BoundaryEnd::NonTracking,
    BoundaryEnd::Standby,
    BoundaryEnd::Unpair,
    BoundaryEnd::Disconnect,
    BoundaryEnd::Shutdown,
];

fn pending_loss_before_boundary() -> Pipeline {
    let mut pipeline = pipeline();
    at(&mut pipeline, 0, &event(2));
    at(&mut pipeline, 1_000, &event(3));
    at(&mut pipeline, 60_999, &event(4));
    assert!(pipeline.take_long_loss_logs().is_empty());
    pipeline
}

#[test]
fn ending_events_at_the_threshold_or_later_match_timer_first_and_emit_each_record_once() {
    for end_ms in [61_000, 61_001, 62_000] {
        for ending in BOUNDARY_ENDINGS {
            let mut records_by_order = Vec::new();
            for timer_first in [false, true] {
                let mut pipeline = pending_loss_before_boundary();
                let mut records = Vec::new();
                if timer_first {
                    pipeline.advance_to(end_ms * 1_000);
                    records.extend(pipeline.take_long_loss_logs());
                }
                ending.apply(&mut pipeline, end_ms);
                records.extend(pipeline.take_long_loss_logs());
                assert_eq!(
                    records.len(),
                    2,
                    "ending {ending:?} at {end_ms}, timer first {timer_first}"
                );
                assert_eq!(records[0].kind, RecordKind::Started);
                assert_eq!(records[1].kind, RecordKind::Ended(ending.reason()));
                assert_eq!(records[0].at_ms, end_ms);
                assert_eq!(records[1].at_ms, end_ms);
                assert_eq!(records[0].elapsed_ms, end_ms - 1_000);
                assert_eq!(records[1].elapsed_ms, end_ms - 1_000);
                assert_eq!(
                    records[1].distance_m,
                    matches!(ending, BoundaryEnd::Recovery).then_some(0.0)
                );
                // The same terminal condition and a subsequent timer cannot
                // emit another start or end for the completed episode.
                ending.apply(&mut pipeline, end_ms + 1);
                pipeline.advance_to((end_ms + 2) * 1_000);
                assert!(pipeline.take_long_loss_logs().is_empty());
                records_by_order.push(records);
            }
            assert_eq!(records_by_order[0], records_by_order[1]);
        }
    }
}

#[test]
fn endings_one_millisecond_below_the_threshold_stay_unlogged_in_either_order() {
    for ending in BOUNDARY_ENDINGS {
        for timer_first in [false, true] {
            let mut pipeline = pending_loss_before_boundary();
            if timer_first {
                pipeline.advance_to(60_999_000);
            }
            ending.apply(&mut pipeline, 60_999);
            pipeline.advance_to(61_000_000);
            assert!(
                pipeline.take_long_loss_logs().is_empty(),
                "subthreshold ending {ending:?}, timer first {timer_first}"
            );
        }
    }
}

fn event_of(tracker: char, status: i8) -> DongleEvent {
    let DongleEvent::Pose { sample, .. } = event(status) else {
        unreachable!("event builds a pose");
    };
    DongleEvent::Pose {
        tracker: TrackerLabel(tracker),
        sample,
    }
}

#[test]
fn setup_closes_every_active_loss_and_covers_trackers_that_connect_during_it() {
    let mut pipeline = pipeline();
    for tracker in ['A', 'B'] {
        at(&mut pipeline, 0, &event_of(tracker, 2));
        at(&mut pipeline, 1_000, &event_of(tracker, 3));
    }
    at(&mut pipeline, 61_000, &event_of('A', 3));
    at(&mut pipeline, 61_000, &event_of('B', 3));
    assert_eq!(pipeline.take_long_loss_logs().len(), 2);
    pipeline.set_long_loss_excluded(91_000, true);
    let logs = pipeline.take_long_loss_logs();
    assert_eq!(
        logs.iter()
            .map(|log| (log.tracker.0, log.kind, log.elapsed_ms))
            .collect::<Vec<_>>(),
        ['A', 'B'].map(|label| (label, RecordKind::Ended(EndReason::Setup), 90_000))
    );
    pipeline.set_long_loss_excluded(91_500, true);
    assert!(pipeline.take_long_loss_logs().is_empty());

    // C connects, and B reconnects, while setup is still running.
    at(
        &mut pipeline,
        92_000,
        &DongleEvent::Pair {
            tracker: TrackerLabel('B'),
            unpaired: false,
        },
    );
    for tracker in ['A', 'B', 'C'] {
        at(&mut pipeline, 93_000, &event_of(tracker, 2));
        for second in 94..=300 {
            at(&mut pipeline, second * 1_000, &event_of(tracker, 3));
        }
    }
    pipeline.advance_to(300_500_000);
    assert!(pipeline.take_long_loss_logs().is_empty());

    pipeline.set_long_loss_excluded(301_000, false);
    pipeline.advance_to(301_500_000);
    for tracker in ['A', 'B', 'C'] {
        at(&mut pipeline, 302_000, &event_of(tracker, 3));
    }
    pipeline.advance_to(361_999_000);
    assert!(pipeline.take_long_loss_logs().is_empty());
    pipeline.advance_to(362_000_000);
    let logs = pipeline.take_long_loss_logs();
    assert_eq!(
        logs.iter()
            .map(|log| (log.tracker.0, log.kind, log.elapsed_ms))
            .collect::<Vec<_>>(),
        ['A', 'B', 'C'].map(|label| (label, RecordKind::Started, 60_000))
    );
}

#[test]
fn excluding_the_saved_loss_changes_the_log_but_not_one_bridge_packet() {
    let mut reader = RecordReader::new(Cursor::new(SAVED_LOSS)).unwrap();
    let mut setup = pipeline();
    let mut control = pipeline();
    setup.set_long_loss_excluded(0, true);
    let mut logged = 0;
    while let Some(record) = reader.read_record().unwrap() {
        if let Record::Input(report) = record {
            assert_eq!(
                setup.report(&report, report.mono_us),
                control.report(&report, report.mono_us)
            );
            assert!(setup.take_long_loss_logs().is_empty());
            logged += control.take_long_loss_logs().len();
        }
    }
    assert_eq!(logged, 2, "the same recording is a long loss without setup");
}
