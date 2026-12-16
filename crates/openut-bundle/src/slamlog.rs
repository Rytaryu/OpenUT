//! Streaming, I/O-free summaries of the five documented SLAM map log forms.

use std::collections::BTreeMap;
use std::fmt;

use crate::{Date, MAX_LINE_BYTES, TimeConfig, TimeParser};

/// Reads the elapsed seconds at the start of a physical SLAM log line.
/// This value only orders files; it is never a wall-clock timestamp.
pub fn leading_seconds(line: &str) -> Option<f64> {
    let (seconds, _) = line.strip_prefix('[')?.split_once(']')?;
    let seconds = seconds.trim_start_matches([' ', '\t']);
    if seconds.is_empty()
        || !seconds
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        return None;
    }
    let seconds: f64 = seconds.parse().ok()?;
    (seconds.is_finite() && seconds >= 0.0).then_some(seconds)
}

/// Shared by all devices/files in one command so aliases remain consistent.
#[derive(Default)]
pub struct MapAliases {
    aliases: BTreeMap<String, String>,
}

impl MapAliases {
    pub fn new() -> Self {
        Self::default()
    }

    fn alias(&mut self, id: &str) -> String {
        if let Some(alias) = self.aliases.get(id) {
            return alias.clone();
        }
        let mut number = self.aliases.len();
        let mut letters = Vec::new();
        loop {
            letters.push(b'A' + (number % 26) as u8);
            if number < 26 {
                break;
            }
            number = number / 26 - 1;
        }
        letters.reverse();
        let alias = format!("MAP-{}", String::from_utf8(letters).expect("ASCII alias"));
        self.aliases.insert(id.to_owned(), alias.clone());
        alias
    }
}

impl fmt::Debug for MapAliases {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MapAliases")
            .field("count", &self.aliases.len())
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MapRole {
    Host,
    Client,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MapCounts {
    pub kf: u64,
    pub mp: u64,
    /// Documented last_t is the read time; no line-prefix format is assumed.
    pub at: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SavedMap {
    pub kf: u64,
    pub mp: u64,
    pub at: Option<String>,
    pub order: u64,
}

/// A partial log may have MapInfo/PrepareLoadMap without any map identifier.
/// Different map records between end markers have the same session number.
#[derive(Clone, Debug, PartialEq)]
pub struct MapSession {
    pub device_index: u32,
    pub session: u64,
    pub role: Option<MapRole>,
    pub map: Option<String>,
    pub map_created: Option<String>,
    pub loaded: Option<MapCounts>,
    pub saved: Option<SavedMap>,
    pub fov_first: Option<f64>,
    pub fov_last: Option<f64>,
    pub matched_first: Option<String>,
    pub matched_last: Option<String>,
}

impl MapSession {
    fn new(device_index: u32, session: u64, role: Option<MapRole>) -> Self {
        Self {
            device_index,
            session,
            role,
            map: None,
            map_created: None,
            loaded: None,
            saved: None,
            fov_first: None,
            fov_last: None,
            matched_first: None,
            matched_last: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SlamStats {
    pub lines: u64,
    pub recognized: u64,
    pub unparsed: u64,
}

/// Feed arbitrary byte chunks. Records are emitted at session boundaries so map
/// references and the role remain consistent throughout one session.
/// `finish_file` ends a physical file without inventing a session boundary.
pub struct SlamParser<'a> {
    date: Date,
    device_index: u32,
    aliases: &'a mut MapAliases,
    partial: Vec<u8>,
    discarding: bool,
    first_line: bool,
    stats: SlamStats,
    records: Vec<(MapKey, MapSession)>,
    before_map: Option<MapSession>,
    last_map: Option<usize>,
    session: u64,
    role: Option<MapRole>,
    ending: bool,
}

impl fmt::Debug for SlamParser<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SlamParser")
            .field("device_index", &self.device_index)
            .field("stats", &self.stats)
            .field("session", &self.session)
            .finish_non_exhaustive()
    }
}

impl<'a> SlamParser<'a> {
    pub fn new(date: Date, device_index: u32, aliases: &'a mut MapAliases) -> Self {
        Self {
            date,
            device_index,
            aliases,
            partial: Vec::new(),
            discarding: false,
            first_line: true,
            stats: SlamStats::default(),
            records: Vec::new(),
            before_map: None,
            last_map: None,
            session: 0,
            role: None,
            ending: false,
        }
    }

    pub fn stats(&self) -> SlamStats {
        self.stats
    }

    pub fn push(&mut self, mut bytes: &[u8], mut emit: impl FnMut(MapSession)) {
        while !bytes.is_empty() {
            let newline = bytes.iter().position(|byte| *byte == b'\n');
            let length = newline.unwrap_or(bytes.len());
            if !self.discarding {
                if length <= MAX_LINE_BYTES.saturating_sub(self.partial.len()) {
                    self.partial.extend_from_slice(&bytes[..length]);
                } else {
                    self.partial.clear();
                    self.discarding = true;
                }
            }
            if let Some(newline) = newline {
                self.end_line(&mut emit);
                bytes = &bytes[newline + 1..];
            } else {
                break;
            }
        }
    }

    pub fn finish_file(&mut self, mut emit: impl FnMut(MapSession)) {
        if self.discarding || !self.partial.is_empty() {
            self.end_line(&mut emit);
        }
        self.first_line = true;
    }

    /// A different log folder belongs to a different tracker boot.
    pub fn finish_folder(&mut self, mut emit: impl FnMut(MapSession)) {
        self.finish_file(&mut emit);
        self.next_session(&mut emit);
    }

    pub fn finish(&mut self, mut emit: impl FnMut(MapSession)) {
        self.finish_file(&mut emit);
        self.flush(&mut emit);
    }

    fn end_line(&mut self, emit: &mut impl FnMut(MapSession)) {
        self.stats.lines = self.stats.lines.saturating_add(1);
        if self.discarding {
            self.discarding = false;
            self.first_line = false;
            self.stats.unparsed = self.stats.unparsed.saturating_add(1);
            return;
        }
        let line = std::mem::take(&mut self.partial);
        let line = if self.first_line {
            line.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&line)
        } else {
            &line
        };
        self.first_line = false;
        let Ok(line) = std::str::from_utf8(line) else {
            self.stats.unparsed = self.stats.unparsed.saturating_add(1);
            return;
        };
        match parse(line.trim(), self.date) {
            Some(Ok(event)) => {
                self.stats.recognized = self.stats.recognized.saturating_add(1);
                self.apply(event, emit);
            }
            Some(Err(())) => self.stats.unparsed = self.stats.unparsed.saturating_add(1),
            None => {}
        }
    }

    fn flush(&mut self, emit: &mut impl FnMut(MapSession)) {
        for (_, mut record) in self.records.drain(..) {
            record.role = self.role;
            emit(record);
        }
        if let Some(mut record) = self.before_map.take() {
            record.role = self.role;
            emit(record);
        }
        self.last_map = None;
    }

    fn info_record(&mut self) -> &mut MapSession {
        if let Some(index) = self.last_map {
            &mut self.records[index].1
        } else {
            self.before_map
                .get_or_insert_with(|| MapSession::new(self.device_index, self.session, self.role))
        }
    }

    fn next_session(&mut self, emit: &mut impl FnMut(MapSession)) {
        self.flush(emit);
        self.session = self.session.saturating_add(1);
        self.role = None;
        self.ending = false;
    }

    fn apply(&mut self, event: Event, emit: &mut impl FnMut(MapSession)) {
        if self.ending && matches!(event, Event::Prepare | Event::Load(_) | Event::Info { .. }) {
            self.next_session(emit);
        }
        match event {
            Event::End => {
                self.info_record();
                self.ending = true;
            }
            Event::Prepare => {
                if !self.records.is_empty() {
                    self.next_session(emit);
                }
                self.role = Some(MapRole::Client);
                self.info_record().role = Some(MapRole::Client);
            }
            Event::Info { fov, matched } => {
                let current = self.info_record();
                current.fov_first.get_or_insert(fov);
                current.fov_last = Some(fov);
                current.matched_first.get_or_insert_with(|| matched.clone());
                current.matched_last = Some(matched);
            }
            Event::Load(map) => {
                let key = self.map_key(&map);
                if self.records.iter().any(|(previous, record)| {
                    record.saved.is_some() || (*previous == key && record.loaded.is_some())
                }) {
                    self.next_session(emit);
                }
                let record = self.select_map(&map, key);
                record.loaded = Some(MapCounts {
                    kf: map.kf,
                    mp: map.mp,
                    at: map.read_at,
                });
            }
            Event::Save(map, order) => {
                let key = self.map_key(&map);
                self.select_map(&map, key).saved = Some(SavedMap {
                    kf: map.kf,
                    mp: map.mp,
                    at: None,
                    order,
                });
            }
        }
    }

    fn map_key(&mut self, map: &ParsedMap) -> MapKey {
        // Aliases are injective for raw IDs, including across files/devices.
        MapKey {
            alias: self.aliases.alias(&map.id),
            created_raw: map.created_raw.clone(),
        }
    }

    fn select_map(&mut self, map: &ParsedMap, key: MapKey) -> &mut MapSession {
        let index =
            self.records
                .iter()
                .position(|(previous, _)| *previous == key)
                .unwrap_or_else(|| {
                    let mut record = self.before_map.take().unwrap_or_else(|| {
                        MapSession::new(self.device_index, self.session, self.role)
                    });
                    record.map = Some(key.alias.clone());
                    record.map_created = map.created.clone();
                    self.records.push((key, record));
                    self.records.len() - 1
                });
        self.last_map = Some(index);
        &mut self.records[index].1
    }
}

#[derive(PartialEq)]
struct MapKey {
    alias: String,
    created_raw: String,
}

struct ParsedMap {
    id: String,
    kf: u64,
    mp: u64,
    created_raw: String,
    created: Option<String>,
    read_at: Option<String>,
}

enum Event {
    Load(ParsedMap),
    Save(ParsedMap, u64),
    Info { fov: f64, matched: String },
    Prepare,
    End,
}

fn parse(line: &str, date: Date) -> Option<Result<Event, ()>> {
    if let Some((_, suffix)) = line.split_once("[LoadMapsInMultiMap]") {
        // Other messages in this family contain database paths, not map metrics.
        let suffix = suffix.trim();
        return suffix
            .strip_prefix("map id:")
            .map(|suffix| parse_map(suffix, date, false).map(|(map, _)| Event::Load(map)));
    }
    if let Some((_, suffix)) = line.split_once("[SaveMapsInMultiMap]") {
        return Some(
            suffix
                .trim()
                .strip_prefix("id:")
                .ok_or(())
                .and_then(|suffix| parse_map(suffix, date, true))
                .map(|(map, order)| Event::Save(map, order)),
        );
    }
    if let Some((_, suffix)) = line.split_once("[MapInfo]:") {
        return Some(parse_info(suffix));
    }
    if let Some((_, suffix)) = line.split_once("[PrepareLoadMap]") {
        return Some(
            (suffix.trim() == "Has received host map UUID.")
                .then_some(Event::Prepare)
                .ok_or(()),
        );
    }
    if let Some((_, suffix)) = line.split_once("[INFO]") {
        let suffix = suffix.trim();
        if suffix
            .strip_prefix("Saving Room Setup")
            .is_some_and(|tail| tail.is_empty() || tail.starts_with([' ', '.']))
        {
            return Some(Ok(Event::End));
        }
    }
    None
}

fn parse_map(text: &str, date: Date, saved: bool) -> Result<(ParsedMap, u64), ()> {
    let fields: Vec<_> = text.split(',').map(str::trim).collect();
    if fields.len() != if saved { 6 } else { 5 } {
        return Err(());
    }
    let id = fields[0];
    if id.is_empty()
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(());
    }
    let value =
        |index: usize, name: &str| fields[index].strip_prefix(name).map(str::trim).ok_or(());
    let kf = unsigned(value(1, "kf:")?)?;
    let mp = unsigned(value(2, "mp:")?)?;
    let created_raw = value(3, "t:")?;
    let created = map_time(created_raw, date).ok();
    let read_at = map_time(value(4, "last_t:")?, date).ok();
    let order = if saved {
        unsigned(value(5, "order:")?)?
    } else {
        0
    };
    Ok((
        ParsedMap {
            id: id.to_owned(),
            kf,
            mp,
            created_raw: created_raw.to_owned(),
            created,
            read_at,
        },
        order,
    ))
}

fn unsigned(text: &str) -> Result<u64, ()> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(());
    }
    text.parse().map_err(|_| ())
}

fn map_time(text: &str, date: Date) -> Result<String, ()> {
    TimeParser::new(TimeConfig {
        date,
        utc_offset_minutes: 0,
    })
    .parse(text)
    .map_err(|_| ())?;
    // Only the documented month/day shape is accepted, not numeric/full-date time.
    if text.len() != 18 || text.as_bytes().get(2) != Some(&b'-') {
        return Err(());
    }
    let month_day = text.get(..5).ok_or(())?;
    let current = format!("{:02}-{:02}", date.month, date.day);
    let year = if month_day > current.as_str() {
        date.year.checked_sub(1).ok_or(())?
    } else {
        date.year
    };
    Ok(format!("{year:04}-{text}"))
}

fn parse_info(text: &str) -> Result<Event, ()> {
    let text = text.trim().strip_prefix("FOV:").ok_or(())?.trim();
    let (fov, text) = text.split_once('%').ok_or(())?;
    let fov: f64 = fov.trim().parse().map_err(|_| ())?;
    if !fov.is_finite() || !(0.0..=100.0).contains(&fov) {
        return Err(());
    }
    let text = text.trim().strip_prefix("isNew:").ok_or(())?;
    let (new, matched) = text.split_once("matched:").ok_or(())?;
    if !matches!(new.trim(), "0" | "1") {
        return Err(());
    }
    let matched = matched.trim();
    if matched.len() != 14 || !matched.bytes().all(|byte| matches!(byte, b'0' | b'1')) {
        return Err(());
    }
    Ok(Event::Info {
        fov,
        matched: matched.to_owned(),
    })
}
