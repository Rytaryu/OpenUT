//! Coordinate-free tables, JSON and JSON Lines for `--dense`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};

use serde::Serialize;

use crate::motion_record::ReadError;

use super::super::Options;
use super::super::comparison::{
    Cm, IntervalErrors, IntervalVariant, Motion, VariantSettings, classify, decimal, distance,
};
use super::super::long::report::{Percent, percent};
use super::super::long::{BodyPart, HiddenSet, Posture};
use super::super::replay::exceeds;
use super::super::report::{Distribution, ReadCounts};
use super::super::select::Rejected;
use super::masked::{LegSummary, Measured, MixSummary, Shares};
use super::plan::{NightPlan, RunPlan, Window, block};
use super::{DenseSettings, Novel, SECOND};

const EVERY: &str = "all";
const HOLD: &str = "hold";

fn seconds(us: u64) -> f64 {
    us as f64 / SECOND as f64
}

/// One length of one hidden tracker, with everything that divides the tables.
#[derive(Clone, Debug)]
struct Item {
    night: usize,
    set: HiddenSet,
    part: BodyPart,
    window: Window,
    motion: Motion,
    block: u64,
    /// One for each variant, in their order.
    results: Vec<Measured>,
}

/// Which output a set of numbers describes.
#[derive(Clone, Copy)]
enum Output {
    Hold,
    Variant(usize),
}

impl Output {
    /// The error at the end in metres, and the time by error.
    fn result(self, item: &Item) -> (f64, Shares) {
        match self {
            Self::Hold => {
                let result = &item.results[0];
                (result.sample.hold.end_m, result.hold)
            }
            Self::Variant(index) => {
                let result = &item.results[index];
                (result.sample.estimate.end_m, result.estimate)
            }
        }
    }
}

/// How the intervals of one table row were chosen besides their motion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Class {
    All,
    Novel(Novel),
    Posture(Posture),
}

/// The rows of the table, in its order. Totals come first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Scope {
    night: Option<usize>,
    set: HiddenSet,
    length_us: u64,
    part: BodyPart,
    segment: Option<usize>,
    class: Class,
    /// `None` for every motion.
    motion: Option<Motion>,
}

impl Item {
    fn scopes(&self) -> impl Iterator<Item = Scope> {
        let motions = match self.motion {
            // Late movement is movement as well.
            Motion::Late => [None, Some(Motion::Moving), Some(Motion::Late)].to_vec(),
            motion => vec![None, Some(motion)],
        };
        let scope = Scope {
            night: None,
            set: self.set,
            length_us: self.window.length_us,
            part: self.part,
            segment: self.window.segment,
            class: Class::All,
            motion: None,
        };
        let classes = [
            Class::All,
            Class::Novel(self.window.novel),
            Class::Posture(self.window.posture),
        ];
        [None, Some(self.night)].into_iter().flat_map(move |night| {
            let motions = motions.clone();
            classes.into_iter().flat_map(move |class| {
                motions.clone().into_iter().map(move |motion| Scope {
                    night,
                    class,
                    motion,
                    ..scope
                })
            })
        })
    }
}

/// What became of the starts of one tracker.
#[derive(Clone, Debug, Serialize)]
struct CountRow {
    night: usize,
    tracker: String,
    length_s: f64,
    starts: u64,
    used: u64,
    skipped: u64,
    rejected: Rejected,
}

/// Starts at which the torso was not known, so that no feet could be hidden.
#[derive(Clone, Debug, Serialize)]
struct FeetRow {
    night: usize,
    length_s: f64,
    without_torso: u64,
}

#[derive(Clone, Debug, Serialize)]
struct Group {
    night: Option<usize>,
    set: &'static str,
    length_s: f64,
    part: &'static str,
    /// `None` outside every `--segment`.
    segment: Option<String>,
    novel: &'static str,
    posture: &'static str,
    motion: &'static str,
    hold: bool,
    variant: String,
    intervals: u64,
    /// Five-minute blocks that hold a start of these intervals.
    blocks: u64,
    end_cm: Cm,
    end_p95_cm: Cm,
    within_10: Percent,
    over_30: Percent,
    /// Intervals whose end is at least 10 cm worse than the fixed position.
    worse_end_by_10cm: Percent,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    leg: Option<LegFields>,
}

#[derive(Clone, Debug, Serialize)]
struct RangeRow {
    /// A segment's name.
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    night: usize,
    from_s: f64,
    to_s: f64,
    /// A skipped slot.
    #[serde(skip_serializing_if = "Option::is_none")]
    slot: Option<char>,
}

#[derive(Clone, Debug, Serialize)]
struct Values {
    dense_s: f64,
    lengths_s: Vec<f64>,
    novel_lev: f64,
    posture_low_m: f64,
    posture_stand_m: f64,
    segments: Vec<RangeRow>,
    skips: Vec<RangeRow>,
}

#[derive(Clone, Debug, Serialize)]
pub struct DenseReport {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(in crate::motion_eval) fit: Option<super::super::refit::data::Report>,
    settings: Vec<VariantSettings>,
    values: Values,
    recordings: usize,
    variant_order: Vec<String>,
    pub(in crate::motion_eval) skipped: ReadCounts,
    counts: Vec<CountRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    feet: Option<Vec<FeetRow>>,
    groups: Vec<Group>,
    #[serde(skip)]
    items: Vec<Item>,
}

impl DenseReport {
    fn segment(&self, index: Option<usize>) -> Option<String> {
        self.values.segments.get(index?)?.name.clone()
    }
}

#[derive(Clone, Debug, Serialize)]
struct WithShares<T> {
    #[serde(flatten)]
    errors: T,
    over_30: Percent,
    within_10: Percent,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    mix: Option<MixFields>,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    leg: Option<LegFields>,
}

#[derive(Clone, Copy, Debug, Serialize)]
struct MixFields {
    lev_max: Option<f64>,
    mix_l: Option<f64>,
}

#[derive(Clone, Copy, Debug, Serialize)]
struct LegFields {
    s_k_m: Option<f64>,
    leg_used: Percent,
}

impl From<LegSummary> for LegFields {
    fn from(summary: LegSummary) -> Self {
        Self {
            s_k_m: summary.sigma_mean(),
            leg_used: Percent::of(summary.used_cells, summary.cells),
        }
    }
}

impl<T> WithShares<T> {
    fn new(errors: T, shares: Shares, mix: Option<MixSummary>, leg: Option<LegSummary>) -> Self {
        Self {
            errors,
            over_30: Percent::of(shares.over_30, shares.cells),
            within_10: Percent::of(shares.within_10, shares.cells),
            mix: mix.map(|summary| MixFields {
                lev_max: summary.leverage_max,
                mix_l: summary.hold_weight_mean(),
            }),
            leg: leg.map(LegFields::from),
        }
    }
}

/// The columns of the ordinary `--intervals`, and those of `--dense`.
#[derive(Clone, Debug, Serialize)]
struct IntervalRow {
    night: usize,
    tracker: String,
    length_s: f64,
    #[serde(serialize_with = "decimal")]
    start_s: f64,
    #[serde(serialize_with = "decimal")]
    learn_min: f64,
    motion: Motion,
    together: bool,
    set: &'static str,
    part: &'static str,
    novel: &'static str,
    segment: Option<String>,
    posture: &'static str,
    block: u64,
    hold: WithShares<IntervalErrors>,
    variants: BTreeMap<String, WithShares<IntervalVariant>>,
}

/// One night's intervals, joined with the results of every variant.
pub(super) struct Night {
    items: Vec<Item>,
    plan: NightPlan,
}

pub(super) fn night(
    night: usize,
    plan: NightPlan,
    runs: &[RunPlan],
    results: Vec<Vec<Vec<Vec<Measured>>>>,
) -> Result<Night, ReadError> {
    let mut variants: Vec<_> = results
        .into_iter()
        .map(|runs| runs.into_iter().flatten().flatten())
        .collect();
    let mut items = Vec::new();
    for run in runs {
        for target in &run.targets {
            for window in &target.windows {
                let results = variants
                    .iter_mut()
                    .map(Iterator::next)
                    .collect::<Option<Vec<_>>>()
                    .ok_or(ReadError::InvalidInput)?;
                let first = results.first().ok_or(ReadError::InvalidInput)?;
                // The truth and the fixed position come from the recording
                // alone, so every variant must have measured the same ones.
                if results.iter().any(|result| {
                    result.sample.tracker != target.key.name()
                        || result.sample.length_us != window.length_us
                        || result.sample.hold != first.sample.hold
                        || result.hold != first.hold
                }) {
                    return Err(ReadError::InvalidInput);
                }
                items.push(Item {
                    night,
                    set: run.set,
                    part: target.part,
                    window: *window,
                    motion: classify(&first.sample),
                    block: block(run.start_us, plan.origin_us),
                    results,
                });
            }
        }
    }
    Ok(Night { items, plan })
}

/// Whether an interval's end is at least 10 cm worse than the fixed position.
pub(super) fn ends_worse(end_m: f64, hold_m: f64) -> bool {
    !exceeds(hold_m + 0.10, end_m)
}

fn group(
    scope: &Scope,
    items: &[&Item],
    output: Output,
    variant: &str,
    segments: &[RangeRow],
) -> Group {
    let mut shares = Shares::default();
    let mut ends = Vec::new();
    let mut worse = 0;
    let mut leg: Option<LegSummary> = None;
    for item in items {
        let (end, time) = output.result(item);
        shares.add(time);
        ends.push(end);
        worse += u64::from(ends_worse(end, Output::Hold.result(item).0));
        if let Output::Variant(index) = output
            && let Some(summary) = item.results[index].leg
        {
            leg.get_or_insert_with(LegSummary::default).add(summary);
        }
    }
    let blocks: BTreeSet<_> = items.iter().map(|item| (item.night, item.block)).collect();
    let end = Distribution::from_values(ends);
    let hold = matches!(output, Output::Hold);
    let intervals = items.len() as u64;
    Group {
        night: scope.night,
        set: scope.set.name(),
        length_s: seconds(scope.length_us),
        part: scope.part.name(),
        segment: scope.segment.and_then(|index| segments[index].name.clone()),
        novel: match scope.class {
            Class::Novel(novel) => novel.name(),
            _ => EVERY,
        },
        posture: match scope.class {
            Class::Posture(posture) => posture.name(),
            _ => EVERY,
        },
        motion: scope.motion.map_or(EVERY, Motion::name),
        hold,
        variant: variant.to_owned(),
        intervals,
        blocks: blocks.len() as u64,
        end_cm: Cm(end.median),
        end_p95_cm: Cm(end.p95),
        within_10: Percent::of(shares.within_10, shares.cells),
        over_30: Percent::of(shares.over_30, shares.cells),
        // Nothing can be worse than itself.
        worse_end_by_10cm: Percent::of(worse, if hold { 0 } else { intervals }),
        leg: leg.map(LegFields::from),
    }
}

pub(super) fn assemble(
    options: &Options,
    dense: &DenseSettings,
    settings: Vec<VariantSettings>,
    nights: Vec<Night>,
) -> DenseReport {
    let range = |range: &super::Range, name: Option<&String>, slot| RangeRow {
        name: name.cloned(),
        night: range.night,
        from_s: seconds(range.from_us),
        to_s: seconds(range.to_us),
        slot,
    };
    let values = Values {
        dense_s: seconds(dense.step_us),
        lengths_s: dense.lengths_us.iter().copied().map(seconds).collect(),
        novel_lev: dense.novel_lev,
        posture_low_m: options.long_settings.posture_low_m,
        posture_stand_m: options.long_settings.posture_stand_m,
        segments: dense
            .segments
            .iter()
            .map(|segment| range(&segment.range, Some(&segment.name), None))
            .collect(),
        skips: dense
            .skips
            .iter()
            .map(|skip| range(&skip.range, None, skip.slot))
            .collect(),
    };
    let names: Vec<_> = settings
        .iter()
        .map(|variant| variant.name.clone())
        .collect();
    let recordings = nights.len();
    let mut skipped = ReadCounts::default();
    let mut counts = Vec::new();
    let mut feet = Vec::new();
    let mut items = Vec::new();
    for (index, night) in nights.into_iter().enumerate() {
        let plan = night.plan;
        skipped += &plan.skipped;
        feet.extend(dense.lengths_us.iter().map(|&length_us| FeetRow {
            night: index + 1,
            length_s: seconds(length_us),
            without_torso: plan.without_torso(length_us),
        }));
        counts.extend(
            plan.counts
                .into_iter()
                .map(|((key, length_us), counts)| CountRow {
                    night: index + 1,
                    tracker: key.name(),
                    length_s: seconds(length_us),
                    starts: counts.starts,
                    used: counts.used,
                    skipped: counts.skipped,
                    rejected: counts.rejected,
                }),
        );
        items.extend(night.items);
    }
    let mut grouped: BTreeMap<Scope, Vec<&Item>> = BTreeMap::new();
    for item in &items {
        for scope in item.scopes() {
            grouped.entry(scope).or_default().push(item);
        }
    }
    let groups = grouped
        .iter()
        .flat_map(|(scope, items)| {
            let row = |output, name: &str| group(scope, items, output, name, &values.segments);
            let variants = names.iter().enumerate();
            std::iter::once(row(Output::Hold, HOLD))
                .chain(variants.map(move |(index, name)| row(Output::Variant(index), name)))
        })
        .collect();
    items.sort_by(|a, b| {
        let (x, y) = (&a.results[0].sample, &b.results[0].sample);
        (a.night, a.set, &x.tracker, x.length_us, x.start_us).cmp(&(
            b.night,
            b.set,
            &y.tracker,
            y.length_us,
            y.start_us,
        ))
    });
    DenseReport {
        fit: None,
        settings,
        values,
        recordings,
        variant_order: names,
        skipped,
        counts,
        feet: dense.together_feet.then_some(feet),
        groups,
        items,
    }
}

pub(in crate::motion_eval) fn write_json(
    report: &DenseReport,
    out: &mut impl Write,
) -> io::Result<()> {
    serde_json::to_writer_pretty(&mut *out, report).map_err(io::Error::other)?;
    writeln!(out)
}

fn interval(report: &DenseReport, item: &Item) -> IntervalRow {
    let first = &item.results[0];
    IntervalRow {
        night: item.night,
        tracker: first.sample.tracker.clone(),
        length_s: seconds(item.window.length_us),
        start_s: seconds(first.sample.start_us),
        learn_min: first.sample.learn_us as f64 / (60 * SECOND) as f64,
        motion: item.motion,
        together: item.set == HiddenSet::All,
        set: item.set.name(),
        part: item.part.name(),
        novel: item.window.novel.name(),
        segment: report.segment(item.window.segment),
        posture: item.window.posture.name(),
        block: item.block,
        hold: WithShares::new((&first.sample.hold).into(), first.hold, None, None),
        variants: report
            .variant_order
            .iter()
            .zip(&item.results)
            .map(|(name, result)| {
                let errors = (&result.sample.estimate).into();
                (
                    name.clone(),
                    WithShares::new(errors, result.estimate, result.mix, result.leg),
                )
            })
            .collect(),
    }
}

pub(in crate::motion_eval) fn write_intervals(
    report: &DenseReport,
    out: &mut impl Write,
) -> io::Result<()> {
    for item in &report.items {
        serde_json::to_writer(&mut *out, &interval(report, item)).map_err(io::Error::other)?;
        writeln!(out)?;
    }
    if let Some(fit) = &report.fit {
        super::super::refit::write_metadata(fit, out)?;
    }
    Ok(())
}

fn write_ranges(name: &str, ranges: &[RangeRow], out: &mut impl Write) -> io::Result<()> {
    for range in ranges {
        write!(out, "{name}: ")?;
        if let Some(name) = &range.name {
            write!(out, "{name}=")?;
        }
        write!(out, "{}:{}-{}", range.night, range.from_s, range.to_s)?;
        if let Some(slot) = range.slot {
            write!(out, ":{slot}")?;
        }
        writeln!(out)?;
    }
    Ok(())
}

pub(in crate::motion_eval) fn write_text(
    report: &DenseReport,
    out: &mut impl Write,
) -> io::Result<()> {
    let values = &report.values;
    let lengths: Vec<_> = values.lengths_s.iter().map(f64::to_string).collect();
    writeln!(
        out,
        "重なる区間の評価（距離: cm） 記録の数={} 間隔(秒)={} 長さ(秒)={} novel_lev={} posture_low_m={} posture_stand_m={}",
        report.recordings,
        values.dense_s,
        lengths.join(","),
        values.novel_lev,
        values.posture_low_m,
        values.posture_stand_m
    )?;
    write_ranges("segment", &values.segments, out)?;
    write_ranges("skip", &values.skips, out)?;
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
    writeln!(
        out,
        "区間の数: 夜 tracker 秒 始まりの数 使った数 --skipで除いた数 使えなかった理由(追跡状態 記録の欠落 変換が不明 位置の飛び 速さ HMDとの距離 姿勢の途切れ 値が無効)"
    )?;
    for row in &report.counts {
        let rejected = &row.rejected;
        writeln!(
            out,
            "{} {} {} {} {} {} {} {} {} {} {} {} {} {}",
            row.night,
            row.tracker,
            row.length_s,
            row.starts,
            row.used,
            row.skipped,
            rejected.state,
            rejected.gap,
            rejected.unknown_transform,
            rejected.position_jump,
            rejected.speed,
            rejected.hmd_distance,
            rejected.coverage,
            rejected.invalid_pose
        )?;
    }
    if let Some(feet) = &report.feet {
        writeln!(
            out,
            "胴が決まっていないため足首の2台を隠さなかった始まり: 夜 秒 数"
        )?;
        for row in feet {
            writeln!(out, "{} {} {}", row.night, row.length_s, row.without_torso)?;
        }
    }
    let leg_columns = report.groups.iter().any(|group| group.leg.is_some());
    writeln!(
        out,
        "誤差: 夜 組 秒 部位 segment novel 姿勢 動き 方式 区間数 5分の枠の数 end中央値 p95 10cm以下% 30cm超% endが固定より10cm以上悪い区間%{}",
        if leg_columns { " s_k_m leg_used%" } else { "" }
    )?;
    for group in &report.groups {
        write!(
            out,
            "{} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
            group
                .night
                .map_or_else(|| EVERY.to_owned(), |night| night.to_string()),
            group.set,
            group.length_s,
            group.part,
            group.segment.as_deref().unwrap_or("-"),
            group.novel,
            group.posture,
            group.motion,
            // `<hold>` cannot be a variant's name.
            if group.hold { "<hold>" } else { &group.variant },
            group.intervals,
            group.blocks,
            distance(group.end_cm),
            distance(group.end_p95_cm),
            percent(group.within_10),
            percent(group.over_30),
            percent(group.worse_end_by_10cm)
        )?;
        if leg_columns {
            if let Some(leg) = group.leg {
                let sigma = leg
                    .s_k_m
                    .map_or_else(|| "-".to_owned(), |value| format!("{value:.4}"));
                write!(out, " {sigma} {}", percent(leg.leg_used))?;
            } else {
                write!(out, " - -")?;
            }
        }
        writeln!(out)?;
    }
    if let Some(fit) = &report.fit {
        super::super::refit::write_text(fit, out)?;
    }
    Ok(())
}

#[cfg(test)]
mod mix_tests {
    use super::*;

    #[test]
    fn disabled_mixtures_omit_fields_and_an_enabled_empty_interval_uses_nulls() {
        let fields = |mix| {
            serde_json::to_value(WithShares::new(
                serde_json::json!({"used": "hold"}),
                Shares::default(),
                mix,
                None,
            ))
            .unwrap()
        };
        let disabled = fields(None);
        assert!(disabled.get("lev_max").is_none());
        assert!(disabled.get("mix_l").is_none());
        let empty = fields(Some(MixSummary::default()));
        assert!(empty["lev_max"].is_null());
        assert!(empty["mix_l"].is_null());
        let mut legacy_fields = empty;
        legacy_fields.as_object_mut().unwrap().remove("lev_max");
        legacy_fields.as_object_mut().unwrap().remove("mix_l");
        assert_eq!(legacy_fields, disabled);
    }
}
