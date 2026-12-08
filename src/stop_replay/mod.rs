//! Offline measurements from existing dongle recordings, without device access.

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use openut_dongle::{decode::DongleEvent, record::session::open_recording, replay::Replay};
use openut_space::{AxisMap, Vec3};

pub mod analyze;
pub mod summary;

use analyze::{Sample, TrackerAnalysis, analyze_track};

pub const USAGE: &str = "openut stop-replay <記録> [--stop-horizon-ms 0..60] [--out FILE]";
pub const HORIZON_ERROR: &str = "--stop-horizon-ms は 0〜60 の整数にしてください。";
pub const READ_ERROR: &str = "記録を読み込めませんでした。";
pub const EMPTY_ERROR: &str = "記録に解析できる姿勢がありません。";
pub const OUTPUT_ERROR: &str =
    "要約を新しいファイルに保存できませんでした。既存のファイルは上書きしません。";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Options {
    pub input: PathBuf,
    pub stop_horizon_ms: u32,
    pub out: Option<PathBuf>,
}

pub fn parse_args(args: impl Iterator<Item = OsString>) -> Result<Option<Options>, String> {
    let mut args = args.peekable();
    if args
        .peek()
        .is_some_and(|flag| flag == "--help" || flag == "-h")
    {
        args.next();
        return if args.next().is_none() {
            Ok(None)
        } else {
            Err(USAGE.to_owned())
        };
    }
    let mut input = None;
    let mut stop_horizon_ms = None;
    let mut out = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--stop-horizon-ms") if stop_horizon_ms.is_none() => {
                let value = args
                    .next()
                    .and_then(|value| {
                        let value = value.to_str()?;
                        (!value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
                            .then(|| value.parse::<u32>().ok())
                            .flatten()
                    })
                    .filter(|value| *value <= 60)
                    .ok_or_else(|| HORIZON_ERROR.to_owned())?;
                stop_horizon_ms = Some(value);
            }
            Some("--out") if out.is_none() => {
                out = Some(PathBuf::from(
                    args.next()
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| USAGE.to_owned())?,
                ));
            }
            Some(value) if value.starts_with('-') => return Err(USAGE.to_owned()),
            _ if input.is_none() && !arg.is_empty() => input = Some(PathBuf::from(arg)),
            _ => return Err(USAGE.to_owned()),
        }
    }
    Ok(Some(Options {
        input: input.ok_or_else(|| USAGE.to_owned())?,
        stop_horizon_ms: stop_horizon_ms.unwrap_or(25),
        out,
    }))
}

pub fn analyze_recording(
    input: impl BufRead,
    horizon_ms: u32,
    axis_map: Option<AxisMap>,
) -> Result<Vec<TrackerAnalysis>, String> {
    if horizon_ms > 60 {
        return Err(HORIZON_ERROR.to_owned());
    }
    let mut replay = Replay::new(input).map_err(|_| READ_ERROR.to_owned())?;
    let mut trackers: Vec<(char, Vec<Sample>)> = Vec::new();
    while let Some(step) = replay.read_step().map_err(|_| READ_ERROR.to_owned())? {
        let Some(event) = step.event else {
            continue;
        };
        let tracker = match &event {
            DongleEvent::Pose { tracker, .. }
            | DongleEvent::Pair { tracker, .. }
            | DongleEvent::Text { tracker, .. } => tracker.0,
            _ => continue,
        };
        let index = trackers
            .iter()
            .position(|(label, _)| *label == tracker)
            .unwrap_or_else(|| {
                trackers.push((tracker, Vec::new()));
                trackers.len() - 1
            });
        match event {
            DongleEvent::Pose { sample, .. } => {
                let [x, y, z] = sample.position_m.map(f64::from);
                let [vx, vy, vz] = sample.velocity_m_s.map(f64::from);
                trackers[index].1.push(Sample {
                    time_us: step.mono_us,
                    position: Vec3::new(x, y, z),
                    velocity: Vec3::new(vx, vy, vz),
                    tracking: sample.tracking_status == 2,
                });
            }
            DongleEvent::Pair { .. } => {
                trackers[index].1.push(Sample {
                    time_us: step.mono_us,
                    position: Vec3::ZERO,
                    velocity: Vec3::ZERO,
                    tracking: false,
                });
            }
            _ => {}
        }
    }
    trackers.retain(|(_, samples)| samples.iter().any(|sample| sample.tracking));
    if trackers.is_empty() {
        return Err(EMPTY_ERROR.to_owned());
    }
    Ok(trackers
        .into_iter()
        .map(|(_, samples)| analyze_track(&samples, horizon_ms, axis_map))
        .collect())
}

pub fn report(path: &Path, horizon_ms: u32, axis_map: Option<AxisMap>) -> Result<String, String> {
    let input = open_recording(path).map_err(|_| READ_ERROR.to_owned())?;
    Ok(summary::render(
        &analyze_recording(input, horizon_ms, axis_map)?,
        horizon_ms,
    ))
}

/// Choose exactly the persisted runtime axis map; invalid persisted state does
/// not silently invent the world-space downward direction.
pub fn default_axis_map() -> Option<AxisMap> {
    if let Some(root) = std::env::var_os("APPDATA") {
        let path = PathBuf::from(root).join("OpenUT").join("calibration.json");
        match path.try_exists() {
            Ok(true) => {
                return crate::calib_file::read(&path)
                    .ok()
                    .flatten()
                    .map(|record| record.axis_map);
            }
            Err(_) => return None,
            Ok(false) => {}
        }
    }
    let paths = crate::paths::AppPaths::resolve(None, None);
    let Some(path) = paths.config else {
        return Some(crate::config::RunConfig::default().axis_map);
    };
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Some(crate::config::RunConfig::default().axis_map);
        }
        Err(_) => return None,
    };
    let parsed: toml::Value = toml::from_str(&text).ok()?;
    // An earlier unrelated validation error (for example port=0) must not
    // conceal an explicitly invalid axis map in RunConfig's first warning.
    if let Some(space) = parsed.get("space") {
        let space = space.as_table()?;
        if let Some(value) = space.get("axis_map") {
            let axis: AxisMap = value.as_str()?.parse().ok()?;
            if axis.group().handedness != openut_space::Handedness::Preserving {
                return None;
            }
        }
    }
    // For a known axis, preserve the runtime's whole-config fallback when an
    // unrelated fatal setting is invalid; absent config uses its default M.
    Some(
        crate::config::RunConfig::parse(&text)
            .unwrap_or_default()
            .axis_map,
    )
}

pub fn run(options: Options) -> Result<(), String> {
    let text = report(&options.input, options.stop_horizon_ms, default_axis_map())?;
    if let Some(out) = options.out {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&out)
            .map_err(|_| OUTPUT_ERROR.to_owned())?;
        if file
            .write_all(text.as_bytes())
            .and_then(|()| file.flush())
            .is_err()
        {
            drop(file);
            let _ = fs::remove_file(out);
            return Err(OUTPUT_ERROR.to_owned());
        }
        Ok(())
    } else {
        io::stdout()
            .lock()
            .write_all(text.as_bytes())
            .map_err(|_| "要約を表示できませんでした。".to_owned())
    }
}
