use std::ffi::OsStr;
use std::fs;
use std::io::Cursor;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use openut_dongle::anonymize::anonymize_recording;
use openut_dongle::decode::{DongleEvent, SlotStatus};
use openut_dongle::record::{
    Device, Header, Mode, OmittedReason, RawReport, Record, RecordReader, RecordWriter,
    TrackerLabel,
};
use openut_dongle::replay::Replay;
use serde_json::Value;

const SLOTS: [[u8; 4]; 5] = [
    [3, 0xa1, 0xb1, 0x01],
    [5, 0xa2, 0xb2, 0x0a],
    [8, 0xa3, 0xb3, 0x32],
    [7, 0xa4, 0xb4, 0x04],
    [0xff, 0xa5, 0xb5, 0xff],
];

fn report(len: usize, declared: u8, leading_zero: bool, slots: [[u8; 4]; 5]) -> Vec<u8> {
    let mut bytes = vec![0xd7; len];
    bytes[0] = 0x1e;
    bytes[1] = declared;
    for (i, slot) in slots.iter().enumerate() {
        bytes[9 + i * 4..13 + i * 4].copy_from_slice(slot);
    }
    if leading_zero {
        bytes.insert(0, 0);
    }
    bytes
}

fn recording(reports: impl IntoIterator<Item = Vec<u8>>) -> Vec<u8> {
    let header = Header {
        tool: "synthetic-rf-export".into(),
        mode: Mode::Record,
        started_wall_ms: 1_764_288_000_000,
        device: Device {
            vid: 0x0bb4,
            pid: 0x0350,
            interface: 0,
            usage_page: 0xff00,
            usage: 1,
        },
        server_running_at_start: false,
        anonymized: false,
    };
    let mut writer = RecordWriter::new(Vec::new(), &header).unwrap();
    for (i, bytes) in reports.into_iter().enumerate() {
        writer
            .write_record(&Record::Input(RawReport {
                mono_us: i as u64 * 1_000_000,
                wall_ms: header.started_wall_ms + i as i64 * 1_000,
                bytes,
            }))
            .unwrap();
    }
    writer.into_inner()
}

#[test]
fn exported_rf_reports_keep_only_status_and_flags_and_replay_without_unknown_bytes() {
    for leading_zero in [false, true] {
        for (len, declared) in [(29, 29), (64, 29), (64, 64)] {
            let original = report(len, declared, leading_zero, SLOTS);
            let input = recording([original]);
            let export = anonymize_recording(Cursor::new(&input), None).unwrap();
            assert!(export.omissions().is_empty());
            let mut reader = RecordReader::new(Cursor::new(export.as_bytes())).unwrap();
            assert!(reader.header().anonymized);
            let Record::Input(raw) = reader.read_record().unwrap().unwrap() else {
                panic!("RF report was omitted")
            };
            let mut expected = vec![0; len];
            expected[0] = 0x1e;
            expected[1] = declared;
            for (i, slot) in SLOTS.iter().enumerate() {
                expected[9 + i * 4] = slot[0];
                expected[12 + i * 4] = slot[3];
            }
            if leading_zero {
                expected.insert(0, 0);
            }
            assert_eq!(
                raw.bytes, expected,
                "only the documented fields may survive"
            );
            let mut replay = Replay::new(Cursor::new(export.as_bytes())).unwrap();
            let Some(DongleEvent::RfStatus { slots }) = replay.read_step().unwrap().unwrap().event
            else {
                panic!("shared RF report must decode")
            };
            for (actual, expected) in slots.iter().zip(SLOTS) {
                assert_eq!(
                    *actual,
                    SlotStatus {
                        status: expected[0],
                        timeout_ms: 0,
                        flags: expected[3]
                    }
                );
            }
            let again = anonymize_recording(Cursor::new(export.as_bytes()), None).unwrap();
            assert_eq!(again.as_bytes(), export.as_bytes());
        }
    }
}

#[test]
fn malformed_rf_reports_and_other_status_report_types_still_omit_their_payloads() {
    let mut cases = Vec::new();
    for declared in 0..29 {
        cases.push((report(64, declared, false, SLOTS), OmittedReason::Malformed));
    }
    let mut truncated = report(64, 29, false, SLOTS);
    truncated.truncate(28);
    cases.push((truncated, OmittedReason::Malformed));
    cases.push((report(64, 65, true, SLOTS), OmittedReason::Malformed));
    cases.push((report(65, 65, false, SLOTS), OmittedReason::CheckFailed));
    for kind in [0x1d, 0x29] {
        let mut bytes = report(64, 64, false, SLOTS);
        bytes[0] = kind;
        cases.push((bytes, OmittedReason::NotAllowed));
    }
    let export = anonymize_recording(
        Cursor::new(recording(cases.iter().map(|(bytes, _)| bytes.clone()))),
        None,
    )
    .unwrap();
    let mut reader = RecordReader::new(Cursor::new(export.as_bytes())).unwrap();
    for (_, expected) in cases {
        let row = reader.read_record().unwrap().unwrap();
        assert!(matches!(
            row,
            Record::Omitted {
                reason,
                tracker: None,
                ..
            } if reason == expected
        ));
    }
    assert!(reader.read_record().unwrap().is_none());
}

#[test]
fn rf_reports_do_not_consume_a_tracker_name() {
    let pair = vec![0x18, 12, 0, 0, 0, 0, 0x02, 0xa2, 0xb3, 0xc4, 0xd5, 0xe6];
    let input = recording([report(64, 64, false, SLOTS), pair]);
    let export = anonymize_recording(Cursor::new(&input), None).unwrap();
    let mut replay = Replay::new(Cursor::new(export.as_bytes())).unwrap();
    assert!(matches!(
        replay.read_step().unwrap().unwrap().event,
        Some(DongleEvent::RfStatus { .. })
    ));
    assert!(matches!(
        replay.read_step().unwrap().unwrap().event,
        Some(DongleEvent::Pair {
            tracker: TrackerLabel('A'),
            ..
        })
    ));
}

#[test]
fn cli_export_decode_and_summary_share_the_same_rf_transitions() {
    let dir = TempDir::new();
    let input = dir.0.join("source.jsonl");
    let shared = dir.0.join("shared.jsonl");
    let mut changed = SLOTS;
    changed[1] = [8, 0xc1, 0xd1, 0x32];
    let mut changed_again = changed;
    changed_again[2] = [7, 0xc2, 0xd2, 0x80];
    let mut last = changed_again;
    last[4] = [0xff, 0xc3, 0xd3, 0x80];
    let states = [SLOTS, SLOTS, changed, changed_again, last];
    fs::write(
        &input,
        recording(
            states
                .into_iter()
                .enumerate()
                .map(|(i, slots)| report(64, 64, i == 1, slots)),
        ),
    )
    .unwrap();
    let run = |args: &[&OsStr]| {
        Command::new(env!("CARGO_BIN_EXE_openut-dongle"))
            .args(args)
            .output()
            .unwrap()
    };
    let export = run(&[
        OsStr::new("export"),
        OsStr::new("--anonymize"),
        input.as_os_str(),
        shared.as_os_str(),
    ]);
    assert!(export.status.success());
    let decode = run(&[OsStr::new("decode"), shared.as_os_str()]);
    assert!(decode.status.success());
    let decoded: Vec<Value> = String::from_utf8(decode.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(decoded.len(), states.len());
    for (i, row) in decoded.iter().enumerate() {
        assert_eq!(row["type"], "rf_status");
        assert_eq!(row["mono_us"], i as u64 * 1_000_000);
        for (slot, expected) in states[i].iter().enumerate() {
            assert_eq!(row["slots"][slot]["status"], expected[0]);
            assert_eq!(row["slots"][slot]["flags"], expected[3]);
        }
        assert!(
            row["slots"]
                .as_array()
                .unwrap()
                .iter()
                .all(|slot| slot["timeout_ms"] == 0)
        );
    }
    let summaries: Vec<_> = [&input, &shared]
        .into_iter()
        .map(|path| {
            let output = run(&[OsStr::new("summary"), path.as_os_str()]);
            assert!(output.status.success());
            let text = String::from_utf8(output.stdout).unwrap();
            assert!(text.contains("ドングルの枠の状態: 5 件"));
            text.lines()
                .filter(|line| line.contains("  枠の状態:"))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(summaries[0], summaries[1]);
    assert_eq!(summaries[0].len(), 4);
}

#[test]
fn rf_reports_preserve_tracker_transition_times_and_do_not_enter_footer_omissions() {
    let mut source: Vec<Value> = include_str!("../../../tests/fixtures/dongle/m2-3-cli.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let raw = RawReport {
        mono_us: 1_000,
        wall_ms: 1_764_288_000_001,
        bytes: report(64, 64, true, SLOTS),
    };
    source.insert(1, serde_json::to_value(Record::Input(raw)).unwrap());
    let footer = source.last_mut().unwrap();
    assert_eq!(footer["type"], "footer");
    footer["reports"] = (footer["reports"].as_u64().unwrap() + 1).into();
    let input: String = source.iter().map(|row| format!("{row}\n")).collect();
    let export = anonymize_recording(Cursor::new(input.as_bytes()), None).unwrap();
    let transitions = |bytes: &[u8]| {
        let mut replay = Replay::new(Cursor::new(bytes)).unwrap();
        let mut events = Vec::new();
        while let Some(step) = replay.read_step().unwrap() {
            events.extend(
                step.transitions
                    .into_iter()
                    .map(|change| (step.mono_us, change)),
            );
        }
        events
    };
    let before = transitions(input.as_bytes());
    assert!(!before.is_empty());
    assert_eq!(before, transitions(export.as_bytes()));
    assert!(export.omissions().iter().all(|row| row.report_type != 0x1e));
    let shared = std::str::from_utf8(export.as_bytes()).unwrap();
    let footer: Value = serde_json::from_str(shared.lines().last().unwrap()).unwrap();
    assert_eq!(footer["type"], "footer");
    assert_eq!(
        footer["omitted"],
        serde_json::to_value(export.omissions()).unwrap()
    );
}

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-rf-export-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
