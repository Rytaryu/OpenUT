use std::cell::Cell;
use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Cursor};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use openut::calib_attempt::{self, AttemptEvent};
use openut::calib_flow::{CalibrationFlow, CalibrationFlowConfig};
use openut::paths::{AppPaths, TrackerNamesFile, TrackerNamesLoadNotice};
use openut::run::pipeline::{IdentityNotice, Pipeline};
use openut::tracker_names::TrackerNames;
use openut_bridge::{DeviceEntry, MAX_DEVICES, Packet, Payload, Pose, TrackingState};
use openut_dongle::anonymize::anonymize_recording;
use openut_dongle::decode::{Decoder, DongleEvent, PoseSample};
use openut_dongle::record::{
    Device, EndReason, Header, Mode, RawReport, Record, RecordReader, RecordWriter, TrackerLabel,
};
use openut_dongle::replay::Replay;
use openut_dongle::tracker::Link;
use openut_space::fingerprint::SpaceFingerprint;
use openut_space::{AxisMap, BodyRotation, Calibration, Quat, Vec3};

const FIRST_RECORDING: &str = include_str!("fixtures/dongle/m2-1-record.jsonl");
const THREE_TRACKERS: &str = include_str!("fixtures/dongle/m2-3-three-trackers.jsonl");

fn pipeline() -> Pipeline {
    Pipeline::new(
        NonZeroU32::new(17).unwrap(),
        0,
        AxisMap::IDENTITY,
        BodyRotation::IDENTITY,
    )
}

fn entries(trackers: &[char]) -> Vec<DeviceEntry> {
    trackers
        .iter()
        .enumerate()
        .map(|(index, tracker)| DeviceEntry {
            device: index as u8,
            name: format!("OpenUT-tracker-{tracker}"),
        })
        .collect()
}

fn replay_raw(pipeline: &mut Pipeline, recording: &str) -> Vec<(u64, Packet)> {
    let mut reader = RecordReader::new(Cursor::new(recording)).unwrap();
    let mut output = Vec::new();
    while let Some(record) = reader.read_record().unwrap() {
        let at = record.mono_us();
        let packets = match record {
            Record::Input(report) => pipeline.report(&report, at),
            Record::Omitted {
                tracker: Some(label),
                ..
            } => pipeline.receive_omitted(at, label),
            _ => pipeline.advance_to(at),
        };
        output.extend(packets.into_iter().map(|packet| (at, packet)));
    }
    output
}

#[test]
fn recorded_report_stream_produces_the_expected_lists_poses_and_space() {
    let mut pipeline = Pipeline::new(
        NonZeroU32::new(17).unwrap(),
        0,
        "-z+x+y".parse().unwrap(),
        "-z+y+x".parse().unwrap(),
    );
    let output = replay_raw(&mut pipeline, THREE_TRACKERS);
    let lists: Vec<_> = output
        .iter()
        .filter_map(|(at, packet)| match &packet.payload {
            Payload::DeviceList(list) => Some((*at, list.as_slice())),
            _ => None,
        })
        .collect();
    assert_eq!(
        lists,
        [
            (300_000, entries(&['B']).as_slice()),
            (1_000_000, entries(&['B']).as_slice()),
        ]
    );

    let poses: Vec<_> = output
        .iter()
        .filter_map(|(at, packet)| match &packet.payload {
            Payload::Pose(pose) => {
                assert_eq!(pose.position, [-3.0, 1.0, 2.0]);
                assert!((pose.rotation[0] + std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
                assert!((pose.rotation[2] + std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
                assert_eq!(pose.rotation[1], 0.0);
                assert_eq!(pose.rotation[3], 0.0);
                assert_eq!(pose.velocity, [0.0; 3]);
                assert_eq!(pose.angular_velocity, [0.0; 3]);
                assert_eq!(pose.age_us, 0);
                Some((*at, pose.device, pose.state))
            }
            _ => None,
        })
        .collect();
    use TrackingState::Tracked;
    assert_eq!(poses, [(300_000, 0, Tracked)]);
    assert!(pipeline.advance_to(1_999_999).is_empty());
    let repeated = pipeline.advance_to(2_000_000);
    assert_eq!(repeated[0].payload, Payload::DeviceList(entries(&['B'])));
    assert!(pipeline.advance_to(2_000_000).is_empty());
    for (seq, packet) in output
        .iter()
        .map(|(_, packet)| packet)
        .chain(&repeated)
        .enumerate()
    {
        assert_eq!(packet.seq, seq as u32);
        assert_eq!(packet.session, 17);
        let bytes = openut_bridge::encode(packet).unwrap();
        assert_eq!(openut_bridge::decode(&bytes).unwrap(), *packet);
    }
    assert_eq!(pipeline.stats().poses, 1);
    assert_eq!(pipeline.stats().identify_wait_poses, 5);
    assert_eq!(pipeline.stats().device_lists, 3);
}

#[test]
fn redacted_replay_advances_time_without_inventing_a_tracker_slot() {
    let mut pipeline = pipeline();
    let mut replay = Replay::new(Cursor::new(FIRST_RECORDING)).unwrap();
    let mut output = Vec::new();
    while let Some(step) = replay.read_step().unwrap() {
        let packets = match step.event {
            Some(event) => pipeline.apply_event(step.mono_us, step.mono_us, &event),
            None => match step.omitted_tracker {
                Some(label) => pipeline.receive_omitted(step.mono_us, label),
                None => pipeline.advance_to(step.mono_us),
            },
        };
        output.extend(
            packets
                .into_iter()
                .map(|packet| (step.mono_us, packet.payload)),
        );
    }
    assert_eq!(output, [(1_000_412, Payload::DeviceList(Vec::new()))]);
    assert_eq!(pipeline.stats().poses, 0);
    assert_eq!(pipeline.stats().malformed_reports, 1);
    let status = pipeline.status();
    assert_eq!(status.len(), 1);
    assert_eq!(status[0].label, TrackerLabel('A'));
    assert_eq!(status[0].slot, None);
    assert_eq!(status[0].link, Link::Receiving);
}

fn pose(
    tracker: char,
    sequence: u8,
    state: i8,
    position: [f32; 3],
    rotation: [f32; 4],
) -> DongleEvent {
    DongleEvent::Pose {
        tracker: TrackerLabel(tracker),
        sample: PoseSample {
            sequence,
            tracking_status: state,
            position_m: position,
            rotation_wxyz: rotation,
            buttons_raw: 0,
            velocity_m_s: [5.0; 3],
            angular_velocity_rad_s: [6.0; 3],
            unknown_34_35: [0; 2],
            tracking_flags: 0,
            extra: Vec::new(),
        },
    }
}

fn last_pose(packets: &[Packet]) -> &Pose {
    let Payload::Pose(pose) = &packets.last().expect("pose output").payload else {
        panic!("last packet should be the pose");
    };
    pose
}

fn tracker_report(at_us: u64, endpoint: u8, sequence: u8, position: [f32; 3]) -> RawReport {
    let mut pose = [0; 37];
    pose[0] = sequence;
    for (component, value) in pose[2..14].as_chunks_mut::<4>().0.iter_mut().zip(position) {
        component.copy_from_slice(&value.to_le_bytes());
    }
    pose[14..16].copy_from_slice(&0x3c00_u16.to_le_bytes()); // Unit quaternion in f16.
    pose[36] = 2;

    // All synthetic endpoints share both possible low-nibble slot hints.
    // Only the opaque endpoint changes between sources.
    let mut bytes = vec![0x28, 0xa0, 0, 0, 0xa0, 0, 0, 0, endpoint, 0x10, 1, 37];
    bytes.extend(pose);
    RawReport {
        mono_us: at_us,
        wall_ms: 0,
        bytes,
    }
}

fn tracker_report_with_status(
    at_us: u64,
    endpoint: u8,
    sequence: u8,
    position: [f32; 3],
    status: u8,
) -> RawReport {
    let mut report = tracker_report(at_us, endpoint, sequence, position);
    *report.bytes.last_mut().expect("pose status byte") = status;
    report
}

fn pair_report(at_us: u64, endpoint: u8, unpaired: bool) -> RawReport {
    RawReport {
        mono_us: at_us,
        wall_ms: 0,
        bytes: vec![
            0x18,
            12,
            0,
            0,
            0,
            u8::from(unpaired),
            0,
            0xa0,
            0,
            0,
            0,
            endpoint,
        ],
    }
}

fn serial_report(at_us: u64, endpoint: u8, serial: &str) -> RawReport {
    let mut bytes = vec![
        0x28,
        0xa0,
        0,
        0,
        0xa0,
        0,
        0,
        0,
        endpoint,
        1,
        1,
        (4 + serial.len()) as u8,
    ];
    bytes.extend(b"NADS");
    bytes.extend(serial.as_bytes());
    RawReport {
        mono_us: at_us,
        wall_ms: 0,
        bytes,
    }
}

struct NamingDirectory(PathBuf);

impl NamingDirectory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "openut-pipeline-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(_) => panic!("cannot create synthetic pipeline directory"),
            }
        }
    }

    fn names_path(&self) -> PathBuf {
        let root = self.0.join("OpenUT");
        let paths = AppPaths::resolve(None, Some(&root));
        let path = paths.tracker_names.expect("tracker names path");
        assert_eq!(path, root.join("tracker-names.json"));
        assert_ne!(path.parent(), paths.app_log_dir.as_deref());
        path
    }
}

impl Drop for NamingDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stored_pipeline(path: &Path) -> (Pipeline, Option<TrackerNamesLoadNotice>) {
    let mut store = TrackerNamesFile::new(Some(path.to_owned()));
    let (names, notice) = store.load();
    let pipeline = pipeline().with_tracker_names(names, move |bytes| store.save(bytes));
    (pipeline, notice)
}

fn read_name_table(path: &Path) -> serde_json::Value {
    let bytes = fs::read(path).expect("read synthetic tracker-name table");
    serde_json::from_slice(&bytes).unwrap_or_else(|_| panic!("invalid tracker-name table"))
}

fn table_next(path: &Path) -> u64 {
    read_name_table(path)["next"]
        .as_u64()
        .expect("stored next name")
}

fn first_frame(pipeline: &mut Pipeline, endpoint: u8, at_us: u64) -> Vec<Packet> {
    let report = tracker_report(at_us, endpoint, 0, [f32::from(endpoint); 3]);
    pipeline.report(&report, at_us)
}

fn assert_device_list(packet: &Packet, expected: &[DeviceEntry]) {
    assert!(
        matches!(&packet.payload, Payload::DeviceList(list) if list == expected),
        "device list differs from the expected public roster"
    );
}

fn feed(pipeline: &mut Pipeline, raw: RawReport) -> Vec<Packet> {
    pipeline.report(&raw, raw.mono_us)
}

fn identify(pipeline: &mut Pipeline, at: u64, endpoint: u8, serial: &str) {
    feed(pipeline, pair_report(at, endpoint, false));
    feed(pipeline, serial_report(at + 1, endpoint, serial));
}

fn seed_private_names(path: &Path, schema: u8, rows: &[(u8, Option<&str>)]) {
    use serde_json::json;
    let rows: Vec<_> = rows.iter().enumerate().map(|(index, &(endpoint, serial))| {
        let mut row = json!({"id": format!("a0000000{endpoint:02x}"), "number": index + 1, "last_seen_utc": "1970-01-01"});
        if let Some(serial) = serial {
            row["serial"] = json!(serial);
        }
        row
    }).collect();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        path,
        json!({"schema": schema, "next": rows.len()+1, "rows": rows}).to_string(),
    )
    .unwrap();
}

fn velocity_frame(at: u64, endpoint: u8) -> RawReport {
    let mut raw = tracker_report(at, endpoint, 1, [f32::from(endpoint); 3]);
    raw.bytes[34..36].copy_from_slice(&0x3c00_u16.to_le_bytes());
    raw
}

#[test]
fn version_one_migrates_without_renaming_and_quiet_slot_changes_keep_the_device() {
    let directory = NamingDirectory::new();
    let path = directory.names_path();
    seed_private_names(&path, 1, &[(1, None), (4, None), (5, None)]);
    let (pipeline, notice) = stored_pipeline(&path);
    assert!(notice.is_none());
    let mut pipeline = pipeline.with_prediction(true, 0);
    let serial = "FIXTURE-MIGRATED-TRACKER";
    identify(&mut pipeline, 10, 1, serial);
    let first = feed(&mut pipeline, velocity_frame(20, 1));
    assert_device_list(&first[0], &entries(&['1']));
    assert_eq!(last_pose(&first).velocity, [0.0; 3]);
    let second = feed(&mut pipeline, velocity_frame(30, 1));
    assert_eq!(last_pose(&second).velocity, [1.0, 0.0, 0.0]);
    let table = read_name_table(&path);
    assert_eq!(table["schema"], 2);
    assert!(
        table["rows"][0]["serial"].as_str() == Some(serial),
        "the migrated row owns the fixture serial"
    );

    identify(&mut pipeline, 1_000_020, 2, serial);
    let rebound = feed(&mut pipeline, velocity_frame(1_000_030, 2));
    assert!(matches!(&rebound[..], [packet] if matches!(packet.payload, Payload::Pose(_))));
    assert_device_list(&pipeline.advance_to(2_000_000)[0], &entries(&['1']));
    assert_eq!(last_pose(&rebound).device, 0);
    assert_eq!(last_pose(&rebound).position, [2.0; 3]);
    assert_eq!(last_pose(&rebound).velocity, [0.0; 3]);
    assert_eq!(pipeline.calibration_devices().len(), 1);
    assert_eq!(
        pipeline.take_identity_notice(),
        Some(IdentityNotice::Rebound { number: 1 })
    );
    assert_eq!(pipeline.take_identity_notice(), None);
    let rows = read_name_table(&path)["rows"].as_array().unwrap().clone();
    assert_eq!(rows.len(), 3);
    assert!(
        rows[0]["id"].as_str() == Some("a000000002"),
        "the migrated row moved to the new fixture endpoint"
    );
    assert_eq!(table_next(&path), 4);

    drop(pipeline);
    let (mut restarted, notice) = stored_pipeline(&path);
    assert!(notice.is_none());
    identify(&mut restarted, 10, 3, serial);
    assert_device_list(&first_frame(&mut restarted, 3, 20)[0], &entries(&['1']));
    assert_eq!(restarted.tracker_name_counts(), (3, 0));
}

#[test]
fn active_duplicate_reports_once_and_cannot_inherit_the_previous_held_position() {
    let directory = NamingDirectory::new();
    let path = directory.names_path();
    let (mut pipeline, _) = stored_pipeline(&path);
    let serial = "FIXTURE-DUPLICATE-TRACKER";
    identify(&mut pipeline, 10, 1, serial);
    first_frame(&mut pipeline, 1, 20);
    identify(&mut pipeline, 25, 2, serial);
    assert!(first_frame(&mut pipeline, 2, 30).is_empty());
    assert_eq!(
        pipeline.take_identity_notice(),
        Some(IdentityNotice::Duplicate)
    );
    assert!(first_frame(&mut pipeline, 2, 40).is_empty());
    assert_eq!(pipeline.take_identity_notice(), None);
    assert_eq!(last_pose(&first_frame(&mut pipeline, 1, 50)).device, 0);
    let untracked = tracker_report_with_status(1_000_050, 2, 2, [20.0; 3], 3);
    let packets = feed(&mut pipeline, untracked);
    let pose = last_pose(&packets);
    assert_eq!(pose.device, 0);
    assert_eq!(pose.state, TrackingState::Invalid);
    assert_eq!(
        pipeline.take_identity_notice(),
        Some(IdentityNotice::Rebound { number: 1 })
    );
    assert_eq!(pipeline.device_count(), 1);
}

#[test]
fn a_late_duplicate_returns_to_the_serials_device_after_the_first_connection_stops() {
    for unpair in [true, false] {
        let directory = NamingDirectory::new();
        let path = directory.names_path();
        let (pipeline, _) = stored_pipeline(&path);
        let mut pipeline = pipeline.with_prediction(true, 0);
        let serial = "FIXTURE-LATE-DUPLICATE";
        identify(&mut pipeline, 10, 1, serial);
        assert_device_list(&first_frame(&mut pipeline, 1, 20)[0], &entries(&['1']));
        let original = feed(&mut pipeline, velocity_frame(30, 2));
        assert_device_list(&original[0], &entries(&['1', '2']));
        assert_eq!(last_pose(&original).device, 1);

        feed(&mut pipeline, serial_report(40, 2, serial));
        assert_eq!(pipeline.take_identity_notice(), None);
        assert!(!pipeline.calibration_devices()[1].connected);
        for at in [50, 60] {
            let raw = velocity_frame(at, 2);
            let (packets, sample) = pipeline.report_with_sample(&raw, at);
            assert!(packets.is_empty());
            assert!(sample.is_none());
            assert_eq!(
                pipeline.take_identity_notice(),
                (at == 50).then_some(IdentityNotice::Duplicate)
            );
        }
        assert!(!pipeline.calibration_devices()[1].connected);
        let primary = feed(&mut pipeline, velocity_frame(70, 1));
        assert_eq!(last_pose(&primary).device, 0);
        assert_eq!(last_pose(&primary).velocity, [1.0, 0.0, 0.0]);

        let resume = if unpair {
            feed(&mut pipeline, pair_report(80, 1, true));
            90
        } else {
            assert!(
                first_frame(&mut pipeline, 2, 1_000_069)
                    .iter()
                    .all(|packet| !matches!(packet.payload, Payload::Pose(_)))
            );
            1_000_070
        };
        let resumed = feed(&mut pipeline, velocity_frame(resume, 2));
        assert_eq!(last_pose(&resumed).device, 0);
        assert_eq!(last_pose(&resumed).velocity, [0.0; 3]);
        assert!(pipeline.calibration_devices()[0].connected);
        assert!(!pipeline.calibration_devices()[1].connected);
        assert_eq!(
            pipeline.take_identity_notice(),
            Some(IdentityNotice::Rebound { number: 1 })
        );
        let table = read_name_table(&path);
        let rows = table["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert!(
            rows[0]["id"].as_str() == Some("a000000002"),
            "the durable name uses the new endpoint"
        );
        assert_eq!(table_next(&path), 3);
        identify(&mut pipeline, resume + 10, 3, serial);
        assert!(first_frame(&mut pipeline, 3, resume + 20).is_empty());
        assert_eq!(
            pipeline.take_identity_notice(),
            Some(IdentityNotice::Duplicate)
        );
        assert_eq!(
            last_pose(&first_frame(&mut pipeline, 2, resume + 30)).device,
            0
        );
        feed(&mut pipeline, pair_report(resume + 40, 2, true));
        let third = feed(&mut pipeline, velocity_frame(resume + 50, 3));
        assert_eq!(last_pose(&third).device, 0);
        assert_eq!(last_pose(&third).velocity, [0.0; 3]);
        assert_eq!(
            pipeline.take_identity_notice(),
            Some(IdentityNotice::Rebound { number: 1 })
        );
        assert_device_list(&pipeline.advance_to(2_000_000)[0], &entries(&['1', '2']));
    }
}

#[test]
fn late_identification_reuses_an_already_free_serial_device_and_preserves_its_other_owner() {
    let directory = NamingDirectory::new();
    let path = directory.names_path();
    let serial = "FIXTURE-FREE-OWNER";
    let other = "FIXTURE-SAVED-OTHER-OWNER";
    seed_private_names(&path, 2, &[(1, Some(serial)), (2, Some(other))]);
    let (pipeline, _) = stored_pipeline(&path);
    let mut pipeline = pipeline.with_prediction(true, 0);
    identify(&mut pipeline, 10, 1, serial);
    first_frame(&mut pipeline, 1, 20);
    feed(&mut pipeline, pair_report(30, 1, true));
    let anonymous = first_frame(&mut pipeline, 2, 40);
    assert_device_list(&anonymous[0], &entries(&['1', '2']));
    assert_eq!(last_pose(&anonymous).device, 1);

    feed(&mut pipeline, serial_report(50, 2, serial));
    assert!(
        pipeline
            .calibration_devices()
            .iter()
            .all(|device| !device.connected)
    );
    assert_eq!(pipeline.take_identity_notice(), None);
    let pose = feed(&mut pipeline, velocity_frame(60, 2));
    assert!(matches!(&pose[..], [packet] if matches!(packet.payload, Payload::Pose(_))));
    assert_eq!(last_pose(&pose).device, 0);
    assert_eq!(last_pose(&pose).velocity, [0.0; 3]);
    assert_eq!(
        pipeline.take_identity_notice(),
        Some(IdentityNotice::Rebound { number: 1 })
    );
    let table = read_name_table(&path);
    let rows = table["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(
        rows[0]["id"].as_str() == Some("a000000002"),
        "the known tracker now owns the new endpoint"
    );
    assert!(
        rows[1]["serial"].as_str() == Some(other) && rows[1]["id"].is_null(),
        "the other tracker's row survives without the old endpoint"
    );

    identify(&mut pipeline, 70, 3, other);
    let owner = first_frame(&mut pipeline, 3, 80);
    assert_eq!(last_pose(&owner).device, 1);
    assert_eq!(
        pipeline.take_identity_notice(),
        Some(IdentityNotice::Rebound { number: 2 })
    );
    assert_eq!(pipeline.device_count(), 2);
    assert_eq!(table_next(&path), 3);
}

#[test]
fn each_announced_connection_waits_but_unannounced_carryover_routes_immediately() {
    let directory = NamingDirectory::new();
    let path = directory.names_path();
    let (mut pipeline, _) = stored_pipeline(&path);
    assert_device_list(&first_frame(&mut pipeline, 2, 5)[0], &entries(&['1']));
    feed(&mut pipeline, pair_report(10, 1, false));
    for when in [11, 10_000_009] {
        let report = tracker_report(when, 1, 0, [1.0; 3]);
        let (packets, sample) = pipeline.report_with_sample(&report, when);
        assert!(
            packets
                .iter()
                .all(|packet| !matches!(packet.payload, Payload::Pose(_)))
        );
        assert!(sample.is_none());
        assert_eq!(pipeline.device_count(), 1);
    }
    assert_eq!(
        last_pose(&first_frame(&mut pipeline, 1, 10_000_010)).device,
        1
    );
    feed(&mut pipeline, pair_report(10_000_011, 1, false));
    assert!(!pipeline.calibration_devices()[1].connected);
    assert!(first_frame(&mut pipeline, 1, 10_000_012).is_empty());
    feed(
        &mut pipeline,
        serial_report(10_000_013, 1, "FIXTURE-IDENTIFIED-ON-RETRY"),
    );
    assert_eq!(
        last_pose(&first_frame(&mut pipeline, 1, 10_000_014)).device,
        1
    );
    assert!(pipeline.calibration_devices()[1].connected);
    assert_eq!(pipeline.stats().identify_wait_poses, 3);
    assert_eq!(pipeline.take_identity_notice(), None);
}

#[test]
fn late_serial_corrects_all_four_table_cases_without_changing_the_live_name() {
    let serial = "FIXTURE-LATE-TRACKER";
    for (rows, endpoint, before, after, row_count) in [
        (vec![(1, Some(serial))], 2, '2', '1', 1),
        (vec![(1, Some("FIXTURE-OTHER-TRACKER"))], 1, '1', '2', 2),
        (vec![(1, None)], 1, '1', '1', 1),
        (vec![(1, Some(serial))], 1, '1', '1', 1),
    ] {
        let directory = NamingDirectory::new();
        let path = directory.names_path();
        seed_private_names(&path, 2, &rows);
        let (mut pipeline, _) = stored_pipeline(&path);
        assert_device_list(
            &first_frame(&mut pipeline, endpoint, 10)[0],
            &entries(&[before]),
        );
        for at in [11, 12] {
            assert!(feed(&mut pipeline, serial_report(at, endpoint, serial)).is_empty());
            let notice = (at == 11 && before != after).then(|| IdentityNotice::SessionName {
                current: u64::from(before.to_digit(10).unwrap()),
                next: Some(u64::from(after.to_digit(10).unwrap())),
            });
            assert_eq!(pipeline.take_identity_notice(), notice);
        }
        assert_device_list(&pipeline.advance_to(1_000_000)[0], &entries(&[before]));
        let table = read_name_table(&path);
        let rows = table["rows"].as_array().unwrap();
        assert_eq!(rows.len(), row_count);
        let row = rows
            .iter()
            .find(|row| row["serial"].as_str() == Some(serial))
            .unwrap();
        assert!(
            row["id"].as_str() == Some(&format!("a0000000{endpoint:02x}")),
            "the repaired row owns the fixture endpoint"
        );
        assert!(rows.iter().filter(|other| other["id"] == row["id"]).count() == 1);

        drop(pipeline);
        let (mut restarted, notice) = stored_pipeline(&path);
        assert!(notice.is_none());
        assert_device_list(
            &first_frame(&mut restarted, endpoint, 10)[0],
            &entries(&[after]),
        );
    }
}

#[test]
fn recorded_slot_reuse_never_routes_b_to_a_even_if_notices_were_missed() {
    let serial_a = "FIXTURE-REPLAY-A";
    let serial_b = "FIXTURE-REPLAY-B";
    for (unpair_a, announce_b) in [(true, true), (false, true), (false, false)] {
        let directory = NamingDirectory::new();
        let path = directory.names_path();
        let (mut pipeline, _) = stored_pipeline(&path);
        let mut reports = vec![
            pair_report(10, 1, false),
            serial_report(11, 1, serial_a),
            tracker_report(12, 1, 0, [1.0; 3]),
        ];
        if unpair_a {
            reports.push(pair_report(20, 1, true));
        }
        if announce_b {
            reports.push(pair_report(30, 1, false));
        }
        reports.extend([
            serial_report(31, 1, serial_b),
            tracker_report(32, 1, 0, [2.0; 3]),
            pair_report(40, 2, false),
            serial_report(41, 2, serial_a),
            tracker_report(42, 2, 0, [3.0; 3]),
            tracker_report(43, 1, 1, [4.0; 3]),
        ]);
        let header = Header {
            tool: "synthetic identity replay".to_owned(),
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
        let count = reports.len() as u64;
        for mut raw in reports {
            // The synthetic endpoints also encode two different slot hints.
            let (slot_byte, endpoint_byte) = if raw.bytes[0] == 0x18 {
                (7, 11)
            } else {
                (4, 8)
            };
            raw.bytes[slot_byte] |= raw.bytes[endpoint_byte];
            recording.write_record(&Record::Input(raw)).unwrap();
        }
        recording
            .write_record(&Record::Footer {
                mono_us: 43,
                wall_ms: Some(0),
                reports: count,
                malformed: 0,
                estimated_lost: None,
                dropped_reports: None,
                reason: EndReason::Complete,
                time_reversed: 0,
            })
            .unwrap();
        let body = String::from_utf8(recording.into_inner()).unwrap();
        let output = replay_raw(&mut pipeline, &body);
        let poses: Vec<_> = output
            .iter()
            .filter_map(|(_, packet)| match &packet.payload {
                Payload::Pose(pose) => Some((pose.device, pose.position[0])),
                _ => None,
            })
            .collect();
        assert_eq!(poses, [(0, 1.0), (1, 2.0), (0, 3.0), (1, 4.0)]);
        let lists: Vec<_> = output
            .iter()
            .filter_map(|(_, packet)| match &packet.payload {
                Payload::DeviceList(list) => Some(list),
                _ => None,
            })
            .collect();
        assert_eq!(lists, [&entries(&['1']), &entries(&['1', '2'])]);
        assert_eq!(
            pipeline.take_identity_notice(),
            Some(IdentityNotice::Rebound { number: 1 })
        );
        let table = read_name_table(&path);
        let rows = table["rows"].as_array().unwrap();
        assert!(
            rows[0]["serial"].as_str() == Some(serial_a)
                && rows[0]["id"].as_str() == Some("a200000002"),
            "the first fixture tracker moved to the second slot"
        );
        assert!(
            rows[1]["serial"].as_str() == Some(serial_b)
                && rows[1]["id"].as_str() == Some("a100000001"),
            "the second fixture tracker owns the first slot"
        );
    }
}

#[test]
fn occupied_or_incompatible_names_are_reserved_for_the_run_without_adding_a_table_row() {
    let serial = "FIXTURE-PERSISTED-TRACKER";
    for (retired, peer_serial, preferred_index, current) in [
        (false, Some(serial), 2, 2),
        (true, None, 1, 2),
        (true, Some(serial), 2, 3),
    ] {
        let directory = NamingDirectory::new();
        let path = directory.names_path();
        seed_private_names(&path, 2, &[(1, Some(serial))]);
        let (mut pipeline, _) = stored_pipeline(&path);
        if current == 3 {
            // A late, different serial keeps the old live device while moving its saved alias.
            first_frame(&mut pipeline, 1, 10);
            feed(
                &mut pipeline,
                serial_report(11, 1, "FIXTURE-OTHER-LIVE-TRACKER"),
            );
            pipeline.take_identity_notice();
        } else if retired {
            identify(&mut pipeline, 5, 1, serial);
            first_frame(&mut pipeline, 1, 10);
        } else {
            first_frame(&mut pipeline, 1, 10);
        }
        if retired {
            feed(&mut pipeline, pair_report(20, 1, true));
        }
        if let Some(value) = peer_serial {
            identify(&mut pipeline, 22, preferred_index, value);
        }
        let packets = first_frame(&mut pipeline, preferred_index, 24);
        let current_char = char::from_digit(current as u32, 10).unwrap();
        assert_device_list(&packets[0], &entries(&['1', current_char]));
        assert_eq!(last_pose(&packets).device, 1);
        assert_eq!(
            pipeline.take_identity_notice(),
            Some(IdentityNotice::SessionName {
                current,
                next: peer_serial.map(|_| 1),
            })
        );
        assert_eq!(
            last_pose(&first_frame(&mut pipeline, preferred_index, 25)).device,
            1
        );
        assert_eq!(pipeline.take_identity_notice(), None);
        let table = read_name_table(&path);
        let rows = table["rows"].as_array().unwrap();
        assert_eq!(rows.len(), if current == 3 { 2 } else { 1 });
        assert!(
            rows.iter()
                .all(|row| row["number"].as_u64() != Some(current))
        );
        assert!(
            rows[0]["serial"].as_str() == Some(serial),
            "the private table retains the named tracker"
        );
        assert_eq!(rows[0]["number"], 1);
        assert_eq!(table_next(&path), current + 1);
    }
}

#[test]
fn persisted_names_survive_restarting_with_a_different_arrival_order() {
    let directory = NamingDirectory::new();
    let path = directory.names_path();
    assert!(!path.exists());
    {
        let (mut pipeline, notice) = stored_pipeline(&path);
        assert!(notice.is_none());
        assert_eq!(table_next(&path), 1);
        for (endpoint, labels) in [(1, &['1'][..]), (2, &['1', '2']), (3, &['1', '2', '3'])] {
            let packets = first_frame(&mut pipeline, endpoint, u64::from(endpoint) * 8_000);
            assert_device_list(&packets[0], &entries(labels));
            assert_eq!(last_pose(&packets).device, endpoint - 1);
        }
        assert_eq!(pipeline.tracker_name_counts(), (3, 3));
    }
    assert_eq!(table_next(&path), 4);

    let (mut pipeline, notice) = stored_pipeline(&path);
    assert!(notice.is_none());
    for (index, (endpoint, labels)) in [
        (3, &['3'][..]),
        (1, &['3', '1']),
        (2, &['3', '1', '2']),
        (4, &['3', '1', '2', '4']),
    ]
    .into_iter()
    .enumerate()
    {
        let packets = first_frame(&mut pipeline, endpoint, (index as u64 + 1) * 8_000);
        assert_device_list(&packets[0], &entries(labels));
        assert_eq!(usize::from(last_pose(&packets).device), index);
    }
    assert_eq!(pipeline.tracker_name_counts(), (4, 1));
    assert_eq!(table_next(&path), 5);
}

#[test]
fn dashboard_join_facts_keep_serial_identity_and_only_the_current_bound_slot() {
    use openut::calib_flow::devices::{CalibrationDeviceState, CalibrationDevices, TrackerRow};
    use openut_core::{display::UserState, state::Connection, tracker::Serial};

    let serial = "SYNTHETIC_DASHBOARD_REBOUND";
    let in_slot = |mut raw: RawReport, slot: u8| {
        let index = if raw.bytes[0] == 0x18 { 7 } else { 4 };
        raw.bytes[index] = 0xa0 | slot;
        raw
    };
    let mut pipeline = pipeline();
    feed(&mut pipeline, in_slot(pair_report(10, 1, false), 1));
    feed(&mut pipeline, in_slot(serial_report(11, 1, serial), 1));
    feed(
        &mut pipeline,
        in_slot(tracker_report(20, 1, 0, [0.0; 3]), 1),
    );
    let facts = pipeline.calibration_devices();
    assert_eq!(facts[0].serial, Some(Serial(serial.to_owned())));
    assert_eq!(facts[0].slot, Some(1));
    feed(&mut pipeline, in_slot(pair_report(30, 1, true), 1));
    let facts = pipeline.calibration_devices();
    assert!(!facts[0].connected);
    assert_eq!(
        facts[0].slot, None,
        "decoder's old slot is not a live binding"
    );
    let unknown = TrackerRow {
        serial: None,
        slot: Some(1),
        connection: Connection::Dongle,
        standby: false,
        state: Some(UserState::Ok),
    };
    let cards = CalibrationDevices::build(&[], &[unknown], &facts, Duration::from_micros(30));
    assert_eq!(cards.trackers[0].unwrap().id, None);
    assert!(cards.trackers[1].is_none());

    feed(&mut pipeline, in_slot(pair_report(40, 2, false), 4));
    feed(&mut pipeline, in_slot(serial_report(41, 2, serial), 4));
    feed(
        &mut pipeline,
        in_slot(tracker_report(50, 2, 0, [0.0; 3]), 4),
    );
    let facts = pipeline.calibration_devices();
    assert_eq!(facts.len(), 1);
    assert_eq!(facts[0].slot, Some(4));
    let registered = TrackerRow {
        serial: Some(Serial(serial.to_owned())),
        slot: Some(1),
        connection: Connection::Dongle,
        standby: false,
        state: Some(UserState::Ok),
    };
    let cards = CalibrationDevices::build(&[], &[registered], &facts, Duration::from_micros(50));
    assert_eq!(
        (
            cards.trackers[0].unwrap().id,
            cards.trackers[0].unwrap().state
        ),
        (Some(0), CalibrationDeviceState::Tracking)
    );
    assert!(!format!("{facts:?} {cards:?}").contains(serial));
}

#[test]
fn dashboard_extra_devices_use_saved_name_order_and_only_recent_poses() {
    use openut::calib_flow::devices::{CalibrationDeviceState, CalibrationDevices};

    let directory = NamingDirectory::new();
    let path = directory.names_path();
    {
        let (mut seed, _) = stored_pipeline(&path);
        first_frame(&mut seed, 1, 8_000);
        first_frame(&mut seed, 2, 16_000);
    }
    let (mut pipeline, _) = stored_pipeline(&path);
    first_frame(&mut pipeline, 2, 1_000_000);
    let waiting = tracker_report_with_status(2_000_000, 1, 1, [0.0; 3], 3);
    pipeline.report(&waiting, waiting.mono_us);
    let trackers = pipeline.calibration_devices();
    assert_eq!(
        trackers
            .iter()
            .map(|tracker| (tracker.device, tracker.name_number))
            .collect::<Vec<_>>(),
        [(0, 2), (1, 1)]
    );
    let cards = CalibrationDevices::build(&[], &[], &trackers, Duration::from_secs(4));
    let cards: Vec<_> = cards.trackers.into_iter().flatten().collect();
    assert_eq!(
        cards.iter().map(|card| card.id).collect::<Vec<_>>(),
        [Some(1), Some(0)]
    );
    assert_eq!(cards[0].state, CalibrationDeviceState::Waiting);
    assert_eq!(
        cards[1].state,
        CalibrationDeviceState::Tracking,
        "three seconds exactly remains connected"
    );
    let cards = CalibrationDevices::build(&[], &[], &trackers, Duration::from_micros(4_000_001));
    assert!(cards.trackers[1].is_none());

    // A non-tracking pose is still received data. Text alone must not make an
    // old pose look recent; an unmatched stale device leaves the extra cards.
    let invalid = tracker_report_with_status(6_000_000, 2, 2, [0.0; 3], 0);
    pipeline.report(&invalid, invalid.mono_us);
    let trackers = pipeline.calibration_devices();
    assert_eq!(trackers[0].last_pose_at, Duration::from_secs(6));
    assert_eq!(trackers[0].tracking_state, 0);
    let cards = CalibrationDevices::build(&[], &[], &trackers, Duration::from_secs(6));
    assert_eq!(
        cards.trackers[0].unwrap().state,
        CalibrationDeviceState::Waiting
    );
    assert!(cards.trackers[1].is_none());
}

#[test]
fn a_known_device_streaming_past_utc_midnight_refreshes_its_last_seen_day_once() {
    const DAY_MS: i64 = 86_400_000;
    let directory = NamingDirectory::new();
    let path = directory.names_path();
    {
        let (mut pipeline, notice) = stored_pipeline(&path);
        assert!(notice.is_none());
        first_frame(&mut pipeline, 1, 8_000);
    }

    let (mut pipeline, notice) = stored_pipeline(&path);
    assert!(notice.is_none());
    assert_device_list(&first_frame(&mut pipeline, 1, 8_000)[0], &entries(&['1']));
    assert_eq!(
        read_name_table(&path)["rows"][0]["last_seen_utc"].as_str(),
        Some("1970-01-01")
    );
    for (sequence, wall_ms) in [(1, DAY_MS), (2, 2 * DAY_MS)] {
        let at = (u64::from(sequence) + 1) * 8_000;
        let mut report = tracker_report(at, 1, sequence, [1.0; 3]);
        report.wall_ms = wall_ms;
        assert_eq!(last_pose(&pipeline.report(&report, at)).device, 0);
        assert_eq!(
            read_name_table(&path)["rows"][0]["last_seen_utc"].as_str(),
            Some("1970-01-02")
        );
    }
    assert_device_list(&pipeline.advance_to(1_000_000)[0], &entries(&['1']));
    assert_eq!(pipeline.tracker_name_counts(), (1, 0));
    assert_eq!(table_next(&path), 2);
}

#[test]
fn a_failing_save_only_falls_back_for_its_new_tracker_and_does_not_consume_a_name() {
    let directory = NamingDirectory::new();
    let path = directory.names_path();
    {
        let (mut pipeline, notice) = stored_pipeline(&path);
        assert!(notice.is_none());
        first_frame(&mut pipeline, 1, 8_000);
    }
    assert_eq!(table_next(&path), 2);

    let mut store = TrackerNamesFile::new(Some(path.clone()));
    let (names, notice) = store.load();
    assert!(notice.is_none());
    let tries = Rc::new(Cell::new(0));
    let counted = Rc::clone(&tries);
    let mut pipeline = pipeline().with_tracker_names(names, move |bytes| {
        let attempt = counted.get() + 1;
        counted.set(attempt);
        if attempt <= 2 {
            Err(io::ErrorKind::PermissionDenied.into())
        } else {
            store.save(bytes)
        }
    });
    assert!(!pipeline.take_tracker_name_save_notice());

    for (index, (endpoint, labels, warning, attempts)) in [
        (3, &['A'][..], true, 1),
        (1, &['A', '1'], false, 1),
        (4, &['A', '1', 'C'], false, 2),
        (5, &['A', '1', 'C', '2'], false, 3),
    ]
    .into_iter()
    .enumerate()
    {
        let packets = first_frame(&mut pipeline, endpoint, (index as u64 + 1) * 8_000);
        assert_device_list(&packets[0], &entries(labels));
        assert_eq!(pipeline.take_tracker_name_save_notice(), warning);
        assert!(!pipeline.take_tracker_name_save_notice());
        assert_eq!(tries.get(), attempts);
        assert_eq!(table_next(&path), if attempts <= 2 { 2 } else { 3 });
    }

    let at = 50_000;
    let again = tracker_report(at, 3, 1, [3.0; 3]);
    assert_eq!(last_pose(&pipeline.report(&again, at)).device, 0);
    assert_eq!(tries.get(), 3);
    assert!(!pipeline.take_tracker_name_save_notice());
    assert_eq!(pipeline.tracker_name_counts(), (2, 1));
    assert_device_list(
        &pipeline.advance_to(1_000_000)[0],
        &entries(&['A', '1', 'C', '2']),
    );
}

#[test]
fn late_serial_repairs_the_table_without_reporting_a_letter_name_as_a_number() {
    let directory = NamingDirectory::new();
    let path = directory.names_path();
    let serial = "FIXTURE-RECOVERED-NAME";
    seed_private_names(&path, 2, &[(1, Some(serial))]);
    let mut store = TrackerNamesFile::new(Some(path.clone()));
    let (names, _) = store.load();
    let mut fail_first = true;
    let mut pipeline = pipeline().with_tracker_names(names, move |bytes| {
        if std::mem::take(&mut fail_first) {
            Err(io::ErrorKind::PermissionDenied.into())
        } else {
            store.save(bytes)
        }
    });
    assert_device_list(&first_frame(&mut pipeline, 2, 10)[0], &entries(&['A']));
    assert!(pipeline.take_tracker_name_save_notice());

    feed(&mut pipeline, serial_report(20, 2, serial));
    assert_eq!(pipeline.take_identity_notice(), None);
    assert_device_list(&pipeline.advance_to(1_000_000)[0], &entries(&['A']));
    drop(pipeline);

    let (mut restarted, notice) = stored_pipeline(&path);
    assert!(notice.is_none());
    assert_device_list(&first_frame(&mut restarted, 2, 10)[0], &entries(&['1']));
}

fn seed_name_table(path: &Path, wall_ms: impl Fn(u8) -> i64) {
    for first in [1_u8, 9, 17, 25] {
        let (mut pipeline, notice) = stored_pipeline(path);
        assert!(notice.is_none());
        for endpoint in first..first + 8 {
            let at = (u64::from(endpoint - first) + 1) * 8_000;
            let mut report = tracker_report(at, endpoint, 0, [0.0; 3]);
            report.wall_ms = wall_ms(endpoint);
            pipeline.report(&report, at);
        }
    }
    assert_eq!(table_next(path), 33);
}

#[test]
fn non_pose_reports_protect_a_known_source_from_eviction_before_its_first_pose() {
    let directory = NamingDirectory::new();
    let path = directory.names_path();
    seed_name_table(&path, |endpoint| i64::from(endpoint - 1) * 86_400_000);
    let full_table = fs::read(&path).expect("read full name table");
    let text = b"NADS-fixture";
    let mut text_bytes = vec![0x28, 0xa0, 0, 0, 0xa0, 0, 0, 0, 1, 1, 1, text.len() as u8];
    text_bytes.extend_from_slice(text);
    for known_report in [
        pair_report(8_000, 1, false),
        RawReport {
            mono_us: 8_000,
            wall_ms: 0,
            bytes: text_bytes,
        },
    ] {
        fs::write(&path, &full_table).expect("restore fixture table");
        let (mut pipeline, notice) = stored_pipeline(&path);
        assert!(notice.is_none());
        assert!(
            pipeline
                .report(&known_report, known_report.mono_us)
                .is_empty()
        );
        assert_eq!(pipeline.device_count(), 0);
        assert_eq!(pipeline.tracker_name_counts(), (32, 0));

        let packets = first_frame(&mut pipeline, 33, 16_000);
        assert_device_list(
            &packets[0],
            &[DeviceEntry {
                device: 0,
                name: "OpenUT-tracker-33".to_owned(),
            }],
        );
        assert_eq!(pipeline.tracker_name_counts(), (32, 1));
        assert_eq!(table_next(&path), 34);
        let saved = read_name_table(&path);
        let numbers: BTreeSet<_> = saved["rows"]
            .as_array()
            .expect("name rows")
            .iter()
            .filter_map(|row| row["number"].as_u64())
            .collect();
        assert!(numbers.contains(&1));
        assert!(!numbers.contains(&2));
        assert!(numbers.contains(&33));
    }
}

#[test]
fn a_known_ninth_source_refreshes_its_saved_name_without_getting_a_route() {
    const DAY_MS: i64 = 86_400_000;
    let directory = NamingDirectory::new();
    let path = directory.names_path();
    seed_name_table(&path, |endpoint| match endpoint {
        9 => 0,
        10 => DAY_MS,
        _ => 2 * DAY_MS,
    });
    let report_at = |endpoint, at| RawReport {
        wall_ms: 2 * DAY_MS,
        ..tracker_report(at, endpoint, 0, [0.0; 3])
    };

    {
        let (mut pipeline, notice) = stored_pipeline(&path);
        assert!(notice.is_none());
        for endpoint in 1..=u8::try_from(MAX_DEVICES).unwrap() {
            let at = u64::from(endpoint) * 8_000;
            let packets = pipeline.report(&report_at(endpoint, at), at);
            assert_eq!(last_pose(&packets).device, endpoint - 1);
        }
        for (endpoint, at) in [(9, 72_000), (33, 80_000)] {
            let (packets, sample) = pipeline.report_with_sample(&report_at(endpoint, at), at);
            assert!(packets.is_empty());
            assert!(sample.is_none());
        }
        let roster = pipeline.advance_to(1_000_000);
        assert_eq!(roster.len(), 1);
        assert_device_list(
            &roster[0],
            &entries(&['1', '2', '3', '4', '5', '6', '7', '8']),
        );
        assert_eq!(pipeline.device_count(), MAX_DEVICES);
        assert_eq!(pipeline.stats().routing_capacity_poses, 2);
        assert_eq!(pipeline.tracker_name_counts(), (32, 0));
        assert_eq!(table_next(&path), 33);
        let table = read_name_table(&path);
        let ninth = table["rows"]
            .as_array()
            .expect("name rows")
            .iter()
            .find(|row| row["number"] == 9)
            .expect("ninth source name");
        assert_eq!(ninth["last_seen_utc"].as_str(), Some("1970-01-03"));
    }

    let (mut pipeline, notice) = stored_pipeline(&path);
    assert!(notice.is_none());
    let roster = [
        DeviceEntry {
            device: 0,
            name: "OpenUT-tracker-33".to_owned(),
        },
        DeviceEntry {
            device: 1,
            name: "OpenUT-tracker-9".to_owned(),
        },
    ];
    let newly_assigned = pipeline.report(&report_at(33, 8_000), 8_000);
    assert_device_list(&newly_assigned[0], &roster[..1]);
    let table = read_name_table(&path);
    assert!(
        table["rows"]
            .as_array()
            .is_some_and(|rows| { rows.len() == 32 && rows.iter().all(|row| row["number"] != 10) })
    );
    let previously_dropped = pipeline.report(&report_at(9, 16_000), 16_000);
    assert_device_list(&previously_dropped[0], &roster);
    assert_eq!(last_pose(&previously_dropped).device, 1);
    assert_eq!(table_next(&path), 34);
}

#[test]
fn invalid_name_tables_are_quarantined_and_the_next_run_starts_fresh() {
    let directory = NamingDirectory::new();
    let path = directory.names_path();
    fs::create_dir_all(path.parent().expect("table parent")).expect("create OpenUT directory");
    for invalid in [
        &b"{"[..],
        br#"{"schema":3,"next":1,"rows":[]}"#,
        br#"{"schema":1,"rows":[]}"#,
        &[0xff, 0x00, 0x04],
    ] {
        fs::write(&path, invalid).expect("write invalid synthetic table");
        let (mut pipeline, notice) = stored_pipeline(&path);
        assert!(matches!(notice, Some(TrackerNamesLoadNotice::Recreated)));
        assert!(
            fs::read(path.with_extension("json.bad")).is_ok_and(|bytes| bytes == invalid),
            "quarantine retains the failed table and replaces the previous backup"
        );
        assert_eq!(table_next(&path), 1);
        let packets = first_frame(&mut pipeline, 1, 8_000);
        assert_device_list(&packets[0], &entries(&['1']));
        assert_eq!(table_next(&path), 2);
    }
    let (_, notice) = stored_pipeline(&path);
    assert!(notice.is_none());
}

#[test]
fn the_source_identifier_stays_out_of_public_pipeline_outputs_and_exports() {
    const SERIAL: &str = "synthetic-pipeline-identity-430";
    let directory = NamingDirectory::new();
    let path = directory.names_path();
    let (mut pipeline, notice) = stored_pipeline(&path);
    assert!(notice.is_none());
    let marker = [0xf0, 0xac, 0x39, 0xdf, 0x8e];
    let moved_marker = [0xf0, 0xac, 0x39, 0xdf, 0x9a];
    let serial_hex = SERIAL
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .concat();
    let assert_public = |kind: &str, contents: &[u8]| {
        let rendered = String::from_utf8_lossy(contents).to_ascii_lowercase();
        assert!(
            !rendered.contains(SERIAL) && !rendered.contains(&serial_hex),
            "{kind} contains a serial number"
        );
        for marker in [marker, moved_marker] {
            assert!(
                !contents.windows(marker.len()).any(|bytes| bytes == marker),
                "{kind} contains an identifier byte sequence"
            );
            let hex = marker.map(|byte| format!("{byte:02x}"));
            assert!(
                [
                    hex.concat(),
                    hex.join(":"),
                    hex.join("-"),
                    hex.join(" "),
                    hex.join(", "),
                    marker.map(|byte| byte.to_string()).join(", "),
                ]
                .iter()
                .all(|value| !rendered.contains(value)),
                "{kind} contains an identifier representation"
            );
        }
    };

    let serial_report = |at_us, marker: [u8; 5]| {
        let message = format!("NADS{SERIAL}");
        let mut bytes = vec![0x28, 0xa0, 0, 0];
        bytes.extend(marker);
        bytes.extend([1, 1, u8::try_from(message.len()).expect("short fixture")]);
        bytes.extend(message.as_bytes());
        RawReport {
            mono_us: at_us,
            wall_ms: 0,
            bytes,
        }
    };

    let at = 8_000;
    let identity = serial_report(at - 1, marker);
    assert!(
        pipeline.report(&identity, at - 1).is_empty(),
        "the identity report must not publish a bridge packet"
    );
    let mut raw = tracker_report(at, marker[4], 0, [1.0, 2.0, 3.0]);
    raw.bytes[4..9].copy_from_slice(&marker);
    let (mut packets, sample) = pipeline.report_with_sample(&raw, at);
    assert_device_list(&packets[0], &entries(&['1']));
    let moved_at = at + 1_000_001;
    let moved_identity = serial_report(moved_at - 1, moved_marker);
    packets.extend(pipeline.report(&moved_identity, moved_at - 1));
    let mut moved = tracker_report(moved_at, moved_marker[4], 0, [4.0, 5.0, 6.0]);
    moved.bytes[4..9].copy_from_slice(&moved_marker);
    let rebound_packets = pipeline.report(&moved, moved_at);
    assert_eq!(last_pose(&rebound_packets).device, 0);
    packets.extend(rebound_packets);
    let rebind = pipeline.take_identity_notice().expect("rebind notice");
    assert!(matches!(
        rebind,
        openut::run::pipeline::IdentityNotice::Rebound { number: 1 }
    ));
    assert_public("app log notice", rebind.to_string().as_bytes());

    let private_table = fs::read(&path).expect("read private name table");
    let stored: serde_json::Value = serde_json::from_slice(&private_table)
        .unwrap_or_else(|_| panic!("invalid synthetic private table"));
    assert!(
        stored["rows"][0]["serial"].as_str() == Some(SERIAL),
        "the private table must contain the fixture serial number"
    );
    let moved_id = moved_marker.map(|byte| format!("{byte:02x}")).concat();
    assert!(
        String::from_utf8_lossy(&private_table)
            .to_ascii_lowercase()
            .contains(&moved_id),
        "the private table must contain the fixture identifier"
    );
    let names = TrackerNames::from_json(&private_table)
        .unwrap_or_else(|_| panic!("private name table did not round-trip"));

    let mut decoder = Decoder::default();
    let identification = decoder.decode(&identity.bytes);
    assert!(
        matches!(identification, DongleEvent::Text { .. }),
        "the identity report must decode as a text event"
    );
    let event = decoder.decode(&raw.bytes);
    let address = decoder
        .tracker_identifier(TrackerLabel('A'))
        .expect("fixture resolved its opaque identifier");
    let status = pipeline.status();
    let public_debug = format!(
        "{raw:?} {identity:?} {identification:?} {event:?} {address:?} {names:?} {status:?} {packets:?} {rebind:?} {:?}",
        pipeline.stats()
    );
    assert_public("debug output", public_debug.as_bytes());
    for status in status {
        assert_public("console status", status.to_string().as_bytes());
    }
    for packet in &packets {
        let encoded = openut_bridge::encode(packet).expect("encode public bridge packet");
        assert_public("SteamVR packet", &encoded);
    }

    let mut calibration =
        CalibrationFlow::new(CalibrationFlowConfig::default(), AxisMap::IDENTITY, None);
    calibration.set_fingerprint(SpaceFingerprint::new(
        1,
        openut_space::Pose {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        },
        None,
    ));
    assert!(calibration.start(Duration::ZERO));
    let (device, sample) = sample.expect("named tracker still contributes to calibration");
    calibration.add_tracker(device, sample);
    calibration.cancel_at(Duration::from_micros(at + 1));
    let attempts = calibration.take_attempts();
    assert_eq!(attempts.len(), 1);
    let trace = &attempts[0].trace;
    assert!(matches!(
        trace.events.as_slice(),
        [AttemptEvent::Tracker { device: 0, .. }]
    ));
    let attempts_dir = directory.0.join("calibration-attempts");
    calib_attempt::write(&attempts_dir, trace).expect("write synthetic calibration attempt");
    let attempt_file = fs::read_dir(attempts_dir)
        .expect("read calibration directory")
        .next()
        .expect("saved calibration attempt")
        .expect("valid directory entry");
    assert_public(
        "calibration attempt trace",
        &fs::read(attempt_file.path()).expect("read calibration attempt"),
    );

    let header = Header {
        tool: "synthetic pipeline test".to_owned(),
        mode: Mode::Record,
        started_wall_ms: raw.wall_ms,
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
    let mut recording = RecordWriter::new(Vec::new(), &header).expect("make private recording");
    for report in [identity, raw, moved_identity, moved] {
        recording
            .write_record(&Record::Input(report))
            .expect("write private recording frame");
    }
    recording
        .write_record(&Record::Footer {
            mono_us: moved_at,
            wall_ms: Some(0),
            reports: 4,
            malformed: 0,
            estimated_lost: None,
            dropped_reports: None,
            reason: EndReason::Complete,
            time_reversed: 0,
        })
        .expect("finish private recording");
    let exported = anonymize_recording(Cursor::new(recording.into_inner()), None)
        .unwrap_or_else(|_| panic!("could not anonymize synthetic recording"));
    assert_public("anonymized recording", exported.as_bytes());
    let mut replay = Replay::new(Cursor::new(exported.as_bytes())).expect("read shareable export");
    let mut poses = 0;
    while let Some(frame) = replay.read_step().expect("read exported frame") {
        poses += usize::from(matches!(frame.event, Some(DongleEvent::Pose { .. })));
    }
    assert_eq!(poses, 2);
}

#[test]
fn replays_all_poses_at_125_hz_for_three_independent_trackers() {
    const FRAMES: u64 = 375;
    const INTERVAL_US: u64 = 8_000;
    let mut pipeline = pipeline();
    let mut devices = [None; 3];
    let mut last_sample_at = [None::<Duration>; 3];
    let mut wrapped = [false; 3];
    let mut last_list = None;
    let mut next_packet = 0;

    for frame in 0..FRAMES {
        for (index, (endpoint, phase)) in [(1_u8, 0_u8), (2, 87), (3, 211)].into_iter().enumerate()
        {
            let at_us = 1_000 + frame * INTERVAL_US + index as u64 * 2_000;
            let sequence = phase.wrapping_add(frame as u8);
            wrapped[index] |= frame != 0 && sequence == 0;
            let position = [f32::from(endpoint) * 10.0, frame as f32 / 128.0, 0.0];
            let report = tracker_report(at_us, endpoint, sequence, position);
            let (packets, sample) = pipeline.report_with_sample(&report, at_us);

            assert_eq!(
                packets
                    .iter()
                    .filter(|packet| matches!(packet.payload, Payload::Pose(_)))
                    .count(),
                1
            );
            let pose = last_pose(&packets);
            assert_eq!(pose.state, TrackingState::Tracked);
            assert_eq!(pose.position, position);
            let (calibration_device, sample) = sample.expect("each pose is usable for calibration");
            assert_eq!(calibration_device, u32::from(pose.device));
            assert_eq!(
                sample.pose.position,
                Vec3::new(f64::from(position[0]), f64::from(position[1]), 0.0)
            );
            assert_eq!(sample.at, Duration::from_micros(at_us));
            if let Some(last) = last_sample_at[index].replace(sample.at) {
                assert_eq!(sample.at - last, Duration::from_millis(8));
            }
            assert_eq!(*devices[index].get_or_insert(pose.device), pose.device);

            for packet in packets {
                assert_eq!(packet.seq, next_packet);
                next_packet += 1;
                assert_eq!(
                    openut_bridge::decode(&openut_bridge::encode(&packet).unwrap()).unwrap(),
                    packet
                );
                if let Payload::DeviceList(list) = packet.payload {
                    assert!(list.len() <= 3);
                    last_list = Some(list);
                }
            }
        }
    }

    assert_eq!(wrapped, [true; 3]);
    assert_eq!(
        devices
            .map(Option::unwrap)
            .into_iter()
            .collect::<BTreeSet<_>>()
            .len(),
        3
    );
    assert_eq!(last_list.unwrap(), entries(&['A', 'B', 'C']));
    let stats = pipeline.stats();
    assert_eq!(stats.poses, FRAMES * 3);
    assert_eq!(stats.malformed_reports, 0);
    assert_eq!(stats.invalid_pose_samples, 0);
    assert_eq!(stats.routing_capacity_poses, 0);
}

#[test]
fn five_endpoints_keep_their_device_count_and_identity_after_reconnect() {
    let mut pipeline = pipeline();
    let device_ids = [1_u8, 2, 3, 4, 5].map(|endpoint| {
        let at_us = u64::from(endpoint) * 8_000;
        let report = tracker_report(at_us, endpoint, 255, [f32::from(endpoint); 3]);
        last_pose(&pipeline.report(&report, at_us)).device
    });
    assert_eq!(device_ids.into_iter().collect::<BTreeSet<_>>().len(), 5);
    let expected = Payload::DeviceList(entries(&['A', 'B', 'C', 'D', 'E']));
    assert_eq!(pipeline.advance_to(1_000_000)[0].payload, expected);

    for (offset, unpaired) in [(1, true), (2, false)] {
        let at_us = 1_000_000 + offset;
        let report = pair_report(at_us, 3, unpaired);
        assert!(pipeline.report(&report, at_us).is_empty());
    }
    let identification = serial_report(1_000_003, 3, "TEST-RECONNECT-3");
    pipeline.report(&identification, identification.mono_us);
    let at_us = 1_008_000;
    let report = tracker_report(at_us, 3, 0, [33.0; 3]);
    let packets = pipeline.report(&report, at_us);
    assert_eq!(packets.len(), 1);
    assert_eq!(last_pose(&packets).device, device_ids[2]);
    assert_eq!(last_pose(&packets).position, [33.0; 3]);
    assert_eq!(pipeline.advance_to(2_000_000)[0].payload, expected);
    assert_eq!(pipeline.stats().routing_capacity_poses, 0);
}

#[test]
fn exhausting_registration_retains_existing_routes_and_notifies_only_once() {
    const LABELS: [char; MAX_DEVICES] = ['8', '7', '6', '5', '4', '3', '2', '1'];
    let directory = NamingDirectory::new();
    let path = directory.names_path();
    let endpoints = 1..=u8::try_from(MAX_DEVICES).unwrap();
    {
        let (mut pipeline, notice) = stored_pipeline(&path);
        assert!(notice.is_none());
        for (index, endpoint) in endpoints.clone().rev().enumerate() {
            first_frame(&mut pipeline, endpoint, (index as u64 + 1) * 8_000);
        }
    }
    let (mut pipeline, notice) = stored_pipeline(&path);
    assert!(notice.is_none());
    assert!(!pipeline.take_routing_capacity_notice());

    for endpoint in endpoints.clone() {
        let at_us = u64::from(endpoint) * 40_000;
        assert!(
            pipeline
                .report(&pair_report(at_us, endpoint, false), at_us)
                .is_empty()
        );
        let identification =
            serial_report(at_us + 500, endpoint, &format!("TEST-CAPACITY-{endpoint}"));
        pipeline.report(&identification, identification.mono_us);

        let pose_at = at_us + 1_000;
        let report = tracker_report(pose_at, endpoint, 255, [f32::from(endpoint); 3]);
        let (packets, sample) = pipeline.report_with_sample(&report, pose_at);
        assert_device_list(&packets[0], &entries(&LABELS[..usize::from(endpoint)]));
        assert_eq!(last_pose(&packets).device, endpoint - 1);
        assert_eq!(sample.unwrap().0, u32::from(endpoint - 1));

        let unpair_at = at_us + 2_000;
        assert!(
            pipeline
                .report(&pair_report(unpair_at, endpoint, true), unpair_at)
                .is_empty()
        );
        assert!(!pipeline.take_routing_capacity_notice());
    }

    for (at_us, endpoint, sequence, first_drop) in [
        (400_000, 9, 255, true),
        (408_000, 9, 0, false),
        (416_000, 10, 80, false),
    ] {
        let report = tracker_report(at_us, endpoint, sequence, [100.0; 3]);
        let (packets, sample) = pipeline.report_with_sample(&report, at_us);
        assert!(packets.is_empty());
        assert!(sample.is_none());
        assert_eq!(pipeline.take_routing_capacity_notice(), first_drop);
        assert!(!pipeline.take_routing_capacity_notice());
    }
    assert_eq!(pipeline.device_count(), MAX_DEVICES);
    assert_eq!(pipeline.tracker_name_counts(), (MAX_DEVICES, 0));
    assert_eq!(table_next(&path), u64::try_from(MAX_DEVICES).unwrap() + 1);
    assert_eq!(pipeline.stats().routing_capacity_poses, 3);

    for endpoint in endpoints {
        let at_us = 500_000 + u64::from(endpoint) * 40_000;
        assert!(
            pipeline
                .report(&pair_report(at_us, endpoint, false), at_us)
                .is_empty()
        );
        let identification =
            serial_report(at_us + 500, endpoint, &format!("TEST-CAPACITY-{endpoint}"));
        pipeline.report(&identification, identification.mono_us);

        let pose_at = at_us + 1_000;
        let position = f32::from(endpoint) + 20.0;
        let report = tracker_report(pose_at, endpoint, 0, [position; 3]);
        let (packets, sample) = pipeline.report_with_sample(&report, pose_at);
        assert_eq!(packets.len(), 1);
        let pose = last_pose(&packets);
        assert_eq!(pose.device, endpoint - 1);
        assert_eq!(pose.state, TrackingState::Tracked);
        assert_eq!(pose.position, [position; 3]);
        let (device, sample) =
            sample.expect("an existing endpoint still contributes to calibration");
        assert_eq!(device, u32::from(endpoint - 1));
        assert_eq!(sample.at, Duration::from_micros(pose_at));
        let position = f64::from(position);
        assert_eq!(
            sample.pose.position,
            Vec3::new(position, position, position)
        );
    }
    let repeated = pipeline.advance_to(1_000_000);
    assert_eq!(repeated.len(), 1);
    assert_device_list(&repeated[0], &entries(&LABELS));
    assert_eq!(pipeline.stats().routing_capacity_poses, 3);
    assert!(!pipeline.take_routing_capacity_notice());
}

#[test]
fn recalibration_reprojects_held_raw_positions_without_collecting_rotation_only() {
    let mut pipeline = pipeline();
    let orientation = [1.0, 0.0, 0.0, 0.0];
    let tracker = pose('A', 255, 2, [1.0, 2.0, 3.0], orientation);
    let (packets, sample) = pipeline.apply_event_with_sample(1, 1, &tracker);
    assert_eq!(sample.unwrap().1.pose.position, Vec3::new(1.0, 2.0, 3.0));
    assert_eq!(last_pose(&packets).position, [1.0, 2.0, 3.0]);

    pipeline.set_calibration(
        "+x+z-y".parse().unwrap(),
        Calibration::new(0.0, Vec3::new(2.0, 3.0, 4.0), 1.0),
    );
    let loss = pose('A', 0, 3, [f32::NAN; 3], orientation);
    let (packets, sample) = pipeline.apply_event_with_sample(2, 2, &loss);
    assert!(sample.is_none());
    assert_eq!(last_pose(&packets).state, TrackingState::RotationOnly);
    assert_eq!(last_pose(&packets).position, [3.0, 6.0, 2.0]);

    let invalid = pose('A', 1, 2, [1.0, f32::INFINITY, 3.0], orientation);
    let (packets, sample) = pipeline.apply_event_with_sample(3, 3, &invalid);
    assert!(sample.is_none());
    assert_eq!(last_pose(&packets).state, TrackingState::Invalid);
}

#[test]
fn replay_keeps_rotation_only_motion_out_of_the_calibration_collector() {
    let mut pipeline = pipeline();
    let mut calibration =
        CalibrationFlow::new(CalibrationFlowConfig::default(), AxisMap::IDENTITY, None);
    calibration.set_fingerprint(SpaceFingerprint::new(
        1,
        openut_space::Pose {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        },
        None,
    ));
    assert!(calibration.start(Duration::ZERO));
    let mut visual_samples = Vec::new();
    for (index, status) in [2, 3, 4, 0, 1, -1, 2].into_iter().enumerate() {
        let at = (index as u64 + 1) * 10_000;
        let position = if status == 2 {
            [0.5, 0.0, 0.0]
        } else {
            [f32::NAN; 3]
        };
        let event = pose('A', index as u8, status, position, [1.0, 0.0, 0.0, 0.0]);
        let (_, sample) = pipeline.apply_event_with_sample(at, at, &event);
        let motion = pipeline
            .take_tracker_motion()
            .expect("routed pose has visual motion input");
        assert_eq!(motion.tracker, 0);
        assert_eq!(motion.rotation_only, matches!(status, 3 | 4));
        assert_eq!(motion.sample.is_some(), matches!(status, 2..=4));
        if let Some(sample) = motion.sample {
            assert_eq!(sample.at, Duration::from_micros(at));
            if status != 2 {
                assert_eq!(sample.pose.position, Vec3::ZERO);
            }
            visual_samples.push(status);
        }
        assert!(pipeline.take_tracker_motion().is_none());
        assert_eq!(sample.is_some(), status == 2);
        if let Some((tracker, sample)) = sample {
            calibration.add_tracker(tracker, sample);
        }
    }
    assert_eq!(visual_samples, [2, 3, 4, 2]);
    calibration.cancel_at(Duration::from_millis(80));
    let attempts = calibration.take_attempts();
    assert_eq!(attempts.len(), 1);
    assert_eq!(
        attempts[0]
            .trace
            .events
            .iter()
            .filter(|event| matches!(event, AttemptEvent::Tracker { .. }))
            .count(),
        2
    );
    pipeline.advance_to(80_000);
    assert!(pipeline.take_tracker_motion().is_none());
}

#[test]
fn raw_flagged_statuses_drive_the_pipeline_by_their_lower_nibble() {
    let mut pipeline = pipeline();

    let initial_loss = tracker_report_with_status(1, 1, 0, [f32::NAN; 3], 19);
    let (packets, sample) = pipeline.report_with_sample(&initial_loss, 1);
    assert!(sample.is_none());
    assert_eq!(last_pose(&packets).state, TrackingState::Invalid);

    let tracked = tracker_report_with_status(2, 1, 1, [1.0, 2.0, 3.0], 18);
    let (packets, sample) = pipeline.report_with_sample(&tracked, 2);
    assert!(sample.is_some());
    let pose = last_pose(&packets);
    assert_eq!(pose.state, TrackingState::Tracked);
    assert_eq!(pose.position, [1.0, 2.0, 3.0]);
    assert_eq!(pose.velocity, [0.0; 3]);
    assert_eq!(pose.angular_velocity, [0.0; 3]);

    let loss = tracker_report_with_status(3, 1, 2, [f32::NAN; 3], 19);
    let (packets, sample) = pipeline.report_with_sample(&loss, 3);
    assert!(sample.is_none());
    let pose = last_pose(&packets);
    assert_eq!(pose.state, TrackingState::RotationOnly);
    assert_eq!(pose.position, [1.0, 2.0, 3.0]);

    for (sequence, status) in [(3, 255), (4, 0), (5, 1)] {
        let at_us = 4 + u64::from(sequence);
        let report = tracker_report_with_status(at_us, 1, sequence, [9.0; 3], status);
        assert_eq!(
            last_pose(&pipeline.report(&report, at_us)).state,
            TrackingState::Invalid
        );
    }
}

#[test]
fn pose_hold_uses_only_that_tracker_and_clears_on_unpair() {
    let mut pipeline = pipeline();
    let unit = [1.0, 0.0, 0.0, 0.0];
    let rotated = [0.0, 1.0, 0.0, 0.0];
    let first = pipeline.apply_event(10, 10, &pose('A', 255, 3, [1.0; 3], rotated));
    assert_eq!(first[0].payload, Payload::DeviceList(entries(&['A'])));
    assert_eq!(last_pose(&first).state, TrackingState::Invalid);
    let tracked = pipeline.apply_event(20, 25, &pose('A', 0, 2, [2.0; 3], unit));
    assert_eq!(last_pose(&tracked).state, TrackingState::Tracked);
    assert_eq!(last_pose(&tracked).age_us, 5);
    let second = pipeline.apply_event(21, 20, &pose('B', 0, 2, [9.0; 3], unit));
    assert_eq!(second[0].payload, Payload::DeviceList(entries(&['A', 'B'])));
    assert_eq!(last_pose(&second).age_us, 0);
    let loss = pipeline.apply_event(30, u64::MAX, &pose('A', 1, 4, [f32::NAN; 3], rotated));
    assert_eq!(last_pose(&loss).device, 0);
    assert_eq!(last_pose(&loss).state, TrackingState::RotationOnly);
    assert_eq!(last_pose(&loss).position, [2.0; 3]);
    assert_eq!(last_pose(&loss).rotation, rotated);
    assert_eq!(last_pose(&loss).age_us, u32::MAX);
    let corrupt = pipeline.apply_event(40, 40, &pose('A', 2, 2, [f32::NAN; 3], [0.0; 4]));
    assert_eq!(last_pose(&corrupt).state, TrackingState::Invalid);
    assert!(openut_bridge::encode(&corrupt[0]).is_ok());
    assert_eq!(pipeline.stats().invalid_pose_samples, 1);
    assert!(
        pipeline
            .apply_event(
                50,
                50,
                &DongleEvent::Pair {
                    tracker: TrackerLabel('A'),
                    unpaired: true,
                }
            )
            .is_empty()
    );
    let reconnected = pipeline.apply_event(51, 51, &pose('A', 3, 4, [8.0; 3], rotated));
    assert_eq!(reconnected.len(), 1);
    assert_eq!(last_pose(&reconnected).device, 0);
    assert_eq!(last_pose(&reconnected).state, TrackingState::Invalid);
}

#[test]
fn console_status_displays_only_the_safe_tracker_label_and_fields() {
    let mut pipeline = pipeline();
    for (at, text) in ["NADSMOCK-SERIAL-86301", "WpMOCK-WIFI-SECRET"]
        .into_iter()
        .enumerate()
    {
        let mut bytes = vec![
            0x28,
            0,
            0,
            0xaa,
            1,
            0xaa,
            0xbb,
            0xcc,
            0xdd,
            1,
            1,
            text.len() as u8,
        ];
        bytes.extend_from_slice(text.as_bytes());
        let at = at as u64;
        assert!(
            pipeline
                .report(
                    &RawReport {
                        mono_us: at,
                        wall_ms: 0,
                        bytes
                    },
                    at
                )
                .is_empty()
        );
    }
    let status = pipeline.status()[0].to_string();
    assert!(status.contains("トラッカー A"));
    assert!(status.contains("受信中"));
    for private in ["MOCK-SERIAL-86301", "MOCK-WIFI-SECRET", "01aabbccdd"] {
        assert!(!status.contains(private));
    }
    assert!(status.contains("推定枠 1"));
}

fn departing_notice(at_us: u64, endpoint: u8, reset: bool) -> RawReport {
    let mut report = serial_report(at_us, endpoint, "");
    report.bytes.truncate(12);
    report.bytes[11] = 3;
    report.bytes.extend(if reset { b"APR" } else { b"APF" });
    report
}

#[test]
fn departing_tail_replay_keeps_the_roster_and_invalidates_the_device_immediately() {
    for (reset, tail_count, gap_us) in [
        (false, 12, 4_110_000),
        (false, 1, 8_000),
        (true, 12, 4_110_000),
        (true, 1, 8_000),
    ] {
        let directory = NamingDirectory::new();
        let path = directory.names_path();
        let (mut pipeline, _) = stored_pipeline(&path);
        identify(&mut pipeline, 10, 1, "FIXTURE-DEPARTING-TRACKER");
        first_frame(&mut pipeline, 1, 20);
        let table_before = fs::read(&path).unwrap();
        let header = Header {
            tool: "synthetic departing-tail replay".into(),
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
        recording
            .write_record(&Record::Input(departing_notice(100_000, 1, reset)))
            .unwrap();
        for index in 1..=tail_count {
            recording
                .write_record(&Record::Input(tracker_report(
                    100_000 + index * 8_000,
                    1,
                    index as u8,
                    [1.0; 3],
                )))
                .unwrap();
        }
        let cut_at = 100_000 + gap_us;
        recording
            .write_record(&Record::Input(pair_report(cut_at, 1, true)))
            .unwrap();
        recording
            .write_record(&Record::Footer {
                mono_us: cut_at,
                wall_ms: Some(0),
                reports: tail_count + 2,
                malformed: 0,
                estimated_lost: None,
                dropped_reports: None,
                reason: EndReason::Complete,
                time_reversed: 0,
            })
            .unwrap();
        let output = replay_raw(
            &mut pipeline,
            &String::from_utf8(recording.into_inner()).unwrap(),
        );
        let poses: Vec<_> = output
            .iter()
            .filter_map(|(at, packet)| match &packet.payload {
                Payload::Pose(pose) => Some((*at, pose)),
                _ => None,
            })
            .collect();
        assert_eq!(poses.len(), 1, "only the explicit invalidation is sent");
        assert_eq!(poses[0].0, 100_000);
        assert_eq!(poses[0].1.device, 0);
        assert_eq!(poses[0].1.state, TrackingState::Invalid);
        assert_eq!(pipeline.device_count(), 1);
        assert_eq!(pipeline.calibration_devices().len(), 1);
        assert!(!pipeline.calibration_devices()[0].connected);
        assert_eq!(pipeline.stats().departing_poses, tail_count);
        assert_eq!(pipeline.take_identity_notice(), None);
        assert_eq!(fs::read(&path).unwrap(), table_before);
    }
}

#[test]
fn departing_same_tracker_reconnects_to_the_same_device_on_either_slot() {
    for endpoint in [1, 2] {
        let mut pipeline = pipeline();
        identify(&mut pipeline, 10, 1, "FIXTURE-DEPART-RECONNECT");
        assert_eq!(last_pose(&first_frame(&mut pipeline, 1, 20)).device, 0);
        feed(&mut pipeline, departing_notice(30, 1, false));
        assert!(!pipeline.calibration_devices()[0].connected);
        feed(&mut pipeline, pair_report(40, 1, true));
        identify(&mut pipeline, 50, endpoint, "FIXTURE-DEPART-RECONNECT");
        assert_eq!(
            last_pose(&first_frame(&mut pipeline, endpoint, 60)).device,
            0
        );
        assert_eq!(pipeline.device_count(), 1);
        assert!(pipeline.calibration_devices()[0].connected);
    }
}

#[test]
fn departing_different_identity_is_ignored_once_and_cancel_preserves_the_original() {
    let mut pipeline = pipeline();
    identify(&mut pipeline, 10, 1, "FIXTURE-DEPART-ORIGINAL");
    first_frame(&mut pipeline, 1, 20);
    feed(&mut pipeline, departing_notice(100, 1, false));
    for at in [200, 300] {
        feed(
            &mut pipeline,
            serial_report(at, 1, "FIXTURE-DEPART-DIFFERENT"),
        );
    }
    let ignored = pipeline.take_identity_notice().unwrap();
    assert_eq!(
        ignored,
        IdentityNotice::DepartingIdentityIgnored {
            label: TrackerLabel('A')
        }
    );
    assert!(!format!("{ignored:?} {ignored}").contains("FIXTURE"));
    assert_eq!(pipeline.take_identity_notice(), None);
    // The report exactly one second before the hold limit still counts as live.
    assert!(
        first_frame(&mut pipeline, 1, 9_000_100)
            .iter()
            .all(|packet| !matches!(packet.payload, Payload::Pose(_)))
    );
    pipeline.advance_to(10_000_100);
    assert_eq!(
        pipeline.take_identity_notice(),
        Some(IdentityNotice::DepartingCancelled {
            label: TrackerLabel('A')
        })
    );
    assert_eq!(
        last_pose(&first_frame(&mut pipeline, 1, 10_000_101)).device,
        0
    );
    assert_eq!(pipeline.device_count(), 1);
    // An alternate slot presenting the original identity sees an occupied device;
    // the ignored NADS did not replace the original serial.
    identify(&mut pipeline, 10_000_102, 2, "FIXTURE-DEPART-ORIGINAL");
    assert!(
        first_frame(&mut pipeline, 2, 10_000_104)
            .iter()
            .all(|packet| !matches!(packet.payload, Payload::Pose(_)))
    );
    assert_eq!(
        pipeline.take_identity_notice(),
        Some(IdentityNotice::Duplicate)
    );
}

#[test]
fn departing_hold_ends_silent_connection_and_repeated_notices_do_not_extend_it() {
    let mut pipeline = pipeline();
    identify(&mut pipeline, 10, 1, "FIXTURE-DEPART-SILENT");
    first_frame(&mut pipeline, 1, 20);
    feed(&mut pipeline, departing_notice(100, 1, false));
    feed(&mut pipeline, departing_notice(200, 1, true));
    first_frame(&mut pipeline, 1, 9_000_099);
    pipeline.advance_to(10_000_099);
    assert_eq!(pipeline.take_identity_notice(), None);
    pipeline.advance_to(10_000_100);
    assert_eq!(
        pipeline.take_identity_notice(),
        Some(IdentityNotice::DepartingEnded {
            label: TrackerLabel('A')
        })
    );
    assert!(!pipeline.calibration_devices()[0].connected);
    assert_eq!(pipeline.device_count(), 1);
    pipeline.advance_to(20_000_000);
    assert_eq!(pipeline.take_identity_notice(), None);
}

#[test]
fn departing_pair_notice_starts_a_new_connection_before_the_hold_limit() {
    let mut pipeline = pipeline();
    identify(&mut pipeline, 10, 1, "FIXTURE-DEPART-NEW-CONNECTION");
    first_frame(&mut pipeline, 1, 20);
    feed(&mut pipeline, departing_notice(30, 1, false));
    identify(&mut pipeline, 40, 1, "FIXTURE-DEPART-NEW-CONNECTION");
    assert_eq!(last_pose(&first_frame(&mut pipeline, 1, 50)).device, 0);
    assert_eq!(pipeline.device_count(), 1);
    pipeline.advance_to(10_000_030);
    assert_eq!(pipeline.take_identity_notice(), None);
}

#[test]
fn departing_pose_returns_no_calibration_sample_or_tracker_button() {
    let mut pipeline = pipeline();
    identify(&mut pipeline, 10, 1, "FIXTURE-DEPART-NO-SAMPLE");
    first_frame(&mut pipeline, 1, 20);
    feed(&mut pipeline, departing_notice(30, 1, false));
    let raw = tracker_report(40, 1, 1, [1.0; 3]);
    let (packets, sample) = pipeline.report_with_sample(&raw, 40);
    assert!(
        packets
            .iter()
            .all(|packet| !matches!(packet.payload, Payload::Pose(_)))
    );
    assert!(sample.is_none());
    assert!(pipeline.take_tracker_button().is_none());
    assert_eq!(pipeline.stats().departing_poses, 1);
}

#[test]
fn departing_deadline_is_observed_before_a_report_arriving_after_the_hold() {
    let mut pipeline = pipeline();
    identify(&mut pipeline, 10, 1, "FIXTURE-DEPART-LATE-RETURN");
    first_frame(&mut pipeline, 1, 20);
    feed(&mut pipeline, departing_notice(100, 1, false));
    // No intermediate ticks: the ten-second deadline still precedes this pose.
    let late = first_frame(&mut pipeline, 1, 12_000_100);
    assert_eq!(
        pipeline.take_identity_notice(),
        Some(IdentityNotice::DepartingEnded {
            label: TrackerLabel('A')
        })
    );
    assert_eq!(pipeline.stats().departing_poses, 0);
    // The late, unidentified connection cannot reuse a device with a known serial.
    assert_eq!(last_pose(&late).device, 1);
    assert_eq!(pipeline.device_count(), 2);
}
