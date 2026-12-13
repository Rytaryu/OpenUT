use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use openut::pose_compare::{self, csv, sample::*};
use openut_space::{Quat, Vec3};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "openut-pose-replay-private-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    fn run(&self, args: &[&std::ffi::OsStr]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_openut"))
            .arg("pose-compare")
            .args(args)
            .current_dir(&self.0)
            .env("APPDATA", self.0.join("app-data"))
            .env("LOCALAPPDATA", self.0.join("local-data"))
            .output()
            .unwrap()
    }

    fn snapshot(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn collect(root: &Path, path: &Path, entries: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in fs::read_dir(path).unwrap() {
                let entry = entry.unwrap();
                if entry.file_type().unwrap().is_dir() {
                    collect(root, &entry.path(), entries);
                } else {
                    entries.insert(
                        entry.path().strip_prefix(root).unwrap().to_owned(),
                        fs::read(entry.path()).unwrap(),
                    );
                }
            }
        }
        let mut entries = BTreeMap::new();
        collect(&self.0, &self.0, &mut entries);
        entries
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn row(at: u64, index: u32, openut: bool) -> Row {
    let t = at as f64 / 1_000_000.0;
    let shift = if openut { 0.020 } else { 0.0 };
    let t = t - shift;
    let position = Vec3::new(
        (3.0 * t).sin() * 0.3,
        (2.3 * t + 0.2).sin() * 0.2,
        (1.7 * t).cos() * 0.15,
    );
    let velocity = Vec3::new(
        (3.0 * t).cos() * 0.9,
        (2.3 * t + 0.2).cos() * 0.46,
        -(1.7 * t).sin() * 0.255,
    );
    let now = DevicePose {
        device: index,
        connected: true,
        valid: true,
        result: 200,
        position,
        rotation: Quat::yaw((2.0 * t).sin()),
        velocity,
        angular_velocity: Vec3::new(0.0, 2.0 * (2.0 * t).cos(), 0.0),
    };
    Row {
        t_us: at,
        frame: Some(at / 10_000),
        h_s: Some(0.024),
        device: Device {
            index,
            driver: if openut {
                Driver::OpenUt
            } else {
                Driver::Other
            },
            name_number: openut.then_some(7),
        },
        now,
        predicted: Some(DevicePose {
            position: position + velocity * 0.024,
            ..now
        }),
    }
}

fn synthetic_capture() -> Capture {
    let mut rows = Vec::new();
    for at in (0..5_000_000).step_by(2_000) {
        rows.extend([row(at, 1, true), row(at, 2, false)]);
    }
    Capture {
        seconds: 5,
        reads: 2_500,
        long_gaps: 0,
        display: Some(DisplayTiming {
            frequency_hz: 100.0,
            seconds_to_photons: 0.02,
        }),
        horizons_s: vec![0.024; 2_500],
        rows,
    }
}

#[test]
fn replay_reads_the_existing_columns_and_recomputes_identical_available_metrics() {
    let capture = synthetic_capture();
    let mut bytes = Vec::new();
    csv::write_csv(&capture.rows, &mut bytes).unwrap();
    assert_eq!(
        std::str::from_utf8(&bytes).unwrap().lines().next(),
        Some(csv::HEADER)
    );
    let replay = csv::capture_from_rows(csv::read_csv(Cursor::new(bytes)).unwrap()).unwrap();
    assert_eq!(capture.rows, replay.rows);
    assert_eq!(capture.reads, replay.reads);
    assert_eq!(capture.horizons_s, replay.horizons_s);
    assert_eq!(replay.display, None);
    let live = pose_compare::analyze_capture(&capture);
    let restored = pose_compare::analyze_capture(&replay);
    assert_eq!(live, restored);
    let live_h = live.h_ms.as_ref().unwrap();
    let replay_h = restored.h_ms.as_ref().unwrap();
    assert_eq!(
        format!("{:.1}", live_h.median),
        format!("{:.1}", replay_h.median)
    );
    assert_eq!(format!("{:.1}", live_h.p95), format!("{:.1}", replay_h.p95));
    assert_eq!(restored.pairs.len(), 1);
    assert!((restored.pairs[0].delay_0_ms.unwrap() - 20.0).abs() < 1.0);
    let live_summary = pose_compare::summary::format_summary(&capture, &live);
    let replay_summary = pose_compare::summary::format_replay_summary(&replay, &restored);
    assert_eq!(
        live_summary.lines().skip(2).collect::<Vec<_>>(),
        replay_summary.lines().skip(2).collect::<Vec<_>>()
    );
    assert!(!replay_summary.contains("100.0 Hz"));
    assert!(
        replay_summary
            .starts_with("pose-compare（保存した CSV から） デバイスのある読み取り 2500 回、")
    );
}

#[test]
fn replay_counts_only_readings_with_devices_and_exposes_the_gap_between_rows() {
    let mut capture = synthetic_capture();
    // An arbitrary nonzero origin must not be mistaken for the row span.
    for row in &mut capture.rows {
        row.t_us += 1_000_000;
    }
    // The sampler keeps reading every 2 ms while no devices are present.
    // The CSV has no rows for exactly 100 of those readings (200 ms).
    capture
        .rows
        .retain(|row| !(3_000_000..3_200_000).contains(&row.t_us));
    assert_eq!(capture.reads, 2_500);
    assert_eq!(capture.long_gaps, 0);
    let mut bytes = Vec::new();
    csv::write_csv(&capture.rows, &mut bytes).unwrap();
    let replay = csv::capture_from_rows(csv::read_csv(Cursor::new(bytes)).unwrap()).unwrap();
    assert_eq!(replay.reads, 2_400);
    assert_eq!(replay.long_gaps, 1);
    let live = pose_compare::analyze_capture(&capture);
    let restored = pose_compare::analyze_capture(&replay);
    let live_summary = pose_compare::summary::format_summary(&capture, &live);
    assert!(
        live_summary
            .lines()
            .next()
            .unwrap()
            .contains("読み取り 2500 回（10 ms を超えた間隔 0 回）")
    );
    let replay_summary = pose_compare::summary::format_replay_summary(&replay, &restored);
    assert_eq!(
        replay_summary.lines().next(),
        Some(
            "pose-compare（保存した CSV から） デバイスのある読み取り 2400 回、最初の行から最後の行まで 5.0 秒（行の時刻の間隔が 10 ms を超えた所 1 回）"
        )
    );
    assert_eq!(
        replay_summary.lines().nth(1),
        Some("表示までの時間 H 中央値 24.0 ms、95% 24.0 ms（デバイスのある読み取りから）")
    );
    assert_eq!(
        live_summary.lines().skip(2).collect::<Vec<_>>(),
        replay_summary.lines().skip(2).collect::<Vec<_>>()
    );
    assert!(!replay_summary.contains("保存されていません"));
    assert!(!replay_summary.contains("不明"));
}

#[test]
fn actual_replay_is_portable_repeatable_and_does_not_write_or_read_a_summary_sidecar() {
    let scratch = Scratch::new();
    let capture = synthetic_capture();
    let mut bytes = Vec::new();
    csv::write_csv(&capture.rows, &mut bytes).unwrap();
    let input = scratch.write("private-parent/SYNTHETIC-SERIAL-991.csv", &bytes);
    scratch.write(
        "private-parent/SYNTHETIC-SERIAL-991.txt",
        b"private-sidecar-marker",
    );
    scratch.write("app-data/OpenUT/calibration.json", b"{}\n");
    scratch.write("local-data/OpenUT/calibration.json", b"{}\n");
    let before = scratch.snapshot();
    let first = scratch.run(&["--from".as_ref(), input.as_os_str()]);
    assert!(first.status.success(), "{:?}", first.stderr);
    assert!(first.stderr.is_empty());
    let second = scratch.run(&["--from".as_ref(), input.as_os_str()]);
    assert!(second.status.success());
    assert_eq!(first.stdout, second.stdout);
    let text = String::from_utf8(first.stdout).unwrap();
    assert!(text.starts_with("pose-compare"));
    assert!(text.contains("OpenUT-tracker-7"));
    assert!(text.contains("ほかの番号 2"));
    assert!(!text.contains(pose_compare::WINDOWS_ONLY));
    for marker in [
        "SYNTHETIC-SERIAL-991",
        "private-parent",
        "private-sidecar-marker",
        scratch.0.to_str().unwrap(),
    ] {
        assert!(!text.contains(marker));
    }
    let replay = csv::capture_from_rows(csv::read_csv(Cursor::new(bytes)).unwrap()).unwrap();
    assert_eq!(
        text,
        pose_compare::summary::format_replay_summary(
            &replay,
            &pose_compare::analyze_capture(&replay)
        )
    );
    assert_eq!(scratch.snapshot(), before);
}

#[test]
fn unreadable_and_wrong_shape_csv_errors_are_fixed_and_hide_private_paths() {
    let scratch = Scratch::new();
    let row = row(0, 2, false);
    let mut valid = Vec::new();
    csv::write_csv(&[row], &mut valid).unwrap();
    let valid = String::from_utf8(valid).unwrap();
    let numeric_row = valid.lines().nth(1).unwrap();
    let mut serial_field: Vec<_> = numeric_row.split(',').collect();
    serial_field[5] = "SYNTHETIC-SERIAL-991";
    let mut wrong_driver: Vec<_> = numeric_row.split(',').collect();
    wrong_driver[4] = "SYNTHETIC-SERIAL-991";
    let cases = [
        b"".to_vec(),
        b"t_us,device\n0,2\n".to_vec(),
        format!("{}\n1,2,3\n", csv::HEADER).into_bytes(),
        format!("{}\n{}\n", csv::HEADER, serial_field.join(",")).into_bytes(),
        format!("{}\n{}\n", csv::HEADER, wrong_driver.join(",")).into_bytes(),
    ];
    for (index, bytes) in cases.into_iter().enumerate() {
        let path = scratch.write(&format!("SYNTHETIC-SERIAL-991/{index}.csv"), bytes);
        let output = scratch.run(&["--from".as_ref(), path.as_os_str()]);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert_eq!(
            String::from_utf8(output.stderr).unwrap().trim(),
            pose_compare::CSV_ERROR
        );
    }
    let missing = scratch.0.join("SYNTHETIC-SERIAL-991/missing.csv");
    let output = scratch.run(&["--from".as_ref(), missing.as_os_str()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap().trim(),
        pose_compare::CSV_ERROR
    );
    let header = scratch.write("header-only.csv", format!("{}\n", csv::HEADER));
    let output = scratch.run(&["--from".as_ref(), header.as_os_str()]);
    assert!(output.status.success());
    let summary = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        summary.lines().next(),
        Some(
            "pose-compare（保存した CSV から） デバイスのある読み取り 0 回、最初の行から最後の行まで 0.0 秒（行の時刻の間隔が 10 ms を超えた所 0 回）"
        )
    );
    assert_eq!(
        summary.lines().nth(1),
        Some("表示までの時間 H 算出できず（CSV に H がない）")
    );
}

#[test]
fn replay_arguments_are_exclusive_and_sampling_groups_must_be_consistent() {
    let parse = |args: &[&str]| pose_compare::parse_args(args.iter().map(OsString::from));
    let options = parse(&["--from", "private.csv"]).unwrap().unwrap();
    assert_eq!(options.from.as_deref(), Some(Path::new("private.csv")));
    for args in [
        vec!["--from"],
        vec!["--from", ""],
        vec!["--from", "--seconds"],
        vec!["--from", "private.csv", "extra"],
        vec!["--from", "private.csv", "--seconds", "5"],
        vec!["--seconds", "5", "--from", "private.csv"],
        vec!["--from", "a.csv", "--from", "b.csv"],
    ] {
        assert_eq!(parse(&args), Err(pose_compare::USAGE.to_owned()));
    }
    for rows in [
        vec![row(2_000, 1, true), row(0, 1, true)],
        vec![row(0, 1, true), row(0, 1, true)],
        vec![
            row(0, 1, true),
            Row {
                h_s: Some(0.025),
                ..row(0, 2, false)
            },
        ],
        vec![
            row(0, 1, true),
            Row {
                frame: Some(99),
                ..row(0, 2, false)
            },
        ],
    ] {
        assert_eq!(
            csv::capture_from_rows(rows).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
    }
    let replay = csv::capture_from_rows(vec![
        row(0, 1, true),
        row(0, 2, false),
        row(20_000, 2, false),
    ])
    .unwrap();
    assert_eq!(replay.reads, 2);
    assert_eq!(replay.long_gaps, 1);
    assert_eq!(replay.horizons_s, vec![0.024; 2]);
    assert_eq!(replay.display, None);
}
