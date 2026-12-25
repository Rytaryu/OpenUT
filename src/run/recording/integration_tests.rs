use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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

/// Writes closed segments and the one still being recorded; returns the latter.
fn write_segments(directory: &Path, session: &str, now: i64, count: u64) -> PathBuf {
    let header = Header {
        tool: "openut 0.0.0".to_owned(),
        mode: Mode::Record,
        started_wall_ms: now,
        device: DEVICE,
        server_running_at_start: false,
        anonymized: false,
    };
    fs::create_dir_all(directory).unwrap();
    let mut path = PathBuf::new();
    for number in 1..=count {
        let mut output = RecordWriter::new(Vec::new(), &header).unwrap();
        output
            .write_record(&Record::Tick {
                mono_us: number,
                wall_ms: now + number as i64,
            })
            .unwrap();
        if number < count {
            output
                .write_record(&Record::Footer {
                    mono_us: number,
                    wall_ms: Some(now + number as i64),
                    reports: 0,
                    malformed: 0,
                    estimated_lost: None,
                    dropped_reports: Some(0),
                    reason: EndReason::Duration,
                    time_reversed: 0,
                })
                .unwrap();
        }
        path = directory.join(format!("{session}-{number:03}.jsonl"));
        fs::write(&path, output.into_inner()).unwrap();
    }
    path
}

#[test]
fn reports_created_while_segments_are_compressed_keep_every_row() {
    const SEGMENTS: u64 = 60;
    for _ in 0..10 {
        let directory = TestDirectory::new().unwrap();
        let sessions = directory.0.join("OpenUT/dongle/sessions");
        let session = "20261206-120000";
        let now = wall_now();
        let active = write_segments(&sessions.join(session), session, now, SEGMENTS);
        let expected: Vec<_> = (1..=SEGMENTS as i64).map(|number| now + number).collect();
        let budget = Budget::new(cleanup::scan_usage(&sessions).unwrap(), u64::MAX);
        let start = Barrier::new(2);
        thread::scope(|scope| {
            let cleaner = scope.spawn(|| {
                start.wait();
                cleanup::run_once(
                    &sessions,
                    &budget,
                    Some(&active),
                    SystemTime::now(),
                    Limits::default(),
                    &AtomicBool::new(false),
                    &RealFiles,
                )
            });
            start.wait();
            for index in 0.. {
                let last = cleaner.is_finished();
                let reports = directory.0.join(format!("reports-{index}"));
                let request = report_request(&directory.0, reports, now + SEGMENTS as i64);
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
            let stats = cleaner.join().unwrap();
            assert_eq!(stats.failures, []);
            assert_eq!(stats.compressed as u64, SEGMENTS - 1);
        });
    }
}
