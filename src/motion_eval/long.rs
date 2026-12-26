//! Losses of up to fifteen minutes, simulated by hiding recorded trackers.
//!
//! The recording alone decides where each interval starts and ends, so every
//! variant is measured over the same intervals (`plan`). `masked` replays them,
//! and `report` turns the coordinate-free results into tables.

mod masked;
mod plan;
pub(super) mod report;

pub(super) use masked::Source;
use openut_space::Vec3;
use openut_space::estimate::{Estimator, Reference};
use serde::Serialize;

use crate::motion_record::ReadError;

use super::replay::exceeds;
use super::{Options, Variant, prior};
use report::LongReport;

const SECOND: u64 = 1_000_000;
/// One error sample stands for this much time.
pub(super) const CELL: u64 = 100_000;
const CELLS_PER_S: u64 = SECOND / CELL;
/// Shorter intervals are counted but not measured.
const SHORTEST: u64 = 60 * SECOND;
/// A tracker without a pose for this long is not connected.
pub(super) const POSE_GAP: u64 = SECOND;

/// Values of the evaluation itself. They apply to every variant, because a
/// variant with its own values would be measured over other intervals.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct LongSettings {
    pub long_step_s: f64,
    pub long_max_s: f64,
    pub long_learn_s: f64,
    pub long_truth_guard_s: f64,
    pub posture_low_m: f64,
    pub posture_stand_m: f64,
}

impl Default for LongSettings {
    fn default() -> Self {
        Self {
            long_step_s: 600.0,
            long_max_s: 900.0,
            long_learn_s: 300.0,
            long_truth_guard_s: 5.0,
            posture_low_m: 0.8,
            posture_stand_m: 1.4,
        }
    }
}

impl LongSettings {
    /// Whether `name` is one of these values.
    pub(super) fn has(name: &str) -> bool {
        Self::default().field(name).is_some()
    }

    fn field(&mut self, name: &str) -> Option<(&mut f64, std::ops::RangeInclusive<f64>)> {
        const DAY: f64 = 86_400.0;
        Some(match name {
            "long_step_s" => (&mut self.long_step_s, 60.0..=DAY),
            // A tracker goes to sleep after fifteen minutes of loss.
            "long_max_s" => (&mut self.long_max_s, 60.0..=900.0),
            "long_learn_s" => (&mut self.long_learn_s, 1.0..=DAY),
            "long_truth_guard_s" => (&mut self.long_truth_guard_s, 0.0..=60.0),
            "posture_low_m" => (&mut self.posture_low_m, 0.0..=3.0),
            "posture_stand_m" => (&mut self.posture_stand_m, 0.0..=3.0),
            _ => return None,
        })
    }

    pub(super) fn set(&mut self, name: &str, value: &str) -> Option<()> {
        let (field, range) = self.field(name)?;
        *field = value.parse().ok().filter(|value| range.contains(value))?;
        Some(())
    }

    pub(super) fn valid(&self) -> bool {
        self.posture_low_m < self.posture_stand_m
    }

    /// Recorded heights are f32, so the bounds tolerate their rounding.
    pub(super) fn posture(&self, hmd: Option<Reference>) -> Posture {
        match hmd {
            None => Posture::Unknown,
            Some(hmd) if exceeds(self.posture_low_m, hmd.position.y) => Posture::Low,
            Some(hmd) if exceeds(self.posture_stand_m, hmd.position.y) => Posture::Sit,
            Some(_) => Posture::Stand,
        }
    }

    /// Whether a pose at this HMD height may train the variant's models.
    pub(super) fn teaches(&self, variant: &Variant, hmd: Option<Reference>) -> bool {
        variant
            .unseen
            .posture()
            .is_none_or(|unseen| unseen != self.posture(hmd))
    }
}

pub(super) fn micros(seconds: f64) -> u64 {
    (seconds * SECOND as f64).round() as u64
}

/// The posture that a variant is kept from learning.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Unseen {
    #[default]
    None,
    Low,
    Sit,
    Stand,
}

impl Unseen {
    pub(super) fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "none" => Self::None,
            "low" => Self::Low,
            "sit" => Self::Sit,
            "stand" => Self::Stand,
            _ => return None,
        })
    }

    fn posture(self) -> Option<Posture> {
        Some(match self {
            Self::None => return None,
            Self::Low => Posture::Low,
            Self::Sit => Posture::Sit,
            Self::Stand => Posture::Stand,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Posture {
    Low,
    Sit,
    Stand,
    Unknown,
}

impl Posture {
    pub(super) const ALL: [Self; 4] = [Self::Low, Self::Sit, Self::Stand, Self::Unknown];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Sit => "sit",
            Self::Stand => "stand",
            Self::Unknown => "unknown",
        }
    }
}

/// Which trackers one replay hides.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum HiddenSet {
    One,
    Feet,
    All,
}

impl HiddenSet {
    pub(super) const ALL: [Self; 3] = [Self::One, Self::Feet, Self::All];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::One => "one",
            Self::Feet => "feet",
            Self::All => "all",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum BodyPart {
    Torso,
    Foot,
    Unknown,
}

impl BodyPart {
    pub(super) const ALL: [Self; 3] = [Self::Torso, Self::Foot, Self::Unknown];

    pub(super) fn of(estimator: &Estimator, dev: u32) -> Self {
        match estimator.parts_status().torso {
            None => Self::Unknown,
            Some(torso) if torso == dev => Self::Torso,
            Some(_) => Self::Foot,
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Torso => "torso",
            Self::Foot => "foot",
            Self::Unknown => "unknown",
        }
    }
}

/// Why an interval ended. The order settles ends that coincide.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Stop {
    Full,
    Reset,
    Reconnect,
    Idle,
    End,
}

impl Stop {
    const ALL: [Self; 5] = [
        Self::Full,
        Self::Reset,
        Self::Reconnect,
        Self::Idle,
        Self::End,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Reset => "reset",
            Self::Reconnect => "reconnect",
            Self::Idle => "idle",
            Self::End => "end",
        }
    }
}

/// Follows one tracker's poses and tells which can serve as ground truth.
#[derive(Clone, Debug, Default)]
struct Truth {
    previous: Option<(u64, Vec3)>,
    last_at: Option<u64>,
    clear_from: u64,
}

impl Truth {
    /// `flags` are the reasons of `select::pose_flags` against this pose.
    fn observe(&mut self, at: u64, flags: u16, guard_us: u64) -> bool {
        if self
            .last_at
            .is_none_or(|last| at.saturating_sub(last) >= POSE_GAP)
        {
            self.clear_from = self.clear_from.max(at);
        }
        self.last_at = Some(at);
        if flags != 0 {
            // With no guard, only the pose itself is unusable.
            self.clear_from = at.saturating_add(guard_us.max(1));
        }
        at >= self.clear_from
    }
}

pub(super) fn evaluate(options: &Options) -> Result<LongReport, ReadError> {
    let variants = if options.variants.is_empty() {
        vec![options.default_variant()]
    } else {
        options.variants.clone()
    };
    let priors = prior::nights(options, &variants)?;
    let indices: Vec<_> = (0..options.paths.len()).collect();
    let plans = super::parallel::map_ordered(&indices, options.jobs, |&night| {
        let one = super::refit::for_night(options, night);
        let events = super::refit::events_for_path(&one, &options.paths[night]);
        if events.is_empty() {
            plan::plan(&options.paths[night], &options.long_settings)
        } else {
            plan::plan_with_refits(&options.paths[night], &options.long_settings, &events)
        }
    })?;
    let tasks: Vec<_> = (0..options.paths.len())
        .flat_map(|night| (0..variants.len()).map(move |variant| (night, variant)))
        .collect();
    let results = super::parallel::map_ordered(&tasks, options.jobs, |&(night, variant)| {
        let prior = priors[variant]
            .as_ref()
            .and_then(|inputs| inputs.get(night));
        masked::replay_detailed(
            &options.paths[night],
            &super::refit::for_night(options, night),
            &variants[variant],
            prior,
            &plans[night],
            &mut |_| {},
        )
    })?;
    let mut fit = None;
    let results: Vec<_> = results
        .into_iter()
        .enumerate()
        .map(|(index, result)| {
            let night = index / variants.len();
            if let Some(captured) = result.fit {
                let mut samples = Vec::new();
                for measured in &result.measured {
                    let run = &plans[night].runs[measured.run];
                    for (tracker, measured) in run.hidden.iter().zip(&measured.trackers) {
                        if measured.samples.is_empty() {
                            continue;
                        }
                        let measures = |estimate: bool| {
                            let values: Vec<_> = measured
                                .samples
                                .iter()
                                .map(|s| f64::from(if estimate { s.estimate } else { s.hold }))
                                .collect();
                            super::comparison::Measures {
                                mean_m: values.iter().sum::<f64>() / values.len() as f64,
                                end_m: measured.end.map_or(*values.last().unwrap(), |e| {
                                    f64::from(if estimate { e.estimate } else { e.hold })
                                }),
                                max_m: values.into_iter().fold(0.0, f64::max),
                            }
                        };
                        let estimate = measures(true);
                        samples.push(super::refit::metrics::ScopedInterval {
                            set: run.set.name(),
                            sample: super::comparison::IntervalSample {
                                tracker: tracker.key.name(),
                                start_us: run.start_us.saturating_sub(plans[night].origin_us),
                                length_us: run.length_us(),
                                hold: measures(false),
                                estimate: super::comparison::VariantInterval {
                                    mean_m: estimate.mean_m,
                                    end_m: estimate.end_m,
                                    max_m: estimate.max_m,
                                    ..Default::default()
                                },
                                ..Default::default()
                            },
                        });
                    }
                }
                super::refit::metrics::append(
                    &mut fit,
                    super::refit::metrics::attach(captured, &samples, plans[night].refit_skipped),
                );
            }
            result.measured
        })
        .collect();
    let mut results = results.into_iter();
    let nights: Vec<_> = plans
        .into_iter()
        .map(|plan| (plan, results.by_ref().take(variants.len()).collect()))
        .collect();
    let mut report = report::assemble(options, &variants, &nights)?;
    report.fit = fit;
    Ok(report)
}

#[cfg(test)]
pub(super) mod tests;
