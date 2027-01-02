//! Coordinate-free rows, summary and JSON for `--losses`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};

use serde::Serialize;
use serde_json::{Map, Value};

use super::super::Options;
use super::super::comparison::{Cm, VariantSettings, decimal, optional_decimal};
use super::super::long::report::PostureTimes;
use super::super::long::{Posture, Source, micros};
use super::super::report::{Distribution, ReadCounts};
use super::super::runaways::report::table;
use super::{EndDiagnostics, Ending, Estimated, Loss, Night, SECOND};

const MINUTE: u64 = 60 * SECOND;
/// The summary always covers these lengths, whatever the list shows.
const LENGTHS: [(&str, u64, u64); 3] = [
    ("10-60s", 10 * SECOND, MINUTE),
    ("1-5min", MINUTE, 5 * MINUTE),
    (">=5min", 5 * MINUTE, u64::MAX),
];
/// In a loss shorter than a minute, a larger turn is not drift: the tracker
/// probably came back at a wrong pose.
const WRONG_TURN_DEG: f64 = 8.0;
/// Fewer short losses do not show how far the orientation jumps by itself.
const SHORT_LOSSES: u64 = 5;
const QUARTER_HOUR_S: f64 = 900.0;

fn seconds(us: u64) -> f64 {
    us as f64 / SECOND as f64
}

/// The settings of the evaluation itself, which apply to every variant.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Values {
    pub loss_list_min_s: f64,
    pub posture_low_m: f64,
    pub posture_stand_m: f64,
}

/// Time by how many other OpenUT trackers were lost as well.
#[derive(Clone, Debug, Serialize)]
pub struct OthersTimes {
    #[serde(serialize_with = "decimal")]
    pub zero: f64,
    #[serde(serialize_with = "decimal")]
    pub one: f64,
    #[serde(serialize_with = "decimal")]
    pub two_or_more: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct VariantRow {
    pub recover_cm: Cm,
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
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub(super) end: Option<EndFields>,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub(super) struct EndFields {
    end_mix_l: Option<f64>,
    end_lev: Option<f64>,
    end_s_cm: Cm,
}

impl From<EndDiagnostics> for EndFields {
    fn from(value: EndDiagnostics) -> Self {
        Self {
            end_mix_l: value.0.map(|pose| pose.hold_weight),
            end_lev: value.0.and_then(|pose| pose.leverage),
            end_s_cm: Cm(value.0.and_then(|pose| pose.sigma_m)),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct LossRow {
    pub night: usize,
    pub tracker: String,
    pub part: &'static str,
    #[serde(serialize_with = "decimal")]
    pub start_s: f64,
    #[serde(serialize_with = "decimal")]
    pub length_s: f64,
    pub end: &'static str,
    pub others_s: OthersTimes,
    pub posture_s: PostureTimes,
    #[serde(serialize_with = "decimal")]
    pub hmd_lost_s: f64,
    pub fast: bool,
    #[serde(serialize_with = "optional_decimal")]
    pub turned_deg: Option<f64>,
    #[serde(serialize_with = "optional_decimal")]
    pub yaw_deg: Option<f64>,
    #[serde(serialize_with = "optional_decimal")]
    pub tilt_deg: Option<f64>,
    pub far: Option<bool>,
    #[serde(serialize_with = "optional_decimal")]
    pub next_loss_s: Option<f64>,
    pub hold_cm: Cm,
    pub variants: BTreeMap<String, VariantRow>,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Spread {
    #[serde(serialize_with = "optional_decimal")]
    pub median: Option<f64>,
    #[serde(serialize_with = "optional_decimal")]
    pub max: Option<f64>,
}

impl From<&Distribution> for Spread {
    fn from(values: &Distribution) -> Self {
        Self {
            median: values.median,
            max: values.max,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct LengthRow {
    pub length: &'static str,
    pub count: u64,
    pub not_recovered: u64,
    /// Probably wrong recoveries. Their angles are in neither spread, and no
    /// loss is in both counts.
    pub far: u64,
    pub over_8_deg: u64,
    /// How many losses the two spreads describe.
    pub angles: u64,
    pub yaw_deg: Spread,
    pub tilt_deg: Spread,
}

/// How far the orientation would turn in a loss of fifteen minutes.
#[derive(Clone, Debug, Serialize)]
pub struct QuarterHour {
    /// As if all of the turn grew with time.
    pub high_deg: Spread,
    /// As if only what exceeds `b_deg` grew with time.
    pub low_deg: Spread,
    pub losses: u64,
    pub nights: u64,
    /// The turn that appears whatever the length, from the short losses.
    #[serde(serialize_with = "optional_decimal")]
    pub b_deg: Option<f64>,
    pub b_losses: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct LossReport {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fit: Option<super::super::refit::data::Report>,
    pub settings: Vec<VariantSettings>,
    pub values: Values,
    pub recordings: usize,
    pub variant_order: Vec<String>,
    pub skipped: ReadCounts,
    pub losses: Vec<LossRow>,
    pub lengths: Vec<LengthRow>,
    pub quarter_hour: QuarterHour,
}

impl Loss {
    fn is_far(&self) -> bool {
        self.recorded.recovery.far == Some(true)
    }

    /// The turn at the recovery, unless the recovery was probably wrong.
    fn drift_deg(&self) -> Option<(f64, f64)> {
        self.recorded
            .recovery
            .turn_deg
            .filter(|_| !self.is_far() && !self.turned_wrong())
    }

    fn turned_wrong(&self) -> bool {
        !self.is_far()
            && self.recorded.length_us() < MINUTE
            && self
                .recorded
                .recovery
                .turn_deg
                .is_some_and(|(yaw, tilt)| yaw.max(tilt) > WRONG_TURN_DEG)
    }
}

fn row(
    night: usize,
    origin_us: u64,
    loss: &Loss,
    estimated: &[Estimated],
    names: &[String],
) -> LossRow {
    let recorded = &loss.recorded;
    let [zero, one, two_or_more] = recorded.others_us.map(seconds);
    let turn = recorded.recovery.turn_deg;
    LossRow {
        night,
        tracker: recorded.key.name(),
        part: loss.part.name(),
        start_s: seconds(recorded.start_us.saturating_sub(origin_us)),
        length_s: seconds(recorded.length_us()),
        end: recorded.end.name(),
        others_s: OthersTimes {
            zero,
            one,
            two_or_more,
        },
        posture_s: PostureTimes::new(|posture| seconds(recorded.posture_us[posture as usize])),
        hmd_lost_s: seconds(recorded.posture_us[Posture::Unknown as usize]),
        fast: recorded.fast,
        turned_deg: recorded.turned_deg,
        yaw_deg: turn.map(|(yaw, _)| yaw),
        tilt_deg: turn.map(|(_, tilt)| tilt),
        far: recorded.recovery.far,
        next_loss_s: recorded.next_loss_us.map(seconds),
        hold_cm: Cm(recorded.recovery.hold_m),
        variants: names
            .iter()
            .zip(estimated)
            .map(|(name, estimated)| {
                let time = |source| seconds(estimated.source_us[source as usize]);
                let row = VariantRow {
                    recover_cm: Cm(estimated.recover_m),
                    ridge_s: time(Source::Ridge),
                    joint_s: time(Source::Joint),
                    still_s: time(Source::Still),
                    ood_s: time(Source::Ood),
                    stop_s: time(Source::Stop),
                    end: estimated.end_diagnostics.map(EndFields::from),
                };
                (name.clone(), row)
            })
            .collect(),
    }
}

/// One length of the summary, with the median and maximum of its turns.
fn length_row(length: &'static str, losses: &[&Loss]) -> LengthRow {
    let count =
        |matches: &dyn Fn(&Loss) -> bool| losses.iter().filter(|loss| matches(loss)).count() as u64;
    let angles = || losses.iter().filter_map(|loss| loss.drift_deg());
    let yaw = Distribution::from_values(angles().map(|(yaw, _)| yaw));
    let tilt = Distribution::from_values(angles().map(|(_, tilt)| tilt));
    LengthRow {
        length,
        count: losses.len() as u64,
        not_recovered: count(&|loss| loss.recorded.end != Ending::Recovered),
        far: count(&Loss::is_far),
        over_8_deg: count(&Loss::turned_wrong),
        angles: yaw.count,
        yaw_deg: Spread::from(&yaw),
        tilt_deg: Spread::from(&tilt),
    }
}

/// `long` are losses of five minutes or more, with their nights. `short` is the
/// summary of those shorter than a minute.
fn quarter_hour(long: &[(usize, &Loss)], short: &LengthRow) -> QuarterHour {
    let b_deg = short.yaw_deg.median;
    let used: Vec<_> = long
        .iter()
        .filter_map(|(night, loss)| {
            let (yaw, _) = loss.drift_deg()?;
            Some((
                *night,
                yaw,
                QUARTER_HOUR_S / seconds(loss.recorded.length_us()),
            ))
        })
        .collect();
    let high = Distribution::from_values(used.iter().map(|(_, yaw, scale)| yaw * scale));
    let low = Distribution::from_values(
        b_deg
            .filter(|_| short.angles >= SHORT_LOSSES)
            .into_iter()
            .flat_map(|b| {
                used.iter()
                    .map(move |(_, yaw, scale)| b + (yaw - b).max(0.0) * scale)
            }),
    );
    QuarterHour {
        high_deg: Spread::from(&high),
        low_deg: Spread::from(&low),
        losses: used.len() as u64,
        nights: used
            .iter()
            .map(|(night, ..)| night)
            .collect::<BTreeSet<_>>()
            .len() as u64,
        b_deg,
        b_losses: short.angles,
    }
}

pub(super) fn assemble(
    options: &Options,
    settings: Vec<VariantSettings>,
    nights: &[Night],
) -> LossReport {
    let names: Vec<_> = settings
        .iter()
        .map(|variant| variant.name.clone())
        .collect();
    let mut skipped = ReadCounts::default();
    for night in nights {
        skipped += &night.skipped;
    }
    let listed = micros(options.loss_list_min_s);
    let every = || {
        (1..).zip(nights).flat_map(|(n, night)| {
            night
                .losses
                .iter()
                .map(move |(loss, estimated)| (n, night, loss, estimated))
        })
    };
    let [short, medium, long] = LENGTHS.map(|(name, from, to)| {
        let losses: Vec<_> = every()
            .filter(|(_, _, loss, _)| (from..to).contains(&loss.recorded.length_us()))
            .map(|(night, _, loss, _)| (night, loss))
            .collect();
        (name, losses)
    });
    let lengths = [&short, &medium, &long].map(|(name, losses)| {
        length_row(
            name,
            &losses.iter().map(|(_, loss)| *loss).collect::<Vec<_>>(),
        )
    });
    LossReport {
        fit: None,
        settings,
        values: Values {
            loss_list_min_s: options.loss_list_min_s,
            posture_low_m: options.long_settings.posture_low_m,
            posture_stand_m: options.long_settings.posture_stand_m,
        },
        recordings: nights.len(),
        skipped,
        losses: every()
            .filter(|(_, _, loss, _)| loss.recorded.length_us() >= listed)
            .map(|(n, night, loss, estimated)| row(n, night.origin_us, loss, estimated, &names))
            .collect(),
        quarter_hour: quarter_hour(&long.1, &lengths[0]),
        lengths: lengths.into(),
        variant_order: names,
    }
}

pub(in crate::motion_eval) fn write_json(
    report: &LossReport,
    out: &mut impl Write,
) -> io::Result<()> {
    serde_json::to_writer_pretty(&mut *out, report).map_err(io::Error::other)?;
    writeln!(out)
}

/// Puts the fields of nested objects next to the others, as `outer.inner`.
fn flat(value: &Value) -> Value {
    fn add(prefix: &str, value: &Value, row: &mut Map<String, Value>) {
        for (name, value) in value.as_object().into_iter().flatten() {
            let name = format!("{prefix}{name}");
            if value.is_object() {
                add(&format!("{name}."), value, row);
            } else {
                row.insert(name, value.clone());
            }
        }
    }
    let mut row = Map::new();
    add("", value, &mut row);
    Value::Object(row)
}

pub(in crate::motion_eval) fn write_text(
    report: &LossReport,
    out: &mut impl Write,
) -> io::Result<()> {
    // Both forms show the same rounded values.
    let view = serde_json::to_value(report).map_err(io::Error::other)?;
    let rows = |name: &str| -> Vec<Value> {
        view[name]
            .as_array()
            .into_iter()
            .flatten()
            .map(flat)
            .collect()
    };
    let values = &report.values;
    writeln!(
        out,
        "実際の喪失の一覧（距離: cm、時間: 秒、角度: 度） 記録の数={} loss_list_min_s={} posture_low_m={} posture_stand_m={}",
        report.recordings, values.loss_list_min_s, values.posture_low_m, values.posture_stand_m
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
    let mut columns: Vec<_> = [
        ("night", "夜"),
        ("tracker", "tracker"),
        ("part", "部位"),
        ("start_s", "始まり"),
        ("length_s", "長さ"),
        ("end", "終わり方"),
        ("others_s.zero", "ほかの喪失0台"),
        ("others_s.one", "1台"),
        ("others_s.two_or_more", "2台以上"),
        ("posture_s.low", "low"),
        ("posture_s.sit", "sit"),
        ("posture_s.stand", "stand"),
        ("posture_s.unknown", "unknown"),
        ("hmd_lost_s", "HMDを使えない時間"),
        ("fast", "直前に1m/s超"),
        ("turned_deg", "喪失中に変わった向きの最大"),
        ("yaw_deg", "復帰時の鉛直軸まわりの差"),
        ("tilt_deg", "復帰時の傾きの差"),
        ("far", "HMDから2.5m超に復帰"),
        ("next_loss_s", "次の喪失まで"),
        ("hold_cm", "固定の復帰時の差"),
    ]
    .map(|(field, label)| (field.to_owned(), label.to_owned()))
    .into();
    for name in &report.variant_order {
        for (field, label) in [
            ("recover_cm", "復帰時の差"),
            ("ridge_s", "ridge"),
            ("joint_s", "joint"),
            ("still_s", "still"),
            ("ood_s", "ood"),
            ("stop_s", "stop"),
        ] {
            columns.push((
                format!("variants.{name}.{field}"),
                format!("{name}:{label}"),
            ));
        }
    }
    let columns: Vec<_> = columns
        .iter()
        .map(|(field, label)| (field.as_str(), label.as_str()))
        .collect();
    table(
        out,
        &format!("喪失ごとの値（{} 秒以上の喪失）", values.loss_list_min_s),
        &columns,
        &rows("losses"),
    )?;
    table(
        out,
        "長さごとの、復帰時の向きの差（誤った位置に復帰した見込みの回は、中央値と最大に入れない）",
        &[
            ("length", "長さ"),
            ("count", "回数"),
            ("not_recovered", "復帰しなかった回数"),
            ("far", "HMDから2.5m超に復帰した回数"),
            ("over_8_deg", "60秒未満で8度を超えて変わった回数"),
            ("angles", "角度を集計した回数"),
            ("yaw_deg.median", "鉛直軸まわりの中央値"),
            ("yaw_deg.max", "最大"),
            ("tilt_deg.median", "傾きの中央値"),
            ("tilt_deg.max", "最大"),
        ],
        &rows("lengths"),
    )?;
    table(
        out,
        "喪失が15分続いた場合の、鉛直軸まわりの向きのずれの見積もり（5分以上の喪失から計算）",
        &[
            ("high_deg.median", "多めの中央値"),
            ("high_deg.max", "最大"),
            ("low_deg.median", "少なめの中央値"),
            ("low_deg.max", "最大"),
            ("losses", "使った回数"),
            ("nights", "夜の数"),
            ("b_deg", "b"),
            ("b_losses", "bに使った回数"),
        ],
        &[flat(&view["quarter_hour"])],
    )?;
    if let Some(fit) = &report.fit {
        super::super::refit::write_text(fit, out)?;
    }
    Ok(())
}
