use std::io;

use openut::tracker_names::{InvalidTrackerNames, TrackerNames};
use openut_bridge::MAX_NAME_LEN;
use openut_core::time::LogDate;
use openut_dongle::decode::TrackerAddress;
use serde_json::{Value, json};

fn synthetic_id(index: u8) -> TrackerAddress {
    TrackerAddress::from_identifier([u8::MAX, u8::MAX, u8::MAX, 0, index])
}

fn day(offset: u8) -> LogDate {
    LogDate::from_days_since_epoch(20_000 + i64::from(offset)).unwrap()
}

fn unexpected_write(_: &[u8]) -> io::Result<()> {
    panic!("unexpected table write")
}

fn capture(bytes: &mut Vec<u8>) -> impl FnMut(&[u8]) -> io::Result<()> {
    |candidate| {
        *bytes = candidate.to_vec();
        Ok(())
    }
}

#[test]
fn preserves_numbers_across_restarts_with_different_arrival_orders() {
    let mut table = TrackerNames::default();
    let mut bytes = Vec::new();
    assert!(table.is_empty());
    for (id, number) in [(3, 1), (1, 2), (2, 3)] {
        assert_eq!(
            table.observe(synthetic_id(id), day(0), capture(&mut bytes)),
            Some(number)
        );
    }
    assert_eq!(table.len(), 3);
    assert_eq!(table.added_this_run(), 3);
    let mut restarted = TrackerNames::from_json(&bytes).unwrap();
    for (id, number) in [(2, 3), (3, 1), (1, 2)] {
        assert_eq!(
            restarted.observe(synthetic_id(id), day(0), unexpected_write),
            Some(number)
        );
    }
    assert_eq!(restarted.len(), 3);
    assert_eq!(restarted.added_this_run(), 0);
    assert_eq!(
        restarted.observe(synthetic_id(4), day(0), capture(&mut bytes)),
        Some(4)
    );
}

#[test]
fn evicts_the_oldest_unseen_row_without_reusing_its_number() {
    let mut table = TrackerNames::default();
    let mut bytes = Vec::new();
    for id in 1..=32 {
        let least_recent = match id {
            1 => 0,
            11 => 1,
            _ => id + 2,
        };
        assert_eq!(
            table.observe(synthetic_id(id), day(least_recent), capture(&mut bytes)),
            Some(u64::from(id))
        );
    }

    let mut restarted = TrackerNames::from_json(&bytes).unwrap();
    // Protect the very oldest row without changing its date.
    assert_eq!(
        restarted.observe(synthetic_id(1), day(0), unexpected_write),
        Some(1)
    );
    assert_eq!(
        restarted.observe(synthetic_id(33), day(40), capture(&mut bytes)),
        Some(33)
    );
    assert_eq!(restarted.len(), 32);
    let mut restarted = TrackerNames::from_json(&bytes).unwrap();
    assert_eq!(
        restarted.observe(synthetic_id(1), day(0), unexpected_write),
        Some(1)
    );
    assert_eq!(
        restarted.observe(synthetic_id(11), day(41), capture(&mut bytes)),
        Some(34)
    );
}

#[test]
fn failed_new_save_preserves_the_table_and_keeps_its_label_for_the_run() {
    let mut table = TrackerNames::default();
    let mut bytes = Vec::new();
    for id in 1..=32 {
        table
            .observe(synthetic_id(id), day(id), capture(&mut bytes))
            .unwrap();
    }
    let mut restarted = TrackerNames::from_json(&bytes).unwrap();
    let failed = |_: &[u8]| Err(io::Error::other("synthetic save error"));
    assert_eq!(restarted.observe(synthetic_id(33), day(40), failed), None);
    assert!(
        restarted.to_json().unwrap() == bytes,
        "failed save changed the table"
    );
    assert_eq!(restarted.added_this_run(), 0);
    assert!(restarted.take_save_notice());
    assert!(!restarted.take_save_notice());
    assert_eq!(
        restarted.observe(synthetic_id(1), day(1), unexpected_write),
        Some(1)
    );
    assert_eq!(
        restarted.observe(synthetic_id(33), day(40), unexpected_write),
        None
    );
    assert_eq!(
        restarted.observe(synthetic_id(34), day(40), capture(&mut bytes)),
        Some(33)
    );
    assert_eq!(restarted.added_this_run(), 1);
    assert_eq!(
        restarted.observe(synthetic_id(35), day(41), |_| Err(io::Error::other(
            "second failure"
        ))),
        None
    );
    assert!(!restarted.take_save_notice());
}

#[test]
fn needs_an_unseen_row_before_evicting_at_capacity() {
    let mut table = TrackerNames::default();
    let mut bytes = Vec::new();
    for id in 1..=32 {
        table
            .observe(synthetic_id(id), day(0), capture(&mut bytes))
            .unwrap();
    }
    assert_eq!(
        table.observe(synthetic_id(33), day(1), unexpected_write),
        None
    );
    assert_eq!(table.len(), 32);
    assert!(table.to_json().unwrap() == bytes, "full table changed");
    assert!(table.take_save_notice());
}

#[test]
fn refreshes_an_existing_date_at_most_once_per_run_and_preserves_known_names_on_failure() {
    let id = synthetic_id(1);
    let mut first_run = TrackerNames::default();
    let mut bytes = Vec::new();
    assert_eq!(first_run.observe(id, day(0), capture(&mut bytes)), Some(1));
    let mut restarted = TrackerNames::from_json(&bytes).unwrap();
    assert_eq!(restarted.observe(id, day(0), unexpected_write), Some(1));
    assert_eq!(restarted.observe(id, day(1), capture(&mut bytes)), Some(1));
    let stored: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(stored["rows"][0]["last_seen_utc"], day(1).to_string());
    assert_eq!(restarted.observe(id, day(2), unexpected_write), Some(1));
    assert_eq!(restarted.added_this_run(), 0);

    let mut failed = TrackerNames::from_json(&bytes).unwrap();
    assert_eq!(
        failed.observe(id, day(2), |_| Err(io::Error::other(
            "synthetic save error"
        ))),
        Some(1)
    );
    assert_eq!(failed.observe(id, day(3), unexpected_write), Some(1));
    assert!(
        failed.to_json().unwrap() == bytes,
        "failed date update changed the table"
    );
    assert!(failed.take_save_notice());
}

#[test]
fn rejects_malformed_and_inconsistent_tables_without_disclosing_identifiers() {
    let mut original = TrackerNames::default();
    original
        .observe(synthetic_id(1), day(0), |_| Ok(()))
        .unwrap();
    let bytes = original.to_json().unwrap();
    let stored: Value = serde_json::from_slice(&bytes).unwrap();
    let row = &stored["rows"][0];
    let text = row["id"].as_str().unwrap();
    assert_eq!(text.len(), 10);
    assert!(!format!("{original:?}").contains(text));
    assert!(!format!("{:?}", synthetic_id(1)).contains(text));

    let different = json!({"id": "0000000000", "number": 1, "last_seen_utc": "2026-01-01"});
    let duplicate = json!({"id": text.to_uppercase(), "number": 2, "last_seen_utc": "2026-01-01"});
    let malformed = [
        json!({"schema": 2, "next": 2, "rows": [row]}),
        json!({"schema": 1, "next": 2}),
        json!({"schema": 1, "next": 0, "rows": []}),
        json!({"schema": 1, "next": 1, "rows": [row]}),
        json!({"schema": 1, "next": 3, "rows": [row, different]}),
        json!({"schema": 1, "next": 3, "rows": [row, duplicate]}),
        json!({"schema": 1, "next": 64, "rows": vec![row; 33]}),
        json!({"schema": 1, "next": 2, "rows": [{"id": text, "number": 1}]}),
        json!({"schema": 1, "next": 2, "rows": [{"id": text, "number": 1, "last_seen_utc": "2026-02-29"}]}),
        json!({"schema": 1, "next": 2, "rows": [{"id": "synthetic!", "number": 1, "last_seen_utc": "2026-01-01"}]}),
    ];
    for value in malformed {
        let error = TrackerNames::from_json(&serde_json::to_vec(&value).unwrap()).unwrap_err();
        assert_eq!(error, InvalidTrackerNames);
        assert!(!format!("{error} {error:?}").contains(text));
    }
    assert!(TrackerNames::from_json(b"\xFF\xFE\x00").is_err());
}

#[test]
fn exhausted_numbers_never_exceed_the_wire_name_length() {
    let max = 10_u64.pow((MAX_NAME_LEN - "OpenUT-tracker-".len()) as u32) - 1;
    let nearly_exhausted = json!({"schema": 1, "next": max, "rows": []});
    let mut table =
        TrackerNames::from_json(&serde_json::to_vec(&nearly_exhausted).unwrap()).unwrap();
    assert_eq!(
        table.observe(synthetic_id(1), day(0), |_| Ok(())),
        Some(max)
    );
    assert_eq!(format!("OpenUT-tracker-{max}").len(), MAX_NAME_LEN);
    assert_eq!(
        table.observe(synthetic_id(2), day(0), unexpected_write),
        None
    );
    assert!(TrackerNames::from_json(&table.to_json().unwrap()).is_ok());
}
