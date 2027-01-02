use super::*;
use openut_space::calib::compare_transforms;
use std::io::{self, Write};

impl ComparisonReport {
    /// Complete cases common to all selected replay methods. Saved never filters it.
    pub fn common_cohort(&self) -> Vec<usize> {
        self.records
            .iter()
            .enumerate()
            .filter(|(_, record)| {
                record.completed
                    && self
                        .methods
                        .iter()
                        .zip(&record.methods)
                        .all(|(method, result)| {
                            *method == Method::Saved || result.transform.is_some()
                        })
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn write_markdown(&self, out: &mut impl Write) -> io::Result<()> {
        writeln!(out, "## 記録\n")?;
        writeln!(
            out,
            "診断の方式: {}。",
            if self.diagnostics_replayed {
                "accel-5"
            } else {
                "保存された診断"
            }
        )?;
        let show_carry = self.methods.contains(&Method::HistCarry);
        let show_returns = self.records.iter().any(|record| {
            record
                .history
                .as_ref()
                .and_then(|h| h.adaptive.map_check)
                .is_some_and(|check| check.returned.is_some())
        });
        write!(
            out,
            "\n| 番号 | ファイル名 | off_pivot_rms_m | 区間（秒） | ŝ_s | ŝ_a | β̂（s²） | scale_se_used | 戻した理由 | 診断の失敗 | 評価から除く理由 | 履歴 ŝ | 履歴 se | 履歴への追加 | z | 外れた向き | 作り直し | 消去指定 | hist-3 中心 | 記録のscale_prior_center | 完了後の倍率（参考） | HAC標準誤差/倍率 | 完了後の秒 | 参考値なしの理由 | hist 中心 | hist 幅 | hist z | hist 外れたか | 地図変更 | 地図変更の理由 | 手の位置の距離(m) |"
        )?;
        if show_carry {
            write!(
                out,
                " hist-carry 中心 | hist-carry 幅 | 引き継ぎの中心 | 引き継ぎの標準誤差 |"
            )?;
        }
        if show_returns {
            write!(
                out,
                " 記録で前の地図に戻ったか | 戻った組との距離(m) | 再生で履歴を戻したか |"
            )?;
        }
        writeln!(out)?;
        let columns = 31 + 4 * usize::from(show_carry) + 3 * usize::from(show_returns);
        writeln!(out, "|{}|", ["---"; 38][..columns].join("|"))?;
        for (i, record) in self.records.iter().enumerate() {
            let d = record.diagnostics.as_ref();
            let h = record.history.as_ref();
            let update = h.and_then(|h| h.update);
            let adaptive = h.map(|h| &h.adaptive);
            let adaptive_update = adaptive.and_then(|h| h.update);
            let map_check = adaptive.and_then(|h| h.map_check);
            let map_changed = adaptive.and_then(|h| {
                if h.map_changed {
                    Some(true)
                } else {
                    h.map_check.map(|check| check.changed)
                }
            });
            let reference = record
                .after_reference
                .as_ref()
                .and_then(|r| r.as_ref().ok());
            let added = h
                .map(|h| {
                    h.failure.clone().unwrap_or_else(|| {
                        h.update.map_or_else(
                            || "—".into(),
                            |u| {
                                if u.added {
                                    "added".into()
                                } else {
                                    u.reason.map_or("—", |r| r.name()).into()
                                }
                            },
                        )
                    })
                })
                .unwrap_or_else(|| "—".into());
            let reference_failure = record
                .after_reference
                .as_ref()
                .and_then(|r| r.as_ref().err())
                .map(|e| format!("{e:?}"))
                .or_else(|| record.after_reference_failure.clone());
            write!(
                out,
                "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
                i + 1,
                markdown(&record.file_name),
                number(d.and_then(|d| d.off_pivot_rms_m)),
                number(record.interval.as_ref().map(|i| i.duration().as_secs_f64())),
                number(d.and_then(|d| d.static_scale)),
                number(d.and_then(|d| d.accel_scale)),
                number(d.and_then(|d| d.accel_beta_s2)),
                number(d.and_then(|d| d.scale_se_used)),
                d.and_then(|d| d.accel_fallback)
                    .map_or_else(|| "—".to_owned(), |v| format!("{v:?}")),
                record
                    .diagnostic_failure
                    .as_deref()
                    .map(markdown)
                    .unwrap_or_else(|| "—".to_owned()),
                record
                    .exclusion
                    .as_deref()
                    .map(markdown)
                    .unwrap_or_else(|| "—".to_owned()),
                number(h.and_then(|h| h.scale)),
                number(h.and_then(|h| h.se)),
                added,
                number(update.and_then(|u| u.z)),
                update.map_or_else(|| "—".into(), |u| u.deviation.to_string()),
                update.map_or_else(|| "—".into(), |u| u.reset.to_string()),
                h.map_or_else(|| "—".into(), |h| h.cleared_before.to_string()),
                number(h.map(|h| h.prior.center)),
                number(h.and_then(|h| h.recorded_center)),
                number(reference.map(|r| r.scale)),
                number(reference.map(|r| r.relative_hac_se)),
                number(reference.map(|r| r.duration.as_secs_f64())),
                reference_failure
                    .as_deref()
                    .map(markdown)
                    .unwrap_or_else(|| "—".into()),
                number(adaptive.map(|h| h.prior.center)),
                number(adaptive.map(|h| h.prior.sd)),
                number(adaptive_update.and_then(|u| u.z)),
                adaptive_update.map_or_else(|| "—".into(), |u| (u.deviation != 0).to_string()),
                map_changed.map_or_else(|| "—".into(), |changed| changed.to_string()),
                map_check
                    .and_then(|check| check.reason)
                    .map_or("—", |reason| reason.name()),
                number(map_check.and_then(|check| check.hand_distance_m)),
            )?;
            if show_carry {
                let carry = h.and_then(|h| h.carry);
                let carried = carry.and_then(|h| h.carried);
                write!(
                    out,
                    " {} | {} | {} | {} |",
                    number(carry.map(|h| h.prior.center)),
                    number(carry.map(|h| h.prior.sd)),
                    carried.map_or_else(|| "-".into(), |value| number(Some(value.center))),
                    carried.map_or_else(|| "-".into(), |value| number(Some(value.se))),
                )?;
            }
            if show_returns {
                let returned = map_check.and_then(|check| check.returned);
                write!(
                    out,
                    " {} | {} | {} |",
                    returned.map_or_else(|| "—".into(), |value| value.to_string()),
                    number(map_check.and_then(|check| check.returned_distance_m)),
                    returned.map_or_else(
                        || "—".into(),
                        |_| { adaptive.is_some_and(|h| h.restored_history).to_string() }
                    ),
                )?;
            }
            writeln!(out)?;
        }
        writeln!(out, "\n## 記録ごとの結果\n")?;
        writeln!(
            out,
            "| 方式 | 記録 | 倍率 | 同じ試行 RMS（mm） | 同じ試行の見本数 | 失敗の理由 |"
        )?;
        writeln!(out, "|---|---|---|---|---|---|")?;
        for (m, method) in self.methods.iter().enumerate() {
            for (i, record) in self.records.iter().enumerate() {
                let result = &record.methods[m];
                let stats = self
                    .cells
                    .iter()
                    .find(|c| c.source == i && c.target == i)
                    .and_then(|c| c.statistics[m].as_ref());
                let eval_failure = self
                    .cells
                    .iter()
                    .find(|c| c.source == i && c.target == i)
                    .and_then(|c| c.failure.as_deref());
                writeln!(
                    out,
                    "| {} | {} | {} | {} | {} | {} |",
                    method.name(),
                    i + 1,
                    number(result.transform.map(|t| t.calibration.scale)),
                    number(stats.map(|s| s.rms_m * 1000.0)),
                    stats.map_or_else(|| "—".to_owned(), |s| s.sample_count.to_string()),
                    result
                        .failure
                        .as_deref()
                        .or(eval_failure)
                        .map(markdown)
                        .unwrap_or_else(|| "—".to_owned())
                )?;
            }
        }
        let cohort = self.common_cohort();
        writeln!(out, "\n## 方式の平均\n")?;
        writeln!(
            out,
            "選んだ再生の方式がすべて完了した記録: {}件（savedを除く）。",
            cohort.len()
        )?;
        writeln!(
            out,
            "\n| 方式 | 共通の記録数 | 同じ試行の件数 | 同じ試行 RMS平均（mm） | 同じ試行 中央値平均（mm） | 別の試行の件数 | 別の試行 RMS平均（mm） | 別の試行 RMS中央値（mm） | 別の試行 RMS最大（mm） | 再生失敗の件数 |"
        )?;
        writeln!(out, "|---|---|---|---|---|---|---|---|---|---|")?;
        for (m, method) in self.methods.iter().enumerate() {
            let included: Vec<_> = self
                .cells
                .iter()
                .filter(|c| cohort.contains(&c.source) && cohort.contains(&c.target))
                .collect();
            let same: Vec<_> = included
                .iter()
                .filter(|c| c.source == c.target)
                .filter_map(|c| c.statistics[m].as_ref())
                .collect();
            let cross: Vec<_> = included
                .iter()
                .filter(|c| c.source != c.target)
                .filter_map(|c| c.statistics[m].as_ref().map(|s| s.rms_m * 1000.0))
                .collect();
            let failures = self
                .records
                .iter()
                .filter(|r| r.methods[m].failure.is_some())
                .count();
            writeln!(
                out,
                "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
                method.name(),
                cohort.len(),
                same.len(),
                number(mean(same.iter().map(|s| s.rms_m * 1000.0))),
                number(mean(same.iter().map(|s| s.median_m * 1000.0))),
                cross.len(),
                number(mean(cross.iter().copied())),
                number(median(&cross)),
                number(cross.iter().copied().reduce(f64::max)),
                failures
            )?;
        }
        writeln!(out, "\n## 真の値との差（合成）\n")?;
        writeln!(
            out,
            "| 方式 | 件数 | 倍率誤差 RMSE（%ポイント） | 倍率誤差 平均（%ポイント） | 手の位置の誤差平均（mm） | 1 m下の誤差平均（mm） |"
        )?;
        writeln!(out, "|---|---|---|---|---|---|")?;
        for (m, method) in self.methods.iter().enumerate() {
            let errors: Vec<_> = cohort
                .iter()
                .filter_map(|i| {
                    let record = &self.records[*i];
                    let truth = record.synthetic_truth.as_ref()?;
                    let estimated = record.methods[m].transform?;
                    let difference =
                        compare_transforms(truth.transform(), estimated, truth.hand())?;
                    Some((
                        (estimated.calibration.scale - truth.scale) * 100.0,
                        difference.hand_distance_m * 1000.0,
                        difference.below_distance_m * 1000.0,
                    ))
                })
                .collect();
            writeln!(
                out,
                "| {} | {} | {} | {} | {} | {} |",
                method.name(),
                errors.len(),
                number(mean(errors.iter().map(|e| e.0 * e.0)).map(f64::sqrt)),
                number(mean(errors.iter().map(|e| e.0))),
                number(mean(errors.iter().map(|e| e.1))),
                number(mean(errors.iter().map(|e| e.2)))
            )?;
        }
        Ok(())
    }
}

pub(super) fn number(value: Option<f64>) -> String {
    value
        .filter(|v| v.is_finite())
        .map_or_else(|| "—".to_owned(), |v| format!("{v:.4}"))
}
pub(super) fn mean(values: impl Iterator<Item = f64>) -> Option<f64> {
    let (sum, count) = values.fold((0.0, 0), |(sum, n), v| (sum + v, n + 1));
    (count > 0).then(|| sum / count as f64)
}
pub(super) fn median(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut values = values.to_vec();
    values.sort_by(f64::total_cmp);
    Some(if values.len().is_multiple_of(2) {
        (values[values.len() / 2 - 1] + values[values.len() / 2]) / 2.0
    } else {
        values[values.len() / 2]
    })
}
pub(super) fn markdown(value: &str) -> String {
    value.chars().fold(String::new(), |mut out, c| {
        match c {
            '|' => out.push_str("&#124;"),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '`' => out.push_str("&#96;"),
            '\\' => out.push_str("&#92;"),
            '*' => out.push_str("&#42;"),
            '_' => out.push_str("&#95;"),
            '[' => out.push_str("&#91;"),
            ']' => out.push_str("&#93;"),
            c if c.is_control() => out.push('�'),
            c => out.push(c),
        }
        out
    })
}
