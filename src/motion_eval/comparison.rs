//! Comparisons use the same recording-selected intervals for every variant.

use std::collections::BTreeMap;
use std::io::{self, Write};

use serde::{Serialize, Serializer};

use super::prior_diagnostics::NightParts;
use super::report::{Distribution, ReadCounts, Report};
use super::{Options, prior, replay};
use crate::motion_record::ReadError;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Measures {
    pub mean_m: f64,
    pub end_m: f64,
    pub max_m: f64,
}

#[derive(Clone, Debug, Default)]
pub(super) struct VariantInterval {
    pub model: bool,
    pub ridge: bool,
    pub used: Option<String>,
    pub refs: Option<Vec<String>>,
    pub reason: Option<String>,
    pub score_m: Option<f64>,
    pub mean_m: f64,
    pub end_m: f64,
    pub max_m: f64,
    pub clamped: bool,
    pub switched: bool,
    pub fixing: bool,
    pub turn_s: Option<f64>,
    pub turn_deg: f64,
    pub switches: u64,
    pub model_swaps: u64,
    pub swap_m: Option<f64>,
    pub ood_s: f64,
    pub guard: u64,
    pub part: Option<Option<String>>,
    pub prior: Option<bool>,
    pub hip: Option<bool>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct IntervalSample {
    pub tracker: String,
    pub length_us: u64,
    pub start_us: u64,
    pub learn_us: u64,
    pub hold: Measures,
    pub early_hold_max_m: f64,
    pub estimate: VariantInterval,
}

#[derive(Clone, Debug, Default)]
pub(super) struct ReadySample {
    pub tracker: String,
    pub reset_us: u64,
    pub full_min: Option<f64>,
    pub empty_min: Option<f64>,
    pub joint_min: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct NightReplay {
    pub night: usize,
    pub report: Report,
    pub intervals: Vec<IntervalSample>,
    pub readiness: Vec<ReadySample>,
    pub parts: Option<NightParts>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct VariantReplay {
    pub nights: Vec<NightReplay>,
}

/// Keep metres at full precision until presentation. Only scalar distances can
/// enter this type; positions and orientations have no reporting representation.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cm(pub Option<f64>);

impl Serialize for Cm {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0
            .map(|m| distance_tenths(m) / 10.0)
            .serialize(serializer)
    }
}

fn distance_tenths(metres: f64) -> f64 {
    let value = (metres * 1000.0).round();
    if value == 0.0 { 0.0 } else { value }
}

pub(super) fn round(value: f64) -> f64 {
    let value = (value * 10.0).round() / 10.0;
    if value == 0.0 { 0.0 } else { value }
}

pub(super) fn decimal<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    round(*value).serialize(serializer)
}

pub(super) fn optional_decimal<S: Serializer>(
    value: &Option<f64>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    value.map(round).serialize(serializer)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Motion {
    Still,
    Moving,
    Late,
    Other,
}

impl Motion {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Still => "still",
            Self::Moving => "moving",
            Self::Late => "late",
            Self::Other => "other",
        }
    }
}

pub(super) fn classify(sample: &IntervalSample) -> Motion {
    // Match the existing evaluator's f32 coordinate boundary tolerance.
    // A JSON 3 cm value must not become still after its f32 round trip.
    if replay::exceeds(0.03, sample.hold.max_m) {
        Motion::Still
    } else if !replay::exceeds(0.10, sample.hold.max_m) {
        if sample.length_us >= 3_000_000 && !replay::exceeds(sample.early_hold_max_m, 0.03) {
            Motion::Late
        } else {
            Motion::Moving
        }
    } else {
        Motion::Other
    }
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct IntervalErrors {
    pub mean_cm: Cm,
    pub end_cm: Cm,
    pub max_cm: Cm,
}

impl From<&Measures> for IntervalErrors {
    fn from(value: &Measures) -> Self {
        Self {
            mean_cm: Cm(Some(value.mean_m)),
            end_cm: Cm(Some(value.end_m)),
            max_cm: Cm(Some(value.max_m)),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct IntervalVariant {
    pub model: bool,
    pub ridge: bool,
    pub used: Option<String>,
    pub refs: Option<Vec<String>>,
    pub reason: Option<String>,
    pub score_cm: Cm,
    pub mean_cm: Cm,
    pub end_cm: Cm,
    pub max_cm: Cm,
    pub clamped: bool,
    pub switched: bool,
    pub fixing: bool,
    #[serde(serialize_with = "optional_decimal")]
    pub turn_s: Option<f64>,
    pub turn_deg: f64,
    pub switches: u64,
    pub model_swaps: u64,
    pub swap_cm: Cm,
    #[serde(serialize_with = "decimal")]
    pub ood_s: f64,
    pub guard: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prior: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hip: Option<bool>,
}

impl From<&VariantInterval> for IntervalVariant {
    fn from(value: &VariantInterval) -> Self {
        Self {
            model: value.model,
            ridge: value.ridge,
            used: value.used.clone(),
            refs: value.refs.clone(),
            reason: value.reason.clone(),
            score_cm: Cm(value.score_m),
            mean_cm: Cm(Some(value.mean_m)),
            end_cm: Cm(Some(value.end_m)),
            max_cm: Cm(Some(value.max_m)),
            clamped: value.clamped,
            switched: value.switched,
            fixing: value.fixing,
            turn_s: value.turn_s,
            turn_deg: value.turn_deg,
            switches: value.switches,
            model_swaps: value.model_swaps,
            swap_cm: Cm(value.swap_m),
            ood_s: value.ood_s,
            guard: value.guard,
            part: value.part.clone(),
            prior: value.prior,
            hip: value.hip,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct IntervalRow {
    pub night: usize,
    pub tracker: String,
    pub length_s: f64,
    #[serde(serialize_with = "decimal")]
    pub start_s: f64,
    #[serde(serialize_with = "decimal")]
    pub learn_min: f64,
    pub motion: Motion,
    pub together: bool,
    pub hold: IntervalErrors,
    pub variants: BTreeMap<String, IntervalVariant>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(super) struct SummaryErrors {
    pub mean_cm: Cm,
    pub end_cm: Cm,
    pub end_p95_cm: Cm,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Group {
    pub hold: bool,
    pub night: Option<usize>,
    pub tracker: String,
    pub length_s: f64,
    pub variant: String,
    pub intervals: u64,
    pub model_fraction: f64,
    pub ridge_fraction: f64,
    /// Intervals which left one model kind and returned at least once.
    pub repeated_swaps_fraction: f64,
    pub max_model_swaps: u64,
    pub all: SummaryErrors,
    pub moving: SummaryErrors,
    pub still: SummaryErrors,
    pub late: SummaryErrors,
    pub worse_max_by_30cm: u64,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Paired {
    pub night: Option<usize>,
    pub tracker: String,
    pub length_s: f64,
    pub baseline: String,
    pub variant: String,
    pub intervals: u64,
    pub improved_fraction: Option<f64>,
    pub delta_median_cm: Cm,
    pub delta_p95_cm: Cm,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct ReadyRow {
    pub night: usize,
    pub tracker: String,
    pub variant: String,
    #[serde(serialize_with = "decimal")]
    pub reset_s: f64,
    #[serde(serialize_with = "optional_decimal")]
    pub full_min: Option<f64>,
    #[serde(serialize_with = "optional_decimal")]
    pub empty_min: Option<f64>,
    #[serde(serialize_with = "optional_decimal")]
    pub joint_min: Option<f64>,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct ReadyMedian {
    pub tracker: String,
    pub variant: String,
    #[serde(serialize_with = "optional_decimal")]
    pub full_min: Option<f64>,
    #[serde(serialize_with = "optional_decimal")]
    pub empty_min: Option<f64>,
    #[serde(serialize_with = "optional_decimal")]
    pub joint_min: Option<f64>,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Learning {
    pub tracker: String,
    pub length_s: f64,
    pub variant: String,
    pub learn_min: String,
    pub intervals: u64,
    pub model_fraction: Option<f64>,
    pub mean_cm: Cm,
    pub end_cm: Cm,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct NightScore {
    pub night: usize,
    pub variant: String,
    pub m_cm: Cm,
    pub hold_m_cm: Cm,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct CvFold {
    pub night: usize,
    pub selected: Option<String>,
    pub m_cm: Cm,
    pub baseline_m_cm: Cm,
    pub hold_m_cm: Cm,
    pub trackers: Vec<Group>,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct CrossValidation {
    pub folds: Vec<CvFold>,
    pub complete_nights: u64,
    pub improved_nights: u64,
    pub delta_median_cm: Cm,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Actual {
    pub night: usize,
    pub variant: String,
    pub report: Report,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct PartRow {
    pub night: usize,
    pub variant: String,
    #[serde(flatten)]
    pub details: NightParts,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Scenario {
    pub together: bool,
    pub groups: Vec<Group>,
    pub paired: Vec<Paired>,
    pub readiness: Vec<ReadyRow>,
    pub readiness_medians: Vec<ReadyMedian>,
    pub learning: Vec<Learning>,
    pub nights: Vec<NightScore>,
    pub actual: Vec<Actual>,
    pub cv: Option<CrossValidation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parts: Option<Vec<PartRow>>,
    #[serde(skip)]
    pub intervals: Vec<IntervalRow>,
}

#[derive(Clone, Debug, Serialize)]
pub struct VariantSettings {
    pub name: String,
    pub method: &'static str,
    pub gate: &'static str,
    pub runaway: bool,
    pub overrides: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Comparison {
    pub settings: Vec<VariantSettings>,
    pub recordings: usize,
    pub baseline: String,
    pub variant_order: Vec<String>,
    pub skipped: ReadCounts,
    pub scenarios: Vec<Scenario>,
}

pub(super) fn evaluate(options: &Options) -> Result<Comparison, ReadError> {
    let defaults;
    let variants = if options.variants.is_empty() {
        defaults = vec![options.default_variant()];
        &defaults
    } else {
        &options.variants
    };
    let names: Vec<_> = variants.iter().map(|v| v.name.clone()).collect();
    // Build each variant's records once, also when adding the together replay.
    // The source replay always disables priors, so cyclic inputs cannot feed
    // back into the records from which they were constructed.
    let priors = prior::nights(options, variants)?;
    let selections = replay::selections(options)?;
    let mut result = Comparison {
        settings: variants
            .iter()
            .map(|v| VariantSettings {
                name: v.name.clone(),
                method: match v.method {
                    openut_space::estimate::Method::Joint => "joint",
                    openut_space::estimate::Method::Ridge => "ridge",
                },
                gate: match v.gate {
                    openut_space::estimate::Gate::Score => "score",
                    openut_space::estimate::Gate::Turn => "turn",
                },
                runaway: v.runaway,
                overrides: v.overrides.clone(),
            })
            .collect(),
        recordings: options.paths.len(),
        baseline: names[0].clone(),
        variant_order: names.clone(),
        skipped: ReadCounts::default(),
        scenarios: Vec::new(),
    };
    for together in [false, true] {
        if together && !options.together {
            break;
        }
        let tasks: Vec<_> = (0..variants.len())
            .flat_map(|variant| (0..options.paths.len()).map(move |night| (variant, night)))
            .collect();
        let results = super::parallel::map_ordered(&tasks, options.jobs, |&(variant, night)| {
            replay::evaluate_night(
                options,
                Some(&variants[variant]),
                together,
                priors[variant]
                    .as_ref()
                    .and_then(|inputs| inputs.get(night)),
                night,
                &selections[night],
            )
        })?;
        let mut results = results.into_iter();
        let runs: Vec<_> = variants
            .iter()
            .map(|_| VariantReplay {
                nights: results.by_ref().take(options.paths.len()).collect(),
            })
            .collect();
        if !together && let Some(first) = runs.first() {
            for night in &first.nights {
                let counts = &night.report.skipped;
                result.skipped.malformed_lines += counts.malformed_lines;
                result.skipped.unknown_types += counts.unknown_types;
                result.skipped.unknown_fields += counts.unknown_fields;
                result.skipped.order_late += counts.order_late;
                result.skipped.unjoined_segments += counts.unjoined_segments;
                result.skipped.unknown_transform_poses += counts.unknown_transform_poses;
            }
        }
        result.scenarios.push(assemble(
            &names,
            runs,
            options.paths.len(),
            together,
            options.cv,
        )?);
    }
    Ok(result)
}

const HOLD: &str = "<hold>";

type IntervalKey = (usize, String, u64, u64);
type GroupKey = (Option<usize>, String, u64);

fn assemble(
    names: &[String],
    runs: Vec<VariantReplay>,
    recordings: usize,
    together: bool,
    cv: bool,
) -> Result<Scenario, ReadError> {
    if runs.len() != names.len() || names.is_empty() {
        return Err(ReadError::InvalidInput);
    }
    let mut aligned: BTreeMap<IntervalKey, IntervalRow> = BTreeMap::new();
    let mut readiness = Vec::new();
    let mut actual = Vec::new();
    let mut parts = None;
    for (index, (name, run)) in names.iter().zip(runs).enumerate() {
        let mut seen = 0;
        for night in run.nights {
            if let Some(details) = night.parts {
                parts.get_or_insert_with(Vec::new).push(PartRow {
                    night: night.night,
                    variant: name.clone(),
                    details,
                });
            }
            for sample in night.intervals {
                let key = (
                    night.night,
                    sample.tracker.clone(),
                    sample.length_us,
                    sample.start_us,
                );
                let row = if index == 0 {
                    aligned.entry(key).or_insert_with(|| IntervalRow {
                        night: night.night,
                        tracker: sample.tracker.clone(),
                        length_s: sample.length_us as f64 / 1_000_000.0,
                        start_s: sample.start_us as f64 / 1_000_000.0,
                        learn_min: sample.learn_us as f64 / 60_000_000.0,
                        motion: classify(&sample),
                        together,
                        hold: (&sample.hold).into(),
                        variants: BTreeMap::new(),
                    })
                } else {
                    aligned.get_mut(&key).ok_or(ReadError::InvalidInput)?
                };
                if row.motion != classify(&sample)
                    || row.hold.mean_cm != Cm(Some(sample.hold.mean_m))
                    || row.hold.end_cm != Cm(Some(sample.hold.end_m))
                    || row.hold.max_cm != Cm(Some(sample.hold.max_m))
                    || row
                        .variants
                        .insert(name.clone(), (&sample.estimate).into())
                        .is_some()
                {
                    return Err(ReadError::InvalidInput);
                }
                seen += 1;
            }
            for ready in night.readiness {
                readiness.push(ReadyRow {
                    night: night.night,
                    tracker: ready.tracker,
                    variant: name.clone(),
                    reset_s: ready.reset_us as f64 / 1_000_000.0,
                    full_min: ready.full_min,
                    empty_min: ready.empty_min,
                    joint_min: ready.joint_min,
                });
            }
            let mut report = night.report;
            report.combined.artificial.clear();
            for tracker in report.trackers.values_mut() {
                tracker.artificial.clear();
            }
            actual.push(Actual {
                night: night.night,
                variant: name.clone(),
                report,
            });
        }
        if seen != aligned.len() {
            return Err(ReadError::InvalidInput);
        }
    }
    let intervals: Vec<_> = aligned.into_values().collect();
    let mut grouped: BTreeMap<GroupKey, Vec<&IntervalRow>> = BTreeMap::new();
    for row in &intervals {
        let length = (row.length_s * 1_000_000.0).round() as u64;
        for night in [None, Some(row.night)] {
            for tracker in [row.tracker.clone(), "all".to_owned()] {
                grouped
                    .entry((night, tracker, length))
                    .or_default()
                    .push(row);
            }
        }
    }
    let mut groups = Vec::new();
    let mut paired = Vec::new();
    for ((night, tracker, length), rows) in &grouped {
        for name in std::iter::once(HOLD).chain(names.iter().map(String::as_str)) {
            groups.push(group(*night, tracker, *length, name, rows));
        }
        for name in names.iter().skip(1) {
            paired.push(pair(*night, tracker, *length, &names[0], name, rows));
        }
    }
    let learning = learning(&grouped, names);
    let readiness_medians = ready_medians(&readiness, names);
    let mut nights = Vec::new();
    for night in 1..=recordings {
        for name in names {
            nights.push(NightScore {
                night,
                variant: name.clone(),
                m_cm: Cm(night_score(&intervals, night, name)),
                hold_m_cm: Cm(night_score(&intervals, night, HOLD)),
            });
        }
    }
    let cv = cv.then(|| cross_validate(&nights, names, &groups, recordings));
    Ok(Scenario {
        together,
        groups,
        paired,
        readiness,
        readiness_medians,
        learning,
        nights,
        actual,
        cv,
        parts,
        intervals,
    })
}

fn measures(row: &IntervalRow, variant: &str) -> Option<(f64, f64, f64)> {
    if variant == HOLD {
        Some((row.hold.mean_cm.0?, row.hold.end_cm.0?, row.hold.max_cm.0?))
    } else {
        let value = row.variants.get(variant)?;
        Some((value.mean_cm.0?, value.end_cm.0?, value.max_cm.0?))
    }
}

fn moving(motion: Motion) -> bool {
    matches!(motion, Motion::Moving | Motion::Late)
}

fn summary(
    rows: &[&IntervalRow],
    variant: &str,
    include: impl Fn(Motion) -> bool,
) -> SummaryErrors {
    let values: Vec<_> = rows
        .iter()
        .filter(|row| include(row.motion))
        .filter_map(|row| measures(row, variant))
        .collect();
    let means = Distribution::from_values(values.iter().map(|v| v.0));
    let ends = Distribution::from_values(values.iter().map(|v| v.1));
    SummaryErrors {
        mean_cm: Cm(means.median),
        end_cm: Cm(ends.median),
        end_p95_cm: Cm(ends.p95),
    }
}

fn group(
    night: Option<usize>,
    tracker: &str,
    length: u64,
    variant: &str,
    rows: &[&IntervalRow],
) -> Group {
    let models = rows
        .iter()
        .filter(|row| row.variants.get(variant).is_some_and(|v| v.model))
        .count();
    let ridge = rows
        .iter()
        .filter(|row| row.variants.get(variant).is_some_and(|v| v.ridge))
        .count();
    // The fixed baseline never selects a model and therefore reports zero.
    let swaps = || {
        rows.iter()
            .filter_map(|row| row.variants.get(variant).map(|v| v.model_swaps))
    };
    Group {
        night,
        tracker: tracker.to_owned(),
        length_s: length as f64 / 1_000_000.0,
        hold: variant == HOLD,
        variant: if variant == HOLD {
            "hold".to_owned()
        } else {
            variant.to_owned()
        },
        intervals: rows.len() as u64,
        model_fraction: models as f64 / rows.len().max(1) as f64,
        ridge_fraction: ridge as f64 / rows.len().max(1) as f64,
        repeated_swaps_fraction: swaps().filter(|&count| count >= 2).count() as f64
            / rows.len().max(1) as f64,
        max_model_swaps: swaps().max().unwrap_or(0),
        all: summary(rows, variant, |_| true),
        moving: summary(rows, variant, moving),
        still: summary(rows, variant, |m| m == Motion::Still),
        late: summary(rows, variant, |m| m == Motion::Late),
        worse_max_by_30cm: rows
            .iter()
            .filter(|row| {
                measures(row, variant)
                    .zip(row.hold.max_cm.0)
                    .is_some_and(|(v, hold)| v.2 >= hold + 0.3)
            })
            .count() as u64,
    }
}

fn pair(
    night: Option<usize>,
    tracker: &str,
    length: u64,
    baseline: &str,
    variant: &str,
    rows: &[&IntervalRow],
) -> Paired {
    let delta: Vec<_> = rows
        .iter()
        .filter_map(|row| {
            Some(
                (distance_tenths(measures(row, variant)?.0)
                    - distance_tenths(measures(row, baseline)?.0))
                    / 1000.0,
            )
        })
        .collect();
    let distribution = Distribution::from_values(delta.iter().copied());
    Paired {
        night,
        tracker: tracker.to_owned(),
        length_s: length as f64 / 1_000_000.0,
        baseline: baseline.to_owned(),
        variant: variant.to_owned(),
        intervals: delta.len() as u64,
        improved_fraction: (!delta.is_empty())
            .then(|| delta.iter().filter(|v| **v < 0.0).count() as f64 / delta.len() as f64),
        delta_median_cm: Cm(distribution.median),
        delta_p95_cm: Cm(distribution.p95),
    }
}

fn learning(grouped: &BTreeMap<GroupKey, Vec<&IntervalRow>>, names: &[String]) -> Vec<Learning> {
    let bins = [
        (0.0, 5.0, "0-5"),
        (5.0, 10.0, "5-10"),
        (10.0, 20.0, "10-20"),
        (20.0, 40.0, "20-40"),
        (40.0, 80.0, "40-80"),
        (80.0, f64::INFINITY, "80+"),
    ];
    let mut result = Vec::new();
    for ((night, tracker, length), rows) in grouped {
        if night.is_some() {
            continue;
        }
        for name in names {
            for (low, high, label) in bins {
                let rows: Vec<_> = rows
                    .iter()
                    .copied()
                    .filter(|r| r.learn_min >= low && r.learn_min < high)
                    .collect();
                let values = summary(&rows, name, |_| true);
                result.push(Learning {
                    tracker: tracker.clone(),
                    length_s: *length as f64 / 1_000_000.0,
                    variant: name.clone(),
                    learn_min: label.to_owned(),
                    intervals: rows.len() as u64,
                    model_fraction: (!rows.is_empty()).then(|| {
                        rows.iter()
                            .filter(|r| r.variants.get(name).is_some_and(|v| v.model))
                            .count() as f64
                            / rows.len() as f64
                    }),
                    mean_cm: values.mean_cm,
                    end_cm: values.end_cm,
                });
            }
        }
    }
    result
}

fn ready_medians(rows: &[ReadyRow], names: &[String]) -> Vec<ReadyMedian> {
    let mut result = Vec::new();
    let mut trackers: Vec<_> = rows.iter().map(|r| r.tracker.as_str()).collect();
    trackers.sort_unstable();
    trackers.dedup();
    for tracker in trackers {
        for name in names {
            let values: Vec<_> = rows
                .iter()
                .filter(|r| r.tracker == tracker && r.variant == *name)
                .collect();
            result.push(ReadyMedian {
                tracker: tracker.to_owned(),
                variant: name.clone(),
                full_min: Distribution::from_values(values.iter().filter_map(|r| r.full_min))
                    .median,
                empty_min: Distribution::from_values(values.iter().filter_map(|r| r.empty_min))
                    .median,
                joint_min: Distribution::from_values(values.iter().filter_map(|r| r.joint_min))
                    .median,
            });
        }
    }
    result
}

fn night_score(rows: &[IntervalRow], night: usize, variant: &str) -> Option<f64> {
    let mut sum = 0.0;
    for length in [3.0, 10.0, 30.0, 90.0] {
        sum += Distribution::from_values(
            rows.iter()
                .filter(|r| r.night == night && r.length_s == length)
                .filter_map(|r| measures(r, variant).map(|v| v.0)),
        )
        .median?;
    }
    Some(sum / 4.0)
}

pub(super) fn write_json(report: &Comparison, out: &mut impl Write) -> io::Result<()> {
    serde_json::to_writer_pretty(&mut *out, report).map_err(io::Error::other)?;
    writeln!(out)
}

pub(super) fn write_intervals(report: &Comparison, out: &mut impl Write) -> io::Result<()> {
    for scenario in &report.scenarios {
        for interval in &scenario.intervals {
            serde_json::to_writer(&mut *out, interval).map_err(io::Error::other)?;
            writeln!(out)?;
        }
    }
    for scenario in &report.scenarios {
        for actual in &scenario.actual {
            if let Some(fit) = &actual.report.fit {
                super::refit::write_metadata(fit, out)?;
            }
        }
    }
    Ok(())
}

pub(super) fn distance(value: Cm) -> String {
    value.0.map_or_else(
        || "-".to_owned(),
        |v| format!("{:.1}", distance_tenths(v) / 10.0),
    )
}

fn number(value: Option<f64>) -> String {
    value.map_or_else(|| "-".to_owned(), |v| format!("{v:.1}"))
}

fn night_name(value: Option<usize>) -> String {
    value.map_or_else(|| "all".to_owned(), |v| v.to_string())
}

fn group_text(group: &Group, out: &mut impl Write) -> io::Result<()> {
    write!(
        out,
        "{} {} {:.1} {} {} {:.1}% {:.1}%",
        night_name(group.night),
        group.tracker,
        group.length_s,
        if group.hold { "<hold>" } else { &group.variant },
        group.intervals,
        group.model_fraction * 100.0,
        group.ridge_fraction * 100.0
    )?;
    for metric in [
        group.all.mean_cm,
        group.moving.mean_cm,
        group.still.mean_cm,
        group.late.mean_cm,
        group.all.end_cm,
        group.all.end_p95_cm,
        group.moving.end_cm,
        group.moving.end_p95_cm,
        group.still.end_cm,
        group.still.end_p95_cm,
    ] {
        write!(out, " {}", distance(metric))?;
    }
    writeln!(
        out,
        " {} {:.1}% {}",
        group.worse_max_by_30cm,
        group.repeated_swaps_fraction * 100.0,
        group.max_model_swaps
    )
}

pub(super) fn write_text(report: &Comparison, out: &mut impl Write) -> io::Result<()> {
    writeln!(out, "方式の比較（距離: cm） 基準: {}", report.baseline)?;
    for setting in &report.settings {
        writeln!(
            out,
            "variant={} method={} gate={} runaway={} set={:?}",
            setting.name, setting.method, setting.gate, setting.runaway, setting.overrides
        )?;
    }
    for scenario in &report.scenarios {
        writeln!(out, "同時に隠す: {}", scenario.together)?;
        writeln!(
            out,
            "夜 tracker 秒 方式 区間数 モデル% リッジ% mean中央値(全) mean中央値(動) mean中央値(静) mean中央値(途中) end中央値(全) p95(全) end中央値(動) p95(動) end中央値(静) p95(静) 最大誤差が固定より30cm以上悪化した区間数 行き来2回以上の区間% 行き来の最大回数"
        )?;
        for group in &scenario.groups {
            group_text(group, out)?;
        }
        writeln!(
            out,
            "同じ区間での比較: 夜 tracker 秒 基準 方式 区間数 改善割合% 差の中央値(cm) 差の95パーセンタイル(cm)"
        )?;
        for row in &scenario.paired {
            writeln!(
                out,
                "{} {} {:.1} {} {} {} {} {} {}",
                night_name(row.night),
                row.tracker,
                row.length_s,
                row.baseline,
                row.variant,
                row.intervals,
                number(row.improved_fraction.map(|v| v * 100.0)),
                distance(row.delta_median_cm),
                distance(row.delta_p95_cm)
            )?;
        }
        writeln!(
            out,
            "準備完了までの時間（分）: 夜 tracker 方式 学習リセット時刻(秒) 全参照 HMDのみ 参照ごと"
        )?;
        for row in &scenario.readiness {
            writeln!(
                out,
                "{} {} {} {:.1} {} {} {}",
                row.night,
                row.tracker,
                row.variant,
                row.reset_s,
                number(row.full_min),
                number(row.empty_min),
                number(row.joint_min)
            )?;
        }
        writeln!(
            out,
            "準備完了までの時間の中央値（分）: tracker 方式 全参照 HMDのみ 参照ごと"
        )?;
        for row in &scenario.readiness_medians {
            writeln!(
                out,
                "{} {} {} {} {}",
                row.tracker,
                row.variant,
                number(row.full_min),
                number(row.empty_min),
                number(row.joint_min)
            )?;
        }
        writeln!(
            out,
            "学習時間ごとの比較: tracker 秒 方式 学習時間(分) 区間数 モデル割合% mean中央値(cm) end中央値(cm)"
        )?;
        for row in &scenario.learning {
            writeln!(
                out,
                "{} {:.1} {} {} {} {} {} {}",
                row.tracker,
                row.length_s,
                row.variant,
                row.learn_min,
                row.intervals,
                number(row.model_fraction.map(|v| v * 100.0)),
                distance(row.mean_cm),
                distance(row.end_cm)
            )?;
        }
        writeln!(out, "夜ごとの値: 夜 方式 m(cm) 固定m(cm)")?;
        for row in &scenario.nights {
            writeln!(
                out,
                "{} {} {} {}",
                row.night,
                row.variant,
                distance(row.m_cm),
                distance(row.hold_m_cm)
            )?;
        }
        if let Some(parts) = &scenario.parts {
            writeln!(
                out,
                "部位が決まるまで（秒）: 夜 方式 やり直し時刻 胴 左足 右足 決まらなかった理由 変更回数"
            )?;
            for row in parts {
                for epoch in &row.details.epochs {
                    writeln!(
                        out,
                        "{} {} {:.1} {} {} {} {} {}",
                        row.night,
                        row.variant,
                        epoch.reset_s,
                        number(epoch.torso_s),
                        number(epoch.left_s),
                        number(epoch.right_s),
                        match epoch.reason {
                            Some("tracker_count") => "トラッカーが3つでない",
                            Some("votes") => "票が足りない",
                            Some(_) => "対象外",
                            None => "-",
                        },
                        row.details.changes
                    )?;
                }
            }
            writeln!(out, "学習記録: 夜 方式 tracker 部位 使用状況 r_p(cm)")?;
            for row in parts {
                for tracker in &row.details.trackers {
                    writeln!(
                        out,
                        "{} {} {} {} {} {}",
                        row.night,
                        row.variant,
                        tracker.tracker,
                        tracker.part.unwrap_or("-"),
                        match tracker.state {
                            "used" => "使った",
                            "rejected" => "確認に通らなかった",
                            "checking" => "確認中",
                            _ => "記録なし",
                        },
                        distance(tracker.r_p_cm)
                    )?;
                }
            }
        }
        if let Some(cv) = &scenario.cv {
            writeln!(
                out,
                "夜ごとの交差検証: 夜 選んだ方式 m(cm) 基準m(cm) 固定m(cm)"
            )?;
            for fold in &cv.folds {
                writeln!(
                    out,
                    "{} {} {} {} {}",
                    fold.night,
                    fold.selected.as_deref().unwrap_or("-"),
                    distance(fold.m_cm),
                    distance(fold.baseline_m_cm),
                    distance(fold.hold_m_cm)
                )?;
                for tracker in &fold.trackers {
                    group_text(tracker, out)?;
                }
            }
            writeln!(
                out,
                "交差検証のまとめ: 評価できた夜={} 改善した夜={} 差の中央値cm={}",
                cv.complete_nights,
                cv.improved_nights,
                distance(cv.delta_median_cm)
            )?;
        }
        for actual in &scenario.actual {
            writeln!(
                out,
                "実際の喪失と通常の追跡: 夜={} 方式={}",
                actual.night, actual.variant
            )?;
            super::report::write_text(&actual.report, out)?;
        }
    }
    Ok(())
}

mod cv;
use cv::cross_validate;

#[cfg(test)]
mod tests;
