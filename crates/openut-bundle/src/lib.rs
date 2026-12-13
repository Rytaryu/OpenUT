//! Pure streaming parsing and joining of anonymous tracker bundle records.

pub mod align;
mod chain;
mod columns;
mod csv;
pub mod facing;
pub mod join;
mod kinds;
pub mod loss;
pub mod night;
pub mod orient;
pub mod reloc;
mod report;
pub mod slamlog;
mod time;
pub mod tombstone;
mod window;

pub use slamlog::{MapAliases, MapCounts, MapRole, MapSession, SavedMap, SlamParser, SlamStats};

use std::collections::BTreeMap;
use std::fmt;

pub use columns::{Column, ColumnOverrideError, Columns, ColumnsReport, MissingColumn, Unit};
pub use csv::{CsvReader, MAX_LINE_BYTES};
pub use time::{Date, TimeBase, TimeConfig, TimeError, TimeParser, Timestamp};

/// Counts valid data rows and discarded malformed lines, excluding the header.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ReadStats {
    pub rows: u64,
    pub unparsed: u64,
    pub empty_file: bool,
}

/// A row retains only logical fields, never the complete source line.
#[derive(Clone, PartialEq)]
pub struct Row {
    pub line: u64,
    pub time: Timestamp,
    pub(crate) status: u32,
    pub(crate) values: BTreeMap<Column, Vec<f64>>,
    pub(crate) map_state: Option<String>,
    /// Exact selected text, including unreadable values and missing vector components.
    pub(crate) raw_fields: BTreeMap<Column, Vec<Option<String>>>,
}

impl Row {
    pub fn status(&self) -> u32 {
        self.status
    }
    pub fn number(&self, column: Column) -> Option<f64> {
        self.values
            .get(&column)
            .filter(|v| v.len() == 1)
            .map(|v| v[0])
    }
    pub fn vector(&self, column: Column) -> Option<[f64; 3]> {
        self.values
            .get(&column)
            .and_then(|v| v.as_slice().try_into().ok())
    }
    pub fn map_state(&self) -> Option<&str> {
        self.map_state.as_deref()
    }
}

impl fmt::Debug for Row {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Row")
            .field("line", &self.line)
            .field("time", &self.time)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReadError {
    MissingColumns {
        line: u64,
        columns: Vec<MissingColumn>,
    },
    UnknownTime {
        line: u64,
    },
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingColumns { line, columns } => {
                write!(f, "missing required columns at line {line}:")?;
                for missing in columns {
                    write!(f, " {} ({})", missing.column, missing.names.join(", "))?;
                }
                Ok(())
            }
            Self::UnknownTime { line } => write!(f, "unknown time format at line {line}"),
        }
    }
}

impl std::error::Error for ReadError {}
