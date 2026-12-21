//! Streaming snapshots, session joining, and bounded timestamp ordering.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};

use super::row::{ParseError, parse_line};
use super::{FooterReason, GapReason, GapSource, Row, Space};

const REORDER_US: u64 = 10_000_000;
type Input = Box<dyn BufRead>;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReadStats {
    pub malformed_lines: u64,
    pub unknown_types: u64,
    pub unknown_fields: u64,
    pub order_late: u64,
    pub unjoined_segments: u64,
    pub unknown_transform_poses: u64,
    pub segments: u64,
    pub compressed_segments: u64,
    pub active_segments: u64,
    pub max_buffered_rows: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub row: Row,
    /// Only poses carry the transform preceding them in emitted order.
    pub space: Option<Arc<Space>>,
    /// A space on the first physical line after a segment header is a snapshot.
    pub space_snapshot: bool,
}

/// Errors intentionally retain neither paths nor input values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadError {
    Io(io::ErrorKind),
    MissingHeader,
    UnsupportedVersion,
    HeaderMismatch,
    InvalidInput,
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(kind) => write!(f, "動きの記録を読めませんでした（{kind:?}）。"),
            Self::MissingHeader => f.write_str("動きの記録の見出しを読めませんでした。"),
            Self::UnsupportedVersion => {
                f.write_str("この動きの記録のバージョンには対応していません。")
            }
            Self::HeaderMismatch => {
                f.write_str("セグメントの見出しが異なるため、以降の記録を結合しませんでした。")
            }
            Self::InvalidInput => f.write_str("動きの記録が見つかりませんでした。"),
        }
    }
}

impl std::error::Error for ReadError {}

impl From<io::Error> for ReadError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}

pub struct Reader {
    input: Option<Input>,
    pending: std::vec::IntoIter<PathBuf>,
    header: serde_json::Value,
    first: Option<Record>,
    buffer: BTreeMap<(u64, u64), Record>,
    line: Vec<u8>,
    ordinal: u64,
    max_seen: Option<u64>,
    last_emitted: Option<u64>,
    space: Option<Arc<Space>>,
    finished: bool,
    pending_error: Option<ReadError>,
    segment_active: bool,
    segment_start: bool,
    stats: ReadStats,
}

impl Reader {
    pub fn open(path: &Path) -> Result<Self, ReadError> {
        let metadata = path.metadata()?;
        let selected = if metadata.is_dir() {
            openut_dongle::record::session::list_segments(path)?
                .into_iter()
                .map(|segment| segment.path)
                .collect::<Vec<_>>()
        } else if metadata.is_file() {
            vec![path.to_owned()]
        } else {
            return Err(ReadError::InvalidInput);
        };
        if selected.is_empty() {
            return Err(ReadError::InvalidInput);
        }
        let mut pending = selected.into_iter();
        let first_path = pending.next().ok_or(ReadError::InvalidInput)?;
        let (input, compressed) = open_snapshot(&first_path)?;
        Self::new(input, pending, compressed)
    }

    pub fn from_reader(input: impl BufRead + 'static) -> Result<Self, ReadError> {
        Self::new(Box::new(input), Vec::new().into_iter(), false)
    }

    fn new(
        mut input: Input,
        pending: std::vec::IntoIter<PathBuf>,
        compressed: bool,
    ) -> Result<Self, ReadError> {
        let mut line = Vec::new();
        read_header_line(&mut input, &mut line)?;
        let parsed = parse_line(&line).map_err(header_error)?;
        let Some(row @ Row::Header(_)) = parsed.row else {
            return Err(ReadError::MissingHeader);
        };
        let header = serde_json::from_slice(&line).map_err(|_| ReadError::MissingHeader)?;
        Ok(Self {
            input: Some(input),
            pending,
            header,
            first: Some(Record {
                row,
                space: None,
                space_snapshot: false,
            }),
            buffer: BTreeMap::new(),
            line,
            ordinal: 0,
            max_seen: None,
            last_emitted: None,
            space: None,
            finished: false,
            pending_error: None,
            segment_active: !compressed,
            segment_start: true,
            stats: ReadStats {
                unknown_fields: parsed.unknown_fields,
                segments: 1,
                compressed_segments: u64::from(compressed),
                active_segments: u64::from(!compressed),
                ..ReadStats::default()
            },
        })
    }

    pub fn stats(&self) -> &ReadStats {
        &self.stats
    }

    fn open_next(&mut self) -> Result<bool, ReadError> {
        let Some(path) = self.pending.next() else {
            return Ok(false);
        };
        self.stats.unjoined_segments = 1 + self.pending.len() as u64;
        let (mut input, compressed) = open_snapshot(&path)?;
        read_header_line(&mut input, &mut self.line).map_err(|error| match error {
            ReadError::Io(_) => error,
            _ => ReadError::HeaderMismatch,
        })?;
        let parsed = parse_line(&self.line).map_err(|_| ReadError::HeaderMismatch)?;
        if !matches!(parsed.row, Some(Row::Header(_))) {
            return Err(ReadError::HeaderMismatch);
        }
        let header: serde_json::Value =
            serde_json::from_slice(&self.line).map_err(|_| ReadError::HeaderMismatch)?;
        if header != self.header {
            return Err(ReadError::HeaderMismatch);
        }
        self.stats.unknown_fields += parsed.unknown_fields;
        self.stats.segments += 1;
        self.stats.compressed_segments += u64::from(compressed);
        self.stats.active_segments += u64::from(!compressed);
        self.stats.unjoined_segments = 0;
        self.segment_active = !compressed;
        self.segment_start = true;
        self.input = Some(input);
        Ok(true)
    }

    fn read_next_row(&mut self) -> Result<Option<Record>, ReadError> {
        loop {
            if self.input.is_none() && !self.open_next()? {
                return Ok(None);
            }
            self.line.clear();
            // An input is either already present or opened immediately above.
            let count = self
                .input
                .as_mut()
                .ok_or(ReadError::InvalidInput)?
                .read_until(b'\n', &mut self.line)?;
            if count == 0 {
                self.input = None;
                continue;
            }
            let segment_start = std::mem::take(&mut self.segment_start);
            if !self.line.ends_with(b"\n") {
                self.stats.malformed_lines += 1;
                self.input = None;
                continue;
            }
            let parsed = match parse_line(&self.line) {
                Ok(parsed) => parsed,
                Err(ParseError::Malformed) => {
                    self.stats.malformed_lines += 1;
                    continue;
                }
                Err(ParseError::UnsupportedVersion) => return Err(ReadError::UnsupportedVersion),
            };
            self.stats.unknown_fields += parsed.unknown_fields;
            let Some(row) = parsed.row else {
                self.stats.unknown_types += 1;
                continue;
            };
            match row {
                Row::Header(_) => {
                    self.stats.malformed_lines += 1;
                    continue;
                }
                Row::Footer(ref footer) => {
                    if self.segment_active {
                        self.stats.active_segments -= 1;
                        self.segment_active = false;
                    }
                    self.input = None;
                    if footer.reason == FooterReason::Duration {
                        continue;
                    }
                }
                _ => {}
            }
            let space_snapshot = segment_start && matches!(row, Row::Space(_));
            return Ok(Some(Record {
                row,
                space: None,
                space_snapshot,
            }));
        }
    }

    fn emit(&mut self, t: u64, mut record: Record) -> Record {
        self.last_emitted = Some(t);
        match &record.row {
            Row::Space(space) => self.space = Some(Arc::new(space.clone())),
            Row::Gap(gap)
                if gap.reason == GapReason::Queue
                    && gap.src == Some(GapSource::Main)
                    && gap.space_lost == Some(true) =>
            {
                self.space = None;
            }
            _ => {}
        }
        record.space = if matches!(record.row, Row::Pose(_)) {
            if self.space.is_none() {
                self.stats.unknown_transform_poses += 1;
            }
            self.space.clone()
        } else {
            None
        };
        record
    }
}

impl Iterator for Reader {
    type Item = Result<Record, ReadError>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(first) = self.first.take() {
            return Some(Ok(first));
        }
        loop {
            let ready = self.buffer.first_key_value().is_some_and(|(&(t, _), _)| {
                self.finished
                    || self
                        .max_seen
                        .and_then(|max| max.checked_sub(REORDER_US))
                        .is_some_and(|threshold| t <= threshold)
            });
            if ready && let Some(((t, _), record)) = self.buffer.pop_first() {
                return Some(Ok(self.emit(t, record)));
            }
            if self.finished {
                return self.pending_error.take().map(Err);
            }
            match self.read_next_row() {
                Ok(Some(record)) => {
                    let Some(t) = record.row.t() else {
                        continue;
                    };
                    if self.last_emitted.is_some_and(|last| t < last) {
                        self.stats.order_late += 1;
                        continue;
                    }
                    self.max_seen = Some(self.max_seen.map_or(t, |max| max.max(t)));
                    self.buffer.insert((t, self.ordinal), record);
                    self.ordinal += 1;
                    self.stats.max_buffered_rows =
                        self.stats.max_buffered_rows.max(self.buffer.len());
                }
                Ok(None) => self.finished = true,
                Err(error) => {
                    self.finished = true;
                    self.pending_error = Some(error);
                }
            }
        }
    }
}

fn read_header_line(input: &mut Input, line: &mut Vec<u8>) -> Result<(), ReadError> {
    line.clear();
    if input.read_until(b'\n', line)? == 0 || !line.ends_with(b"\n") {
        return Err(ReadError::MissingHeader);
    }
    Ok(())
}

fn header_error(error: ParseError) -> ReadError {
    match error {
        ParseError::Malformed => ReadError::MissingHeader,
        ParseError::UnsupportedVersion => ReadError::UnsupportedVersion,
    }
}

fn open_snapshot(path: &Path) -> Result<(Input, bool), ReadError> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                && path
                    .file_name()
                    .is_some_and(|name| name.as_encoded_bytes().ends_with(b".jsonl")) =>
        {
            let mut replacement = path.as_os_str().to_owned();
            replacement.push(".gz");
            File::open(PathBuf::from(replacement))?
        }
        Err(error) => return Err(error.into()),
    };
    let length = file.metadata()?.len();
    let mut snapshot = file.take(length);
    let mut prefix = [0; 2];
    let mut count = 0;
    while count < prefix.len() {
        match snapshot.read(&mut prefix[count..]) {
            Ok(0) => break,
            Ok(read) => count += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
    let compressed = count == 2 && prefix == [0x1f, 0x8b];
    let input = Cursor::new(prefix[..count].to_vec()).chain(snapshot);
    let input: Input = if compressed {
        Box::new(BufReader::new(GzDecoder::new(input)))
    } else {
        Box::new(BufReader::new(input))
    };
    Ok((input, compressed))
}
