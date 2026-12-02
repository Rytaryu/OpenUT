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
use openut::run::pipeline::Pipeline;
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
            (200_000, entries(&['A']).as_slice()),
            (300_000, entries(&['A', 'B']).as_slice()),
            (500_000, entries(&['A', 'B', 'C']).as_slice()),
            (1_000_000, entries(&['A', 'B', 'C']).as_slice()),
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
    use TrackingState::{RotationOnly, Tracked};
    assert_eq!(
        poses,
        [
            (200_000, 0, Tracked),
            (300_000, 1, Tracked),
            (500_000, 2, Tracked),
            (800_000, 0, RotationOnly),
            (1_000_000, 1, Tracked),
            (1_100_000, 0, Tracked),
        ]
    );
    assert!(pipeline.advance_to(1_999_999).is_empty());
    let repeated = pipeline.advance_to(2_000_000);
    assert_eq!(
        repeated[0].payload,
        Payload::DeviceList(entries(&['A', 'B', 'C']))
    );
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
    assert_eq!(pipeline.stats().poses, 6);
    assert_eq!(pipeline.stats().device_lists, 5);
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
fn dashboard_roster_uses_saved_name_order_and_times_every_pose_status() {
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
    let cards = CalibrationDevices::build(&[], &trackers, Duration::from_secs(4));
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
    let cards = CalibrationDevices::build(&[], &trackers, Duration::from_micros(4_000_001));
    assert_eq!(
        cards.trackers[1].unwrap().state,
        CalibrationDeviceState::Disconnected
    );

    // A non-tracking pose is still received data. Text alone must not make an
    // old pose look recent, and a disconnected tracker keeps its card.
    let invalid = tracker_report_with_status(6_000_000, 2, 2, [0.0; 3], 0);
    pipeline.report(&invalid, invalid.mono_us);
    let trackers = pipeline.calibration_devices();
    assert_eq!(trackers[0].last_pose_at, Duration::from_secs(6));
    assert_eq!(trackers[0].tracking_state, 0);
    let cards = CalibrationDevices::build(&[], &trackers, Duration::from_secs(6));
    assert_eq!(
        cards.trackers[1].unwrap().state,
        CalibrationDeviceState::Waiting
    );
    assert_eq!(
        cards.trackers[0].unwrap().state,
        CalibrationDeviceState::Disconnected
    );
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
        br#"{"schema":2,"next":1,"rows":[]}"#,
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
    let directory = NamingDirectory::new();
    let path = directory.names_path();
    let (mut pipeline, notice) = stored_pipeline(&path);
    assert!(notice.is_none());
    let marker = [0xf0, 0xac, 0x39, 0xdf, 0x8e];
    let hex = marker.map(|byte| format!("{byte:02x}"));
    let plain_hex = hex.concat();
    let representations = [
        plain_hex.clone(),
        hex.join(":"),
        hex.join("-"),
        hex.join(" "),
        hex.join(", "),
        marker.map(|byte| byte.to_string()).join(", "),
    ];
    let assert_public = |kind: &str, contents: &[u8]| {
        assert!(
            !contents.windows(marker.len()).any(|bytes| bytes == marker),
            "{kind} contains an identifier byte sequence"
        );
        let rendered = String::from_utf8_lossy(contents).to_ascii_lowercase();
        assert!(
            representations
                .iter()
                .all(|value| !rendered.contains(value)),
            "{kind} contains an identifier representation"
        );
    };

    let at = 8_000;
    let mut raw = tracker_report(at, marker[4], 0, [1.0, 2.0, 3.0]);
    raw.bytes[4..9].copy_from_slice(&marker);
    let (packets, sample) = pipeline.report_with_sample(&raw, at);
    assert_device_list(&packets[0], &entries(&['1']));
    let private_table = fs::read_to_string(&path).expect("read private name table");
    assert!(
        private_table.to_ascii_lowercase().contains(&plain_hex),
        "the private table must contain the fixture identifier"
    );
    let names = TrackerNames::from_json(private_table.as_bytes())
        .unwrap_or_else(|_| panic!("private name table did not round-trip"));

    let mut decoder = Decoder::default();
    let event = decoder.decode(&raw.bytes);
    let address = decoder
        .tracker_identifier(TrackerLabel('A'))
        .expect("fixture resolved its opaque identifier");
    let status = &pipeline.status()[0];
    let public_debug = format!(
        "{raw:?} {event:?} {address:?} {names:?} {status:?} {packets:?} {:?}",
        pipeline.stats()
    );
    assert_public("debug output", public_debug.as_bytes());
    assert_public("console status", status.to_string().as_bytes());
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
    recording
        .write_record(&Record::Input(raw))
        .expect("write private recording frame");
    recording
        .write_record(&Record::Footer {
            mono_us: at,
            wall_ms: Some(0),
            reports: 1,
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
    let frame = replay
        .read_step()
        .expect("read exported pose")
        .expect("exported pose frame");
    assert!(matches!(frame.event, Some(DongleEvent::Pose { .. })));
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
