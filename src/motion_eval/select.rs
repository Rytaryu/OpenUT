use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use openut_space::Vec3;
use openut_space::estimate::Reference;
use serde::Serialize;

use crate::motion_record::{Pose, ReadError, ReadStats, Row};

use super::replay::{Context, Converted, Key, exceeds, speed};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Rejected {
    pub state: u64,
    pub gap: u64,
    pub unknown_transform: u64,
    pub position_jump: u64,
    pub speed: u64,
    pub hmd_distance: u64,
    pub coverage: u64,
    pub invalid_pose: u64,
}

impl Rejected {
    pub fn add(&mut self, other: &Self) {
        self.state += other.state;
        self.gap += other.gap;
        self.unknown_transform += other.unknown_transform;
        self.position_jump += other.position_jump;
        self.speed += other.speed;
        self.hmd_distance += other.hmd_distance;
        self.coverage += other.coverage;
        self.invalid_pose += other.invalid_pose;
    }
    fn rejected(&self) -> bool {
        self != &Self::default()
    }
    pub(super) fn mark(&mut self, flags: u16) {
        self.state += u64::from(flags & STATE != 0);
        self.gap += u64::from(flags & GAP != 0);
        self.unknown_transform += u64::from(flags & UNKNOWN != 0);
        self.position_jump += u64::from(flags & JUMP != 0);
        self.speed += u64::from(flags & SPEED != 0);
        self.hmd_distance += u64::from(flags & DISTANCE != 0);
        self.coverage += u64::from(flags & COVERAGE != 0);
        self.invalid_pose += u64::from(flags & INVALID != 0);
    }
}

const STATE: u16 = 1;
pub(super) const GAP: u16 = 2;
const UNKNOWN: u16 = 4;
const JUMP: u16 = 8;
const SPEED: u16 = 16;
const DISTANCE: u16 = 32;
pub(super) const COVERAGE: u16 = 64;
const INVALID: u16 = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GridWindow {
    pub slot: char,
    pub dev: u8,
    pub start_us: u64,
    pub end_us: u64,
}

#[derive(Clone, Debug, Default)]
struct Candidate {
    flags: u16,
    first: Option<u64>,
    last: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Selection {
    pub windows: BTreeMap<Key, Vec<GridWindow>>,
    pub rejected: BTreeMap<Key, Rejected>,
    pub stats: ReadStats,
    pub refit_skipped: u64,
}

/// Two streaming passes avoid retaining a night's coordinates: selection keeps
/// only a flag and two timestamps per grid cell; replay then masks valid cells.
pub fn select_windows(path: &Path, length_us: u64) -> Result<Vec<GridWindow>, ReadError> {
    Ok(select(path, length_us)?
        .windows
        .into_values()
        .flatten()
        .collect())
}

pub(crate) fn select(path: &Path, length_us: u64) -> Result<Selection, ReadError> {
    select_many(path, &[length_us])?
        .pop()
        .ok_or(ReadError::InvalidInput)
}

/// All horizons share conversion and truth checks; each keeps its exact grid.
pub(crate) fn select_many(path: &Path, lengths: &[u64]) -> Result<Vec<Selection>, ReadError> {
    select_many_with_refits(path, lengths, &[])
}

pub(crate) fn select_many_with_refits(
    path: &Path,
    lengths: &[u64],
    events: &[super::refit::Resolved],
) -> Result<Vec<Selection>, ReadError> {
    struct Grid {
        length_us: u64,
        spacing: u64,
        cells: BTreeMap<(Key, u64), Candidate>,
        gaps: BTreeSet<u64>,
    }
    let mut grids: Vec<_> = lengths
        .iter()
        .map(|&length_us| Grid {
            length_us,
            spacing: spacing_us(length_us),
            cells: BTreeMap::new(),
            gaps: BTreeSet::new(),
        })
        .collect();
    let mut reader = super::parallel::open(path)?;
    let mut context = Context::with_refits(events);
    let mut keys = BTreeSet::new();
    let mut previous = BTreeMap::new();
    let mut origin = None;
    let mut end = 0;
    for record in reader.by_ref() {
        let record = match record {
            Ok(record) => record,
            Err(ReadError::HeaderMismatch) => break,
            Err(error) => return Err(error),
        };
        let Some(t) = record.row.t() else { continue };
        let first = *origin.get_or_insert(t);
        end = t;
        context.observe_row(&record.row);
        let pose = if let Row::Pose(pose) = &record.row
            && let Some(dev) = pose.dev
        {
            let key = Key(pose.slot, dev);
            keys.insert(key);
            let value = context.convert(pose, record.space.as_deref(), false);
            let flags = pose_flags(
                pose,
                value.as_ref(),
                record.space.is_some(),
                previous.get(&key),
                context.hmd(t),
            );
            if let Some(value) = &value {
                previous.insert(key, (t, value.truth));
            }
            Some((key, flags))
        } else {
            None
        };
        for grid in &mut grids {
            let index = t.saturating_add(5_000_000).saturating_sub(first) / grid.spacing;
            let start = first.saturating_add(index.saturating_mul(grid.spacing));
            let in_window =
                t <= start.saturating_add(grid.length_us) && t >= start.saturating_sub(5_000_000);
            if !in_window {
                continue;
            }
            if matches!(record.row, Row::Gap(_)) {
                grid.gaps.insert(index);
            }
            if let Some((key, flags)) = pose {
                let cell = grid.cells.entry((key, index)).or_default();
                cell.flags |= flags;
                cell.first.get_or_insert(t);
                if cell
                    .last
                    .is_some_and(|last| t.saturating_sub(last) >= 1_000_000)
                {
                    cell.flags |= COVERAGE;
                }
                cell.last = Some(t);
            }
        }
    }
    let stats = reader.stats().clone();
    Ok(grids
        .into_iter()
        .map(
            |Grid {
                 length_us,
                 spacing,
                 mut cells,
                 gaps,
             }| {
                let mut result = Selection {
                    stats: stats.clone(),
                    ..Selection::default()
                };
                if let Some(first) = origin {
                    for key in keys.iter().copied() {
                        let mut rejected = Rejected::default();
                        let mut windows = Vec::new();
                        let last_index = end.saturating_sub(first) / spacing;
                        let observed: Vec<_> = cells
                            .range((key, 0)..=(key, last_index))
                            .map(|((_, index), _)| *index)
                            .collect();
                        let observed_set: BTreeSet<_> = observed.iter().copied().collect();
                        rejected.coverage = last_index
                            .saturating_add(1)
                            .saturating_sub(observed.len() as u64);
                        rejected.gap = gaps
                            .range(..=last_index)
                            .filter(|index| !observed_set.contains(index))
                            .count() as u64;
                        for index in observed {
                            let start = first.saturating_add(index.saturating_mul(spacing));
                            let finish = start.saturating_add(length_us);
                            if super::refit::crosses(events, start, finish) {
                                result.refit_skipped += 1;
                                continue;
                            }
                            let mut cell = cells.remove(&(key, index)).unwrap_or_default();
                            if gaps.contains(&index) {
                                cell.flags |= GAP;
                            }
                            if start < first.saturating_add(5_000_000)
                                || finish > end
                                || cell
                                    .first
                                    .is_none_or(|t| t > start.saturating_sub(4_000_000))
                                || cell
                                    .last
                                    .is_none_or(|t| t.saturating_add(1_000_000) <= finish)
                            {
                                cell.flags |= COVERAGE;
                            }
                            let mut reasons = Rejected::default();
                            reasons.mark(cell.flags);
                            if reasons.rejected() {
                                rejected.add(&reasons);
                            } else {
                                windows.push(GridWindow {
                                    slot: key.0,
                                    dev: key.1,
                                    start_us: start,
                                    end_us: finish,
                                });
                            }
                        }
                        result.windows.insert(key, windows);
                        result.rejected.insert(key, rejected);
                    }
                }
                result
            },
        )
        .collect())
}

/// Why one recorded pose cannot serve as ground truth; zero when it can.
/// `previous` is the tracker's last convertible pose, whatever its state.
pub(super) fn pose_flags(
    pose: &Pose,
    value: Option<&Converted>,
    known_transform: bool,
    previous: Option<&(u64, Vec3)>,
    hmd: Option<Reference>,
) -> u16 {
    let mut flags = 0;
    if base(pose.st) != 2 {
        flags |= STATE;
    }
    if !known_transform {
        flags |= UNKNOWN;
    }
    if let Some(value) = value {
        if exceeds(speed(value.raw_velocity), 4.0) {
            flags |= SPEED;
        }
        if let Some((last_t, last_p)) = previous
            && pose.t.saturating_sub(*last_t) < 1_000_000
            && exceeds((value.truth - *last_p).norm(), 0.2)
        {
            flags |= JUMP;
        }
        if let Some(reference) = hmd
            && exceeds((reference.position - value.truth).norm(), 2.5)
        {
            flags |= DISTANCE;
        }
    } else if known_transform {
        flags |= INVALID;
    }
    flags
}

pub(crate) fn spacing_us(length_us: u64) -> u64 {
    length_us.saturating_add(20_000_000).max(30_000_000)
}

pub(crate) fn base(raw: i8) -> i8 {
    if raw == -1 {
        -1
    } else {
        (raw as u8 & 15) as i8
    }
}

#[cfg(test)]
#[path = "legacy_select.rs"]
pub(super) mod legacy;
