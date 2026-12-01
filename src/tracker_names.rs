//! Allocate stable SteamVR names. Only the private table file contains identifiers.

use std::collections::{BTreeMap, BTreeSet};
use std::{fmt, io};

use openut_bridge::MAX_NAME_LEN;
use openut_core::time::LogDate;
use openut_dongle::decode::TrackerAddress;
use serde::{Deserialize, Serialize};

const SCHEMA: u8 = 1;
const MAX_ROWS: usize = 32;
const MAX_NUMBER: u64 = 10_u64.pow((MAX_NAME_LEN - "OpenUT-tracker-".len()) as u32) - 1;

/// No parse context is carried because the input can contain private identifiers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidTrackerNames;

impl fmt::Display for InvalidTrackerNames {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("トラッカーの名前の表を読み取れませんでした。")
    }
}

impl std::error::Error for InvalidTrackerNames {}

#[derive(Clone, Copy)]
struct Row {
    number: u64,
    last_seen: LogDate,
}

#[derive(Clone)]
struct Table {
    next: u64,
    rows: BTreeMap<TrackerAddress, Row>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StoredTable {
    schema: u8,
    next: u64,
    rows: Vec<StoredRow>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StoredRow {
    id: String,
    number: u64,
    last_seen_utc: String,
}

#[derive(Default, PartialEq, Eq)]
enum Notice {
    #[default]
    Clear,
    Pending,
    Taken,
}

pub struct TrackerNames {
    table: Table,
    seen: BTreeSet<TrackerAddress>,
    touched: BTreeSet<TrackerAddress>,
    added: usize,
    notice: Notice,
}

impl Default for TrackerNames {
    fn default() -> Self {
        Self {
            table: Table {
                next: 1,
                rows: BTreeMap::new(),
            },
            seen: BTreeSet::new(),
            touched: BTreeSet::new(),
            added: 0,
            notice: Notice::Clear,
        }
    }
}

impl fmt::Debug for TrackerNames {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TrackerNames")
            .field("next", &self.table.next)
            .field("rows", &self.len())
            .field("added_this_run", &self.added)
            .finish()
    }
}

impl TrackerNames {
    pub fn from_json(bytes: &[u8]) -> Result<Self, InvalidTrackerNames> {
        let stored: StoredTable = serde_json::from_slice(bytes).map_err(|_| InvalidTrackerNames)?;
        if stored.schema != SCHEMA
            || !(1..=MAX_NUMBER + 1).contains(&stored.next)
            || stored.rows.len() > MAX_ROWS
        {
            return Err(InvalidTrackerNames);
        }
        let mut rows = BTreeMap::new();
        let mut numbers = BTreeSet::new();
        for stored_row in stored.rows {
            let id = parse_identifier(&stored_row.id)?;
            let last_seen = parse_day(&stored_row.last_seen_utc)?;
            let number = stored_row.number;
            if !(1..stored.next).contains(&number)
                || !numbers.insert(number)
                || rows.insert(id, Row { number, last_seen }).is_some()
            {
                return Err(InvalidTrackerNames);
            }
        }
        Ok(Self {
            table: Table {
                next: stored.next,
                rows,
            },
            ..Self::default()
        })
    }

    /// Write these bytes only to the private tracker name table.
    pub fn to_json(&self) -> Result<Vec<u8>, InvalidTrackerNames> {
        self.table.to_json()
    }

    pub fn len(&self) -> usize {
        self.table.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.table.rows.is_empty()
    }

    pub fn added_this_run(&self) -> usize {
        self.added
    }

    /// A failed write generates a single notification for the run.
    pub fn take_save_notice(&mut self) -> bool {
        if self.notice == Notice::Pending {
            self.notice = Notice::Taken;
            return true;
        }
        false
    }

    /// Refreshes an existing row without allocating a name.
    pub fn observe_known(
        &mut self,
        id: TrackerAddress,
        today: LogDate,
        mut save: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> Option<u64> {
        let row = self.table.rows.get(&id).copied()?;
        self.seen.insert(id);
        if row.last_seen != today && valid_day(today) && self.touched.insert(id) {
            let mut candidate = self.table.clone();
            candidate.rows.insert(
                id,
                Row {
                    last_seen: today,
                    ..row
                },
            );
            self.commit(candidate, &mut save);
        }
        Some(row.number)
    }

    /// Returns a persisted number, or `None` to keep the arrival-order name for this run.
    pub fn observe(
        &mut self,
        id: TrackerAddress,
        today: LogDate,
        mut save: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> Option<u64> {
        if let Some(number) = self.observe_known(id, today, &mut save) {
            return Some(number);
        }
        if !self.seen.insert(id) {
            return None;
        }

        let Some(candidate) = self.allocate(id, today) else {
            self.note_failure();
            return None;
        };
        let number = self.table.next;
        self.commit(candidate, &mut save).then(|| {
            self.added += 1;
            number
        })
    }

    fn allocate(&self, id: TrackerAddress, today: LogDate) -> Option<Table> {
        if self.table.next > MAX_NUMBER || !valid_day(today) {
            return None;
        }
        let mut candidate = self.table.clone();
        if candidate.rows.len() == MAX_ROWS {
            let (&oldest, _) = candidate
                .rows
                .iter()
                .filter(|(id, _)| !self.seen.contains(*id))
                .min_by_key(|(_, row)| (row.last_seen, row.number))?;
            candidate.rows.remove(&oldest);
        }
        candidate.rows.insert(
            id,
            Row {
                number: candidate.next,
                last_seen: today,
            },
        );
        candidate.next += 1;
        Some(candidate)
    }

    fn commit(&mut self, candidate: Table, save: &mut impl FnMut(&[u8]) -> io::Result<()>) -> bool {
        let result = candidate.to_json().is_ok_and(|bytes| save(&bytes).is_ok());
        if result {
            self.table = candidate;
        } else {
            self.note_failure();
        }
        result
    }

    fn note_failure(&mut self) {
        if self.notice == Notice::Clear {
            self.notice = Notice::Pending;
        }
    }
}

impl Table {
    fn to_json(&self) -> Result<Vec<u8>, InvalidTrackerNames> {
        let rows = self
            .rows
            .iter()
            .map(|(id, row)| StoredRow {
                id: identifier_text(*id),
                number: row.number,
                last_seen_utc: row.last_seen.to_string(),
            })
            .collect();
        serde_json::to_vec_pretty(&StoredTable {
            schema: SCHEMA,
            next: self.next,
            rows,
        })
        .map_err(|_| InvalidTrackerNames)
    }
}

fn valid_day(day: LogDate) -> bool {
    (1..=9_999).contains(&day.year) && day.days_since_epoch().is_some()
}

fn parse_day(text: &str) -> Result<LogDate, InvalidTrackerNames> {
    if text.len() != 10 || !text.is_ascii() || &text[4..5] != "-" || &text[7..8] != "-" {
        return Err(InvalidTrackerNames);
    }
    let year = &text[..4];
    let month = &text[5..7];
    let day = &text[8..];
    if [year, month, day]
        .into_iter()
        .any(|part| !part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return Err(InvalidTrackerNames);
    }
    let day = LogDate {
        year: year.parse().map_err(|_| InvalidTrackerNames)?,
        month: month.parse().map_err(|_| InvalidTrackerNames)?,
        day: day.parse().map_err(|_| InvalidTrackerNames)?,
    };
    valid_day(day).then_some(day).ok_or(InvalidTrackerNames)
}

fn identifier_text(id: TrackerAddress) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(10);
    for &byte in id.as_bytes() {
        text.push(char::from(HEX[usize::from(byte >> 4)]));
        text.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    text
}

fn parse_identifier(text: &str) -> Result<TrackerAddress, InvalidTrackerNames> {
    fn digit(byte: u8) -> Result<u8, InvalidTrackerNames> {
        match byte.to_ascii_lowercase() {
            byte @ b'0'..=b'9' => Ok(byte - b'0'),
            byte @ b'a'..=b'f' => Ok(byte - b'a' + 10),
            _ => Err(InvalidTrackerNames),
        }
    }

    let bytes: &[u8; 10] = text
        .as_bytes()
        .try_into()
        .map_err(|_| InvalidTrackerNames)?;
    let mut id = [0; 5];
    for (&[high, low], byte) in bytes.as_chunks::<2>().0.iter().zip(&mut id) {
        *byte = (digit(high)? << 4) | digit(low)?;
    }
    Ok(TrackerAddress::from_identifier(id))
}
