use std::io::Cursor;

use openut_dongle::anonymize::anonymize_recording;
use openut_dongle::decode::{Decoder, DongleEvent, TrackerMessage};
use openut_dongle::record::{Device, Header, Mode, RawReport, Record, RecordReader, RecordWriter};
use openut_dongle::{summary, view};

const ADDRESS: [u8; 6] = [0x70, 0xa2, 0xc7, 0x19, 0xee, 0x35];
const REPLACEMENT: [u8; 6] = [0x30, 0xb2, 0x72, 0x1f, 0xd5, 0x27];
const OTHER_SLOT: [u8; 6] = [0x50, 0xc4, 0x3b, 0x2c, 0x4a, 0xf5];
const NAME: &str = "SYNTH-WIFI-141";
const PASSWORD: &str = "SYNTH-KEY-141";
const AUX: &str = "41953";
const SERIAL: &str = "SYNTH-SERIAL-141";
const PRIVATE_TEXT: [&str; 4] = [NAME, PASSWORD, AUX, SERIAL];

fn text_report(address: [u8; 6], payload: &[u8]) -> Vec<u8> {
    let mut report = vec![0x28, 0x34, 0x12];
    report.extend(address);
    report.extend([
        1,
        1,
        u8::try_from(payload.len()).expect("short synthetic text"),
    ]);
    report.extend(payload);
    report
}

fn pair_report(address: [u8; 6], unpaired: bool) -> Vec<u8> {
    let mut report = vec![0x18, 12, 0x22, 0x44, 0x66, u8::from(unpaired)];
    report.extend(address);
    report
}

fn assert_no_private_text(output: &str) {
    assert!(
        PRIVATE_TEXT.iter().all(|value| !output.contains(value)),
        "the output contains a synthetic private field"
    );
    let normalized = output.to_ascii_lowercase();
    assert!(!normalized.contains("a2c719ee35"));
    assert!(!normalized.contains("a2:c7:19:ee:35"));
    assert!(!output.contains(&format!("{:?}", &ADDRESS[1..])));
}

#[test]
fn explicit_decode_carries_wh_fields_without_changing_safe_event_markers() {
    let mut private = Decoder::default();
    let mut public = Decoder::default();
    for prefix in ["", "2"] {
        let wh = text_report(
            ADDRESS,
            format!("{prefix}WH{NAME},{PASSWORD},{AUX},").as_bytes(),
        );
        let decoded = private.decode_with_secrets(&wh);
        assert!(matches!(
            decoded.event,
            DongleEvent::Text {
                message: TrackerMessage::WifiHostInfo,
                ..
            }
        ));
        assert_eq!(decoded.event, public.decode(&wh));
        let secret = decoded.wifi_secret.as_ref().expect("private WH fields");
        assert!(secret.fields().eq([NAME, PASSWORD, AUX, ""]));
        assert_no_private_text(&format!("{decoded:?} {secret:?} {secret}"));
    }

    let decoded = private.decode_with_secrets(&text_report(ADDRESS, b"2NAZZ"));
    assert!(matches!(
        decoded.event,
        DongleEvent::Text {
            message: TrackerMessage::Nazz,
            ..
        }
    ));
    assert!(decoded.wifi_secret.is_none());
}

#[test]
fn truncated_or_invalid_text_does_not_yield_secrets_or_replace_an_address() {
    let mut decoder = Decoder::default();
    decoder.decode(&text_report(ADDRESS, b"NAZZ"));

    let mut truncated = text_report(REPLACEMENT, b"WHsynthetic,example");
    truncated.pop();
    let invalid_ascii = text_report(REPLACEMENT, b"WHexample,\xff");
    for bad in [truncated, invalid_ascii] {
        let decoded = decoder.decode_with_secrets(&bad);
        assert!(matches!(decoded.event, DongleEvent::Malformed { .. }));
        assert!(decoded.wifi_secret.is_none());
    }

    let current = decoder.tracker_address(2).expect("last valid address");
    assert_eq!(current.as_bytes(), &ADDRESS[1..]);
}

#[test]
fn slot_addresses_track_valid_reports_and_clear_only_the_matching_tracker() {
    let mut decoder = Decoder::default();
    decoder.decode(&pair_report(ADDRESS, false));
    assert!(decoder.tracker_address(2).is_none());

    let first = text_report(ADDRESS, b"NAZZ");
    decoder.decode(&first);
    let address = decoder.tracker_address(2).expect("first occupied slot");
    assert_eq!(address.as_bytes(), &first[4..9]);
    assert!(!format!("{address:?}").contains(&format!("{:?}", &first[4..9])));

    let mut report_with_id = vec![0];
    report_with_id.extend(text_report(REPLACEMENT, b"NAZZ"));
    decoder.decode_with_secrets(&report_with_id);
    assert_eq!(
        decoder.tracker_address(2).unwrap().as_bytes(),
        &report_with_id[5..10]
    );

    decoder.decode(&text_report(OTHER_SLOT, b"NAZZ"));
    decoder.decode(&pair_report(ADDRESS, true));
    decoder.decode(&text_report(ADDRESS, b"APF"));
    assert_eq!(
        decoder.tracker_address(2).unwrap().as_bytes(),
        &REPLACEMENT[1..]
    );
    assert!(decoder.tracker_address(u8::MAX).is_none());

    decoder.decode(&text_report(REPLACEMENT, b"APR"));
    assert!(decoder.tracker_address(2).is_none());
    assert_eq!(
        decoder.tracker_address(4).unwrap().as_bytes(),
        &OTHER_SLOT[1..]
    );

    decoder.decode(&text_report(OTHER_SLOT, b"APF"));
    assert!(decoder.tracker_address(4).is_none());
    decoder.decode(&text_report(OTHER_SLOT, b"NAZZ"));
    decoder.decode(&pair_report(OTHER_SLOT, true));
    assert!(decoder.tracker_address(4).is_none());
}

#[test]
fn summary_public_json_and_export_keep_the_test_recording_private() {
    let header = Header {
        tool: "synthetic-test".to_owned(),
        mode: Mode::Record,
        started_wall_ms: 0,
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
    let mut writer = RecordWriter::new(Vec::new(), &header).expect("write synthetic header");
    let mut decoder = Decoder::default();
    let reports = [
        text_report(ADDRESS, format!("2WH{NAME},{PASSWORD},{AUX}").as_bytes()),
        text_report(ADDRESS, format!("2NADS{SERIAL}").as_bytes()),
        text_report(ADDRESS, b"2NAZZ"),
    ];
    for (index, bytes) in (0_u64..).zip(reports) {
        let mono_us = index * 10_000;
        let event = decoder.decode(&bytes);
        assert_no_private_text(&format!(
            "{event:?} {}",
            view::event_json(mono_us, None, &event)
        ));
        writer
            .write_record(&Record::Input(RawReport {
                mono_us,
                wall_ms: 0,
                bytes,
            }))
            .expect("write synthetic report");
    }

    let recording = writer.into_inner();
    let mut report = Vec::new();
    summary::write_summary(Cursor::new(&recording), &mut report, None).expect("summarize record");
    let report = std::str::from_utf8(&report).expect("UTF-8 summary");
    assert!(report.contains("WH 3 欄"));
    assert_no_private_text(report);

    let shared = anonymize_recording(Cursor::new(recording), None).expect("anonymize recording");
    let mut reader = RecordReader::new(Cursor::new(shared.as_bytes())).expect("read shared record");
    assert!(reader.header().anonymized);
    let mut shared_reports = 0;
    while let Some(record) = reader.read_record().expect("read shared row") {
        if let Record::Input(report) = record {
            shared_reports += 1;
            for bytes in PRIVATE_TEXT
                .map(str::as_bytes)
                .iter()
                .copied()
                .chain([&ADDRESS[1..]])
            {
                assert!(!report.bytes.windows(bytes.len()).any(|part| part == bytes));
            }
        }
    }
    assert_eq!(shared_reports, 3);
}
