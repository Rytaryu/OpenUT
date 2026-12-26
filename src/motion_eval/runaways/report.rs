//! Scalar-only reporting contract for offline runaway evaluation.

use std::collections::BTreeMap;
use std::io::{self, Write};

use serde::{Serialize, Serializer};
use serde_json::Value;

use crate::motion_eval::comparison::VariantSettings;
use crate::motion_eval::report::{Distribution, ReadCounts};

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct RunawayReport {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fit: Option<super::super::refit::data::Report>,
    pub recordings: usize,
    pub label_far_m: f64,
    pub overrides: BTreeMap<String, String>,
    pub settings: Vec<VariantSettings>,
    pub skipped: ReadCounts,
    pub labels: Vec<Label>,
    pub entries: Vec<Entry>,
    pub away: Vec<AwayTime>,
    pub summaries: Vec<Summary>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct Label {
    pub night: usize,
    pub tracker: String,
    pub id: usize,
    pub kind: String,
    #[serde(serialize_with = "decimal")]
    pub reference_s: f64,
    #[serde(serialize_with = "decimal")]
    pub end_s: f64,
    /// Ordinal of the reference pose in the recording, only for the association.
    #[serde(skip)]
    pub reference_row: usize,
    pub variants: BTreeMap<String, LabelMetrics>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct LabelMetrics {
    pub detected: bool,
    pub entry_id: Option<usize>,
    pub rule: Option<String>,
    #[serde(serialize_with = "optional_decimal")]
    pub lead_s: Option<f64>,
    #[serde(serialize_with = "optional_decimal")]
    pub offset_cm: Option<f64>,
    #[serde(serialize_with = "optional_decimal")]
    pub entry_hmd_cm: Option<f64>,
    #[serde(serialize_with = "optional_decimal")]
    pub max_hmd_cm: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct Entry {
    pub night: usize,
    pub tracker: String,
    pub variant: String,
    pub id: usize,
    #[serde(serialize_with = "decimal")]
    pub at_s: f64,
    pub label_id: Option<usize>,
    pub rule: String,
    #[serde(serialize_with = "decimal")]
    pub duration_s: f64,
    pub ending: String,
    /// Ordinals of the rows that began and ended the stop, only for the association.
    #[serde(skip)]
    pub start_row: usize,
    #[serde(skip)]
    pub end_row: usize,
    /// The ending row is a pose that left tracking.
    #[serde(skip)]
    pub lost: bool,
    #[serde(serialize_with = "optional_decimal")]
    pub separation_max_cm: Option<f64>,
    #[serde(serialize_with = "optional_decimal")]
    pub hmd_speed_m_s: Option<f64>,
    #[serde(serialize_with = "optional_decimal")]
    pub offset_cm: Option<f64>,
    #[serde(serialize_with = "optional_decimal")]
    pub entry_hmd_cm: Option<f64>,
    /// Losses of the tracker in the middle of the stop.
    pub losses: u64,
    /// Time in which no model was usable, so that the position was held.
    #[serde(serialize_with = "decimal")]
    pub hold_s: f64,
    /// Median distance from the HMD of the positions held in that time.
    #[serde(serialize_with = "optional_decimal")]
    pub hold_hmd_cm: Option<f64>,
    /// From the last sent position to that of the dongle when tracking resumed.
    #[serde(serialize_with = "optional_decimal")]
    pub return_cm: Option<f64>,
    /// The end of the stop discarded what the model in use had learned.
    pub learning_discarded: bool,
}

/// Time for which the positions of one tracker were away from the HMD.
#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct AwayTime {
    pub night: usize,
    pub tracker: String,
    /// `None` is the position from the dongle, which no variant changes.
    pub variant: Option<String>,
    #[serde(serialize_with = "decimal")]
    pub over_2m_s: f64,
    #[serde(serialize_with = "decimal")]
    pub over_2_5m_s: f64,
    /// The part of the times above in which the dongle reported tracking.
    #[serde(serialize_with = "decimal")]
    pub tracked_over_2m_s: f64,
    #[serde(serialize_with = "decimal")]
    pub tracked_over_2_5m_s: f64,
    #[serde(serialize_with = "optional_decimal")]
    pub max_hmd_cm: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct Summary {
    pub variant: String,
    pub far_labels: u64,
    pub near_loss_labels: u64,
    pub detected: u64,
    pub detected_within_1m: u64,
    #[serde(serialize_with = "distribution")]
    pub max_hmd_cm: Distribution,
    pub false_positives: u64,
    #[serde(serialize_with = "optional_rate")]
    pub false_per_tracking_hour: Option<f64>,
    #[serde(serialize_with = "optional_rate")]
    pub false_per_use_hour: Option<f64>,
    #[serde(serialize_with = "distribution")]
    pub false_separation_cm: Distribution,
    #[serde(serialize_with = "distribution")]
    pub false_duration_s: Distribution,
    #[serde(serialize_with = "decimal")]
    pub replaced_tracking_seconds: f64,
    #[serde(serialize_with = "decimal")]
    pub tracking_seconds: f64,
    #[serde(serialize_with = "decimal")]
    pub use_seconds: f64,
    #[serde(serialize_with = "fraction")]
    pub replaced_tracking_fraction: Option<f64>,
    #[serde(serialize_with = "decimal")]
    pub over_2m_s: f64,
    #[serde(serialize_with = "decimal")]
    pub over_2_5m_s: f64,
    #[serde(serialize_with = "decimal")]
    pub tracked_over_2m_s: f64,
    #[serde(serialize_with = "decimal")]
    pub tracked_over_2_5m_s: f64,
    /// Real losses which ended more than 2.5 m away, the same for every variant.
    pub away_returns: u64,
    /// Those at which this variant was in a stop.
    pub away_returns_stopped: u64,
    #[serde(serialize_with = "decimal")]
    pub hold_s: f64,
    /// The longest `hold_s` of one stop.
    #[serde(serialize_with = "optional_decimal")]
    pub hold_max_s: Option<f64>,
    /// Stops whose end discarded learning.
    pub learning_discarded: u64,
    /// `false_positives` by the rule which entered the stop.
    pub false_far: u64,
    pub false_residual: u64,
    pub false_return: u64,
}

fn rounded(value: f64, precision: f64) -> Option<f64> {
    if !value.is_finite() {
        return None;
    }
    let scaled = value * precision;
    let value = if scaled.is_finite() {
        scaled.round() / precision
    } else {
        value
    };
    Some(if value == 0.0 { 0.0 } else { value })
}

fn decimal<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    rounded(*value, 10.0).serialize(serializer)
}

fn optional_decimal<S: Serializer>(value: &Option<f64>, serializer: S) -> Result<S::Ok, S::Error> {
    value
        .and_then(|value| rounded(value, 10.0))
        .serialize(serializer)
}

fn optional_rate<S: Serializer>(value: &Option<f64>, serializer: S) -> Result<S::Ok, S::Error> {
    value
        .and_then(|value| rounded(value, 1_000_000.0))
        .serialize(serializer)
}

fn fraction<S: Serializer>(value: &Option<f64>, serializer: S) -> Result<S::Ok, S::Error> {
    value
        .and_then(|value| rounded(value, 1000.0))
        .serialize(serializer)
}

fn distribution<S: Serializer>(value: &Distribution, serializer: S) -> Result<S::Ok, S::Error> {
    let number = |value: Option<f64>| value.and_then(|value| rounded(value, 10.0));
    Distribution {
        count: value.count,
        median: number(value.median),
        p95: number(value.p95),
        min: number(value.min),
        max: number(value.max),
    }
    .serialize(serializer)
}

pub(crate) fn write_json(report: &RunawayReport, out: &mut impl Write) -> io::Result<()> {
    serde_json::to_writer_pretty(&mut *out, report).map_err(io::Error::other)?;
    writeln!(out)
}

fn cell(row: &Value, field: &str) -> String {
    let value = row.get(field).unwrap_or(&Value::Null);
    match value {
        Value::Null => "-".to_owned(),
        Value::String(value) => value.clone(),
        Value::Number(value) if field == "replaced_tracking_fraction" => value
            .as_f64()
            .map_or_else(|| "-".to_owned(), |value| format!("{:.1}%", value * 100.0)),
        Value::Number(value)
            if matches!(field, "false_per_tracking_hour" | "false_per_use_hour") =>
        {
            value
                .as_f64()
                .map_or_else(|| "-".to_owned(), |value| format!("{value:.6}"))
        }
        Value::Number(value) if value.is_f64() => value
            .as_f64()
            .map_or_else(|| "-".to_owned(), |value| format!("{value:.1}")),
        _ => value.to_string(),
    }
}

pub(crate) fn table(
    out: &mut impl Write,
    heading: &str,
    columns: &[(&str, &str)],
    rows: &[Value],
) -> io::Result<()> {
    writeln!(out, "\n{heading}")?;
    writeln!(
        out,
        "{}",
        columns
            .iter()
            .map(|(_, label)| *label)
            .collect::<Vec<_>>()
            .join(" ")
    )?;
    for row in rows {
        writeln!(
            out,
            "{}",
            columns
                .iter()
                .map(|(field, _)| cell(row, field))
                .collect::<Vec<_>>()
                .join(" ")
        )?;
    }
    Ok(())
}

pub(crate) fn write_text(report: &RunawayReport, out: &mut impl Write) -> io::Result<()> {
    // Both formats use the same rounded scalar view; replay and matching use raw values.
    let view = serde_json::to_value(report).map_err(io::Error::other)?;
    writeln!(
        out,
        "走り出しの評価: {} 記録（距離: cm、時間: 秒、速さ: m/s）",
        report.recordings
    )?;
    writeln!(out, "正解の距離(m): {}", view["label_far_m"])?;
    writeln!(out, "変更した設定: {}", view["overrides"])?;
    writeln!(out, "読み取り: {}", view["skipped"])?;
    for setting in view["settings"].as_array().into_iter().flatten() {
        writeln!(out, "方式: {setting}")?;
    }
    let labels = view["labels"].as_array().map_or(&[][..], Vec::as_slice);
    table(
        out,
        "走り出しの一覧",
        &[
            ("night", "夜"),
            ("tracker", "tracker"),
            ("id", "番号"),
            ("kind", "種類"),
            ("reference_s", "基準(秒)"),
            ("end_s", "終わり(秒)"),
        ],
        labels,
    )?;
    let mut metrics = Vec::new();
    for label in labels {
        for (variant, value) in label["variants"].as_object().into_iter().flatten() {
            let mut row = value.clone();
            row["label"] = label["id"].clone();
            row["variant"] = Value::String(variant.clone());
            metrics.push(row);
        }
    }
    table(
        out,
        "方式ごとの検知（far: 遠くへ離れた、near_loss: 近くで喪失した）",
        &[
            ("label", "走り出し"),
            ("variant", "方式"),
            ("detected", "検知"),
            ("entry_id", "入りの番号"),
            ("rule", "規則"),
            ("lead_s", "先行(秒)"),
            ("offset_cm", "モデルから(cm)"),
            ("entry_hmd_cm", "入りのHMDから(cm)"),
            ("max_hmd_cm", "渡した位置のHMDから最大(cm)"),
        ],
        &metrics,
    )?;
    table(
        out,
        "止めへの入りの一覧（対応する走り出しがない入りは取り違えの見込み）",
        &[
            ("night", "夜"),
            ("tracker", "tracker"),
            ("variant", "方式"),
            ("id", "番号"),
            ("at_s", "入り(秒)"),
            ("label_id", "走り出し"),
            ("rule", "規則"),
            ("duration_s", "長さ(秒)"),
            ("ending", "終わり方"),
            ("separation_max_cm", "引き離した最大(cm)"),
            ("hmd_speed_m_s", "HMDの速さ(m/s)"),
            ("offset_cm", "モデルから(cm)"),
            ("entry_hmd_cm", "入りのHMDから(cm)"),
            ("losses", "途中の喪失"),
            ("hold_s", "モデルなしで停止(秒)"),
            ("hold_hmd_cm", "停止中のHMDから中央値(cm)"),
            ("return_cm", "追跡に戻ったときの差(cm)"),
            ("learning_discarded", "学習を破棄"),
        ],
        view["entries"].as_array().map_or(&[][..], Vec::as_slice),
    )?;
    table(
        out,
        "渡した位置がHMDから離れていた時間（方式が「-」の行はドングルの位置）",
        &[
            ("night", "夜"),
            ("tracker", "tracker"),
            ("variant", "方式"),
            ("over_2m_s", "2m超(秒)"),
            ("over_2_5m_s", "2.5m超(秒)"),
            ("tracked_over_2m_s", "追跡中の2m超(秒)"),
            ("tracked_over_2_5m_s", "追跡中の2.5m超(秒)"),
            ("max_hmd_cm", "HMDから最大(cm)"),
        ],
        view["away"].as_array().map_or(&[][..], Vec::as_slice),
    )?;
    let summaries = view["summaries"].as_array().map_or(&[][..], Vec::as_slice);
    table(
        out,
        "方式ごとのまとめ",
        &[
            ("variant", "方式"),
            ("far_labels", "遠い"),
            ("near_loss_labels", "近くで喪失"),
            ("detected", "検知"),
            ("detected_within_1m", "モデルから1m以下"),
            ("false_positives", "取り違えの見込み"),
            ("false_per_tracking_hour", "追跡1時間あたり"),
            ("false_per_use_hour", "利用1時間あたり"),
            ("replaced_tracking_seconds", "置き換えた秒"),
            ("tracking_seconds", "追跡の秒"),
            ("use_seconds", "利用の秒"),
            ("replaced_tracking_fraction", "置き換えた割合"),
        ],
        summaries,
    )?;
    table(
        out,
        "方式ごとのまとめ（HMDから離れた位置、止めの続き方）",
        &[
            ("variant", "方式"),
            ("over_2m_s", "2m超(秒)"),
            ("over_2_5m_s", "2.5m超(秒)"),
            ("tracked_over_2m_s", "追跡中の2m超(秒)"),
            ("tracked_over_2_5m_s", "追跡中の2.5m超(秒)"),
            ("away_returns", "喪失から2.5m超へ復帰"),
            ("away_returns_stopped", "復帰で止めていた"),
            ("hold_s", "モデルなしで停止(秒)"),
            ("hold_max_s", "1回の停止の最大(秒)"),
            ("learning_discarded", "学習を破棄した止め"),
            ("false_far", "取り違え(遠い)"),
            ("false_residual", "取り違え(残差)"),
            ("false_return", "取り違え(戻った位置)"),
        ],
        summaries,
    )?;
    let mut distributions = Vec::new();
    for summary in summaries {
        for (field, unit) in [
            ("max_hmd_cm", "cm"),
            ("false_separation_cm", "cm"),
            ("false_duration_s", "秒"),
        ] {
            let mut row = summary[field].clone();
            row["variant"] = summary["variant"].clone();
            row["metric"] = Value::String(field.to_owned());
            row["unit"] = Value::String(unit.to_owned());
            distributions.push(row);
        }
    }
    table(
        out,
        "距離と長さの分布",
        &[
            ("variant", "方式"),
            ("metric", "指標"),
            ("unit", "単位"),
            ("count", "件数"),
            ("median", "中央値"),
            ("p95", "95パーセンタイル"),
            ("min", "最小"),
            ("max", "最大"),
        ],
        &distributions,
    )?;
    if let Some(fit) = &report.fit {
        super::super::refit::write_text(fit, out)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
