//! Pure, local-calendar night/day aggregation. All numeric instants are absolute
//! epoch microseconds; callers perform file discovery and JSON decoding.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::loss::LossReport;
use crate::{Date, MapRole, MapSession, TimeBase, TimeConfig, TimeParser};

const SECOND: i64 = 1_000_000;
const DAY: i64 = 86_400 * SECOND;
const NOON: i64 = DAY / 2;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NightConfig {
    pub date: Date,
    pub utc_offset_minutes: i16,
    pub clock_offset_s: f64,
    pub map_match_s: f64,
}

impl NightConfig {
    pub fn new(date: Date) -> Self {
        Self {
            date,
            utc_offset_minutes: 0,
            clock_offset_s: 0.0,
            map_match_s: 900.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TimeInterval {
    pub from: i64,
    pub to: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MapState {
    Ready,
    Building,
    None,
    Unknown,
}

impl MapState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Building => "building",
            Self::None => "none",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HubMapInterval {
    pub from: i64,
    pub to: i64,
    pub state: MapState,
    pub created_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DayTracker {
    pub slots: Vec<u32>,
    pub tracking_s: f64,
    pub lost_s: f64,
    pub losses: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DaySummary {
    pub date: Date,
    pub observed_until: i64,
    pub map_age_days: Option<i64>,
    pub map_intervals: Vec<HubMapInterval>,
    pub trackers: Vec<DayTracker>,
}

#[derive(Clone, PartialEq)]
pub struct NightDevice {
    pub device_index: u32,
    pub report: LossReport,
    pub tracking: Vec<TimeInterval>,
    pub maps: Vec<MapSession>,
}

impl fmt::Debug for NightDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NightDevice")
            .field("device_index", &self.device_index)
            .field("losses", &self.report.losses.len())
            .field("tracking_intervals", &self.tracking.len())
            .field("map_records", &self.maps.len())
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Basis {
    Night,
    Day,
}

impl Basis {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Night => "night",
            Self::Day => "day",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MapCheck {
    Matched,
    Mismatch,
    HubOnly,
}

impl MapCheck {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Matched => "matched",
            Self::Mismatch => "mismatch",
            Self::HubOnly => "hub_only",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Exclusion {
    Building,
    NoMap,
    UnknownMap,
    NoSummary,
    MapMismatch,
    Unverified,
    MapChanged,
}

impl Exclusion {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Building => "building",
            Self::NoMap => "no_map",
            Self::UnknownMap => "unknown_map",
            Self::NoSummary => "no_summary",
            Self::MapMismatch => "map_mismatch",
            Self::Unverified => "unverified",
            Self::MapChanged => "map_changed",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct NightRow {
    pub basis: Basis,
    /// Serialized as `night` or `day` according to basis.
    pub date: Date,
    pub from: i64,
    pub to: i64,
    pub device_index: Option<u32>,
    pub slots: Vec<u32>,
    pub role: Option<MapRole>,
    pub map_state: MapState,
    pub map_created_hub: Option<i64>,
    pub map_age_days: Option<i64>,
    pub map_check: MapCheck,
    pub map_created_tracker: Option<i64>,
    pub comparable: bool,
    pub excluded: Option<Exclusion>,
    pub kf_loaded: Option<u64>,
    pub mp_loaded: Option<u64>,
    pub kf_saved: Option<u64>,
    pub mp_saved: Option<u64>,
    pub fov_first: Option<f64>,
    pub fov_last: Option<f64>,
    pub tracking_s: f64,
    pub lost_s: f64,
    pub lost_per_hour_s: Option<f64>,
    pub losses: u64,
    /// Daily summaries cannot recover loss kinds or chains.
    pub by_kind: Option<BTreeMap<&'static str, u64>>,
    pub longest_chain_s: Option<f64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NightError {
    InvalidConfig,
    InvalidInterval,
    InvalidSummary,
    RelativeTime,
    TimeOverflow,
}

impl fmt::Display for NightError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidConfig => "invalid night configuration",
            Self::InvalidInterval => "invalid time interval",
            Self::InvalidSummary => "invalid daily summary",
            Self::RelativeTime => "night requires absolute timestamps",
            Self::TimeOverflow => "night timestamp overflow",
        })
    }
}

impl std::error::Error for NightError {}

/// The half-open night is local noon through the following local noon. Tracker
/// clock correction is applied here exactly once, never to hub summaries.
pub fn night_rows(
    config: NightConfig,
    summaries: &[DaySummary],
    devices: &[NightDevice],
) -> Result<Vec<NightRow>, NightError> {
    let midnight = midnight(config.date, config.utc_offset_minutes)?;
    let from = add(midnight, NOON)?;
    let to = add(from, DAY)?;
    let offset = micros(config.clock_offset_s, false)?;
    let map_match = micros(config.map_match_s, true)?;
    let segments = hub_segments(summaries, from, to, config.utc_offset_minutes)?;
    let changed = segments
        .iter()
        .any(|segment| matches!(segment.map.state, MapState::Building | MapState::None));
    let mut rows = Vec::new();
    for device in devices {
        validate_device(device, offset)?;
        let records = place_maps(device, &segments, config, offset, map_match)?;
        let role = records
            .iter()
            .any(|record| record.map.role == Some(MapRole::Client))
            .then_some(MapRole::Client);
        for (index, segment) in segments.iter().enumerate() {
            let mut row = empty_row(Basis::Night, config.date, segment.map.from, segment.map.to);
            row.device_index = Some(device.device_index);
            row.role = role;
            row.map_state = segment.map.state;
            row.excluded = if segment.missing {
                Some(Exclusion::NoSummary)
            } else {
                state_exclusion(segment.map.state, segment.map.created_at)
            };
            if row.excluded.is_none() {
                row.map_created_hub = segment.map.created_at;
                row.map_age_days = segment
                    .map
                    .created_at
                    .map(|created| night_age(from, created, config.utc_offset_minutes))
                    .transpose()?;
            }
            let selection = select_map(&records, index, row.map_created_hub, map_match);
            if let Some(record) = selection.loaded {
                row.kf_loaded = record.loaded.as_ref().map(|loaded| loaded.kf);
                row.mp_loaded = record.loaded.as_ref().map(|loaded| loaded.mp);
                row.fov_first = record.fov_first.filter(|value| value.is_finite());
            }
            if let Some(record) = selection.saved {
                row.kf_saved = record.saved.as_ref().map(|saved| saved.kf);
                row.mp_saved = record.saved.as_ref().map(|saved| saved.mp);
                row.fov_last = record.fov_last.filter(|value| value.is_finite());
            }
            row.map_created_tracker = selection.created;
            row.map_check = selection.check;
            if row.excluded.is_none() {
                row.excluded = match row.map_check {
                    MapCheck::Mismatch => Some(Exclusion::MapMismatch),
                    MapCheck::HubOnly if changed => Some(Exclusion::Unverified),
                    _ => None,
                };
            }
            row.comparable = row.excluded.is_none();
            aggregate(device, offset, &mut row)?;
            rows.push(row);
        }
    }
    Ok(rows)
}

/// Day summaries are indivisible: their totals cannot be split at noon or at a
/// map change. Loss kinds and chain durations are therefore unavailable.
pub fn day_rows(
    date: Date,
    utc_offset_minutes: i16,
    summary: &DaySummary,
) -> Result<Vec<NightRow>, NightError> {
    if summary.date != date {
        return Err(NightError::InvalidSummary);
    }
    validate_summary(summary, utc_offset_minutes)?;
    let from = midnight(date, utc_offset_minutes)?;
    let mut rows = Vec::new();
    for tracker in &summary.trackers {
        if ![tracker.tracking_s, tracker.lost_s]
            .into_iter()
            .all(|value| value.is_finite() && value >= 0.0)
        {
            return Err(NightError::InvalidSummary);
        }
        let mut row = empty_row(Basis::Day, date, from, summary.observed_until);
        row.slots = tracker.slots.clone();
        row.excluded = if summary.map_intervals.len() > 1 {
            Some(Exclusion::MapChanged)
        } else if let Some(map) = summary.map_intervals.first() {
            row.map_state = map.state;
            let excluded = state_exclusion(map.state, map.created_at);
            if excluded.is_none() {
                row.map_created_hub = map.created_at;
                row.map_age_days = summary.map_age_days;
            }
            excluded
        } else {
            Some(Exclusion::UnknownMap)
        };
        row.comparable = row.excluded.is_none();
        row.tracking_s = tracker.tracking_s;
        row.lost_s = tracker.lost_s;
        row.losses = tracker.losses;
        row.lost_per_hour_s = rate(row.lost_s, row.tracking_s);
        rows.push(row);
    }
    Ok(rows)
}

fn empty_row(basis: Basis, date: Date, from: i64, to: i64) -> NightRow {
    NightRow {
        basis,
        date,
        from,
        to,
        device_index: None,
        slots: Vec::new(),
        role: None,
        map_state: MapState::Unknown,
        map_created_hub: None,
        map_age_days: None,
        map_check: MapCheck::HubOnly,
        map_created_tracker: None,
        comparable: false,
        excluded: None,
        kf_loaded: None,
        mp_loaded: None,
        kf_saved: None,
        mp_saved: None,
        fov_first: None,
        fov_last: None,
        tracking_s: 0.0,
        lost_s: 0.0,
        lost_per_hour_s: None,
        losses: 0,
        by_kind: None,
        longest_chain_s: None,
    }
}

fn state_exclusion(state: MapState, created: Option<i64>) -> Option<Exclusion> {
    match state {
        MapState::Ready if created.is_some() => None,
        MapState::Building => Some(Exclusion::Building),
        MapState::None => Some(Exclusion::NoMap),
        MapState::Ready | MapState::Unknown => Some(Exclusion::UnknownMap),
    }
}

#[derive(Clone, Copy)]
struct HubSegment {
    map: HubMapInterval,
    missing: bool,
}

fn hub_segments(
    summaries: &[DaySummary],
    from: i64,
    to: i64,
    utc_offset: i16,
) -> Result<Vec<HubSegment>, NightError> {
    let mut days = Vec::new();
    let mut boundaries = BTreeSet::from([from, to]);
    let mut dates = BTreeSet::new();
    for summary in summaries {
        validate_summary(summary, utc_offset)?;
        if !dates.insert(summary.date) {
            return Err(NightError::InvalidSummary);
        }
        let start = midnight(summary.date, utc_offset)?;
        days.push((summary, start));
        for boundary in [start, summary.observed_until] {
            if from < boundary && boundary < to {
                boundaries.insert(boundary);
            }
        }
        for map in &summary.map_intervals {
            for boundary in [map.from, map.to] {
                if from < boundary && boundary < to {
                    boundaries.insert(boundary);
                }
            }
        }
    }
    let bounds: Vec<_> = boundaries.into_iter().collect();
    let mut segments: Vec<HubSegment> = Vec::new();
    for pair in bounds.windows(2) {
        let (begin, end) = (pair[0], pair[1]);
        let summary = days
            .iter()
            .find(|(summary, start)| *start <= begin && begin < summary.observed_until)
            .map(|(summary, _)| *summary);
        let found = summary.and_then(|summary| {
            summary
                .map_intervals
                .iter()
                .find(|map| map.from <= begin && end <= map.to)
        });
        let map = found.copied().unwrap_or(HubMapInterval {
            from: begin,
            to: end,
            state: MapState::Unknown,
            created_at: None,
        });
        let segment = HubSegment {
            map: HubMapInterval {
                from: begin,
                to: end,
                ..map
            },
            missing: summary.is_none(),
        };
        if let Some(previous) = segments.last_mut().filter(|previous| {
            previous.map.to == begin
                && previous.missing == segment.missing
                && previous.map.state == segment.map.state
                && previous.map.created_at == segment.map.created_at
        }) {
            previous.map.to = end;
        } else {
            segments.push(segment);
        }
    }
    Ok(segments)
}

fn validate_summary(summary: &DaySummary, utc_offset: i16) -> Result<(), NightError> {
    let start = midnight(summary.date, utc_offset)?;
    let end = add(start, DAY)?;
    if summary.observed_until < start || summary.observed_until > end {
        return Err(NightError::InvalidSummary);
    }
    let mut previous = start;
    for map in &summary.map_intervals {
        if map.from < previous
            || map.to < map.from
            || map.from < start
            || map.to > summary.observed_until
        {
            return Err(NightError::InvalidSummary);
        }
        previous = map.to;
    }
    Ok(())
}

fn validate_device(device: &NightDevice, offset: i64) -> Result<(), NightError> {
    for span in &device.tracking {
        if span.to < span.from {
            return Err(NightError::InvalidInterval);
        }
        add(span.from, offset)?;
        add(span.to, offset)?;
    }
    for loss in &device.report.losses {
        if loss.start.base != TimeBase::Absolute || loss.end.base != TimeBase::Absolute {
            return Err(NightError::RelativeTime);
        }
        if loss.end.micros < loss.start.micros {
            return Err(NightError::InvalidInterval);
        }
        add(loss.start.micros, offset)?;
        add(loss.end.micros, offset)?;
    }
    Ok(())
}

fn aggregate(device: &NightDevice, offset: i64, row: &mut NightRow) -> Result<(), NightError> {
    let mut tracking: Vec<_> = device
        .tracking
        .iter()
        .map(|span| {
            Ok((
                add(span.from, offset)?.max(row.from),
                add(span.to, offset)?.min(row.to),
            ))
        })
        .collect::<Result<_, NightError>>()?;
    tracking.sort_unstable();
    let mut total = 0_i128;
    let mut previous_end = row.from;
    for (from, to) in tracking {
        let from = from.max(previous_end);
        if to > from {
            total += i128::from(to) - i128::from(from);
            previous_end = to;
        }
    }
    row.tracking_s = total as f64 / SECOND as f64;
    let mut lost = 0_i128;
    let mut chains: BTreeMap<(u64, u64), i128> = BTreeMap::new();
    let mut by_kind = BTreeMap::new();
    for loss in &device.report.losses {
        let from = add(loss.start.micros, offset)?;
        let to = add(loss.end.micros, offset)?;
        let overlap = (i128::from(to.min(row.to)) - i128::from(from.max(row.from))).max(0);
        lost += overlap;
        *chains.entry((loss.session, loss.chain)).or_default() += overlap;
        if row.from <= from && from < row.to {
            row.losses += 1;
            *by_kind.entry(loss.kind.as_str()).or_default() += 1;
        }
    }
    row.lost_s = lost as f64 / SECOND as f64;
    row.longest_chain_s = Some(chains.values().copied().max().unwrap_or(0) as f64 / SECOND as f64);
    row.by_kind = Some(by_kind);
    row.lost_per_hour_s = rate(row.lost_s, row.tracking_s);
    Ok(())
}

fn rate(lost: f64, tracking: f64) -> Option<f64> {
    (tracking > 0.0)
        .then(|| lost / tracking * 3600.0)
        .filter(|value| value.is_finite())
}

fn micros(seconds: f64, nonnegative: bool) -> Result<i64, NightError> {
    let value = (seconds * SECOND as f64).round();
    if !value.is_finite()
        || (nonnegative && seconds < 0.0)
        || value >= i64::MAX as f64
        || value < i64::MIN as f64
    {
        return Err(NightError::InvalidConfig);
    }
    Ok(value as i64)
}

fn midnight(date: Date, utc_offset_minutes: i16) -> Result<i64, NightError> {
    if i32::from(utc_offset_minutes).abs() > 23 * 60 + 59 {
        return Err(NightError::InvalidConfig);
    }
    TimeParser::new(TimeConfig {
        date,
        utc_offset_minutes,
    })
    .parse(&format!("{date} 00:00:00"))
    .map(|time| time.micros)
    .map_err(|_| NightError::InvalidConfig)
}

fn add(time: i64, offset: i64) -> Result<i64, NightError> {
    time.checked_add(offset).ok_or(NightError::TimeOverflow)
}

fn night_age(night_from: i64, created: i64, utc_offset: i16) -> Result<i64, NightError> {
    let shift = i128::from(utc_offset) * 60 * i128::from(SECOND) - i128::from(NOON);
    let night_day = (i128::from(night_from) + shift).div_euclid(i128::from(DAY));
    let created_day = (i128::from(created) + shift).div_euclid(i128::from(DAY));
    i64::try_from(night_day - created_day).map_err(|_| NightError::TimeOverflow)
}

struct PlacedMap<'a> {
    map: &'a MapSession,
    created: i64,
    loaded_at: Option<i64>,
    row: Option<usize>,
    ambiguous: bool,
}

fn place_maps<'a>(
    device: &'a NightDevice,
    segments: &[HubSegment],
    config: NightConfig,
    offset: i64,
    tolerance: i64,
) -> Result<Vec<PlacedMap<'a>>, NightError> {
    // SLAM and CSV session numbers have unrelated boundaries. Only the record's
    // loaded.at assigns it to a row; timeless records follow the stable-night rule.
    let from = segments.first().expect("nonempty night").map.from;
    let to = segments.last().expect("nonempty night").map.to;
    let changed = segments
        .iter()
        .any(|segment| matches!(segment.map.state, MapState::Building | MapState::None));
    let ready: Vec<_> = segments
        .iter()
        .enumerate()
        .filter(|(_, segment)| {
            segment.map.state == MapState::Ready && segment.map.created_at.is_some()
        })
        .collect();
    let hub_created: BTreeSet<_> = ready
        .iter()
        .filter_map(|(_, segment)| segment.map.created_at)
        .collect();
    let timeless_row = if !changed && hub_created.len() == 1 {
        ready.last().map(|(index, _)| *index)
    } else {
        None
    };
    let mut records = Vec::new();
    for map in &device.maps {
        if map.device_index != device.device_index {
            continue;
        }
        let Some(created) = map
            .map_created
            .as_deref()
            .and_then(|text| map_time(text, config))
        else {
            continue;
        };
        let created = add(created, offset)?;
        let loaded_at = map
            .loaded
            .as_ref()
            .and_then(|loaded| loaded.at.as_deref())
            .and_then(|text| map_time(text, config))
            .map(|time| add(time, offset))
            .transpose()?;
        if loaded_at.is_some_and(|time| time < from || time >= to) {
            continue;
        }
        let row = loaded_at
            .and_then(|time| {
                segments
                    .iter()
                    .position(|segment| segment.map.from <= time && time < segment.map.to)
            })
            .or(timeless_row);
        records.push(PlacedMap {
            map,
            created,
            loaded_at,
            row,
            // Placement does not disambiguate overlapping creation-time
            // windows. Count distinct maps across this entire device/night.
            ambiguous: hub_created
                .iter()
                .filter(|&&hub| map_matches(created, hub, tolerance))
                .take(2)
                .count()
                > 1,
        });
    }
    Ok(records)
}

struct MapSelection<'a> {
    loaded: Option<&'a MapSession>,
    saved: Option<&'a MapSession>,
    created: Option<i64>,
    check: MapCheck,
}

fn map_matches(created: i64, hub: i64, tolerance: i64) -> bool {
    created <= hub && i128::from(hub) - i128::from(created) <= i128::from(tolerance)
}

fn select_map<'a>(
    records: &[PlacedMap<'a>],
    row: usize,
    hub: Option<i64>,
    tolerance: i64,
) -> MapSelection<'a> {
    let empty = |check, created| MapSelection {
        loaded: None,
        saved: None,
        created,
        check,
    };
    let Some(hub) = hub else {
        return empty(MapCheck::HubOnly, None);
    };
    let matches = |created| map_matches(created, hub, tolerance);
    // A misplaced timed record excludes that row even if another record matches.
    // Unplaced records may confirm a map but cannot prove a mismatch.
    if let Some(bad) = records
        .iter()
        .filter(|record| record.row == Some(row) && !matches(record.created))
        .map(|record| record.created)
        .min()
    {
        return empty(MapCheck::Mismatch, Some(bad));
    }
    let matched: Vec<_> = records
        .iter()
        .filter(|record| {
            !record.ambiguous
                && (record.row == Some(row) || record.row.is_none())
                && matches(record.created)
        })
        .collect();
    let Some(created) = matched.iter().map(|record| record.created).max() else {
        return empty(MapCheck::HubOnly, None);
    };
    MapSelection {
        loaded: select_metadata(&matched, false),
        saved: select_metadata(&matched, true),
        created: Some(created),
        check: MapCheck::Matched,
    }
}

fn select_metadata<'a>(records: &[&PlacedMap<'a>], saved: bool) -> Option<&'a MapSession> {
    let candidates: Vec<_> = records
        .iter()
        .copied()
        .filter(|record| {
            if saved {
                record.map.saved.is_some()
            } else {
                record.map.loaded.is_some()
            }
        })
        .collect();
    if candidates.len() == 1 {
        return Some(candidates[0].map);
    }
    if candidates.is_empty() || candidates.iter().any(|record| record.loaded_at.is_none()) {
        return None;
    }
    let time = if saved {
        candidates
            .iter()
            .filter_map(|record| record.loaded_at)
            .max()?
    } else {
        candidates
            .iter()
            .filter_map(|record| record.loaded_at)
            .min()?
    };
    let mut first = candidates
        .iter()
        .filter(|record| record.loaded_at == Some(time));
    let record = first.next()?;
    // Equal selection times are usable only when all three output fields
    // agree. Role, session IDs and the other metadata group are independent.
    let values = metadata_values(record.map, saved);
    first
        .all(|record| metadata_values(record.map, saved) == values)
        .then_some(record.map)
}

fn metadata_values(map: &MapSession, saved: bool) -> (Option<(u64, u64)>, Option<f64>) {
    if saved {
        (
            map.saved.as_ref().map(|values| (values.kf, values.mp)),
            map.fov_last.filter(|value| value.is_finite()),
        )
    } else {
        (
            map.loaded.as_ref().map(|values| (values.kf, values.mp)),
            map.fov_first.filter(|value| value.is_finite()),
        )
    }
}

fn map_time(text: &str, config: NightConfig) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.get(4) != Some(&b'-') || bytes.get(7) != Some(&b'-') || bytes.get(10) != Some(&b' ') {
        return None;
    }
    TimeParser::new(TimeConfig {
        date: config.date,
        utc_offset_minutes: config.utc_offset_minutes,
    })
    .parse(text)
    .ok()
    .map(|time| time.micros)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_rates_never_emit_infinity() {
        assert_eq!(rate(1.0e308, 1.0), None);
        assert_eq!(rate(1.0, f64::MIN_POSITIVE), None);
        assert_eq!(rate(1.0, 0.0), None);
        assert_eq!(rate(1.0, 2.0), Some(1800.0));
    }
}
