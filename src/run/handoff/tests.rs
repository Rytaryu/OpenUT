use super::*;
use crate::tracker_names::TrackerSerial;
use openut_core::time::LogDate;
use serde_json::{Value, json};

fn address(slot: u8) -> TrackerAddress {
    TrackerAddress::from_identifier([0xfb, 0xfc, 0xfd, 0xfe, slot])
}

fn names() -> TrackerNames {
    let mut names = TrackerNames::default();
    for slot in 0..3 {
        names.observe_serial(
            address(slot),
            &TrackerSerial::new(&format!("SYNTHETIC-S{slot}")).unwrap(),
            LogDate::from_days_since_epoch(20_000).unwrap(),
            |_| Ok(()),
        );
    }
    names
}

fn observation(slot: u8) -> Observation {
    Observation {
        slot: Slot::new(slot).unwrap(),
        last_report_ms: Some(9_500),
        departed: false,
        serial: Some(Serial(format!("SYNTHETIC-S{slot}"))),
        address: Some(address(slot)),
        firmware: Some("1.2.3".into()),
        host: slot == 1,
    }
}

fn prepared(names: &TrackerNames) -> Prepared {
    Prepared::collect(10_000, names, (0..3).map(observation))
}

#[test]
fn row_only_roundtrip_keeps_private_values_out_of_bytes_debug_and_summary() {
    let names = names();
    let original = names.to_json().unwrap();
    let prepared = prepared(&names);
    let bytes = prepared.encode(1_000_000, 1).unwrap();
    let mut candidates = Candidates::read(&bytes, 1_001_500, Some(1), &names).unwrap();
    let debug = format!("{prepared:?} {candidates:?}");
    candidates.start(0);
    for slot in 0..3 {
        let identity = candidates
            .take(800, Slot::new(slot).unwrap(), Some(address(slot)))
            .unwrap();
        assert_eq!(identity.serial.0, format!("SYNTHETIC-S{slot}"));
        assert_eq!(identity.firmware.as_deref(), Some("1.2.3"));
        assert_eq!(identity.host, slot == 1);
        assert!(!format!("{identity:?}").contains("SYNTHETIC"));
        assert!(
            candidates
                .take(801, Slot::new(slot).unwrap(), Some(address(slot)))
                .is_none()
        );
    }
    let summary = candidates.expire(3_001).unwrap();
    assert_eq!(summary.used, 3);
    assert!(candidates.expire(4_000).is_none());
    for output in [String::from_utf8(bytes).unwrap(), debug, summary.message()] {
        assert!(!output.contains("SYNTHETIC"));
        assert!(!output.contains("fbfcfdfe"));
    }
    assert_eq!(names.to_json().unwrap(), original);
}

#[test]
fn closing_selection_requires_live_report_serial_and_the_exact_name_row() {
    let names = names();
    for mode in 0..5 {
        let mut row = observation(0);
        match mode {
            0 => row.departed = true,
            1 => row.last_report_ms = Some(8_999),
            2 => row.serial = None,
            3 => row.address = Some(address(4)),
            _ => row.last_report_ms = None,
        }
        assert!(Prepared::collect(10_000, &names, [row]).is_empty());
    }
    let mut boundary = observation(0);
    boundary.last_report_ms = Some(9_000);
    assert_eq!(Prepared::collect(10_000, &names, [boundary]).len(), 1);
}

#[test]
fn wrong_generation_schema_corruption_and_clock_bounds_are_rejected() {
    let names = names();
    let bytes = prepared(&names).encode(100_000, 1).unwrap();
    for generation in [None, Some(0), Some(2)] {
        assert!(matches!(
            Candidates::read(&bytes, 101_500, generation, &names),
            Err(Rejected::Generation)
        ));
    }
    assert!(Candidates::read(&bytes, 130_000, Some(1), &names).is_ok());
    assert!(matches!(
        Candidates::read(&bytes, 130_001, Some(1), &names),
        Err(Rejected::Stale)
    ));
    assert!(Candidates::read(&bytes, 98_000, Some(1), &names).is_ok());
    assert!(matches!(
        Candidates::read(&bytes, 97_999, Some(1), &names),
        Err(Rejected::Future)
    ));
    assert!(matches!(
        Candidates::read(b"broken", 101_500, Some(1), &names),
        Err(Rejected::Format)
    ));
    let mut bad: Value = serde_json::from_slice(&bytes).unwrap();
    bad["schema"] = json!(2);
    assert!(matches!(
        Candidates::read(&serde_json::to_vec(&bad).unwrap(), 101_500, Some(1), &names),
        Err(Rejected::Format)
    ));
}

#[test]
fn first_notice_late_report_mismatched_identifier_and_missing_row_do_not_attach() {
    let names = names();
    let bytes = prepared(&names).encode(100_000, 1).unwrap();
    let mut candidates = Candidates::read(&bytes, 101_500, Some(1), &names).unwrap();
    candidates.start(100);
    candidates.notice(Slot::new(0).unwrap());
    assert!(
        candidates
            .take(900, Slot::new(0).unwrap(), Some(address(0)))
            .is_none()
    );
    assert!(
        candidates
            .take(900, Slot::new(1).unwrap(), Some(address(4)))
            .is_none()
    );
    assert!(
        candidates
            .take(3_601, Slot::new(2).unwrap(), Some(address(2)))
            .is_none()
    );
    assert_eq!(
        candidates.expire(3_601),
        Some(Summary {
            used: 0,
            connection_first: 1,
            no_report: 1,
            different_identifier: 1
        })
    );
    let empty = TrackerNames::default();
    let mut missing = Candidates::read(&bytes, 101_500, Some(1), &empty).unwrap();
    missing.start(0);
    assert!(
        missing
            .take(800, Slot::new(0).unwrap(), Some(address(0)))
            .is_none()
    );
}

#[test]
fn two_host_candidates_keep_their_names_without_a_host_marker() {
    let names = names();
    let mut prepared = prepared(&names);
    prepared.rows[0].host = true;
    let mut candidates = Candidates::read(
        &prepared.encode(100_000, 1).unwrap(),
        101_500,
        Some(1),
        &names,
    )
    .unwrap();
    candidates.start(0);
    for slot in [0, 1] {
        assert!(
            !candidates
                .take(800, Slot::new(slot).unwrap(), Some(address(slot)))
                .unwrap()
                .host
        );
    }
}

#[test]
fn duplicate_slots_numbers_excess_rows_and_untrusted_firmware_are_rejected() {
    let names = names();
    let original: Value =
        serde_json::from_slice(&prepared(&names).encode(100_000, 1).unwrap()).unwrap();
    for mode in 0..5 {
        let mut file = original.clone();
        match mode {
            0 => file["rows"][1]["slot"] = json!(0),
            1 => file["rows"][1]["number"] = json!(1),
            2 => file["rows"][1]["slot"] = json!(5),
            3 => file["rows"][1]["firmware"] = json!("SYNTHETIC-PRIVATE"),
            _ => file["rows"]
                .as_array_mut()
                .unwrap()
                .extend((0..3).map(|_| original["rows"][0].clone())),
        }
        let error = Candidates::read(
            &serde_json::to_vec(&file).unwrap(),
            101_500,
            Some(1),
            &names,
        )
        .unwrap_err();
        assert_eq!(error, Rejected::Format);
        assert!(!format!("{error:?}").contains("SYNTHETIC-PRIVATE"));
    }
    assert!(matches!(
        Candidates::read(&vec![b' '; MAX_BYTES + 1], 101_500, Some(1), &names),
        Err(Rejected::Format)
    ));
}
