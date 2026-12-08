use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use flate2::Compression;
use flate2::write::GzEncoder;
use openut_dongle::anonymize::anonymize_recording;
use openut_dongle::record::session::{
    Input, join_segments, open_recording, open_snapshot, segments,
};
use openut_dongle::record::{
    Device, EndReason, Header, Mode, Note, Record, RecordReader, RecordWriter,
};
use openut_dongle::replay::Replay;

fn header() -> Header {
    Header {
        tool: "openut synthetic".into(),
        mode: Mode::Record,
        started_wall_ms: 1_700_000_000_000,
        device: Device {
            vid: 1,
            pid: 2,
            interface: 0,
            usage_page: 1,
            usage: 2,
        },
        server_running_at_start: false,
        anonymized: true,
    }
}

fn tick(at: u64) -> Record {
    Record::Tick {
        mono_us: at,
        wall_ms: header().started_wall_ms + at as i64 / 1000,
    }
}

fn footer(at: u64, reason: EndReason) -> Record {
    Record::Footer {
        mono_us: at,
        wall_ms: Some(header().started_wall_ms + at as i64 / 1000),
        reports: 0,
        malformed: 0,
        estimated_lost: None,
        dropped_reports: Some(0),
        reason,
        time_reversed: 0,
    }
}

fn recording(h: &Header, rows: &[Record]) -> Vec<u8> {
    let mut out = RecordWriter::new(Vec::new(), h).unwrap();
    for row in rows {
        out.write_record(row).unwrap();
    }
    out.into_inner()
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

fn rows(input: impl BufRead) -> Vec<Record> {
    let mut reader = RecordReader::new(input).unwrap();
    let mut rows = Vec::new();
    while let Some(row) = reader.read_record().unwrap() {
        rows.push(row);
    }
    rows
}

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-session-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn session(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir(&path).unwrap();
        path
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn gap_counts_accept_all_twenty_digit_values_and_reject_other_shapes() {
    for text in [
        "0",
        "1",
        "00012",
        "18446744073709551615",
        "99999999999999999999",
    ] {
        let note: Note = serde_json::from_str(&format!("\"record_gap:{text}\"")).unwrap();
        assert_eq!(note, Note::RecordGap(text.parse().unwrap()));
        let encoded = serde_json::to_string(&note).unwrap();
        assert_eq!(serde_json::from_str::<Note>(&encoded).unwrap(), note);
    }
    for text in [
        "",
        "x",
        "-1",
        "+1",
        "1e2",
        "1.0",
        "１２",
        "100000000000000000000",
    ] {
        assert!(serde_json::from_str::<Note>(&format!("\"record_gap:{text}\"")).is_err());
    }
    assert!(serde_json::to_string(&Note::RecordGap(100_000_000_000_000_000_000)).is_err());
}

#[test]
fn export_preserves_only_valid_gaps_and_summary_sums_them_without_changing_replay() {
    let source = recording(
        &header(),
        &[
            tick(1),
            Record::Note {
                mono_us: 2,
                wall_ms: header().started_wall_ms,
                text: Note::RecordGap(99999999999999999999),
            },
            Record::Note {
                mono_us: 3,
                wall_ms: header().started_wall_ms,
                text: Note::RecordGap(2),
            },
            tick(4),
        ],
    );
    let mut input = source.clone();
    for text in [
        "record_gap:",
        "record_gap:x",
        "record_gap:100000000000000000000",
    ] {
        input.extend_from_slice(format!("{{\"type\":\"note\",\"mono_us\":5,\"wall_ms\":1700000000000,\"text\":\"{text}\"}}\n").as_bytes());
    }
    let exported = anonymize_recording(Cursor::new(input), None).unwrap();
    assert_eq!(
        rows(Cursor::new(exported.as_bytes())),
        rows(Cursor::new(source))
    );
    assert_eq!(exported.skipped_rows(), 3);
    let mut replay = Replay::new(Cursor::new(exported.as_bytes())).unwrap();
    while let Some(step) = replay.read_step().unwrap() {
        assert!(step.event.is_none());
    }
    assert_eq!(replay.stats().record_gap_items, 100000000000000000001);
    let mut summary = Vec::new();
    openut_dongle::summary::write_summary(Cursor::new(exported.as_bytes()), &mut summary, None)
        .unwrap();
    assert!(String::from_utf8(summary).unwrap().contains(
        "記録に入らなかった項目〔書き込みの遅れ、保存先の上限〕: 100000000000000000001 件"
    ));
}

#[test]
fn segment_selection_is_numeric_and_prefers_gzip_without_accepting_other_names() {
    let entries = [
        "s-1001.jsonl",
        "s-003.jsonl",
        "s-3.jsonl.gz",
        "s-012.jsonl",
        "s-4.jsonl.gz.partial",
        "other-004.jsonl",
        "s-x.jsonl",
        "s-+2.jsonl",
        "s-.jsonl",
    ];
    let picked = segments("s", entries.map(PathBuf::from));
    assert_eq!(
        picked.iter().map(|part| part.number).collect::<Vec<_>>(),
        [3, 12, 1001]
    );
    assert!(picked[0].compressed);
    assert_eq!(picked[0].path, Path::new("s-3.jsonl.gz"));
}

#[test]
fn joined_subset_preserves_order_and_one_header_and_only_the_last_complete_footer() {
    for ending in [Some(EndReason::Complete), Some(EndReason::Duration), None] {
        let mut sources = BTreeMap::new();
        sources.insert(
            PathBuf::from("s-003.jsonl"),
            recording(&header(), &[tick(30), footer(30, EndReason::Duration)]),
        );
        let mut last = recording(&header(), &[tick(70)]);
        if let Some(reason) = ending {
            last.extend_from_slice(
                recording(&header(), &[footer(70, reason)])
                    .split(|b| *b == b'\n')
                    .nth(1)
                    .unwrap(),
            );
            last.push(b'\n');
        } else {
            last.extend_from_slice(b"{\"type\":\"tick\",\"mono_us\":99}");
        }
        sources.insert(PathBuf::from("s-007.jsonl"), last);
        let picked = segments("s", sources.keys().cloned());
        let mut joined = join_segments(picked, |part| {
            Ok(Box::new(Cursor::new(sources[&part.path].clone())) as Input)
        });
        let mut bytes = Vec::new();
        joined.read_to_end(&mut bytes).unwrap();
        assert_eq!(
            String::from_utf8(bytes.clone())
                .unwrap()
                .matches("\"type\":\"header\"")
                .count(),
            1
        );
        let mut expected = vec![tick(30), tick(70)];
        if ending == Some(EndReason::Complete) {
            expected.push(footer(70, EndReason::Complete));
        }
        assert_eq!(rows(Cursor::new(&bytes)), expected);
        let exported = anonymize_recording(Cursor::new(&bytes), None).unwrap();
        assert_eq!(rows(Cursor::new(exported.as_bytes())), expected);
        let mut replay = Replay::new(Cursor::new(bytes)).unwrap();
        let mut times = Vec::new();
        while let Some(step) = replay.read_step().unwrap() {
            times.push(step.mono_us);
        }
        assert_eq!(
            times,
            if ending == Some(EndReason::Complete) {
                vec![30, 70, 70]
            } else {
                vec![30, 70]
            }
        );
    }
}

#[test]
fn a_mismatched_header_stops_before_that_segment_without_leaking_its_name() {
    let first = recording(&header(), &[tick(1), footer(1, EndReason::Duration)]);
    let mut other_header = header();
    other_header.started_wall_ms += 1;
    let other = recording(&other_header, &[tick(2)]);
    let names = [
        PathBuf::from("s-001.jsonl"),
        PathBuf::from("s-002.jsonl"),
        PathBuf::from("s-003.jsonl"),
    ];
    let mut opened = Vec::new();
    let mut reader = join_segments(segments("s", names), |part| {
        opened.push(part.number);
        Ok(Box::new(Cursor::new(if part.number == 1 {
            first.clone()
        } else {
            other.clone()
        })) as Input)
    });
    let mut bytes = Vec::new();
    let error = reader.read_to_end(&mut bytes).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(!error.to_string().contains("s-002"));
    assert_eq!(rows(Cursor::new(&bytes)), [tick(1)]);
    assert_eq!(reader.read(&mut [0; 1]).unwrap(), 0);
    drop(reader);
    assert_eq!(opened, [1, 2]);
}

#[test]
fn snapshot_is_fixed_at_open_and_join_discards_the_incomplete_final_line() {
    let temp = Temp::new();
    let session = temp.session("20260101-000000");
    let path = session.join("20260101-000000-001.jsonl");
    let mut bytes = recording(&header(), &[tick(1)]);
    bytes.extend_from_slice(b"{\"type\":\"tick\",\"mono_us\":2,\"wall_ms\":1700000000000}");
    fs::write(&path, bytes).unwrap();
    let mut reader = open_recording(&session).unwrap();
    let mut header_line = String::new();
    reader.read_line(&mut header_line).unwrap();
    let mut writer = OpenOptions::new().append(true).open(&path).unwrap();
    writer
        .write_all(b"\n{\"type\":\"tick\",\"mono_us\":3,\"wall_ms\":1700000000000}\n")
        .unwrap();
    writer.flush().unwrap();
    let mut remaining = Vec::new();
    reader.read_to_end(&mut remaining).unwrap();
    assert_eq!(
        rows(Cursor::new([header_line.into_bytes(), remaining].concat())),
        [tick(1)]
    );
}

#[test]
fn gzip_magic_and_a_compression_race_preserve_the_recorded_rows() {
    let temp = Temp::new();
    let raw = recording(&header(), &[tick(1), footer(1, EndReason::Complete)]);
    let opaque = temp.0.join("record.bin");
    fs::write(&opaque, gzip(&raw)).unwrap();
    assert_eq!(
        rows(open_recording(&opaque).unwrap()),
        rows(Cursor::new(&raw))
    );
    let fake_suffix = temp.0.join("plain.jsonl.gz");
    fs::write(&fake_suffix, &raw).unwrap();
    assert_eq!(
        rows(open_recording(&fake_suffix).unwrap()),
        rows(Cursor::new(&raw))
    );
    let session = temp.session("20260101-000000");
    let plain = session.join("20260101-000000-001.jsonl");
    fs::write(&plain, &raw).unwrap();
    let picked = openut_dongle::record::session::list_segments(&session).unwrap();
    fs::write(plain.with_extension("jsonl.gz"), gzip(&raw)).unwrap();
    fs::remove_file(&plain).unwrap();
    let joined = join_segments(picked, |part| open_snapshot(&part.path));
    assert_eq!(rows(joined), rows(Cursor::new(raw)));
}

#[test]
fn segment_reader_opens_and_reads_only_as_far_as_the_caller_requests() {
    struct Slow {
        source: Cursor<Vec<u8>>,
        read: Arc<AtomicUsize>,
    }
    impl Read for Slow {
        fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
            let limit = output.len().min(3);
            let n = self.source.read(&mut output[..limit])?;
            self.read.fetch_add(n, Ordering::Relaxed);
            Ok(n)
        }
    }
    let source = recording(&header(), &(0..10000).map(tick).collect::<Vec<_>>());
    let total = source.len();
    let consumed = Arc::new(AtomicUsize::new(0));
    let opened = Arc::new(AtomicUsize::new(0));
    let mut reader = join_segments(
        segments(
            "s",
            [PathBuf::from("s-001.jsonl"), PathBuf::from("s-002.jsonl")],
        ),
        {
            let opened = Arc::clone(&opened);
            let consumed = Arc::clone(&consumed);
            move |_| {
                opened.fetch_add(1, Ordering::Relaxed);
                Ok(Box::new(BufReader::with_capacity(
                    3,
                    Slow {
                        source: Cursor::new(source.clone()),
                        read: Arc::clone(&consumed),
                    },
                )) as Input)
            }
        },
    );
    assert_eq!(opened.load(Ordering::Relaxed), 0);
    let mut first = Vec::new();
    reader.read_until(b'\n', &mut first).unwrap();
    assert_eq!(opened.load(Ordering::Relaxed), 1);
    assert!(consumed.load(Ordering::Relaxed) < total / 100);
    assert!(first.ends_with(b"\n"));
}
