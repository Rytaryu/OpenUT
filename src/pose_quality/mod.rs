//! Read-only offline analysis of existing dongle recording streams.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use openut_dongle::projection::{RecordingDecoder, ReportProjection};
use openut_dongle::record::{Record, RecordReader};
use openut_space::{Quat, Vec3};
use serde::Serialize;

pub mod analyze;
pub mod summary;

pub const USAGE: &str = "openut pose-quality PATH [--window-min 1..60]";
pub const HELP: &str = "ドングルの記録から、静止のゆれ、跳び、速度の不整合、先読みの誤差を集計します。\n--window-min で集計する区間の長さを分で指定します（既定10分）。";
pub const READ_ERROR: &str = "ドングルの記録を読めませんでした。";
pub const WINDOW_ERROR: &str = "--window-min は1〜60の整数にしてください。";

pub struct Options {
    pub path: PathBuf,
    pub window_min: u32,
}

pub fn parse_args(mut args: impl Iterator<Item = OsString>) -> Result<Option<Options>, String> {
    let usage = || USAGE.to_owned();
    let first = args.next().ok_or_else(usage)?;
    if first == "--help" || first == "-h" {
        return if args.next().is_none() {
            Ok(None)
        } else {
            Err(usage())
        };
    }
    let path = if first == "--" {
        args.next().ok_or_else(usage)?
    } else {
        if first.to_string_lossy().starts_with('-') {
            return Err(usage());
        }
        first
    };
    if path.is_empty() {
        return Err(usage());
    }
    let window_min = match args.next() {
        None => 10,
        Some(flag) if flag == "--window-min" => args
            .next()
            .and_then(|n| n.to_str()?.parse::<u32>().ok())
            .filter(|n| (1..=60).contains(n))
            .ok_or_else(|| WINDOW_ERROR.to_owned())?,
        Some(_) => return Err(usage()),
    };
    if args.next().is_some() {
        return Err(usage());
    }
    Ok(Some(Options {
        path: path.into(),
        window_min,
    }))
}

#[derive(Serialize)]
pub struct TrackerReport {
    pub tracker: char,
    #[serde(flatten)]
    pub analysis: analyze::TrackerAnalysis,
}

#[derive(Serialize)]
pub struct Report {
    pub window_min: u32,
    pub trackers: Vec<TrackerReport>,
}

fn vector(value: [f64; 3]) -> Vec3 {
    Vec3::new(value[0], value[1], value[2])
}

pub fn read(path: &Path, window_min: u32) -> io::Result<Report> {
    if !(1..=60).contains(&window_min) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut reader = RecordReader::new(openut_dongle::record::session::open_recording(path)?)
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    let mut decoder = RecordingDecoder::new(reader.header().anonymized);
    let mut trackers = BTreeMap::<char, Vec<analyze::Sample>>::new();
    while let Some(record) = reader.read_record()? {
        match record {
            Record::Input(report) => {
                if let ReportProjection::Pose(pose) = decoder.decode(&report.bytes)
                    && let Some(label) = pose.tracker
                {
                    let samples = trackers.entry(label.0).or_default();
                    let valid = pose
                        .position_m
                        .zip(pose.rotation_wxyz)
                        .zip(pose.velocity_m_s)
                        .zip(pose.angular_velocity_rad_s)
                        .filter(|_| !pose.failures.any());
                    let sample = valid
                        .map(|(((p, q), v), w)| analyze::Sample {
                            t_us: report.mono_us,
                            state: pose.tracking_status.unwrap_or(-1),
                            position: vector(p),
                            rotation: Quat::new(q[0], q[1], q[2], q[3]),
                            velocity: vector(v),
                            angular_velocity: vector(w),
                        })
                        .unwrap_or(analyze::Sample {
                            t_us: report.mono_us,
                            state: -1,
                            position: Vec3::ZERO,
                            rotation: Quat::IDENTITY,
                            velocity: Vec3::ZERO,
                            angular_velocity: Vec3::ZERO,
                        });
                    samples.push(sample);
                }
            }
            Record::Omitted {
                mono_us,
                tracker: Some(label),
                report_type: 0x28,
                ..
            } => trackers.entry(label.0).or_default().push(analyze::Sample {
                t_us: mono_us,
                state: -1,
                position: Vec3::ZERO,
                rotation: Quat::IDENTITY,
                velocity: Vec3::ZERO,
                angular_velocity: Vec3::ZERO,
            }),
            _ => {}
        }
    }
    let trackers = trackers
        .into_iter()
        .map(|(tracker, samples)| {
            analyze::analyze(&samples, window_min)
                .map(|analysis| TrackerReport { tracker, analysis })
        })
        .collect::<Result<_, _>>()
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    Ok(Report {
        window_min,
        trackers,
    })
}

pub fn run(args: impl Iterator<Item = OsString>, out: &mut impl Write) -> Result<(), String> {
    let Some(options) = parse_args(args)? else {
        return writeln!(out, "{USAGE}\n{HELP}")
            .map_err(|_| "集計結果を表示できませんでした。".to_owned());
    };
    let report = read(&options.path, options.window_min).map_err(|_| READ_ERROR.to_owned())?;
    summary::write(&report, out).map_err(|_| "集計結果を表示できませんでした。".to_owned())
}
