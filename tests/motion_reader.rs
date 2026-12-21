use std::fs::{self, OpenOptions};
use std::io::{BufReader, Cursor, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use flate2::{Compression, write::GzEncoder};
use openut::motion_record::{FooterReason, ReadError, Reader, Row};

const HEADER: &str = concat!(
    "{\"type\":\"header\",\"format\":\"openut.motion-record\",\"version\":1,",
    "\"tool\":\"openut 0.2.0\",\"session\":\"20261216-120000\",",
    "\"started_wall_ms\":1765886400000,\"dongle_session\":null,\"vr_rate_hz\":60,",
    "\"settings\":{\"send_velocity\":true,\"angular_velocity\":\"local\",",
    "\"extra_prediction_ms\":0,\"stop_horizon_ms\":0}}\n"
);

fn clock(t: u64, wall_ms: u64) -> String {
    format!("{{\"type\":\"clock\",\"t\":{t},\"wall_ms\":{wall_ms}}}\n")
}

fn recording(rows: &[String]) -> Vec<u8> {
    format!("{HEADER}{}", rows.concat()).into_bytes()
}

fn clocks(reader: &mut Reader) -> Vec<(u64, u64)> {
    reader
        .map(|result| result.expect("synthetic recording"))
        .filter_map(|record| match record.row {
            Row::Clock(clock) => Some((clock.t, clock.wall_ms)),
            _ => None,
        })
        .collect()
}

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "openut-motion-synthetic-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("synthetic directory");
        Self(path)
    }

    fn session(&self) -> PathBuf {
        let path = self.0.join("synthetic-session");
        fs::create_dir_all(&path).expect("synthetic session");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(bytes).expect("synthetic gzip");
    encoder.finish().expect("synthetic gzip end")
}

#[test]
fn motion_reader_orders_stably_and_emits_the_exact_ten_second_boundary_immediately() {
    let bytes = recording(&[
        clock(0, 1),
        clock(10_000_000, 2),
        "broken\n".to_owned(),
        clock(0, 3),
        clock(10_000_000, 4),
    ]);
    let mut reader = Reader::from_reader(Cursor::new(bytes)).expect("header");
    assert!(matches!(
        reader.next().unwrap().unwrap().row,
        Row::Header(_)
    ));
    let first = reader.next().unwrap().unwrap();
    assert!(matches!(first.row, Row::Clock(clock) if clock.wall_ms == 1));
    // The malformed row follows the inclusive boundary and must not yet be read.
    assert_eq!(reader.stats().malformed_lines, 0);
    assert_eq!(
        clocks(&mut reader),
        [(0, 3), (10_000_000, 2), (10_000_000, 4)]
    );
    assert_eq!(reader.stats().malformed_lines, 1);
    assert_eq!(reader.stats().order_late, 0);
}

#[test]
fn motion_reader_rejects_only_strictly_earlier_late_rows_and_keeps_equal_timestamps() {
    let mut reader = Reader::from_reader(Cursor::new(recording(&[
        clock(10_000_000, 1),
        clock(20_000_000, 2),
        clock(10_000_000, 3),
        clock(9_999_999, 4),
        clock(20_000_000, 5),
    ])))
    .expect("header");
    assert_eq!(
        clocks(&mut reader),
        [
            (10_000_000, 1),
            (10_000_000, 3),
            (20_000_000, 2),
            (20_000_000, 5)
        ]
    );
    assert_eq!(reader.stats().order_late, 1);
}

fn pose(t: u64) -> String {
    format!(
        "{{\"type\":\"pose\",\"t\":{t},\"slot\":\"A\",\"dev\":0,\"seq\":1,\"st\":2,\"fl\":0,\"p\":[0.0,0.0,0.0],\"q\":[1.0,0.0,0.0,0.0],\"v\":[0.0,0.0,0.0],\"w\":[0.0,0.0,0.0],\"tt\":0,\"out\":null}}\n"
    )
}

fn space(t: u64, scale: Option<f64>) -> String {
    let calibration = scale.map_or_else(
        || "null".to_owned(),
        |scale| format!("{{\"yaw_rad\":0.0,\"translation\":[0.0,0.0,0.0],\"scale\":{scale}}}"),
    );
    format!(
        "{{\"type\":\"space\",\"t\":{t},\"cause\":\"start\",\"axis_map\":\"+x+y+z\",\"calibration\":{calibration},\"body_rotation\":\"+x+y+z\",\"body_origin\":\"dongle\",\"origin_offset\":[0.0,0.0,0.0]}}\n"
    )
}

#[test]
fn motion_reader_attaches_emitted_space_and_invalidates_only_lost_main_transforms() {
    let mut reader = Reader::from_reader(Cursor::new(recording(&[
        pose(0),
        space(1, Some(1.0)),
        pose(3),
        "{\"type\":\"vr\",\"t\":2,\"dev\":[]}\n".to_owned(),
        "{\"type\":\"gap\",\"t\":4,\"items\":1,\"reason\":\"queue\",\"src\":\"client\"}\n".to_owned(),
        pose(5),
        "{\"type\":\"gap\",\"t\":6,\"items\":1,\"reason\":\"queue\",\"src\":\"main\",\"space_lost\":false}\n".to_owned(),
        pose(7),
        "{\"type\":\"gap\",\"t\":8,\"items\":1,\"reason\":\"queue\",\"src\":\"main\",\"space_lost\":true}\n".to_owned(),
        pose(9),
        space(10, Some(2.0)),
        pose(11),
        space(12, None),
        pose(13),
    ])))
    .expect("header");
    let transforms = reader
        .by_ref()
        .map(|item| item.expect("rows"))
        .filter(|record| matches!(record.row, Row::Pose(_)))
        .map(|record| {
            record.space.map(|space| {
                space
                    .calibration
                    .as_ref()
                    .map_or(1.0, |calibration| calibration.scale)
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(
        transforms,
        [
            None,
            Some(1.0),
            Some(1.0),
            Some(1.0),
            None,
            Some(2.0),
            Some(1.0)
        ]
    );
    assert_eq!(reader.stats().unknown_transform_poses, 2);
}

#[test]
fn motion_reader_counts_unknown_fields_types_bad_lines_and_unterminated_tail() {
    let mut reader = Reader::from_reader(Cursor::new(recording(&[
        "{\"type\":\"clock\",\"t\":1,\"wall_ms\":1,\"future\":{\"private\":\"discard\"}}\n"
            .to_owned(),
        "{\"type\":\"future-kind\",\"t\":2,\"payload\":42}\n".to_owned(),
        "bad json\n".to_owned(),
        "{\"type\":\"clock\",\"t\":3,\"wall_ms\":3}".to_owned(),
    ])))
    .expect("header");
    assert_eq!(clocks(&mut reader), [(1, 1)]);
    assert_eq!(reader.stats().unknown_types, 1);
    assert_eq!(reader.stats().unknown_fields, 1);
    assert_eq!(reader.stats().malformed_lines, 2);
}

#[test]
fn motion_reader_recognizes_gzip_magic_independently_of_filename() {
    let scratch = Scratch::new();
    let bytes = recording(&[clock(123, 4)]);
    for (name, content, compressed) in [
        ("plain.jsonl.gz", bytes.clone(), 0),
        ("compressed.data", gzip(&bytes), 1),
    ] {
        let path = scratch.0.join(name);
        fs::write(&path, content).unwrap();
        let mut reader = Reader::open(&path).expect("synthetic file");
        assert_eq!(clocks(&mut reader), [(123, 4)]);
        assert_eq!(reader.stats().segments, 1);
        assert_eq!(reader.stats().compressed_segments, compressed);
        assert_eq!(reader.stats().active_segments, 1 - compressed);
    }
}

#[test]
fn motion_reader_joins_numeric_segments_prefers_gzip_and_ignores_unrelated_files() {
    let scratch = Scratch::new();
    let session = scratch.session();
    let duration =
        "{\"type\":\"footer\",\"t\":1,\"reason\":\"duration\",\"lines\":{},\"gap_items\":0}\n"
            .to_owned();
    fs::write(
        session.join("synthetic-session-001.jsonl"),
        recording(&[clock(1, 1), duration]),
    )
    .unwrap();
    fs::write(
        session.join("synthetic-session-002.jsonl"),
        recording(&[clock(2, 200)]),
    )
    .unwrap();
    fs::write(
        session.join("synthetic-session-002.jsonl.gz"),
        gzip(&recording(&[clock(2, 2)])),
    )
    .unwrap();
    fs::write(
        session.join("synthetic-session-010.jsonl"),
        recording(&[clock(10, 10)]),
    )
    .unwrap();
    for name in [
        "other-003.jsonl",
        "synthetic-session-no.jsonl",
        "synthetic-session-004.jsonl.tmp",
    ] {
        fs::write(session.join(name), b"this must be ignored").unwrap();
    }
    let mut reader = Reader::open(&session).expect("session");
    assert_eq!(clocks(&mut reader), [(1, 1), (2, 2), (10, 10)]);
    assert_eq!(reader.stats().segments, 3);
    assert_eq!(reader.stats().compressed_segments, 1);
    assert_eq!(reader.stats().active_segments, 1);
}

#[test]
fn motion_reader_keeps_physical_space_snapshot_provenance_after_reordering() {
    for compressed in [false, true] {
        let scratch = Scratch::new();
        let session = scratch.session();
        let transform = |t| space(t, Some(1.0)).replace("\"start\"", "\"calibration\"");
        fs::write(
            session.join("synthetic-session-001.jsonl"),
            recording(&[transform(0), clock(6, 6)]),
        )
        .unwrap();
        // A client row in the previous file can have a later time than the
        // copied main-thread transform, so physical and emitted order differ.
        let second = recording(&[transform(2), transform(2), clock(4, 4)]);
        let (name, bytes) = if compressed {
            ("synthetic-session-002.jsonl.gz", gzip(&second))
        } else {
            ("synthetic-session-002.jsonl", second)
        };
        fs::write(session.join(name), bytes).unwrap();
        fs::write(
            session.join("synthetic-session-003.jsonl"),
            recording(&[clock(5, 5), transform(5)]),
        )
        .unwrap();
        let mut reader = Reader::open(&session).unwrap();
        let rows = reader
            .by_ref()
            .map(|row| row.expect("synthetic row"))
            .collect::<Vec<_>>();
        assert_eq!(
            rows.iter()
                .filter_map(|record| match &record.row {
                    Row::Space(space) => Some((space.t, record.space_snapshot)),
                    _ => {
                        assert!(!record.space_snapshot);
                        None
                    }
                })
                .collect::<Vec<_>>(),
            [(0, true), (2, true), (2, false), (5, false)]
        );
        assert!(matches!(rows.last().unwrap().row, Row::Clock(ref clock) if clock.t == 6));
        assert_eq!(reader.stats().segments, 3);
        assert_eq!(reader.stats().compressed_segments, u64::from(compressed));
        assert_eq!(reader.stats().order_late, 0);
    }
}

#[test]
fn motion_reader_does_not_promote_space_after_a_skipped_first_line_to_a_snapshot() {
    for first in [
        clock(0, 1),
        "not json\n".to_owned(),
        "{\"type\":\"future-kind\",\"t\":0}\n".to_owned(),
        "\n".to_owned(),
        HEADER.to_owned(),
    ] {
        let reader =
            Reader::from_reader(Cursor::new(recording(&[first, space(1, Some(1.0))]))).unwrap();
        let transform = reader
            .map(|row| row.expect("synthetic row"))
            .find(|record| matches!(record.row, Row::Space(_)))
            .unwrap();
        assert!(!transform.space_snapshot);
    }
}

#[test]
fn motion_reader_preserves_non_duration_footers_between_segments() {
    for (name, reason) in [
        ("limit", FooterReason::Limit),
        ("stopped", FooterReason::Stopped),
        ("complete", FooterReason::Complete),
        ("duration", FooterReason::Duration),
    ] {
        let scratch = Scratch::new();
        let session = scratch.session();
        let footer = |t, reason| {
            format!(
                "{{\"type\":\"footer\",\"t\":{t},\"reason\":\"{reason}\",\"lines\":{{}},\"gap_items\":0}}\n"
            )
        };
        for (number, rows) in [
            (1, vec![clock(100, 1), footer(200, name)]),
            (2, vec![clock(300, 2), footer(400, "complete")]),
        ] {
            fs::write(
                session.join(format!("synthetic-session-{number:03}.jsonl")),
                recording(&rows),
            )
            .unwrap();
        }
        let mut reader = Reader::open(&session).expect("synthetic session");
        let rows = reader
            .by_ref()
            .map(|record| record.expect("synthetic row").row)
            .collect::<Vec<_>>();
        assert_eq!(
            rows.iter()
                .filter(|row| matches!(row, Row::Header(_)))
                .count(),
            1
        );
        assert_eq!(
            rows.iter()
                .filter_map(|row| match row {
                    Row::Clock(clock) => Some((clock.t, clock.wall_ms)),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            [(100, 1), (300, 2)],
        );
        let mut expected = Vec::new();
        if reason != FooterReason::Duration {
            expected.push((200, reason));
        }
        expected.push((400, FooterReason::Complete));
        assert_eq!(
            rows.iter()
                .filter_map(|row| match row {
                    Row::Footer(footer) => Some((footer.t, footer.reason)),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            expected,
            "{name}",
        );
        assert_eq!(reader.stats().segments, 2);
        assert_eq!(reader.stats().active_segments, 0);
    }
}

#[test]
fn motion_reader_rejects_strict_header_mismatch_once_and_never_reads_later_segments() {
    let scratch = Scratch::new();
    let session = scratch.session();
    fs::write(
        session.join("synthetic-session-001.jsonl"),
        recording(&[clock(1, 1)]),
    )
    .unwrap();
    let different = String::from_utf8(recording(&[clock(2, 2)]))
        .unwrap()
        .replace("\"vr_rate_hz\":60", "\"vr_rate_hz\":30");
    fs::write(session.join("synthetic-session-002.jsonl"), different).unwrap();
    fs::write(
        session.join("synthetic-session-003.jsonl"),
        b"must never be opened",
    )
    .unwrap();
    let mut reader = Reader::open(&session).expect("first header");
    let rows = reader.by_ref().collect::<Vec<_>>();
    assert_eq!(rows.len(), 3);
    assert!(matches!(&rows[0], Ok(record) if matches!(record.row, Row::Header(_))));
    assert!(matches!(&rows[1], Ok(record) if matches!(record.row, Row::Clock(_))));
    assert_eq!(rows[2], Err(ReadError::HeaderMismatch));
    assert_eq!(reader.stats().unjoined_segments, 2);
    assert_eq!(reader.stats().segments, 1);
    let error = ReadError::HeaderMismatch.to_string();
    assert!(!error.contains("synthetic-session"));
    assert!(!error.contains(".jsonl"));
    assert!(reader.next().is_none());
}

#[test]
fn motion_reader_header_identity_includes_unknown_fields_but_ignores_object_order() {
    let scratch = Scratch::new();
    let session = scratch.session();
    let mut header: serde_json::Value = serde_json::from_str(HEADER).unwrap();
    header["future"] = 1.into();
    // Deliberately retain the example's unsorted keys for the first segment.
    let first = format!(
        "{},\"future\":1}}\n{}",
        HEADER.trim_end().strip_suffix('}').unwrap(),
        clock(1, 1)
    );
    fs::write(session.join("synthetic-session-001.jsonl"), &first).unwrap();
    fs::write(
        session.join("synthetic-session-002.jsonl"),
        format!(
            "{}\n{}",
            serde_json::to_string(&header).unwrap(),
            clock(2, 2)
        ),
    )
    .unwrap();
    header["future"] = 2.into();
    fs::write(
        session.join("synthetic-session-003.jsonl"),
        format!("{}\n", serde_json::to_string(&header).unwrap()),
    )
    .unwrap();
    let mut reader = Reader::open(&session).unwrap();
    let rows = reader.by_ref().collect::<Vec<_>>();
    assert_eq!(rows.last(), Some(&Err(ReadError::HeaderMismatch)));
    assert_eq!(reader.stats().segments, 2);
    assert_eq!(reader.stats().unknown_fields, 2);
    assert_eq!(reader.stats().unjoined_segments, 1);
}

#[test]
fn motion_reader_bad_or_unsupported_later_headers_preserve_the_prefix_and_count_all_unjoined() {
    for bad_header in [
        "{}\n".to_owned(),
        "not json\n".to_owned(),
        HEADER.replace("\"version\":1", "\"version\":2"),
        HEADER.trim_end().to_owned(),
    ] {
        let scratch = Scratch::new();
        let session = scratch.session();
        fs::write(
            session.join("synthetic-session-001.jsonl"),
            recording(&[clock(1, 1)]),
        )
        .unwrap();
        fs::write(session.join("synthetic-session-002.jsonl"), bad_header).unwrap();
        fs::write(
            session.join("synthetic-session-003.jsonl"),
            b"must never open",
        )
        .unwrap();
        let mut reader = Reader::open(&session).unwrap();
        let rows = reader.by_ref().collect::<Vec<_>>();
        assert_eq!(rows.len(), 3);
        assert!(matches!(&rows[1], Ok(record) if matches!(record.row, Row::Clock(_))));
        assert_eq!(rows[2], Err(ReadError::HeaderMismatch));
        assert_eq!(reader.stats().unjoined_segments, 2);
        assert_eq!(reader.stats().segments, 1);
    }
}

#[test]
fn motion_reader_snapshot_ignores_later_appends_and_discards_its_partial_tail() {
    let scratch = Scratch::new();
    let path = scratch.0.join("growing.jsonl");
    fs::write(
        &path,
        recording(&[clock(1, 1), "{\"type\":\"clock\"".to_owned()]),
    )
    .unwrap();
    let mut reader = Reader::open(&path).expect("snapshot");
    let mut file = OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(b",\"t\":2,\"wall_ms\":2}\n").unwrap();
    file.write_all(clock(3, 3).as_bytes()).unwrap();
    file.write_all(
        b"{\"type\":\"footer\",\"t\":3,\"reason\":\"complete\",\"lines\":{},\"gap_items\":0}\n",
    )
    .unwrap();
    assert_eq!(clocks(&mut reader), [(1, 1)]);
    assert_eq!(reader.stats().malformed_lines, 1);
    assert_eq!(reader.stats().active_segments, 1);
}

#[test]
fn motion_reader_counts_only_uncompressed_segments_without_complete_footers_as_active() {
    let scratch = Scratch::new();
    for reason in ["complete", "duration", "stopped", "limit"] {
        let footer = format!(
            "{{\"type\":\"footer\",\"t\":1,\"reason\":\"{reason}\",\"lines\":{{}},\"gap_items\":0}}\n"
        );
        let bytes = recording(&[clock(1, 1), footer]);
        let plain = scratch.0.join(format!("{reason}.jsonl"));
        fs::write(&plain, &bytes).unwrap();
        let mut reader = Reader::open(&plain).unwrap();
        assert_eq!(clocks(&mut reader), [(1, 1)]);
        assert_eq!(reader.stats().active_segments, 0, "{reason}");
        assert_eq!(reader.stats().compressed_segments, 0);

        let compressed = scratch.0.join(format!("{reason}.data"));
        fs::write(&compressed, gzip(&bytes)).unwrap();
        let mut reader = Reader::open(&compressed).unwrap();
        assert_eq!(clocks(&mut reader), [(1, 1)]);
        assert_eq!(reader.stats().active_segments, 0, "gzip {reason}");
        assert_eq!(reader.stats().compressed_segments, 1);
    }
    for tail in ["", "{\"type\":\"footer\",\"t\":1,\"reason\":\"complete\""] {
        let path = scratch.0.join("unfinished.jsonl");
        fs::write(&path, recording(&[clock(1, 1), tail.to_owned()])).unwrap();
        let mut reader = Reader::open(&path).unwrap();
        assert_eq!(clocks(&mut reader), [(1, 1)]);
        assert_eq!(reader.stats().active_segments, 1);
        assert_eq!(reader.stats().compressed_segments, 0);
    }
}

#[test]
fn motion_reader_missing_corrupt_and_unsupported_headers_have_sanitized_errors() {
    let scratch = Scratch::new();
    let missing = scratch.0.join("private-coordinate-1.234567.jsonl");
    let error = Reader::open(&missing).err().expect("missing input");
    assert!(!error.to_string().contains("1.234567"));
    assert!(matches!(error, ReadError::Io(std::io::ErrorKind::NotFound)));
    for bytes in [
        b"".to_vec(),
        b"{}\n".to_vec(),
        HEADER.as_bytes()[..HEADER.len() - 1].to_vec(),
    ] {
        assert!(matches!(
            Reader::from_reader(Cursor::new(bytes)),
            Err(ReadError::MissingHeader)
        ));
    }
    assert!(matches!(
        Reader::from_reader(Cursor::new(
            HEADER
                .replace("\"version\":1", "\"version\":2")
                .into_bytes()
        )),
        Err(ReadError::UnsupportedVersion)
    ));
}

struct MillionClocks {
    header: Cursor<Vec<u8>>,
    row: Cursor<Vec<u8>>,
    next: u64,
}

impl Read for MillionClocks {
    fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        let read = self.header.read(output)?;
        if read > 0 {
            return Ok(read);
        }
        loop {
            let read = self.row.read(output)?;
            if read > 0 {
                return Ok(read);
            }
            if self.next == 1_000_000 {
                return Ok(0);
            }
            self.row = Cursor::new(clock(self.next * 1000, self.next).into_bytes());
            self.next += 1;
        }
    }
}

#[test]
fn motion_reader_streams_one_million_rows_with_only_the_ten_second_window_buffered() {
    let input = MillionClocks {
        header: Cursor::new(HEADER.as_bytes().to_vec()),
        row: Cursor::new(Vec::new()),
        next: 0,
    };
    let mut reader = Reader::from_reader(BufReader::new(input)).expect("header");
    let mut count = 0;
    let mut last = None;
    for result in reader.by_ref() {
        let record = result.expect("generated row");
        if let Row::Clock(clock) = record.row {
            assert!(last.is_none_or(|last| last <= clock.t));
            last = Some(clock.t);
            count += 1;
        }
    }
    assert_eq!(count, 1_000_000);
    assert_eq!(last, Some(999_999_000));
    assert!(reader.stats().max_buffered_rows <= 10_001);
    assert!(reader.stats().max_buffered_rows >= 10_000);
    assert_eq!(reader.stats().order_late, 0);
}
