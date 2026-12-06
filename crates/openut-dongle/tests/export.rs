use std::ffi::OsStr;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use openut_dongle::anonymize::anonymize_recording;
use openut_dongle::decode::DongleEvent;
use openut_dongle::record::{OmittedReason, RawReport, Record, RecordReader, TrackerLabel};
use openut_dongle::replay::Replay;
use openut_dongle::{summary, tracker::Transition};
use serde_json::{Value, json};

const RECORD: &str = include_str!("../../../tests/fixtures/dongle/m2-3-cli.jsonl");

fn rows(record: &str) -> Vec<Value> {
    record
        .lines()
        .map(|line| serde_json::from_str(line).expect("synthetic JSON row"))
        .collect()
}

fn jsonl(rows: &[Value]) -> String {
    rows.iter().map(|row| format!("{row}\n")).collect()
}

fn transitions(record: &[u8]) -> Vec<Transition> {
    let mut replay = Replay::new(Cursor::new(record)).expect("recording header");
    let mut changes = Vec::new();
    while let Some(step) = replay.read_step().expect("recording row") {
        changes.extend(step.transitions);
    }
    changes
}

fn recording_with_notices(notices: &[&[u8]]) -> String {
    let mut input = rows(RECORD);
    input.truncate(1);
    for (index, notice) in notices.iter().enumerate() {
        let mut bytes = vec![
            0x28,
            index as u8,
            0,
            0x41,
            0x52,
            0x63,
            0x74,
            0x85,
            0x96,
            1,
            1,
        ];
        bytes.push(u8::try_from(notice.len()).expect("short synthetic notice"));
        bytes.extend_from_slice(notice);
        bytes.extend_from_slice(b"FAKE_PADDING");
        input.push(
            serde_json::to_value(Record::Input(RawReport {
                mono_us: index as u64 * 100_000,
                wall_ms: 1_764_288_000_000 + index as i64 * 100,
                bytes,
            }))
            .unwrap(),
        );
    }
    jsonl(&input)
}

#[test]
fn decoded_map_quality_preserves_the_previous_kind_only_export_json_and_summary() {
    let source = recording_with_notices(&[b"p94:0:0:FKFFFFUP"]);
    let unknown = recording_with_notices(&[b"p94:1:0:FKFFFFUP"]);
    let export = anonymize_recording(Cursor::new(&source), None).unwrap();
    let previous = anonymize_recording(Cursor::new(&unknown), None).unwrap();
    assert_eq!(export.as_bytes(), previous.as_bytes());
    let summarize = |record: &[u8]| {
        let mut output = Vec::new();
        summary::write_summary(Cursor::new(record), &mut output, None).unwrap();
        output
    };
    assert_eq!(summarize(source.as_bytes()), summarize(unknown.as_bytes()));
    assert_eq!(summarize(source.as_bytes()), summarize(export.as_bytes()));
    let mut replay = Replay::new(Cursor::new(source)).unwrap();
    let step = replay.read_step().unwrap().unwrap();
    let row = openut_dongle::view::event_json(0, None, &step.event.unwrap());
    assert_eq!(row["message"], json!({"type": "unknown"}));
    assert!(!row.to_string().contains("FKFFFFUP"));
}

#[test]
fn known_tracker_status_codes_keep_their_meaning_but_not_other_subject_numbers() {
    use openut_dongle::decode::{TrackerMessage, TrackerStatusSubject};
    let notices: &[&[u8]] = &[
        b"p83:0:11",
        b"p83:0:8",
        b"p83:0:0",
        b"3p83:000:008",
        b"p83:7:0",
        b"p83:1:8",
        b"p83:2:11",
        b"p83:111:011",
        b"p83:999:000",
        b"p83:015:8",
    ];
    let source = recording_with_notices(notices);
    let export = anonymize_recording(Cursor::new(&source), None).expect("known status export");
    assert!(export.omissions().is_empty());
    let repeated = anonymize_recording(Cursor::new(export.as_bytes()), None)
        .expect("already anonymized status export");
    assert!(repeated.omissions().is_empty());
    let mut reader = RecordReader::new(Cursor::new(export.as_bytes())).unwrap();
    let mut replay = Replay::new(Cursor::new(export.as_bytes())).unwrap();
    let mut repeated_replay = Replay::new(Cursor::new(repeated.as_bytes())).unwrap();
    assert!(reader.header().anonymized);
    for (index, original) in notices.iter().enumerate() {
        let Some(Record::Input(raw)) = reader.read_record().unwrap() else {
            panic!("known status is retained");
        };
        let body = &raw.bytes[12..12 + usize::from(raw.bytes[11])];
        assert_eq!(body.len(), original.len());
        let original = std::str::from_utf8(original)
            .unwrap()
            .trim_start_matches('3');
        let actual = std::str::from_utf8(body).unwrap().trim_start_matches('3');
        let source_fields: Vec<_> = original.split(':').collect();
        let actual_fields: Vec<_> = actual.split(':').collect();
        assert_eq!(actual_fields[0], "p83");
        assert_eq!(actual_fields[2], source_fields[2]);
        assert_eq!(actual_fields[1].len(), source_fields[1].len());
        let self_subject = source_fields[1].bytes().all(|byte| byte == b'0');
        if self_subject {
            assert_eq!(actual_fields[1], source_fields[1]);
        } else {
            assert_ne!(actual_fields[1], source_fields[1]);
            assert_ne!(actual_fields[1].parse::<u16>().unwrap(), 0);
        }
        assert_eq!(raw.mono_us, index as u64 * 100_000);
        assert_eq!(raw.wall_ms, 1_764_288_000_000 + index as i64 * 100);
        assert!(raw.bytes[12 + body.len()..].iter().all(|byte| *byte == 0));
        let step = replay.read_step().unwrap().unwrap();
        assert!(matches!(step.event, Some(DongleEvent::Text {
            message: TrackerMessage::TrackerStatus { subject, code }, ..
        }) if subject == if self_subject { TrackerStatusSubject::ThisTracker } else { TrackerStatusSubject::OtherTracker }
            && code == source_fields[2].parse::<u16>().unwrap()));
        let repeated_step = repeated_replay.read_step().unwrap().unwrap();
        assert_eq!(repeated_step.mono_us, step.mono_us);
        assert_eq!(repeated_step.event, step.event);
    }
    assert!(reader.read_record().unwrap().is_none());
    assert!(repeated_replay.read_step().unwrap().is_none());
}

#[test]
fn unknown_tracker_status_codes_keep_the_existing_full_value_redaction() {
    let notices: &[&[u8]] = &[b"p83:7:5", b"p83:123:999", b"p83:1:x", b"p83:1234:0"];
    let source = recording_with_notices(notices);
    let export = anonymize_recording(Cursor::new(&source), None).expect("unknown status export");
    let mut reader = RecordReader::new(Cursor::new(export.as_bytes())).unwrap();
    for original in notices {
        let Some(Record::Input(raw)) = reader.read_record().unwrap() else {
            panic!("unknown numeric kind is retained without values");
        };
        let body = &raw.bytes[12..12 + usize::from(raw.bytes[11])];
        assert_eq!(&body[..4], b"p83:");
        assert_eq!(body.len(), original.len());
        assert!(body[4..].iter().all(u8::is_ascii_alphanumeric));
        assert_ne!(&body[4..], &original[4..]);
    }
}

#[test]
fn unknown_numeric_notices_keep_only_their_kind_timing_and_length() {
    let notices: &[&[u8]] = &[
        b"p83:9:5",
        b"p83:1:2:3",
        b"p83:x",
        b"p94:0:0:FAKE_MAP_FLAGS",
        b"3p123:FAKE_PRIVATE_VALUE",
        b"p83:",
    ];
    let source = recording_with_notices(notices);
    let export = anonymize_recording(Cursor::new(&source), None).expect("verified export");
    let mut reader = RecordReader::new(Cursor::new(export.as_bytes())).unwrap();
    let mut index = 0;
    while let Some(record) = reader.read_record().unwrap() {
        let Record::Input(raw) = record else {
            panic!("all documented unknown notice forms are retained");
        };
        let notice = notices[index];
        let prefix_len = notice.iter().position(|&byte| byte == b':').unwrap() + 1;
        let text = &raw.bytes[12..12 + usize::from(raw.bytes[11])];
        assert_eq!(raw.mono_us, index as u64 * 100_000);
        assert_eq!(raw.wall_ms, 1_764_288_000_000 + index as i64 * 100);
        assert_eq!(text.len(), notice.len());
        assert_eq!(&text[..prefix_len], &notice[..prefix_len]);
        if prefix_len < notice.len() {
            assert_ne!(&text[prefix_len..], &notice[prefix_len..]);
        }
        assert!(text[prefix_len..].iter().all(u8::is_ascii_alphanumeric));
        if index == 0 {
            assert!(!text[prefix_len..].contains(&b'9'));
            assert!(!text[prefix_len..].contains(&b'5'));
        }
        assert!(raw.bytes[12 + text.len()..].iter().all(|&byte| byte == 0));
        index += 1;
    }
    assert_eq!(index, notices.len());
    assert!(export.omissions().is_empty());
}

#[test]
fn exported_unknown_numeric_notices_replay_with_their_exact_kind_and_time() {
    const PRIVATE_VALUE: &str = "FAKE_UNSHARED_VALUE";
    let kinds: Vec<_> = (0..100)
        .map(|kind| format!("p{kind:02}"))
        .chain((0..1_000).map(|kind| format!("p{kind:03}")))
        .collect();
    let notices: Vec<_> = kinds
        .iter()
        .enumerate()
        .map(|(index, kind)| {
            let slot = if index % 2 == 0 { "" } else { "3" };
            format!("{slot}{kind}:{PRIVATE_VALUE}").into_bytes()
        })
        .collect();
    let borrowed: Vec<_> = notices.iter().map(Vec::as_slice).collect();
    let source = recording_with_notices(&borrowed);
    let export = anonymize_recording(Cursor::new(&source), None).expect("verified export");

    let mut reader = RecordReader::new(Cursor::new(export.as_bytes())).unwrap();
    let mut count = 0;
    while let Some(record) = reader.read_record().unwrap() {
        let Record::Input(raw) = record else {
            panic!("all approved notice kinds must survive export");
        };
        let payload = &raw.bytes[12..12 + usize::from(raw.bytes[11])];
        assert_eq!(payload.len(), notices[count].len());
        assert!(
            !payload
                .windows(PRIVATE_VALUE.len())
                .any(|window| window == PRIVATE_VALUE.as_bytes())
        );
        count += 1;
    }
    assert_eq!(count, 1_100);

    let mut replay = Replay::new(Cursor::new(export.as_bytes())).unwrap();
    let mut mismatches = Vec::new();
    let mut count = 0;
    while let Some(step) = replay.read_step().unwrap() {
        assert_eq!(step.mono_us, count as u64 * 100_000);
        assert_eq!(step.wall_ms, Some(1_764_288_000_000 + count as i64 * 100));
        let Some(DongleEvent::Text {
            tracker,
            message: openut_dongle::decode::TrackerMessage::Unknown { prefix },
        }) = step.event
        else {
            panic!("an exported unknown kind must remain a text notice");
        };
        assert_eq!(tracker, TrackerLabel('A'));
        if prefix != kinds[count] {
            mismatches.push((kinds[count].clone(), prefix));
        }
        count += 1;
    }
    assert_eq!(count, 1_100);
    assert!(
        mismatches.is_empty(),
        "{} kinds changed after export and Replay; examples: {:?}",
        mismatches.len(),
        mismatches.iter().take(6).collect::<Vec<_>>()
    );
    assert_eq!(replay.stats().omitted_reports, 0);
}

#[test]
fn malformed_unknown_numeric_notice_forms_remain_omitted() {
    let notices: &[&[u8]] = &[
        b"p8:1",
        b"q83:1:2",
        b"P83:1:2",
        b"p1234:1",
        b"p8x:1",
        b"p83x:1",
        b"p83",
        b"p83:1\n2",
        b"p83:1\0",
        b"p94:0:0:\x7f",
        b"p94:0:0:\x80",
    ];
    let source = recording_with_notices(notices);
    let export = anonymize_recording(Cursor::new(&source), None).expect("verified omissions");
    let mut reader = RecordReader::new(Cursor::new(export.as_bytes())).unwrap();
    let mut count = 0;
    while let Some(record) = reader.read_record().unwrap() {
        let Record::Omitted {
            reason,
            mono_us,
            wall_ms,
            ..
        } = record
        else {
            panic!("unapproved or non-printable notice forms must be omitted");
        };
        assert_eq!(reason, OmittedReason::TextForm);
        assert_eq!(mono_us, count * 100_000);
        assert_eq!(wall_ms, 1_764_288_000_000 + count as i64 * 100);
        count += 1;
    }
    assert_eq!(count, notices.len() as u64);
}

#[test]
fn known_slam_status_stays_public_beside_unknown_numeric_notices() {
    let source = recording_with_notices(&[b"P61:5,3", b"p83:9:8", b"p94:0:0:FAKE_MAP_FLAGS"]);
    let export = anonymize_recording(Cursor::new(&source), None).expect("verified export");
    let mut replay = Replay::new(Cursor::new(export.as_bytes())).unwrap();
    let step = replay.read_step().unwrap().unwrap();
    assert!(matches!(
        step.event,
        Some(DongleEvent::Text {
            message: openut_dongle::decode::TrackerMessage::SlamStatus { key: 5, value: 3 },
            ..
        })
    ));
    assert!(
        step.transitions
            .iter()
            .any(|transition| transition.tracker == TrackerLabel('A'))
    );
}

#[test]
fn anonymized_replay_keeps_every_pose_across_sequence_wraparound() {
    let mut input = rows(RECORD);
    input.truncate(1);
    let sequences = [254_u8, 255, 0, 1, 5];
    for (index, sequence) in sequences.into_iter().enumerate() {
        let mono_us = 8_000 * u64::try_from(index).unwrap();
        let mut bytes = vec![0x28, 0, 0, 0, 3, 0, 0, 0, 1, 0x10, 0x01, 37];
        let mut payload = [0; 37];
        payload[0] = sequence;
        payload[14..16].copy_from_slice(&0x3c00_u16.to_le_bytes());
        payload[36] = 2;
        bytes.extend_from_slice(&payload);
        input.push(
            serde_json::to_value(Record::Input(RawReport {
                mono_us,
                wall_ms: 1_764_288_000_000 + i64::try_from(mono_us / 1_000).unwrap(),
                bytes,
            }))
            .unwrap(),
        );
    }

    let export = anonymize_recording(Cursor::new(jsonl(&input)), None).expect("verified export");
    let mut replay = Replay::new(Cursor::new(export.as_bytes())).unwrap();
    assert!(replay.header().anonymized);
    let mut decoded = Vec::new();
    while let Some(step) = replay.read_step().unwrap() {
        if let Some(DongleEvent::Pose { tracker, sample }) = step.event {
            assert_eq!(tracker, TrackerLabel('A'));
            decoded.push(sample.sequence);
        }
    }
    assert_eq!(decoded, sequences);
    assert_eq!(replay.stats().omitted_reports, 0);
}

#[test]
fn alphabetic_wifi_name_continuations_stay_private_in_shared_reports() {
    let suffixes = ["q", "Qx", "Qxy", "ABCDEFGHIJKLM"];
    let mut input = rows(RECORD);
    input.truncate(1);
    for (index, suffix) in suffixes.iter().enumerate() {
        let body = format!("3Wt{suffix}");
        let mut bytes = vec![
            0x28,
            0,
            0,
            0,
            3,
            0,
            0,
            0,
            1,
            1,
            1,
            u8::try_from(body.len()).unwrap(),
        ];
        bytes.extend_from_slice(body.as_bytes());
        let event = openut_dongle::decode::Decoder::default().decode(&bytes);
        assert!(format!("{event:?}").contains("[redacted]"));
        input.push(
            serde_json::to_value(Record::Input(RawReport {
                mono_us: index as u64 * 8_000,
                wall_ms: 1_764_288_000_000 + index as i64 * 8,
                bytes,
            }))
            .unwrap(),
        );
    }
    let export = anonymize_recording(Cursor::new(jsonl(&input)), None).unwrap();
    let mut reader = RecordReader::new(Cursor::new(export.as_bytes())).unwrap();
    assert!(reader.header().anonymized);
    let mut reports = 0;
    while let Some(record) = reader.read_record().unwrap() {
        if let Record::Input(report) = record {
            let payload = &report.bytes[12..12 + usize::from(report.bytes[11])];
            assert_eq!(&payload[..3], b"3Wt");
            assert_ne!(&payload[3..], suffixes[reports].as_bytes());
            reports += 1;
        }
    }
    assert_eq!(reports, suffixes.len());
}

#[test]
fn reconstructs_the_record_and_preserves_activity_across_omissions() {
    let mut input = rows(RECORD);
    input.insert(
        2,
        json!({"type":"in","mono_us":10_000_000,"wall_ms":1764288010000_i64,
               "hex":"2844007443254766a801010a4e41"}),
    ); // Full 0x28 header and a truncated text body for a third synthetic tracker.
    input.insert(
        3,
        json!({"type":"note","mono_us":10_000_000,"wall_ms":1764288010000_i64,
               "text":"unsupported_synthetic_note"}),
    );
    let source = jsonl(&input);
    let mapping = "kind\toriginal\treplacement\nTRACKER\tFAKE_SERIAL_CLI_TEST\tTRACKER-Q\n";
    let export = anonymize_recording(Cursor::new(&source), Some(mapping)).expect("verified export");
    let shared = std::str::from_utf8(export.as_bytes()).expect("UTF-8 export");
    let rebuilt = rows(shared);
    assert_eq!(rebuilt[0]["anonymized"], true);
    assert_eq!(export.skipped_rows(), 1);
    assert!(!shared.contains("unsupported_synthetic_note"));
    assert!(!shared.contains("7213345576a9"));
    assert!(!shared.contains("46414b455f53455249414c"));
    assert!(shared.contains("545241434b45522d51")); // The supplied same-length alias suffix.
    assert!(rebuilt.last().expect("footer")["omitted"].is_array());
    assert_eq!(
        transitions(source.as_bytes()),
        transitions(export.as_bytes())
    );
}

#[test]
fn fixed_width_aliases_follow_the_same_mapping_across_recordings() {
    let mapping = concat!(
        "kind\toriginal\treplacement\n",
        "WIFI\tq\tWIFI-A\n",
        "WIFI-SECRET\tl\tWIFI-SECRET-A\n",
        "WIFI\tl\tWIFI-27\n",
        "WIFI-SECRET\tq\tWIFI-SECRET-27\n",
        "WIFI\tr\tWIFI-37\n",
        "WIFI-SECRET\tz\tWIFI-SECRET-Z\n",
    );
    let notices = [
        ("01", "5748712c6c2c35"),
        ("02", "57486c2c712c35"),
        ("03", "5748722c7a2c35"),
    ];
    let by_sequence = |order: &[usize]| {
        let mut input = rows(RECORD);
        input.truncate(1);
        for &i in order {
            let (sequence, payload) = notices[i];
            input.push(json!({
                "type":"in",
                "mono_us": input.len(),
                "wall_ms": 1764288010000_i64,
                "hex": format!("28{sequence}00031486cafe21010107{payload}"),
            }));
        }
        let export = anonymize_recording(Cursor::new(jsonl(&input)), Some(mapping))
            .expect("verified export of a synthetic recording");
        let shared = std::str::from_utf8(export.as_bytes()).expect("UTF-8 export");
        let mut result = [String::new(), String::new(), String::new()];
        for (row, &i) in rows(shared).into_iter().skip(1).zip(order) {
            let raw = row["hex"].as_str().expect("retained text report");
            assert_eq!(raw.len(), 38);
            result[i] = raw[24..].to_owned();
        }
        result
    };
    let original_order = by_sequence(&[0, 1, 2]);
    assert_eq!(original_order, by_sequence(&[2, 1, 0]));
    assert_eq!(original_order[2], by_sequence(&[2])[2]);
    assert_ne!(original_order[1][4..6], original_order[2][4..6]);
}

#[test]
fn summary_uses_a_known_trackers_malformed_receipt_before_and_after_export() {
    let mut input = rows(RECORD);
    input.truncate(1);
    input.extend([
        json!({"type":"in","mono_us":100_000,"wall_ms":1764288000100_i64,
               "hex":"180c00000000031486cafe21"}),
        json!({"type":"in","mono_us":1_900_000,"wall_ms":1764288001900_i64,
               "hex":"282200031486cafe210101024e00"}),
        json!({"type":"tick","mono_us":4_100_000,"wall_ms":1764288004100_i64}),
    ]);
    let source = jsonl(&input);
    let export = anonymize_recording(Cursor::new(&source), None).expect("verified export");
    let summarize = |bytes: &[u8]| {
        let mut output = Vec::new();
        summary::write_summary(Cursor::new(bytes), &mut output, None)
            .expect("summarize a synthetic recording");
        String::from_utf8(output).expect("UTF-8 summary")
    };
    let raw = summarize(source.as_bytes());
    let shared = summarize(export.as_bytes());
    assert!(raw.contains("受信報告: 2 件、不明 0 件、不正 1 件、省略 0 件"));
    assert!(shared.contains("受信報告: 1 件、不明 0 件、不正 0 件、省略 1 件"));
    for output in [raw, shared] {
        assert!(output.contains("ペアリングの知らせだけに現れた名前: 0"));
        assert!(output.contains("見えた時間: 0.100 秒 (2025-11-28 00:00:00.100 UTC) 〜 1.900 秒"));
        assert!(output.contains("受信中: 0.100 秒 (2025-11-28 00:00:00.100 UTC) 〜 3.900 秒"));
    }
}

#[test]
fn wifi_host_summary_and_shared_export_keep_synthetic_values_private() {
    const NAME: &str = "fake-net-ab1";
    const PASSWORD: &str = "fake-key-X";
    const NUMERIC: &str = "7394";
    const ADDRESS: [u8; 6] = [0x72, 0x13, 0x34, 0x55, 0x76, 0xa9];

    let dir = TempDir::new();
    let input = dir.0.join("source.jsonl");
    let summary_path = dir.0.join("summary.txt");
    let shared = dir.0.join("shared.jsonl");
    let notice = format!("3WH{NAME},{PASSWORD},{NUMERIC}");
    let mut bytes = vec![0x28, 0x7f, 0];
    bytes.extend(ADDRESS);
    bytes.extend([1, 1, u8::try_from(notice.len()).unwrap()]);
    bytes.extend(notice.as_bytes());
    let mut source = rows(RECORD);
    source.insert(
        1,
        serde_json::to_value(Record::Input(RawReport {
            mono_us: 9_000_000,
            wall_ms: 1_764_288_009_000,
            bytes,
        }))
        .unwrap(),
    );
    fs::write(&input, jsonl(&source)).expect("write synthetic recording");
    let run = |args: &[&OsStr]| {
        Command::new(env!("CARGO_BIN_EXE_openut-dongle"))
            .args(args)
            .output()
            .expect("run offline dongle CLI")
    };
    let private_values = [
        NAME,
        PASSWORD,
        NUMERIC,
        "FAKE_SERIAL_CLI_TEST",
        "7213345576a9",
        "13345576a9",
    ];
    let check_report = |bytes: &[u8]| {
        let text = std::str::from_utf8(bytes).expect("UTF-8 report");
        assert!(
            private_values.iter().all(|value| !text.contains(value)),
            "unexpected private value in a report"
        );
    };
    let offline = run(&[OsStr::new("summary"), input.as_os_str()]);
    assert!(offline.status.success());
    check_report(&offline.stdout);
    check_report(&offline.stderr);
    let report = String::from_utf8(offline.stdout).unwrap();
    assert!(report.contains("WH 3 欄: 文字 12、文字 10、数字 4"));

    let saved = run(&[
        OsStr::new("summary"),
        input.as_os_str(),
        OsStr::new("--out"),
        summary_path.as_os_str(),
    ]);
    assert!(saved.status.success());
    check_report(&saved.stderr);
    let saved_report = fs::read(summary_path).expect("read written summary");
    assert_eq!(saved_report, report.as_bytes());

    let decoded = run(&[OsStr::new("decode"), input.as_os_str()]);
    assert!(decoded.status.success());
    check_report(&decoded.stdout);
    check_report(&decoded.stderr);

    let export = export_cli(&input, &shared);
    assert!(export.status.success());
    check_report(&export.stdout);
    check_report(&export.stderr);
    let anonymized_summary = run(&[OsStr::new("summary"), shared.as_os_str()]);
    assert!(anonymized_summary.status.success());
    check_report(&anonymized_summary.stdout);
    assert!(!String::from_utf8_lossy(&anonymized_summary.stdout).contains("WH 3 欄"));
    let shared = fs::read(shared).expect("read verified export");
    check_report(&shared);
    let mut reader = RecordReader::new(Cursor::new(shared)).expect("read shared header");
    assert!(reader.header().anonymized);
    while let Some(row) = reader.read_record().expect("read shared row") {
        if let Record::Input(report) = row {
            for value in [
                NAME.as_bytes(),
                PASSWORD.as_bytes(),
                NUMERIC.as_bytes(),
                b"FAKE_SERIAL_CLI_TEST",
                &ADDRESS,
                &ADDRESS[1..],
            ] {
                assert!(
                    !report.bytes.windows(value.len()).any(|part| part == value),
                    "unexpected private bytes in a shared report"
                );
            }
        }
    }
}

#[test]
fn cli_checks_before_creating_the_destination() {
    let dir = TempDir::new();
    let input = dir.0.join("source.jsonl");
    let output = dir.0.join("shared.jsonl");
    let mut source = rows(RECORD);
    source[0]["tool"] = json!("FAKE_SERIAL_CLI_TEST");
    fs::write(&input, jsonl(&source)).expect("create synthetic input");
    let result = export_cli(&input, &output);
    assert_eq!(result.status.code(), Some(5));
    assert!(!output.exists());
    assert!(!String::from_utf8_lossy(&result.stderr).contains("FAKE_SERIAL_CLI_TEST"));

    fs::write(&input, RECORD).expect("restore synthetic input");
    let result = export_cli(&input, &output);
    assert!(result.status.success(), "{:?}", result.stderr);
    assert!(
        fs::read_to_string(&output)
            .expect("written export")
            .contains("\"anonymized\":true")
    );
    assert_eq!(export_cli(&input, &output).status.code(), Some(4));
}

fn export_cli(input: &Path, output: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_openut-dongle"))
        .args(["export", "--anonymize"])
        .arg(input)
        .arg(output)
        .output()
        .expect("run the built export command")
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "openut-export-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&directory).expect("create test directory");
        Self(directory)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
