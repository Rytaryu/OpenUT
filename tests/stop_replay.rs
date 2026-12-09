use std::f64::consts::PI;
use std::ffi::OsString;
use std::fs;
use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use flate2::{Compression, write::GzEncoder};
use openut::stop_replay::{
    self,
    analyze::{Sample, analyze_track},
};
use openut_dongle::record::{Device, Header, Mode, RawReport, Record, RecordReader, RecordWriter};
use openut_space::{AxisMap, Calibration, Pose, Quat, Vec3};

#[derive(Clone, Copy)]
enum Motion {
    Smooth,
    Fast,
}

// Analytic 35 cm motions are independent of the analyzer and its C3 filter.
// Smooth is the minimum-jerk M1; Fast is M2 with raised-cosine speed ramps.
fn motion(kind: Motion, t: f64) -> (f64, f64, f64) {
    let distance = 0.35;
    if t <= 0.0 {
        return (0.0, 0.0, 0.0);
    }
    match kind {
        Motion::Smooth => {
            let duration = 0.45;
            if t >= duration {
                return (distance, 0.0, 0.0);
            }
            let u = t / duration;
            (
                distance * (10.0 * u.powi(3) - 15.0 * u.powi(4) + 6.0 * u.powi(5)),
                distance / duration * (30.0 * u.powi(2) - 60.0 * u.powi(3) + 30.0 * u.powi(4)),
                distance / duration.powi(2) * (60.0 * u - 180.0 * u.powi(2) + 120.0 * u.powi(3)),
            )
        }
        Motion::Fast => {
            let rise = 0.25;
            let fall = 0.15;
            let speed = 1.75;
            if t >= rise + fall {
                return (distance, 0.0, 0.0);
            }
            if t <= rise {
                let angle = PI * t / rise;
                (
                    speed * 0.5 * (t - rise / PI * angle.sin()),
                    speed * 0.5 * (1.0 - angle.cos()),
                    speed * 0.5 * PI / rise * angle.sin(),
                )
            } else {
                let dt = t - rise;
                let angle = PI * dt / fall;
                (
                    speed * 0.5 * rise + speed * 0.5 * (dt + fall / PI * angle.sin()),
                    speed * 0.5 * (1.0 + angle.cos()),
                    -speed * 0.5 * PI / fall * angle.sin(),
                )
            }
        }
    }
}

fn repeated_motions(kinds: &[Motion], directions: &[Vec3], distorted: bool) -> Vec<Sample> {
    let mut samples = Vec::new();
    let mut origin = Vec3::new(123.456_789, -234.567_891, 345.678_912);
    for (index, &kind) in kinds.iter().enumerate() {
        let direction = directions[index % directions.len()];
        for step in 0..250 {
            let local = step as f64 * 0.008 - 0.6;
            let (p, v, a) = motion(kind, local);
            samples.push(Sample {
                time_us: (index as u64 * 2_000_000) + step * 8_000,
                position: origin + direction * (p - if distorted { 0.002 * a } else { 0.0 }),
                velocity: direction * v,
                tracking: true,
            });
        }
        origin = origin + direction * 0.35;
    }
    samples
}

fn diagonal() -> Vec3 {
    Vec3::new(2.0 / 3.0, -1.0 / 3.0, 2.0 / 3.0)
}

fn eight_motions() -> Vec<Sample> {
    repeated_motions(
        &[
            Motion::Smooth,
            Motion::Fast,
            Motion::Smooth,
            Motion::Fast,
            Motion::Smooth,
            Motion::Fast,
            Motion::Smooth,
            Motion::Fast,
        ],
        &[diagonal(), diagonal() * -1.0],
        false,
    )
}

#[test]
fn eight_synthetic_m1_m2_stops_recover_the_direct_overshoot_and_limit_added_lag() {
    let samples = eight_motions();
    let analysis = analyze_track(&samples, 25, Some(AxisMap::IDENTITY));
    assert_eq!(analysis.stops.count, 8);
    assert!(analysis.stops.raw.unwrap().max < 0.000_3);
    assert_eq!(analysis.stops.horizons.len(), 4);
    let at_25 = analysis
        .stops
        .horizons
        .iter()
        .find(|horizon| horizon.horizon_ms == 25)
        .unwrap();
    let mut direct = Vec::new();
    for kind in [Motion::Smooth, Motion::Fast] {
        let maximum = (0..250)
            .map(|step| {
                let (p, v, _) = motion(kind, step as f64 * 0.008 - 0.6);
                (p + v * 0.025 - 0.35).max(0.0)
            })
            .fold(0.0, f64::max);
        direct.push(maximum);
    }
    let expected_median = (direct[0] + direct[1]) * 0.5;
    assert!(
        (at_25.current.unwrap().median - expected_median).abs() < 0.000_3,
        "direct {direct:?}; actual {at_25:?}"
    );
    assert!(at_25.candidate.unwrap().max < 0.000_5, "{at_25:?}");
    assert!(
        analysis.deceleration_lag.unwrap().max < 0.002,
        "{analysis:?}"
    );
    assert!(
        analysis.other_difference.unwrap().max < 0.000_001,
        "{analysis:?}"
    );
}

#[test]
fn tracker_position_overshoot_is_measured_independently_of_display_prediction() {
    let samples = repeated_motions(&[Motion::Fast; 4], &[diagonal()], true);
    let analysis = analyze_track(&samples, 25, Some(AxisMap::IDENTITY));
    assert_eq!(analysis.stops.count, 4);
    let direct = (0..=400_000)
        .step_by(1_000)
        .map(|us| {
            let (p, _, a) = motion(Motion::Fast, us as f64 / 1_000_000.0);
            (p - 0.002 * a - 0.35).max(0.0)
        })
        .fold(0.0, f64::max);
    let actual = analysis.stops.raw.unwrap().median;
    assert!(
        (actual - direct).abs() / direct < 0.1,
        "{actual} vs {direct}"
    );
}

#[test]
fn downward_stops_use_the_supplied_axis_map_and_can_be_unavailable() {
    let samples = repeated_motions(
        &[Motion::Fast; 8],
        &[Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, -1.0, 0.0)],
        false,
    );
    let identity = analyze_track(&samples, 25, Some(AxisMap::IDENTITY));
    assert_eq!(identity.stops.count, 8);
    assert_eq!(identity.downward.unwrap().count, 4);
    let rotated = analyze_track(&samples, 25, Some("+y+x-z".parse().unwrap()));
    assert_eq!(rotated.downward.unwrap().count, 0);
    assert!(analyze_track(&samples, 25, None).downward.is_none());
}

#[test]
fn delayed_velocity_and_gain_are_recovered_from_independent_position_derivatives() {
    let trajectory = |t: f64| {
        let a = 2.0 * PI * 0.71;
        let b = 2.0 * PI * 1.13;
        (
            0.18 * (a * t).sin() + 0.04 * (b * t).sin(),
            0.18 * a * (a * t).cos() + 0.04 * b * (b * t).cos(),
        )
    };
    let samples: Vec<_> = (0..1_501)
        .map(|step| {
            let t = step as f64 * 0.008;
            Sample {
                time_us: step * 8_000,
                position: diagonal() * trajectory(t).0,
                velocity: diagonal() * (trajectory(t - 0.016).1 * 1.02),
                tracking: true,
            }
        })
        .collect();
    let analysis = analyze_track(&samples, 25, Some(AxisMap::IDENTITY));
    assert!(
        (analysis.velocity_delay_ms.unwrap() - 16.0).abs() <= 1.0,
        "{analysis:?}"
    );
    assert!(
        (analysis.velocity_gain.unwrap() - 1.02).abs() < 0.005,
        "{analysis:?}"
    );
}

#[test]
fn reference_acceleration_identifies_the_reacceleration_valley_for_all_eight_phases() {
    for phase in 0..8 {
        let samples: Vec<_> = (0..175)
            .map(|step| {
                let t = step as f64 * 0.008 + phase as f64 * 0.001 - 0.4;
                let (position, velocity) = if t < 0.0 {
                    (t, 1.0)
                } else if t < 0.1 {
                    (
                        0.75 * t + 0.025 / PI * (10.0 * PI * t).sin(),
                        0.75 + 0.25 * (10.0 * PI * t).cos(),
                    )
                } else if t < 0.2 {
                    let dt = t - 0.1;
                    (
                        0.075 + 0.75 * dt - 0.025 / PI * (10.0 * PI * dt).sin(),
                        0.75 - 0.25 * (10.0 * PI * dt).cos(),
                    )
                } else {
                    (0.15 + (t - 0.2), 1.0)
                };
                Sample {
                    time_us: step * 8_000,
                    position: diagonal() * position,
                    velocity: diagonal() * velocity,
                    tracking: true,
                }
            })
            .collect();
        let analysis = analyze_track(&samples, 25, Some(AxisMap::IDENTITY));
        let difference = analysis.other_difference.unwrap();
        assert!(difference.p95 < 0.000_001, "phase {phase}: {difference:?}");
        assert!(difference.max < 0.000_5, "phase {phase}: {difference:?}");
    }
}

#[test]
fn loss_and_large_input_gaps_exclude_a_stop_instead_of_bridging_it() {
    let clean = repeated_motions(&[Motion::Fast], &[diagonal()], false);
    assert_eq!(
        analyze_track(&clean, 25, Some(AxisMap::IDENTITY))
            .stops
            .count,
        1
    );
    let mut lost = clean.clone();
    for row in &mut lost {
        if (900_000..1_060_000).contains(&row.time_us) {
            row.tracking = false;
        }
    }
    assert_eq!(
        analyze_track(&lost, 25, Some(AxisMap::IDENTITY))
            .stops
            .count,
        0
    );
    let gap: Vec<_> = clean
        .into_iter()
        .filter(|sample| !(900_000..1_060_000).contains(&sample.time_us))
        .collect();
    assert_eq!(
        analyze_track(&gap, 25, Some(AxisMap::IDENTITY)).stops.count,
        0
    );
}

#[test]
fn stationary_input_reports_rejection_counts_and_velocity_noise_without_inventing_a_stop() {
    let samples: Vec<_> = (0..201)
        .map(|step| Sample {
            time_us: step * 8_000,
            position: Vec3::new(123.456_789, -234.567_891, 345.678_912),
            velocity: Vec3::new(0.01, 0.02, 0.02),
            tracking: true,
        })
        .collect();
    let analysis = analyze_track(&samples, 25, Some(AxisMap::IDENTITY));
    assert_eq!(analysis.stops.count, 0);
    assert!(analysis.stationary_intervals > 0);
    assert_eq!(analysis.approaching_intervals, 0);
    assert_eq!(analysis.complete_intervals, 0);
    assert!((analysis.still_velocity_rms.unwrap() - 0.03).abs() < 1e-9);
    let summary = stop_replay::summary::render(&[analysis], 25);
    assert!(summary.contains('0'));
    for private in ["123.456", "234.567", "345.678"] {
        assert!(!summary.contains(private));
    }
}

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "openut-stop-replay-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&directory).unwrap();
        Self(directory)
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn half(value: f64) -> u16 {
    let bits = (value as f32).to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let fraction = bits & 0x007f_ffff;
    if exponent <= 0 {
        if exponent < -10 {
            return sign;
        }
        return sign
            | (((fraction | 0x0080_0000) + (1 << (12 - exponent))) >> (14 - exponent)) as u16;
    }
    if exponent >= 31 {
        return sign | 0x7c00;
    }
    sign | (((exponent as u32) << 10) + ((fraction + 0x1000) >> 13)) as u16
}

fn recording(samples: &[Sample]) -> Vec<u8> {
    let header = Header {
        tool: "synthetic stop-replay acceptance".into(),
        mode: Mode::Record,
        started_wall_ms: 0,
        device: Device {
            vid: 0,
            pid: 0,
            interface: 0,
            usage_page: 0,
            usage: 0,
        },
        server_running_at_start: false,
        anonymized: false,
    };
    let mut writer = RecordWriter::new(Vec::new(), &header).unwrap();
    let mut serial = vec![0x28, 0xa0, 0, 0, 0xa0, 0, 0, 0, 1, 1, 1, 25];
    serial.extend(b"NADSSYNTHETIC-SERIAL-0001");
    writer
        .write_record(&Record::Input(RawReport {
            mono_us: 0,
            wall_ms: 0,
            bytes: serial,
        }))
        .unwrap();
    for (index, sample) in samples.iter().enumerate() {
        let mut pose = [0_u8; 37];
        pose[0] = index as u8;
        for (offset, value) in [sample.position.x, sample.position.y, sample.position.z]
            .into_iter()
            .enumerate()
        {
            pose[2 + offset * 4..6 + offset * 4].copy_from_slice(&(value as f32).to_le_bytes());
        }
        pose[20..22].copy_from_slice(&0x3c00_u16.to_le_bytes());
        for (offset, value) in [sample.velocity.x, sample.velocity.y, sample.velocity.z]
            .into_iter()
            .enumerate()
        {
            pose[22 + offset * 2..24 + offset * 2].copy_from_slice(&half(value).to_le_bytes());
        }
        pose[36] = if sample.tracking { 2 } else { 3 };
        let mut bytes = vec![0x28, 0xa0, 0, 0, 0xa0, 0, 0, 0, 1, 0x10, 1, 37];
        bytes.extend(pose);
        writer
            .write_record(&Record::Input(RawReport {
                mono_us: sample.time_us,
                wall_ms: (sample.time_us / 1_000) as i64,
                bytes,
            }))
            .unwrap();
    }
    writer.into_inner()
}

#[test]
fn saved_recording_is_replayed_without_leaking_serial_identity_or_room_coordinates() {
    let bytes = recording(&eight_motions());
    let analysis =
        stop_replay::analyze_recording(Cursor::new(&bytes), 25, Some(AxisMap::IDENTITY)).unwrap();
    assert_eq!(analysis.len(), 1);
    assert_eq!(analysis[0].stops.count, 8);
    let text = stop_replay::summary::render(&analysis, 25);
    for private in [
        "SYNTHETIC-SERIAL-0001",
        "a00000a000000001",
        "123.456",
        "234.567",
        "345.678",
    ] {
        assert!(!text.contains(private), "private input leaked: {private}");
    }
    assert!(!text.contains("NaN"));
    assert!(!text.contains("inf"));
}

#[test]
fn tracker_summaries_keep_first_seen_order_independently_of_opaque_endpoint_values() {
    let first = recording(&eight_motions());
    let second = recording(&repeated_motions(&[Motion::Fast; 4], &[diagonal()], false));
    let mut first_reader = RecordReader::new(Cursor::new(first)).unwrap();
    let mut writer = RecordWriter::new(Vec::new(), first_reader.header()).unwrap();
    let mut rows = Vec::new();
    while let Some(record) = first_reader.read_record().unwrap() {
        rows.push(record);
    }
    let mut second_reader = RecordReader::new(Cursor::new(second)).unwrap();
    while let Some(mut record) = second_reader.read_record().unwrap() {
        if let Record::Input(report) = &mut record {
            report.mono_us += 1_000;
            report.bytes[8] = 0;
        }
        rows.push(record);
    }
    rows.sort_by_key(Record::mono_us);
    for row in rows {
        writer.write_record(&row).unwrap();
    }
    let analysis = stop_replay::analyze_recording(
        Cursor::new(writer.into_inner()),
        25,
        Some(AxisMap::IDENTITY),
    )
    .unwrap();
    assert_eq!(analysis.len(), 2);
    assert_eq!(analysis[0].stops.count, 8);
    assert_eq!(analysis[1].stops.count, 4);
}

#[test]
fn gz_and_live_partial_segments_are_joined_numerically_and_match_a_single_recording() {
    let directory = Directory::new();
    let session = directory.0.join("synthetic-session");
    fs::create_dir(&session).unwrap();
    let samples = eight_motions();
    let first = recording(&samples[..1_000]);
    let second = recording(&samples[1_000..]);
    let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
    gzip.write_all(&first).unwrap();
    fs::write(
        session.join("synthetic-session-2.jsonl.gz"),
        gzip.finish().unwrap(),
    )
    .unwrap();
    let mut tail = second;
    tail.extend(b"{\"type\":\"in\",\"mono_us\":99999999");
    fs::write(session.join("synthetic-session-10.jsonl"), tail).unwrap();
    let all = directory.0.join("all.jsonl");
    fs::write(&all, recording(&samples)).unwrap();
    assert_eq!(
        stop_replay::report(&session, 25, Some(AxisMap::IDENTITY)).unwrap(),
        stop_replay::report(&all, 25, Some(AxisMap::IDENTITY)).unwrap()
    );
}

#[test]
fn offline_cli_validates_arguments_and_never_overwrites_an_existing_report() {
    for horizon in ["61", "-1", "2.5", "NaN", "25x"] {
        let args = ["synthetic.jsonl", "--stop-horizon-ms", horizon].map(OsString::from);
        let message = stop_replay::parse_args(args.into_iter()).unwrap_err();
        assert!(!message.contains("synthetic.jsonl"));
    }
    let directory = Directory::new();
    let empty = directory.0.join("private-empty-path");
    fs::create_dir(&empty).unwrap();
    for path in [&empty, &directory.0.join("private-missing-path")] {
        let message = stop_replay::report(path, 25, Some(AxisMap::IDENTITY)).unwrap_err();
        assert!(!message.contains("private-"));
        assert!(!message.contains(&directory.0.to_string_lossy().to_string()));
    }
    let input = directory.0.join("input.jsonl");
    fs::write(&input, recording(&eight_motions())).unwrap();
    let corrupt = directory.0.join("private-corrupt-path");
    fs::write(&corrupt, "private coordinate and SYNTHETIC-SERIAL-0001").unwrap();
    let error = stop_replay::report(&corrupt, 25, Some(AxisMap::IDENTITY)).unwrap_err();
    assert!(!error.contains("private"));
    assert!(!error.contains("SYNTHETIC"));
    let output = directory.0.join("summary.txt");
    fs::write(&output, "keep this report").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_openut"))
        .arg("stop-replay")
        .arg(&input)
        .args(["--stop-horizon-ms", "25", "--out"])
        .arg(&output)
        .env("APPDATA", directory.0.join("roaming"))
        .env("LOCALAPPDATA", directory.0.join("local"))
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert_eq!(fs::read_to_string(output).unwrap(), "keep this report");
    assert!(
        !String::from_utf8_lossy(&result.stderr).contains(&input.to_string_lossy().to_string())
    );
}

#[test]
fn cli_uses_the_default_or_configured_axis_map_when_no_calibration_is_saved() {
    let directory = Directory::new();
    let input = directory.0.join("input.jsonl");
    fs::write(
        &input,
        recording(&repeated_motions(
            &[Motion::Fast; 8],
            &[Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, -1.0, 0.0)],
            false,
        )),
    )
    .unwrap();
    let roaming = directory.0.join("roaming");
    let local = directory.0.join("local");
    let execute = || {
        let result = Command::new(env!("CARGO_BIN_EXE_openut"))
            .arg("stop-replay")
            .arg(&input)
            .env("APPDATA", &roaming)
            .env("LOCALAPPDATA", &local)
            .output()
            .unwrap();
        assert!(result.status.success(), "{:?}", result.stderr);
        String::from_utf8(result.stdout).unwrap()
    };
    assert!(execute().contains("下向きの止まり 4回"));
    fs::create_dir_all(roaming.join("OpenUT")).unwrap();
    fs::write(
        roaming.join("OpenUT/config.toml"),
        "[space]\naxis_map = '+y+x-z'\n",
    )
    .unwrap();
    assert!(execute().contains("下向きの止まり 0回"));
    fs::write(
        roaming.join("OpenUT/config.toml"),
        "[space]\naxis_map = '+y+x-z'\n[bridge]\nstop_horizon_ms = 61\n",
    )
    .unwrap();
    assert!(execute().contains("下向きの止まり 0回"));
    fs::write(
        roaming.join("OpenUT/config.toml"),
        "[space]\naxis_map = 'invalid'\n",
    )
    .unwrap();
    assert!(!execute().contains("下向きの止まり"));
    for bridge in ["port = 0", "stop_horizon_ms = 61"] {
        fs::write(
            roaming.join("OpenUT/config.toml"),
            format!("[space]\naxis_map = 'invalid'\n[bridge]\n{bridge}\n"),
        )
        .unwrap();
        assert!(!execute().contains("下向きの止まり"));
    }
    // With a valid axis but an unrelated fatal port error, the actual runtime
    // uses the whole default config, including its default axis map.
    fs::write(
        roaming.join("OpenUT/config.toml"),
        "[space]\naxis_map = '+y+x-z'\n[bridge]\nport = 0\n",
    )
    .unwrap();
    assert!(execute().contains("下向きの止まり 4回"));
    fs::write(
        roaming.join("OpenUT/config.toml"),
        "[space]\naxis_map = '+y+x-z'\n",
    )
    .unwrap();
    fs::create_dir_all(local.join("OpenUT")).unwrap();
    fs::write(local.join("OpenUT/calibration.json"), "invalid calibration").unwrap();
    assert!(execute().contains("下向きの止まり 0回"));
    let saved = openut::calib_flow::CalibrationRecord {
        axis_map: AxisMap::IDENTITY,
        calibration: Calibration::new(0.0, Vec3::ZERO, 1.0),
        position_rms_m: 0.001,
        sample_count: 100,
        offset_ms: 0,
        created_at_unix_s: 1_000,
        fingerprint: openut_space::fingerprint::SpaceFingerprint::new(
            91,
            Pose {
                position: Vec3::ZERO,
                rotation: Quat::IDENTITY,
            },
            None,
        )
        .unwrap(),
    };
    let calibration = roaming.join("OpenUT/calibration.json");
    openut::calib_file::write(&calibration, &saved).unwrap();
    assert!(execute().contains("下向きの止まり 4回"));
    fs::write(calibration, "invalid calibration").unwrap();
    assert!(!execute().contains("下向きの止まり"));
}
