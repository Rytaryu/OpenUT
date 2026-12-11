//! CLI input and output for the bundle facing report.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use openut_bundle::facing::{
    DirectionBin, FacingAnalyzer, FacingBin, FacingConfig, FacingError, FacingLoss, FacingNight,
    InputRange, SteamVr, merge_inputs,
};
use openut_bundle::join::JoinConfig;
use openut_bundle::loss::LossConfig;
use openut_bundle::{Date, TimeBase, TimeConfig, TimeParser, Timestamp};
use openut_core::time::{LogTime, UtcOffset};
use serde_json::{Value, json};

use super::{
    Clock, Format, Options, bundle_config_table, columns, orient_config_error, parse, parse_date,
    parse_orient_table, read_error, read_settings, source, today,
};

const USAGE: &str = "openut bundle facing --tracker NAME INPUT[,from=TIME][,to=TIME][,date=YYYY-MM-DD][,steamvr=YAW:Y:SCALE]... [--one-boot] [--columns TOML] [--config TOML] [--date YYYY-MM-DD] [--clock-offset-s SECONDS] [--utc-offset +HH:MM] [--format json|text]";

struct Input {
    path: PathBuf,
    range: InputRange,
    date: Option<Date>,
    steamvr: Option<SteamVr>,
}

struct FacingOptions {
    tracker: String,
    inputs: Vec<Input>,
    common: Options,
}

fn usage() -> String {
    USAGE.to_owned()
}

fn parse_facing(mut args: impl Iterator<Item = OsString>) -> Result<Option<FacingOptions>, String> {
    let mut raw_inputs = Vec::new();
    let mut common = Vec::new();
    let mut tracker = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help" | "-h")
                if raw_inputs.is_empty() && common.is_empty() && tracker.is_none() =>
            {
                return if args.next().is_none() {
                    Ok(None)
                } else {
                    Err(usage())
                };
            }
            Some("--") => {
                raw_inputs.extend(args);
                break;
            }
            Some("--tracker") if tracker.is_none() => {
                tracker = Some(
                    args.next()
                        .and_then(|arg| arg.into_string().ok())
                        .filter(|name| {
                            (1..=16).contains(&name.len())
                                && name.bytes().all(|byte| {
                                    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
                                })
                        })
                        .ok_or_else(usage)?,
                );
            }
            Some("--one-boot") => common.push(arg),
            Some(
                "--columns" | "--config" | "--date" | "--clock-offset-s" | "--utc-offset"
                | "--format",
            ) => {
                common.extend([arg, args.next().ok_or_else(usage)?]);
            }
            Some(flag) if flag.starts_with('-') => return Err(usage()),
            _ => raw_inputs.push(arg),
        }
    }

    let tracker = tracker.ok_or_else(usage)?;
    let first = raw_inputs.first().ok_or_else(usage)?;
    let common = parse(
        std::iter::once(OsString::from("losses"))
            .chain(common)
            .chain([OsString::from("--"), first.to_owned()]),
    )
    .map_err(|_| usage())?
    .ok_or_else(usage)?;
    let inputs = raw_inputs
        .into_iter()
        .map(|input| parse_input(input, common.utc_minutes))
        .collect::<Result<Vec<_>, _>>()?;
    if inputs.iter().any(|input| input.steamvr.is_some())
        && inputs.iter().any(|input| input.steamvr.is_none())
    {
        return Err("steamvr を使う場合は、すべての入力に steamvr を指定してください。".to_owned());
    }
    Ok(Some(FacingOptions {
        tracker,
        inputs,
        common,
    }))
}

fn parse_input(raw: OsString, utc_minutes: i16) -> Result<Input, String> {
    let mut input = Input {
        path: PathBuf::from(raw.as_os_str()),
        range: InputRange::default(),
        date: None,
        steamvr: None,
    };
    if let Some(text) = raw.to_str()
        && let Some(index) = [",from=", ",to=", ",date=", ",steamvr="]
            .into_iter()
            .filter_map(|key| text.find(key))
            .min()
    {
        input.path = PathBuf::from(&text[..index]);
        let mut seen = BTreeSet::new();
        for option in text[index + 1..].split(',') {
            let (key, value) = option.split_once('=').ok_or_else(usage)?;
            if !seen.insert(key) {
                return Err(usage());
            }
            match key {
                "from" => input.range.from = Some(parse_time(value, utc_minutes)?),
                "to" => input.range.to = Some(parse_time(value, utc_minutes)?),
                "date" => input.date = Some(parse_date(value).ok_or_else(usage)?),
                "steamvr" => input.steamvr = Some(parse_steamvr(value)?),
                _ => return Err(usage()),
            }
        }
    }
    if input.path.as_os_str().is_empty()
        || input
            .range
            .from
            .zip(input.range.to)
            .is_some_and(|(from, to)| from >= to)
    {
        return Err(usage());
    }
    Ok(input)
}

fn parse_time(value: &str, utc_minutes: i16) -> Result<i64, String> {
    let (date, clock) = value.split_once('T').ok_or_else(usage)?;
    let date = parse_date(date).ok_or_else(usage)?;
    let mut parser = TimeParser::new(TimeConfig {
        date,
        utc_offset_minutes: utc_minutes,
    });
    let time = parser
        .parse(&format!("{date} {clock}"))
        .map_err(|_| usage())?;
    if time.base != TimeBase::Absolute {
        return Err(usage());
    }
    Ok(time.micros)
}

fn parse_steamvr(value: &str) -> Result<SteamVr, String> {
    let numbers = value
        .splitn(4, ':')
        .map(str::parse::<f64>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| usage())?;
    let [yaw_deg, y_m, scale] = numbers.as_slice() else {
        return Err(usage());
    };
    if !numbers.iter().all(|number| number.is_finite()) || *scale <= 0.0 {
        return Err(usage());
    }
    Ok(SteamVr {
        yaw_deg: *yaw_deg,
        y_m: *y_m,
        scale: *scale,
    })
}

pub(super) fn parse_config_table(table: &toml::Table) -> Result<FacingConfig, String> {
    let mut config = FacingConfig::default();
    for (key, value) in table {
        let number = || {
            value
                .as_float()
                .or_else(|| value.as_integer().map(|n| n as f64))
                .filter(|n| n.is_finite())
                .ok_or_else(orient_config_error)
        };
        match key.as_str() {
            "camera_axis" => {
                config.camera_axis = value
                    .as_str()
                    .and_then(|axis| axis.parse().ok())
                    .ok_or_else(orient_config_error)?;
            }
            "euler" => {
                config.euler = value
                    .as_str()
                    .and_then(|euler| euler.parse().ok())
                    .ok_or_else(orient_config_error)?;
            }
            "heading_deg" => config.heading_deg = number()?,
            "elev_deg" => config.elev_deg = number()?,
            "height_m" => config.height_m = number()?,
            "max_dt_s" => config.max_dt_s = number()?,
            "min_bin_s" => config.min_bin_s = number()?,
            "pre_s" => config.pre_s = number()?,
            "held_s" => config.held_s = number()?,
            "stable_deg" => config.stable_deg = number()?,
            "min_samples" => {
                config.min_samples = value
                    .as_integer()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(orient_config_error)?;
            }
            "min_loss_s" => config.min_loss_s = number()?,
            _ => return Err(orient_config_error()),
        }
    }
    config.validate().map_err(|_| orient_config_error())?;
    Ok(config)
}

fn config(path: Option<&Path>) -> Result<(FacingConfig, LossConfig, JoinConfig), String> {
    let mut table = match path {
        Some(path) => read_settings(path)?,
        None => toml::Table::new(),
    };
    let facing = match table.remove("facing") {
        Some(value) => parse_config_table(value.as_table().ok_or_else(orient_config_error)?)?,
        None => FacingConfig::default(),
    };
    if let Some(value) = table.remove("orient") {
        parse_orient_table(value.as_table().ok_or_else(orient_config_error)?)?;
    }
    if table.is_empty() {
        return Ok((facing, LossConfig::default(), JoinConfig::default()));
    }
    let (loss, join, _) = bundle_config_table(table)?;
    Ok((facing, loss, join))
}

pub(super) fn run(
    args: impl Iterator<Item = OsString>,
    out: &mut impl Write,
) -> Result<(), String> {
    let Some(options) = parse_facing(args)? else {
        return writeln!(out, "{USAGE}").map_err(read_error);
    };
    let common = options.common;
    let (config, loss, mut join) = config(common.config.as_deref())?;
    join.one_boot = common.one_boot;
    let columns = columns(common.columns.as_deref())?;
    let frame = if options.inputs.iter().any(|input| input.steamvr.is_some()) {
        "steamvr"
    } else {
        "map"
    };
    let mut reports = Vec::new();
    let mut inputs = Vec::new();
    for input in options.inputs {
        let date = match input.date.or(common.date) {
            Some(date) => date,
            None => today()?,
        };
        let time = TimeConfig {
            date,
            utc_offset_minutes: common.utc_minutes,
        };
        let mut source = source(&input.path, columns.clone(), time, join)?;
        source.require_rotation = true;
        let mut analyzer = FacingAnalyzer::new(
            config,
            loss.clone(),
            input.range,
            common.offset_us,
            common.utc_minutes,
            input.steamvr,
        )
        .map_err(facing_error)?;
        let mut failed = None;
        let joined = source.read(|row| {
            if failed.is_none() {
                failed = analyzer.push(row).err();
            }
        })?;
        if let Some(error) = failed {
            return Err(facing_error(error));
        }
        let report = analyzer.finish();
        let clock = |at| timestamp(at, common.utc_minutes);
        inputs.push(json!({
            "rows": joined.input.rows,
            "unparsed": joined.input.unparsed,
            "no_rotation": report.no_rotation,
            "inlier_unusable": report.inlier_unusable,
            "sessions": joined.input.sessions,
            "first": report.first.map(clock),
            "last": report.last.map(clock),
            "steamvr": input.steamvr.map(|frame| json!({
                "yaw_deg": frame.yaw_deg,
                "y_m": frame.y_m,
                "scale": frame.scale,
            })),
        }));
        reports.push(report);
    }
    let nights = merge_inputs(config, reports).map_err(facing_error)?;
    match common.format {
        Format::Json => {
            let report = json!({
                "schema": 1,
                "tool": concat!("openut ", env!("CARGO_PKG_VERSION")),
                "tracker": options.tracker,
                "source": "bundle",
                "reference": {
                    "frame": frame,
                    "euler": config.euler.to_string(),
                    "euler_verified": false,
                    "camera_axis": config.camera_axis.to_string(),
                },
                "config": {
                    "facing.heading_deg": config.heading_deg,
                    "facing.elev_deg": config.elev_deg,
                    "facing.height_m": config.height_m,
                    "facing.max_dt_s": config.max_dt_s,
                    "facing.min_bin_s": config.min_bin_s,
                    "facing.pre_s": config.pre_s,
                    "facing.held_s": config.held_s,
                    "facing.stable_deg": config.stable_deg,
                    "facing.min_samples": config.min_samples,
                    "facing.min_loss_s": config.min_loss_s,
                },
                "inputs": inputs,
                "nights": nights.iter().map(|night| night_json(night, common.utc_minutes)).collect::<Vec<_>>(),
            });
            serde_json::to_writer_pretty(&mut *out, &report)
                .map_err(|_| "向きの集計を出力できませんでした。".to_owned())?;
            writeln!(out).map_err(read_error)
        }
        Format::Text => text(
            out,
            &options.tracker,
            frame,
            config,
            &nights,
            common.utc_minutes,
        )
        .map_err(read_error),
    }
}

fn facing_error(error: FacingError) -> String {
    match error {
        FacingError::InvalidConfig => "向きの集計の設定に不正な値があります。",
        FacingError::InvalidRange => "入力の集計範囲を確認してください。",
        FacingError::InvalidTime => "束の集計には日付を含む絶対時刻が必要です。",
        FacingError::OutOfOrder => "束の入力を時刻順に読めませんでした。",
        FacingError::OverlappingInputs => "入力の集計範囲が重複しています。",
    }
    .to_owned()
}

fn one_decimal(value: f64) -> f64 {
    let value = (value * 10.0).round() / 10.0;
    if value == 0.0 { 0.0 } else { value }
}

fn timestamp(at: i64, utc_minutes: i16) -> String {
    Clock {
        offset_us: 0,
        utc_minutes,
    }
    .text(Timestamp {
        micros: at,
        base: TimeBase::Absolute,
    })
}

fn night_date(at: i64, utc_minutes: i16) -> String {
    LogTime(at.div_euclid(1000))
        .to_local(UtcOffset(utc_minutes))
        .0
        .to_string()
}

fn direction_json(direction: DirectionBin) -> Value {
    json!({"heading": direction.heading, "elev": direction.elev})
}

fn bin_json(bin: &FacingBin) -> Value {
    json!({
        "heading": bin.direction.heading,
        "elev": bin.direction.elev,
        "height_m": bin.height_m,
        "tracking_s": one_decimal(bin.tracking_s),
        "rows": bin.rows,
        "inlier_median": bin.inlier_median.map(one_decimal),
        "inlier_p10": bin.inlier_p10,
    })
}

fn loss_json(loss: &FacingLoss, utc_minutes: i16) -> Value {
    json!({
        "id": loss.id,
        "start": timestamp(loss.start, utc_minutes),
        "duration_s": one_decimal(loss.duration_s),
        "unfinished": loss.unfinished,
        "kind": loss.kind.as_str(),
        "counted": loss.counted,
        "pre": loss.pre.map(direction_json),
        "held": loss.held.map(direction_json),
        "dir_from": loss.dir_from,
        "height_m": loss.height_m,
        "turn_deg": loss.turn_deg.map(one_decimal),
        "group": null,
        "reloc": null,
    })
}

fn night_json(night: &FacingNight, utc_minutes: i16) -> Value {
    json!({
        "night": night_date(night.start, utc_minutes),
        "tracking_s": one_decimal(night.tracking_s),
        "binned_s": one_decimal(night.binned_s),
        "bins": night.bins.iter().map(bin_json).collect::<Vec<_>>(),
        "losses": night.losses.iter().map(|loss| loss_json(loss, utc_minutes)).collect::<Vec<_>>(),
    })
}

fn direction_text(direction: DirectionBin, config: FacingConfig) -> String {
    let heading_end = (direction.heading + config.heading_deg).min(360.0);
    let elev_end = (direction.elev + config.elev_deg).min(90.0);
    format!(
        "水平 {}〜{}° 上下 {}〜{}°",
        direction.heading, heading_end, direction.elev, elev_end
    )
}

fn text(
    out: &mut impl Write,
    tracker: &str,
    frame: &str,
    config: FacingConfig,
    nights: &[FacingNight],
    utc_minutes: i16,
) -> io::Result<()> {
    writeln!(
        out,
        "{tracker} 基準 {frame} 向きの読み方 {}（未確認）",
        config.euler
    )?;
    for night in nights {
        writeln!(
            out,
            "{} 追跡 {:.1} 秒（区画に集計 {:.1} 秒）",
            night_date(night.start, utc_minutes),
            night.tracking_s,
            night.binned_s
        )?;
        for bin in &night.bins {
            let median = bin
                .inlier_median
                .map_or_else(|| "—".to_owned(), |value| format!("{value:.1}"));
            let p10 = bin
                .inlier_p10
                .map_or_else(|| "—".to_owned(), |value| value.to_string());
            writeln!(
                out,
                "  {} 高さ {}〜{} m 追跡 {:.1} 秒 一致点の中央値 {median} / 10%点 {p10}",
                direction_text(bin.direction, config),
                bin.height_m,
                bin.height_m + config.height_m,
                bin.tracking_s
            )?;
        }
        for loss in &night.losses {
            let describe = |direction: Option<DirectionBin>| {
                direction.map_or_else(|| "—".to_owned(), |bin| direction_text(bin, config))
            };
            let result = if loss.counted {
                "集計対象"
            } else {
                "集計対象外"
            };
            writeln!(
                out,
                "  喪失 {} {:.1} 秒 {} {result} 直前 {} / 喪失中 {}",
                timestamp(loss.start, utc_minutes),
                loss.duration_s,
                loss.kind.as_str(),
                describe(loss.pre),
                describe(loss.held)
            )?;
        }
    }
    Ok(())
}
