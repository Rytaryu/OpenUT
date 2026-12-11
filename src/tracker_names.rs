//! Allocate stable SteamVR names. Only the private table file contains identifiers.

use std::collections::{BTreeMap, BTreeSet};
use std::{fmt, io};

use openut_bridge::MAX_NAME_LEN;
use openut_core::time::LogDate;
use openut_dongle::decode::TrackerAddress;
use serde::{Deserialize, Serialize};

const SCHEMA: u8 = 2;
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

/// The private value from a tracker's NADS report.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct TrackerSerial(String);

impl TrackerSerial {
    pub(crate) fn new(value: &str) -> Option<Self> {
        (!value.trim().is_empty() && value.bytes().all(|byte| (b' '..=b'~').contains(&byte)))
            .then(|| Self(value.to_owned()))
    }

    pub(crate) fn to_serial(&self) -> openut_core::tracker::Serial {
        openut_core::tracker::Serial(self.0.clone())
    }
}

impl fmt::Debug for TrackerSerial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

#[derive(Clone)]
struct Row {
    id: Option<TrackerAddress>,
    serial: Option<TrackerSerial>,
    last_seen: LogDate,
}

#[derive(Clone)]
struct Table {
    next: u64,
    rows: BTreeMap<u64, Row>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    serial: Option<String>,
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
    seen: BTreeSet<u64>,
    touched: BTreeSet<u64>,
    failed_ids: BTreeSet<TrackerAddress>,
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
            failed_ids: BTreeSet::new(),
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
        if !matches!(stored.schema, 1 | SCHEMA)
            || !(1..=MAX_NUMBER + 1).contains(&stored.next)
            || stored.rows.len() > MAX_ROWS
        {
            return Err(InvalidTrackerNames);
        }
        let mut rows = BTreeMap::new();
        let mut ids = BTreeSet::new();
        let mut serials = BTreeSet::new();
        for stored_row in stored.rows {
            let id = stored_row.id.as_deref().map(parse_identifier).transpose()?;
            let serial = stored_row
                .serial
                .as_deref()
                .map(|value| TrackerSerial::new(value).ok_or(InvalidTrackerNames))
                .transpose()?;
            let last_seen = parse_day(&stored_row.last_seen_utc)?;
            let number = stored_row.number;
            if !(1..stored.next).contains(&number)
                || (stored.schema == 1 && (id.is_none() || serial.is_some()))
                || (id.is_none() && serial.is_none())
                || id.is_some_and(|id| !ids.insert(id))
                || serial
                    .as_ref()
                    .is_some_and(|serial| !serials.insert(serial.clone()))
                || rows
                    .insert(
                        number,
                        Row {
                            id,
                            serial,
                            last_seen,
                        },
                    )
                    .is_some()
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
        save: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> Option<u64> {
        self.observe_number(self.find_number(id, None)?, today, save)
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
        if self.failed_ids.contains(&id) {
            return None;
        }
        let number = self.add_row(id, None, today, &mut save);
        if number.is_none() {
            self.failed_ids.insert(id);
        }
        number
    }

    /// A serial match wins; an identifier can only adopt a serial it does not yet have.
    pub(crate) fn find_number(
        &self,
        id: TrackerAddress,
        serial: Option<&TrackerSerial>,
    ) -> Option<u64> {
        if let Some(serial) = serial
            && let Some((&number, _)) = self
                .table
                .rows
                .iter()
                .find(|(_, row)| row.serial.as_ref() == Some(serial))
        {
            return Some(number);
        }
        self.table.rows.iter().find_map(|(&number, row)| {
            (row.id == Some(id) && (serial.is_none() || row.serial.is_none())).then_some(number)
        })
    }

    pub(crate) fn serial_for_number(&self, number: u64) -> Option<&TrackerSerial> {
        self.table.rows.get(&number)?.serial.as_ref()
    }

    /// Resolve a restart row without updating the private table.
    #[cfg(any(windows, test))]
    pub(crate) fn handoff_number(&self, serial: &str, id: TrackerAddress) -> Option<u64> {
        self.table.rows.iter().find_map(|(&number, row)| {
            (row.id == Some(id) && row.serial.as_ref().is_some_and(|value| value.0 == serial))
                .then_some(number)
        })
    }

    #[cfg(any(windows, test))]
    pub(crate) fn handoff_identity(&self, number: u64) -> Option<(String, TrackerAddress)> {
        let row = self.table.rows.get(&number)?;
        Some((row.serial.as_ref()?.0.clone(), row.id?))
    }

    /// Refresh the row actually used by a connection, without changing any identifier.
    pub(crate) fn observe_number(
        &mut self,
        number: u64,
        today: LogDate,
        mut save: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> Option<u64> {
        self.update_row(number, None, today, &mut save)
    }

    pub(crate) fn observe_serial(
        &mut self,
        id: TrackerAddress,
        serial: &TrackerSerial,
        today: LogDate,
        mut save: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> Option<u64> {
        if let Some(number) = self.find_number(id, Some(serial)) {
            return self.update_row(number, Some((id, serial)), today, &mut save);
        }
        self.add_row(id, Some(serial), today, &mut save)
    }

    /// Return a number for the next launch only if the corrected identifier was saved.
    pub(crate) fn learn_late_serial(
        &mut self,
        id: TrackerAddress,
        serial: &TrackerSerial,
        today: LogDate,
        save: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> Option<u64> {
        let number = self.observe_serial(id, serial, today, save)?;
        let row = self.table.rows.get(&number)?;
        (row.id == Some(id) && row.serial.as_ref() == Some(serial)).then_some(number)
    }

    /// Retire a number used by a session-only device without assigning a row to it.
    pub(crate) fn reserve_ephemeral(
        &mut self,
        mut save: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> Option<u64> {
        let mut candidate = self.table.clone();
        let Some(number) = candidate.take_number() else {
            self.note_failure();
            return None;
        };
        self.commit(candidate, &mut save).then_some(number)
    }

    fn update_row(
        &mut self,
        number: u64,
        identity: Option<(TrackerAddress, &TrackerSerial)>,
        today: LogDate,
        save: &mut impl FnMut(&[u8]) -> io::Result<()>,
    ) -> Option<u64> {
        let row = self.table.rows.get(&number)?;
        self.seen.insert(number);
        let refresh = row.last_seen != today && valid_day(today) && self.touched.insert(number);
        let replacement = identity
            .filter(|(id, serial)| row.id != Some(*id) || row.serial.as_ref() != Some(*serial));
        if refresh || replacement.is_some() {
            let mut row = row.clone();
            let mut candidate = self.table.clone();
            if let Some((id, serial)) = replacement {
                candidate.remove_other_identifier(id, number);
                row.id = Some(id);
                row.serial = Some(serial.clone());
            }
            if refresh {
                row.last_seen = today;
            }
            candidate.rows.insert(number, row);
            self.commit(candidate, save);
        }
        Some(number)
    }

    fn add_row(
        &mut self,
        id: TrackerAddress,
        serial: Option<&TrackerSerial>,
        today: LogDate,
        save: &mut impl FnMut(&[u8]) -> io::Result<()>,
    ) -> Option<u64> {
        let mut candidate = self.table.clone();
        let Some(number) = candidate.take_number().filter(|_| valid_day(today)) else {
            self.note_failure();
            return None;
        };
        candidate.remove_other_identifier(id, number);
        if candidate.rows.len() == MAX_ROWS {
            let Some((&oldest, _)) = candidate
                .rows
                .iter()
                .filter(|(number, _)| !self.seen.contains(*number))
                .min_by_key(|(number, row)| (row.last_seen, **number))
            else {
                self.note_failure();
                return None;
            };
            candidate.rows.remove(&oldest);
        }
        candidate.rows.insert(
            number,
            Row {
                id: Some(id),
                serial: serial.cloned(),
                last_seen: today,
            },
        );
        self.commit(candidate, save).then(|| {
            self.seen.insert(number);
            self.added += 1;
            number
        })
    }

    fn commit(&mut self, candidate: Table, save: &mut impl FnMut(&[u8]) -> io::Result<()>) -> bool {
        let result = candidate.to_json().is_ok_and(|bytes| save(&bytes).is_ok());
        if result {
            self.seen
                .retain(|number| candidate.rows.contains_key(number));
            self.touched
                .retain(|number| candidate.rows.contains_key(number));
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
    fn take_number(&mut self) -> Option<u64> {
        let number = self.next;
        if number > MAX_NUMBER {
            return None;
        }
        self.next += 1;
        Some(number)
    }

    fn remove_other_identifier(&mut self, id: TrackerAddress, owner: u64) {
        self.rows.retain(|&number, row| {
            if number != owner && row.id == Some(id) {
                row.id = None;
            }
            row.id.is_some() || row.serial.is_some()
        });
    }

    fn to_json(&self) -> Result<Vec<u8>, InvalidTrackerNames> {
        let rows = self
            .rows
            .iter()
            .map(|(&number, row)| StoredRow {
                id: row.id.map(identifier_text),
                serial: row.serial.as_ref().map(|serial| serial.0.clone()),
                number,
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const SYNTHETIC_SERIAL: &str = "SYNTHETIC-TRACKER-X";

    fn id(slot: u8) -> TrackerAddress {
        TrackerAddress::from_identifier([0xfc, 0xfb, 0xfa, 0xf9, slot])
    }

    fn day() -> LogDate {
        LogDate::from_days_since_epoch(20_000).expect("valid day")
    }

    fn capture(bytes: &mut Vec<u8>) -> impl FnMut(&[u8]) -> io::Result<()> {
        |candidate| {
            *bytes = candidate.to_vec();
            Ok(())
        }
    }

    fn no_write(_: &[u8]) -> io::Result<()> {
        panic!("unexpected table write")
    }

    fn save_failure(_: &[u8]) -> io::Result<()> {
        Err(io::Error::other("synthetic save error"))
    }

    #[test]
    fn migrating_three_legacy_rows_keeps_names_and_remembers_a_new_slot() {
        let legacy = json!({
            "schema": 1,
            "next": 4,
            "rows": (1..=3).map(|number| json!({
                "id": identifier_text(id(number)),
                "number": number,
                "last_seen_utc": day().to_string(),
            })).collect::<Vec<_>>(),
        });
        let mut table = TrackerNames::from_json(legacy.to_string().as_bytes()).unwrap();
        let serial = TrackerSerial::new(SYNTHETIC_SERIAL).unwrap();
        let mut saved = Vec::new();
        assert_eq!(
            table.observe_serial(id(2), &serial, day(), capture(&mut saved)),
            Some(2)
        );
        let stored: Value = serde_json::from_slice(&saved).unwrap();
        assert_eq!(stored["schema"], 2);
        assert!(stored["rows"][1]["serial"].as_str() == Some(SYNTHETIC_SERIAL));
        assert_eq!(stored["next"], 4);

        let mut table = TrackerNames::from_json(&saved).unwrap();
        assert_eq!(
            table.observe_serial(id(4), &serial, day(), capture(&mut saved)),
            Some(2)
        );
        let mut table = TrackerNames::from_json(&saved).unwrap();
        assert_eq!(table.len(), 3);
        assert_eq!(table.added_this_run(), 0);
        assert_eq!(table.observe_known(id(2), day(), no_write), None);
        assert_eq!(table.observe_known(id(4), day(), no_write), Some(2));
        assert_eq!(table.observe_known(id(1), day(), no_write), Some(1));
        assert_eq!(table.observe_known(id(3), day(), no_write), Some(3));
    }

    #[test]
    fn late_serial_uses_each_of_the_four_correction_cases_and_survives_reload() {
        let serial = TrackerSerial::new(SYNTHETIC_SERIAL).unwrap();
        let another = TrackerSerial::new("SYNTHETIC-TRACKER-Y").unwrap();
        let mut table = TrackerNames::default();
        let mut saved = Vec::new();

        // A matching row needs no change when its date is already current.
        assert_eq!(
            table.observe_serial(id(1), &serial, day(), capture(&mut saved)),
            Some(1)
        );
        assert_eq!(
            table.learn_late_serial(id(1), &serial, day(), no_write),
            Some(1)
        );

        // An existing serial wins over an anonymous row, which then has no owner.
        assert_eq!(table.observe(id(2), day(), capture(&mut saved)), Some(2));
        assert_eq!(
            table.learn_late_serial(id(2), &serial, day(), capture(&mut saved)),
            Some(1)
        );
        let mut table = TrackerNames::from_json(&saved).unwrap();
        assert_eq!(table.len(), 1);
        assert_eq!(table.observe_known(id(1), day(), no_write), None);
        assert_eq!(table.observe_known(id(2), day(), no_write), Some(1));

        // A different serial at that identifier becomes a new row, while the old
        // serial's row survives so it can be found when it reports elsewhere.
        assert_eq!(
            table.learn_late_serial(id(2), &another, day(), capture(&mut saved)),
            Some(3)
        );
        let mut table = TrackerNames::from_json(&saved).unwrap();
        assert_eq!(table.len(), 2);
        assert_eq!(table.observe_known(id(2), day(), no_write), Some(3));
        assert_eq!(table.find_number(id(1), Some(&serial)), Some(1));

        // Without a serial match or conflict, the slot's anonymous row is upgraded.
        let third = TrackerSerial::new("SYNTHETIC-TRACKER-Z").unwrap();
        assert_eq!(table.observe(id(3), day(), capture(&mut saved)), Some(4));
        assert_eq!(
            table.learn_late_serial(id(3), &third, day(), capture(&mut saved)),
            Some(4)
        );
        let mut table = TrackerNames::from_json(&saved).unwrap();
        assert_eq!(table.len(), 3);
        assert_eq!(table.find_number(id(4), Some(&third)), Some(4));
        assert_eq!(table.observe_known(id(3), day(), no_write), Some(4));
    }

    #[test]
    fn a_failed_rewrite_preserves_the_known_serial_name_but_not_the_new_fallback() {
        let serial = TrackerSerial::new(SYNTHETIC_SERIAL).unwrap();
        let mut table = TrackerNames::default();
        let mut saved = Vec::new();
        assert_eq!(
            table.observe_serial(id(1), &serial, day(), capture(&mut saved)),
            Some(1)
        );
        assert_eq!(
            table.observe_serial(id(2), &serial, day(), save_failure),
            Some(1)
        );
        assert_eq!(
            table.learn_late_serial(id(2), &serial, day(), save_failure),
            None
        );
        assert!(table.take_save_notice());
        assert!(!table.take_save_notice());
        assert!(
            table.to_json().unwrap() == saved,
            "failed write changed the table"
        );
    }

    #[test]
    fn reserving_a_session_only_number_retires_it_without_creating_a_row() {
        let mut table = TrackerNames::default();
        let mut saved = Vec::new();
        assert_eq!(table.observe(id(1), day(), capture(&mut saved)), Some(1));
        assert_eq!(table.reserve_ephemeral(save_failure), None);
        assert!(
            table.to_json().unwrap() == saved,
            "failed write changed next"
        );
        assert_eq!(table.reserve_ephemeral(capture(&mut saved)), Some(2));
        assert_eq!(table.added_this_run(), 1);
        let mut table = TrackerNames::from_json(&saved).unwrap();
        assert_eq!(table.len(), 1);
        assert_eq!(table.observe(id(2), day(), capture(&mut saved)), Some(3));
    }

    #[test]
    fn invalid_v2_tables_and_debug_do_not_show_private_keys() {
        let serial = TrackerSerial::new(SYNTHETIC_SERIAL).unwrap();
        let mut table = TrackerNames::default();
        assert_eq!(
            table.observe_serial(id(1), &serial, day(), |_| Ok(())),
            Some(1)
        );
        let marker = identifier_text(id(1));
        let debug = format!("{table:?} {serial:?}");
        for private in [&marker, SYNTHETIC_SERIAL] {
            assert!(!debug.contains(private));
        }
        let with_serial = |number: u8| json!({"serial": SYNTHETIC_SERIAL, "number": number, "last_seen_utc": day().to_string()});
        let with_id = |number: u8| json!({"id": marker, "number": number, "last_seen_utc": day().to_string()});
        let invalid = [
            json!({"schema": 3, "next": 3, "rows": [with_serial(1)]}),
            json!({"schema": 2, "next": 3, "rows": [with_serial(1), with_serial(2)]}),
            json!({"schema": 2, "next": 3, "rows": [with_id(1), with_id(2)]}),
            json!({"schema": 2, "next": 3, "rows": [{"number": 1, "last_seen_utc": day().to_string()}]}),
            json!({"schema": 2, "next": 3, "rows": [{"serial": " ", "number": 1, "last_seen_utc": day().to_string()}]}),
        ];
        for data in invalid {
            let error = TrackerNames::from_json(data.to_string().as_bytes()).unwrap_err();
            let debug = format!("{error} {error:?}");
            for private in [&marker, SYNTHETIC_SERIAL] {
                assert!(!debug.contains(private));
            }
        }
    }
}
