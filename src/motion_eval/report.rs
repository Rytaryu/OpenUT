use std::collections::BTreeMap;
use std::io::{self, Write};

use serde::Serialize;

use super::select::Rejected;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Distribution {
    pub count: u64,
    pub median: Option<f64>,
    pub p95: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

impl Distribution {
    pub fn from_values(values: impl IntoIterator<Item = f64>) -> Self {
        let mut values: Vec<_> = values.into_iter().filter(|v| v.is_finite()).collect();
        values.sort_by(f64::total_cmp);
        let n = values.len();
        if n == 0 {
            return Self::default();
        }
        let median = if n.is_multiple_of(2) {
            values[n / 2 - 1] * 0.5 + values[n / 2] * 0.5
        } else {
            values[n / 2]
        };
        Self {
            count: n as u64,
            median: Some(median),
            p95: Some(values[(n * 95).div_ceil(100).saturating_sub(1)]),
            min: values.first().copied(),
            max: values.last().copied(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Errors {
    pub mean_m: Distribution,
    pub end_m: Distribution,
    pub max_m: Distribution,
    pub drift_m: BTreeMap<String, Distribution>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ScoreBin {
    pub count: u64,
    pub end_m: Distribution,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Horizon {
    pub length_s: f64,
    pub grid_spacing_s: f64,
    pub accepted: u64,
    pub rejected: Rejected,
    pub estimate: Errors,
    pub hold: Errors,
    pub model_estimate: Errors,
    pub model_hold: Errors,
    pub model_intervals: u64,
    pub fallback_reasons: BTreeMap<String, u64>,
    pub selected_references: BTreeMap<String, u64>,
    pub clamped_intervals: u64,
    pub switched_or_held_intervals: u64,
    pub offset_fixing_intervals: u64,
    pub score_bins_5cm: BTreeMap<String, ScoreBin>,
    pub worse_max_by_30cm: u64,
    pub hold_max_below_50cm_estimate_above_1m: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct RealLoss {
    pub count: u64,
    pub duration_s: Distribution,
    pub recovery_estimate_m: Distribution,
    pub recovery_hold_m: Distribution,
    pub estimate_above_30cm: u64,
    pub estimate_above_1m: u64,
    pub hold_above_30cm: u64,
    pub hold_above_1m: u64,
    pub fallback_reasons: BTreeMap<String, u64>,
    pub clamped_poses: u64,
    pub runaway_start_offset: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Tracking {
    pub poses: u64,
    pub seconds: f64,
    pub differences_blending: u64,
    pub differences_runaway: u64,
    pub differences_other: u64,
    pub blending_seconds: f64,
    pub blending_fraction: f64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Runaway {
    pub detections: u64,
    pub unconfirmed_within_10s: u64,
    pub unconfirmed_per_tracking_hour: Option<f64>,
    pub fast_losses: u64,
    pub fast_losses_detected: u64,
    pub detected_offset_m: Distribution,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct LearningGuard {
    pub hmd: u64,
    pub jump: u64,
    pub starts: u64,
    pub samples: u64,
}

impl LearningGuard {
    pub(super) fn between(
        before: openut_space::estimate::LearningGuardStatistics,
        after: openut_space::estimate::LearningGuardStatistics,
    ) -> Self {
        Self {
            hmd: after.hmd.saturating_sub(before.hmd),
            jump: after.jump.saturating_sub(before.jump),
            starts: after.starts.saturating_sub(before.starts),
            samples: after.samples.saturating_sub(before.samples),
        }
    }

    pub(super) fn add(&mut self, other: &Self) {
        self.hmd = self.hmd.saturating_add(other.hmd);
        self.jump = self.jump.saturating_add(other.jump);
        self.starts = self.starts.saturating_add(other.starts);
        self.samples = self.samples.saturating_add(other.samples);
    }
}

/// How often the learning rules of unlearned-posture §3 applied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct LearningRules {
    pub long_outliers: u64,
    pub removed_priors: u64,
    pub torso_far_s: f64,
    pub wrong_resumes: u64,
}

impl From<openut_space::estimate::LearningRuleStatistics> for LearningRules {
    fn from(counts: openut_space::estimate::LearningRuleStatistics) -> Self {
        Self {
            long_outliers: counts.long_outliers,
            removed_priors: counts.removed_priors,
            torso_far_s: counts.torso_far_us as f64 / 1_000_000.0,
            wrong_resumes: counts.wrong_resumes,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Tracker {
    pub learning_guard: LearningGuard,
    /// Only when at least one of these rules is on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub learning_rules: Option<LearningRules>,
    pub artificial: BTreeMap<String, Horizon>,
    pub real_losses: BTreeMap<String, RealLoss>,
    pub tracking: Tracking,
    pub runaway: Runaway,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ReadCounts {
    pub malformed_lines: u64,
    pub unknown_types: u64,
    pub unknown_fields: u64,
    pub order_late: u64,
    pub unjoined_segments: u64,
    pub unknown_transform_poses: u64,
}

impl From<&crate::motion_record::ReadStats> for ReadCounts {
    fn from(stats: &crate::motion_record::ReadStats) -> Self {
        Self {
            malformed_lines: stats.malformed_lines,
            unknown_types: stats.unknown_types,
            unknown_fields: stats.unknown_fields,
            order_late: stats.order_late,
            unjoined_segments: stats.unjoined_segments,
            unknown_transform_poses: stats.unknown_transform_poses,
        }
    }
}

impl std::ops::AddAssign<&Self> for ReadCounts {
    fn add_assign(&mut self, other: &Self) {
        self.malformed_lines += other.malformed_lines;
        self.unknown_types += other.unknown_types;
        self.unknown_fields += other.unknown_fields;
        self.order_late += other.order_late;
        self.unjoined_segments += other.unjoined_segments;
        self.unknown_transform_poses += other.unknown_transform_poses;
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Report {
    pub recordings: u64,
    pub overrides: BTreeMap<String, String>,
    pub skipped: ReadCounts,
    pub trackers: BTreeMap<String, Tracker>,
    pub combined: Tracker,
    /// The evaluator never labels data as validation data on its own.
    pub selection_recordings_required: u8,
    pub validation_recordings_required: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fit: Option<super::refit::data::Report>,
}

pub fn write_json(report: &Report, out: &mut impl Write) -> io::Result<()> {
    serde_json::to_writer_pretty(&mut *out, report).map_err(io::Error::other)?;
    writeln!(out)
}

fn distance(v: Option<f64>) -> String {
    v.map_or_else(|| "-".to_owned(), |v| format!("{:.1}", v * 100.0))
}

fn distribution(
    out: &mut impl Write,
    label: &str,
    d: &Distribution,
    metres: bool,
) -> io::Result<()> {
    let value = |v: Option<f64>| {
        if metres {
            distance(v)
        } else {
            v.map_or_else(|| "-".to_owned(), |v| format!("{v:.3}"))
        }
    };
    writeln!(
        out,
        "{label} {} {} {} {} {}",
        d.count,
        value(d.median),
        value(d.p95),
        value(d.min),
        value(d.max)
    )
}

fn errors_table(out: &mut impl Write, label: &str, errors: &Errors) -> io::Result<()> {
    for (name, d) in [
        ("E_mean", &errors.mean_m),
        ("E_end", &errors.end_m),
        ("E_max", &errors.max_m),
    ] {
        distribution(out, &format!("{label} {name}"), d, true)?;
    }
    for (at, d) in &errors.drift_m {
        distribution(out, &format!("{label} ドリフト{at}秒"), d, true)?;
    }
    Ok(())
}

pub fn write_text(report: &Report, out: &mut impl Write) -> io::Result<()> {
    writeln!(out, "動きの記録の位置推定評価: {} 記録", report.recordings)?;
    writeln!(out, "変更した設定: {:?}", report.overrides)?;
    writeln!(
        out,
        "変換の分からない姿勢: {}",
        report.skipped.unknown_transform_poses
    )?;
    writeln!(
        out,
        "読み取り: 壊れた行={} 未知の種類={} 未知の項目={} 順序の遅れ={} 結合しないセグメント={}",
        report.skipped.malformed_lines,
        report.skipped.unknown_types,
        report.skipped.unknown_fields,
        report.skipped.order_late,
        report.skipped.unjoined_segments
    )?;
    for (name, tracker) in report
        .trackers
        .iter()
        .map(|(name, tracker)| (name.as_str(), tracker))
        .chain(std::iter::once(("合計", &report.combined)))
    {
        writeln!(out, "\n{name}")?;
        learning_guard_text(out, &tracker.learning_guard)?;
        if let Some(rules) = &tracker.learning_rules {
            writeln!(
                out,
                "学習の決まり: 外れの継続={} 回 使い始めてから外した過去の記録={} 件 HMDが胴から離れていた時間={:.1} 秒 誤った位置への復帰の疑い={} 回",
                rules.long_outliers, rules.removed_priors, rules.torso_far_s, rules.wrong_resumes
            )?;
        }
        let mut horizons: Vec<_> = tracker.artificial.values().collect();
        horizons.sort_by(|a, b| a.length_s.total_cmp(&b.length_s));
        for h in horizons {
            writeln!(
                out,
                "見立ての喪失: {}秒 格子={}秒 区間={} モデル区間={}",
                h.length_s, h.grid_spacing_s, h.accepted, h.model_intervals
            )?;
            writeln!(out, "方式 対象 指標 回数 中央値 95% 最小 最大 (cm)")?;
            errors_table(out, "推定 全区間", &h.estimate)?;
            errors_table(out, "固定 全区間", &h.hold)?;
            errors_table(out, "推定 モデル区間", &h.model_estimate)?;
            errors_table(out, "固定 モデル区間", &h.model_hold)?;
            writeln!(
                out,
                "除外={:?} 固定の理由={:?} 参照={:?} 上限={} つなぎ={} 戻し={}",
                h.rejected,
                h.fallback_reasons,
                h.selected_references,
                h.clamped_intervals,
                h.switched_or_held_intervals,
                h.offset_fixing_intervals
            )?;
            writeln!(
                out,
                "推定の最大誤差が固定より30cm以上大きい区間={} 固定の最大誤差50cm以下で推定が1m超の区間={}",
                h.worse_max_by_30cm, h.hold_max_below_50cm_estimate_above_1m
            )?;
            for (bin, v) in &h.score_bins_5cm {
                writeln!(out, "点数区分 {bin}cm: {} 区間", v.count)?;
                distribution(out, "E_end", &v.end_m, true)?;
            }
        }
        for (group, loss) in &tracker.real_losses {
            writeln!(out, "本当の喪失: {group} {} 回", loss.count)?;
            writeln!(out, "指標 回数 中央値 95% 最小 最大")?;
            distribution(out, "長さ(s)", &loss.duration_s, false)?;
            distribution(
                out,
                "復帰時の飛び・推定(cm)",
                &loss.recovery_estimate_m,
                true,
            )?;
            distribution(out, "復帰時の飛び・固定(cm)", &loss.recovery_hold_m, true)?;
            writeln!(
                out,
                "30cm超 推定={} 固定={} 1m超 推定={} 固定={} 上限={} 走り出し={} 固定の理由={:?}",
                loss.estimate_above_30cm,
                loss.hold_above_30cm,
                loss.estimate_above_1m,
                loss.hold_above_1m,
                loss.clamped_poses,
                loss.runaway_start_offset,
                loss.fallback_reasons
            )?;
        }
        let t = &tracker.tracking;
        writeln!(
            out,
            "通常追跡: {} 姿勢 {:.3} 秒 差1mm以上 ならし={} 走り出し={} その他={} ならし時間={:.3}秒 ({:.1}%)",
            t.poses,
            t.seconds,
            t.differences_blending,
            t.differences_runaway,
            t.differences_other,
            t.blending_seconds,
            100.0 * t.blending_fraction
        )?;
        let r = &tracker.runaway;
        writeln!(
            out,
            "走り出し: 検知={} 10秒以内に喪失なし={} 追跡1時間あたり={} 直前の速さが1m/s超の喪失={} 事前検知={}",
            r.detections,
            r.unconfirmed_within_10s,
            r.unconfirmed_per_tracking_hour
                .map_or_else(|| "-".to_owned(), |v| format!("{v:.1}")),
            r.fast_losses,
            r.fast_losses_detected
        )?;
        distribution(
            out,
            "検知時のモデルからの距離(cm)",
            &r.detected_offset_m,
            true,
        )?;
    }
    writeln!(
        out,
        "値の選定には最初の3夜、その後の検証には別の2夜以上を使用してください。"
    )?;
    if let Some(fit) = &report.fit {
        super::refit::write_text(fit, out)?;
    }
    Ok(())
}

pub(super) fn learning_guard_text(out: &mut impl Write, guard: &LearningGuard) -> io::Result<()> {
    writeln!(
        out,
        "走り出した姿勢の除外: HMDからの距離による検知={} 姿勢 急な移動による検知={} 姿勢 期間開始={} 回 学習から外した見本={} 件",
        guard.hmd, guard.jump, guard.starts, guard.samples
    )
}
