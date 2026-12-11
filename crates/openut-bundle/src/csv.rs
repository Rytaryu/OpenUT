use std::collections::BTreeMap;

use crate::time::TimeError;
use crate::{
    Column, Columns, ColumnsReport, MissingColumn, ReadError, ReadStats, Row, TimeConfig,
    TimeParser, Unit,
};

struct Header {
    width: usize,
    fields: Vec<(Column, Vec<Option<usize>>)>,
}

/// Physical lines above this limit are discarded through LF as one unparsed line.
/// Real bundle lines are roughly one KiB; this leaves ample room for profiling text.
pub const MAX_LINE_BYTES: usize = 64 * 1024;

/// Reads one physical CSV line at a time from arbitrary byte chunks.
/// Only the current chunk, one partial line, and selected logical fields are held.
pub struct CsvReader<I: Iterator>
where
    I::Item: AsRef<[u8]>,
{
    chunks: I,
    current: Option<I::Item>,
    offset: usize,
    partial: Vec<u8>,
    discarding: bool,
    line: u64,
    columns: Columns,
    require_rotation: bool,
    header: Option<Header>,
    report: Option<ColumnsReport>,
    time: TimeParser,
    time_config: TimeConfig,
    stats: ReadStats,
    finished: bool,
}

impl<I: Iterator> CsvReader<I>
where
    I::Item: AsRef<[u8]>,
{
    pub fn new(chunks: I, columns: Columns, time_config: TimeConfig) -> Self {
        Self {
            chunks,
            current: None,
            offset: 0,
            partial: Vec::new(),
            discarding: false,
            line: 0,
            columns,
            require_rotation: false,
            header: None,
            report: None,
            time: TimeParser::new(time_config),
            time_config,
            stats: ReadStats::default(),
            finished: false,
        }
    }

    /// Require all IMU rotation columns without discarding rows with unreadable angles.
    pub fn require_rotation(mut self) -> Self {
        self.require_rotation = true;
        self
    }

    pub fn stats(&self) -> ReadStats {
        self.stats
    }
    pub fn columns_report(&self) -> Option<&ColumnsReport> {
        self.report.as_ref()
    }
    pub fn time_config(&self) -> TimeConfig {
        self.time_config
    }

    fn next_line(&mut self) -> Option<Result<Vec<u8>, ()>> {
        loop {
            if let Some(chunk) = &self.current {
                let bytes = chunk.as_ref();
                let rest = &bytes[self.offset..];
                let newline = rest.iter().position(|byte| *byte == b'\n');
                let length = newline.unwrap_or(rest.len());
                if !self.discarding {
                    if length <= MAX_LINE_BYTES.saturating_sub(self.partial.len()) {
                        self.partial.extend_from_slice(&rest[..length]);
                    } else {
                        self.partial.clear();
                        self.discarding = true;
                    }
                }
                if newline.is_some() {
                    self.offset += length + 1;
                    return Some(if std::mem::take(&mut self.discarding) {
                        Err(())
                    } else {
                        Ok(std::mem::take(&mut self.partial))
                    });
                }
            }
            self.current = self.chunks.next();
            self.offset = 0;
            if self.current.is_none() {
                return if std::mem::take(&mut self.discarding) {
                    Some(Err(()))
                } else if self.partial.is_empty() {
                    None
                } else {
                    Some(Ok(std::mem::take(&mut self.partial)))
                };
            }
        }
    }

    fn read_header(&mut self, text: &str) -> Result<(), ReadError> {
        let names: Vec<&str> = text.split(',').map(str::trim).collect();
        let mut fields = Vec::new();
        let mut report = ColumnsReport::default();
        let mut missing = Vec::new();
        for column in Column::ALL {
            let searched = self.columns.names(column);
            let indices: Vec<Option<usize>> = searched
                .iter()
                .map(|wanted| names.iter().position(|name| *name == wanted))
                .collect();
            if indices.iter().all(Option::is_some) {
                report.found.push(column);
            } else {
                report.missing.push(column);
                if column.required() || (self.require_rotation && column == Column::ImuRot) {
                    missing.push(MissingColumn {
                        column,
                        names: searched.to_vec(),
                    });
                }
            }
            if indices.iter().any(Option::is_some) {
                fields.push((column, indices));
            }
        }
        self.report = Some(report);
        if !missing.is_empty() {
            return Err(ReadError::MissingColumns {
                line: self.line,
                columns: missing,
            });
        }
        self.header = Some(Header {
            width: names.len(),
            fields,
        });
        Ok(())
    }

    fn read_row(&mut self, text: &str) -> Result<Option<Row>, ReadError> {
        let header = self
            .header
            .as_ref()
            .expect("a header was checked before reading data");
        let mut fields: Vec<&str> = text.split(',').map(str::trim).collect();
        if fields.len() == header.width + 1 && fields.last() == Some(&"") {
            fields.pop();
        }
        if fields.len() != header.width {
            return Ok(None);
        }
        let mut raw_fields = BTreeMap::new();
        let mut values = BTreeMap::new();
        let mut map_state = None;
        let mut status = None;
        let mut time = None;
        for (column, indices) in &header.fields {
            let raw: Vec<Option<String>> = indices
                .iter()
                .map(|index| index.map(|index| fields[index].to_owned()))
                .collect();
            if *column == Column::Time {
                match self
                    .time
                    .parse(raw[0].as_deref().expect("required header field"))
                {
                    Ok(value) => time = Some(value),
                    Err(TimeError::UnknownFormat) => {
                        return Err(ReadError::UnknownTime { line: self.line });
                    }
                    Err(TimeError::InvalidValue) => return Ok(None),
                }
            } else if *column == Column::MapState {
                let value = raw[0].as_deref().expect("mapped scalar header field");
                if !value.is_empty()
                    && value.bytes().all(|byte| {
                        byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_'
                    })
                    && value.parse::<f64>().is_err()
                {
                    map_state = Some(value.to_owned());
                }
            } else {
                let parsed: Option<Vec<f64>> = raw
                    .iter()
                    .map(|field| {
                        field
                            .as_deref()?
                            .parse::<f64>()
                            .ok()
                            .filter(|value| value.is_finite())
                    })
                    .collect();
                let parsed = parsed.map(|values| {
                    values
                        .into_iter()
                        .map(|value| match self.columns.unit(*column) {
                            Unit::Millimetres => value / 1000.0,
                            Unit::Degrees => value.to_radians(),
                            _ => value,
                        })
                        .collect::<Vec<_>>()
                });
                let parsed = parsed.filter(|values| values.iter().all(|value| value.is_finite()));
                if let Some(parsed) = parsed {
                    if *column == Column::Status {
                        let value = parsed[0];
                        if value < 0.0 || value > f64::from(u32::MAX) || value.fract() != 0.0 {
                            return Ok(None);
                        }
                        status = Some(value as u32);
                    }
                    values.insert(*column, parsed);
                } else if column.required() {
                    return Ok(None);
                }
            }
            raw_fields.insert(*column, raw);
        }
        Ok(Some(Row {
            line: self.line,
            time: time.expect("the required time column was read"),
            status: status.expect("the required status column was read"),
            values,
            map_state,
            raw_fields,
        }))
    }
}

impl<I: Iterator> Iterator for CsvReader<I>
where
    I::Item: AsRef<[u8]>,
{
    type Item = Result<Row, ReadError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        loop {
            let Some(line) = self.next_line() else {
                self.finished = true;
                self.stats.empty_file = self.header.is_none();
                return None;
            };
            self.line = self.line.saturating_add(1);
            let Ok(mut bytes) = line else {
                self.stats.unparsed = self.stats.unparsed.saturating_add(1);
                continue;
            };
            if self.line == 1 && bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
                bytes.drain(..3);
            }
            if bytes.last() == Some(&b'\r') {
                bytes.pop();
            }
            let Ok(text) = std::str::from_utf8(&bytes) else {
                self.stats.unparsed = self.stats.unparsed.saturating_add(1);
                continue;
            };
            if self.header.is_none() && text.trim().is_empty() {
                continue;
            }
            if text.contains('"') {
                self.stats.unparsed = self.stats.unparsed.saturating_add(1);
                continue;
            }
            if self.header.is_none() {
                if let Err(error) = self.read_header(text) {
                    self.finished = true;
                    return Some(Err(error));
                }
                continue;
            }
            match self.read_row(text) {
                Ok(Some(row)) => {
                    self.stats.rows = self.stats.rows.saturating_add(1);
                    return Some(Ok(row));
                }
                Ok(None) => self.stats.unparsed = self.stats.unparsed.saturating_add(1),
                Err(error) => {
                    self.finished = true;
                    return Some(Err(error));
                }
            }
        }
    }
}
