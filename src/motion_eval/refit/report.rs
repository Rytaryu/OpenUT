//! Coordinate-free text and JSON for tracker-fit diagnostics.

use std::io::{self, Write};

use crate::motion_eval::comparison::{Cm, distance, round};

use super::data::{Distances, Report};

fn seconds(value: Option<f64>) -> String {
    value
        .map(round)
        .filter(|value| value.is_finite())
        .map_or_else(|| "-".to_owned(), |value| format!("{value:.1}"))
}

fn centimetres(value: Cm) -> String {
    // JSON represents nonfinite numbers, including conversion overflow, as
    // null. Keep the text representation consistent with those nulls.
    if value.0.is_none_or(|metres| !(metres * 1000.0).is_finite()) {
        "-".to_owned()
    } else {
        distance(value)
    }
}

fn distribution(label: &str, values: &Distances, out: &mut impl Write) -> io::Result<()> {
    writeln!(
        out,
        "{} {} {} {} {} {}",
        label,
        centimetres(values.median),
        centimetres(values.p95),
        centimetres(values.min),
        centimetres(values.max),
        values.count
    )
}

pub(super) fn write_text(report: &Report, out: &mut impl Write) -> io::Result<()> {
    writeln!(out, "着け方の評価（距離: cm、時刻: 記録開始からの秒）")?;
    writeln!(out, "after_5m と after_20m は累積の集計です。")?;
    for night in &report.nights {
        writeln!(
            out,
            "夜={} 方式={} 除外区間数={} 着け替え指定数={}",
            night.night,
            night.variant,
            night.skipped_intervals,
            night.refits.len()
        )?;
        writeln!(out, "部位 基準値の作成 作り直し 着け替えの判定")?;
        for part in &night.parts {
            writeln!(
                out,
                "{} {} {} {}",
                part.part, part.created, part.rebuilt, part.detected
            )?;
        }
        for refit in &night.refits {
            writeln!(
                out,
                "着け替え={} 部位={} トラッカー={} 指定時刻(s)={} 判定時刻(s)={} 判定まで(s)={} 集計範囲数={} 保存候補数={}",
                refit.id,
                refit.part,
                refit.tracker,
                seconds(Some(refit.at_s)),
                seconds(refit.detected_s),
                seconds(refit.delay_s),
                refit.windows.len(),
                refit.candidates.len()
            )?;
            for window in &refit.windows {
                writeln!(
                    out,
                    "範囲={} set={} トラッカー={} 開始(s)={} 終了(s)={} 長さ(s)={} 区間数={}",
                    window.period,
                    window.set,
                    window.tracker,
                    seconds(Some(window.from_s)),
                    seconds(Some(window.to_s)),
                    seconds(Some(window.length_s)),
                    window.intervals
                )?;
                writeln!(out, "誤差の指標 中央値(cm) p95(cm) 最小(cm) 最大(cm) 件数")?;
                for (label, values) in [
                    ("estimate_mean_cm", &window.estimate_mean_cm),
                    ("estimate_end_cm", &window.estimate_end_cm),
                    ("estimate_max_cm", &window.estimate_max_cm),
                    ("hold_mean_cm", &window.hold_mean_cm),
                    ("hold_end_cm", &window.hold_end_cm),
                    ("hold_max_cm", &window.hold_max_cm),
                ] {
                    distribution(label, values, out)?;
                }
            }
            for candidate in &refit.candidates {
                writeln!(
                    out,
                    "保存候補 対象={} トラッカー={} 参照=[{}] 腰の特徴={} 出所={} 見本数={} 前={} 後={} 不明={}",
                    candidate.target,
                    candidate.tracker,
                    candidate.references.join(","),
                    candidate.hip,
                    candidate.source,
                    candidate.samples,
                    candidate.before,
                    candidate.after,
                    candidate.unknown
                )?;
            }
        }
    }
    Ok(())
}

pub(super) fn write_json(report: &Report, out: &mut impl Write) -> io::Result<()> {
    serde_json::to_writer_pretty(&mut *out, report).map_err(io::Error::other)?;
    writeln!(out)
}

#[cfg(test)]
mod tests;
