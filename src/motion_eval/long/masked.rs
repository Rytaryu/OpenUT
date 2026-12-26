//! Replays one variant and measures the trackers that each interval hides.

use std::collections::{BTreeMap, VecDeque};
use std::path::Path;

use openut_space::estimate::{
    EstimateOutput, Estimator, Phase, PriorSnapshot, Reason, Reference, Standby, StandbyMethod,
};
use openut_space::{Quat, Vec3};

use crate::motion_record::{ReadError, Row};

use super::super::replay::{Context, Converted, Key, Learning, exceeds, new_estimator, quantize_q};
use super::super::select::pose_flags;
use super::super::{Options, Variant};
use super::plan::{NightPlan, RunPlan};
use super::{BodyPart, CELL, CELLS_PER_S, Posture, SECOND, Truth, micros};

/// Still time: at least five seconds, split every thirty.
const STILL_MIN: usize = 5 * CELLS_PER_S as usize;
const STILL_MAX: usize = 30 * CELLS_PER_S as usize;
const STILL_M: f64 = 0.01;
const STILL_DEG: f64 = 3.0;

/// How the output position was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::motion_eval) enum Source {
    Ridge,
    Joint,
    Still,
    Ood,
    Stop,
}

impl Source {
    pub const ALL: [Self; 5] = [Self::Ridge, Self::Joint, Self::Still, Self::Ood, Self::Stop];

    pub fn name(self) -> &'static str {
        match self {
            Self::Ridge => "ridge",
            Self::Joint => "joint",
            Self::Still => "still",
            Self::Ood => "ood",
            Self::Stop => "stop",
        }
    }

    pub fn of(estimator: &Estimator, dev: u32, output: &EstimateOutput) -> Self {
        let state = estimator.diagnostics(dev).unwrap_or_default();
        if output.phase == Phase::Estimating {
            return if state.ridge_active_mask.is_some() {
                Self::Ridge
            } else {
                Self::Joint
            };
        }
        match state.hold_reason {
            Some(Reason::Still) => Self::Still,
            Some(Reason::Ood) => Self::Ood,
            _ => Self::Stop,
        }
    }
}

/// What gave a pose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Origin {
    /// The estimator, which still received the tracker's orientation.
    Estimator(Source),
    /// Nothing arrived from the tracker any more. Only the angle to its true
    /// rotation is kept.
    Standby { turned_deg: f32, held: bool },
}

/// One error sample, standing for a tenth of a second. Errors are distances in
/// metres, so nothing here can reproduce a coordinate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Sample {
    pub cell: u32,
    pub posture: Posture,
    pub origin: Origin,
    pub estimate: f32,
    pub hold: f32,
}

impl Sample {
    /// How the estimator found the position; `None` once it is in standby.
    pub fn source(&self) -> Option<Source> {
        match self.origin {
            Origin::Estimator(source) => Some(source),
            Origin::Standby { .. } => None,
        }
    }
}

/// How far each output moved while the tracker itself was still.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Still {
    pub posture: Posture,
    pub estimate: f32,
    pub hold: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct EndError {
    pub estimate: f32,
    pub hold: f32,
}

#[derive(Clone, Debug)]
pub(super) struct Measured {
    pub samples: Vec<Sample>,
    pub stills: Vec<Still>,
    pub end: Option<EndError>,
    pub end_posture: Posture,
    pub hmd_lost_cells: u64,
}

/// One result per hidden tracker, in the order of `RunPlan::hidden`.
#[derive(Clone, Debug)]
pub(super) struct RunResult {
    /// Index into `NightPlan::runs`.
    pub run: usize,
    pub trackers: Vec<Measured>,
}

#[derive(Clone, Copy, Debug)]
struct StillSample {
    cell: u32,
    posture: Posture,
    truth: Vec3,
    rotation: Quat,
    estimate: Vec3,
    hold: Vec3,
}

impl StillSample {
    fn stays(&self, other: &Self) -> bool {
        let (a, b) = (self.rotation, other.rotation);
        let dot = (a.w * b.w + a.x * b.x + a.y * b.y + a.z * b.z).abs();
        !exceeds((self.truth - other.truth).norm(), STILL_M)
            && dot >= (STILL_DEG.to_radians() * 0.5).cos() - f64::from(f32::EPSILON)
    }
}

/// Finds still time in the truth. It keeps at most thirty seconds of samples.
#[derive(Clone, Debug, Default)]
struct StillTime {
    window: VecDeque<StillSample>,
    found: Vec<Still>,
}

impl StillTime {
    fn push(&mut self, sample: StillSample) {
        if self
            .window
            .back()
            .is_some_and(|last| last.cell + 1 != sample.cell)
        {
            self.close();
        }
        if self
            .window
            .front()
            .is_some_and(|first| !first.stays(&sample))
        {
            if self.window.len() >= STILL_MIN {
                self.close();
            }
            // Too short from this first sample, but maybe not from a later one.
            while let Some(first) = self.window.front().copied()
                && !(first.stays(&sample) && self.window.iter().all(|other| first.stays(other)))
            {
                self.window.pop_front();
            }
        }
        self.window.push_back(sample);
        if self.window.len() == STILL_MAX {
            self.close();
        }
    }

    fn close(&mut self) {
        if self.window.len() >= STILL_MIN
            && let Some(first) = self.window.front().copied()
        {
            let farthest = |position: fn(&StillSample) -> Vec3| {
                self.window
                    .iter()
                    .map(|sample| (position(sample) - position(&first)).norm())
                    .fold(0.0, f64::max) as f32
            };
            self.found.push(Still {
                posture: first.posture,
                estimate: farthest(|sample| sample.estimate),
                hold: farthest(|sample| sample.hold),
            });
        }
        self.window.clear();
    }
}

struct Tracker {
    key: Key,
    torso: bool,
    /// Degrees per minute that the reported orientation turns.
    drift: f64,
    standby: Option<Standby>,
    samples: Vec<Sample>,
    stills: StillTime,
    end: Option<EndError>,
    hmd_cell: Option<u64>,
    hmd_lost_cells: u64,
}

struct Active<'a> {
    index: usize,
    run: &'a RunPlan,
    estimator: Estimator,
    context: Context,
    /// How long after the start the hidden trackers go to standby, and what
    /// gives their poses from then on.
    standby: Option<(u64, StandbyMethod)>,
    end_posture: Posture,
    trackers: Vec<Tracker>,
}

/// The pose that one variant gives a hidden tracker.
#[derive(Clone, Copy)]
struct Given {
    position: Vec3,
    rotation: Quat,
    origin: Origin,
}

/// A pose as the unmasked recording has it.
struct Recorded {
    usable: bool,
    posture: Posture,
    teach: bool,
}

impl Active<'_> {
    fn new<'a>(
        index: usize,
        run: &'a RunPlan,
        variant: &Variant,
        estimator: &Estimator,
        context: &Context,
    ) -> Active<'a> {
        Active {
            index,
            run,
            estimator: estimator.clone(),
            context: context.fork_hiding(|dev| run.hides(dev)),
            standby: (variant.standby_s > 0.0)
                .then(|| (micros(variant.standby_s), variant.standby)),
            end_posture: Posture::Unknown,
            trackers: run
                .hidden
                .iter()
                .enumerate()
                .map(|(order, tracker)| Tracker {
                    key: tracker.key,
                    torso: tracker.part == BodyPart::Torso,
                    // Alternate the side, so that one side's result does not
                    // stand for both.
                    drift: if (run.slot + order as u64).is_multiple_of(2) {
                        variant.yaw_drift
                    } else {
                        -variant.yaw_drift
                    },
                    standby: None,
                    samples: Vec::new(),
                    stills: StillTime::default(),
                    end: None,
                    hmd_cell: None,
                    hmd_lost_cells: 0,
                })
                .collect(),
        }
    }

    fn pose(
        &mut self,
        record: &crate::motion_record::Record,
        recorded: &Recorded,
        observe: &mut impl FnMut(Seen<'_>),
    ) {
        let Row::Pose(pose) = &record.row else { return };
        let Some(dev) = pose.dev else { return };
        let key = Key(pose.slot, dev);
        let elapsed = pose.t - self.run.start_us;
        let cell = elapsed / CELL;
        let mut hidden = self.trackers.iter_mut().find(|tracker| tracker.key == key);
        if let Some(tracker) = &mut hidden
            && tracker.hmd_cell != Some(cell)
        {
            tracker.hmd_cell = Some(cell);
            tracker.hmd_lost_cells += u64::from(recorded.posture == Posture::Unknown);
        }
        let Some(value) = self
            .context
            .convert(pose, record.space.as_deref(), hidden.is_some())
        else {
            return;
        };
        let mut sample = value.sample;
        if let Some(tracker) = &hidden
            && tracker.drift != 0.0
        {
            let minutes = elapsed as f64 / (60 * SECOND) as f64;
            let turned = Quat::yaw((tracker.drift * minutes).to_radians()) * sample.rotation;
            sample.rotation = quantize_q(turned);
        }
        let references = self.context.refs();
        let given = if let Some(tracker) = &mut hidden
            && let Some((after, method)) = self.standby
            && elapsed > after
        {
            // The estimator receives nothing more from this tracker.
            let Some(last) = self.context.given(key) else {
                return;
            };
            let standby = tracker.standby.get_or_insert_with(|| {
                Standby::new(
                    dev.into(),
                    method,
                    tracker.torso,
                    last.at_us,
                    last.position,
                    last.rotation,
                )
            });
            let pose = standby.step(&mut self.estimator, &references, pose.t);
            Given {
                position: pose.position,
                rotation: pose.rotation,
                origin: Origin::Standby {
                    // `value` still has the recorded rotation.
                    turned_deg: angle_deg(pose.rotation, value.sample.rotation),
                    held: pose.held,
                },
            }
        } else {
            let output = self.estimator.step_if(sample, &references, recorded.teach);
            self.context.remember(key, sample, &output);
            Given {
                position: output.position,
                rotation: output.rotation,
                origin: Origin::Estimator(Source::of(&self.estimator, sample.dev, &output)),
            }
        };
        if let Some(tracker) = hidden {
            observe(Seen::Hidden {
                run: self.run,
                key,
                at_us: pose.t,
                references: &references,
                position: given.position,
                rotation: given.rotation,
                usable: recorded.usable,
            });
            if recorded.usable {
                tracker.add(self.run, elapsed, recorded.posture, &value, &given);
            }
        }
    }

    fn finish(self) -> RunResult {
        RunResult {
            run: self.index,
            trackers: self
                .trackers
                .into_iter()
                .map(|mut tracker| {
                    tracker.stills.close();
                    Measured {
                        samples: tracker.samples,
                        stills: tracker.stills.found,
                        end: tracker.end,
                        end_posture: self.end_posture,
                        hmd_lost_cells: tracker.hmd_lost_cells,
                    }
                })
                .collect(),
        }
    }
}

impl Tracker {
    fn add(
        &mut self,
        run: &RunPlan,
        elapsed: u64,
        posture: Posture,
        value: &Converted,
        given: &Given,
    ) {
        let estimate = (given.position - value.truth).norm() as f32;
        let hold = (value.hold - value.truth).norm() as f32;
        // Later poses replace the end error. Older ones never stand in for it.
        if elapsed + CELL >= run.length_us() {
            self.end = Some(EndError { estimate, hold });
        }
        // An interval lasts fifteen minutes at most, so its cells fit.
        let cell = (elapsed / CELL) as u32;
        if self.samples.last().is_some_and(|last| last.cell == cell) {
            return;
        }
        self.samples.push(Sample {
            cell,
            posture,
            origin: given.origin,
            estimate,
            hold,
        });
        self.stills.push(StillSample {
            cell,
            posture,
            truth: value.truth,
            // `value` still has the recorded orientation, without the drift.
            rotation: value.sample.rotation.normalized().unwrap_or(Quat::IDENTITY),
            estimate: given.position,
            hold: value.hold,
        });
    }
}

/// The angle between two rotations.
fn angle_deg(a: Quat, b: Quat) -> f32 {
    let turn = a.conjugate() * b;
    let sine = Vec3::new(turn.x, turn.y, turn.z).norm();
    (2.0 * sine.atan2(turn.w.abs())).to_degrees() as f32
}

/// What the replay did with one pose. Only tests look at it.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) enum Seen<'a> {
    /// The unmasked estimator, after it used a pose.
    Open { estimator: &'a Estimator },
    Hidden {
        run: &'a RunPlan,
        key: Key,
        at_us: u64,
        references: &'a [Reference],
        position: Vec3,
        rotation: Quat,
        usable: bool,
    },
}

pub(super) struct Replay {
    pub measured: Vec<RunResult>,
    pub fit: Option<super::super::refit::audit::Captured>,
}

#[cfg(test)]
pub(super) fn replay(
    path: &Path,
    options: &Options,
    variant: &Variant,
    prior: Option<&PriorSnapshot>,
    plan: &NightPlan,
    observe: &mut impl FnMut(Seen<'_>),
) -> Result<Vec<RunResult>, ReadError> {
    replay_detailed(path, options, variant, prior, plan, observe).map(|result| result.measured)
}

pub(super) fn replay_detailed(
    path: &Path,
    options: &Options,
    variant: &Variant,
    prior: Option<&PriorSnapshot>,
    plan: &NightPlan,
    observe: &mut impl FnMut(Seen<'_>),
) -> Result<Replay, ReadError> {
    let settings = &options.long_settings;
    let guard_us = micros(settings.long_truth_guard_s);
    let mut pending: VecDeque<_> = plan
        .runs
        .iter()
        .enumerate()
        .filter(|(_, run)| run.measured())
        .collect();
    let mut active: Vec<Active<'_>> = Vec::new();
    let mut results = Vec::new();
    let mut context = Context::configured(path, options);
    let mut fit = super::super::refit::audit::Collector::new(path, options, Some(variant));
    let mut estimator = new_estimator(options, Some(variant), prior)?;
    let mut truths: BTreeMap<Key, Truth> = BTreeMap::new();
    let mut reader = super::super::parallel::open(path)?;
    for record in reader.by_ref() {
        let record = match record {
            Ok(record) => record,
            Err(ReadError::HeaderMismatch) => break,
            Err(error) => return Err(error),
        };
        if let Some(t) = record.row.t() {
            for run in active.extract_if(.., |run| t >= run.run.end_us) {
                results.push(run.finish());
            }
            // Fork before any row stamped with the start can teach a model.
            while let Some((index, run)) = pending.pop_front_if(|(_, run)| t >= run.start_us) {
                active.push(Active::new(index, run, variant, &estimator, &context));
            }
        }
        context.before_row(&record, &mut estimator);
        if let Some(fit) = &mut fit {
            fit.origin(record.row.t());
            fit.observe(&estimator, record.row.t().unwrap_or(0));
        }
        Learning::reconnect(&record.row, &mut estimator);
        for run in &mut active {
            run.context.before_row(&record, &mut run.estimator);
            Learning::reconnect(&record.row, &mut run.estimator);
            if let Some(t) = record.row.t() {
                run.end_posture = settings.posture(run.context.hmd(t));
            }
        }
        let Row::Pose(pose) = &record.row else {
            continue;
        };
        let Some(dev) = pose.dev else { continue };
        let key = Key(pose.slot, dev);
        if let Some(fit) = &mut fit {
            fit.tracker(key);
        }
        let hmd = context.hmd(pose.t);
        let value = context.convert(pose, record.space.as_deref(), false);
        let truth = truths.entry(key).or_default();
        let flags = pose_flags(
            pose,
            value.as_ref(),
            record.space.is_some(),
            truth.previous.as_ref(),
            hmd,
        );
        let recorded = Recorded {
            usable: truth.observe(pose.t, flags, guard_us),
            posture: settings.posture(hmd),
            teach: settings.teaches(variant, hmd),
        };
        if let Some(value) = value {
            truth.previous = Some((pose.t, value.truth));
            let output = estimator.step_if(value.sample, &context.refs(), recorded.teach);
            if let Some(fit) = &mut fit {
                fit.observe(&estimator, pose.t);
            }
            context.remember(key, value.sample, &output);
            observe(Seen::Open {
                estimator: &estimator,
            });
        }
        for run in &mut active {
            run.pose(&record, &recorded, observe);
        }
    }
    results.extend(active.into_iter().map(Active::finish));
    results.sort_by_key(|result| result.run);
    // The plan came from the same recording, so every interval must be here.
    if !pending.is_empty() {
        return Err(ReadError::InvalidInput);
    }
    Ok(Replay {
        measured: results,
        fit: fit.map(|fit| fit.finish(&estimator)),
    })
}
