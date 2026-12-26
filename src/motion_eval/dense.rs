//! Simulated losses that start every few seconds and may overlap.
//!
//! The recording alone decides the intervals and how they are divided (`plan`).
//! `masked` replays every variant over them, and `report` turns the
//! coordinate-free results into tables.

mod arguments;
mod masked;
mod plan;
pub(super) mod report;

use crate::motion_record::ReadError;

use super::runaways::settings;
use super::{Options, prior};
pub(super) use arguments::Arguments;
use report::DenseReport;

const SECOND: u64 = 1_000_000;
/// Overlapping intervals are not independent samples. The number of blocks of
/// this length that hold an interval tells how much recording is behind them.
const BLOCK: u64 = 300 * SECOND;

/// Part of one night, from the start of its recording.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Range {
    /// Counted from one.
    pub night: usize,
    pub from_us: u64,
    pub to_us: u64,
}

impl Range {
    /// The time that both ranges cover.
    fn overlap(&self, other: &Self) -> u64 {
        if self.night != other.night {
            return 0;
        }
        self.to_us
            .min(other.to_us)
            .saturating_sub(self.from_us.max(other.from_us))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub name: String,
    pub range: Range,
}

/// Where a tracker's recorded position is known to be wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skip {
    pub range: Range,
    /// Every tracker without one.
    pub slot: Option<char>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DenseSettings {
    pub step_us: u64,
    /// Ascending.
    pub lengths_us: Vec<u64>,
    pub together_feet: bool,
    pub segments: Vec<Segment>,
    pub skips: Vec<Skip>,
    /// Inputs with a larger leverage count as not learned.
    pub novel_lev: f64,
}

/// Whether the models had learned poses like those of an interval.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Novel {
    In,
    Edge,
    Out,
    /// No model was ready at the start.
    None,
}

impl Novel {
    fn name(self) -> &'static str {
        match self {
            Self::In => "in",
            Self::Edge => "edge",
            Self::Out => "out",
            Self::None => "none",
        }
    }
}

pub(super) fn evaluate(options: &Options, dense: &DenseSettings) -> Result<DenseReport, ReadError> {
    let variants = if options.variants.is_empty() {
        vec![options.default_variant()]
    } else {
        options.variants.clone()
    };
    let priors = prior::nights(options, &variants)?;
    let indices: Vec<_> = (0..options.paths.len()).collect();
    let plans = super::parallel::map_ordered(&indices, options.jobs, |&night| {
        plan::plan(
            &options.paths[night],
            night + 1,
            &options.long_settings,
            dense,
        )
    })?;
    let runs: Vec<_> = plans
        .iter()
        .map(|plan| plan.runs(options.together, dense.together_feet))
        .collect();
    let tasks: Vec<_> = indices
        .iter()
        .flat_map(|&night| (0..variants.len()).map(move |variant| (night, variant)))
        .collect();
    let results = super::parallel::map_ordered(&tasks, options.jobs, |&(night, variant)| {
        let prior = priors[variant]
            .as_ref()
            .and_then(|inputs| inputs.get(night));
        masked::replay(
            &options.paths[night],
            options,
            &variants[variant],
            prior,
            &runs[night],
            &mut |_| {},
        )
    })?;
    let mut results = results.into_iter();
    let nights = plans
        .into_iter()
        .enumerate()
        .map(|(night, plan)| {
            report::night(
                night + 1,
                plan,
                &runs[night],
                results.by_ref().take(variants.len()).collect(),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(report::assemble(
        options,
        dense,
        variants.iter().map(settings).collect(),
        nights,
    ))
}

#[cfg(test)]
mod tests;
