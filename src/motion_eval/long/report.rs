//! Coordinate-free tables, JSON and JSON Lines for `--long`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};

use serde::{Serialize, Serializer};

use crate::motion_record::ReadError;

use super::super::comparison::{Cm, VariantSettings, decimal, distance, optional_decimal, round};
use super::super::replay::exceeds;
use super::super::report::{Distribution, ReadCounts};
use super::super::runaways::settings;
use super::super::{Options, Variant};
use super::masked::{Measured, Origin, RunResult, Sample, Source};
use super::plan::{NightPlan, RunPlan, TrackerPlan};
use super::{BodyPart, CELLS_PER_S, HiddenSet, LongSettings, Posture, SECOND, Stop};

const MINUTE: u64 = 60 * SECOND;
/// Shorter intervals have no error at the end.
const END_FROM: u64 = 5 * MINUTE;
const ELAPSED: [(&str, u64, u64); 4] = [
    ("0-1", 0, 1),
    ("1-5", 1, 5),
    ("5-10", 5, 10),
    ("10-15", 10, u64::MAX),
];
const EVERY: &str = "all";
const HOLD: &str = "hold";

/// Cells are tenths of a second.
fn cells_s(cells: u64) -> f64 {
    cells as f64 / CELLS_PER_S as f64
}

fn seconds(us: u64) -> f64 {
    us as f64 / SECOND as f64
}

/// A share of time in percent; `None` when no time was counted.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Percent(Option<f64>);

impl Percent {
    pub(in crate::motion_eval) fn of(part: u64, whole: u64) -> Self {
        Self((whole > 0).then(|| part as f64 * 100.0 / whole as f64))
    }
}

impl Serialize for Percent {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        optional_decimal(&self.0, serializer)
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct NightRow {
    pub night: Option<usize>,
    pub slots: u64,
    pub unused_slots: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct SetRow {
    pub night: Option<usize>,
    pub set: &'static str,
    pub intervals: u64,
    pub shorter_than_60_s: u64,
    pub full: u64,
    pub reset: u64,
    pub reconnect: u64,
    pub idle: u64,
    pub end: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Elapsed {
    pub minutes: &'static str,
    pub median_cm: Cm,
    pub p95_cm: Cm,
}

#[derive(Clone, Debug, Serialize)]
pub struct StillRow {
    pub count: u64,
    pub median_cm: Cm,
    pub p95_cm: Cm,
    pub over_1: Percent,
    pub over_2: Percent,
    pub over_5: Percent,
}

#[derive(Clone, Debug, Serialize)]
pub struct EndRow {
    pub median_cm: Cm,
    pub p95_cm: Cm,
    pub measured: u64,
    pub unmeasured: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct SourceRow {
    pub source: &'static str,
    pub share: Percent,
    pub share_over_30: Percent,
}

/// Only the time after the trackers went to standby.
#[derive(Clone, Debug, Serialize)]
pub struct StandbyRow {
    pub intervals: u64,
    #[serde(serialize_with = "decimal")]
    pub counted_s: f64,
    /// Time with a new pose, instead of the last one again.
    pub found: Percent,
    pub within_10: Percent,
    pub over_30: Percent,
    pub over_100: Percent,
    pub median_cm: Cm,
    pub p95_cm: Cm,
    #[serde(serialize_with = "optional_decimal")]
    pub median_deg: Option<f64>,
    #[serde(serialize_with = "optional_decimal")]
    pub p95_deg: Option<f64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Group {
    pub night: Option<usize>,
    pub set: &'static str,
    pub part: &'static str,
    pub posture: &'static str,
    pub hold: bool,
    pub variant: String,
    pub intervals: u64,
    pub reached_5_min: u64,
    pub reached_10_min: u64,
    pub reached_15_min: u64,
    #[serde(serialize_with = "decimal")]
    pub counted_s: f64,
    pub within_5: Percent,
    pub within_10: Percent,
    pub within_15: Percent,
    pub over_15: Percent,
    pub over_30: Percent,
    pub over_50: Percent,
    pub over_100: Percent,
    #[serde(serialize_with = "decimal")]
    pub over_100_s: f64,
    #[serde(serialize_with = "decimal")]
    pub over_30_run_s: f64,
    pub median_cm: Cm,
    pub p95_cm: Cm,
    pub elapsed: Vec<Elapsed>,
    /// The median of 10-15 minutes minus that of 1-5 minutes.
    pub drift_cm: Cm,
    pub still: StillRow,
    pub end: EndRow,
    /// Absent for the fixed position, which has only one source. The time after
    /// standby is not part of it.
    pub sources: Option<Vec<SourceRow>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub standby: Option<StandbyRow>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PostureTimes {
    #[serde(serialize_with = "decimal")]
    pub low: f64,
    #[serde(serialize_with = "decimal")]
    pub sit: f64,
    #[serde(serialize_with = "decimal")]
    pub stand: f64,
    #[serde(serialize_with = "decimal")]
    pub unknown: f64,
}

impl PostureTimes {
    fn new(value: impl Fn(Posture) -> f64) -> Self {
        Self {
            low: value(Posture::Low),
            sit: value(Posture::Sit),
            stand: value(Posture::Stand),
            unknown: value(Posture::Unknown),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct IntervalErrors {
    pub within_10: Percent,
    pub over_30: Percent,
    pub over_100: Percent,
    #[serde(serialize_with = "decimal")]
    pub over_100_s: f64,
    #[serde(serialize_with = "decimal")]
    pub over_30_run_s: f64,
    pub median_cm: Cm,
    pub p95_cm: Cm,
    pub end_cm: Cm,
}

#[derive(Clone, Debug, Serialize)]
pub struct IntervalVariant {
    #[serde(flatten)]
    pub errors: IntervalErrors,
    #[serde(serialize_with = "decimal")]
    pub ridge_s: f64,
    #[serde(serialize_with = "decimal")]
    pub joint_s: f64,
    #[serde(serialize_with = "decimal")]
    pub still_s: f64,
    #[serde(serialize_with = "decimal")]
    pub ood_s: f64,
    #[serde(serialize_with = "decimal")]
    pub stop_s: f64,
}

/// One hidden tracker of one interval.
#[derive(Clone, Debug, Serialize)]
pub struct IntervalRow {
    pub night: usize,
    pub tracker: String,
    #[serde(serialize_with = "decimal")]
    pub start_s: f64,
    #[serde(serialize_with = "decimal")]
    pub learn_min: f64,
    pub set: &'static str,
    pub part: &'static str,
    #[serde(serialize_with = "decimal")]
    pub length_s: f64,
    pub stop: &'static str,
    #[serde(serialize_with = "decimal")]
    pub counted_s: f64,
    #[serde(serialize_with = "decimal")]
    pub hmd_lost_s: f64,
    pub posture_s: PostureTimes,
    pub learned_min: PostureTimes,
    pub hold: IntervalErrors,
    pub variants: BTreeMap<String, IntervalVariant>,
}

#[derive(Clone, Debug, Serialize)]
pub struct LongReport {
    pub settings: Vec<VariantSettings>,
    pub values: LongSettings,
    pub recordings: usize,
    pub variant_order: Vec<String>,
    pub skipped: ReadCounts,
    pub nights: Vec<NightRow>,
    pub sets: Vec<SetRow>,
    pub groups: Vec<Group>,
    #[serde(skip)]
    pub intervals: Vec<IntervalRow>,
}

/// One hidden tracker, with its result for every variant.
struct Item<'a> {
    night: usize,
    index: usize,
    run: &'a RunPlan,
    tracker: &'a TrackerPlan,
    results: Vec<&'a Measured>,
}

impl Item<'_> {
    /// The truth and the fixed position come from the recording alone.
    fn consistent(&self) -> bool {
        self.results.windows(2).all(|pair| {
            let (a, b) = (pair[0], pair[1]);
            a.samples.len() == b.samples.len()
                && a.samples
                    .iter()
                    .zip(&b.samples)
                    .all(|(a, b)| (a.cell, a.posture, a.hold) == (b.cell, b.posture, b.hold))
                && a.end.map(|end| end.hold) == b.end.map(|end| end.hold)
        })
    }
}

/// Which output a set of numbers describes.
#[derive(Clone, Copy)]
enum Output {
    Hold,
    Variant(usize),
}

impl Output {
    fn result<'a>(self, item: &Item<'a>) -> &'a Measured {
        match self {
            Self::Hold => item.results[0],
            Self::Variant(index) => item.results[index],
        }
    }

    fn pick(self, estimate: f32, hold: f32) -> f64 {
        f64::from(match self {
            Self::Hold => hold,
            Self::Variant(_) => estimate,
        })
    }
}

/// Errors of the samples in one group, from one or more hidden trackers.
#[derive(Default)]
struct Errors {
    values: Vec<f64>,
    longest_over_30: u64,
}

impl Errors {
    fn collect(&mut self, result: &Measured, output: Output, posture: Option<Posture>) {
        let mut run = 0;
        let mut previous = None;
        for sample in &result.samples {
            if posture.is_some_and(|posture| posture != sample.posture) {
                continue;
            }
            let error = output.pick(sample.estimate, sample.hold);
            self.values.push(error);
            // Any uncounted cell in between splits the run.
            run = match (exceeds(error, 0.30), previous) {
                (false, _) => 0,
                (true, Some(cell)) if cell + 1 == sample.cell => run + 1,
                (true, _) => 1,
            };
            self.longest_over_30 = self.longest_over_30.max(run);
            previous = Some(sample.cell);
        }
    }

    fn over(&self, limit: f64) -> u64 {
        self.values
            .iter()
            .filter(|error| exceeds(**error, limit))
            .count() as u64
    }

    fn within(&self, limit: f64) -> Percent {
        let count = self.values.len() as u64;
        Percent::of(count - self.over(limit), count)
    }

    fn share_over(&self, limit: f64) -> Percent {
        Percent::of(self.over(limit), self.values.len() as u64)
    }

    fn distribution(&self) -> Distribution {
        Distribution::from_values(self.values.iter().copied())
    }
}

fn interval_errors(result: &Measured, output: Output) -> IntervalErrors {
    let mut errors = Errors::default();
    errors.collect(result, output, None);
    let distribution = errors.distribution();
    IntervalErrors {
        within_10: errors.within(0.10),
        over_30: errors.share_over(0.30),
        over_100: errors.share_over(1.0),
        over_100_s: cells_s(errors.over(1.0)),
        over_30_run_s: cells_s(errors.longest_over_30),
        median_cm: Cm(distribution.median),
        p95_cm: Cm(distribution.p95),
        end_cm: Cm(result.end.map(|end| output.pick(end.estimate, end.hold))),
    }
}

fn interval_row(item: &Item<'_>, origin_us: u64, variants: &[Variant]) -> IntervalRow {
    let samples = &item.results[0].samples;
    IntervalRow {
        night: item.night,
        tracker: item.tracker.key.name(),
        start_s: seconds(item.run.start_us - origin_us),
        learn_min: item.tracker.learn_us as f64 / MINUTE as f64,
        set: item.run.set.name(),
        part: item.tracker.part.name(),
        length_s: seconds(item.run.length_us()),
        stop: item.run.stop.name(),
        counted_s: cells_s(samples.len() as u64),
        hmd_lost_s: cells_s(item.results[0].hmd_lost_cells),
        posture_s: PostureTimes::new(|posture| {
            cells_s(samples.iter().filter(|s| s.posture == posture).count() as u64)
        }),
        learned_min: PostureTimes::new(|posture| {
            item.tracker.learned_us[posture as usize] as f64 / MINUTE as f64
        }),
        hold: interval_errors(item.results[0], Output::Hold),
        variants: variants
            .iter()
            .enumerate()
            .map(|(index, variant)| {
                let result = item.results[index];
                let time = |source| {
                    let found = |s: &&Sample| s.source() == Some(source);
                    cells_s(result.samples.iter().filter(found).count() as u64)
                };
                let row = IntervalVariant {
                    errors: interval_errors(result, Output::Variant(index)),
                    ridge_s: time(Source::Ridge),
                    joint_s: time(Source::Joint),
                    still_s: time(Source::Still),
                    ood_s: time(Source::Ood),
                    stop_s: time(Source::Stop),
                };
                (variant.name.clone(), row)
            })
            .collect(),
    }
}

/// Everything but the name columns of a group.
struct Scope {
    night: Option<usize>,
    set: HiddenSet,
    part: BodyPart,
    posture: Option<Posture>,
}

fn standby_row(items: &[&Item<'_>], index: usize, posture: Option<Posture>) -> StandbyRow {
    let mut intervals = BTreeSet::new();
    let mut errors = Errors::default();
    let mut angles = Vec::new();
    let mut found = 0;
    for item in items {
        for sample in &item.results[index].samples {
            let Origin::Standby { turned_deg, held } = sample.origin else {
                continue;
            };
            if posture.is_some_and(|posture| posture != sample.posture) {
                continue;
            }
            intervals.insert((item.night, item.index));
            errors.values.push(f64::from(sample.estimate));
            angles.push(f64::from(turned_deg));
            found += u64::from(!held);
        }
    }
    let count = errors.values.len() as u64;
    let distance = errors.distribution();
    let angle = Distribution::from_values(angles);
    StandbyRow {
        intervals: intervals.len() as u64,
        counted_s: cells_s(count),
        found: Percent::of(found, count),
        within_10: errors.within(0.10),
        over_30: errors.share_over(0.30),
        over_100: errors.share_over(1.0),
        median_cm: Cm(distance.median),
        p95_cm: Cm(distance.p95),
        median_deg: angle.median,
        p95_deg: angle.p95,
    }
}

fn group(scope: &Scope, items: &[&Item<'_>], output: Output, variants: &[Variant]) -> Group {
    let here = |posture: Posture| scope.posture.is_none_or(|wanted| wanted == posture);
    let mut errors = Errors::default();
    for item in items {
        errors.collect(output.result(item), output, scope.posture);
    }
    let distribution = errors.distribution();
    // Two hidden feet share one interval.
    let intervals: BTreeSet<_> = items
        .iter()
        .filter(|item| {
            scope.posture.is_none() || item.results[0].samples.iter().any(|s| here(s.posture))
        })
        .map(|item| (item.night, item.index, item.run.length_us()))
        .collect();
    let reached = |minutes: u64| {
        intervals
            .iter()
            .filter(|(_, _, length)| *length >= minutes * MINUTE)
            .count() as u64
    };
    let samples = || {
        items
            .iter()
            .flat_map(|item| &output.result(item).samples)
            .filter(|sample| here(sample.posture))
    };
    let elapsed: Vec<_> = ELAPSED
        .iter()
        .map(|&(minutes, from, to)| {
            let cells = |minutes: u64| minutes.saturating_mul(60 * CELLS_PER_S);
            let values = Distribution::from_values(
                samples()
                    .filter(|sample| (cells(from)..cells(to)).contains(&u64::from(sample.cell)))
                    .map(|sample| output.pick(sample.estimate, sample.hold)),
            );
            Elapsed {
                minutes,
                median_cm: Cm(values.median),
                p95_cm: Cm(values.p95),
            }
        })
        .collect();
    let drift_cm = Cm(elapsed[3]
        .median_cm
        .0
        .zip(elapsed[1].median_cm.0)
        .map(|(late, early)| late - early));
    let moved: Vec<_> = items
        .iter()
        .flat_map(|item| &output.result(item).stills)
        .filter(|still| here(still.posture))
        .map(|still| output.pick(still.estimate, still.hold))
        .collect();
    let moved_over = |limit: f64| {
        Percent::of(
            moved.iter().filter(|m| exceeds(**m, limit)).count() as u64,
            moved.len() as u64,
        )
    };
    let movement = Distribution::from_values(moved.iter().copied());
    let ends: Vec<_> = items
        .iter()
        .filter(|item| item.run.length_us() >= END_FROM)
        .map(|item| output.result(item))
        .filter(|result| here(result.end_posture))
        .map(|result| result.end.map(|end| output.pick(end.estimate, end.hold)))
        .collect();
    let measured = ends.iter().flatten().count() as u64;
    let end = Distribution::from_values(ends.iter().flatten().copied());
    let sources = matches!(output, Output::Variant(_)).then(|| {
        let time = |wanted: &dyn Fn(Source) -> bool| {
            let mut time = 0;
            let mut far = 0;
            for sample in samples().filter(|sample| sample.source().is_some_and(wanted)) {
                time += 1;
                far += u64::from(exceeds(output.pick(sample.estimate, sample.hold), 0.30));
            }
            (time, far)
        };
        let (total, total_far) = time(&|_| true);
        Source::ALL
            .into_iter()
            .map(|source| {
                let (time, far) = time(&|other| other == source);
                SourceRow {
                    source: source.name(),
                    share: Percent::of(time, total),
                    share_over_30: Percent::of(far, total_far),
                }
            })
            .collect()
    });
    let (variant, standby) = match output {
        Output::Hold => (HOLD.to_owned(), None),
        Output::Variant(index) => (
            variants[index].name.clone(),
            (variants[index].standby_s > 0.0).then(|| standby_row(items, index, scope.posture)),
        ),
    };
    Group {
        night: scope.night,
        set: scope.set.name(),
        part: scope.part.name(),
        posture: scope.posture.map_or(EVERY, Posture::name),
        hold: matches!(output, Output::Hold),
        variant,
        intervals: intervals.len() as u64,
        reached_5_min: reached(5),
        reached_10_min: reached(10),
        reached_15_min: reached(15),
        counted_s: cells_s(errors.values.len() as u64),
        within_5: errors.within(0.05),
        within_10: errors.within(0.10),
        within_15: errors.within(0.15),
        over_15: errors.share_over(0.15),
        over_30: errors.share_over(0.30),
        over_50: errors.share_over(0.50),
        over_100: errors.share_over(1.0),
        over_100_s: cells_s(errors.over(1.0)),
        over_30_run_s: cells_s(errors.longest_over_30),
        median_cm: Cm(distribution.median),
        p95_cm: Cm(distribution.p95),
        elapsed,
        drift_cm,
        still: StillRow {
            count: moved.len() as u64,
            median_cm: Cm(movement.median),
            p95_cm: Cm(movement.p95),
            over_1: moved_over(0.01),
            over_2: moved_over(0.02),
            over_5: moved_over(0.05),
        },
        end: EndRow {
            median_cm: Cm(end.median),
            p95_cm: Cm(end.p95),
            measured,
            unmeasured: ends.len() as u64 - measured,
        },
        sources,
        standby,
    }
}

fn groups(items: &[Item<'_>], nights: usize, variants: &[Variant]) -> Vec<Group> {
    let mut groups = Vec::new();
    for night in std::iter::once(None).chain((1..=nights).map(Some)) {
        for set in HiddenSet::ALL {
            for part in BodyPart::ALL {
                let items: Vec<_> = items
                    .iter()
                    .filter(|item| {
                        night.is_none_or(|night| night == item.night)
                            && item.run.set == set
                            && item.tracker.part == part
                    })
                    .collect();
                if items.is_empty() {
                    continue;
                }
                for posture in std::iter::once(None).chain(Posture::ALL.map(Some)) {
                    // A posture may appear only where an interval ended.
                    if let Some(posture) = posture
                        && !items.iter().any(|item| {
                            let result = item.results[0];
                            result.samples.iter().any(|s| s.posture == posture)
                                || (item.run.length_us() >= END_FROM
                                    && result.end_posture == posture)
                        })
                    {
                        continue;
                    }
                    let scope = Scope {
                        night,
                        set,
                        part,
                        posture,
                    };
                    let outputs = (0..variants.len()).map(Output::Variant);
                    for output in std::iter::once(Output::Hold).chain(outputs) {
                        groups.push(group(&scope, &items, output, variants));
                    }
                }
            }
        }
    }
    groups
}

fn set_row(night: Option<usize>, set: HiddenSet, plans: &[&NightPlan]) -> SetRow {
    let runs = || {
        plans
            .iter()
            .flat_map(|plan| &plan.runs)
            .filter(|run| run.set == set)
    };
    let stopped = |stop| {
        runs()
            .filter(|run| run.measured() && run.stop == stop)
            .count() as u64
    };
    let [full, reset, reconnect, idle, end] = Stop::ALL.map(stopped);
    SetRow {
        night,
        set: set.name(),
        intervals: runs().filter(|run| run.measured()).count() as u64,
        shorter_than_60_s: runs().filter(|run| !run.measured()).count() as u64,
        full,
        reset,
        reconnect,
        idle,
        end,
    }
}

pub(super) fn assemble(
    options: &Options,
    variants: &[Variant],
    nights: &[(NightPlan, Vec<Vec<RunResult>>)],
) -> Result<LongReport, ReadError> {
    let mut items = Vec::new();
    let mut intervals = Vec::new();
    let mut skipped = ReadCounts::default();
    for (night, (plan, replays)) in nights.iter().enumerate() {
        skipped.malformed_lines += plan.skipped.malformed_lines;
        skipped.unknown_types += plan.skipped.unknown_types;
        skipped.unknown_fields += plan.skipped.unknown_fields;
        skipped.order_late += plan.skipped.order_late;
        skipped.unjoined_segments += plan.skipped.unjoined_segments;
        skipped.unknown_transform_poses += plan.skipped.unknown_transform_poses;
        let measured = plan
            .runs
            .iter()
            .enumerate()
            .filter(|(_, run)| run.measured());
        for (position, (index, run)) in measured.enumerate() {
            for (order, tracker) in run.hidden.iter().enumerate() {
                let results = replays
                    .iter()
                    .map(|results| {
                        results
                            .get(position)
                            .filter(|result| result.run == index)
                            .and_then(|result| result.trackers.get(order))
                    })
                    .collect::<Option<Vec<_>>>()
                    .ok_or(ReadError::InvalidInput)?;
                let item = Item {
                    night: night + 1,
                    index,
                    run,
                    tracker,
                    results,
                };
                if !item.consistent() {
                    return Err(ReadError::InvalidInput);
                }
                intervals.push(interval_row(&item, plan.origin_us, variants));
                items.push(item);
            }
        }
    }
    let plans: Vec<_> = nights.iter().map(|(plan, _)| plan).collect();
    let scopes = || {
        std::iter::once((None, plans.as_slice())).chain(
            plans
                .chunks(1)
                .enumerate()
                .map(|(index, plan)| (Some(index + 1), plan)),
        )
    };
    Ok(LongReport {
        settings: variants.iter().map(settings).collect(),
        values: options.long_settings,
        recordings: nights.len(),
        skipped,
        nights: scopes()
            .map(|(night, plans)| NightRow {
                night,
                slots: plans.iter().map(|plan| plan.slots).sum(),
                unused_slots: plans.iter().map(|plan| plan.slots - plan.starts).sum(),
            })
            .collect(),
        sets: scopes()
            .flat_map(|(night, plans)| HiddenSet::ALL.map(|set| set_row(night, set, plans)))
            .collect(),
        groups: groups(&items, nights.len(), variants),
        variant_order: variants
            .iter()
            .map(|variant| variant.name.clone())
            .collect(),
        intervals,
    })
}

pub(in crate::motion_eval) fn write_json(
    report: &LongReport,
    out: &mut impl Write,
) -> io::Result<()> {
    serde_json::to_writer_pretty(&mut *out, report).map_err(io::Error::other)?;
    writeln!(out)
}

pub(in crate::motion_eval) fn write_intervals(
    report: &LongReport,
    out: &mut impl Write,
) -> io::Result<()> {
    for row in &report.intervals {
        serde_json::to_writer(&mut *out, row).map_err(io::Error::other)?;
        writeln!(out)?;
    }
    Ok(())
}

fn night(value: Option<usize>) -> String {
    value.map_or_else(|| EVERY.to_owned(), |night| night.to_string())
}

pub(in crate::motion_eval) fn percent(value: Percent) -> String {
    value
        .0
        .map_or_else(|| "-".to_owned(), |value| format!("{:.1}", round(value)))
}

/// The columns that name a group. `<hold>` cannot be a variant's name.
fn scope(group: &Group) -> String {
    format!(
        "{} {} {} {} {}",
        night(group.night),
        group.set,
        group.part,
        group.posture,
        if group.hold { "<hold>" } else { &group.variant }
    )
}

pub(in crate::motion_eval) fn write_text(
    report: &LongReport,
    out: &mut impl Write,
) -> io::Result<()> {
    let values = &report.values;
    writeln!(
        out,
        "長い喪失の評価（距離: cm） 記録の数={} long_step_s={} long_max_s={} long_learn_s={} long_truth_guard_s={} posture_low_m={} posture_stand_m={}",
        report.recordings,
        values.long_step_s,
        values.long_max_s,
        values.long_learn_s,
        values.long_truth_guard_s,
        values.posture_low_m,
        values.posture_stand_m
    )?;
    for setting in &report.settings {
        writeln!(
            out,
            "variant={} method={} gate={} runaway={} set={:?}",
            setting.name, setting.method, setting.gate, setting.runaway, setting.overrides
        )?;
    }
    let skipped = &report.skipped;
    writeln!(
        out,
        "読み飛ばし: 壊れた行={} 未知の種類={} 未知の欄={} 遅れた行={} 結合できない記録={} 変換の分からない姿勢={}",
        skipped.malformed_lines,
        skipped.unknown_types,
        skipped.unknown_fields,
        skipped.order_late,
        skipped.unjoined_segments,
        skipped.unknown_transform_poses
    )?;
    writeln!(out, "区切り: 夜 区切りの数 区間を始められなかった数")?;
    for row in &report.nights {
        writeln!(
            out,
            "{} {} {}",
            night(row.night),
            row.slots,
            row.unused_slots
        )?;
    }
    writeln!(
        out,
        "区間の終わり: 夜 組 区間数 60秒未満で使わなかった数 full reset reconnect idle end"
    )?;
    for row in &report.sets {
        writeln!(
            out,
            "{} {} {} {} {} {} {} {} {}",
            night(row.night),
            row.set,
            row.intervals,
            row.shorter_than_60_s,
            row.full,
            row.reset,
            row.reconnect,
            row.idle,
            row.end
        )?;
    }
    writeln!(
        out,
        "合っていた時間と外れた時間: 夜 組 部位 姿勢 方式 区間数 5分以上 10分以上 15分 数えた時間(秒) 5cm以下% 10cm以下% 15cm以下% 15cm超% 30cm超% 50cm超% 1m超% 1m超(秒) 30cm超が続いた最長(秒)"
    )?;
    for group in &report.groups {
        write!(
            out,
            "{} {} {} {} {} {:.1}",
            scope(group),
            group.intervals,
            group.reached_5_min,
            group.reached_10_min,
            group.reached_15_min,
            group.counted_s
        )?;
        for share in [
            group.within_5,
            group.within_10,
            group.within_15,
            group.over_15,
            group.over_30,
            group.over_50,
            group.over_100,
        ] {
            write!(out, " {}", percent(share))?;
        }
        writeln!(out, " {:.1} {:.1}", group.over_100_s, group.over_30_run_s)?;
    }
    writeln!(
        out,
        "誤差: 夜 組 部位 姿勢 方式 中央値 p95 0-1分の中央値 p95 1-5分の中央値 p95 5-10分の中央値 p95 10-15分の中央値 p95 10-15分と1-5分の中央値の差"
    )?;
    for group in &report.groups {
        write!(
            out,
            "{} {} {}",
            scope(group),
            distance(group.median_cm),
            distance(group.p95_cm)
        )?;
        for row in &group.elapsed {
            write!(out, " {} {}", distance(row.median_cm), distance(row.p95_cm))?;
        }
        writeln!(out, " {}", distance(group.drift_cm))?;
    }
    writeln!(
        out,
        "じっとしている時間に動いた量: 夜 組 部位 姿勢 方式 回数 中央値 p95 1cm超% 2cm超% 5cm超%"
    )?;
    for group in &report.groups {
        let still = &group.still;
        writeln!(
            out,
            "{} {} {} {} {} {} {}",
            scope(group),
            still.count,
            distance(still.median_cm),
            distance(still.p95_cm),
            percent(still.over_1),
            percent(still.over_2),
            percent(still.over_5)
        )?;
    }
    writeln!(
        out,
        "区間の終わりの誤差（5分以上の区間）: 夜 組 部位 姿勢 方式 中央値 p95 測れた数 測れなかった数"
    )?;
    for group in &report.groups {
        writeln!(
            out,
            "{} {} {} {} {}",
            scope(group),
            distance(group.end.median_cm),
            distance(group.end.p95_cm),
            group.end.measured,
            group.end.unmeasured
        )?;
    }
    writeln!(
        out,
        "位置の求め方（時間の割合%、30cm超の時間に占める割合%）: 夜 組 部位 姿勢 方式 ridge 30cm超 joint 30cm超 still 30cm超 ood 30cm超 stop 30cm超"
    )?;
    for group in &report.groups {
        let Some(sources) = &group.sources else {
            continue;
        };
        write!(out, "{}", scope(group))?;
        for row in sources {
            write!(
                out,
                " {} {}",
                percent(row.share),
                percent(row.share_over_30)
            )?;
        }
        writeln!(out)?;
    }
    let standby = || {
        let groups = report.groups.iter();
        groups.filter_map(|group| Some((group, group.standby.as_ref()?)))
    };
    if standby().next().is_none() {
        return Ok(());
    }
    writeln!(
        out,
        "スタンバイのあとの誤差（向きの差の単位は度）: 夜 組 部位 姿勢 方式 区間数 数えた時間(秒) 位置を求めた時間% 10cm以下% 30cm超% 1m超% 誤差の中央値 p95 向きの差の中央値 p95"
    )?;
    for (group, row) in standby() {
        write!(
            out,
            "{} {} {:.1}",
            scope(group),
            row.intervals,
            row.counted_s
        )?;
        for share in [row.found, row.within_10, row.over_30, row.over_100] {
            write!(out, " {}", percent(share))?;
        }
        writeln!(
            out,
            " {} {} {} {}",
            distance(row.median_cm),
            distance(row.p95_cm),
            percent(Percent(row.median_deg)),
            percent(Percent(row.p95_deg))
        )?;
    }
    Ok(())
}
