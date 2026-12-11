//! Synthetic recording projections, shared export checks, and private Debug output.
use std::io::Cursor;

use openut_dongle::anonymize::anonymize_recording;
use openut_dongle::projection::{PoseFailures, PoseProjection, RecordingDecoder, ReportProjection};
use openut_dongle::record::{
    Device, Header, Mode, OmittedReason, RawReport, Record, RecordReader, RecordWriter,
    TrackerLabel,
};

// Deliberately synthetic identifiers, never copied from a device or recording.
const ADDRESS_A: [u8; 6] = [0xd0, 0x01, 0x11, 0x22, 0x33, 0x44];
const ADDRESS_B: [u8; 6] = [0xd0, 0x02, 0x55, 0x66, 0x77, 0x88];

fn payload(length: usize) -> Vec<u8> {
    let mut body = vec![0; length];
    if length >= 37 {
        for (index, value) in [60.123_f32, 7.125, -3.5].into_iter().enumerate() {
            body[2 + index * 4..6 + index * 4].copy_from_slice(&value.to_le_bytes());
        }
        body[20..22].copy_from_slice(&0x3c00_u16.to_le_bytes());
        body[36] = 2;
    }
    body
}

fn report(address: [u8; 6], kind: u16, body: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0x28, 0, 0];
    bytes.extend_from_slice(&address);
    bytes.extend_from_slice(&kind.to_le_bytes());
    bytes.push(u8::try_from(body.len()).unwrap());
    bytes.extend_from_slice(body);
    bytes
}

fn projected(body: &[u8]) -> PoseProjection {
    let mut decoder = RecordingDecoder::new(false);
    let bytes = report(ADDRESS_A, 0x0110, body);
    let pose = match decoder.decode(&bytes) {
        ReportProjection::Pose(pose) => pose,
        other => panic!("expected synthetic pose, got {other:?}"),
    };
    assert_export_matches(bytes, pose.failures);
    pose
}

fn assert_export_matches(bytes: Vec<u8>, failures: PoseFailures) {
    let records = exported_records(&recording([bytes]));
    assert_eq!(records.len(), 1);
    assert_eq!(matches!(records[0], Record::Input(_)), !failures.any());
}

fn recording(reports: impl IntoIterator<Item = Vec<u8>>) -> Vec<u8> {
    let header = Header {
        tool: "synthetic-projection-test".to_owned(),
        mode: Mode::Record,
        started_wall_ms: 0,
        device: Device {
            vid: 1,
            pid: 2,
            interface: 0,
            usage_page: 0,
            usage: 0,
        },
        server_running_at_start: false,
        anonymized: false,
    };
    let mut writer = RecordWriter::new(Vec::new(), &header).unwrap();
    for (index, bytes) in reports.into_iter().enumerate() {
        writer
            .write_record(&Record::Input(RawReport {
                mono_us: index as u64 * 1000,
                wall_ms: index as i64,
                bytes,
            }))
            .unwrap();
    }
    writer.into_inner()
}

fn exported_records(raw: &[u8]) -> Vec<Record> {
    let shared = anonymize_recording(Cursor::new(raw), None).unwrap();
    let mut reader = RecordReader::new(Cursor::new(shared.as_bytes())).unwrap();
    assert!(reader.header().anonymized);
    let mut records = Vec::new();
    while let Some(record) = reader.read_record().unwrap() {
        records.push(record);
    }
    records
}

#[test]
fn raw_and_exported_aliases_match_even_when_the_first_tracker_only_has_a_malformed_body() {
    let mut malformed = report(ADDRESS_A, 0x0101, b"x");
    malformed[11] = 20;
    let good = report(ADDRESS_B, 0x0110, &payload(37));
    let mut raw = RecordingDecoder::new(false);
    assert_eq!(raw.decode(&malformed), ReportProjection::Other);
    let ReportProjection::Pose(raw_pose) = raw.decode(&good) else {
        panic!("pose")
    };
    assert_eq!(raw_pose.tracker, Some(TrackerLabel('B')));

    let mut shared = RecordingDecoder::new(true);
    let records = exported_records(&recording([malformed, good]));
    assert!(matches!(
        records[0],
        Record::Omitted {
            tracker: Some(TrackerLabel('A')),
            ..
        }
    ));
    let Record::Input(input) = &records[1] else {
        panic!("shared pose")
    };
    let ReportProjection::Pose(shared_pose) = shared.decode(&input.bytes) else {
        panic!("pose")
    };
    // A has no retained report, so a default raw decoder would relabel this pose A.
    assert_eq!(shared_pose.tracker, raw_pose.tracker);
    assert_eq!(shared_pose.position_m, raw_pose.position_m);
    assert_eq!(shared_pose.rotation_wxyz, raw_pose.rotation_wxyz);
    assert_eq!(
        shared_pose.angular_velocity_rad_s,
        raw_pose.angular_velocity_rad_s
    );
}

#[test]
fn supported_finite_rotation_and_rate_are_retained_without_debug_disclosure() {
    for length in [37, 39, 50] {
        let mut body = payload(length);
        // Half precision xyzw and radians/second; all values are synthetic.
        for (index, half) in [0x3400_u16, 0x3800, 0xb400, 0x3b00].into_iter().enumerate() {
            body[14 + index * 2..16 + index * 2].copy_from_slice(&half.to_le_bytes());
        }
        for (index, half) in [0x3c80_u16, 0xc080, 0x4200].into_iter().enumerate() {
            body[28 + index * 2..30 + index * 2].copy_from_slice(&half.to_le_bytes());
        }
        let pose = projected(&body);
        assert_eq!(pose.rotation_wxyz, Some([0.875, 0.25, 0.5, -0.25]));
        assert_eq!(pose.angular_velocity_rad_s, Some([1.125, -2.25, 3.0]));
        for private in ["0.875", "0.25", "1.125", "-2.25"] {
            assert!(!format!("{pose:?}").contains(private));
        }
    }
    let mut body = payload(37);
    body[14..16].copy_from_slice(&0x7c00_u16.to_le_bytes());
    assert_eq!(projected(&body).rotation_wxyz, None);
    assert_eq!(projected(&body).angular_velocity_rad_s, Some([0.0; 3]));
    body[14..16].fill(0);
    body[28..30].copy_from_slice(&0x7c00_u16.to_le_bytes());
    assert_eq!(projected(&body).angular_velocity_rad_s, None);
    assert_eq!(projected(&body).rotation_wxyz, Some([1.0, 0.0, 0.0, 0.0]));
}

#[test]
fn independent_failure_counts_match_the_actual_export_function() {
    let mut far = payload(37);
    far[2..6].copy_from_slice(&101_f32.to_le_bytes());
    far[6..14].fill(0);
    let mut rotation = payload(37);
    rotation[2..6].copy_from_slice(&10_f32.to_le_bytes());
    rotation[6..14].fill(0);
    rotation[20..22].copy_from_slice(&0x3800_u16.to_le_bytes());
    assert_eq!(
        projected(&far).failures,
        PoseFailures {
            over_100m: true,
            rotation: false,
            other: false
        }
    );
    assert_eq!(
        projected(&rotation).failures,
        PoseFailures {
            over_100m: false,
            rotation: true,
            other: false
        }
    );
    assert_eq!(projected(&far).position_m, Some([101.0, 0.0, 0.0]));
    let records = exported_records(&recording([
        report(ADDRESS_A, 0x0110, &far),
        report(ADDRESS_A, 0x0110, &rotation),
    ]));
    assert_eq!(records.len(), 2);
    for record in records {
        assert!(matches!(
            record,
            Record::Omitted {
                report_type: 0x28,
                tracker: Some(TrackerLabel('A')),
                reason: OmittedReason::CheckFailed,
                ..
            }
        ));
    }
    far[20..22].copy_from_slice(&0x3800_u16.to_le_bytes());
    far[36] = 5;
    assert_eq!(
        projected(&far).failures,
        PoseFailures {
            over_100m: true,
            rotation: true,
            other: true
        }
    );
}

#[test]
fn sequence_counter_all_zero_exception_flags_and_supported_lengths_preserve_export_policy() {
    for length in [37, 39, 50] {
        for sequence in [0, 4, 5, 127, 200, 255] {
            let mut body = payload(length);
            body[0] = sequence;
            body[34..36].copy_from_slice(&[0xff, 0x7f]);
            body[36] = 0x12;
            let pose = projected(&body);
            assert!(!pose.failures.any());
            assert_eq!(pose.tracking_status, Some(2));
            assert_eq!(pose.tracking_flags, 0x10);
            assert!(matches!(
                exported_records(&recording([report(ADDRESS_A, 0x0110, &body)]))[0],
                Record::Input(_)
            ));
        }
    }
    let mut zero = vec![0; 37];
    zero[36] = 0xff;
    let pose = projected(&zero);
    assert!(!pose.failures.any());
    assert_eq!(pose.tracking_status, Some(-1));
    assert_eq!(pose.tracking_flags, 0);
    assert!(matches!(
        exported_records(&recording([report(ADDRESS_A, 0x0110, &zero)]))[0],
        Record::Input(_)
    ));
}

#[test]
fn malformed_short_and_nonfinite_poses_are_counted_without_inventing_a_tracking_state() {
    for body in [payload(0), payload(14), payload(36)] {
        let pose = projected(&body);
        assert_eq!(pose.tracker, Some(TrackerLabel('A')));
        assert!(pose.failures.other);
        assert_eq!(pose.position_m, None);
        assert_eq!(pose.tracking_status, None);
    }
    let mut truncated = report(ADDRESS_A, 0x0110, &payload(10));
    truncated[11] = 50;
    let mut decoder = RecordingDecoder::new(false);
    let ReportProjection::Pose(pose) = decoder.decode(&truncated) else {
        panic!("pose")
    };
    assert_eq!(pose.payload_len, 50);
    assert!(pose.failures.other);
    assert_eq!(pose.position_m, None);
    assert_eq!(pose.tracking_status, None);
    assert_export_matches(truncated, pose.failures);

    let mut bad_cases = Vec::new();
    let mut position = payload(37);
    position[2..6].copy_from_slice(&f32::NAN.to_le_bytes());
    assert_eq!(projected(&position).position_m, None);
    bad_cases.push(position);
    let mut quaternion = payload(37);
    quaternion[20..22].copy_from_slice(&0x7c00_u16.to_le_bytes());
    assert!(projected(&quaternion).position_m.is_some());
    bad_cases.push(quaternion);
    for offset in [22, 28] {
        let mut body = payload(37);
        body[offset..offset + 2].copy_from_slice(&0x7c00_u16.to_le_bytes());
        assert!(projected(&body).position_m.is_some());
        bad_cases.push(body);
    }
    bad_cases.push(payload(38));
    for body in bad_cases {
        assert_eq!(
            projected(&body).failures,
            PoseFailures {
                over_100m: false,
                rotation: false,
                other: true,
            }
        );
        assert!(matches!(
            exported_records(&recording([report(ADDRESS_A, 0x0110, &body)]))[0],
            Record::Omitted {
                reason: OmittedReason::CheckFailed,
                ..
            }
        ));
    }
}

#[test]
fn unsupported_lengths_count_only_other_and_never_supply_a_position() {
    for length in [38, 40, 49, 51] {
        let mut body = payload(length);
        body[2..6].copy_from_slice(&101_f32.to_le_bytes());
        body[6..14].fill(0);
        body[20..22].copy_from_slice(&0x3800_u16.to_le_bytes());
        body[36] = 5;
        body[37..].fill(0xab);
        let pose = projected(&body);
        assert_eq!(
            pose.failures,
            PoseFailures {
                over_100m: false,
                rotation: false,
                other: true,
            }
        );
        assert_eq!(pose.position_m, None);
        assert_eq!(pose.rotation_wxyz, None);
        assert_eq!(pose.angular_velocity_rad_s, None);
        // Correlation may still inspect the raw tail without interpreting a position.
        assert_eq!(pose.tail(), &body[37..]);
    }
}

#[test]
fn unknown_payload_projection_is_bounded_by_its_header_and_debug_redacts_private_values() {
    let mut body = payload(50);
    body[37..].copy_from_slice(b"PRIVATE_BYTES");
    let pose = projected(&body);
    assert_eq!(pose.tail(), b"PRIVATE_BYTES");
    let debug = format!("{pose:?}");
    for private in ["60.123", "PRIVATE_BYTES", "208", "17, 34, 51, 68"] {
        assert!(!debug.contains(private));
    }
    let mut decoder = RecordingDecoder::new(false);
    let bytes = [0, 0x29, 8, 0xaa, 0xbb, b'P', b'R', b'I', b'V', 0xee];
    let ReportProjection::Unclassified(body) = decoder.decode(&bytes) else {
        panic!("body")
    };
    assert_eq!(body.as_bytes(), b"PRIV");
    assert_eq!(format!("{body:?}"), "RawBytes { len: 4 }");
    for length in 0..bytes.len() - 1 {
        assert_eq!(decoder.decode(&bytes[..length]), ReportProjection::Other);
    }
}
