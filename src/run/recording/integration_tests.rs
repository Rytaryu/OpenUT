use std::fs;
use std::io::{Cursor, Read};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use openut_dongle::record::{Device, EndReason, Record, RecordReader};
use openut_dongle::run::Stamp;

use super::Recording;
use crate::paths::TestDirectory;
use crate::report::{Environment, KnownValues};
use crate::report_io::{ReportRequest, create_report_with};
use crate::run::capture::CaptureItem;

#[test]
fn a_default_live_runtime_reports_the_current_session_without_stopping_or_configuring_it() {
    let directory = TestDirectory::new().unwrap();
    let now = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let device = Device {
        vid: 0x0bb4,
        pid: 0x0350,
        interface: 0,
        usage_page: 0xff00,
        usage: 1,
    };
    let start = Stamp {
        mono_us: 400,
        wall_ms: now,
    };
    // This is the same default constructor used unconditionally by the live
    // runtime; neither a config file nor the legacy --record flag is supplied.
    let mut recording = Recording::open(&directory.0, start, device, false).unwrap();
    let live = Stamp {
        mono_us: start.mono_us + 1_801_000_000,
        wall_ms: now + 1_801_000,
    };
    recording.capture(&CaptureItem::Idle(live), 0);
    let sessions = directory.0.join("OpenUT/dongle/sessions");
    let needle = format!("\"wall_ms\":{}", live.wall_ms);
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
                        fs::read_to_string(entry.path()).is_ok_and(|text| text.contains(&needle))
                    })
            });
        if ready {
            break;
        }
        assert!(Instant::now() < deadline, "live recording flush");
        thread::sleep(Duration::from_millis(2));
    }
    let request = ReportRequest {
        reports_dir: directory.0.join("reports"),
        app_log_dir: None,
        recording_dir: Some(directory.0.join("OpenUT/dongle")),
        config_path: None,
        tracker_names_path: None,
        environment: Environment::default(),
        known_values: KnownValues::default(),
        now_ms: live.wall_ms,
    };
    let report = create_report_with(request, |_| false).unwrap();
    assert!(report.includes_recording);
    let mut zip = zip::ZipArchive::new(Cursor::new(fs::read(report.path).unwrap())).unwrap();
    let mut recordings = 0;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).unwrap();
        if !entry.name().unwrap().starts_with("dongle/") {
            continue;
        }
        recordings += 1;
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        let mut reader = RecordReader::new(Cursor::new(bytes)).unwrap();
        let mut current = false;
        let mut footer = false;
        while let Some(row) = reader.read_record().unwrap() {
            current |= matches!(row,Record::Tick{wall_ms,..}if wall_ms==live.wall_ms);
            footer |= matches!(row, Record::Footer { .. });
        }
        assert!(current, "the current flushed point is included");
        assert!(!footer, "the runtime is still recording");
    }
    assert_eq!(recordings, 1);
    let after = Stamp {
        mono_us: start.mono_us + 3_661_000_000,
        wall_ms: now + 3_661_000,
    };
    recording.capture(&CaptureItem::Idle(after), 0);
    let notices = recording.finish(after, EndReason::Complete);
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
