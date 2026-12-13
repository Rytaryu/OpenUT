//! CLI input and output for the bundle facing report.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use openut_bundle::facing::{
    DirectionBin, DongleFacingAnalyzer, DonglePose, FacingAnalyzer, FacingBin, FacingConfig,
    FacingError, FacingInput, FacingLoss, FacingLossBin, FacingMap, FacingMapEvent, FacingNight,
    FacingRepeat, FacingSummary, FacingTopBin, InputRange, SteamVr, summarize,
};
use openut_bundle::join::JoinConfig;
use openut_bundle::loss::LossConfig;
use openut_bundle::{Date, MapAliases, MapSession, TimeBase, TimeConfig, TimeParser, Timestamp};
use openut_core::time::{LogTime, UtcOffset};
use openut_dongle::projection::{RecordingDecoder, ReportProjection};
use openut_dongle::record::{OmittedReason, Record, RecordReader, TrackerLabel};
use serde::Serialize;
use serde_json::{Value, json};

use super::{
    Clock, Format, Options, bundle_config_table, columns, night_maps, orient_config_error, parse,
    parse_date, parse_orient_table, read_error, read_settings, recording_error, source, today,
    wall_micros,
};

const USAGE: &str = "openut bundle facing --tracker NAME [--dongle] INPUT[,from=TIME][,to=TIME][,date=YYYY-MM-DD][,steamvr=YAW:Y:SCALE][,clock=local|utc][,sys_log=FOLDER|none]... [--one-boot] [--columns TOML] [--config TOML] [--date YYYY-MM-DD] [--clock-offset-s SECONDS] [--utc-offset +HH:MM] [--format json|text]";

#[derive(Clone, Copy, Default)]
enum BundleClock {
    #[default]
    Local,
    Utc,
}

impl BundleClock {
    fn name(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Utc => "utc",
        }
    }
}

enum SysLog {
    None,
    Directory(PathBuf),
}

struct Input {
    path: PathBuf,
    range: InputRange,
    date: Option<Date>,
    steamvr: Option<SteamVr>,
    clock: BundleClock,
    clock_explicit: bool,
    sys_log: Option<SysLog>,
}

struct FacingOptions {
    tracker: String,
    dongle: bool,
    inputs: Vec<Input>,
    common: Options,
}

#[derive(Serialize)]
struct FacingJson<'a> {
    #[serde(flatten)]
    fields: Value,
    nights: Vec<NightJson<'a>>,
}

#[derive(Serialize)]
struct NightJson<'a> {
    #[serde(flatten)]
    fields: Value,
    maps: Vec<MapJson<'a>>,
}

// Serialize i128 counts directly: routing through Value limits negative integers
// to i64, while the writer preserves the full signed difference of two u64 values.
#[derive(Serialize)]
struct MapJson<'a> {
    map: Option<&'a str>,
    map_created: Option<&'a str>,
    kf_loaded: Option<u64>,
    kf_saved: Option<u64>,
    kf_change: Option<i128>,
    mp_loaded: Option<u64>,
    mp_saved: Option<u64>,
}

fn usage() -> String {
    USAGE.to_owned()
}

fn parse_facing(mut args: impl Iterator<Item = OsString>) -> Result<Option<FacingOptions>, String> {
    let mut raw_inputs = Vec::new();
    let mut common = Vec::new();
    let mut tracker = None;
    let mut dongle = false;
    let mut utc_explicit = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help" | "-h")
                if raw_inputs.is_empty() && common.is_empty() && tracker.is_none() && !dongle =>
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
            Some("--dongle") if !dongle => dongle = true,
            Some("--one-boot") => common.push(arg),
            Some(
                "--columns" | "--config" | "--date" | "--clock-offset-s" | "--utc-offset"
                | "--format",
            ) => {
                utc_explicit |= arg == "--utc-offset";
                common.extend([arg, args.next().ok_or_else(usage)?]);
            }
            Some(flag) if flag.starts_with('-') => return Err(usage()),
            _ => raw_inputs.push(arg),
        }
    }

    let tracker = tracker.ok_or_else(usage)?;
    if dongle && !(tracker.len() == 1 && tracker.as_bytes()[0].is_ascii_uppercase()) {
        return Err(usage());
    }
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
    if (dongle
        && inputs
            .iter()
            .any(|input| input.clock_explicit || input.sys_log.is_some()))
        || (!utc_explicit
            && inputs
                .iter()
                .any(|input| matches!(input.clock, BundleClock::Utc)))
    {
        return Err(usage());
    }
    if inputs.iter().any(|input| input.steamvr.is_some())
        && inputs.iter().any(|input| input.steamvr.is_none())
    {
        return Err("steamvr を使う場合は、すべての入力に steamvr を指定してください。".to_owned());
    }
    Ok(Some(FacingOptions {
        tracker,
        dongle,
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
        clock: BundleClock::Local,
        clock_explicit: false,
        sys_log: None,
    };
    if let Some(text) = raw.to_str()
        && let Some(index) = [
            ",from=",
            ",to=",
            ",date=",
            ",steamvr=",
            ",clock=",
            ",sys_log=",
        ]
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
                "clock" => {
                    input.clock_explicit = true;
                    input.clock = match value {
                        "local" => BundleClock::Local,
                        "utc" => BundleClock::Utc,
                        _ => return Err(usage()),
                    };
                }
                "sys_log" => {
                    input.sys_log = Some(match value {
                        "none" => SysLog::None,
                        "" => return Err(usage()),
                        path => SysLog::Directory(PathBuf::from(path)),
                    });
                }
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
            "reloc_pre_s" => config.reloc_pre_s = number()?,
            "held_s" => config.held_s = number()?,
            "stable_deg" => config.stable_deg = number()?,
            "min_samples" => {
                config.min_samples = value
                    .as_integer()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(orient_config_error)?;
            }
            "min_loss_s" => config.min_loss_s = number()?,
            "long_loss_s" => config.long_loss_s = number()?,
            "near_deg" => config.near_deg = number()?,
            "top_bins" => {
                config.top_bins = value
                    .as_integer()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(orient_config_error)?;
            }
            "dongle_gap_s" => config.dongle_gap_s = number()?,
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
    let common = &options.common;
    let (config, loss, mut join) = config(common.config.as_deref())?;
    if options.dongle {
        return dongle(out, &options, config);
    }
    join.one_boot = common.one_boot;
    let columns = columns(common.columns.as_deref())?;
    let mut analyzed = Vec::new();
    for input in &options.inputs {
        // A recording can otherwise look like an empty, unparsed CSV. Check
        // the existing recording header so mixed sources cannot pass silently.
        if openut_dongle::record::session::open_recording(&input.path)
            .ok()
            .is_some_and(|reader| RecordReader::new(reader).is_ok())
        {
            return Err(usage());
        }
        let date = match input.date.or(common.date) {
            Some(date) => date,
            None => today()?,
        };
        let time = TimeConfig {
            date,
            utc_offset_minutes: match input.clock {
                BundleClock::Local => common.utc_minutes,
                BundleClock::Utc => 0,
            },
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
        let mut report = analyzer.finish();
        let sys_log = read_sys_log(input, &source, &mut report, config, common.offset_us)?;
        let clock = |at| timestamp(at, common.utc_minutes);
        let metadata = json!({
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
            "clock": input.clock.name(),
            "sys_log": sys_log,
        });
        analyzed.push((report, source, input.range, metadata));
    }
    // Read maps in chronological input order so aliases and the whole report
    // remain stable when the same inputs are passed in a different order.
    analyzed.sort_by(|a, b| {
        (a.0.first, a.0.last)
            .cmp(&(b.0.first, b.0.last))
            .then_with(|| a.1.paths.cmp(&b.1.paths))
    });
    let mut aliases = MapAliases::new();
    let mut reports = Vec::new();
    let mut inputs = Vec::new();
    for (mut report, source, range, metadata) in analyzed {
        let events = night_maps(&source, 0, &mut aliases)?
            .into_iter()
            .map(|record| map_event(record, source.time, common.offset_us, common.utc_minutes))
            .collect::<Result<Vec<_>, _>>()?;
        report
            .add_maps(events, range, common.utc_minutes)
            .map_err(facing_error)?;
        reports.push(report);
        inputs.push(metadata);
    }
    let summary = summarize(config, reports).map_err(facing_error)?;
    output(out, &options, config, &summary, inputs)
}

fn dongle(
    out: &mut impl Write,
    options: &FacingOptions,
    config: FacingConfig,
) -> Result<(), String> {
    let common = &options.common;
    // The parser permits a single A-Z label in recording mode.
    let label = TrackerLabel(char::from(options.tracker.as_bytes()[0]));
    let mut analyzed = Vec::new();
    for input in &options.inputs {
        // Raw recordings, exports, gzip and session folders use the same
        // streaming reader and public projections as bundle align.
        let mut reader = RecordReader::new(
            openut_dongle::record::session::open_recording(&input.path)
                .map_err(|_| recording_error())?,
        )
        .map_err(|_| recording_error())?;
        let mut decoder = RecordingDecoder::new(reader.header().anonymized);
        let mut analyzer =
            DongleFacingAnalyzer::new(config, input.range, common.utc_minutes, input.steamvr)
                .map_err(facing_error)?;
        let mut rows = 0_u64;
        while let Some(record) = reader.read_record().map_err(|_| recording_error())? {
            let pose = match record {
                Record::Input(report) => {
                    // Alias assignment includes every input, even malformed
                    // headers and text, before selecting the requested tracker.
                    match decoder.decode(&report.bytes) {
                        ReportProjection::Pose(pose) if pose.tracker == Some(label) => {
                            Some(DonglePose {
                                at: wall_micros(report.wall_ms)?,
                                position: pose.position_m,
                                // The typed projection already converts wire
                                // x,y,z,w components to w,x,y,z.
                                rotation_wxyz: pose
                                    .rotation_wxyz
                                    .filter(|_| !pose.failures.rotation),
                                state: pose.tracking_status,
                            })
                        }
                        _ => None,
                    }
                }
                Record::Omitted {
                    wall_ms,
                    report_type: 0x28,
                    tracker: Some(tracker),
                    reason: OmittedReason::CheckFailed,
                    ..
                } if tracker == label => Some(DonglePose {
                    at: wall_micros(wall_ms)?,
                    position: None,
                    rotation_wxyz: None,
                    state: None,
                }),
                _ => None,
            };
            if let Some(pose) = pose {
                rows = rows.saturating_add(1);
                analyzer.push(pose).map_err(facing_error)?;
            }
        }
        let report = analyzer.finish();
        let clock = |at| timestamp(at, common.utc_minutes);
        let metadata = json!({
            "rows": rows,
            "unparsed": reader.stats().malformed,
            "no_rotation": report.no_rotation,
            "inlier_unusable": report.inlier_unusable,
            "sessions": 1,
            "first": report.first.map(clock),
            "last": report.last.map(clock),
            "steamvr": input.steamvr.map(|frame| json!({
                "yaw_deg": frame.yaw_deg,
                "y_m": frame.y_m,
                "scale": frame.scale,
            })),
        });
        analyzed.push((report, metadata, &input.path));
    }
    analyzed.sort_by(|a, b| {
        (a.0.first, a.0.last)
            .cmp(&(b.0.first, b.0.last))
            .then_with(|| a.2.cmp(b.2))
    });
    let (reports, inputs) = analyzed
        .into_iter()
        .map(|(report, metadata, _)| (report, metadata))
        .unzip();
    let summary = summarize(config, reports).map_err(facing_error)?;
    output(out, options, config, &summary, inputs)
}

fn output(
    out: &mut impl Write,
    options: &FacingOptions,
    config: FacingConfig,
    summary: &FacingSummary,
    inputs: Vec<Value>,
) -> Result<(), String> {
    let common = &options.common;
    let frame = if options.inputs.iter().any(|input| input.steamvr.is_some()) {
        "steamvr"
    } else {
        "map"
    };
    match common.format {
        Format::Json => {
            let mut fields = json!({
                "schema": 1,
                "tool": concat!("openut ", env!("CARGO_PKG_VERSION")),
                "tracker": options.tracker,
                "source": if options.dongle { "dongle" } else { "bundle" },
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
                    "facing.reloc_pre_s": config.reloc_pre_s,
                    "facing.held_s": config.held_s,
                    "facing.stable_deg": config.stable_deg,
                    "facing.min_samples": config.min_samples,
                    "facing.min_loss_s": config.min_loss_s,
                    "facing.long_loss_s": config.long_loss_s,
                    "facing.near_deg": config.near_deg,
                    "facing.top_bins": config.top_bins,
                },
                "inputs": inputs,
                "loss_bins": summary.loss_bins.iter().map(loss_bin_json).collect::<Vec<_>>(),
                "repeats": summary.repeats.iter().map(|repeat| repeat_json(repeat, common.utc_minutes)).collect::<Vec<_>>(),
                "top_bins": summary.top_bins.iter().map(|bin| top_bin_json(bin, common.utc_minutes)).collect::<Vec<_>>(),
            });
            if options.dongle {
                fields["config"]["facing.dongle_gap_s"] = json!(config.dongle_gap_s);
            }
            let report = FacingJson {
                fields,
                nights: summary
                    .nights
                    .iter()
                    .map(|night| night_json(night, common.utc_minutes))
                    .collect(),
            };
            serde_json::to_writer_pretty(&mut *out, &report)
                .map_err(|_| "向きの集計を出力できませんでした。".to_owned())?;
            writeln!(out).map_err(read_error)
        }
        Format::Text => text(
            out,
            &options.tracker,
            frame,
            config,
            summary,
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

fn read_sys_log(
    input: &Input,
    source: &super::Source,
    report: &mut FacingInput,
    config: FacingConfig,
    offset_us: i64,
) -> Result<Value, String> {
    let directory = match &input.sys_log {
        Some(SysLog::None) => return Ok(Value::Null),
        Some(SysLog::Directory(path)) => path.clone(),
        None if input.path.is_file() => return Ok(Value::Null),
        None => {
            if input.path.join("tracking_log").is_dir()
                || input.path.join("tracking_log_backup").is_dir()
            {
                input.path.join("sys_log")
            } else {
                input
                    .path
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .join("sys_log")
            }
        }
    };
    match fs::metadata(&directory) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(json!({"found": false, "files": 0, "lines": 0,
                "unparsed": 0, "assigned": 0, "outside": 0}));
        }
        Err(error) => return Err(read_error(error)),
        Ok(metadata) if !metadata.is_dir() => {
            return Err(read_error(io::ErrorKind::NotADirectory.into()));
        }
        Ok(_) => {}
    }
    let files = sys_log_files(&directory)?;
    let mut analyzer = report.relocation(source.time, offset_us, config.reloc_pre_s);
    let mut bytes = [0; super::CHUNK_BYTES];
    for path in &files {
        let mut file = File::open(path).map_err(read_error)?;
        loop {
            let count = file.read(&mut bytes).map_err(read_error)?;
            if count == 0 {
                break;
            }
            analyzer.push(&bytes[..count]);
        }
        analyzer.finish_file();
    }
    let (stats, values) = analyzer.finish();
    report.add_relocation(&values);
    Ok(json!({
        "found": true,
        "files": files.len(),
        "lines": stats.lines,
        "unparsed": stats.unparsed,
        "assigned": stats.assigned,
        "outside": stats.outside,
    }))
}

fn sys_log_files(directory: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    for folder in [
        directory.join("previous"),
        directory.join("current"),
        directory.to_path_buf(),
    ] {
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(read_error(error)),
        };
        let mut group = Vec::new();
        for entry in entries {
            let entry = entry.map_err(read_error)?;
            if !entry.file_type().map_err(read_error)?.is_file() {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let suffix = if name == "log.txt" {
                ""
            } else if let Some(number) = name.strip_prefix("log.txt.")
                && !number.is_empty()
                && number.bytes().all(|byte| byte.is_ascii_digit())
            {
                number
            } else {
                continue;
            };
            // Compare normalized decimal strings instead of overflowing an integer.
            let number = suffix.trim_start_matches('0');
            group.push((
                name != "log.txt",
                number.len(),
                number.to_owned(),
                name.to_owned(),
                entry.path(),
            ));
        }
        group.sort_by(|a, b| {
            (b.0, b.1, &b.2)
                .cmp(&(a.0, a.1, &a.2))
                .then_with(|| a.3.cmp(&b.3))
        });
        files.extend(group.into_iter().map(|entry| entry.4));
    }
    Ok(files)
}

fn map_event(
    record: MapSession,
    time: TimeConfig,
    offset_us: i64,
    utc_minutes: i16,
) -> Result<FacingMapEvent, String> {
    let loaded_at = record
        .loaded
        .as_ref()
        .and_then(|loaded| loaded.at.as_deref())
        .map(|text| {
            TimeParser::new(time)
                .parse(text)
                .ok()
                .filter(|at| at.base == TimeBase::Absolute)
                .and_then(|at| at.micros.checked_add(offset_us))
                .ok_or_else(|| facing_error(FacingError::InvalidTime))
        })
        .transpose()?;
    let map_created = record
        .map_created
        .as_deref()
        .and_then(|text| TimeParser::new(time).parse(text).ok())
        .filter(|at| at.base == TimeBase::Absolute)
        .and_then(|at| at.micros.checked_add(offset_us))
        .map(|at| timestamp(at, utc_minutes));
    Ok(FacingMapEvent {
        loaded_at,
        map: record.map,
        map_created,
        kf_loaded: record.loaded.as_ref().map(|map| map.kf),
        kf_saved: record.saved.as_ref().map(|map| map.kf),
        mp_loaded: record.loaded.as_ref().map(|map| map.mp),
        mp_saved: record.saved.as_ref().map(|map| map.mp),
    })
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
    let mut value = json!({
        "id": loss.id,
        "start": timestamp(loss.start, utc_minutes),
        "duration_s": one_decimal(loss.duration_s),
        "unfinished": loss.unfinished,
        "kind": loss.kind.map(|kind| kind.as_str()),
        "counted": loss.counted,
        "pre": loss.pre.map(direction_json),
        "held": loss.held.map(direction_json),
        "dir_from": loss.dir_from,
        "height_m": loss.height_m,
        "turn_deg": loss.turn_deg.map(one_decimal),
        "group": loss.group,
        "reloc": loss.reloc.as_ref().map(|reloc| json!({
            "lines": reloc.lines,
            "inlier_max": reloc.inlier_max,
            "inlier_median": reloc.inlier_median.map(one_decimal),
            "keyframes": reloc.keyframes,
            "by_type": reloc.by_type.iter().map(|kind| json!({
                "type": kind.kind,
                "lines": kind.lines,
            })).collect::<Vec<_>>(),
        })),
    });
    if let Some(ended) = loss.ended {
        value["ended"] = json!(ended.as_str());
    }
    value
}

fn night_json(night: &FacingNight, utc_minutes: i16) -> NightJson<'_> {
    let fields = json!({
        "night": night_date(night.start, utc_minutes),
        "tracking_s": one_decimal(night.tracking_s),
        "binned_s": one_decimal(night.binned_s),
        "bins": night.bins.iter().map(bin_json).collect::<Vec<_>>(),
        "losses": night.losses.iter().map(|loss| loss_json(loss, utc_minutes)).collect::<Vec<_>>(),
    });
    NightJson {
        fields,
        maps: night.maps.iter().map(map_json).collect(),
    }
}

fn map_json(map: &FacingMap) -> MapJson<'_> {
    MapJson {
        map: map.map.as_deref(),
        map_created: map.map_created.as_deref(),
        kf_loaded: map.kf_loaded,
        kf_saved: map.kf_saved,
        kf_change: map.kf_change,
        mp_loaded: map.mp_loaded,
        mp_saved: map.mp_saved,
    }
}

fn loss_bin_json(bin: &FacingLossBin) -> Value {
    json!({
        "heading": bin.direction.heading,
        "elev": bin.direction.elev,
        "height_m": bin.height_m,
        "losses": bin.losses,
        "lost_s": one_decimal(bin.lost_s),
        "longest_s": one_decimal(bin.longest_s),
        "long_losses": bin.long_losses,
        "nights": bin.nights,
    })
}

fn repeat_json(repeat: &FacingRepeat, utc_minutes: i16) -> Value {
    json!({
        "id": repeat.id,
        "count": repeat.count,
        "lost_s": one_decimal(repeat.lost_s),
        "longest_s": one_decimal(repeat.longest_s),
        "spread_deg": one_decimal(repeat.spread_deg),
        "bins": repeat.bins.iter().map(|bin| json!({
            "heading": bin.direction.heading,
            "elev": bin.direction.elev,
            "height_m": bin.height_m,
        })).collect::<Vec<_>>(),
        "losses": repeat.losses.iter().map(|loss| json!({
            "night": night_date(loss.night, utc_minutes),
            "id": loss.id,
        })).collect::<Vec<_>>(),
    })
}

fn top_bin_json(bin: &FacingTopBin, utc_minutes: i16) -> Value {
    json!({
        "heading": bin.direction.heading,
        "elev": bin.direction.elev,
        "height_m": bin.height_m,
        "tracking_s": one_decimal(bin.tracking_s),
        "by_night": bin.by_night.iter().map(|night| json!({
            "night": night_date(night.night, utc_minutes),
            "tracking_s": one_decimal(night.tracking_s),
            "inlier_median": night.inlier_median.map(one_decimal),
        })).collect::<Vec<_>>(),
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

fn bin_text(direction: DirectionBin, height: Option<f64>, config: FacingConfig) -> String {
    let height = height.map_or_else(
        || "高さ不明".to_owned(),
        |height| format!("高さ {height}〜{} m", height + config.height_m),
    );
    format!("{} {height}", direction_text(direction, config))
}

fn text(
    out: &mut impl Write,
    tracker: &str,
    frame: &str,
    config: FacingConfig,
    summary: &FacingSummary,
    utc_minutes: i16,
) -> io::Result<()> {
    writeln!(
        out,
        "{tracker} 基準 {frame} 向きの読み方 {}（未確認）",
        config.euler
    )?;
    if frame == "map" {
        writeln!(out, "地図の違う夜の喪失も、同じ向きの組に含めます。")?;
    }
    writeln!(out, "よく使う区画（夜ごとの一致点の中央値 / 追跡時間）")?;
    write!(out, "区画")?;
    for night in &summary.nights {
        write!(out, "\t{}", night_date(night.start, utc_minutes))?;
    }
    writeln!(out)?;
    for bin in &summary.top_bins {
        write!(
            out,
            "{}",
            bin_text(bin.direction, Some(bin.height_m), config)
        )?;
        for night in &bin.by_night {
            let median = night
                .inlier_median
                .map_or_else(|| "—".to_owned(), |value| format!("{value:.1}"));
            write!(out, "\t{median} / {:.1} 秒", night.tracking_s)?;
        }
        writeln!(out)?;
    }
    writeln!(out, "同じ向きの喪失の組")?;
    for repeat in &summary.repeats {
        writeln!(
            out,
            "組 {} {} 回 合計 {:.1} 秒 最長 {:.1} 秒 向きの最大差 {:.1}°",
            repeat.id, repeat.count, repeat.lost_s, repeat.longest_s, repeat.spread_deg,
        )?;
        for member in &repeat.losses {
            if let Some(loss) = summary
                .nights
                .iter()
                .find(|night| night.start == member.night)
                .and_then(|night| night.losses.iter().find(|loss| loss.id == member.id))
            {
                writeln!(
                    out,
                    "  {} 喪失 {} {}",
                    night_date(member.night, utc_minutes),
                    member.id,
                    timestamp(loss.start, utc_minutes),
                )?;
            }
        }
    }
    writeln!(out, "区画ごとの喪失（{:.1} 秒以上）", config.min_loss_s)?;
    for bin in &summary.loss_bins {
        writeln!(
            out,
            "{} {} 回 合計 {:.1} 秒 最長 {:.1} 秒 {:.1} 秒以上 {} 回 {} 夜",
            bin_text(bin.direction, bin.height_m, config),
            bin.losses,
            bin.lost_s,
            bin.longest_s,
            config.long_loss_s,
            bin.long_losses,
            bin.nights,
        )?;
    }
    writeln!(out, "地図")?;
    for night in &summary.nights {
        let date = night_date(night.start, utc_minutes);
        if night.maps.is_empty() {
            writeln!(out, "{date} 記録なし")?;
        }
        for map in &night.maps {
            let number = |value: Option<u64>| {
                value.map_or_else(|| "—".to_owned(), |value| value.to_string())
            };
            writeln!(
                out,
                "{date} {} キーフレーム {} → {}",
                map.map.as_deref().unwrap_or("地図不明"),
                number(map.kf_loaded),
                number(map.kf_saved),
            )?;
        }
    }
    Ok(())
}
