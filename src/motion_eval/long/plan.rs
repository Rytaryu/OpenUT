//! One unmasked pass that finds the intervals from the recording alone.

use std::collections::BTreeMap;
use std::path::Path;

use openut_space::estimate::{Estimator, Method, Params};

use crate::motion_record::{DeviceClass, ReadError, Reader, Row, Vr};

use super::super::replay::{Context, Key, Learning};
use super::super::report::ReadCounts;
use super::super::select::{base, pose_flags};
use super::{BodyPart, HiddenSet, LongSettings, POSE_GAP, SECOND, SHORTEST, Stop, Truth, micros};

/// Every connected tracker must have been usable as truth for this long.
const SETTLED: u64 = 5 * SECOND;
/// The HMD must be off, or absent from the recording, for this long to end an
/// interval.
const IDLE: u64 = 10 * SECOND;
/// The estimator stops using an HMD value at this age.
const HMD_AGE: u64 = 100_000;

#[derive(Clone, Debug)]
pub(super) struct TrackerPlan {
    pub key: Key,
    pub part: BodyPart,
    pub learn_us: u64,
    /// Time tracked since learning was last discarded, by posture.
    pub learned_us: [u64; 4],
}

#[derive(Clone, Debug)]
pub(super) struct RunPlan {
    pub set: HiddenSet,
    /// The grid slot that holds the start.
    pub slot: u64,
    pub start_us: u64,
    pub end_us: u64,
    pub stop: Stop,
    pub hidden: Vec<TrackerPlan>,
}

impl RunPlan {
    pub fn length_us(&self) -> u64 {
        self.end_us - self.start_us
    }

    pub fn measured(&self) -> bool {
        self.length_us() >= SHORTEST
    }

    pub fn hides(&self, dev: u32) -> bool {
        self.hidden
            .iter()
            .any(|tracker| u32::from(tracker.key.1) == dev)
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct NightPlan {
    pub origin_us: u64,
    /// Grid slots in the recording, and those that hold a start.
    pub slots: u64,
    pub starts: u64,
    /// In order of start; includes intervals too short to measure.
    pub runs: Vec<RunPlan>,
    pub skipped: ReadCounts,
}

/// Something that ends an interval at `at`. It is only known at `seen`, so it
/// also ends intervals that started between the two.
#[derive(Clone, Copy, Debug)]
struct Ending {
    at: u64,
    seen: u64,
}

fn first_after(endings: &[Ending], start: u64) -> Option<u64> {
    endings
        .iter()
        .filter(|ending| ending.seen > start)
        .map(|ending| ending.at.max(start))
        .min()
}

#[derive(Clone, Debug, Default)]
struct Track {
    truth: Truth,
    last_status: i8,
    learned_from: Option<u64>,
    learned_us: [u64; 4],
    breaks: Vec<Ending>,
}

/// Follows whether the user wears an HMD whose values reach the recording.
#[derive(Clone, Debug, Default)]
struct Idle {
    last_good: Option<u64>,
    since: Option<u64>,
    endings: Vec<Ending>,
}

impl Idle {
    fn observe(&mut self, t: u64, vr: Option<&Vr>) {
        if self.since.is_none()
            && let Some(last) = self.last_good
            && t.saturating_sub(last) > HMD_AGE
        {
            self.since = Some(last);
        }
        self.check(t);
        let Some(vr) = vr else { return };
        // A value with an invalid pose still counts: losing the position alone
        // does not end an interval.
        let good = vr
            .dev
            .iter()
            .any(|dev| dev.c == DeviceClass::Hmd && dev.on && dev.worn != Some(false));
        if good {
            self.last_good = Some(t);
            self.since = None;
        } else {
            self.since.get_or_insert(t);
        }
    }

    fn check(&mut self, t: u64) {
        if let Some(at) = self.since
            && t.saturating_sub(at) >= IDLE
            && self.endings.last().is_none_or(|last| last.at != at)
        {
            self.endings.push(Ending {
                at,
                seen: at.saturating_add(IDLE),
            });
        }
    }
}

struct Start {
    slot: u64,
    at: u64,
    trackers: Vec<TrackerPlan>,
}

struct Scan<'a> {
    settings: &'a LongSettings,
    context: Context,
    estimator: Estimator,
    learning: Learning,
    calibrated: bool,
    tracks: BTreeMap<Key, Track>,
    idle: Idle,
    resets: Vec<Ending>,
    /// The latest event that discarded learning, or the recording's start.
    learning_from: u64,
    starts: Vec<Start>,
}

impl Scan<'_> {
    /// Looks for a start at `t`, once every row stamped `t` has been read.
    fn find_start(&mut self, t: u64) {
        let slot = t.saturating_sub(self.learning.origin_us()) / micros(self.settings.long_step_s);
        if self.starts.last().is_some_and(|start| start.slot >= slot)
            || !self.calibrated
            || t.saturating_sub(self.learning_from) < micros(self.settings.long_learn_s)
            || self.context.hmd(t).is_none()
        {
            return;
        }
        let connected = || {
            self.tracks.iter().filter(|(_, track)| {
                track
                    .truth
                    .last_at
                    .is_some_and(|last| t.saturating_sub(last) < POSE_GAP)
            })
        };
        if connected().next().is_none()
            || connected().any(|(_, track)| track.truth.clear_from.saturating_add(SETTLED) > t)
        {
            return;
        }
        let torso = self.estimator.parts_status().torso;
        let trackers = connected()
            .map(|(&key, track)| TrackerPlan {
                key,
                part: match torso {
                    None => BodyPart::Unknown,
                    Some(dev) if dev == u32::from(key.1) => BodyPart::Torso,
                    Some(_) => BodyPart::Foot,
                },
                learn_us: t.saturating_sub(self.learning.start(key)),
                learned_us: track.learned_us,
            })
            .collect();
        self.starts.push(Start {
            slot,
            at: t,
            trackers,
        });
    }

    fn pose(&mut self, record: &crate::motion_record::Record, guard_us: u64) {
        let Row::Pose(pose) = &record.row else { return };
        let Some(dev) = pose.dev else { return };
        let key = Key(pose.slot, dev);
        let status = base(pose.st);
        let hmd = self.context.hmd(pose.t);
        let value = self.context.convert(pose, record.space.as_deref(), false);
        let track = self.tracks.entry(key).or_default();
        let continuous = track
            .truth
            .last_at
            .filter(|last| pose.t.saturating_sub(*last) < POSE_GAP);
        if continuous.is_none()
            && let Some(at) = track.truth.last_at
        {
            track.breaks.push(Ending {
                at,
                seen: at.saturating_add(POSE_GAP),
            });
        }
        if status == 3 {
            self.learning_from = pose.t;
            if track.last_status != 3 {
                track.breaks.push(Ending {
                    at: pose.t,
                    seen: pose.t,
                });
            }
        }
        let flags = pose_flags(
            pose,
            value.as_ref(),
            record.space.is_some(),
            track.truth.previous.as_ref(),
            hmd,
        );
        track.truth.observe(pose.t, flags, guard_us);
        if let Some(value) = value {
            track.truth.previous = Some((pose.t, value.truth));
            let output = self.estimator.step(value.sample, &self.context.refs());
            self.learning.reset_events(key, &value.sample, &output);
            self.context.remember(key, value.sample, &output);
        }
        let from = self.learning.start(key);
        if track.learned_from != Some(from) {
            track.learned_from = Some(from);
            track.learned_us = [0; 4];
        } else if status == 2
            && track.last_status == 2
            && let Some(last) = continuous
        {
            track.learned_us[self.settings.posture(hmd) as usize] += pose.t.saturating_sub(last);
        }
        track.last_status = status;
    }

    fn row(&mut self, record: &crate::motion_record::Record, t: u64) {
        if let Row::Space(space) = &record.row {
            self.calibrated = space.calibration.is_some();
        }
        let (reset, _) = self.context.before_row_resets(record, &mut self.estimator);
        self.learning
            .before_row(&record.row, reset, &mut self.estimator);
        if reset {
            self.resets.push(Ending { at: t, seen: t });
            self.learning_from = t;
        }
        if let Some(dev) = Learning::reconnected(&record.row) {
            self.learning_from = t;
            for (key, track) in &mut self.tracks {
                if u32::from(key.1) == dev {
                    track.breaks.push(Ending { at: t, seen: t });
                }
            }
        }
        self.idle.observe(
            t,
            match &record.row {
                Row::Vr(vr) => Some(vr),
                _ => None,
            },
        );
    }

    fn end(&self, start: u64, hidden: &[TrackerPlan], last: u64) -> (u64, Stop) {
        let reconnect = hidden
            .iter()
            .filter_map(|tracker| first_after(&self.tracks.get(&tracker.key)?.breaks, start))
            .min();
        let limit = start.saturating_add(micros(self.settings.long_max_s));
        [
            (Some(limit), Stop::Full),
            (first_after(&self.resets, start), Stop::Reset),
            (reconnect, Stop::Reconnect),
            (first_after(&self.idle.endings, start), Stop::Idle),
        ]
        .into_iter()
        .filter_map(|(at, stop)| Some((at?, stop)))
        .chain([(last, Stop::End)])
        .min()
        .unwrap_or((last, Stop::End))
    }

    fn runs(&self, last: u64) -> Vec<RunPlan> {
        let mut runs = Vec::new();
        for start in &self.starts {
            let mut sets: Vec<_> = start
                .trackers
                .iter()
                .map(|tracker| (HiddenSet::One, vec![tracker.clone()]))
                .collect();
            let feet: Vec<_> = start
                .trackers
                .iter()
                .filter(|tracker| tracker.part == BodyPart::Foot)
                .cloned()
                .collect();
            // The torso stays visible, so it has to be connected as well.
            if feet.len() == 2 && start.trackers.len() == 3 {
                sets.push((HiddenSet::Feet, feet));
            }
            if start.trackers.len() >= 2 {
                sets.push((HiddenSet::All, start.trackers.clone()));
            }
            for (set, hidden) in sets {
                let (end_us, stop) = self.end(start.at, &hidden, last);
                runs.push(RunPlan {
                    set,
                    slot: start.slot,
                    start_us: start.at,
                    end_us,
                    stop,
                    hidden,
                });
            }
        }
        runs
    }
}

pub(super) fn plan(path: &Path, settings: &LongSettings) -> Result<NightPlan, ReadError> {
    let mut estimator = Estimator::new(Params::default()).map_err(|_| ReadError::InvalidInput)?;
    // Parts are only told apart by the ridge method. Every variant uses these
    // parts and intervals, whatever its own method and parameters.
    estimator.set_method(Method::Ridge);
    let mut scan = Scan {
        settings,
        context: Context::default(),
        estimator,
        learning: Learning::default(),
        calibrated: false,
        tracks: BTreeMap::new(),
        idle: Idle::default(),
        resets: Vec::new(),
        learning_from: 0,
        starts: Vec::new(),
    };
    let guard_us = micros(settings.long_truth_guard_s);
    let mut reader = Reader::open(path)?;
    let mut bounds: Option<(u64, u64)> = None;
    for record in reader.by_ref() {
        let record = match record {
            Ok(record) => record,
            Err(ReadError::HeaderMismatch) => break,
            Err(error) => return Err(error),
        };
        scan.learning.origin(record.row.t());
        let t = record.row.t();
        if let Some(t) = t {
            match &mut bounds {
                None => {
                    bounds = Some((t, t));
                    scan.learning_from = t;
                }
                Some((_, last)) => {
                    if t > *last {
                        scan.find_start(*last);
                    }
                    *last = t;
                }
            }
        }
        scan.row(&record, t.unwrap_or(0));
        scan.pose(&record, guard_us);
    }
    let stats = reader.stats();
    let skipped = ReadCounts {
        malformed_lines: stats.malformed_lines,
        unknown_types: stats.unknown_types,
        unknown_fields: stats.unknown_fields,
        order_late: stats.order_late,
        unjoined_segments: stats.unjoined_segments,
        unknown_transform_poses: stats.unknown_transform_poses,
    };
    let Some((origin_us, last)) = bounds else {
        return Ok(NightPlan {
            skipped,
            ..NightPlan::default()
        });
    };
    for track in scan.tracks.values_mut() {
        if let Some(at) = track.truth.last_at
            && last.saturating_sub(at) >= POSE_GAP
        {
            track.breaks.push(Ending {
                at,
                seen: at.saturating_add(POSE_GAP),
            });
        }
    }
    Ok(NightPlan {
        origin_us,
        slots: (last - origin_us).div_ceil(micros(settings.long_step_s)),
        starts: scan.starts.len() as u64,
        runs: scan.runs(last),
        skipped,
    })
}
