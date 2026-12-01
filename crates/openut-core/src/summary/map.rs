//! Tracker map evidence and the local-day intervals derived from server records.

use std::collections::BTreeMap;

use crate::event::{Event, MapCreationKind, Timed};
use crate::time::{LocalClock, LogDate, LogTime, UtcOffset};

const MIDNIGHT: LocalClock = LocalClock {
    hour: 0,
    minute: 0,
    second: 0,
    millisecond: 0,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum MapState {
    #[default]
    Unknown,
    Building,
    Ready,
    None,
}

impl MapState {
    fn from_host(has_map: bool) -> Self {
        if has_map { Self::Ready } else { Self::None }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct MapInterval {
    pub from: String,
    pub state: MapState,
    pub created_at: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct MapSummary {
    pub created_at: Option<String>,
    pub age_days: Option<i64>,
    pub source: &'static str,
    pub state: MapState,
    pub starts: u64,
    pub setups: u64,
    pub cancels: u64,
    pub intervals: Vec<MapInterval>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct CreationTime {
    date: LogDate,
    clock: LocalClock,
}

impl CreationTime {
    fn new(at: LogTime, offset: UtcOffset) -> Self {
        let (date, mut clock) = at.to_local(offset);
        clock.millisecond = 0;
        Self { date, clock }
    }

    fn format(self) -> String {
        let LocalClock {
            hour,
            minute,
            second,
            ..
        } = self.clock;
        format!("{} {hour:02}:{minute:02}:{second:02}", self.date)
    }
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
struct MapValue {
    state: MapState,
    created_at: Option<CreationTime>,
}

impl MapValue {
    fn age_days(self, date: LogDate) -> Option<i64> {
        if self.state != MapState::Ready {
            return None;
        }
        Some(date.days_since_epoch()? - self.created_at?.date.days_since_epoch()?)
    }
}

struct Period {
    // `None` is the carried value at the start of an observed day.
    at: Option<LogTime>,
    from: LocalClock,
    value: MapValue,
}

struct MapDay {
    starts: u64,
    setups: u64,
    cancels: u64,
    periods: Vec<Period>,
}

impl MapDay {
    fn new(value: MapValue) -> Self {
        Self {
            starts: 0,
            setups: 0,
            cancels: 0,
            periods: vec![Period {
                at: None,
                from: MIDNIGHT,
                value,
            }],
        }
    }

    fn record(&mut self, at: LogTime, from: LocalClock, value: MapValue, marks_end: bool) {
        let next = Period {
            at: Some(at),
            from,
            value,
        };
        if let Some(last) = self.periods.last_mut() {
            if last.at == Some(at) || (last.at.is_none() && from == MIDNIGHT) {
                *last = next;
                return;
            }
            // A repeated End still anchors the next timestamp report to this instant.
            if last.value == value && !marks_end {
                return;
            }
        }
        self.periods.push(next);
    }

    fn summary(&self, date: LogDate) -> MapSummary {
        let mut intervals = Vec::new();
        let mut previous = None;
        for period in &self.periods {
            if previous == Some(period.value) {
                continue;
            }
            previous = Some(period.value);
            intervals.push(MapInterval {
                from: format!("{date} {}", period.from),
                state: period.value.state,
                created_at: period.value.created_at.map(CreationTime::format),
            });
        }
        let latest = previous.unwrap_or_default();
        MapSummary {
            created_at: latest.created_at.map(CreationTime::format),
            age_days: latest.age_days(date),
            source: "hub_log",
            state: latest.state,
            starts: self.starts,
            setups: self.setups,
            cancels: self.cancels,
            intervals,
        }
    }
}

#[derive(Clone, Copy)]
struct PendingEnd {
    date: LogDate,
    at: LogTime,
}

#[derive(Default)]
pub(super) struct MapHistory {
    value: MapValue,
    last_host_has_map: Option<bool>,
    pending_end: Option<PendingEnd>,
    days: BTreeMap<LogDate, MapDay>,
}

impl MapHistory {
    pub(super) fn observe(&mut self, date: LogDate) {
        self.days
            .entry(date)
            .or_insert_with(|| MapDay::new(self.value));
    }

    pub(super) fn event(&mut self, timed: &Timed, logged_offset: UtcOffset, wait_s: u64) {
        let (date, clock) = timed.at.to_local(timed.offset);
        let Some(day) = self.days.get_mut(&date) else {
            return;
        };
        let mut marks_end = false;
        match timed.event {
            Event::MapCreation { kind } => {
                self.value.state = match kind {
                    MapCreationKind::Start => {
                        day.starts = day.starts.saturating_add(1);
                        MapState::Building
                    }
                    MapCreationKind::End => {
                        day.setups = day.setups.saturating_add(1);
                        self.value.created_at = None;
                        self.pending_end = Some(PendingEnd { date, at: timed.at });
                        marks_end = true;
                        MapState::Ready
                    }
                    MapCreationKind::Cancel => {
                        day.cancels = day.cancels.saturating_add(1);
                        self.last_host_has_map
                            .map_or(MapState::Unknown, MapState::from_host)
                    }
                };
            }
            Event::MapCreationTime { at } => {
                self.value.created_at = at.map(|at| CreationTime::new(at, logged_offset));
                if let Some(created_at) = self.value.created_at
                    && let Some(end) = self.pending_end.take()
                    && end.at <= timed.at
                    && super::elapsed_ms(end.at, timed.at) <= wait_s.saturating_mul(1_000)
                {
                    self.backfill(end, created_at);
                    return;
                }
            }
            Event::Status {
                host: true,
                has_map: Some(has_map),
                ..
            } => {
                self.last_host_has_map = Some(has_map);
                if self.value.state == MapState::Building {
                    return;
                }
                self.value.state = MapState::from_host(has_map);
            }
            _ => return,
        }
        day.record(timed.at, clock, self.value, marks_end);
    }

    pub(super) fn summary(&self, date: LogDate) -> MapSummary {
        self.days.get(&date).map_or_else(
            || MapDay::new(MapValue::default()).summary(date),
            |day| day.summary(date),
        )
    }

    pub(super) fn discard(&mut self, date: LogDate) {
        self.days.remove(&date);
    }

    fn backfill(&mut self, end: PendingEnd, created_at: CreationTime) {
        for (&date, day) in self.days.range_mut(end.date..) {
            for period in &mut day.periods {
                if date > end.date || period.at.is_some_and(|at| at >= end.at) {
                    period.value.created_at = Some(created_at);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_post_midnight_timestamp_can_complete_the_prior_days_end_interval() {
        let first = LogDate {
            year: 2026,
            month: 11,
            day: 27,
        };
        let next = LogDate { day: 28, ..first };
        let offset = UtcOffset(540);
        let end = LogTime::from_local(first, 23, 59, 59, 999, offset).unwrap();
        let saved_at = LogTime::from_local(first, 23, 59, 59, 0, offset).unwrap();
        let read = LogTime::from_local(next, 0, 0, 0, 1, offset).unwrap();
        let mut history = MapHistory::default();
        history.observe(first);
        history.event(
            &Timed {
                at: end,
                offset,
                event: Event::MapCreation {
                    kind: MapCreationKind::End,
                },
            },
            offset,
            10,
        );
        history.observe(next);
        assert!(history.summary(first).created_at.is_none());
        assert!(history.summary(next).created_at.is_none());

        history.event(
            &Timed {
                at: read,
                offset,
                event: Event::MapCreationTime { at: Some(saved_at) },
            },
            offset,
            10,
        );

        let earlier = history.summary(first);
        assert_eq!(earlier.age_days, Some(0));
        assert_eq!(earlier.intervals.len(), 2);
        assert_eq!(earlier.intervals[1].from, "2026-11-27 23:59:59.999");
        assert_eq!(
            earlier.intervals[1].created_at.as_deref(),
            Some("2026-11-27 23:59:59")
        );
        let later = history.summary(next);
        assert_eq!(later.age_days, Some(1));
        assert_eq!(later.setups, 0);
        assert_eq!(later.intervals.len(), 1);
        assert_eq!(later.intervals[0].from, "2026-11-28 00:00:00.000");
        assert_eq!(later.created_at, earlier.created_at);
    }
}
