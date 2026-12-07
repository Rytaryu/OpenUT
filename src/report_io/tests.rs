use super::*;
use crate::paths::TestDirectory;
use crate::report::{Entry, SecretKind};
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};

const NOW: i64 = 1_796_515_200_000;

fn request(directory: &Path) -> ReportRequest {
    ReportRequest {
        reports_dir: directory.join("reports"),
        app_log_dir: Some(directory.join("logs")),
        recording_dir: Some(directory.join("dongle")),
        config_path: Some(directory.join("config.toml")),
        tracker_names_path: Some(directory.join("tracker-names.json")),
        environment: Environment::default(),
        known_values: KnownValues::default(),
        now_ms: NOW,
    }
}

fn archive_entries(bytes: Vec<u8>) -> Vec<(String, Vec<u8>)> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..archive.len())
        .map(|index| {
            let mut file = archive.by_index(index).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            (name, bytes)
        })
        .collect()
}

#[test]
fn report_zip_selects_only_app_logs_and_never_walks_other_private_directories() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    fs::create_dir(directory.0.join("logs"))?;
    fs::write(
        directory.0.join("logs/openut-20261206.log"),
        "\\\\AB\\share\\log C:/Users/cd/file ok ms\n",
    )?;
    fs::write(
        directory.0.join("logs/tracker-names.json"),
        "PRIVATE-TRACKER",
    )?;
    fs::write(directory.0.join("calibration.json"), "PRIVATE-CALIBRATION")?;
    fs::create_dir(directory.0.join("updates"))?;
    fs::write(directory.0.join("updates/private.bin"), "PRIVATE-UPDATE")?;
    fs::write(
        directory.0.join("config.toml"),
        "log_dir='\\\\AB\\share\\logs'\n[watch]\nhub_process_names=['ab.exe']\n",
    )?;
    let mut input = request(&directory.0);
    input.known_values.add(SecretKind::Pc, "AB");
    input.known_values.add(SecretKind::User, "cd");
    let opened = AtomicBool::new(false);
    let result = create_report_with(input, |path| {
        assert!(path.is_file());
        opened.store(true, Ordering::Relaxed);
        true
    })
    .unwrap();
    assert!(opened.load(Ordering::Relaxed));
    assert!(result.explorer_opened);
    assert!(!result.includes_recording);
    let entries = archive_entries(fs::read(&result.path)?);
    assert_eq!(
        entries
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["environment.txt", "logs/openut-20261206.log", "README.txt"]
    );
    for (_, bytes) in &entries {
        let text = String::from_utf8_lossy(bytes);
        for private in [
            "PRIVATE-TRACKER",
            "PRIVATE-CALIBRATION",
            "PRIVATE-UPDATE",
            "ab.exe",
            "\\\\AB\\",
            "/Users/cd/",
        ] {
            assert!(!text.contains(private));
        }
    }
    assert!(
        !directory
            .0
            .join("reports")
            .read_dir()?
            .flatten()
            .any(|entry| entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "partial"))
    );
    Ok(())
}

#[test]
fn a_sixth_report_removes_only_the_oldest_completed_report() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let reports = directory.0.join("reports");
    fs::create_dir(&reports)?;
    for day in 1..=5 {
        fs::write(
            reports.join(format!("OpenUT-report-2026120{day}-000000.zip")),
            b"old report",
        )?;
    }
    fs::write(reports.join("unrelated.zip"), b"keep")?;
    fs::write(
        reports.join("OpenUT-report-20261201-000000.partial"),
        b"keep",
    )?;
    create_report_with(request(&directory.0), |_| false).unwrap();
    let names: Vec<_> = reports
        .read_dir()?
        .flatten()
        .map(|entry| entry.file_name())
        .collect();
    assert!(!names.contains(&"OpenUT-report-20261201-000000.zip".into()));
    assert!(names.contains(&"unrelated.zip".into()));
    assert!(names.contains(&"OpenUT-report-20261201-000000.partial".into()));
    assert_eq!(
        names
            .iter()
            .filter(|name| name.to_str().is_some_and(is_report_name))
            .count(),
        5
    );
    Ok(())
}

#[test]
fn creating_twice_in_the_same_second_keeps_the_first_bundle_and_leaves_no_partial() -> io::Result<()>
{
    let directory = TestDirectory::new()?;
    let first = create_report_with(request(&directory.0), |_| false).unwrap();
    let bytes = fs::read(&first.path)?;
    assert_eq!(
        create_report_with(request(&directory.0), |_| panic!(
            "must not open after failure"
        ))
        .unwrap_err(),
        ReportError::Io
    );
    assert_eq!(fs::read(first.path)?, bytes);
    assert!(
        directory
            .0
            .join("reports")
            .read_dir()?
            .flatten()
            .all(|entry| entry
                .path()
                .extension()
                .is_none_or(|extension| extension != "partial"))
    );
    Ok(())
}

fn completed_recording(at: i64) -> Vec<u8> {
    let header = serde_json::json!({"type":"header","format":"openut.dongle-record","version":2,"tool":"openut 0.0.0","mode":"record","started_wall_ms":at-1000,"device":{"vid":"0000","pid":"0000","interface":0,"usage_page":"0000","usage":"0000"},"server_running_at_start":false,"anonymized":false});
    let footer = Record::Footer {
        mono_us: 1000,
        wall_ms: Some(at),
        reports: 0,
        malformed: 0,
        estimated_lost: None,
        dropped_reports: None,
        reason: openut_dongle::record::EndReason::Complete,
        time_reversed: 0,
    };
    format!("{}\n{}\n", header, serde_json::to_string(&footer).unwrap()).into_bytes()
}

#[test]
fn only_the_newest_recording_ended_within_twenty_four_hours_is_included() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let dongle = directory.0.join("dongle");
    fs::create_dir(&dongle)?;
    fs::write(dongle.join("older.jsonl"), completed_recording(NOW - 1000))?;
    fs::write(dongle.join("latest.jsonl"), completed_recording(NOW - 500))?;
    fs::write(
        dongle.join("outside-day.jsonl"),
        completed_recording(NOW - 86_400_001),
    )?;
    fs::write(dongle.join("future.jsonl"), completed_recording(NOW + 1))?;
    fs::write(dongle.join("active.jsonl"), b"incomplete active record")?;
    assert_eq!(
        newest_recording(&dongle, NOW),
        Some(dongle.join("latest.jsonl"))
    );
    let result = create_report_with(request(&directory.0), |_| false).unwrap();
    assert!(result.includes_recording);
    let entries = archive_entries(fs::read(result.path)?);
    let records: Vec<_> = entries
        .iter()
        .filter(|(name, _)| name.starts_with("dongle/"))
        .collect();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].0, "dongle/record.jsonl");
    let (_, readme) = entries
        .iter()
        .find(|(name, _)| name == "README.txt")
        .unwrap();
    let readme = String::from_utf8_lossy(readme);
    assert!(readme.contains("作成日時（UTC）: "));
    assert!(readme.contains("dongle/record.jsonl\n"));
    for removed in ["まだどこにも送っていません", "中身を確かめて", "体の動き"]
    {
        assert!(!readme.contains(removed));
    }
    Ok(())
}

#[test]
fn an_export_check_failure_omits_the_recording_and_keeps_other_information() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let dongle = directory.0.join("dongle");
    fs::create_dir(&dongle)?;
    let mut bytes = b"invalid header\n".to_vec();
    bytes.extend(
        completed_recording(NOW)
            .split(|byte| *byte == b'\n')
            .nth(1)
            .unwrap(),
    );
    bytes.push(b'\n');
    fs::write(dongle.join("broken.jsonl"), bytes)?;
    let result = create_report_with(request(&directory.0), |_| false).unwrap();
    assert!(!result.includes_recording);
    assert!(result.omissions.contains(&Omission::RecordingPrivacy));
    let entries = archive_entries(fs::read(result.path)?);
    assert!(entries.iter().all(|(name, _)| !name.starts_with("dongle/")));
    assert!(entries.iter().any(|(name, bytes)| name == "README.txt"
        && String::from_utf8_lossy(bytes).contains(Omission::RecordingPrivacy.message())));
    Ok(())
}

#[test]
fn oversized_zip_is_rebuilt_without_the_recording() {
    let make = || {
        let mut state = 19_u32;
        let noise = (0..100_000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            })
            .collect();
        PreparedBundle {
            entries: vec![
                Entry {
                    name: "environment.txt".to_owned(),
                    bytes: b"safe environment\n".to_vec(),
                },
                Entry {
                    name: "dongle/record.jsonl".to_owned(),
                    bytes: noise,
                },
            ],
            omissions: Vec::new(),
            omitted_record_lines: 0,
            omitted_log_lines: 0,
            includes_recording: true,
            created_ms: NOW,
        }
    };
    let mut expected = make();
    expected.omit_recording_for_size();
    let limit = zip_bytes(&expected).unwrap().len();
    let mut bundle = make();
    let bytes = bundle_zip(&mut bundle, limit).unwrap();
    assert!(bytes.len() <= limit);
    assert!(!bundle.includes_recording);
    assert!(bundle.omissions.contains(&Omission::RecordingSize));
    assert!(
        archive_entries(bytes)
            .iter()
            .all(|(name, _)| !name.starts_with("dongle/"))
    );
    assert_eq!(
        bundle_zip(&mut bundle, 1).unwrap_err(),
        ReportError::TooLarge
    );
}

#[test]
fn one_shot_recording_cannot_start_until_the_request_is_cleared() {
    let cleared = AtomicBool::new(false);
    assert!(consume_next_start(true, || {
        cleared.store(true, Ordering::Relaxed);
        Ok(())
    }));
    assert!(cleared.load(Ordering::Relaxed));
    assert!(!consume_next_start(true, || Err(
        io::ErrorKind::PermissionDenied.into()
    )));
    assert!(!consume_next_start(false, || panic!(
        "no write without a pending request"
    )));
}

#[test]
fn an_existing_partial_owned_by_another_request_is_not_deleted() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let reports = directory.0.join("reports");
    fs::create_dir(&reports)?;
    let partial = reports.join(format!(
        "OpenUT-report-{}.partial",
        report::utc_stamp(NOW, false)
    ));
    fs::write(&partial, b"another request is still writing")?;
    assert_eq!(
        create_report_with(request(&directory.0), |_| false).unwrap_err(),
        ReportError::Io
    );
    assert_eq!(fs::read(partial)?, b"another request is still writing");
    Ok(())
}

#[test]
fn persisted_disconnected_names_are_used_for_redaction_but_the_private_table_is_not_exported()
-> io::Result<()> {
    let directory = TestDirectory::new()?;
    fs::create_dir(directory.0.join("logs"))?;
    let names = serde_json::json!({"schema":2,"next":2,"rows":[{"id":"0123456789","serial":"SYNTHETIC-OLD-SERIAL-584","number":1,"last_seen_utc":"2026-12-05"}]});
    fs::write(directory.0.join("tracker-names.json"), names.to_string())?;
    fs::write(
        directory.0.join("logs/openut-20261206.log"),
        "SYNTHETIC-OLD-SERIAL-584 0123456789 01:23:45:67:89\n",
    )?;
    let result = create_report_with(request(&directory.0), |_| false).unwrap();
    let entries = archive_entries(fs::read(result.path)?);
    assert!(entries.iter().any(|(name, _)| name.starts_with("logs/")));
    for (name, bytes) in entries {
        assert!(!name.contains("tracker-names"));
        let text = String::from_utf8_lossy(&bytes);
        for value in ["SYNTHETIC-OLD-SERIAL-584", "0123456789", "01:23:45:67:89"] {
            assert!(!text.contains(value));
        }
    }
    Ok(())
}

#[test]
fn corrupt_unreadable_or_oversized_private_inventory_omits_logs_without_copying_parse_errors()
-> io::Result<()> {
    for kind in 0..3 {
        let directory = TestDirectory::new()?;
        fs::create_dir(directory.0.join("logs"))?;
        fs::write(
            directory.0.join("logs/openut-20261206.log"),
            "SYNTHETIC-PRIVATE-IDENTIFIER\n",
        )?;
        let path = directory.0.join("tracker-names.json");
        match kind {
            0 => fs::write(&path, "invalid SYNTHETIC-PRIVATE-IDENTIFIER table")?,
            1 => fs::create_dir(&path)?,
            _ => fs::write(&path, vec![b'x'; 65_537])?,
        }
        let result = create_report_with(request(&directory.0), |_| false).unwrap();
        assert!(result.omissions.contains(&Omission::LogsPrivacy));
        for (name, bytes) in archive_entries(fs::read(result.path)?) {
            assert!(!name.starts_with("logs/"));
            assert!(!String::from_utf8_lossy(&bytes).contains("SYNTHETIC-PRIVATE-IDENTIFIER"));
        }
    }
    Ok(())
}
