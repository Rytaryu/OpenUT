//! SB-1 and SB-3: a recorded change of host, or a recorded repeat of the start
//! commands, makes a replay keep what the runtime kept.

use std::num::NonZeroU32;

use openut_bridge::Payload;
use openut_dongle::decode::{DongleEvent, PoseSample};
use openut_dongle::record::TrackerLabel;
use openut_dongle::run::Stamp;
use openut_space::{AxisMap, BodyRotation, Calibration, Pose};

use super::*;
use crate::config::{EstimateMode, EstimateSettings};
use crate::run::motion::MainProducer;
use crate::run::pipeline::Pipeline;

const S: u64 = 1_000_000;
const CHANGE: u64 = 100 * S;
const HOST: char = 'B';

/// The pose of a tracker at a fixed place on the body of `super::body`.
fn tracker(t: f64, label: char) -> (Pose, Row) {
    let (position, rotation, hmd, head) = body(t);
    let local = match label {
        'A' => Vec3::ZERO,
        HOST => Vec3::new(-0.12, -0.8, 0.0),
        _ => Vec3::new(0.12, -0.8, 0.0),
    };
    let value = Pose {
        position: position + rotation.rotate(local),
        rotation,
    };
    (
        value,
        vr((t * S as f64).round() as u64, p32(hmd), q32(head)),
    )
}

fn event(at_us: u64, label: char, status: i8, value: Pose) -> DongleEvent {
    DongleEvent::Pose {
        tracker: TrackerLabel(label),
        sample: PoseSample {
            sequence: (at_us / 100_000) as u8,
            tracking_status: status,
            tracking_flags: 0,
            position_m: p32(value.position),
            rotation_wxyz: q32(value.rotation),
            velocity_m_s: [0.0; 3],
            angular_velocity_rad_s: [0.0; 3],
            unknown_34_35: [0; 2],
            buttons_raw: 0,
            extra: Vec::new(),
        },
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Start {
    NewHost,
    /// After a loss of 30 seconds, which stands for a much longer one.
    Repeated,
}

/// Three trackers in the runtime, recorded by its own producer. The second gets
/// a start command, restarts through state 3, and is lost 2 seconds later.
fn recorded(start: Start) -> Vec<Row> {
    let settings = EstimateSettings {
        mode: EstimateMode::Estimate,
        ..EstimateSettings::default()
    };
    let mut pipeline = Pipeline::new(
        NonZeroU32::MIN,
        0,
        AxisMap::IDENTITY,
        BodyRotation::IDENTITY,
    )
    .with_identify_wait_ms(0)
    .with_estimation(settings);
    pipeline.enable_motion_recording();
    pipeline.set_calibration(AxisMap::IDENTITY, Calibration::IDENTITY);
    let (mut main, receiver) = MainProducer::test_channel(16);
    let mut rows = vec![header()];
    for at_us in (0..CHANGE + 19 * S).step_by(100_000) {
        let at = Stamp {
            mono_us: at_us,
            wall_ms: (at_us / 1_000) as i64,
        };
        if at_us == CHANGE {
            let label = TrackerLabel(HOST);
            match start {
                Start::NewHost => {
                    main.mark_host(pipeline.host_changed(label, at_us).unwrap());
                }
                Start::Repeated => {
                    main.mark_restart(pipeline.start_repeated(label, at_us).unwrap());
                }
            }
        }
        let status = match at_us.saturating_sub(CHANGE) {
            0 if start == Start::Repeated && at_us >= CHANGE - 30 * S => Some(4),
            0 => Some(2),
            1..6_000_000 => None,
            6_000_000..7_000_000 => Some(3),
            7_000_000..9_000_000 => Some(2),
            _ => Some(4),
        };
        for (label, status) in [('A', Some(2)), (HOST, status), ('C', Some(2))] {
            let Some(status) = status else { continue };
            let (value, references) = tracker(at_us as f64 / S as f64, label);
            if label == 'A' {
                let Row::Vr(references) = references else {
                    unreachable!()
                };
                pipeline.observe_vr_references(references.clone());
                rows.push(Row::Vr(references));
            }
            let packets = pipeline.apply_event(at_us, at_us, &event(at_us, label, status, value));
            assert!(
                packets
                    .iter()
                    .any(|packet| matches!(packet.payload, Payload::Pose(_)))
            );
            pipeline.learn_estimate_after_send();
            if let Some(space) = pipeline.take_motion_space(at_us) {
                main.mark_space(space);
            }
            let pose = pipeline.take_motion_pose();
            main.flush_with_est(at, pose, pipeline.take_estimate_events());
            rows.extend(receiver.try_iter());
        }
    }
    rows
}

fn replayed(rows: &[Row], variant: &str) -> Vec<mr::Est> {
    let fixture = Fixture::new(rows);
    let options = parse_args(
        [
            fixture.0.clone().into_os_string(),
            "--variant".into(),
            variant.into(),
        ]
        .into_iter(),
    )
    .unwrap()
    .unwrap();
    let variant = &options.variants[0];
    let mut estimator = replay::new_estimator(&options, Some(variant), None).unwrap();
    let mut context = replay::Context::default();
    let mut events = Vec::new();
    let mut reader = mr::Reader::open(&fixture.0).unwrap();
    for record in reader.by_ref() {
        let record = record.unwrap();
        context.before_row_resets(&record, &mut estimator);
        let Row::Pose(pose) = &record.row else {
            continue;
        };
        let key = replay::Key(pose.slot, pose.dev.unwrap());
        let value = context
            .convert(pose, record.space.as_deref(), false)
            .unwrap();
        let output = estimator.step(value.sample, &context.refs());
        events.extend(output.events.iter().copied().map(mr::Est::from));
        context.remember(key, value.sample, &output);
    }
    let stats = reader.stats();
    assert_eq!(
        (
            stats.malformed_lines,
            stats.unknown_types,
            stats.unknown_fields
        ),
        (0, 0, 0)
    );
    events
}

fn estimates(rows: &[Row]) -> Vec<mr::Est> {
    rows.iter()
        .filter_map(|row| match row {
            Row::Est(est) => Some(est.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_replay_with_the_host_row_repeats_every_runtime_event() {
    const RUNTIME: &str = "same=ridge,gate=turn";
    let rows = recorded(Start::NewHost);
    let hosts: Vec<_> = rows
        .iter()
        .filter(|row| matches!(row, Row::Host(_)))
        .collect();
    assert_eq!(hosts, [&Row::Host(mr::Host { t: CHANGE, dev: 1 })]);
    let runtime = estimates(&rows);
    let state3 = |event: &str, events: &[mr::Est]| {
        events
            .iter()
            .any(|e| e.event == event && e.reason.as_deref() == Some("state3") && e.dev == 1)
    };
    assert!(state3("hold", &runtime) && !state3("reset", &runtime));
    assert!(
        runtime
            .iter()
            .any(|e| e.event == "resume" && e.reference.is_some() && e.dev == 1),
        "the kept models are used: {runtime:?}"
    );
    assert_eq!(replayed(&rows, RUNTIME), runtime);

    // A recording without the row, or an evaluation without the window, is
    // replayed as before SB-1.
    let old: Vec<_> = rows
        .iter()
        .filter(|row| !matches!(row, Row::Host(_)))
        .cloned()
        .collect();
    let before = replayed(&old, RUNTIME);
    assert!(state3("reset", &before) && !state3("hold", &before));
    assert_eq!(
        replayed(&rows, "off=ridge,gate=turn,role_restart_s=0"),
        before
    );
}

#[test]
fn a_replay_with_the_restart_row_repeats_every_runtime_event() {
    const RUNTIME: &str = "same=ridge,gate=turn";
    let rows = recorded(Start::Repeated);
    let started = |row: &&Row| matches!(row, Row::Host(_) | Row::Restart(_));
    let restart = Row::Restart(mr::Restart { t: CHANGE, dev: 1 });
    assert_eq!(rows.iter().filter(started).collect::<Vec<_>>(), [&restart]);
    let runtime = estimates(&rows);
    let after = |events: &[mr::Est]| -> Vec<_> {
        events
            .iter()
            .filter(|e| e.dev == 1 && e.t >= CHANGE)
            .map(|e| (e.event.clone(), e.reason.clone()))
            .collect()
    };
    let state3 = |event: &str| (event.to_owned(), Some("state3".to_owned()));
    assert_eq!(after(&runtime)[0], state3("hold"), "{runtime:?}");
    assert!(!after(&runtime).contains(&state3("reset")));
    assert!(
        runtime
            .iter()
            .any(|e| e.dev == 1 && e.t > CHANGE && e.event == "resume" && e.reference.is_some()),
        "the kept models are used: {runtime:?}"
    );
    assert_eq!(replayed(&rows, RUNTIME), runtime);

    let old: Vec<_> = rows.iter().filter(|row| !started(row)).cloned().collect();
    let before = replayed(&old, RUNTIME);
    assert_eq!(after(&before)[0], state3("reset"));
    assert_eq!(
        replayed(&rows, "off=ridge,gate=turn,role_restart_s=0"),
        before
    );
}

#[test]
fn the_restart_row_has_the_shape_of_the_host_row() {
    let row = Row::Restart(mr::Restart { t: 12, dev: 1 });
    let line = serde_json::to_string(&row).unwrap();
    assert_eq!(line, r#"{"type":"restart","t":12,"dev":1}"#);
    let parsed = mr::parse_line(line.as_bytes()).unwrap();
    assert_eq!((parsed.row, parsed.unknown_fields), (Some(row), 0));
    let extended = mr::parse_line(br#"{"type":"restart","t":12,"dev":1,"later":true}"#).unwrap();
    assert_eq!(extended.unknown_fields, 1);
    for line in [
        br#"{"type":"restart","t":12}"#.as_slice(),
        br#"{"type":"restart","t":12,"dev":-1}"#.as_slice(),
    ] {
        assert_eq!(mr::parse_line(line), Err(mr::ParseError::Malformed));
    }
}

#[test]
fn the_host_row_survives_the_writer_format_and_stays_free_of_coordinates() {
    let row = Row::Host(mr::Host { t: 12, dev: 1 });
    let line = serde_json::to_string(&row).unwrap();
    assert_eq!(line, r#"{"type":"host","t":12,"dev":1}"#);
    let parsed = mr::parse_line(line.as_bytes()).unwrap();
    assert_eq!((parsed.row, parsed.unknown_fields), (Some(row), 0));
    let extended = mr::parse_line(br#"{"type":"host","t":12,"dev":1,"later":true}"#).unwrap();
    assert_eq!(extended.unknown_fields, 1);
    for line in [
        br#"{"type":"host","t":12}"#.as_slice(),
        br#"{"type":"host","t":12,"dev":-1}"#.as_slice(),
    ] {
        assert_eq!(mr::parse_line(line), Err(mr::ParseError::Malformed));
    }
}
