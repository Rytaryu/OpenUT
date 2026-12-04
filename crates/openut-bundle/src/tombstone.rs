//! Bounded, streaming readers for the documented Android tombstone text.

use std::collections::BTreeMap;
use std::io::{self, BufRead};

use crate::{MAX_LINE_BYTES, TimeConfig, TimeParser, Timestamp};

const MINUTE_US: i64 = 60_000_000;
const DAY_US: i64 = 86_400_000_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Precision {
    Minute,
    Millisecond,
}

impl Precision {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Minute => "minute",
            Self::Millisecond => "ms",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    FileList,
    LogTail,
}

impl Source {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FileList => "filelist",
            Self::LogTail => "log_tail",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CrashRecord {
    pub at: Timestamp,
    pub precision: Precision,
    pub source: Source,
    pub thread: String,
    pub signal: Option<String>,
    pub loss: Option<u64>,
    pub time_mismatch: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Tombstones {
    pub found: bool,
    pub records: usize,
    pub used: usize,
    pub other_process: usize,
    pub unreadable: usize,
    pub crashes: Vec<CrashRecord>,
}

impl Tombstones {
    pub fn missing() -> Self {
        Self::default()
    }

    pub fn empty() -> Self {
        Self {
            found: true,
            ..Self::default()
        }
    }

    pub fn add_unreadable(&mut self) {
        self.records = self.records.saturating_add(1);
        self.unreadable = self.unreadable.saturating_add(1);
    }

    /// `name` is only used to join filelist metadata, and is never retained.
    pub fn add_record(
        &mut self,
        name: &str,
        reader: impl BufRead,
        filelist: &FileList,
        time: TimeConfig,
        process: &str,
    ) {
        if !is_record_name(name) {
            return;
        }
        self.records = self.records.saturating_add(1);
        match read_record(reader, filelist.times.get(name), time, process) {
            Ok(Record::Crash(record)) => {
                self.used = self.used.saturating_add(1);
                self.crashes.push(record);
                self.crashes.sort_by_key(|record| record.at);
            }
            Ok(Record::OtherProcess) => {
                self.other_process = self.other_process.saturating_add(1);
            }
            Err(_) => self.unreadable = self.unreadable.saturating_add(1),
        }
    }
}

/// Only the one hundred documented two-digit record names are admitted.
pub fn is_record_name(name: &str) -> bool {
    name.len() == 12
        && name.starts_with("tombstone_")
        && name.as_bytes()[10..].iter().all(u8::is_ascii_digit)
}

#[derive(Clone, Debug, Default)]
pub struct FileList {
    times: BTreeMap<String, (Timestamp, i32)>,
}

impl FileList {
    pub fn read(mut reader: impl BufRead, time: TimeConfig) -> io::Result<Self> {
        let mut result = Self::default();
        let mut bytes = Vec::new();
        while line(&mut reader, &mut bytes)? {
            let Ok(text) = std::str::from_utf8(&bytes) else {
                continue;
            };
            let fields: Vec<_> = text.split_whitespace().collect();
            if fields.len() != 8 || !fields[0].starts_with('-') || !is_record_name(fields[7]) {
                continue;
            }
            if let Some(value) = listed_time(fields[5], fields[6], time) {
                // A directory listing normally has one line per name. Keep the
                // first usable entry if a damaged listing repeats the name.
                result.times.entry(fields[7].to_owned()).or_insert(value);
            }
        }
        Ok(result)
    }
}

fn listed_time(date: &str, clock: &str, time: TimeConfig) -> Option<(Timestamp, i32)> {
    let bytes = date.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || clock.len() != 5
        || clock.as_bytes()[2] != b':'
    {
        return None;
    }
    let year: i32 = date.get(..4)?.parse().ok()?;
    if year < 2020 {
        return None;
    }
    let midnight = TimeParser::new(time)
        .parse(&format!("{} 00:00:00", time.date))
        .ok()?;
    let at = TimeParser::new(time)
        .parse(&format!("{date} {clock}:00"))
        .ok()?;
    if i128::from(at.micros) >= i128::from(midnight.micros) + 2 * i128::from(DAY_US) {
        return None;
    }
    Some((at, year))
}

enum Record {
    Crash(CrashRecord),
    OtherProcess,
}

fn read_record(
    mut reader: impl BufRead,
    listed: Option<&(Timestamp, i32)>,
    time: TimeConfig,
    process: &str,
) -> io::Result<Record> {
    let mut bytes = Vec::new();
    let mut number = 0_u64;
    let mut header = None;
    let mut signal = None;
    let mut in_tail = false;
    let mut latest = None;
    while line(&mut reader, &mut bytes)? {
        number = number.saturating_add(1);
        let text = std::str::from_utf8(&bytes).map_err(|_| invalid())?;
        match number {
            5 => header = Some(process_header(text).ok_or_else(invalid)?),
            6 => signal = signal_name(text),
            _ => {}
        }
        if text.starts_with("--------- tail end of log") {
            in_tail = true;
            continue;
        }
        if in_tail && let Some(at) = tail_time(text, listed.map(|(_, year)| *year), time) {
            latest = Some(latest.map_or(at, |previous: Timestamp| previous.max(at)));
        }
    }
    let (thread, executable) = header.ok_or_else(invalid)?;
    if executable.rsplit('/').next() != Some(process) {
        return Ok(Record::OtherProcess);
    }
    let (at, precision, source) = match (listed, latest) {
        (Some((at, _)), _) => (*at, Precision::Minute, Source::FileList),
        (None, Some(at)) => (at, Precision::Millisecond, Source::LogTail),
        _ => return Err(invalid()),
    };
    let time_mismatch = listed.zip(latest).is_some_and(|((listed, _), tail)| {
        let tail = i128::from(tail.micros);
        let start = i128::from(listed.micros);
        tail < start - i128::from(MINUTE_US) || tail >= start + 2 * i128::from(MINUTE_US)
    });
    Ok(Record::Crash(CrashRecord {
        at,
        precision,
        source,
        thread,
        signal,
        loss: None,
        time_mismatch,
    }))
}

fn process_header(text: &str) -> Option<(String, String)> {
    let (pid, remainder) = text.strip_prefix("pid: ")?.split_once(", tid: ")?;
    let (tid, remainder) = remainder.split_once(", name: ")?;
    if !decimal(pid) || !decimal(tid) {
        return None;
    }
    let (thread, executable) = remainder.split_once(">>>")?;
    let executable = executable.trim().strip_suffix("<<<")?.trim();
    let thread = thread.trim();
    if !token(thread, 64) || executable.is_empty() || executable.chars().any(char::is_whitespace) {
        return None;
    }
    Some((thread.to_owned(), executable.to_owned()))
}

fn decimal(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

fn token(text: &str, maximum: usize) -> bool {
    !text.is_empty()
        && text.len() <= maximum
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

fn signal_name(text: &str) -> Option<String> {
    let (number, tail) = text.strip_prefix("signal ")?.split_once(" (")?;
    if !decimal(number) {
        return None;
    }
    let (name, _) = tail.split_once(')')?;
    (name.starts_with("SIG") && token(name, 32)).then(|| name.to_owned())
}

fn tail_time(text: &str, year: Option<i32>, time: TimeConfig) -> Option<Timestamp> {
    // Read only the timestamp prefix; never retain or inspect pose/log content.
    let prefix = text.get(..18)?;
    if text
        .as_bytes()
        .get(18)
        .is_some_and(|byte| !byte.is_ascii_whitespace())
    {
        return None;
    }
    match year {
        Some(year) => TimeParser::new(time)
            .parse(&format!("{year:04}-{prefix}"))
            .ok(),
        None => TimeParser::new(time).parse(prefix).ok(),
    }
}

fn invalid() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}

fn line(reader: &mut impl BufRead, bytes: &mut Vec<u8>) -> io::Result<bool> {
    bytes.clear();
    loop {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            return Ok(!bytes.is_empty());
        }
        let end = chunk.iter().position(|byte| *byte == b'\n');
        let length = end.unwrap_or(chunk.len());
        if length > MAX_LINE_BYTES.saturating_sub(bytes.len()) {
            return Err(invalid());
        }
        bytes.extend_from_slice(&chunk[..length]);
        reader.consume(length + usize::from(end.is_some()));
        if end.is_some() {
            if bytes.last() == Some(&b'\r') {
                bytes.pop();
            }
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::Date;

    fn time() -> TimeConfig {
        TimeConfig {
            date: Date::new(2026, 12, 3).unwrap(),
            utc_offset_minutes: 540,
        }
    }

    fn at(text: &str) -> Timestamp {
        TimeParser::new(time()).parse(text).unwrap()
    }

    fn listing(text: &str) -> FileList {
        FileList::read(Cursor::new(text), time()).unwrap()
    }

    fn metadata(name: &str, date: &str, clock: &str) -> String {
        format!("-rw------- 1 system system 1200000 {date} {clock} {name}\n")
    }

    fn record(process: &str, tail: &str) -> String {
        format!(
            "*** synthetic-private-header\nBuild fingerprint: 'synthetic-private-build'\nRevision: '0'\nABI: 'arm64'\npid: 481, tid: 743, name: SLAM_LocalMap  >>> /system/vendor/bin/{process} <<<\nsignal 11 (SIGSEGV), code 1 (SEGV_MAPERR), fault addr 0x1960\nbacktrace: synthetic-private-stack\n--------- tail end of log system\n{tail}\n"
        )
    }

    fn read(text: impl AsRef<[u8]>, filelist: &FileList, time: TimeConfig) -> Tombstones {
        let mut result = Tombstones::empty();
        result.add_record("tombstone_00", Cursor::new(text), filelist, time, "horusd");
        result
    }

    #[test]
    fn filelist_only_accepts_documented_regular_record_names_and_dates() {
        let text = [
            "total 12\n".to_owned(),
            "drwxrwx--x 6 system system 4096 2026-12-03 03:04 .\n".to_owned(),
            metadata("logcat.txt.6", "2026-12-03", "03:04"),
            metadata("tombstone_0", "2026-12-03", "03:04"),
            metadata("tombstone_000", "2026-12-03", "03:04"),
            metadata("tombstone_0a", "2026-12-03", "03:04"),
            metadata("tombstone_00", "2026-12-03", "01:52"),
            metadata("tombstone_01", "1970-01-01", "01:52"),
            metadata("tombstone_02", "2026-12-05", "01:52"),
            metadata("tombstone_03", "2026-12-04", "23:59"),
            metadata("tombstone_04", "2026-02-30", "01:52"),
            metadata("tombstone_05", "2026-12-03", "25:00"),
            metadata("tombstone_06", "2026-12-03", "01:52:00"),
        ]
        .concat();
        let list = listing(&text);
        assert_eq!(list.times.len(), 2);
        assert_eq!(list.times["tombstone_00"].0, at("2026-12-03 01:52:00"));
        assert!(list.times.contains_key("tombstone_03"));
        assert!(is_record_name("tombstone_99"));
        assert!(!is_record_name("../tombstone_00"));
    }

    #[test]
    fn invalid_utf8_listing_line_does_not_discard_other_records_metadata() {
        let mut text = metadata("tombstone_00", "2026-12-03", "01:52").into_bytes();
        text.extend_from_slice(b"-rw------- 1 system system 1 2026-12-03 01:53 \xff\n");
        text.extend_from_slice(metadata("tombstone_01", "2026-12-03", "01:54").as_bytes());
        let list = FileList::read(Cursor::new(text), time()).unwrap();
        let mut result = Tombstones::empty();
        for name in ["tombstone_00", "tombstone_01"] {
            result.add_record(
                name,
                Cursor::new(record("horusd", "12-03 01:51:30.000")),
                &list,
                time(),
                "horusd",
            );
        }
        assert_eq!(list.times.len(), 2);
        assert_eq!(result.crashes.len(), 2);
        assert_eq!(result.crashes[0].at, at("2026-12-03 01:52:00"));
        assert_eq!(result.crashes[1].at, at("2026-12-03 01:54:00"));
        for crash in result.crashes {
            assert_eq!(crash.precision, Precision::Minute);
            assert_eq!(crash.source, Source::FileList);
        }
    }

    #[test]
    fn filelist_wins_and_mismatch_uses_the_documented_half_open_interval() {
        let list = listing(&metadata("tombstone_00", "2026-12-03", "01:52"));
        for (tail, mismatch) in [
            ("12-03 01:50:59.999 synthetic-private-pose", true),
            ("12-03 01:51:00.000 synthetic-private-pose", false),
            ("12-03 01:53:59.999 synthetic-private-pose", false),
            ("12-03 01:54:00.000 synthetic-private-pose", true),
        ] {
            let result = read(record("horusd", tail), &list, time());
            assert_eq!((result.records, result.used, result.unreadable), (1, 1, 0));
            let crash = &result.crashes[0];
            assert_eq!(crash.at, at("2026-12-03 01:52:00"));
            assert_eq!(crash.precision, Precision::Minute);
            assert_eq!(crash.source, Source::FileList);
            assert_eq!(crash.thread, "SLAM_LocalMap");
            assert_eq!(crash.signal.as_deref(), Some("SIGSEGV"));
            assert_eq!(crash.loss, None);
            assert_eq!(crash.time_mismatch, mismatch, "{tail}");
            let public = format!("{crash:?}");
            for secret in ["synthetic-private", "pid", "tid", "0x1960", "horusd"] {
                assert!(!public.contains(secret));
            }
        }
    }

    #[test]
    fn tail_fallback_takes_maximum_across_sections_not_last_line() {
        let tail = "12-02 22:38:36.411 synthetic-private-1\n12-02 22:38:35.100 synthetic-private-2\n--------- tail end of log main\n12-02 22:38:36.410 synthetic-private-3\n12-02 22:38:36.412suffix";
        let result = read(record("horusd", tail), &FileList::default(), time());
        let crash = &result.crashes[0];
        assert_eq!(crash.at, at("2026-12-02 22:38:36.411"));
        assert_eq!(crash.precision.as_str(), "ms");
        assert_eq!(crash.source.as_str(), "log_tail");
        assert!(!crash.time_mismatch);
    }

    #[test]
    fn invalid_filelist_rows_fall_back_to_tail_and_extraction_year() {
        for (date, clock) in [
            ("1970-01-01", "01:52"),
            ("2026-12-05", "01:52"),
            ("not-a-date", "01:52"),
            ("2026-12-03", "99:99"),
        ] {
            let list = listing(&metadata("tombstone_00", date, clock));
            let result = read(record("horusd", "12-02 22:38:36.411"), &list, time());
            assert_eq!(result.crashes[0].at, at("2026-12-02 22:38:36.411"));
            assert_eq!(result.crashes[0].source, Source::LogTail);
        }
    }

    #[test]
    fn year_rollover_uses_extraction_date_only_without_usable_filelist() {
        let config = TimeConfig {
            date: Date::new(2027, 1, 2).unwrap(),
            ..time()
        };
        let result = read(
            record("horusd", "12-31 23:59:50.000"),
            &FileList::default(),
            config,
        );
        assert_eq!(result.crashes[0].at, at("2026-12-31 23:59:50.000"));
        let list = FileList::read(
            Cursor::new(metadata("tombstone_00", "2026-01-01", "12:00")),
            config,
        )
        .unwrap();
        let result = read(record("horusd", "01-01 12:00:30.000"), &list, config);
        assert_eq!(result.crashes[0].at, at("2026-01-01 12:00:00"));
        assert!(!result.crashes[0].time_mismatch);
    }

    #[test]
    fn process_filter_and_malformed_records_have_separate_counts() {
        let list = listing(&metadata("tombstone_00", "2026-12-03", "01:52"));
        let mut result = Tombstones::empty();
        result.add_record(
            "tombstone_00",
            Cursor::new(record("other_horusd", "12-03 01:52:30.000")),
            &list,
            time(),
            "horusd",
        );
        result.add_record("tombstone_01", Cursor::new(""), &list, time(), "horusd");
        result.add_record(
            "tombstone_02",
            Cursor::new(record("horusd", "no timestamp")),
            &list,
            time(),
            "horusd",
        );
        result.add_unreadable();
        result.add_record("other", Cursor::new(""), &list, time(), "horusd");
        assert_eq!(result.records, 4);
        assert_eq!(result.other_process, 1);
        assert_eq!(result.unreadable, 3);
        assert_eq!(result.used, 0);
        assert!(result.crashes.is_empty());
    }

    #[test]
    fn invalid_utf8_or_overlong_data_cannot_use_a_filelist_timestamp() {
        let list = listing(&metadata("tombstone_00", "2026-12-03", "01:52"));
        let mut invalid_utf8 = record("horusd", "12-03 01:52:30.000").into_bytes();
        invalid_utf8.extend_from_slice(b"\xff\n");
        let overlong = record("horusd", &"x".repeat(MAX_LINE_BYTES + 1));
        for bytes in [invalid_utf8, overlong.into_bytes()] {
            let result = read(bytes, &list, time());
            assert_eq!((result.records, result.unreadable, result.used), (1, 1, 0));
        }
        assert!(
            FileList::read(Cursor::new(b"\xff\n"), time())
                .unwrap()
                .times
                .is_empty()
        );
        assert!(FileList::read(Cursor::new("x".repeat(MAX_LINE_BYTES + 1)), time()).is_err());
    }

    #[test]
    fn only_tail_timestamp_prefixes_and_safe_header_tokens_are_retained() {
        let list = listing(&metadata("tombstone_00", "2026-12-03", "01:52"));
        let broken = record("horusd", "12-03 01:52:30.000")
            .replace("name: SLAM_LocalMap", "name: /synthetic-private");
        let result = read(broken, &list, time());
        assert_eq!(result.unreadable, 1);
        let no_signal = record("horusd", "12-03 01:52:30.000")
            .replace("signal 11 (SIGSEGV)", "signal 11 (synthetic/private)");
        let result = read(no_signal, &list, time());
        assert_eq!(result.crashes[0].signal, None);
        assert_eq!(result.crashes[0].thread, "SLAM_LocalMap");
    }

    #[test]
    fn records_sort_by_time_instead_of_record_number() {
        let mut result = Tombstones::empty();
        for (name, tail) in [
            ("tombstone_00", "12-03 01:55:01.000"),
            ("tombstone_99", "12-03 01:52:00.000"),
            ("tombstone_01", "12-03 01:54:00.000"),
        ] {
            result.add_record(
                name,
                Cursor::new(record("horusd", tail)),
                &FileList::default(),
                time(),
                "horusd",
            );
        }
        assert_eq!(result.crashes.len(), 3);
        assert!(
            result
                .crashes
                .windows(2)
                .all(|pair| pair[0].at <= pair[1].at)
        );
        assert_eq!((result.records, result.used), (3, 3));
    }
}
