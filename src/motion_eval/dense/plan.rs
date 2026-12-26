//! One unmasked pass that finds the intervals and divides them.

use std::collections::{BTreeMap, VecDeque};
use std::path::Path;

use openut_space::Vec3;
use openut_space::estimate::{Estimator, Method, Params, RidgeLearned};

use crate::motion_record::{Pose, ReadError, Record, Row};

use super::super::long::{BodyPart, CELL, HiddenSet, LongSettings, POSE_GAP, Posture};
use super::super::replay::{Context, Key, Learning};
use super::super::report::ReadCounts;
use super::super::select::{COVERAGE, GAP, Rejected, pose_flags};
use super::{BLOCK, DenseSettings, Novel, Range, SECOND};

/// The truth must also be good for this long before an interval, and its first
/// pose must come within the first second of that time.
const LEAD: u64 = 5 * SECOND;

/// One length of one tracker's interval, usable as ground truth.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Window {
    pub length_us: u64,
    pub novel: Novel,
    /// The posture of most of its time.
    pub posture: Posture,
    /// Index into `DenseSettings::segments`.
    pub segment: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Target {
    pub key: Key,
    pub part: BodyPart,
    /// In ascending length; never empty.
    pub windows: Vec<Window>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Start {
    pub at_us: u64,
    /// The torso, when it and both feet were known and connected.
    pub torso: Option<u32>,
    pub targets: Vec<Target>,
}

/// What became of one tracker's starts, for one length.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Counts {
    pub starts: u64,
    pub used: u64,
    /// Left out by `--skip`, although the truth looked good.
    pub skipped: u64,
    pub refit_skipped: u64,
    pub rejected: Rejected,
}

#[derive(Clone, Debug, Default)]
pub(super) struct NightPlan {
    pub origin_us: u64,
    pub starts: Vec<Start>,
    /// By tracker and length.
    pub counts: BTreeMap<(Key, u64), Counts>,
    pub skipped: ReadCounts,
}

/// One replay with the same trackers hidden from its start to its end.
#[derive(Clone, Debug)]
pub(super) struct RunPlan {
    pub set: HiddenSet,
    pub start_us: u64,
    /// The end of the longest window.
    pub end_us: u64,
    /// The tracker that stays visible although the others are hidden.
    torso: Option<u32>,
    /// The hidden trackers whose truth is good. Others may be hidden too.
    pub targets: Vec<Target>,
}

impl RunPlan {
    pub fn hides(&self, dev: u32) -> bool {
        match self.set {
            HiddenSet::One => self
                .targets
                .iter()
                .any(|target| u32::from(target.key.1) == dev),
            HiddenSet::Feet => self.torso != Some(dev),
            HiddenSet::All => true,
        }
    }
}

impl NightPlan {
    /// In order of start.
    pub fn runs(&self, together: bool, feet: bool) -> Vec<RunPlan> {
        let mut runs = Vec::new();
        for start in &self.starts {
            let mut push = |set, targets: Vec<Target>| {
                let longest = targets
                    .iter()
                    .filter_map(|target| target.windows.last())
                    .map(|window| window.length_us)
                    .max();
                if let Some(longest) = longest {
                    runs.push(RunPlan {
                        set,
                        start_us: start.at_us,
                        end_us: start.at_us.saturating_add(longest),
                        torso: start.torso,
                        targets,
                    });
                }
            };
            for target in &start.targets {
                push(HiddenSet::One, vec![target.clone()]);
            }
            if feet && start.torso.is_some() {
                let feet = start.targets.iter();
                push(
                    HiddenSet::Feet,
                    feet.filter(|target| target.part == BodyPart::Foot)
                        .cloned()
                        .collect(),
                );
            }
            if together {
                push(HiddenSet::All, start.targets.clone());
            }
        }
        runs
    }

    /// Starts of this length that `--together-feet` cannot use.
    pub fn without_torso(&self, length_us: u64) -> u64 {
        self.starts
            .iter()
            .filter(|start| {
                start.torso.is_none()
                    && start.targets.iter().any(|target| {
                        target
                            .windows
                            .iter()
                            .any(|window| window.length_us == length_us)
                    })
            })
            .count() as u64
    }
}

/// Time of one interval in tenths of a second.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Tally {
    pub cells: u32,
    pub learned: u32,
    pub not_learned: u32,
    /// In the order of `Posture`.
    pub postures: [u32; 4],
}

impl Tally {
    pub fn novel(&self, ready: bool) -> Novel {
        if !ready || self.learned + self.not_learned == 0 {
            Novel::None
        } else if u64::from(self.learned) * 10 >= u64::from(self.cells) * 9 {
            Novel::In
        } else if u64::from(self.not_learned) * 2 >= u64::from(self.cells) {
            Novel::Out
        } else {
            Novel::Edge
        }
    }

    pub fn posture(&self) -> Posture {
        // Of equal times, the first one counts.
        Posture::ALL
            .into_iter()
            .rev()
            .max_by_key(|posture| self.postures[*posture as usize])
            .unwrap_or(Posture::Unknown)
    }
}

/// A start whose windows are still being read.
#[derive(Clone, Debug)]
struct Candidate {
    index: u64,
    at_us: u64,
    flags: u16,
    first: u64,
    last: u64,
    part: BodyPart,
    learned: Option<RidgeLearned>,
    ready: bool,
    cell: Option<u64>,
    tallies: Vec<Tally>,
    /// The flags of the lengths that have ended, in ascending length.
    ended: Vec<u16>,
}

impl Candidate {
    /// Settles every length that ends before `t`.
    fn end_before(&mut self, t: u64, lengths: &[u64]) {
        while let Some(length) = lengths.get(self.ended.len())
            && self.at_us.saturating_add(*length) < t
        {
            self.end(*length);
        }
    }

    fn end(&mut self, length: u64) {
        let covered = self.first <= self.at_us.saturating_sub(LEAD - SECOND)
            && self.last.saturating_add(SECOND) > self.at_us.saturating_add(length);
        self.ended
            .push(self.flags | if covered { 0 } else { COVERAGE });
    }
}

#[derive(Clone, Debug, Default)]
struct Track {
    previous: Option<(u64, Vec3)>,
    last_at: Option<u64>,
    /// The next start that this tracker has not looked at.
    next: u64,
    open: VecDeque<Candidate>,
    done: Vec<Candidate>,
}

struct Scan<'a> {
    postures: &'a LongSettings,
    dense: &'a DenseSettings,
    refits: &'a [super::super::refit::Resolved],
    context: Context,
    estimator: Estimator,
    origin_us: u64,
    /// The next start that the recording has not reached.
    next: u64,
    tracks: BTreeMap<Key, Track>,
    torsos: BTreeMap<u64, u32>,
    gaps: Vec<u64>,
}

impl Scan<'_> {
    fn at(&self, index: u64) -> u64 {
        self.origin_us
            .saturating_add(index.saturating_mul(self.dense.step_us))
    }

    /// Keeps what was known at every start up to `t`, before any row with that
    /// time is used. The replays copy their estimators at the same moment.
    /// `last` is the time of the previous row.
    fn reach(&mut self, last: u64, t: u64) {
        let reached = self.next;
        self.next = (t - self.origin_us) / self.dense.step_us + 1;
        for index in reached..self.next {
            let at = self.at(index);
            // Later starts have no pose in the time before them. A damaged row
            // could otherwise make this loop almost endless.
            if at > last.saturating_add(LEAD) {
                break;
            }
            let connected = |track: &Track| {
                track
                    .last_at
                    .is_some_and(|last| at.saturating_sub(last) < POSE_GAP)
            };
            let torso = self.estimator.parts_status().torso;
            if let Some(dev) = torso
                && self
                    .tracks
                    .values()
                    .filter(|track| connected(track))
                    .count()
                    == 3
                && self
                    .tracks
                    .iter()
                    .any(|(key, track)| u32::from(key.1) == dev && connected(track))
            {
                self.torsos.insert(index, dev);
            }
            for (key, track) in &mut self.tracks {
                let candidate = track
                    .open
                    .iter_mut()
                    .find(|candidate| candidate.index == index);
                let Some(candidate) = candidate.filter(|candidate| candidate.flags == 0) else {
                    continue;
                };
                let dev = u32::from(key.1);
                candidate.part = BodyPart::of(&self.estimator, dev);
                candidate.learned = self.estimator.ridge_learned(dev);
                candidate.ready = candidate.learned.is_some();
            }
        }
    }

    fn pose(&mut self, record: &Record, pose: &Pose, dev: u8) {
        let t = pose.t;
        let key = Key(pose.slot, dev);
        let hmd = self.context.hmd(t);
        let value = self.context.convert(pose, record.space.as_deref(), false);
        let references = self.context.refs();
        let (origin_us, step_us) = (self.origin_us, self.dense.step_us);
        let at = |index: u64| origin_us.saturating_add(index.saturating_mul(step_us));
        let lengths = &self.dense.lengths_us;
        let track = self.tracks.entry(key).or_default();
        let flags = pose_flags(
            pose,
            value.as_ref(),
            record.space.is_some(),
            track.previous.as_ref(),
            hmd,
        );
        for candidate in &mut track.open {
            candidate.end_before(t, lengths);
        }
        while let Some(mut candidate) = track
            .open
            .pop_front_if(|candidate| candidate.ended.len() == lengths.len())
        {
            candidate.learned = None;
            track.done.push(candidate);
        }
        // A start already passed has no pose in the time before it.
        track.next = track.next.max(self.next);
        while track.next <= (t - origin_us).saturating_add(LEAD) / step_us {
            track.open.push_back(Candidate {
                index: track.next,
                at_us: at(track.next),
                // The recording must also cover the time before the start.
                flags: if at(track.next) < origin_us.saturating_add(LEAD) {
                    COVERAGE
                } else {
                    0
                },
                first: t,
                last: t,
                part: BodyPart::Unknown,
                learned: None,
                ready: false,
                cell: None,
                tallies: vec![Tally::default(); lengths.len()],
                ended: Vec::new(),
            });
            track.next += 1;
        }
        for candidate in &mut track.open {
            candidate.flags |= flags;
            if t.saturating_sub(candidate.last) >= SECOND {
                candidate.flags |= COVERAGE;
            }
            candidate.last = t;
            if candidate.flags != 0 {
                candidate.learned = None;
                continue;
            }
            let Some(elapsed) = t.checked_sub(candidate.at_us) else {
                continue;
            };
            let cell = elapsed / CELL;
            if candidate.cell.replace(cell) == Some(cell) {
                continue;
            }
            let leverage = candidate.learned.as_ref().and_then(|learned| {
                let sample = &value.as_ref()?.sample;
                self.estimator.ridge_leverage(learned, sample, &references)
            });
            for (tally, length) in candidate.tallies.iter_mut().zip(lengths) {
                if elapsed < *length {
                    tally.cells += 1;
                    tally.postures[self.postures.posture(hmd) as usize] += 1;
                    if let Some(leverage) = leverage {
                        let learned = leverage <= self.dense.novel_lev;
                        tally.learned += u32::from(learned);
                        tally.not_learned += u32::from(!learned);
                    }
                }
            }
        }
        track.last_at = Some(t);
        if let Some(value) = value {
            track.previous = Some((t, value.truth));
            let output = self.estimator.step(value.sample, &references);
            self.context.remember(key, value.sample, &output);
        }
    }

    fn finish(mut self, night: usize, end_us: u64, skipped: ReadCounts) -> NightPlan {
        let lengths = &self.dense.lengths_us;
        let last = end_us.saturating_sub(self.origin_us) / self.dense.step_us;
        let mut counts = BTreeMap::new();
        let mut starts: BTreeMap<u64, Start> = BTreeMap::new();
        for (key, mut track) in std::mem::take(&mut self.tracks) {
            for candidate in &mut track.open {
                candidate.end_before(end_us, lengths);
                while let Some(length) = lengths.get(candidate.ended.len()) {
                    if candidate.at_us.saturating_add(*length) > end_us {
                        candidate.flags |= COVERAGE;
                    }
                    candidate.end(*length);
                }
            }
            track.done.extend(track.open);
            let found: Vec<_> = track
                .done
                .iter()
                .filter(|candidate| candidate.index <= last)
                .collect();
            let mut windows: BTreeMap<u64, Vec<Window>> = BTreeMap::new();
            for (order, &length_us) in lengths.iter().enumerate() {
                let counts: &mut Counts = counts.entry((key, length_us)).or_default();
                counts.starts = last + 1;
                counts.rejected.coverage = last + 1 - found.len() as u64;
                for candidate in &found {
                    let mut flags = candidate.ended[order];
                    let (from, to) = (
                        candidate.at_us.saturating_sub(LEAD),
                        candidate.at_us.saturating_add(length_us),
                    );
                    if super::super::refit::crosses(self.refits, candidate.at_us, to) {
                        counts.skipped += 1;
                        counts.refit_skipped += 1;
                        continue;
                    }
                    if self.gaps.iter().any(|gap| (from..=to).contains(gap)) {
                        flags |= GAP;
                    }
                    if flags != 0 {
                        counts.rejected.mark(flags);
                        continue;
                    }
                    let start_us = candidate.at_us - self.origin_us;
                    let range = Range {
                        night,
                        from_us: start_us,
                        to_us: start_us + length_us,
                    };
                    if self.dense.skips.iter().any(|skip| {
                        skip.slot.is_none_or(|slot| slot == key.0) && skip.range.overlap(&range) > 0
                    }) {
                        counts.skipped += 1;
                        continue;
                    }
                    counts.used += 1;
                    let tally = &candidate.tallies[order];
                    windows.entry(candidate.index).or_default().push(Window {
                        length_us,
                        novel: tally.novel(candidate.ready),
                        posture: tally.posture(),
                        segment: self
                            .dense
                            .segments
                            .iter()
                            .position(|segment| segment.range.overlap(&range) * 2 >= length_us),
                    });
                }
            }
            for candidate in found {
                if let Some(windows) = windows.remove(&candidate.index) {
                    starts
                        .entry(candidate.index)
                        .or_insert_with(|| Start {
                            at_us: candidate.at_us,
                            torso: self.torsos.get(&candidate.index).copied(),
                            targets: Vec::new(),
                        })
                        .targets
                        .push(Target {
                            key,
                            part: candidate.part,
                            windows,
                        });
                }
            }
        }
        NightPlan {
            origin_us: self.origin_us,
            starts: starts.into_values().collect(),
            counts,
            skipped,
        }
    }
}

/// `night` counts from one, like the nights of `--segment` and `--skip`.
pub(super) fn plan(
    path: &Path,
    night: usize,
    postures: &LongSettings,
    dense: &DenseSettings,
) -> Result<NightPlan, ReadError> {
    plan_with_refits(path, night, postures, dense, &[])
}

pub(super) fn plan_with_refits(
    path: &Path,
    night: usize,
    postures: &LongSettings,
    dense: &DenseSettings,
    events: &[super::super::refit::Resolved],
) -> Result<NightPlan, ReadError> {
    let mut estimator = Estimator::new(Params::default()).map_err(|_| ReadError::InvalidInput)?;
    // Parts and leverages always come from the ridge method with its default
    // values, so that every variant gets the same intervals and divisions.
    estimator.set_method(Method::Ridge);
    let mut scan = Scan {
        postures,
        dense,
        context: Context::with_refits(events),
        refits: events,
        estimator,
        origin_us: 0,
        next: 0,
        tracks: BTreeMap::new(),
        torsos: BTreeMap::new(),
        gaps: Vec::new(),
    };
    let mut reader = super::super::parallel::open(path)?;
    let mut bounds: Option<(u64, u64)> = None;
    for record in reader.by_ref() {
        let record = match record {
            Ok(record) => record,
            Err(ReadError::HeaderMismatch) => break,
            Err(error) => return Err(error),
        };
        if let Some(t) = record.row.t() {
            let (origin, last) = bounds.get_or_insert((t, t));
            scan.origin_us = *origin;
            scan.reach(*last, t);
            *last = t;
        }
        scan.context.before_row(&record, &mut scan.estimator);
        Learning::reconnect(&record.row, &mut scan.estimator);
        match &record.row {
            Row::Gap(gap) => scan.gaps.push(gap.t),
            Row::Pose(pose) => {
                if let Some(dev) = pose.dev {
                    scan.pose(&record, pose, dev);
                }
            }
            _ => {}
        }
    }
    let skipped = ReadCounts::from(reader.stats());
    let Some((_, end_us)) = bounds else {
        return Ok(NightPlan {
            skipped,
            ..NightPlan::default()
        });
    };
    Ok(scan.finish(night, end_us, skipped))
}

/// The number of the five-minute block that holds a start.
pub(super) fn block(start_us: u64, origin_us: u64) -> u64 {
    (start_us - origin_us) / BLOCK
}
