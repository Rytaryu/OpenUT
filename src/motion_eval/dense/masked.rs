//! Replays one variant and measures the trackers that each interval hides.

use std::collections::VecDeque;
use std::path::Path;

use openut_space::estimate::{EstimateOutput, Estimator, PriorSnapshot, Reference, TrackerSample};

use crate::motion_record::{ReadError, Row};

use super::super::comparison::IntervalSample;
use super::super::long::CELL;
use super::super::replay::{Context, Converted, Key, Learning, Loss, exceeds, new_estimator};
use super::super::{Options, Variant};
use super::plan::RunPlan;

/// Time by error, in tenths of a second. The first pose of each tenth decides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Shares {
    pub cells: u64,
    pub within_10: u64,
    pub over_30: u64,
}

impl Shares {
    fn count(&mut self, error: f64) {
        self.cells += 1;
        self.within_10 += u64::from(!exceeds(error, 0.10));
        self.over_30 += u64::from(exceeds(error, 0.30));
    }

    pub fn add(&mut self, other: Self) {
        self.cells += other.cells;
        self.within_10 += other.within_10;
        self.over_30 += other.over_30;
    }
}

/// One length of one hidden tracker. Only distances and times can leave here.
#[derive(Clone, Debug)]
pub(super) struct Measured {
    pub sample: IntervalSample,
    pub estimate: Shares,
    pub hold: Shares,
}

struct Measuring {
    loss: Loss,
    cell: Option<u64>,
    estimate: Shares,
    hold: Shares,
}

impl Measuring {
    fn add(
        &mut self,
        elapsed: u64,
        output: &EstimateOutput,
        value: &Converted,
        estimator: &Estimator,
    ) {
        self.loss.add(output, value, estimator);
        let cell = elapsed / CELL;
        if self.cell.replace(cell) != Some(cell) {
            self.estimate.count((output.position - value.truth).norm());
            self.hold.count((value.hold - value.truth).norm());
        }
    }

    fn finish(self, estimator: &Estimator) -> Measured {
        Measured {
            sample: self.loss.finish(estimator),
            estimate: self.estimate,
            hold: self.hold,
        }
    }
}

struct Target {
    key: Key,
    /// The lengths that have not ended, in ascending length.
    measuring: VecDeque<Measuring>,
    measured: Vec<Measured>,
}

struct Active<'a> {
    index: usize,
    run: &'a RunPlan,
    estimator: Estimator,
    context: Context,
    targets: Vec<Target>,
}

impl Active<'_> {
    /// The estimator never looks ahead, so one replay to the longest end gives
    /// the shorter lengths as well.
    fn end_until(&mut self, t: u64) {
        for target in &mut self.targets {
            while let Some(measuring) = target
                .measuring
                .pop_front_if(|measuring| t >= measuring.loss.end_us())
            {
                target.measured.push(measuring.finish(&self.estimator));
            }
        }
    }

    fn finish(mut self) -> (usize, Vec<Vec<Measured>>) {
        self.end_until(u64::MAX);
        let measured = self.targets.into_iter().map(|target| target.measured);
        (self.index, measured.collect())
    }
}

/// What the replay did with one pose. Only tests look at it.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) enum Seen<'a> {
    /// The unmasked estimator, after it used a pose.
    Open { estimator: &'a Estimator },
    Hidden {
        run: &'a RunPlan,
        key: Key,
        sample: &'a TrackerSample,
        references: &'a [Reference],
        output: &'a EstimateOutput,
    },
}

/// The results are in the order of `runs`, of `RunPlan::targets` and of
/// `Target::windows`.
pub(super) struct Replay {
    pub measured: Vec<Vec<Vec<Measured>>>,
    pub fit: Option<super::super::refit::audit::Captured>,
}

#[cfg(test)]
pub(super) fn replay(
    path: &Path,
    options: &Options,
    variant: &Variant,
    prior: Option<&PriorSnapshot>,
    runs: &[RunPlan],
    observe: &mut impl FnMut(Seen<'_>),
) -> Result<Vec<Vec<Vec<Measured>>>, ReadError> {
    replay_detailed(path, options, variant, prior, runs, observe).map(|result| result.measured)
}

pub(super) fn replay_detailed(
    path: &Path,
    options: &Options,
    variant: &Variant,
    prior: Option<&PriorSnapshot>,
    runs: &[RunPlan],
    observe: &mut impl FnMut(Seen<'_>),
) -> Result<Replay, ReadError> {
    let mut pending: VecDeque<_> = runs.iter().enumerate().collect();
    let mut active: Vec<Active<'_>> = Vec::new();
    let mut results = Vec::new();
    let mut context = Context::configured(path, options);
    let mut fit = super::super::refit::audit::Collector::new(path, options, Some(variant));
    let mut estimator = new_estimator(options, Some(variant), prior)?;
    let mut learning = Learning::default();
    let mut reader = super::super::parallel::open(path)?;
    for record in reader.by_ref() {
        let record = match record {
            Ok(record) => record,
            Err(ReadError::HeaderMismatch) => break,
            Err(error) => return Err(error),
        };
        learning.origin(record.row.t());
        if let Some(t) = record.row.t() {
            for run in active.extract_if(.., |run| t >= run.run.end_us) {
                results.push(run.finish());
            }
            for run in &mut active {
                run.end_until(t);
            }
            // Copy before any row stamped with the start can teach a model.
            while let Some((index, run)) = pending.pop_front_if(|(_, run)| t >= run.start_us) {
                active.push(Active {
                    index,
                    run,
                    estimator: estimator.clone(),
                    context: context.fork_hiding(|dev| run.hides(dev)),
                    targets: run
                        .targets
                        .iter()
                        .map(|target| Target {
                            key: target.key,
                            measuring: target
                                .windows
                                .iter()
                                .map(|window| Measuring {
                                    loss: Loss::new(
                                        target.key,
                                        run.start_us,
                                        window.length_us,
                                        &estimator,
                                        &learning,
                                        options.prior.is_some(),
                                    ),
                                    cell: None,
                                    estimate: Shares::default(),
                                    hold: Shares::default(),
                                })
                                .collect(),
                            measured: Vec::new(),
                        })
                        .collect(),
                });
            }
        }
        let reset = context.before_row(&record, &mut estimator);
        if let Some(fit) = &mut fit {
            fit.origin(record.row.t());
            fit.observe(&estimator, record.row.t().unwrap_or(0));
        }
        learning.before_row(&record.row, reset, &mut estimator);
        for run in &mut active {
            run.context.before_row(&record, &mut run.estimator);
            Learning::reconnect(&record.row, &mut run.estimator);
        }
        if let Row::Pose(pose) = &record.row
            && let Some(dev) = pose.dev
        {
            let key = Key(pose.slot, dev);
            if let Some(fit) = &mut fit {
                fit.tracker(key);
            }
            let space = record.space.as_deref();
            let teach = options.long_settings.teaches(variant, context.hmd(pose.t));
            for run in &mut active {
                let hidden = run.run.hides(u32::from(dev));
                let Some(value) = run.context.convert(pose, space, hidden) else {
                    continue;
                };
                let references = run.context.refs();
                let output = run.estimator.step_if(value.sample, &references, teach);
                if hidden {
                    observe(Seen::Hidden {
                        run: run.run,
                        key,
                        sample: &value.sample,
                        references: &references,
                        output: &output,
                    });
                }
                if let Some(target) = run.targets.iter_mut().find(|target| target.key == key) {
                    let elapsed = pose.t - run.run.start_us;
                    for measuring in &mut target.measuring {
                        measuring.add(elapsed, &output, &value, &run.estimator);
                    }
                }
                run.context.remember(key, value.sample, &output);
            }
            if let Some(value) = context.convert(pose, space, false) {
                let output = estimator.step_if(value.sample, &context.refs(), teach);
                if let Some(fit) = &mut fit {
                    fit.observe(&estimator, pose.t);
                }
                learning.reset_events(key, &value.sample, &output);
                context.remember(key, value.sample, &output);
                observe(Seen::Open {
                    estimator: &estimator,
                });
            }
        }
        if let Some(t) = record.row.t() {
            for run in active.iter_mut().filter(|run| run.run.start_us == t) {
                for measuring in run.targets.iter_mut().flat_map(|t| &mut t.measuring) {
                    measuring.loss.refresh(&learning);
                }
            }
        }
    }
    results.extend(active.into_iter().map(Active::finish));
    results.sort_by_key(|(index, _)| *index);
    // The plan came from the same recording, so every interval must be here.
    if !pending.is_empty() {
        return Err(ReadError::InvalidInput);
    }
    Ok(Replay {
        measured: results.into_iter().map(|(_, measured)| measured).collect(),
        fit: fit.map(|fit| fit.finish(&estimator)),
    })
}
