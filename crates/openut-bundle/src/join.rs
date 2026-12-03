//! Replayable streaming input: scan segment boundaries, then merge their rows.
//! The caller supplies fresh byte iterators; this module never opens files.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::{Column, ColumnsReport, CsvReader, Date, ReadError, Row, TimeBase};

/// An anonymous directory identity, assigned by the caller before reading.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FileInfo {
    pub folder: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct JoinConfig {
    pub back_us: i64,
    pub gap_us: i64,
    pub one_boot: bool,
}

impl Default for JoinConfig {
    fn default() -> Self {
        Self {
            back_us: 1_000_000,
            gap_us: 60_000_000,
            one_boot: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct InputStats {
    pub files: usize,
    pub folders: usize,
    /// All successfully parsed input rows, including duplicates and small reversals.
    pub rows: u64,
    pub unparsed: u64,
    pub out_of_order: u64,
    pub same_time: u64,
    pub duplicate: u64,
    pub sessions: u64,
    pub boots_by_status: u64,
    pub empty_files: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct JoinReport {
    pub input: InputStats,
    pub columns: ColumnsReport,
    pub date: Option<Date>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct JoinedRow {
    pub session: u64,
    /// Anonymous input-file index, retained to identify recording rotations.
    pub file: usize,
    pub row: Row,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OverlapKind {
    MissingTime,
    Multiplicity,
    Fields,
}

/// Diagnostics deliberately contain no paths, raw field text or pose values.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum JoinError {
    InvalidConfig,
    Read {
        file: usize,
        error: ReadError,
    },
    RelativeFiles {
        count: usize,
    },
    MixedTimeBases,
    AmbiguousBoot {
        file: usize,
        time_us: i64,
    },
    SourceChanged {
        file: usize,
    },
    Overlap {
        file: usize,
        line: u64,
        other_file: usize,
        other_line: u64,
        time_us: i64,
        column: Option<Column>,
        kind: OverlapKind,
    },
}

impl fmt::Display for JoinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig => f.write_str("invalid join thresholds"),
            Self::Read { file, error } => write!(f, "file {}: {error}", file + 1),
            Self::RelativeFiles { count } => write!(f, "{count} relative-time files need one_boot"),
            Self::MixedTimeBases => f.write_str("absolute and relative times cannot be joined"),
            Self::AmbiguousBoot { file, time_us } => {
                write!(f, "ambiguous boot at {time_us} us in file {}", file + 1)
            }
            Self::SourceChanged { file } => write!(f, "file {} changed between passes", file + 1),
            Self::Overlap {
                file,
                line,
                other_file,
                other_line,
                time_us,
                column,
                kind,
            } => {
                write!(
                    f,
                    "overlap {kind:?} at {time_us} us: file {} line {line}, file {} line {other_line}",
                    file + 1,
                    other_file + 1
                )?;
                if let Some(column) = column {
                    write!(f, ", column {}", column.as_str())?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for JoinError {}

#[derive(Clone, Debug)]
struct Segment {
    file: usize,
    folder: u32,
    start_line: u64,
    end_line: u64,
    first: i64,
    last: i64,
    rows: u64,
    status_start: bool,
}

impl Segment {
    fn new(file: usize, folder: u32, row: &Row, status_start: bool) -> Self {
        Self {
            file,
            folder,
            start_line: row.line,
            end_line: row.line,
            first: row.time.micros,
            last: row.time.micros,
            rows: 1,
            status_start,
        }
    }
}

struct Session {
    segments: Vec<Segment>,
    first: i64,
    last: i64,
    status_start: bool,
}

/// Reads each file once for boundaries, then reopens the selected segments.
/// `open` must reproduce identical input on each call. Memory holds metadata,
/// one current row per segment, and each reader's bounded byte/line buffers.
/// The sink must discard its partial aggregate if this function returns an error.
pub fn join_files<F, I>(
    files: &[FileInfo],
    config: JoinConfig,
    mut open: F,
    mut emit: impl FnMut(JoinedRow),
) -> Result<JoinReport, JoinError>
where
    F: FnMut(usize) -> CsvReader<I>,
    I: Iterator,
    I::Item: AsRef<[u8]>,
{
    if config.back_us <= 0 || config.gap_us <= 0 {
        return Err(JoinError::InvalidConfig);
    }
    let mut input = InputStats {
        files: files.len(),
        folders: files
            .iter()
            .map(|file| file.folder)
            .collect::<BTreeSet<_>>()
            .len(),
        ..InputStats::default()
    };
    let mut segments = Vec::new();
    let mut base = None;
    let mut nonempty_files = 0;
    let mut found = BTreeSet::new();
    let mut missing = BTreeSet::new();
    let mut date = None;
    for (file, info) in files.iter().enumerate() {
        let mut reader = open(file);
        date = date.or(Some(reader.time_config().date));
        let mut current: Option<Segment> = None;
        let mut previous_status = None;
        for row in reader.by_ref() {
            let row = row.map_err(|error| JoinError::Read { file, error })?;
            if base.is_some_and(|base| base != row.time.base) {
                return Err(JoinError::MixedTimeBases);
            }
            base = Some(row.time.base);
            let Some(segment) = current.as_mut() else {
                previous_status = Some(row.status());
                current = Some(Segment::new(file, info.folder, &row, false));
                continue;
            };
            let delta = i128::from(row.time.micros) - i128::from(segment.last);
            if delta < 0 && -delta < i128::from(config.back_us) {
                input.out_of_order += 1;
                continue;
            }
            let status_start = matches!(previous_status, Some(200 | 301)) && row.status() == 300;
            if delta == 0 {
                input.same_time += 1;
            }
            if status_start
                || delta <= -i128::from(config.back_us)
                || delta > i128::from(config.gap_us)
            {
                if let Some(previous) = current.take() {
                    segments.push(previous);
                }
                current = Some(Segment::new(file, info.folder, &row, status_start));
            } else {
                segment.end_line = row.line;
                segment.last = row.time.micros;
                segment.rows += 1;
            }
            previous_status = Some(row.status());
        }
        if let Some(segment) = current {
            segments.push(segment);
            nonempty_files += 1;
        }
        let stats = reader.stats();
        input.rows += stats.rows;
        input.unparsed += stats.unparsed;
        input.empty_files += usize::from(stats.empty_file);
        if let Some(columns) = reader.columns_report() {
            found.extend(columns.found.iter().copied());
            missing.extend(columns.missing.iter().copied());
        }
    }
    if base == Some(TimeBase::Relative) && nonempty_files > 1 && !config.one_boot {
        return Err(JoinError::RelativeFiles {
            count: nonempty_files,
        });
    }
    let sessions = sessions(segments, base, config)?;
    for session in sessions {
        input.sessions += 1;
        input.boots_by_status += u64::from(session.status_start);
        merge_session(
            session,
            input.sessions,
            config.back_us,
            &mut open,
            &mut emit,
            &mut input,
        )?;
    }
    Ok(JoinReport {
        input,
        columns: ColumnsReport {
            found: found.into_iter().collect(),
            missing: missing.into_iter().collect(),
        },
        date,
    })
}

fn sessions(
    mut segments: Vec<Segment>,
    base: Option<TimeBase>,
    config: JoinConfig,
) -> Result<Vec<Session>, JoinError> {
    if base == Some(TimeBase::Relative) && !config.one_boot {
        return Ok(segments
            .into_iter()
            .map(|segment| Session {
                first: segment.first,
                last: segment.last,
                status_start: segment.status_start,
                segments: vec![segment],
            })
            .collect());
    }
    // At coarse timestamp precision, multiple restarts can share one instant.
    // Keep their local line order, matching copied files by occurrence count.
    let mut boundaries = BTreeMap::<u32, BTreeMap<i64, BTreeMap<usize, Vec<u64>>>>::new();
    for segment in &segments {
        if segment.status_start {
            boundaries
                .entry(segment.folder)
                .or_default()
                .entry(segment.first)
                .or_default()
                .entry(segment.file)
                .or_default()
                .push(segment.start_line);
        }
    }
    // A copied file may start exactly at another file's restart. It belongs
    // after that boundary only when the recorded earlier boot ends before it.
    // Coarse timestamps can otherwise make two boot assignments indistinguishable.
    let mut certain = BTreeSet::new();
    for (&folder, times) in &boundaries {
        for (&time, files) in times {
            if files.iter().all(|(&file, lines)| {
                lines.len() == 1
                    && segments
                        .iter()
                        .filter(|segment| segment.file == file && segment.end_line < lines[0])
                        .all(|segment| segment.last < time)
            }) {
                certain.insert((folder, time));
            }
        }
    }
    let mut ordered: Vec<_> = segments
        .drain(..)
        .map(|segment| {
            let mut ambiguous = false;
            let era = boundaries.get(&segment.folder).map_or(0, |times| {
                times
                    .iter()
                    .map(|(&time, files)| {
                        if let Some(lines) = files.get(&segment.file) {
                            // Local order remains authoritative if a reboot also
                            // resets the clock, or several rows share one timestamp.
                            lines.partition_point(|line| *line <= segment.start_line)
                        } else if time < segment.first {
                            files.values().map(Vec::len).max().unwrap_or(0)
                        } else if time == segment.first {
                            if certain.contains(&(segment.folder, time)) {
                                1
                            } else {
                                ambiguous = true;
                                0
                            }
                        } else {
                            0
                        }
                    })
                    .sum()
            });
            if ambiguous {
                return Err(JoinError::AmbiguousBoot {
                    file: segment.file,
                    time_us: segment.first,
                });
            }
            Ok(((segment.folder, era), segment))
        })
        .collect::<Result<_, _>>()?;
    ordered
        .sort_by_key(|(group, segment)| (*group, segment.first, segment.file, segment.start_line));
    let mut sessions: Vec<Session> = Vec::new();
    let mut previous_group = None;
    for (group, segment) in ordered {
        if previous_group == Some(group)
            && let Some(session) = sessions.last_mut()
            && i128::from(segment.first) - i128::from(session.last) <= i128::from(config.gap_us)
        {
            session.last = session.last.max(segment.last);
            session.status_start |= segment.status_start;
            session.segments.push(segment);
        } else {
            sessions.push(Session {
                first: segment.first,
                last: segment.last,
                status_start: segment.status_start,
                segments: vec![segment],
            });
        }
        previous_group = Some(group);
    }
    if base == Some(TimeBase::Absolute) {
        // Stable sorting preserves restart order when two sessions share a time.
        sessions.sort_by_key(|session| (session.first, session.segments[0].folder));
    }
    Ok(sessions)
}

struct Cursor<I: Iterator>
where
    I::Item: AsRef<[u8]>,
{
    reader: CsvReader<I>,
    segment: Segment,
    head: Option<Row>,
    previous: Option<i64>,
    back_us: i64,
    rows: u64,
}

impl<I: Iterator> Cursor<I>
where
    I::Item: AsRef<[u8]>,
{
    fn new(reader: CsvReader<I>, segment: Segment, back_us: i64) -> Result<Self, JoinError> {
        let mut cursor = Self {
            reader,
            segment,
            head: None,
            previous: None,
            back_us,
            rows: 0,
        };
        cursor.advance()?;
        Ok(cursor)
    }

    fn advance(&mut self) -> Result<(), JoinError> {
        self.head = None;
        for row in self.reader.by_ref() {
            let row = row.map_err(|error| JoinError::Read {
                file: self.segment.file,
                error,
            })?;
            if row.line < self.segment.start_line {
                continue;
            }
            if row.line > self.segment.end_line {
                break;
            }
            if let Some(previous) = self.previous {
                let delta = i128::from(row.time.micros) - i128::from(previous);
                if delta < 0 {
                    if -delta < i128::from(self.back_us) {
                        continue;
                    }
                    // The scan would have started a new segment here.
                    return Err(JoinError::SourceChanged {
                        file: self.segment.file,
                    });
                }
            }
            if !(self.segment.first..=self.segment.last).contains(&row.time.micros) {
                return Err(JoinError::SourceChanged {
                    file: self.segment.file,
                });
            }
            self.previous = Some(row.time.micros);
            self.rows += 1;
            self.head = Some(row);
            return Ok(());
        }
        if self.rows != self.segment.rows {
            return Err(JoinError::SourceChanged {
                file: self.segment.file,
            });
        }
        Ok(())
    }
}

fn merge_session<F, I>(
    session: Session,
    number: u64,
    back_us: i64,
    open: &mut F,
    emit: &mut impl FnMut(JoinedRow),
    stats: &mut InputStats,
) -> Result<(), JoinError>
where
    F: FnMut(usize) -> CsvReader<I>,
    I: Iterator,
    I::Item: AsRef<[u8]>,
{
    let mut cursors: Vec<_> = session
        .segments
        .into_iter()
        .map(|segment| Cursor::new(open(segment.file), segment, back_us))
        .collect::<Result<_, _>>()?;
    while let Some(time) = cursors
        .iter()
        .filter_map(|cursor| cursor.head.as_ref().map(|row| row.time.micros))
        .min()
    {
        let active: Vec<_> = cursors
            .iter()
            .enumerate()
            .filter(|(_, cursor)| cursor.segment.first <= time && time <= cursor.segment.last)
            .map(|(index, _)| index)
            .collect();
        loop {
            let anchor = active.iter().copied().find(|&index| {
                cursors[index]
                    .head
                    .as_ref()
                    .is_some_and(|row| row.time.micros == time)
            });
            let Some(anchor) = anchor else {
                break;
            };
            for &index in &active {
                if index == anchor {
                    continue;
                }
                let left = cursors[anchor]
                    .head
                    .as_ref()
                    .ok_or(JoinError::SourceChanged {
                        file: cursors[anchor].segment.file,
                    })?;
                let right = cursors[index].head.as_ref();
                let Some(right) = right.filter(|row| row.time.micros == time) else {
                    return Err(overlap(
                        &cursors[anchor],
                        &cursors[index],
                        time,
                        None,
                        if right.is_some_and(|row| row.time.micros > time) {
                            OverlapKind::MissingTime
                        } else {
                            OverlapKind::Multiplicity
                        },
                    ));
                };
                let difference = left
                    .raw_fields
                    .keys()
                    .chain(right.raw_fields.keys())
                    .copied()
                    .find(|column| left.raw_fields.get(column) != right.raw_fields.get(column));
                if let Some(column) = difference {
                    return Err(overlap(
                        &cursors[anchor],
                        &cursors[index],
                        time,
                        Some(column),
                        OverlapKind::Fields,
                    ));
                }
            }
            let row = cursors[anchor]
                .head
                .take()
                .ok_or(JoinError::SourceChanged {
                    file: cursors[anchor].segment.file,
                })?;
            emit(JoinedRow {
                session: number,
                file: cursors[anchor].segment.file,
                row,
            });
            stats.duplicate += (active.len() - 1) as u64;
            for &index in &active {
                cursors[index].advance()?;
            }
        }
    }
    Ok(())
}

fn overlap<I: Iterator>(
    left: &Cursor<I>,
    right: &Cursor<I>,
    time_us: i64,
    column: Option<Column>,
    kind: OverlapKind,
) -> JoinError
where
    I::Item: AsRef<[u8]>,
{
    JoinError::Overlap {
        file: left.segment.file,
        line: left
            .head
            .as_ref()
            .map_or(left.segment.end_line, |row| row.line),
        other_file: right.segment.file,
        other_line: right
            .head
            .as_ref()
            .map_or(right.segment.end_line, |row| row.line),
        time_us,
        column,
        kind,
    }
}
