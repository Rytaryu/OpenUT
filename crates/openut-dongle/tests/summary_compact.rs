use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use openut_dongle::record::{RawReport, Record, RecordReader, RecordWriter};

const HEADER_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/dongle/m2-3-cli.jsonl"
);
const WALL_START_MS: i64 = 1_764_288_000_000;
// A locally administered synthetic address, unrelated to any real device.
const ADDRESS: [u8; 6] = [0x02, 0xca, 0xfe, 0xfa, 0xce, 0x01];

fn report(millis: u64, kind: u16, payload: &[u8]) -> Record {
    let mut bytes = vec![0, 0x28, 0, 0];
    bytes.extend(ADDRESS);
    bytes.extend(kind.to_le_bytes());
    bytes.push(payload.len().try_into().unwrap());
    bytes.extend_from_slice(payload);
    Record::Input(RawReport {
        mono_us: millis * 1_000,
        wall_ms: WALL_START_MS + i64::try_from(millis).unwrap(),
        bytes,
    })
}

fn pose(millis: u64, sequence: u8, status: u8) -> Record {
    let mut payload = [0; 37];
    payload[0] = sequence;
    payload[14..16].copy_from_slice(&0x3c00_u16.to_le_bytes());
    payload[36] = status;
    report(millis, 0x0110, &payload)
}

fn tick(millis: u64) -> Record {
    Record::Tick {
        mono_us: millis * 1_000,
        wall_ms: WALL_START_MS + i64::try_from(millis).unwrap(),
    }
}

fn write_recording(path: &Path, records: impl IntoIterator<Item = Record>) {
    let fixture = RecordReader::new(BufReader::new(File::open(HEADER_FIXTURE).unwrap())).unwrap();
    let mut writer = RecordWriter::new(
        BufWriter::new(File::create(path).unwrap()),
        fixture.header(),
    )
    .unwrap();
    for record in records {
        writer.write_record(&record).unwrap();
    }
    writer.flush().unwrap();
}

fn run(path: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_openut-dongle"))
        .arg("summary")
        .arg(path)
        .args(args)
        .output()
        .expect("run the offline summary tool")
}

fn summary(path: &Path, args: &[&str]) -> String {
    let output = run(path, args);
    assert!(output.status.success(), "{:?}", output.stderr);
    assert!(output.stderr.is_empty());
    String::from_utf8(output.stdout).expect("UTF-8 summary")
}

fn setup_rows(report: &str) -> impl Iterator<Item = &str> {
    report
        .split_once("  セットアップ用の時系列:\n")
        .expect("explicit setup timeline")
        .1
        .lines()
        .take_while(|line| line.starts_with("    "))
}

#[test]
fn one_hundred_thousand_poses_stay_compact_and_opt_in_preserves_every_event() {
    let scratch = TempDir::new();
    let path = scratch.0.join("many-poses.jsonl");
    write_recording(
        &path,
        (0..100_000_u64).map(|frame| {
            let group = frame * 301 / 100_000;
            let status = if group.is_multiple_of(2) { 2 } else { 3 };
            pose(1_000 + frame * 8, frame as u8, status)
        }),
    );

    let compact = summary(&path, &[]);
    assert!(compact.lines().count() <= 200);
    assert!(compact.contains("セットアップ用の時系列: 100301 件"));
    assert!(compact.contains("状態の切り替わり（姿勢）: 300 回"));
    assert!(compact.contains("1.000 秒"));
    assert!(compact.contains("800.992 秒"));
    assert!(!compact.contains("姿勢バイト:"));
    assert!(!compact.lines().any(|line| line.starts_with("    ")));

    let full = summary(&path, &["--setup-timeline", "--tracking-timeline"]);
    let mut poses = 0_u64;
    let mut statuses = 0;
    for row in setup_rows(&full) {
        let (elapsed, rest) = row.trim_start().split_once(" 秒 ").unwrap();
        let (_, event) = rest.split_once(") ").unwrap();
        if event.starts_with("姿勢バイト:") {
            let millis = 1_000 + poses * 8;
            assert_eq!(elapsed, format!("{}.{:03}", millis / 1_000, millis % 1_000));
            assert!(event.starts_with(&format!("姿勢バイト: 先頭 [0]=0x{:02x}", poses as u8)));
            poses += 1;
        } else {
            assert!(event.starts_with("追跡の状態（姿勢）:"));
            let frame = poses - 1;
            let millis = 1_000 + frame * 8;
            assert_eq!(elapsed, format!("{}.{:03}", millis / 1_000, millis % 1_000));
            let expected = if (frame * 301 / 100_000).is_multiple_of(2) {
                "追跡の状態（姿勢）: 2 (追跡中)"
            } else {
                "追跡の状態（姿勢）: 3 (喪失、向きだけ有効)"
            };
            assert_eq!(event, expected);
            statuses += 1;
        }
    }
    assert_eq!(poses, 100_000);
    assert_eq!(statuses, 301);
    let tracking_rows = full
        .split_once("  セットアップ用の時系列:\n")
        .unwrap()
        .0
        .lines()
        .filter(|line| line.starts_with("    "))
        .count();
    assert_eq!(tracking_rows, 301);
    assert!(!full.to_ascii_lowercase().contains("02cafeface01"));
}

#[test]
fn totals_and_long_losses_include_adjacent_nontracking_states_and_the_recording_end() {
    let scratch = TempDir::new();
    let path = scratch.0.join("durations.jsonl");
    write_recording(
        &path,
        [
            pose(1_000, 1, 2),
            pose(2_000, 2, 3),
            pose(3_000, 3, 3),
            pose(4_000, 4, 3),
            pose(5_000, 3, 4),
            pose(6_000, 6, 4),
            pose(7_000, 4, 2),
            pose(8_000, 8, 2),
            pose(9_000, 9, 2),
            pose(10_000, 10, 2),
            pose(11_000, 5, 3),
            pose(12_000, 12, 3),
            pose(13_000, 13, 3),
            pose(14_000, 14, 3),
            pose(15_000, 15, 3),
            tick(16_000),
        ],
    );
    let report = summary(&path, &[]);
    assert!(report.contains("追跡の状態（姿勢）: 2 (追跡中) 5 件、3 (喪失、向きだけ有効) 8 件、4 (直前に喪失、位置は停止) 2 件"));
    assert!(report.contains("状態の合計時間（姿勢）: 2 (追跡中) 5.000 秒、3 (喪失、向きだけ有効) 8.000 秒、4 (直前に喪失、位置は停止) 2.000 秒"));
    assert!(report.contains("状態の切り替わり（姿勢）: 4 回"));
    let losses: Vec<_> = report
        .lines()
        .filter(|line| line.contains("追跡なし（姿勢、5 秒以上）:"))
        .collect();
    assert_eq!(losses.len(), 2);
    for (line, start, end, reason) in [
        (losses[0], "2.000 秒", "7.000 秒", "追跡中に戻った"),
        (losses[1], "11.000 秒", "16.000 秒", "記録の終わり"),
    ] {
        assert!(line.contains(start));
        assert!(line.contains(end));
        assert!(line.ends_with(&format!("（5.000 秒、{reason}）")));
    }
}

#[test]
fn detail_flags_are_independent_private_and_identical_when_saved() {
    let scratch = TempDir::new();
    let path = scratch.0.join("detail-flags.jsonl");
    write_recording(
        &path,
        [
            pose(1_000, 1, 2),
            pose(2_000, 2, 3),
            report(3_000, 0x0101, b"WHFAKE_COMPACT_NET,FAKE_COMPACT_KEY,7"),
            report(4_000, 0x0101, b"NADSFAKE_COMPACT_SERIAL"),
        ],
    );
    let tracking = summary(&path, &["--tracking-timeline"]);
    assert!(!tracking.contains("セットアップ用の時系列:\n"));
    assert_eq!(
        tracking
            .lines()
            .filter(|line| line.starts_with("    "))
            .count(),
        2
    );
    let setup = summary(&path, &["--setup-timeline"]);
    assert_eq!(setup_rows(&setup).count(), 4);
    assert!(
        !setup
            .split_once("  セットアップ用の時系列:\n")
            .unwrap()
            .0
            .lines()
            .any(|line| line.starts_with("    "))
    );
    let both = summary(&path, &["--setup-timeline", "--tracking-timeline"]);
    for output in [&tracking, &setup, &both] {
        let lower = output.to_ascii_lowercase();
        for private in ["fake_compact_", "02cafeface01", "02:ca:fe:fa:ce:01"] {
            assert!(!lower.contains(private));
        }
        assert!(!output.contains("姿勢バイト差分"));
    }
    let destination = scratch.0.join("saved.txt");
    let saved = Command::new(env!("CARGO_BIN_EXE_openut-dongle"))
        .args([OsStr::new("summary"), path.as_os_str()])
        .args(["--setup-timeline", "--out"])
        .arg(&destination)
        .arg("--tracking-timeline")
        .output()
        .unwrap();
    assert!(saved.status.success(), "{:?}", saved.stderr);
    assert!(saved.stdout.is_empty());
    assert!(saved.stderr.is_empty());
    assert_eq!(fs::read(&destination).unwrap(), both.as_bytes());

    for flag in ["--setup-timeline", "--tracking-timeline"] {
        let rejected = run(&path, &[flag, flag]);
        assert!(!rejected.status.success());
        assert!(rejected.stdout.is_empty());
    }
}

#[test]
fn reversed_timestamps_do_not_add_negative_or_double_counted_durations() {
    let scratch = TempDir::new();
    let path = scratch.0.join("reversed-time.jsonl");
    write_recording(
        &path,
        [
            pose(10_000, 1, 2),
            pose(12_000, 2, 3),
            pose(11_000, 3, 4),
            pose(13_000, 4, 2),
            tick(14_000),
        ],
    );
    let report = summary(&path, &["--tracking-timeline"]);
    assert!(report.contains("状態の合計時間（姿勢）: 2 (追跡中) 3.000 秒、3 (喪失、向きだけ有効) 0.000 秒、4 (直前に喪失、位置は停止) 1.000 秒"));
    assert!(report.contains("時刻が戻った行 (time_reversed): 1"));
    let times: Vec<_> = report
        .lines()
        .filter(|line| line.starts_with("    "))
        .map(|line| line.trim_start().split_once(" 秒 ").unwrap().0)
        .collect();
    assert_eq!(times, ["10.000", "12.000", "12.000", "13.000"]);
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-compact-summary-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
