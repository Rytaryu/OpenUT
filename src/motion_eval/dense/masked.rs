//! Replays one variant and measures the trackers that each interval hides.

use std::collections::VecDeque;
use std::path::Path;

use openut_space::estimate::{EstimateOutput, Estimator, Gate, Method, Reference, TrackerSample};

use crate::motion_record::{ReadError, Row};

use super::super::comparison::IntervalSample;
use super::super::long::CELL;
use super::super::prior::Input;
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
    pub mix: Option<MixSummary>,
    pub leg: Option<LegSummary>,
}

/// Only poses which actually used a mixture contribute to this mean. Missing
/// diagnostics are not zero-weight observations, including before the first turn.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct MixSummary {
    pub leverage_max: Option<f64>,
    hold_weight_sum: f64,
    samples: u64,
}

impl MixSummary {
    fn add(&mut self, leverage: f64, hold_weight: f64) {
        if !leverage.is_finite()
            || leverage < 0.0
            || !hold_weight.is_finite()
            || !(0.0..=1.0).contains(&hold_weight)
        {
            return;
        }
        self.leverage_max = Some(self.leverage_max.map_or(leverage, |old| old.max(leverage)));
        self.hold_weight_sum += hold_weight;
        self.samples += 1;
    }

    pub fn hold_weight_mean(self) -> Option<f64> {
        (self.samples != 0).then(|| self.hold_weight_sum / self.samples as f64)
    }
}

/// Usage covers every measured tenth, even before the geometry is available.
/// The fit residual is averaged only over poses which used it.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct LegSummary {
    pub cells: u64,
    pub used_cells: u64,
    sigma_sum: f64,
    samples: u64,
}

impl LegSummary {
    fn observe(&mut self, new_cell: bool, sigma: Option<f64>) {
        self.cells += u64::from(new_cell);
        if let Some(sigma) = sigma.filter(|v| v.is_finite() && *v > 0.0) {
            self.used_cells += u64::from(new_cell);
            self.sigma_sum += sigma;
            self.samples += 1;
        }
    }

    pub fn add(&mut self, other: Self) {
        self.cells += other.cells;
        self.used_cells += other.used_cells;
        self.sigma_sum += other.sigma_sum;
        self.samples += other.samples;
    }

    pub fn sigma_mean(self) -> Option<f64> {
        (self.samples != 0).then(|| self.sigma_sum / self.samples as f64)
    }
}

struct Measuring {
    loss: Loss,
    cell: Option<u64>,
    estimate: Shares,
    hold: Shares,
    mix: Option<MixSummary>,
    leg: Option<LegSummary>,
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
        let diagnostic = (self.mix.is_some() || self.leg.is_some())
            .then(|| estimator.mix_diagnostics(value.sample.dev))
            .flatten();
        if let Some(summary) = &mut self.mix
            && let Some(diagnostic) = diagnostic
        {
            summary.add(diagnostic.leverage, diagnostic.hold_weight);
        }
        let cell = elapsed / CELL;
        let new_cell = self.cell.replace(cell) != Some(cell);
        if let Some(summary) = &mut self.leg {
            summary.observe(new_cell, diagnostic.and_then(|value| value.leg_sigma_m));
        }
        if new_cell {
            self.estimate.count((output.position - value.truth).norm());
            self.hold.count((value.hold - value.truth).norm());
        }
    }

    fn finish(self, estimator: &Estimator) -> Measured {
        Measured {
            sample: self.loss.finish(estimator),
            estimate: self.estimate,
            hold: self.hold,
            mix: self.mix,
            leg: self.leg,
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
        estimator: &'a Estimator,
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
    prior: Option<&Input>,
    runs: &[RunPlan],
    observe: &mut impl FnMut(Seen<'_>),
) -> Result<Vec<Vec<Vec<Measured>>>, ReadError> {
    replay_detailed(path, options, variant, prior, runs, observe).map(|result| result.measured)
}

pub(super) fn replay_detailed(
    path: &Path,
    options: &Options,
    variant: &Variant,
    prior: Option<&Input>,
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
                                    mix: (variant.method == Method::Ridge
                                        && variant.gate == Gate::Turn
                                        && variant.params.ood_mix != 0.0)
                                        .then(MixSummary::default),
                                    leg: (variant.method == Method::Ridge
                                        && variant.gate == Gate::Turn
                                        && variant.params.leg == 1.0)
                                        .then(LegSummary::default),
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
                        estimator: &run.estimator,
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

#[cfg(test)]
mod leg_tests {
    use super::LegSummary;

    #[test]
    fn usage_counts_every_measured_tenth_and_residuals_count_only_hybrid_poses() {
        let mut early = LegSummary::default();
        early.observe(true, None);
        early.observe(false, Some(0.02));
        early.observe(true, Some(0.03));
        let mut late = LegSummary::default();
        late.observe(true, Some(0.07));
        late.observe(true, None);
        late.observe(false, Some(f64::NAN));

        early.add(late);
        assert_eq!((early.used_cells, early.cells), (2, 4));
        assert!((early.sigma_mean().unwrap() - 0.04).abs() < 1e-15);
    }
}

#[cfg(test)]
mod mix_tests {
    use super::MixSummary;

    #[test]
    fn actual_mixture_poses_decide_the_mean_including_zero_hold_weight() {
        let mut summary = MixSummary::default();
        assert_eq!(summary.leverage_max, None);
        assert_eq!(summary.hold_weight_mean(), None);
        for (leverage, weight) in [(0.25, 0.0), (4.0, 0.3), (9.0, 0.9)] {
            summary.add(leverage, weight);
        }
        assert_eq!(summary.leverage_max, Some(9.0));
        assert!((summary.hold_weight_mean().unwrap() - 0.4).abs() < 1e-15);
        for (leverage, weight) in [
            (f64::NAN, 0.5),
            (-1.0, 0.5),
            (1.0, f64::INFINITY),
            (1.0, 1.1),
        ] {
            summary.add(leverage, weight);
        }
        assert_eq!(summary.samples, 3);
        assert_eq!(summary.leverage_max, Some(9.0));
        assert!((summary.hold_weight_mean().unwrap() - 0.4).abs() < 1e-15);
    }
}
