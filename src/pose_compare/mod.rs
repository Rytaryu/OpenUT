//! Read-only comparison of SteamVR tracker poses from two drivers.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub mod analyze;
pub mod csv;
pub mod sample;
pub mod summary;

pub const USAGE: &str = "openut pose-compare [--seconds 5..120] | openut pose-compare --from CSV";
pub const SECONDS_ERROR: &str = "--seconds は 5〜120 の整数にしてください。";
pub const CSV_ERROR: &str = "pose-compare の CSV を読めませんでした。";
pub const WINDOWS_ONLY: &str = "pose-compare は Windows でだけ使えます。";
pub const STEAMVR_UNAVAILABLE: &str =
    "SteamVR が動いていません。SteamVR を起動してから、もう一度実行してください。";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Options {
    pub seconds: u32,
    pub from: Option<PathBuf>,
}

pub fn parse_args(mut args: impl Iterator<Item = OsString>) -> Result<Option<Options>, String> {
    match args.next().as_deref().and_then(std::ffi::OsStr::to_str) {
        None => Ok(Some(Options {
            seconds: 20,
            from: None,
        })),
        Some("--help" | "-h") if args.next().is_none() => Ok(None),
        Some("--seconds") => {
            let seconds = args
                .next()
                .and_then(|value| value.to_str()?.parse::<u32>().ok())
                .filter(|value| (5..=120).contains(value))
                .ok_or_else(|| SECONDS_ERROR.to_owned())?;
            if args.next().is_some() {
                return Err(USAGE.to_owned());
            }
            Ok(Some(Options {
                seconds,
                from: None,
            }))
        }
        Some("--from") => {
            let path = args
                .next()
                .filter(|path| !path.is_empty())
                .filter(|path| !path.to_string_lossy().starts_with("--"))
                .ok_or_else(|| USAGE.to_owned())?;
            if args.next().is_some() {
                return Err(USAGE.to_owned());
            }
            Ok(Some(Options {
                seconds: 0,
                from: Some(path.into()),
            }))
        }
        _ => Err(USAGE.to_owned()),
    }
}

/// Recomputes only data retained in the existing local CSV, without connecting or writing.
pub fn replay_csv(path: &Path) -> Result<String, String> {
    let replay = (|| {
        let reader = std::io::BufReader::new(std::fs::File::open(path)?);
        csv::capture_from_rows(csv::read_csv(reader)?)
    })()
    .map_err(|_| CSV_ERROR.to_owned())?;
    let analysis = analyze_capture(&replay);
    Ok(summary::format_replay_summary(&replay, &analysis))
}

pub fn analyze_capture(capture: &sample::Capture) -> analyze::Analysis {
    let mut devices: BTreeMap<u32, analyze::Device> = BTreeMap::new();
    let mut changed = BTreeSet::new();
    for row in &capture.rows {
        let openut = row.device.driver == sample::Driver::OpenUt;
        let device = devices
            .entry(row.device.index)
            .or_insert_with(|| analyze::Device {
                device: row.device.index,
                openut,
                name_number: row.device.name_number.filter(|_| openut),
                samples: Vec::new(),
            });
        if device.openut != openut
            || device.name_number != row.device.name_number.filter(|_| openut)
        {
            changed.insert(device.device);
        }
        let predicted = row
            .predicted
            .filter(|pose| pose.connected && pose.valid && pose.result == 200);
        device.samples.push(analyze::Sample {
            t_us: row.t_us,
            h_seconds: row.h_s,
            connected: row.now.connected,
            valid: row.now.valid,
            running_ok: row.now.result == 200,
            p0: row.now.position,
            q0: row.now.rotation,
            ph: predicted.map(|pose| pose.position),
            qh: predicted.map(|pose| pose.rotation),
            velocity: row.now.velocity,
            angular_velocity: row.now.angular_velocity,
        });
    }
    let devices: Vec<_> = devices
        .into_values()
        .filter(|device| !changed.contains(&device.device))
        .collect();
    let mut result = analyze::analyze(&devices);
    let mut horizons: Vec<_> = capture
        .horizons_s
        .iter()
        .copied()
        .filter(|value| value.is_finite() && (0.0..=0.2).contains(value))
        .map(|value| value * 1_000.0)
        .collect();
    horizons.sort_by(f64::total_cmp);
    if !horizons.is_empty() {
        let n = horizons.len();
        result.h_ms = Some(analyze::Distribution {
            median: if n % 2 == 0 {
                horizons[n / 2 - 1] * 0.5 + horizons[n / 2] * 0.5
            } else {
                horizons[n / 2]
            },
            p95: horizons[(n * 95).div_ceil(100) - 1],
            max: horizons[n - 1],
        });
    }
    result
}

pub fn run(options: Options) -> Result<(), String> {
    if let Some(path) = options.from {
        let text = replay_csv(&path)?;
        return io::stdout()
            .lock()
            .write_all(text.as_bytes())
            .map_err(|_| "要約を表示できませんでした。".to_owned());
    }
    run_capture(options.seconds)
}

#[cfg(not(windows))]
fn run_capture(_seconds: u32) -> Result<(), String> {
    Err(WINDOWS_ONLY.to_owned())
}

#[cfg(windows)]
fn run_capture(seconds: u32) -> Result<(), String> {
    let mut backend = crate::steamvr::pose_compare_backend()?;
    let capture = sample::collect(&mut backend, seconds, &mut sample::RealtimeClock::default());
    let analysis = analyze_capture(&capture);
    let text = summary::format_summary(&capture, &analysis);
    let directory = crate::paths::AppPaths::resolve(None, None)
        .pose_compare_dir()
        .ok_or_else(|| "測定結果の保存先を使えません。".to_owned())?;
    save(&capture, &text, &directory, std::time::SystemTime::now())
        .map_err(|_| "測定結果を保存できませんでした。".to_owned())?;
    io::stdout()
        .lock()
        .write_all(text.as_bytes())
        .map_err(|_| "要約を表示できませんでした。".to_owned())
}

/// Creates a new local-only CSV and a shareable numeric summary without overwriting a run.
pub fn save(
    capture: &sample::Capture,
    text: &str,
    directory: &std::path::Path,
    at: std::time::SystemTime,
) -> io::Result<()> {
    use openut_core::time::{LogTime, UtcOffset};
    use std::fs::{self, OpenOptions};
    use std::io::{BufWriter, Write};

    let duration = at
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| io::Error::other("invalid UTC time"))?;
    let millis =
        i64::try_from(duration.as_millis()).map_err(|_| io::Error::other("invalid UTC time"))?;
    let (date, clock) = LogTime(millis).to_local(UtcOffset(0));
    let stem = format!(
        "{date}T{:02}-{:02}-{:02}.{:09}Z",
        clock.hour,
        clock.minute,
        clock.second,
        duration.subsec_nanos()
    );
    fs::create_dir_all(directory)?;
    let csv_path = directory.join(format!("{stem}.csv"));
    let text_path = directory.join(format!("{stem}.txt"));
    let mut csv_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&csv_path)?;
    let result = (|| {
        let mut text_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&text_path)?;
        let written = (|| {
            {
                let mut writer = BufWriter::new(&mut csv_file);
                csv::write_csv(&capture.rows, &mut writer)?;
                writer.flush()?;
            }
            text_file.write_all(text.as_bytes())?;
            text_file.sync_all()?;
            csv_file.sync_all()
        })();
        drop(text_file);
        if written.is_err() {
            let _ = fs::remove_file(&text_path);
        }
        written
    })();
    drop(csv_file);
    if result.is_err() {
        let _ = fs::remove_file(&csv_path);
    }
    result
}
