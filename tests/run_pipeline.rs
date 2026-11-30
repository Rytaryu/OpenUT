use std::{collections::BTreeSet, io::Cursor, num::NonZeroU32, time::Duration};

use openut::run::pipeline::Pipeline;
use openut_bridge::{DeviceEntry, MAX_DEVICES, Packet, Payload, Pose, TrackingState};
use openut_dongle::decode::{DongleEvent, PoseSample};
use openut_dongle::record::{RawReport, Record, RecordReader, TrackerLabel};
use openut_dongle::replay::Replay;
use openut_dongle::tracker::Link;
use openut_space::{AxisMap, BodyRotation, Calibration, Vec3};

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
                assert!((pose.rotation[0] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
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
            acceleration: [5.0; 3],
            angular_velocity: [6.0; 4],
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
    const LABELS: [char; MAX_DEVICES] = ['A', 'B', 'C', 'D', 'E', 'F', 'G', 'H'];
    let mut pipeline = pipeline();
    assert!(!pipeline.take_routing_capacity_notice());

    let endpoints = 1..=u8::try_from(MAX_DEVICES).unwrap();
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
        assert_eq!(
            packets[0].payload,
            Payload::DeviceList(entries(&LABELS[..usize::from(endpoint)]))
        );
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
    assert_eq!(repeated[0].payload, Payload::DeviceList(entries(&LABELS)));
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
