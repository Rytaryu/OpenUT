//! Versioned calibration samples without device or computer identifiers.

use std::cmp::Reverse;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use openut_space::calib::{CalibrationConfig, CalibrationError, TimedSample};
use openut_space::{Pose, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::calib_flow::CalibrationFailure;
use crate::steamvr::client::PoseDiagnostics;

const VERSION: u32 = 1;
const RETAINED_ATTEMPTS: usize = 20;
const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct AttemptTrace {
    pub started_at_unix_ms: u64,
    pub config: CalibrationConfig,
    pub elapsed: Duration,
    /// Input order is significant even when successive samples have older timestamps.
    pub events: Vec<AttemptEvent>,
    pub end: AttemptEnd,
    pub steamvr: Option<PoseDiagnostics>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AttemptEvent {
    /// `device` is the zero-based slot allocated by OpenUT for this run.
    Tracker {
        device: u32,
        sample: TimedSample,
    },
    /// `device` is the index reported by SteamVR for this controller.
    Controller {
        device: u32,
        sample: TimedSample,
    },
    Tick {
        at: Duration,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptEnd {
    Completed,
    Cancelled,
    Failed(#[serde(with = "SavedFailure")] CalibrationFailure),
    /// The supplied replay settings did not reach an outcome in the recorded time.
    Incomplete,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "CalibrationFailure", rename_all = "snake_case")]
enum SavedFailure {
    Fit(#[serde(with = "SavedFitError")] CalibrationError),
    MissingControllerSamples,
    InsufficientTrackerMotion,
    InsufficientPairedMotion,
    AxisSolveFailed,
    SpaceUnavailable,
    SpaceChanged,
    SaveFailed,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "CalibrationError", rename_all = "snake_case")]
enum SavedFitError {
    MoreRotation,
    Uncorrelated,
    GripSlipped,
    AxisMismatch,
    ScaleOutOfRange,
    TimedOut,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "CalibrationConfig", deny_unknown_fields)]
struct SavedConfig {
    sample_hz: u32,
    timeout: Duration,
    max_offset_ms: i32,
    offset_step_ms: i32,
    min_correlation: f64,
    max_sample_gap: Duration,
    min_motion_rad: f64,
    min_axis_separation_rad: f64,
    min_pair_rotation_rad: f64,
    min_pivot_ratio: f64,
    max_position_rms_m: f64,
    max_orientation_spread_rad: f64,
    max_vertical_axis_error: f64,
    min_axis_residual_ratio: f64,
    min_scale: f64,
    max_scale: f64,
    fix_scale: bool,
}

#[derive(Deserialize, Serialize)]
struct SavedTrace {
    version: u32,
    started_at_unix_ms: u64,
    #[serde(with = "SavedConfig")]
    config: CalibrationConfig,
    elapsed: Duration,
    events: Vec<SavedEvent>,
    end: AttemptEnd,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    steamvr: Option<PoseDiagnostics>,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum SavedEvent {
    Tracker {
        device: u32,
        #[serde(flatten)]
        sample: SavedSample,
    },
    Controller {
        device: u32,
        #[serde(flatten)]
        sample: SavedSample,
    },
    Tick {
        at: Duration,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize, Serialize)]
struct SavedSample {
    at: Duration,
    position_m: [f64; 3],
    rotation_wxyz: [f64; 4],
}

impl From<TimedSample> for SavedSample {
    fn from(sample: TimedSample) -> Self {
        let Vec3 { x, y, z } = sample.pose.position;
        let Quat {
            w,
            x: qx,
            y: qy,
            z: qz,
        } = sample.pose.rotation;
        Self {
            at: sample.at,
            position_m: [x, y, z],
            rotation_wxyz: [w, qx, qy, qz],
        }
    }
}

impl From<SavedSample> for TimedSample {
    fn from(sample: SavedSample) -> Self {
        let [x, y, z] = sample.position_m;
        let [w, qx, qy, qz] = sample.rotation_wxyz;
        Self {
            at: sample.at,
            pose: Pose {
                position: Vec3::new(x, y, z),
                rotation: Quat::new(w, qx, qy, qz),
            },
        }
    }
}

impl From<AttemptEvent> for SavedEvent {
    fn from(event: AttemptEvent) -> Self {
        match event {
            AttemptEvent::Tracker { device, sample } => Self::Tracker {
                device,
                sample: sample.into(),
            },
            AttemptEvent::Controller { device, sample } => Self::Controller {
                device,
                sample: sample.into(),
            },
            AttemptEvent::Tick { at } => Self::Tick { at },
        }
    }
}

impl SavedEvent {
    fn into_event(self) -> Option<AttemptEvent> {
        Some(match self {
            Self::Tracker { device, sample } => AttemptEvent::Tracker {
                device,
                sample: sample.into(),
            },
            Self::Controller { device, sample } => AttemptEvent::Controller {
                device,
                sample: sample.into(),
            },
            Self::Tick { at } => AttemptEvent::Tick { at },
            Self::Unknown => return None,
        })
    }
}

/// Reads a complete trace from disk without reordering events or normalizing poses.
pub fn read(path: &Path) -> io::Result<AttemptTrace> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let saved = serde_json::from_slice::<SavedTrace>(&bytes).map_err(invalid_read)?;
    if saved.version != VERSION {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(AttemptTrace {
        started_at_unix_ms: saved.started_at_unix_ms,
        config: saved.config,
        elapsed: saved.elapsed,
        events: saved
            .events
            .into_iter()
            .filter_map(SavedEvent::into_event)
            .collect(),
        end: saved.end,
        steamvr: saved.steamvr,
    })
}

/// Commits a complete trace to its own file and keeps the 20 newest attempts.
pub fn write(directory: &Path, trace: &AttemptTrace) -> io::Result<()> {
    if !trace_values_are_finite(trace) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let saved = SavedTrace {
        version: VERSION,
        started_at_unix_ms: trace.started_at_unix_ms,
        config: trace.config.clone(),
        elapsed: trace.elapsed,
        events: trace.events.iter().copied().map(SavedEvent::from).collect(),
        end: trace.end,
        steamvr: trace.steamvr.clone(),
    };
    let mut bytes = serde_json::to_vec(&saved).map_err(invalid_write)?;
    bytes.push(b'\n');
    if bytes.len() > MAX_FILE_BYTES {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    fs::create_dir_all(directory)?;
    let (destination, temporary, mut file) = reserve_file(directory, trace.started_at_unix_ms)?;
    let written = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    let committed = written.and_then(|()| fs::rename(&temporary, destination));
    if committed.is_err() {
        let _ = fs::remove_file(temporary);
    }
    committed?;

    let mut files = attempt_files(directory)?;
    files.sort_unstable_by_key(|(order, _)| Reverse(*order));
    for (_, path) in files.into_iter().skip(RETAINED_ATTEMPTS) {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn trace_values_are_finite(trace: &AttemptTrace) -> bool {
    let config = &trace.config;
    [
        config.min_correlation,
        config.min_motion_rad,
        config.min_axis_separation_rad,
        config.min_pair_rotation_rad,
        config.min_pivot_ratio,
        config.max_position_rms_m,
        config.max_orientation_spread_rad,
        config.max_vertical_axis_error,
        config.min_axis_residual_ratio,
        config.min_scale,
        config.max_scale,
    ]
    .into_iter()
    .all(f64::is_finite)
        && trace.events.iter().all(|event| {
            let sample = match event {
                AttemptEvent::Tracker { sample, .. } | AttemptEvent::Controller { sample, .. } => {
                    sample
                }
                AttemptEvent::Tick { .. } => return true,
            };
            let Vec3 { x, y, z } = sample.pose.position;
            let Quat {
                w,
                x: qx,
                y: qy,
                z: qz,
            } = sample.pose.rotation;
            [x, y, z, w, qx, qy, qz].into_iter().all(f64::is_finite)
        })
}

fn invalid_read(_: serde_json::Error) -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn invalid_write(_: serde_json::Error) -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

fn reserve_file(directory: &Path, start_ms: u64) -> io::Result<(PathBuf, PathBuf, File)> {
    let mut sequence = attempt_files(directory)?
        .into_iter()
        .filter_map(|((time, sequence), _)| (time == start_ms).then_some(sequence))
        .max()
        .map_or(Ok(0), next_sequence)?;

    loop {
        let name = format!("attempt-{start_ms:020}-{sequence:020}.json");
        let destination = directory.join(&name);
        // The temporary name reserves the final name across concurrent writers.
        let temporary = directory.join(format!(".{name}.tmp"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => match fs::symlink_metadata(&destination) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Ok((destination, temporary, file));
                }
                result => {
                    drop(file);
                    fs::remove_file(temporary)?;
                    result?;
                }
            },
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        sequence = next_sequence(sequence)?;
    }
}

fn next_sequence(sequence: u64) -> io::Result<u64> {
    sequence
        .checked_add(1)
        .ok_or_else(|| io::ErrorKind::AlreadyExists.into())
}

fn attempt_files(directory: &Path) -> io::Result<Vec<((u64, u64), PathBuf)>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(order) = name.to_str().and_then(attempt_order)
            && entry.file_type()?.is_file()
        {
            files.push((order, entry.path()));
        }
    }
    Ok(files)
}

fn attempt_order(name: &str) -> Option<(u64, u64)> {
    let (time, sequence) = name
        .strip_prefix("attempt-")?
        .strip_suffix(".json")?
        .split_once('-')?;
    if time.len() != 20
        || sequence.len() != 20
        || !time
            .bytes()
            .chain(sequence.bytes())
            .all(|digit| digit.is_ascii_digit())
    {
        return None;
    }
    Some((time.parse().ok()?, sequence.parse().ok()?))
}

#[cfg(test)]
mod tests;
