//! Synthetic RF status recordings preserve only the known per-slot fields.

use std::io::Cursor;

use openut_core::time::UtcOffset;
use openut_dongle::record::{RawReport, Record, RecordReader, RecordWriter};
use openut_dongle::summary::write_summary;

const HEADER: &str = include_str!("../../../tests/fixtures/dongle/m2-3-cli.jsonl");
const WALL_MS: i64 = 1_764_288_000_000;
const BASE: [(u8, u8); 5] = [(8, 0x32), (3, 0x01), (5, 0x0A), (6, 0x04), (8, 0x33)];

fn input(millis: u64, bytes: Vec<u8>) -> Record {
    Record::Input(RawReport {
        mono_us: millis * 1_000,
        wall_ms: WALL_MS + millis as i64,
        bytes,
    })
}

fn rf_status(millis: u64, slots: [(u8, u8); 5], reserved: u8, prefix: bool) -> Record {
    let mut bytes = vec![reserved; 64];
    bytes[0] = 0x1E;
    bytes[1] = 29;
    for (index, (status, flags)) in slots.into_iter().enumerate() {
        let start = 9 + index * 4;
        bytes[start] = status;
        bytes[start + 3] = flags;
    }
    if prefix {
        bytes.insert(0, 0);
    }
    input(millis, bytes)
}

fn summary(records: &[Record], offset: Option<UtcOffset>) -> String {
    let fixture = RecordReader::new(Cursor::new(HEADER)).unwrap();
    let mut recording = Vec::new();
    {
        let mut writer = RecordWriter::new(&mut recording, fixture.header()).unwrap();
        for record in records {
            writer.write_record(record).unwrap();
        }
        writer.flush().unwrap();
    }
    let mut output = Vec::new();
    write_summary(Cursor::new(recording), &mut output, offset).unwrap();
    String::from_utf8(output).unwrap()
}

fn status_rows(output: &str) -> Vec<&str> {
    output
        .lines()
        .filter(|line| line.contains("  枠の状態:"))
        .collect()
}

#[test]
fn initial_state_and_each_known_field_change_include_all_five_slots() {
    let mut state_changed = BASE;
    state_changed[4].0 = 5;
    let mut flags_changed = state_changed;
    flags_changed[1].1 = 0x04;
    let output = summary(
        &[
            rf_status(100, BASE, 0xA7, true),
            rf_status(200, BASE, 0xA7, true),
            rf_status(300, BASE, 0xD9, true),
            rf_status(400, state_changed, 0xD9, true),
            rf_status(500, flags_changed, 0xE3, true),
            rf_status(600, flags_changed, 0xF1, true),
        ],
        None,
    );
    let rows = status_rows(&output);
    assert_eq!(rows.len(), 3);
    assert!(output.contains("ドングルの枠の状態: 6 件"));
    assert!(rows[0].starts_with("0.100 秒"));
    assert!(rows[1].starts_with("0.400 秒"));
    assert!(rows[2].starts_with("0.500 秒"));
    for (row, values) in rows.iter().zip([BASE, state_changed, flags_changed]) {
        for (slot, (status, flags)) in values.into_iter().enumerate() {
            assert!(row.contains(&format!(" 枠{slot} 状態{status}・ビット0x{flags:02X}")));
        }
        assert_eq!(row.matches("・ビット").count(), 5);
    }
    // Distinct unknown header, timeout and padding bytes never reach the summary.
    for reserved in [0xA7, 0xD9, 0xE3, 0xF1] {
        assert!(!output.contains(&format!("0x{reserved:02X}")));
    }
}

#[test]
fn malformed_reports_do_not_replace_the_last_known_state() {
    let mut changed = BASE;
    changed[0].1 = 0x0A;
    let malformed = || input(250, vec![0, 0x1E, 28, 0, 0]);
    let output = summary(
        &[
            input(50, vec![0, 0x1E, 29]),
            rf_status(100, BASE, 0xB7, true),
            malformed(),
            rf_status(300, BASE, 0xC9, true),
            rf_status(400, changed, 0xD3, true),
        ],
        None,
    );
    let rows = status_rows(&output);
    assert_eq!(rows.len(), 2);
    assert!(output.contains("ドングルの枠の状態: 3 件"));
    assert!(rows[0].starts_with("0.100 秒"));
    assert!(rows[1].starts_with("0.400 秒"));
    assert!(output.contains("不正 2 件"));
}

#[test]
fn optional_report_prefix_and_reserved_changes_do_not_create_transitions() {
    let mut changed = BASE;
    changed[2].0 = 8;
    let output = summary(
        &[
            rf_status(100, BASE, 0xAB, true),
            rf_status(200, BASE, 0xCD, false),
            rf_status(300, changed, 0xEF, false),
        ],
        Some(UtcOffset(9 * 60)),
    );
    let rows = status_rows(&output);
    assert_eq!(rows.len(), 2);
    assert!(output.contains("ドングルの枠の状態: 3 件"));
    assert!(rows[0].starts_with("0.100 秒"));
    assert!(rows[1].starts_with("0.300 秒"));
    assert!(
        rows.iter()
            .all(|row| row.contains(" UTC / ") && row.contains("+09:00)"))
    );
}

#[test]
fn no_rf_status_does_not_add_a_slot_timeline() {
    let output = summary(
        &[Record::Tick {
            mono_us: 100_000,
            wall_ms: WALL_MS + 100,
        }],
        None,
    );
    assert!(status_rows(&output).is_empty());
    assert!(output.contains("ドングルの枠の状態: 0 件"));
}
