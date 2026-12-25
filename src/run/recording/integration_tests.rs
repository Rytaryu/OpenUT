use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use openut_dongle::record::session::open_or_replacement;
use openut_dongle::record::{Device, EndReason, Header, Mode, Record, RecordReader, RecordWriter};
use openut_dongle::run::Stamp;

use super::Recording;
use super::budget::{Budget, Limits};
use super::cleanup::{self, RealFiles};
use crate::paths::TestDirectory;
use crate::report::{Environment, KnownValues};
use crate::report_io::{ReportRequest, create_report_with};
use crate::run::capture::CaptureItem;

const DEVICE: Device = Device {
    vid: 0x0bb4,
    pid: 0x0350,
    interface: 0,
    usage_page: 0xff00,
    usage: 1,
};

fn wall_now() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

fn report_request(local: &Path, reports_dir: PathBuf, now_ms: i64) -> ReportRequest {
    ReportRequest {
        reports_dir,
        app_log_dir: None,
        recording_dir: Some(local.join("OpenUT/dongle")),
        calibration_attempts_dir: None,
        config_path: None,
        tracker_names_path: None,
        environment: Environment::default(),
        known_values: KnownValues::default(),
        now_ms,
    }
}

/// The rows of each session in the report.
fn reported_recordings(report: &Path) -> Vec<Vec<Record>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(fs::read(report).unwrap())).unwrap();
    let mut recordings = Vec::new();
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).unwrap();
        if !entry.name().unwrap().starts_with("dongle/") {
            continue;
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        let mut reader = RecordReader::new(Cursor::new(bytes)).unwrap();
        let mut rows = Vec::new();
        while let Some(row) = reader.read_record().unwrap() {
            rows.push(row);
        }
        recordings.push(rows);
    }
    recordings
}

fn has_flushed_tick(recording: &str, expected_wall_ms: i64) -> bool {
    recording
        .split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
        .any(|line| {
            matches!(
                serde_json::from_str::<Record>(line),
                Ok(Record::Tick { wall_ms, .. }) if wall_ms == expected_wall_ms
            )
        })
}

#[test]
fn the_flush_wait_requires_the_tick_after_segment_rotation() {
    let wall_ms = 1_801_000;
    let footer = serde_json::to_string(&Record::Footer {
        mono_us: 1_801_000_000,
        wall_ms: Some(wall_ms),
        reports: 0,
        malformed: 0,
        estimated_lost: None,
        dropped_reports: Some(0),
        reason: EndReason::Duration,
        time_reversed: 0,
    })
    .unwrap();
    let tick = serde_json::to_string(&Record::Tick {
        mono_us: 1_801_000_000,
        wall_ms,
    })
    .unwrap();
    assert!(!has_flushed_tick(&format!("{footer}\n"), wall_ms));
    assert!(!has_flushed_tick(&format!("{footer}\n{tick}"), wall_ms));
    assert!(!has_flushed_tick(&format!("{tick}\n"), wall_ms + 1));
    assert!(has_flushed_tick(&format!("{footer}\n{tick}\n"), wall_ms));
}

#[test]
fn a_default_live_runtime_reports_the_current_session_without_stopping_or_configuring_it() {
    // The report follows the rotation at once, so each run meets the cleanup of
    // the closed segment at a different point.
    for _ in 0..20 {
        report_the_current_session_of_a_default_live_runtime();
    }
}

fn report_the_current_session_of_a_default_live_runtime() {
    let directory = TestDirectory::new().unwrap();
    let now = wall_now();
    let start = Stamp {
        mono_us: 400,
        wall_ms: now,
    };
    // This is the same default constructor used unconditionally by the live
    // runtime; neither a config file nor the legacy --record flag is supplied.
    let mut recording = Recording::open(&directory.0, start, DEVICE, false).unwrap();
    let live = Stamp {
        mono_us: start.mono_us + 1_801_000_000,
        wall_ms: now + 1_801_000,
    };
    recording.capture(&CaptureItem::Idle(live), 0);
    let sessions = directory.0.join("OpenUT/dongle/sessions");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let ready = fs::read_dir(&sessions)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|e| e.path().is_dir())
            .any(|folder| {
                fs::read_dir(folder.path())
                    .ok()
                    .into_iter()
                    .flatten()
                    .filter_map(Result::ok)
                    .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
                    .any(|entry| {
                        // Rotation first flushes a footer with this same wall
                        // time. Only the complete Tick in the new segment
                        // means the report can include the current point.
                        fs::read_to_string(entry.path())
                            .is_ok_and(|text| has_flushed_tick(&text, live.wall_ms))
                    })
            });
        if ready {
            break;
        }
        assert!(Instant::now() < deadline, "live recording flush");
        thread::sleep(Duration::from_millis(2));
    }
    let request = report_request(&directory.0, directory.0.join("reports"), live.wall_ms);
    let report = create_report_with(request, |_| false).unwrap();
    assert!(report.includes_recording);
    let recordings = reported_recordings(&report.path);
    assert_eq!(recordings.len(), 1);
    assert!(
        recordings[0]
            .iter()
            .any(|row| matches!(row, Record::Tick { wall_ms, .. } if *wall_ms == live.wall_ms)),
        "the current flushed point is included"
    );
    assert!(
        !recordings[0]
            .iter()
            .any(|row| matches!(row, Record::Footer { .. })),
        "the runtime is still recording"
    );
    let after = Stamp {
        mono_us: start.mono_us + 3_661_000_000,
        wall_ms: now + 3_661_000,
    };
    recording.capture(&CaptureItem::Idle(after), 0);
    let notices = recording.finish_and_join(after, EndReason::Complete);
    assert!(notices.iter().any(|line| line.contains("記録を閉じました")));
    let session = fs::read_dir(&sessions)
        .unwrap()
        .filter_map(Result::ok)
        .find(|entry| entry.path().is_dir())
        .unwrap()
        .path();
    let input = openut_dongle::record::session::open_recording(&session).unwrap();
    let mut reader = RecordReader::new(input).unwrap();
    let mut beyond_hour = false;
    while let Some(row) = reader.read_record().unwrap() {
        beyond_hour |= matches!(row,Record::Tick{wall_ms,..}if wall_ms==after.wall_ms);
    }
    assert!(
        beyond_hour,
        "recording continues beyond the old sixty-minute limit"
    );
    assert!(!directory.0.join("config.toml").exists());
}

const SESSION: &str = "20261206-120000";
const SEGMENTS: i64 = 60;

/// Writes the closed segments and, as the last one, the one being recorded.
fn write_segments(directory: &Path, now: i64) -> Vec<PathBuf> {
    let header = Header {
        tool: "openut 0.0.0".to_owned(),
        mode: Mode::Record,
        started_wall_ms: now,
        device: DEVICE,
        server_running_at_start: false,
        anonymized: false,
    };
    fs::create_dir_all(directory).unwrap();
    let mut paths = Vec::new();
    for number in 1..=SEGMENTS {
        let mut output = RecordWriter::new(Vec::new(), &header).unwrap();
        output
            .write_record(&Record::Tick {
                mono_us: number as u64,
                wall_ms: now + number,
            })
            .unwrap();
        if number < SEGMENTS {
            output
                .write_record(&Record::Footer {
                    mono_us: number as u64,
                    wall_ms: Some(now + number),
                    reports: 0,
                    malformed: 0,
                    estimated_lost: None,
                    dropped_reports: Some(0),
                    reason: EndReason::Duration,
                    time_reversed: 0,
                })
                .unwrap();
        }
        let path = directory.join(format!("{SESSION}-{number:03}.jsonl"));
        fs::write(&path, output.into_inner()).unwrap();
        paths.push(path);
    }
    paths
}

/// Runs the real cleanup on another thread while `body` uses the same segments.
/// `body` receives the raw paths, the last of which is still being recorded, and
/// a function that tells whether the cleanup has finished.
fn while_segments_are_compressed(
    local: &Path,
    now: i64,
    body: impl FnOnce(&[PathBuf], &dyn Fn() -> bool),
) {
    let sessions = local.join("OpenUT/dongle/sessions");
    let paths = write_segments(&sessions.join(SESSION), now);
    let budget = Budget::new(cleanup::scan_usage(&sessions).unwrap(), u64::MAX);
    let start = Barrier::new(2);
    thread::scope(|scope| {
        let cleaner = scope.spawn(|| {
            start.wait();
            cleanup::run_once(
                &sessions,
                &budget,
                paths.last().map(PathBuf::as_path),
                SystemTime::now(),
                Limits::default(),
                &AtomicBool::new(false),
                &RealFiles,
            )
        });
        start.wait();
        body(&paths, &|| cleaner.is_finished());
        let stats = cleaner.join().unwrap();
        assert_eq!(stats.failures, []);
        assert_eq!(stats.compressed, paths.len() - 1);
    });
}

#[test]
fn reports_created_while_segments_are_compressed_keep_every_row() {
    for _ in 0..10 {
        let directory = TestDirectory::new().unwrap();
        let now = wall_now();
        // A compressed segment ends at the time its raw file was written, which
        // must not be later than the report.
        let report_at = now + 60_000;
        let expected: Vec<_> = (1..=SEGMENTS).map(|number| now + number).collect();
        while_segments_are_compressed(&directory.0, now, |_, finished| {
            for index in 0.. {
                let last = finished();
                let reports = directory.0.join(format!("reports-{index}"));
                let request = report_request(&directory.0, reports, report_at);
                let report = create_report_with(request, |_| false).unwrap();
                assert!(report.includes_recording, "report {index}");
                let recordings = reported_recordings(&report.path);
                assert_eq!(recordings.len(), 1);
                let ticks: Vec<_> = recordings[0]
                    .iter()
                    .filter_map(|row| match row {
                        Record::Tick { wall_ms, .. } => Some(*wall_ms),
                        _ => None,
                    })
                    .collect();
                assert_eq!(ticks, expected, "report {index}");
                if last {
                    break;
                }
            }
        });
    }
}

/// Follows each raw file up to the moment it stops opening. The replacement
/// must open right then, whatever the reason the platform gives for the raw one.
#[test]
fn a_segment_opens_at_every_moment_of_its_replacement() {
    let mut reasons = BTreeMap::<String, u32>::new();
    for _ in 0..10 {
        let directory = TestDirectory::new().unwrap();
        while_segments_are_compressed(&directory.0, wall_now(), |paths, _| {
            for path in &paths[..paths.len() - 1] {
                let deadline = Instant::now() + Duration::from_secs(30);
                let error = loop {
                    if let Err(error) = File::open(path) {
                        break error;
                    }
                    assert!(Instant::now() < deadline, "the raw file is replaced");
                };
                *reasons.entry(format!("{:?}", error.kind())).or_default() += 1;
                let (_, replaced) = open_or_replacement(path)
                    .unwrap_or_else(|failure| panic!("{failure} after {error}"));
                assert!(replaced, "after {error}");
            }
        });
    }
    // Not captured by the test harness: this shows in the CI log which errors
    // the platform returns while cleanup deletes a file.
    let line = format!("raw segments stopped opening with {reasons:?}\n");
    std::io::stdout().write_all(line.as_bytes()).unwrap();
}
