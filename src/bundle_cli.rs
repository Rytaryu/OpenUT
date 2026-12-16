//! Read-only adapters for tracker bundle analysis.

#[path = "bundle_cli/facing.rs"]
mod facing;

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use openut_bundle::align::{
    AlignConfig, AlignSecond, Alignment, BundleSample, ByteCorrelation, ByteSample, ByteSource,
    OmittedSample, PoseSample, RawRange, estimate_offset, public_table, raw_correlate, raw_range,
};
use openut_bundle::join::{FileInfo, JoinConfig, JoinError, JoinReport, JoinedRow, join_files};
use openut_bundle::loss::{
    Kind, LossAnalyzer, LossConfig, LossReport, OtherTrackers, Runaway, RunawayNearest,
    WindowValues,
};
use openut_bundle::night::{
    DaySummary, DayTracker, HubMapInterval, MapState, NightConfig, NightDevice, NightRow,
    TimeInterval, day_rows, night_rows,
};
use openut_bundle::orient::{
    BundleOrientation, CameraAxis, OrientConfig, OrientReport, PoseOrientation, compare,
};
use openut_bundle::slamlog::leading_seconds;
use openut_bundle::tombstone::{FileList, Tombstones, is_record_name};
use openut_bundle::{
    Column, Columns, CsvReader, Date, MapAliases, MapRole, MapSession, SlamParser, TimeBase,
    TimeConfig, TimeParser, Timestamp, Unit,
};
use openut_core::time::{LogTime, UtcOffset};
use openut_dongle::projection::{RecordingDecoder, ReportProjection};
use openut_dongle::record::{OmittedReason, Record, RecordReader, TrackerLabel};
use serde_json::{Value, json};

const LOSSES_USAGE: &str = "openut bundle losses INPUT [--one-boot] [--with INPUT[,offset=SECONDS]]... [--columns TOML] [--config TOML] [--date YYYY-MM-DD] [--clock-offset-s SECONDS] [--utc-offset +HH:MM] [--tombstones FOLDER|none] [--format json|text]";
const MAPS_USAGE: &str =
    "openut bundle maps INPUT [--device-index N] [--date YYYY-MM-DD] [--format json|text]";
const NIGHT_USAGE: &str = "openut bundle night (--night DATE INPUT[,device_index=N]... | --day DATE) --summaries FOLDER [--one-boot] [--columns TOML] [--config TOML] [--date YYYY-MM-DD] [--clock-offset-s SECONDS] [--utc-offset +HH:MM] [--tombstones FOLDER|none]";
const ALIGN_USAGE: &str = "openut bundle align [--raw-correlate|--raw-range] --tracker A RECORDING INPUT [--one-boot] [--columns TOML] [--config TOML] [--date YYYY-MM-DD] [--clock-offset-s SECONDS] [--utc-offset +HH:MM] [--format json|text]";
const ORIENT_USAGE: &str = "openut bundle orient --tracker A RECORDING INPUT [--one-boot] [--columns TOML] [--config TOML] [--date YYYY-MM-DD] [--utc-offset +HH:MM] [--format json|text]";
const ORIENT_HELP: &str = concat!(
    "束の向きの読み方を、同じ夜のドングルの記録と照合します。\n",
    "--tracker は記録の中の A〜Z の名前です。元の記録、共有用の書き出し、セッションのフォルダーを指定できます。\n",
    "--config の [orient] で照合の設定、[facing] の camera_axis でカメラの軸を指定します（既定 -Y）。"
);
pub(super) const USAGE: &str = concat!(
    "openut bundle losses INPUT [--one-boot] [--with INPUT[,offset=SECONDS]]... [--columns TOML] [--config TOML] [--date YYYY-MM-DD] [--clock-offset-s SECONDS] [--utc-offset +HH:MM] [--tombstones FOLDER|none] [--format json|text]\n",
    "openut bundle maps INPUT [--device-index N] [--date YYYY-MM-DD] [--format json|text]\n",
    "openut bundle night (--night DATE INPUT[,device_index=N]... | --day DATE) --summaries FOLDER [--one-boot] [--columns TOML] [--config TOML] [--date YYYY-MM-DD] [--clock-offset-s SECONDS] [--utc-offset +HH:MM] [--tombstones FOLDER|none]\n",
    "openut bundle align [--raw-correlate|--raw-range] --tracker A RECORDING INPUT [--one-boot] [--columns TOML] [--config TOML] [--date YYYY-MM-DD] [--clock-offset-s SECONDS] [--utc-offset +HH:MM] [--format json|text]\n",
    "openut bundle orient --tracker A RECORDING INPUT [--one-boot] [--columns TOML] [--config TOML] [--date YYYY-MM-DD] [--utc-offset +HH:MM] [--format json|text]\n",
    "openut bundle facing --tracker NAME [--dongle] INPUT[,from=TIME][,to=TIME][,date=YYYY-MM-DD][,steamvr=YAW:Y:SCALE]... [--one-boot] [--columns TOML] [--config TOML] [--date YYYY-MM-DD] [--clock-offset-s SECONDS] [--utc-offset +HH:MM] [--format json|text]"
);
const MAX_SETTINGS_BYTES: usize = 128 * 1024;
const CHUNK_BYTES: usize = 8192;

#[derive(Clone, Copy, Default)]
enum Format {
    Json,
    #[default]
    Text,
}

struct OtherInput {
    path: PathBuf,
    offset_us: Option<i64>,
}

struct Options {
    input: PathBuf,
    others: Vec<OtherInput>,
    columns: Option<PathBuf>,
    config: Option<PathBuf>,
    tombstones: Option<PathBuf>,
    date: Option<Date>,
    offset_us: i64,
    utc_minutes: i16,
    one_boot: bool,
    format: Format,
}

fn usage() -> String {
    LOSSES_USAGE.to_owned()
}

fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Option<Options>, String> {
    if args.next().as_deref() != Some(OsStr::new("losses")) {
        return Err(usage());
    }
    let mut input = None;
    let mut others = Vec::new();
    let mut columns = None;
    let mut config = None;
    let mut tombstones = None;
    let mut date = None;
    let mut offset_us = 0;
    let mut utc_minutes = 0;
    let mut one_boot = false;
    let mut format = Format::Text;
    let mut seen = BTreeSet::new();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help" | "-h") if input.is_none() && seen.is_empty() && others.is_empty() => {
                return if args.next().is_none() {
                    Ok(None)
                } else {
                    Err(usage())
                };
            }
            Some("--") => {
                let path = args.next().ok_or_else(usage)?;
                if input.replace(PathBuf::from(path)).is_some() || args.next().is_some() {
                    return Err(usage());
                }
                break;
            }
            Some("--with") => {
                let value = args.next().ok_or_else(usage)?;
                let value = value.to_str().ok_or_else(usage)?;
                let (path, offset_us) = if let Some((path, offset)) = value.rsplit_once(",offset=")
                {
                    (path, Some(seconds_to_micros(offset).ok_or_else(usage)?))
                } else {
                    (value, None)
                };
                if path.is_empty() {
                    return Err(usage());
                }
                others.push(OtherInput {
                    path: path.into(),
                    offset_us,
                });
            }
            Some(
                flag @ ("--columns" | "--config" | "--date" | "--clock-offset-s" | "--utc-offset"
                | "--format" | "--tombstones"),
            ) => {
                if !seen.insert(flag.to_owned()) {
                    return Err(usage());
                }
                let value = args.next().ok_or_else(usage)?;
                match flag {
                    "--columns" => columns = Some(value.into()),
                    "--config" => config = Some(value.into()),
                    "--tombstones" => {
                        if value.is_empty() {
                            return Err(usage());
                        }
                        tombstones = Some(value.into());
                    }
                    "--date" => {
                        date =
                            Some(parse_date(value.to_str().ok_or_else(usage)?).ok_or_else(usage)?)
                    }
                    "--clock-offset-s" => {
                        offset_us = seconds_to_micros(value.to_str().ok_or_else(usage)?)
                            .ok_or_else(usage)?
                    }
                    "--utc-offset" => {
                        utc_minutes =
                            parse_utc(value.to_str().ok_or_else(usage)?).ok_or_else(usage)?
                    }
                    "--format" => {
                        format = match value.to_str() {
                            Some("json") => Format::Json,
                            Some("text") => Format::Text,
                            _ => return Err(usage()),
                        }
                    }
                    _ => unreachable!(),
                }
            }
            Some("--one-boot") if !one_boot => one_boot = true,
            Some(flag) if flag.starts_with('-') => return Err(usage()),
            _ => {
                if input.replace(arg.into()).is_some() {
                    return Err(usage());
                }
            }
        }
    }
    Ok(Some(Options {
        input: input
            .filter(|path| !path.as_os_str().is_empty())
            .ok_or_else(usage)?,
        others,
        columns,
        config,
        tombstones,
        date,
        offset_us,
        utc_minutes,
        one_boot,
        format,
    }))
}

fn seconds_to_micros(text: &str) -> Option<i64> {
    let seconds: f64 = text.parse().ok()?;
    let micros = seconds * 1_000_000.0;
    (micros.is_finite() && micros >= i64::MIN as f64 && micros < i64::MAX as f64)
        .then(|| micros.round() as i64)
}

fn parse_date(text: &str) -> Option<Date> {
    if text.len() != 10
        || text.bytes().enumerate().any(|(index, byte)| {
            if matches!(index, 4 | 7) {
                byte != b'-'
            } else {
                !byte.is_ascii_digit()
            }
        })
    {
        return None;
    }
    let parts: Vec<_> = text.split('-').collect();
    if parts.len() != 3 || parts[0].len() != 4 || parts[1].len() != 2 || parts[2].len() != 2 {
        return None;
    }
    Date::new(
        parts[0].parse().ok()?,
        parts[1].parse().ok()?,
        parts[2].parse().ok()?,
    )
}

fn parse_utc(text: &str) -> Option<i16> {
    let bytes = text.as_bytes();
    if bytes.len() != 6
        || !matches!(bytes[0], b'+' | b'-')
        || bytes[3] != b':'
        || [1, 2, 4, 5]
            .into_iter()
            .any(|index| !bytes[index].is_ascii_digit())
    {
        return None;
    }
    let hours: i16 = text.get(1..3)?.parse().ok()?;
    let minutes: i16 = text.get(4..6)?.parse().ok()?;
    if !(0..=23).contains(&hours) || !(0..=59).contains(&minutes) {
        return None;
    }
    Some((hours * 60 + minutes) * if bytes[0] == b'-' { -1 } else { 1 })
}

fn today() -> Result<Date, String> {
    #[cfg(windows)]
    let output = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Get-Date -Format 'yyyy-MM-dd'",
        ])
        .output();
    #[cfg(not(windows))]
    let output = Command::new("date").arg("+%F").env("LC_ALL", "C").output();
    output
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| {
            std::str::from_utf8(&output.stdout)
                .ok()
                .and_then(|text| parse_date(text.trim()))
        })
        .ok_or_else(|| {
            "今日の日付を取得できませんでした。--date YYYY-MM-DD を指定してください。".to_owned()
        })
}

#[derive(Clone)]
struct Source {
    paths: Vec<PathBuf>,
    files: Vec<FileInfo>,
    columns: Columns,
    time: TimeConfig,
    join: JoinConfig,
    tombstones: Tombstones,
    require_rotation: bool,
}

fn source(
    path: &Path,
    columns: Columns,
    time: TimeConfig,
    join: JoinConfig,
) -> Result<Source, String> {
    let metadata = fs::metadata(path).map_err(read_error)?;
    let mut groups = Vec::new();
    if metadata.is_file() {
        groups.push(vec![path.to_owned()]);
    } else if metadata.is_dir() {
        let current = path.join("tracking_log");
        let backup = path.join("tracking_log_backup");
        if current.is_dir() || backup.is_dir() {
            for directory in [backup, current] {
                if directory.is_dir() {
                    groups.push(debug_files(&directory)?);
                }
            }
        } else {
            groups.push(debug_files(path)?);
        }
    } else {
        return Err("入力はフォルダーか通常のファイルで指定してください。".to_owned());
    }
    let mut paths = Vec::new();
    let mut files = Vec::new();
    for (folder, group) in groups.into_iter().enumerate() {
        for path in group {
            files.push(FileInfo {
                folder: u32::try_from(folder).map_err(|_| usage())?,
            });
            paths.push(path);
        }
    }
    if paths.is_empty() {
        return Err("読み取れる debug CSV がありません。".to_owned());
    }
    Ok(Source {
        paths,
        files,
        columns,
        time,
        join,
        tombstones: Tombstones::missing(),
        require_rotation: false,
    })
}

fn read_tombstones(
    input: &Path,
    selected: Option<&Path>,
    time: TimeConfig,
    process: &str,
) -> Result<Tombstones, String> {
    let path = match selected {
        Some(path) if path == Path::new("none") => return Ok(Tombstones::missing()),
        Some(path) => path.to_owned(),
        None if input.is_file() => return Ok(Tombstones::missing()),
        None => match input.file_name().and_then(OsStr::to_str) {
            Some("tracking_log" | "tracking_log_backup") => input
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join("tombstones"),
            _ => input.join("tombstones"),
        },
    };
    let metadata = match fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Tombstones::missing()),
        Err(error) => return Err(read_error(error)),
    };
    if !metadata.is_dir() {
        return Err("束の入力はフォルダーで指定してください。".to_owned());
    }
    let filelist = File::open(path.join("filelist.txt"))
        .ok()
        .and_then(|file| FileList::read(BufReader::new(file), time).ok())
        .unwrap_or_default();
    let mut records = Vec::new();
    for entry in fs::read_dir(&path).map_err(read_error)? {
        let entry = entry.map_err(read_error)?;
        if entry.file_name().to_str().is_some_and(is_record_name)
            && entry.file_type().map_err(read_error)?.is_file()
        {
            records.push(entry.path());
        }
    }
    records.sort();
    let mut result = Tombstones::empty();
    for record in records {
        match File::open(&record) {
            Ok(file) => result.add_record(
                record
                    .file_name()
                    .and_then(OsStr::to_str)
                    .unwrap_or_default(),
                BufReader::new(file),
                &filelist,
                time,
                process,
            ),
            Err(_) => result.add_unreadable(),
        }
    }
    Ok(result)
}

fn debug_files(directory: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(directory).map_err(read_error)? {
        let entry = entry.map_err(read_error)?;
        let name = entry.file_name();
        if name
            .to_str()
            .is_some_and(|name| name.starts_with("debug") && name.ends_with(".csv"))
            && entry.file_type().map_err(read_error)?.is_file()
        {
            paths.push(entry.path());
        }
    }
    paths.sort();
    Ok(paths)
}

fn read_error(error: io::Error) -> String {
    format!("束の入力を読み取れませんでした（{}）。", error.kind())
}

struct FileChunks {
    file: Option<File>,
    failed: Rc<Cell<Option<io::ErrorKind>>>,
}

impl FileChunks {
    fn new(path: &Path, failed: Rc<Cell<Option<io::ErrorKind>>>) -> Self {
        let file = match File::open(path) {
            Ok(file) => Some(file),
            Err(error) => {
                failed.set(Some(error.kind()));
                None
            }
        };
        Self { file, failed }
    }
}

impl Iterator for FileChunks {
    type Item = Vec<u8>;
    fn next(&mut self) -> Option<Self::Item> {
        let file = self.file.as_mut()?;
        let mut bytes = vec![0; CHUNK_BYTES];
        match file.read(&mut bytes) {
            Ok(0) => {
                self.file = None;
                None
            }
            Ok(length) => {
                bytes.truncate(length);
                Some(bytes)
            }
            Err(error) => {
                self.failed.set(Some(error.kind()));
                self.file = None;
                None
            }
        }
    }
}

impl Source {
    fn read(&self, mut emit: impl FnMut(JoinedRow)) -> Result<JoinReport, String> {
        let failed = Rc::new(Cell::new(None));
        let report = join_files(
            &self.files,
            self.join,
            |file| {
                let reader = CsvReader::new(
                    FileChunks::new(&self.paths[file], failed.clone()),
                    self.columns.clone(),
                    self.time,
                );
                if self.require_rotation {
                    reader.require_rotation()
                } else {
                    reader
                }
            },
            &mut emit,
        );
        if let Some(kind) = failed.get() {
            return Err(format!("束の入力を読み取れませんでした（{kind}）。"));
        }
        report.map_err(|error| match error {
            JoinError::Read { file, .. } => format!("入力 {file} の時刻か列を読み取れませんでした。"),
            JoinError::RelativeFiles { count } => format!("相対時刻のファイルが {count} 個あります。同じ起動と確認できる場合だけ --one-boot を指定してください。"),
            other => format!("束の記録を結合できませんでした（{other}）。"),
        })
    }
}

fn read_settings(path: &Path) -> Result<toml::Table, String> {
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(read_error)?
        .take(MAX_SETTINGS_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(read_error)?;
    if bytes.len() > MAX_SETTINGS_BYTES {
        return Err("設定ファイルが大きすぎます。".to_owned());
    }
    let text =
        std::str::from_utf8(&bytes).map_err(|_| "設定は UTF-8 で保存してください。".to_owned())?;
    text.parse::<toml::Table>()
        .map_err(|_| "設定の TOML を読み取れませんでした。".to_owned())
}

fn columns(path: Option<&Path>) -> Result<Columns, String> {
    let mut columns = Columns::default();
    let Some(path) = path else {
        return Ok(columns);
    };
    let mut table = read_settings(path)?;
    let table = table
        .remove("columns")
        .and_then(|value| value.as_table().cloned())
        .filter(|_| table.is_empty())
        .ok_or_else(|| "列の設定は [columns] に書いてください。".to_owned())?;
    for (name, value) in table {
        let column = Column::ALL
            .into_iter()
            .find(|column| column.as_str() == name)
            .ok_or_else(|| "列の設定に不明な論理名があります。".to_owned())?;
        let (names, unit) = if let Some(table) = value.as_table() {
            if table
                .keys()
                .any(|key| !matches!(key.as_str(), "names" | "unit"))
            {
                return Err("列の設定に不明な項目があります。".to_owned());
            }
            let unit = table
                .get("unit")
                .map(|unit| {
                    unit.as_str()
                        .ok_or_else(|| "列の単位は文字列で指定してください。".to_owned())
                })
                .transpose()?;
            (table.get("names"), unit)
        } else {
            (Some(&value), None)
        };
        if let Some(names) = names {
            let names = if let Some(name) = names.as_str() {
                vec![name.to_owned()]
            } else {
                names
                    .as_array()
                    .and_then(|items| {
                        items
                            .iter()
                            .map(|item| item.as_str().map(str::to_owned))
                            .collect()
                    })
                    .ok_or_else(|| "列の名前を文字列か配列で指定してください。".to_owned())?
            };
            columns
                .set_names(column, names)
                .map_err(|_| "列の名前の数が論理名に合いません。".to_owned())?;
        }
        if let Some(unit) = unit {
            let unit = match unit {
                "mm" => Unit::Millimetres,
                "m" => Unit::Metres,
                "deg" => Unit::Degrees,
                "rad" => Unit::Radians,
                "unitless" => Unit::Unitless,
                _ => return Err("列の単位を読み取れませんでした。".to_owned()),
            };
            columns
                .set_unit(column, unit)
                .map_err(|_| "列と単位の組み合わせが合いません。".to_owned())?;
        }
    }
    Ok(columns)
}

fn config_error() -> String {
    "喪失の設定に不明な項目か不正な値があります。".to_owned()
}

fn loss_config(path: Option<&Path>) -> Result<(LossConfig, JoinConfig), String> {
    let (loss, join, _) = bundle_config(path)?;
    Ok((loss, join))
}

fn bundle_config(path: Option<&Path>) -> Result<(LossConfig, JoinConfig, f64), String> {
    let Some(path) = path else {
        return Ok((LossConfig::default(), JoinConfig::default(), 900.0));
    };
    bundle_config_table(read_settings(path)?)
}

fn bundle_config_table(mut table: toml::Table) -> Result<(LossConfig, JoinConfig, f64), String> {
    let mut loss = LossConfig::default();
    let mut join = JoinConfig::default();
    let mut map_match_s = 900.0;
    let loss_table = table
        .remove("loss")
        .and_then(|value| value.as_table().cloned())
        .filter(|_| table.is_empty())
        .ok_or_else(config_error)?;
    fn apply(
        prefix: &str,
        table: &toml::Table,
        loss: &mut LossConfig,
        join: &mut JoinConfig,
        map_match_s: &mut f64,
    ) -> Result<(), String> {
        for (key, value) in table {
            let key = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            if let Some(table) = value.as_table() {
                if !matches!(
                    key.as_str(),
                    "inlier"
                        | "window"
                        | "chain"
                        | "runaway"
                        | "dark"
                        | "fov"
                        | "drift"
                        | "crash"
                        | "session"
                        | "join"
                        | "night"
                ) {
                    return Err(config_error());
                }
                apply(&key, table, loss, join, map_match_s)?;
                continue;
            }
            let number = || {
                value
                    .as_float()
                    .or_else(|| value.as_integer().map(|value| value as f64))
                    .filter(|value| value.is_finite())
                    .ok_or_else(config_error)
            };
            match key.as_str() {
                "inlier.ok" => loss.inlier_ok = number()?,
                "inlier.low" => loss.inlier_low = number()?,
                "window.base_start_s" => loss.window_base_start_s = number()?,
                "window.base_end_s" => loss.window_base_end_s = number()?,
                "window.pre_s" => loss.window_pre_s = number()?,
                "window.post_s" => loss.window_post_s = number()?,
                "window.min_rows" => {
                    loss.window_min_rows = value
                        .as_integer()
                        .and_then(|value| usize::try_from(value).ok())
                        .filter(|value| *value > 0)
                        .ok_or_else(config_error)?
                }
                "chain.gap_s" => loss.chain_gap_s = number()?,
                "chain.min_good_s" => loss.chain_min_good_s = number()?,
                "runaway.window_s" => loss.runaway_window_s = number()?,
                "runaway.bin_s" => loss.runaway_bin_s = number()?,
                "runaway.min_bin_m" => loss.runaway_min_bin_m = number()?,
                "runaway.cos" => loss.runaway_cos = number()?,
                "runaway.min_m" => loss.runaway_min_m = number()?,
                "runaway.accel" => loss.runaway_accel = number()?,
                "runaway.max_turn_deg" => loss.runaway_max_turn_deg = Some(number()?),
                "runaway.others_max_m" => loss.runaway_others_max_m = number()?,
                "runaway.pose" => {
                    loss.runaway_pose = match value.as_str() {
                        Some("imu") => Column::ImuPos,
                        Some("cv") => Column::CvPos,
                        _ => return Err(config_error()),
                    }
                }
                "dark.luma_ratio" => loss.dark_luma_ratio = number()?,
                "dark.sat_ratio" => loss.dark_sat_ratio = number()?,
                "dark.gain_max" => loss.dark_gain_max = Some(number()?),
                "dark.exp_max" => loss.dark_exp_max = Some(number()?),
                "fov.keep_ratio" => loss.fov_keep_ratio = number()?,
                "fov.drop_ratio" => loss.fov_drop_ratio = number()?,
                "visual_split" => loss.visual_split = value.as_bool().ok_or_else(config_error)?,
                "frame_gap_s" => loss.frame_gap_s = number()?,
                "drift.min_m" => loss.drift_min_m = number()?,
                "crash.window_s" => loss.crash_window_s = number()?,
                "crash.process" => {
                    loss.crash_process = value
                        .as_str()
                        .filter(|name| {
                            !name.is_empty()
                                && name.len() <= 64
                                && name.bytes().all(|byte| {
                                    byte.is_ascii_alphanumeric()
                                        || matches!(byte, b'_' | b'.' | b'-')
                                })
                        })
                        .ok_or_else(config_error)?
                        .to_owned();
                }
                "night.map_match_s" => {
                    let value = number()?;
                    if value < 0.0 || seconds_to_micros(&value.to_string()).is_none() {
                        return Err(config_error());
                    }
                    *map_match_s = value;
                }
                "session.gap_s" => {
                    join.gap_us = seconds_to_micros(&number()?.to_string())
                        .filter(|value| *value > 0)
                        .ok_or_else(config_error)?
                }
                "join.back_s" => {
                    join.back_us = seconds_to_micros(&number()?.to_string())
                        .filter(|value| *value > 0)
                        .ok_or_else(config_error)?
                }
                _ => return Err(config_error()),
            }
        }
        Ok(())
    }
    apply("", &loss_table, &mut loss, &mut join, &mut map_match_s)?;
    LossAnalyzer::new(loss.clone()).map_err(|_| config_error())?;
    Ok((loss, join, map_match_s))
}

fn config_json(loss: &LossConfig, join: JoinConfig) -> Value {
    json!({
        "inlier.ok":loss.inlier_ok,"inlier.low":loss.inlier_low,
        "window.base_start_s":loss.window_base_start_s,"window.base_end_s":loss.window_base_end_s,
        "window.pre_s":loss.window_pre_s,"window.post_s":loss.window_post_s,"window.min_rows":loss.window_min_rows,
        "chain.gap_s":loss.chain_gap_s,"chain.min_good_s":loss.chain_min_good_s,
        "runaway.window_s":loss.runaway_window_s,"runaway.bin_s":loss.runaway_bin_s,
        "runaway.min_bin_m":loss.runaway_min_bin_m,"runaway.cos":loss.runaway_cos,
        "runaway.min_m":loss.runaway_min_m,"runaway.accel":loss.runaway_accel,
        "runaway.max_turn_deg":loss.runaway_max_turn_deg,"runaway.others_max_m":loss.runaway_others_max_m,
        "runaway.pose":if loss.runaway_pose==Column::CvPos {"cv"}else{"imu"},
        "dark.luma_ratio":loss.dark_luma_ratio,"dark.sat_ratio":loss.dark_sat_ratio,
        "dark.gain_max":loss.dark_gain_max,"dark.exp_max":loss.dark_exp_max,
        "fov.keep_ratio":loss.fov_keep_ratio,"fov.drop_ratio":loss.fov_drop_ratio,"visual_split":loss.visual_split,
        "frame_gap_s":loss.frame_gap_s,"drift.min_m":loss.drift_min_m,"crash.window_s":loss.crash_window_s,
        "crash.process":loss.crash_process,
        "session.gap_s":join.gap_us as f64/1_000_000.0,"join.back_s":join.back_us as f64/1_000_000.0,
    })
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Query {
    start: Timestamp,
    end: Timestamp,
    pose: Column,
}

#[derive(Default)]
struct QueryCollector(BTreeSet<Query>);

impl OtherTrackers for QueryCollector {
    fn max_displacement(&mut self, start: Timestamp, end: Timestamp, pose: Column) -> Option<f64> {
        self.0.insert(Query { start, end, pose });
        Some(0.0)
    }
}

#[derive(Default)]
struct QueryResults(BTreeMap<Query, Option<f64>>);

impl OtherTrackers for QueryResults {
    fn max_displacement(&mut self, start: Timestamp, end: Timestamp, pose: Column) -> Option<f64> {
        self.0.get(&Query { start, end, pose }).copied().flatten()
    }
}

#[derive(Clone, Copy, Default)]
enum Point {
    #[default]
    Unknown,
    Known {
        session: u64,
        position: [f64; 3],
    },
    Unavailable,
}

impl Point {
    fn record(&mut self, value: Option<(u64, [f64; 3])>) {
        *self = match (*self, value) {
            (Self::Unknown, Some((session, position))) => Self::Known { session, position },
            (Self::Known { session, position }, Some((new_session, new_position)))
                if session == new_session && position == new_position =>
            {
                Self::Known { session, position }
            }
            _ => Self::Unavailable,
        };
    }
}

#[derive(Default)]
struct StreamMeta {
    first: Option<Timestamp>,
    last: Option<Timestamp>,
    previous: Option<(u64, Timestamp)>,
    overlapping_sessions: bool,
}

impl StreamMeta {
    fn observe(&mut self, session: u64, timestamp: Timestamp) {
        if self.previous.is_some_and(|(previous_session, previous)| {
            previous_session != session && timestamp.micros <= previous.micros
        }) {
            self.overlapping_sessions = true;
        }
        self.previous = Some((session, timestamp));
        if self
            .first
            .is_none_or(|first| timestamp.micros < first.micros)
        {
            self.first = Some(timestamp);
        }
        if self.last.is_none_or(|last| timestamp.micros > last.micros) {
            self.last = Some(timestamp);
        }
    }
}

fn analyze(
    source: &Source,
    config: &LossConfig,
    others: Option<&mut dyn OtherTrackers>,
) -> Result<(LossReport, JoinReport, StreamMeta), String> {
    let mut analyzer = LossAnalyzer::new(config.clone())
        .map_err(|_| config_error())?
        .with_tombstones(source.tombstones.clone());
    if let Some(others) = others {
        analyzer = analyzer.with_others(others);
    }
    let mut failed = None;
    let mut meta = StreamMeta::default();
    let input = source.read(|row| {
        meta.observe(row.session, row.row.time);
        if failed.is_none() {
            failed = analyzer.push(row).err();
        }
    })?;
    if failed.is_some() {
        return Err("喪失の入力を時刻順に読めませんでした。".to_owned());
    }
    Ok((analyzer.finish(), input, meta))
}

fn resolve_other(
    source: &Source,
    queries: &BTreeSet<Query>,
    target_base: Option<TimeBase>,
    offset_us: Option<i64>,
) -> Result<BTreeMap<Query, Option<f64>>, String> {
    let mut points: BTreeMap<(i64, Column), Point> = BTreeMap::new();
    for query in queries {
        points.entry((query.start.micros, query.pose)).or_default();
        points.entry((query.end.micros, query.pose)).or_default();
    }
    let mut previous = None::<JoinedRow>;
    let mut other_base = None;
    let mut overflow = false;
    source.read(|row| {
        other_base = Some(row.row.time.base);
        let Some(at) = row.row.time.micros.checked_add(offset_us.unwrap_or(0)) else {
            overflow = true;
            return;
        };
        let previous_row = previous
            .as_ref()
            .filter(|previous| previous.session == row.session);
        let before = previous_row
            .and_then(|previous| previous.row.time.micros.checked_add(offset_us.unwrap_or(0)))
            .unwrap_or(at);
        // A new boot may reset its clock; each session visits its own matching
        // endpoint range. Endpoints shared by two boots become unavailable.
        for ((time, column), point) in
            points.range_mut((before.min(at), Column::Time)..=(at, Column::MapStable))
        {
            let current = row.row.vector(*column);
            let position = if *time == at {
                current
            } else if *time == before {
                previous_row.and_then(|previous| previous.row.vector(*column))
            } else if let (Some(previous), Some(current)) = (previous_row, current) {
                previous.row.vector(*column).map(|position| {
                    let fraction = (*time - before) as f64 / (at - before) as f64;
                    std::array::from_fn(|index| {
                        position[index] + fraction * (current[index] - position[index])
                    })
                })
            } else {
                None
            };
            point.record(
                position
                    .filter(|position| position.iter().all(|value| value.is_finite()))
                    .map(|position| (row.session, position)),
            );
        }
        previous = Some(row);
    })?;
    if overflow {
        return Err("ほかのトラッカーの時計のずれが大きすぎます。".to_owned());
    }
    if offset_us.is_none()
        && (target_base == Some(TimeBase::Relative) || other_base == Some(TimeBase::Relative))
    {
        return Err("相対時刻の束を --with で比べるときは、offset を指定してください（0 秒でも明記してください）。".to_owned());
    }
    Ok(queries
        .iter()
        .copied()
        .map(|query| {
            let distance = match (
                points[&(query.start.micros, query.pose)],
                points[&(query.end.micros, query.pose)],
            ) {
                (
                    Point::Known {
                        session: first_session,
                        position: first,
                    },
                    Point::Known {
                        session: last_session,
                        position: last,
                    },
                ) if first_session == last_session => {
                    let distance = (first[0] - last[0])
                        .hypot(first[1] - last[1])
                        .hypot(first[2] - last[2]);
                    distance.is_finite().then_some(distance)
                }
                _ => None,
            };
            (query, distance)
        })
        .collect())
}

fn resolve_others(
    others: &[(Source, Option<i64>)],
    queries: &BTreeSet<Query>,
    target_base: Option<TimeBase>,
) -> Result<QueryResults, String> {
    let mut result = QueryResults(
        queries
            .iter()
            .copied()
            .map(|query| (query, Some(0.0)))
            .collect(),
    );
    for (source, offset) in others {
        let distances = resolve_other(source, queries, target_base, *offset)?;
        for (query, value) in &mut result.0 {
            *value = match (*value, distances[query]) {
                (Some(previous), Some(current)) => Some(previous.max(current)),
                _ => None,
            };
        }
    }
    Ok(result)
}

#[derive(Clone, Copy)]
struct Clock {
    offset_us: i64,
    utc_minutes: i16,
}

impl Clock {
    fn text(self, timestamp: Timestamp) -> String {
        let total = i128::from(timestamp.micros) + i128::from(self.offset_us);
        if timestamp.base == TimeBase::Relative {
            let magnitude = total.unsigned_abs();
            return format!(
                "{}{}.{:06}",
                if total < 0 { "-" } else { "" },
                magnitude / 1_000_000,
                magnitude % 1_000_000
            );
        }
        // Two i64 microsecond values divided by 1000 always fit in i64 millis.
        let (date, clock) =
            LogTime(total.div_euclid(1000) as i64).to_local(UtcOffset(self.utc_minutes));
        let micros = total.rem_euclid(1_000_000);
        let fraction = if micros % 1000 == 0 {
            format!("{:03}", micros / 1000)
        } else {
            format!("{micros:06}")
        };
        format!(
            "{date} {:02}:{:02}:{:02}.{fraction}",
            clock.hour, clock.minute, clock.second
        )
    }
}

fn runaway_json(runaway: &Runaway, clock: Clock) -> Value {
    json!({"start":clock.text(runaway.start),"end":clock.text(runaway.end),"path_m":runaway.path_m,
        "net_m":runaway.net_m,"first_bin_m":runaway.first_bin_m,"last_bin_m":runaway.last_bin_m,
        "turn_deg":runaway.turn_deg,"inlier_first":runaway.inlier_first,
        "others_checked":runaway.others_checked,"others_max_m":runaway.others_max_m})
}

fn runaway_nearest_json(runaway: &RunawayNearest, clock: Clock) -> Value {
    json!({"start":clock.text(runaway.start),"end":clock.text(runaway.end),"path_m":runaway.path_m,
        "net_m":runaway.net_m,"first_bin_m":runaway.first_bin_m,"last_bin_m":runaway.last_bin_m,
        "turn_deg":runaway.turn_deg,"inlier_first":runaway.inlier_first,
        "others_checked":runaway.others_checked,"others_max_m":runaway.others_max_m,
        "bins":runaway.bins,"min_cos":runaway.min_cos,"failed":runaway.failed,"unchecked":runaway.unchecked})
}

fn window_json(window: Option<&WindowValues>) -> Value {
    let Some(window) = window else {
        return Value::Null;
    };
    let values: serde_json::Map<_, _> = window
        .values
        .iter()
        .map(|(column, value)| (column.as_str().to_owned(), json!(value)))
        .collect();
    Value::Object(values)
}

fn report_json(
    report: &LossReport,
    input: &JoinReport,
    meta: &StreamMeta,
    config: &LossConfig,
    source: &Source,
    clock: Clock,
) -> Value {
    let stats = input.input;
    json!({
        "schema":1,"tool":format!("openut {}",openut::VERSION),
        "input":{"files":stats.files,"folders":stats.folders,"rows":stats.rows,"unparsed":stats.unparsed,
            "out_of_order":stats.out_of_order,"same_time":stats.same_time,"duplicate":stats.duplicate,"sessions":stats.sessions,
            "boots_by_status":stats.boots_by_status,"empty_files":stats.empty_files,
            "time_base":meta.first.map(|time|if time.base==TimeBase::Relative {"relative"}else{"unix_us"}),
            "first":meta.first.map(|time|clock.text(time)),"last":meta.last.map(|time|clock.text(time)),"date":source.time.date.to_string(),
            "clock_offset_s":clock.offset_us as f64/1_000_000.0,"utc_offset_minutes":clock.utc_minutes,
            "columns":{"found":input.columns.found.iter().map(|column|column.as_str()).collect::<Vec<_>>(),
                "missing":input.columns.missing.iter().map(|column|column.as_str()).collect::<Vec<_>>() }},
        "config":config_json(config,source.join),
        "startup":report.startup.iter().map(|startup|json!({"session":startup.session,"start":clock.text(startup.start),
            "duration_s":startup.duration_s,"unfinished":startup.unfinished,"reloc_time_max":startup.reloc_time_max,
            "reloc_rejected_max":startup.reloc_rejected_max,"inlier":startup.inlier})).collect::<Vec<_>>(),
        "losses":report.losses.iter().map(|loss|json!({
            "id":loss.id,"session":loss.session,"start":clock.text(loss.start),"end":clock.text(loss.end),
            "duration_s":loss.duration_s,"frames":loss.frames,"unfinished":loss.unfinished,"kind":loss.kind.as_str(),
            "chain":loss.chain,"in_chain":loss.in_chain,"checks":loss.checks,"unchecked":loss.unchecked,
            "reason":{"base_inlier":loss.reason.base_inlier,"pre_inlier":loss.reason.pre_inlier,
                "base_luma":loss.reason.base_luma,"pre_luma":loss.reason.pre_luma,"gap_s":loss.reason.gap_s,
                "rotation":loss.reason.rotation,"dark_checked":loss.reason.dark_checked,"reloc_success":loss.reason.reloc_success},
            "drift_m":loss.drift_m,"drift":loss.drift,"drift_max_at":loss.drift_max_at.map(|time|clock.text(time)),
            "drift_end_m":loss.drift_end_m,"weak_recovery":loss.weak_recovery,"post_inlier":loss.post_inlier,"jump_m":loss.jump_m,
            "values":{"base":window_json(loss.values.base.as_ref()),"pre":window_json(loss.values.pre.as_ref()),
                "loss":window_json(loss.values.loss.as_ref()),"post":window_json(loss.values.post.as_ref())},
            "runaway":loss.runaway.as_ref().map(|runaway|runaway_json(runaway,clock)),
            "runaway_nearest":loss.runaway_nearest.as_ref().map(|runaway|runaway_nearest_json(runaway,clock)),
            "crash":loss.crash.as_ref().map(|crash|json!({
                "at":clock.text(crash.at),"precision":crash.precision.as_str(),
                "source":crash.source.as_str(),"thread":crash.thread,"signal":crash.signal,
                "distance_s":crash.distance_s,
            })),
        })).collect::<Vec<_>>(),
        "crashes":report.crashes.iter().map(|crash|json!({
            "at":clock.text(crash.at),"precision":crash.precision.as_str(),
            "source":crash.source.as_str(),"thread":crash.thread,"signal":crash.signal,
            "loss":crash.loss,"time_mismatch":crash.time_mismatch,
        })).collect::<Vec<_>>(),
        "tombstones":{
            "found":report.tombstones.found,"records":report.tombstones.records,
            "used":report.tombstones.used,"other_process":report.tombstones.other_process,
            "unreadable":report.tombstones.unreadable,
        },
        "chains":report.chains.iter().map(|chain|json!({"id":chain.id,"session":chain.session,"start":clock.text(chain.start),
            "end":clock.text(chain.end),"losses":chain.losses,"lost_s":chain.lost_s,"kind":chain.kind.as_str()})).collect::<Vec<_>>(),
        "runaway_candidates":report.runaway_candidates.iter().map(|candidate|{
            let mut value=runaway_json(&candidate.runaway,clock);
            value["session"]=json!(candidate.session);value["lost"]=json!(candidate.lost);value
        }).collect::<Vec<_>>(),
        "totals":{"tracking_s":report.totals.tracking_s,"lost_s":report.totals.lost_s,
            "losses":report.totals.losses,"by_kind":report.totals.by_kind},
    })
}

fn kind_text(kind: Kind) -> &'static str {
    match kind {
        Kind::Crash => "クラッシュ",
        Kind::FrameGap => "記録の途切れ",
        Kind::Runaway => "推定の暴走",
        Kind::VisualDark => "視界: 暗い",
        Kind::VisualFeatures => "視界: 特徴点の減少",
        Kind::VisualBlocked => "視界: ふさがれた",
        Kind::VisualUnmapped => "視界: 地図にない向き",
        Kind::Unknown => "分からない",
    }
}

fn write_text(out: &mut impl Write, report: &LossReport, clock: Clock) -> io::Result<()> {
    for startup in &report.startup {
        writeln!(
            out,
            "{}  {:.3}s  起動の位置合わせ{}",
            clock.text(startup.start),
            startup.duration_s,
            if startup.unfinished {
                "（終了まで追跡せず）"
            } else {
                ""
            }
        )?;
    }
    for loss in &report.losses {
        write!(
            out,
            "{}  {:.3}s  {}（チェーン {}{}）",
            clock.text(loss.start),
            loss.duration_s,
            kind_text(loss.kind),
            loss.chain,
            if loss.in_chain { " の続き" } else { "" }
        )?;
        if let Some(value) = loss.reason.gap_s {
            write!(out, "  gap_s {value:.3}")?;
        }
        if let Some(value) = loss.reason.rotation {
            write!(out, "  rotation {value}")?;
        }
        if let (Some(base), Some(pre)) = (loss.reason.base_inlier, loss.reason.pre_inlier) {
            write!(out, "  inlier {base:.3}→{pre:.3}")?;
        }
        if let Some(value) = loss.drift_m {
            write!(out, "  飛び {value:.3} m")?;
        }
        if let Some(value) = loss.reason.reloc_success {
            write!(out, "  reloc_success {value:.0}")?;
        }
        if loss.unfinished {
            write!(out, "  終了まで復帰せず")?;
        }
        if loss.kind == Kind::Runaway
            && loss
                .runaway
                .as_ref()
                .is_some_and(|runaway| !runaway.others_checked)
        {
            write!(out, "  ほかのトラッカーは見ていない")?;
        }
        if let Some(crash) = &loss.crash {
            write!(
                out,
                "  落ちた時刻 {}（{}）  distance_s {:.3}",
                clock.text(crash.at),
                if crash.precision.as_str() == "minute" {
                    "分まで"
                } else {
                    "ミリ秒まで"
                },
                crash.distance_s,
            )?;
        }
        writeln!(out)?;
    }
    if report.startup.is_empty() && report.losses.is_empty() {
        writeln!(out, "喪失なし")?;
    }
    for crash in &report.crashes {
        write!(
            out,
            "クラッシュ記録 {}  {}  {}",
            clock.text(crash.at),
            crash.precision.as_str(),
            crash.source.as_str()
        )?;
        write!(out, "  {}", crash.thread)?;
        if let Some(signal) = &crash.signal {
            write!(out, "  {signal}")?;
        }
        if let Some(loss) = crash.loss {
            write!(out, "  喪失 {loss}")?;
        }
        if crash.time_mismatch {
            write!(out, "  time_mismatch true")?;
        }
        writeln!(out)?;
    }
    Ok(())
}

pub(super) fn run(
    args: impl Iterator<Item = OsString>,
    out: &mut impl Write,
) -> Result<(), String> {
    let mut args = args.peekable();
    match args.peek().and_then(|arg| arg.to_str()) {
        Some("maps") => {
            args.next();
            run_maps(args, out)
        }
        Some("night") => {
            args.next();
            run_night(args, out)
        }
        Some("align") => {
            args.next();
            run_align(args, out)
        }
        Some("orient") => {
            args.next();
            run_orient(args, out)
        }
        Some("facing") => {
            args.next();
            facing::run(args, out)
        }
        Some("--help" | "-h") => {
            args.next();
            if args.next().is_some() {
                return Err(USAGE.to_owned());
            }
            writeln!(out, "{USAGE}").map_err(read_error)
        }
        _ => run_losses(args, out),
    }
}

fn run_losses(args: impl Iterator<Item = OsString>, out: &mut impl Write) -> Result<(), String> {
    let Some(options) = parse(args)? else {
        return writeln!(out, "{LOSSES_USAGE}").map_err(read_error);
    };
    let columns = columns(options.columns.as_deref())?;
    let (config, mut join) = loss_config(options.config.as_deref())?;
    join.one_boot = options.one_boot;
    let time = TimeConfig {
        date: match options.date {
            Some(date) => date,
            None => today()?,
        },
        utc_offset_minutes: options.utc_minutes,
    };
    let mut target = source(&options.input, columns.clone(), time, join)?;
    target.tombstones = read_tombstones(
        &options.input,
        options.tombstones.as_deref(),
        time,
        &config.crash_process,
    )?;
    let mut others = Vec::new();
    for other in &options.others {
        others.push((
            source(&other.path, columns.clone(), time, join)?,
            other.offset_us,
        ));
    }
    let (report, input, meta) = if others.is_empty() {
        analyze(&target, &config, None)?
    } else {
        let mut collector = QueryCollector::default();
        let (_, _, meta) = analyze(&target, &config, Some(&mut collector))?;
        let mut resolved = resolve_others(&others, &collector.0, meta.first.map(|time| time.base))?;
        // Overlapping clock ranges cannot identify the queried boot with
        // one constant offset. A monotonic gap alone is still alignable.
        if meta.overlapping_sessions {
            for value in resolved.0.values_mut() {
                *value = None;
            }
        }
        analyze(&target, &config, Some(&mut resolved))?
    };
    let clock = Clock {
        offset_us: options.offset_us,
        utc_minutes: options.utc_minutes,
    };
    match options.format {
        Format::Json => serde_json::to_writer_pretty(
            &mut *out,
            &report_json(&report, &input, &meta, &config, &target, clock),
        )
        .map_err(|_| "集計を出力できませんでした。".to_owned())
        .and_then(|()| writeln!(out).map_err(|_| "集計を出力できませんでした。".to_owned())),
        Format::Text => {
            write_text(out, &report, clock).map_err(|_| "集計を出力できませんでした。".to_owned())
        }
    }
}

struct MapsOptions {
    input: PathBuf,
    device_index: u32,
    date: Option<Date>,
    format: Format,
}

fn maps_usage() -> String {
    MAPS_USAGE.to_owned()
}

fn parse_maps(mut args: impl Iterator<Item = OsString>) -> Result<Option<MapsOptions>, String> {
    let mut input = None;
    let mut device_index = 0;
    let mut date = None;
    let mut format = Format::Text;
    let mut seen = BTreeSet::new();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help" | "-h") if input.is_none() && seen.is_empty() => {
                return if args.next().is_none() {
                    Ok(None)
                } else {
                    Err(maps_usage())
                };
            }
            Some("--") => {
                let path = args.next().ok_or_else(maps_usage)?;
                if input.replace(PathBuf::from(path)).is_some() || args.next().is_some() {
                    return Err(maps_usage());
                }
                break;
            }
            Some(flag @ ("--device-index" | "--date" | "--format")) => {
                if !seen.insert(flag.to_owned()) {
                    return Err(maps_usage());
                }
                let value = args.next().ok_or_else(maps_usage)?;
                let value = value.to_str().ok_or_else(maps_usage)?;
                match flag {
                    "--device-index" => {
                        if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                            return Err(maps_usage());
                        }
                        device_index = value.parse().map_err(|_| maps_usage())?;
                    }
                    "--date" => date = Some(parse_date(value).ok_or_else(maps_usage)?),
                    "--format" => {
                        format = match value {
                            "json" => Format::Json,
                            "text" => Format::Text,
                            _ => return Err(maps_usage()),
                        };
                    }
                    _ => unreachable!(),
                }
            }
            Some(value) if value.starts_with('-') => return Err(maps_usage()),
            _ => {
                if input.replace(PathBuf::from(arg)).is_some() {
                    return Err(maps_usage());
                }
            }
        }
    }
    Ok(Some(MapsOptions {
        input: input
            .filter(|path| !path.as_os_str().is_empty())
            .ok_or_else(maps_usage)?,
        device_index,
        date,
        format,
    }))
}

fn slam_files(input: &Path) -> Result<Vec<PathBuf>, String> {
    let metadata = fs::metadata(input).map_err(read_error)?;
    if metadata.is_file() {
        return Ok(vec![input.to_owned()]);
    }
    if !metadata.is_dir() {
        return Err("入力はフォルダーか通常のファイルで指定してください。".to_owned());
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(input).map_err(read_error)? {
        let entry = entry.map_err(read_error)?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with("slam.log"))
            && entry.file_type().map_err(read_error)?.is_file()
        {
            files.push(entry.path());
        }
    }
    sort_slam_files(&mut files)?;
    if files.is_empty() {
        return Err("読み取れる SLAM ログがありません。".to_owned());
    }
    Ok(files)
}

fn sort_slam_files(files: &mut Vec<PathBuf>) -> Result<(), String> {
    let mut starts = files
        .drain(..)
        .map(|path| first_slam_seconds(&path).map(|start| (path, start)))
        .collect::<Result<Vec<_>, _>>()?;
    starts.sort_by(|(a_path, a), (b_path, b)| {
        match (a, b) {
            (Some(a), Some(b)) => a.total_cmp(b),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
        .then_with(|| a_path.file_name().cmp(&b_path.file_name()))
    });
    files.extend(starts.into_iter().map(|(path, _)| path));
    Ok(())
}

fn first_slam_seconds(path: &Path) -> Result<Option<f64>, String> {
    let mut reader = BufReader::new(File::open(path).map_err(read_error)?);
    let mut line = Vec::new();
    let mut first = true;
    loop {
        // Bound malformed lines exactly as the map parser does. The prefix can
        // still be read when a valid elapsed-seconds field precedes a long body.
        let length = Read::by_ref(&mut reader)
            .take(openut_bundle::MAX_LINE_BYTES as u64 + 1)
            .read_until(b'\n', &mut line)
            .map_err(read_error)?;
        if length == 0 {
            return Ok(None);
        }
        let prefix = if first {
            line.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&line)
        } else {
            &line
        };
        first = false;
        if let Some(end) = prefix.iter().position(|byte| *byte == b']')
            && let Ok(prefix) = std::str::from_utf8(&prefix[..=end])
            && let Some(seconds) = leading_seconds(prefix)
        {
            return Ok(Some(seconds));
        }
        if length > openut_bundle::MAX_LINE_BYTES && line.last() != Some(&b'\n') {
            reader.skip_until(b'\n').map_err(read_error)?;
        }
        line.clear();
    }
}

fn map_role(role: Option<MapRole>) -> Option<&'static str> {
    role.map(|role| match role {
        MapRole::Host => "host",
        MapRole::Client => "client",
    })
}

fn map_json(record: &MapSession) -> Value {
    json!({
        "device_index": record.device_index,
        "session": record.session,
        "role": map_role(record.role),
        "map": record.map,
        "map_created": record.map_created,
        "loaded": record.loaded.as_ref().map(|map| json!({
            "kf": map.kf, "mp": map.mp, "at": map.at,
        })),
        "saved": record.saved.as_ref().map(|map| json!({
            "kf": map.kf, "mp": map.mp, "at": map.at, "order": map.order,
        })),
        "fov_first": record.fov_first,
        "fov_last": record.fov_last,
        "matched_first": record.matched_first,
        "matched_last": record.matched_last,
    })
}

fn maps_text(out: &mut impl Write, records: &[MapSession]) -> io::Result<()> {
    for record in records {
        write!(
            out,
            "トラッカー {}  セッション {}  {}  role {}  作成 {}",
            record.device_index,
            record.session,
            record.map.as_deref().unwrap_or("地図不明"),
            map_role(record.role).unwrap_or("不明"),
            record.map_created.as_deref().unwrap_or("不明"),
        )?;
        if let Some(map) = &record.loaded {
            write!(
                out,
                "  読み込み kf={} mp={} at={}",
                map.kf,
                map.mp,
                map.at.as_deref().unwrap_or("不明"),
            )?;
        } else {
            write!(out, "  読み込み 不明")?;
        }
        if let Some(map) = &record.saved {
            write!(
                out,
                "  保存 kf={} mp={} at=不明 order={}",
                map.kf, map.mp, map.order
            )?;
        } else {
            write!(out, "  保存 不明")?;
        }
        for (name, value) in [
            ("fov_first", record.fov_first),
            ("fov_last", record.fov_last),
        ] {
            if let Some(value) = value {
                write!(out, "  {name}={value}")?;
            } else {
                write!(out, "  {name}=不明")?;
            }
        }
        writeln!(
            out,
            "  matched_first={} matched_last={}",
            record.matched_first.as_deref().unwrap_or("不明"),
            record.matched_last.as_deref().unwrap_or("不明"),
        )?;
    }
    if records.is_empty() {
        writeln!(out, "地図の記録なし")?;
    }
    Ok(())
}

fn run_maps(args: impl Iterator<Item = OsString>, out: &mut impl Write) -> Result<(), String> {
    let Some(options) = parse_maps(args)? else {
        return writeln!(out, "{MAPS_USAGE}").map_err(read_error);
    };
    let date = match options.date {
        Some(date) => date,
        None => today()?,
    };
    let files = slam_files(&options.input)?;
    let mut aliases = MapAliases::new();
    let records = read_maps(&files, date, options.device_index, &mut aliases)?;
    match options.format {
        Format::Json => serde_json::to_writer_pretty(
            &mut *out,
            &records.iter().map(map_json).collect::<Vec<_>>(),
        )
        .map_err(|_| "集計を出力できませんでした。".to_owned())
        .and_then(|()| writeln!(out).map_err(|_| "集計を出力できませんでした。".to_owned())),
        Format::Text => {
            maps_text(out, &records).map_err(|_| "集計を出力できませんでした。".to_owned())
        }
    }
}

fn read_maps(
    files: &[PathBuf],
    date: Date,
    device_index: u32,
    aliases: &mut MapAliases,
) -> Result<Vec<MapSession>, String> {
    let mut parser = SlamParser::new(date, device_index, aliases);
    let mut records = Vec::new();
    let mut previous_folder = None;
    for path in files {
        let folder = path.parent();
        if previous_folder.is_some_and(|previous| Some(previous) != folder) {
            parser.finish_folder(|record| records.push(record));
        }
        previous_folder = folder;
        let mut file = File::open(path).map_err(read_error)?;
        let mut bytes = [0; CHUNK_BYTES];
        loop {
            let length = file.read(&mut bytes).map_err(read_error)?;
            if length == 0 {
                break;
            }
            parser.push(&bytes[..length], |record| records.push(record));
        }
        parser.finish_file(|record| records.push(record));
    }
    parser.finish(|record| records.push(record));
    Ok(records)
}

struct NightInput {
    path: PathBuf,
    device_index: u32,
}

struct NightOptions {
    day: bool,
    date: Date,
    summaries: PathBuf,
    inputs: Vec<NightInput>,
    columns: Option<PathBuf>,
    config: Option<PathBuf>,
    tombstones: Option<PathBuf>,
    extraction_date: Option<Date>,
    offset_us: i64,
    utc_minutes: i16,
    one_boot: bool,
}

fn night_usage() -> String {
    NIGHT_USAGE.to_owned()
}

fn parse_night(mut args: impl Iterator<Item = OsString>) -> Result<Option<NightOptions>, String> {
    let mut mode = None;
    let mut summaries = None;
    let mut paths = Vec::new();
    let mut columns = None;
    let mut config = None;
    let mut tombstones = None;
    let mut extraction_date = None;
    let mut offset_us = 0;
    let mut utc_minutes = 0;
    let mut one_boot = false;
    let mut seen = BTreeSet::new();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help" | "-h") if paths.is_empty() && seen.is_empty() => {
                return if args.next().is_none() {
                    Ok(None)
                } else {
                    Err(night_usage())
                };
            }
            Some("--") => {
                paths.extend(args);
                break;
            }
            Some("--one-boot") => {
                if !seen.insert("--one-boot".to_owned()) {
                    return Err(night_usage());
                }
                one_boot = true;
            }
            Some(
                flag @ ("--night" | "--day" | "--summaries" | "--columns" | "--config" | "--date"
                | "--clock-offset-s" | "--utc-offset" | "--tombstones"),
            ) => {
                if !seen.insert(flag.to_owned()) {
                    return Err(night_usage());
                }
                let value = args.next().ok_or_else(night_usage)?;
                match flag {
                    "--night" | "--day" => {
                        let date = value
                            .to_str()
                            .and_then(parse_date)
                            .ok_or_else(night_usage)?;
                        if mode.replace((flag == "--day", date)).is_some() {
                            return Err(night_usage());
                        }
                    }
                    "--summaries" => summaries = Some(PathBuf::from(value)),
                    "--columns" => columns = Some(PathBuf::from(value)),
                    "--config" => config = Some(PathBuf::from(value)),
                    "--tombstones" => {
                        if value.is_empty() {
                            return Err(night_usage());
                        }
                        tombstones = Some(PathBuf::from(value));
                    }
                    "--date" => {
                        extraction_date = Some(
                            value
                                .to_str()
                                .and_then(parse_date)
                                .ok_or_else(night_usage)?,
                        );
                    }
                    "--clock-offset-s" => {
                        offset_us = value
                            .to_str()
                            .and_then(seconds_to_micros)
                            .ok_or_else(night_usage)?;
                    }
                    "--utc-offset" => {
                        utc_minutes = value.to_str().and_then(parse_utc).ok_or_else(night_usage)?;
                    }
                    _ => unreachable!(),
                }
            }
            Some(value) if value.starts_with('-') => return Err(night_usage()),
            _ => paths.push(arg),
        }
    }
    let (day, date) = mode.ok_or_else(night_usage)?;
    let summaries = summaries
        .filter(|path| !path.as_os_str().is_empty())
        .ok_or_else(night_usage)?;
    if day != paths.is_empty() {
        return Err(night_usage());
    }
    let mut inputs = Vec::new();
    let mut indices = BTreeSet::new();
    for (index, path) in paths.into_iter().enumerate() {
        let mut device_index = u32::try_from(index).map_err(|_| night_usage())?;
        let path = if let Some((path, value)) = path
            .to_str()
            .and_then(|text| text.rsplit_once(",device_index="))
        {
            if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(night_usage());
            }
            device_index = value.parse().map_err(|_| night_usage())?;
            PathBuf::from(path)
        } else {
            PathBuf::from(path)
        };
        if path.as_os_str().is_empty() || !indices.insert(device_index) {
            return Err(night_usage());
        }
        inputs.push(NightInput { path, device_index });
    }
    Ok(Some(NightOptions {
        day,
        date,
        summaries,
        inputs,
        columns,
        config,
        tombstones,
        extraction_date,
        offset_us,
        utc_minutes,
        one_boot,
    }))
}

fn summary_error() -> String {
    "日ごとの集計に不正な値があります。".to_owned()
}

fn summary_time(value: &Value, time: TimeConfig) -> Result<i64, String> {
    let value = value.as_str().ok_or_else(summary_error)?;
    // Only documented full local timestamps may reach the output. Do not
    // reinterpret numeric IDs or arbitrary strings as relative timestamps.
    if value.len() < 19 || value.get(..10).and_then(parse_date).is_none() {
        return Err(summary_error());
    }
    TimeParser::new(time)
        .parse(value)
        .ok()
        .filter(|at| at.base == TimeBase::Absolute)
        .map(|at| at.micros)
        .ok_or_else(summary_error)
}

fn optional_summary_time(value: &Value, time: TimeConfig) -> Result<Option<i64>, String> {
    if value.is_null() {
        Ok(None)
    } else {
        summary_time(value, time).map(Some)
    }
}

fn nonnegative(value: &Value) -> Result<f64, String> {
    value
        .as_f64()
        .filter(|value| value.is_finite() && *value >= 0.0)
        .ok_or_else(summary_error)
}

fn read_day_summary(
    folder: &Path,
    date: Date,
    utc_minutes: i16,
) -> Result<Option<DaySummary>, String> {
    const MAX_SUMMARY_BYTES: u64 = 8 * 1024 * 1024;
    let file = match File::open(folder.join(format!("{date}.json"))) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(read_error(error)),
    };
    let mut bytes = Vec::new();
    file.take(MAX_SUMMARY_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(read_error)?;
    if bytes.len() as u64 > MAX_SUMMARY_BYTES {
        return Err(summary_error());
    }
    let data: Value = serde_json::from_slice(&bytes).map_err(|_| summary_error())?;
    if data["schema"].as_u64() != Some(2) || data["date"].as_str() != Some(&date.to_string()) {
        return Err(summary_error());
    }
    let time = TimeConfig {
        date,
        utc_offset_minutes: utc_minutes,
    };
    let observed_until = summary_time(&data["observed_until"], time)?;
    let intervals = data["map"]["intervals"]
        .as_array()
        .ok_or_else(summary_error)?;
    let mut map_intervals = Vec::new();
    for (index, interval) in intervals.iter().enumerate() {
        let from = summary_time(&interval["from"], time)?;
        let to = intervals
            .get(index + 1)
            .map(|next| summary_time(&next["from"], time))
            .transpose()?
            .unwrap_or(observed_until);
        let state = match interval["state"].as_str() {
            Some("ready") => MapState::Ready,
            Some("building") => MapState::Building,
            Some("none") => MapState::None,
            Some("unknown") => MapState::Unknown,
            _ => return Err(summary_error()),
        };
        let created_at = optional_summary_time(&interval["created_at"], time)?;
        map_intervals.push(HubMapInterval {
            from,
            to,
            state,
            created_at,
        });
    }
    let mut trackers = Vec::new();
    for tracker in data["trackers"].as_array().ok_or_else(summary_error)? {
        let slots = tracker["slots"]
            .as_array()
            .ok_or_else(summary_error)?
            .iter()
            .map(|slot| {
                slot.as_u64()
                    .and_then(|slot| u32::try_from(slot).ok())
                    .ok_or_else(summary_error)
            })
            .collect::<Result<Vec<_>, _>>()?;
        trackers.push(DayTracker {
            slots,
            tracking_s: nonnegative(&tracker["tracking_s"])?,
            lost_s: nonnegative(&tracker["lost_s"])?,
            losses: tracker["losses"].as_u64().ok_or_else(summary_error)?,
        });
    }
    let map_age_days = if data["map"]["age_days"].is_null() {
        None
    } else {
        Some(data["map"]["age_days"].as_i64().ok_or_else(summary_error)?)
    };
    Ok(Some(DaySummary {
        date,
        observed_until,
        map_age_days,
        map_intervals,
        trackers,
    }))
}

fn next_date(date: Date) -> Result<Date, String> {
    Date::new(date.year, date.month, date.day + 1)
        .or_else(|| Date::new(date.year, date.month + 1, 1))
        .or_else(|| {
            date.year
                .checked_add(1)
                .and_then(|year| Date::new(year, 1, 1))
        })
        .ok_or_else(night_usage)
}

fn night_metadata(source: &Source) -> Result<Vec<TimeInterval>, String> {
    let mut tracking: Vec<TimeInterval> = Vec::new();
    let mut previous = None;
    let mut relative = false;
    source.read(|input| {
        let at = input.row.time;
        relative |= at.base != TimeBase::Absolute;
        if let Some((session, time, status)) = previous
            && session == input.session
            && status == 200
            && at.micros > time
        {
            if let Some(last) = tracking.last_mut().filter(|last| last.to == time) {
                last.to = at.micros;
            } else {
                tracking.push(TimeInterval {
                    from: time,
                    to: at.micros,
                });
            }
        }
        previous = Some((input.session, at.micros, input.row.status()));
    })?;
    if relative {
        return Err("夜ごとの集計には絶対時刻の CSV が必要です。".to_owned());
    }
    Ok(tracking)
}

fn night_maps(
    source: &Source,
    device_index: u32,
    aliases: &mut MapAliases,
) -> Result<Vec<MapSession>, String> {
    let mut directories = BTreeSet::new();
    let mut files = Vec::new();
    for path in &source.paths {
        let Some(directory) = path
            .parent()
            .filter(|directory| directories.insert(directory.to_path_buf()))
        else {
            continue;
        };
        let mut group = Vec::new();
        for entry in fs::read_dir(directory).map_err(read_error)? {
            let entry = entry.map_err(read_error)?;
            if entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with("slam.log"))
                && entry.file_type().map_err(read_error)?.is_file()
            {
                group.push(entry.path());
            }
        }
        sort_slam_files(&mut group)?;
        files.extend(group);
    }
    read_maps(&files, source.time.date, device_index, aliases)
}

fn night_time(at: i64, utc_minutes: i16) -> String {
    let text = Clock {
        offset_us: 0,
        utc_minutes,
    }
    .text(Timestamp {
        micros: at,
        base: TimeBase::Absolute,
    });
    text.strip_suffix(".000").unwrap_or(&text).to_owned()
}

fn night_json(row: &NightRow, utc_minutes: i16) -> Value {
    let text = |at| night_time(at, utc_minutes);
    let mut value = json!({
        "basis": row.basis.as_str(),
        "from": text(row.from), "to": text(row.to),
        "role": map_role(row.role),
        "map_state": row.map_state.as_str(),
        "map_created_hub": row.map_created_hub.map(text),
        "map_age_days": row.map_age_days,
        "map_check": row.map_check.as_str(),
        "map_created_tracker": row.map_created_tracker.map(text),
        "comparable": row.comparable,
        "excluded": row.excluded.map(|excluded| excluded.as_str()),
        "kf_loaded": row.kf_loaded, "mp_loaded": row.mp_loaded,
        "kf_saved": row.kf_saved, "mp_saved": row.mp_saved,
        "fov_first": row.fov_first, "fov_last": row.fov_last,
        "tracking_s": row.tracking_s, "lost_s": row.lost_s,
        "lost_per_hour_s": row.lost_per_hour_s,
        "losses": row.losses, "by_kind": row.by_kind,
        "longest_chain_s": row.longest_chain_s,
    });
    value[row.basis.as_str()] = json!(row.date.to_string());
    if let Some(device_index) = row.device_index {
        value["device_index"] = json!(device_index);
    } else {
        value["slots"] = json!(row.slots);
    }
    value
}

fn run_night(args: impl Iterator<Item = OsString>, out: &mut impl Write) -> Result<(), String> {
    let Some(options) = parse_night(args)? else {
        return writeln!(out, "{NIGHT_USAGE}").map_err(read_error);
    };
    let (loss, mut join, map_match_s) = bundle_config(options.config.as_deref())?;
    let columns = columns(options.columns.as_deref())?;
    join.one_boot = options.one_boot;
    if !fs::metadata(&options.summaries)
        .map_err(read_error)?
        .is_dir()
    {
        return Err("集計の入力はフォルダーで指定してください。".to_owned());
    }
    let first = read_day_summary(&options.summaries, options.date, options.utc_minutes)?;
    let rows = if options.day {
        let summary = first.ok_or_else(|| "指定した日の集計がありません。".to_owned())?;
        day_rows(options.date, options.utc_minutes, &summary).map_err(|_| summary_error())?
    } else {
        let second = read_day_summary(
            &options.summaries,
            next_date(options.date)?,
            options.utc_minutes,
        )?;
        let summaries = [first, second].into_iter().flatten().collect::<Vec<_>>();
        let time = TimeConfig {
            date: match options.extraction_date {
                Some(date) => date,
                None => today()?,
            },
            utc_offset_minutes: options.utc_minutes,
        };
        let sources = options
            .inputs
            .iter()
            .map(|input| {
                if !fs::metadata(&input.path).map_err(read_error)?.is_dir() {
                    return Err("束の入力はフォルダーで指定してください。".to_owned());
                }
                let mut target = source(&input.path, columns.clone(), time, join)?;
                target.tombstones = read_tombstones(
                    &input.path,
                    options.tombstones.as_deref(),
                    time,
                    &loss.crash_process,
                )?;
                Ok(target)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut aliases = MapAliases::new();
        let mut devices = Vec::new();
        for (index, target) in sources.iter().enumerate() {
            let tracking = night_metadata(target)?;
            let report = if sources.len() == 1 {
                analyze(target, &loss, None)?.0
            } else {
                let mut collector = QueryCollector::default();
                let (_, _, meta) = analyze(target, &loss, Some(&mut collector))?;
                let others = sources
                    .iter()
                    .enumerate()
                    .filter(|(other, _)| *other != index)
                    .map(|(_, source)| (source.clone(), Some(0)))
                    .collect::<Vec<_>>();
                let mut resolved = resolve_others(&others, &collector.0, Some(TimeBase::Absolute))?;
                if meta.overlapping_sessions {
                    for value in resolved.0.values_mut() {
                        *value = None;
                    }
                }
                analyze(target, &loss, Some(&mut resolved))?.0
            };
            let device_index = options.inputs[index].device_index;
            let maps = night_maps(target, device_index, &mut aliases)?;
            devices.push(NightDevice {
                device_index,
                report,
                tracking,
                maps,
            });
        }
        night_rows(
            NightConfig {
                date: options.date,
                utc_offset_minutes: options.utc_minutes,
                clock_offset_s: options.offset_us as f64 / 1_000_000.0,
                map_match_s,
            },
            &summaries,
            &devices,
        )
        .map_err(|_| "夜ごとの集計の時刻か区間に不正な値があります。".to_owned())?
    };
    let rows = rows
        .iter()
        .map(|row| night_json(row, options.utc_minutes))
        .collect::<Vec<_>>();
    serde_json::to_writer_pretty(&mut *out, &rows)
        .map_err(|_| "集計を出力できませんでした。".to_owned())?;
    writeln!(out).map_err(|_| "集計を出力できませんでした。".to_owned())
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum AlignMode {
    #[default]
    Public,
    Correlate,
    Range,
}

impl AlignMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Correlate => "raw_correlate",
            Self::Range => "raw_range",
        }
    }
}

struct AlignOptions {
    recording: PathBuf,
    tracker: TrackerLabel,
    mode: AlignMode,
    common: Options,
}

fn align_usage() -> String {
    ALIGN_USAGE.to_owned()
}

fn parse_align(args: impl Iterator<Item = OsString>) -> Result<Option<AlignOptions>, String> {
    parse_pair(args, false)
}

fn parse_pair(
    mut args: impl Iterator<Item = OsString>,
    orient: bool,
) -> Result<Option<AlignOptions>, String> {
    let usage = || {
        if orient {
            ORIENT_USAGE.to_owned()
        } else {
            align_usage()
        }
    };
    let mut paths = Vec::new();
    let mut tracker = None;
    let mut mode = None;
    let mut common = Vec::new();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help" | "-h")
                if paths.is_empty() && tracker.is_none() && mode.is_none() && common.is_empty() =>
            {
                return if args.next().is_none() {
                    Ok(None)
                } else {
                    Err(usage())
                };
            }
            Some("--") => {
                paths.extend(args);
                break;
            }
            Some(flag @ ("--raw-correlate" | "--raw-range")) if !orient => {
                let value = if flag == "--raw-correlate" {
                    AlignMode::Correlate
                } else {
                    AlignMode::Range
                };
                if mode.replace(value).is_some() {
                    return Err(usage());
                }
            }
            Some("--tracker") => {
                let value = args.next().ok_or_else(usage)?;
                let bytes = value
                    .to_str()
                    .map(str::as_bytes)
                    .filter(|bytes| bytes.len() == 1 && bytes[0].is_ascii_uppercase())
                    .ok_or_else(usage)?;
                if tracker
                    .replace(TrackerLabel(char::from(bytes[0])))
                    .is_some()
                {
                    return Err(usage());
                }
            }
            Some("--one-boot") => common.push(arg),
            Some(
                "--columns" | "--config" | "--date" | "--clock-offset-s" | "--utc-offset"
                | "--format",
            ) => {
                if orient && arg == OsStr::new("--clock-offset-s") {
                    return Err(usage());
                }
                common.push(arg);
                common.push(args.next().ok_or_else(usage)?);
            }
            Some(value) if value.starts_with('-') => return Err(usage()),
            _ => paths.push(arg),
        }
    }
    if paths.len() != 2 {
        return Err(usage());
    }
    let tracker = tracker.ok_or_else(usage)?;
    let mut paths = paths.into_iter();
    let recording = PathBuf::from(paths.next().ok_or_else(usage)?);
    if recording.as_os_str().is_empty() {
        return Err(usage());
    }
    // Common bundle flags have exactly the same validation and defaults as
    // losses. The explicit delimiter also accepts a path beginning with '-'.
    let common = parse(
        std::iter::once(OsString::from("losses"))
            .chain(common)
            .chain([OsString::from("--"), paths.next().ok_or_else(usage)?]),
    )
    .map_err(|_| usage())?
    .ok_or_else(usage)?;
    Ok(Some(AlignOptions {
        recording,
        tracker,
        mode: mode.unwrap_or_default(),
        common,
    }))
}

fn recording_error() -> String {
    "ドングルの記録を読み取れませんでした。".to_owned()
}

fn align_time_error() -> String {
    "照合の入力には絶対時刻が必要です。時刻と時計の差を確かめてください。".to_owned()
}

fn wall_micros(wall_ms: i64) -> Result<i64, String> {
    wall_ms.checked_mul(1000).ok_or_else(align_time_error)
}

#[derive(Default)]
struct AlignRecording {
    poses: Vec<PoseSample>,
    omitted: Vec<OmittedSample>,
    bytes: Vec<ByteSample>,
}

fn align_recording(
    mut reader: RecordReader<impl io::BufRead>,
    tracker: TrackerLabel,
    mode: AlignMode,
) -> Result<AlignRecording, String> {
    let mut decoder = RecordingDecoder::new(reader.header().anonymized);
    let mut output = AlignRecording::default();
    while let Some(record) = reader.read_record().map_err(|_| recording_error())? {
        match record {
            Record::Input(report) => {
                let at = wall_micros(report.wall_ms)?;
                // Consume every report before filtering so alias assignment
                // agrees with export, including malformed headers and text.
                match decoder.decode(&report.bytes) {
                    ReportProjection::Pose(pose) if pose.tracker == Some(tracker) => {
                        if mode == AlignMode::Correlate {
                            for (offset, &value) in pose.tail().iter().enumerate() {
                                output.bytes.push(ByteSample {
                                    at,
                                    source: ByteSource::Pose,
                                    offset: 37 + offset,
                                    value,
                                });
                            }
                        }
                        output.poses.push(PoseSample {
                            at,
                            position: pose.position_m,
                            rotation_wxyz: pose.rotation_wxyz,
                            angular_velocity_rad_s: pose.angular_velocity_rad_s,
                            state: pose.tracking_status,
                            high_flags: pose.tracking_flags,
                            rotation_invalid: pose.failures.rotation,
                            other_invalid: pose.failures.other,
                        });
                    }
                    ReportProjection::Unclassified(body) if mode == AlignMode::Correlate => {
                        for (offset, &value) in body.as_bytes().iter().enumerate() {
                            output.bytes.push(ByteSample {
                                at,
                                source: ByteSource::Report29,
                                offset,
                                value,
                            });
                        }
                    }
                    _ => {}
                }
            }
            Record::Omitted {
                wall_ms,
                report_type: 0x28,
                tracker: Some(label),
                reason: OmittedReason::CheckFailed,
                ..
            } if mode == AlignMode::Public && label == tracker => {
                output.omitted.push(OmittedSample {
                    at: wall_micros(wall_ms)?,
                });
            }
            _ => {}
        }
    }
    Ok(output)
}

fn align_bundle(source: &Source) -> Result<Vec<BundleSample>, String> {
    alignment_bundle(source, |_| {})
}

fn alignment_bundle(
    source: &Source,
    mut orientation: impl FnMut(BundleOrientation),
) -> Result<Vec<BundleSample>, String> {
    let mut samples = Vec::new();
    let mut failed = false;
    source.read(|input| {
        if input.row.time.base == TimeBase::Absolute {
            if input.row.status() == 200
                && let Some(angles_rad) = input.row.vector(Column::ImuRot)
            {
                orientation(BundleOrientation {
                    at: input.row.time.micros,
                    angles_rad,
                });
            }
            samples.push(BundleSample {
                at: input.row.time,
                session: input.session,
                status: input.row.status(),
                imu_position: input.row.vector(Column::ImuPos),
                inlier: input.row.number(Column::Inlier),
            });
        } else {
            failed = true;
        }
    })?;
    if failed {
        return Err(align_time_error());
    }
    Ok(samples)
}

fn orient_config_error() -> String {
    "向きの設定に不明な項目か不正な値があります。".to_owned()
}

fn parse_orient_table(table: &toml::Table) -> Result<OrientConfig, String> {
    let mut config = OrientConfig::default();
    for (name, value) in table {
        let number = || {
            value
                .as_float()
                .or_else(|| value.as_integer().map(|value| value as f64))
                .ok_or_else(orient_config_error)
        };
        match name.as_str() {
            "max_dt_s" => config.max_dt_s = number()?,
            "step_s" => config.step_s = number()?,
            "max_rate_dps" => config.max_rate_dps = number()?,
            "min_pairs" => {
                config.min_pairs = value
                    .as_integer()
                    .and_then(|value| usize::try_from(value).ok())
                    .ok_or_else(orient_config_error)?;
            }
            "max_deg" => config.max_deg = number()?,
            "margin_deg" => config.margin_deg = number()?,
            _ => return Err(orient_config_error()),
        }
    }
    config.validate().map_err(|_| orient_config_error())?;
    Ok(config)
}

fn orient_config(path: Option<&Path>) -> Result<(OrientConfig, CameraAxis, JoinConfig), String> {
    let mut table = match path {
        Some(path) => read_settings(path)?,
        None => toml::Table::new(),
    };
    let orient = match table.remove("orient") {
        Some(value) => parse_orient_table(value.as_table().ok_or_else(orient_config_error)?)?,
        None => OrientConfig::default(),
    };
    let camera_axis = match table.remove("facing") {
        Some(value) => {
            facing::parse_config_table(value.as_table().ok_or_else(orient_config_error)?)?
                .camera_axis
        }
        None => CameraAxis::NegY,
    };
    let join = if table.is_empty() {
        JoinConfig::default()
    } else {
        bundle_config_table(table)?.1
    };
    Ok((orient, camera_axis, join))
}

fn orient_config_json(config: &OrientConfig, camera_axis: CameraAxis) -> Value {
    json!({
        "max_dt_s": config.max_dt_s,
        "step_s": config.step_s,
        "max_rate_dps": config.max_rate_dps,
        "min_pairs": config.min_pairs,
        "max_deg": config.max_deg,
        "margin_deg": config.margin_deg,
        "camera_axis": camera_axis.to_string(),
    })
}

fn orient_json(
    report: &OrientReport,
    tracker: TrackerLabel,
    offset_s: f64,
    config: &OrientConfig,
    camera_axis: CameraAxis,
) -> Value {
    json!({
        "schema": 1,
        "tool": "openut bundle orient",
        "tracker": tracker.0.to_string(),
        "offset_s": offset_s,
        "pairs": report.pairs,
        "skipped": { "fast": report.skipped.fast, "no_pose": report.skipped.no_pose },
        "determined": report.determined,
        "failed": report.failed.iter().map(|failure| failure.as_str()).collect::<Vec<_>>(),
        "candidates": report.candidates.iter().map(|candidate| json!({
            "euler": candidate.euler.to_string(),
            "median_deg": candidate.median_deg,
            "p95_deg": candidate.p95_deg,
            "camera_median_deg": candidate.camera_median_deg,
        })).collect::<Vec<_>>(),
        "config": orient_config_json(config, camera_axis),
    })
}

fn orient_text(out: &mut impl Write, report: &OrientReport, offset_s: f64) -> io::Result<()> {
    writeln!(
        out,
        "offset_s={offset_s:.6}\tpairs={}\tskipped.fast={}\tskipped.no_pose={}",
        report.pairs, report.skipped.fast, report.skipped.no_pose
    )?;
    if report.determined {
        writeln!(out, "読み方を決定できました。")?;
    } else {
        let failed = report
            .failed
            .iter()
            .map(|failure| failure.as_str())
            .collect::<Vec<_>>();
        writeln!(
            out,
            "読み方を決定できませんでした（{}）。",
            failed.join(", ")
        )?;
    }
    for candidate in &report.candidates {
        writeln!(
            out,
            "{}\tmedian_deg={:.6}\tp95_deg={:.6}\tcamera_median_deg={:.6}",
            candidate.euler, candidate.median_deg, candidate.p95_deg, candidate.camera_median_deg
        )?;
    }
    Ok(())
}

fn run_orient(args: impl Iterator<Item = OsString>, out: &mut impl Write) -> Result<(), String> {
    let Some(options) = parse_pair(args, true)? else {
        return writeln!(out, "{ORIENT_USAGE}\n\n{ORIENT_HELP}").map_err(read_error);
    };
    let common = &options.common;
    let (config, camera_axis, mut join) = orient_config(common.config.as_deref())?;
    join.one_boot = common.one_boot;
    let time = TimeConfig {
        date: match common.date {
            Some(date) => date,
            None => today()?,
        },
        utc_offset_minutes: common.utc_minutes,
    };
    let source = source(
        &common.input,
        columns(common.columns.as_deref())?,
        time,
        join,
    )?;
    let mut orientations = Vec::new();
    let bundle = alignment_bundle(&source, |orientation| orientations.push(orientation))?;
    // Raw recordings, exports and compressed session folders share this reader
    // and the export checks in RecordingDecoder. No device is opened.
    let reader = RecordReader::new(
        openut_dongle::record::session::open_recording(&options.recording)
            .map_err(|_| recording_error())?,
    )
    .map_err(|_| recording_error())?;
    let recording = align_recording(reader, options.tracker, AlignMode::Public)?;
    let alignment = estimate_offset(&bundle, &recording.poses, AlignConfig::default())
        .map_err(|_| "記録と束の時計の差を決められませんでした。".to_owned())?;
    let poses = recording
        .poses
        .iter()
        .map(|pose| PoseOrientation {
            at: pose.at,
            rotation_wxyz: pose.rotation_wxyz,
            angular_velocity_rad_s: pose.angular_velocity_rad_s,
            state: pose.state,
            valid: !pose.rotation_invalid
                && !pose.other_invalid
                && pose.position.is_some_and(|p| {
                    p.into_iter().all(f64::is_finite)
                        && p.into_iter().map(|value| value.powi(2)).sum::<f64>()
                            <= 100.0_f64.powi(2)
                }),
        })
        .collect::<Vec<_>>();
    let report = compare(
        &orientations,
        &poses,
        alignment.offset_s,
        &config,
        camera_axis,
    )
    .map_err(|_| "向きの照合に使う時刻か設定に不正な値があります。".to_owned())?;
    match common.format {
        Format::Json => {
            serde_json::to_writer_pretty(
                &mut *out,
                &orient_json(
                    &report,
                    options.tracker,
                    alignment.offset_s,
                    &config,
                    camera_axis,
                ),
            )
            .map_err(|_| "集計を出力できませんでした。".to_owned())?;
            writeln!(out).map_err(|_| "集計を出力できませんでした。".to_owned())
        }
        Format::Text => orient_text(out, &report, alignment.offset_s)
            .map_err(|_| "集計を出力できませんでした。".to_owned()),
    }
}

fn align_second_json(row: &AlignSecond, clock: Clock) -> Value {
    json!({
        "at": clock.text(Timestamp { micros: row.at, base: TimeBase::Absolute }),
        "dongle_states": row.dongle_states,
        "dongle_last_state": row.dongle_last_state,
        "high_flag_poses": row.high_flag_poses,
        "dongle_distance_m": row.dongle_distance_m,
        "omitted": row.omitted,
        "bundle_statuses": row.bundle_statuses,
        "imu_distance_m": row.imu_distance_m,
        "inlier_median": row.inlier_median,
    })
}

fn correlation_json(row: &ByteCorrelation) -> Value {
    json!({"source": row.source.as_str(), "offset": row.offset,
        "correlation": row.correlation, "pairs": row.pairs,
        "distinct_values": row.distinct_values})
}

fn range_json(row: &RawRange, clock: Clock) -> Value {
    json!({"loss": row.loss, "session": row.session,
        "start": clock.text(row.start), "end": clock.text(row.end),
        "poses": row.poses, "max_distance_m": row.max_distance_m,
        "end_distance_m": row.end_distance_m, "over_100m": row.over_100m,
        "rotation": row.rotation, "other": row.other})
}

fn align_text(
    out: &mut impl Write,
    mode: AlignMode,
    alignment: Alignment,
    rows: &[Value],
) -> io::Result<()> {
    writeln!(
        out,
        "offset_s={:.6}\tpaired_displacements={}\tsquared_error={}",
        alignment.offset_s, alignment.paired_displacements, alignment.squared_error
    )?;
    let fields: &[&str] = match mode {
        AlignMode::Public => &[
            "at",
            "dongle_states",
            "dongle_last_state",
            "high_flag_poses",
            "dongle_distance_m",
            "omitted",
            "bundle_statuses",
            "imu_distance_m",
            "inlier_median",
        ],
        AlignMode::Correlate => &[
            "source",
            "offset",
            "correlation",
            "pairs",
            "distinct_values",
        ],
        AlignMode::Range => &[
            "loss",
            "session",
            "start",
            "end",
            "poses",
            "max_distance_m",
            "end_distance_m",
            "over_100m",
            "rotation",
            "other",
        ],
    };
    writeln!(out, "{}", fields.join("\t"))?;
    for row in rows {
        for (index, field) in fields.iter().enumerate() {
            if index != 0 {
                write!(out, "\t")?;
            }
            let value = &row[*field];
            match value {
                Value::Null => write!(out, "-")?,
                Value::String(text) => write!(out, "{text}")?,
                other => write!(out, "{other}")?,
            }
        }
        writeln!(out)?;
    }
    Ok(())
}

fn run_align(args: impl Iterator<Item = OsString>, out: &mut impl Write) -> Result<(), String> {
    let Some(options) = parse_align(args)? else {
        return writeln!(out, "{ALIGN_USAGE}").map_err(read_error);
    };
    let reader = RecordReader::new(
        openut_dongle::record::session::open_recording(&options.recording)
            .map_err(|_| recording_error())?,
    )
    .map_err(|_| recording_error())?;
    match (options.mode, reader.header().anonymized) {
        (AlignMode::Public, false) => {
            return Err("通常の照合には匿名化した書き出しを指定してください。".to_owned());
        }
        (AlignMode::Correlate | AlignMode::Range, true) => {
            return Err("この集計には匿名化前の元の記録を指定してください。".to_owned());
        }
        _ => {}
    }
    let common = &options.common;
    let (config, mut join) = loss_config(common.config.as_deref())?;
    join.one_boot = common.one_boot;
    let time = TimeConfig {
        date: match common.date {
            Some(date) => date,
            None => today()?,
        },
        utc_offset_minutes: common.utc_minutes,
    };
    let source = source(
        &common.input,
        columns(common.columns.as_deref())?,
        time,
        join,
    )?;
    let bundle = align_bundle(&source)?;
    let recording = align_recording(reader, options.tracker, options.mode)?;
    let alignment = estimate_offset(&bundle, &recording.poses, AlignConfig::default())
        .map_err(|_| "記録と束の時計の差を決められませんでした。".to_owned())?;
    // Alignment/classification use the tracker clock. The common output offset
    // changes only displayed timestamps (loss-kinds 2.3, unlike night clipping).
    let clock = Clock {
        offset_us: common.offset_us,
        utc_minutes: common.utc_minutes,
    };
    let rows = match options.mode {
        AlignMode::Public => public_table(&bundle, &recording.poses, &recording.omitted, alignment)
            .map_err(|_| align_time_error())?
            .iter()
            .map(|row| align_second_json(row, clock))
            .collect::<Vec<_>>(),
        AlignMode::Correlate => raw_correlate(&bundle, &recording.bytes, alignment)
            .map_err(|_| align_time_error())?
            .iter()
            .map(correlation_json)
            .collect(),
        AlignMode::Range => {
            let report = analyze(&source, &config, None)?.0;
            raw_range(&report, &recording.poses, alignment)
                .map_err(|_| align_time_error())?
                .iter()
                .map(|row| range_json(row, clock))
                .collect()
        }
    };
    match common.format {
        Format::Json => {
            let report = json!({"mode": options.mode.as_str(), "offset_s": alignment.offset_s,
                "paired_displacements": alignment.paired_displacements,
                "squared_error": alignment.squared_error, "rows": rows});
            serde_json::to_writer_pretty(&mut *out, &report)
                .map_err(|_| "集計を出力できませんでした。".to_owned())?;
            writeln!(out).map_err(|_| "集計を出力できませんでした。".to_owned())
        }
        Format::Text => align_text(out, options.mode, alignment, &rows)
            .map_err(|_| "集計を出力できませんでした。".to_owned()),
    }
}
