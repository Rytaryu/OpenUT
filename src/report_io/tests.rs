use super::*;
use crate::paths::TestDirectory;
use crate::report::{Entry, SecretKind};
use crate::text::report as report_text;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};

const NOW: i64 = 1_796_515_200_000;

mod attempts;

fn request(directory: &Path) -> ReportRequest {
    ReportRequest {
        reports_dir: directory.join("reports"),
        app_log_dir: Some(directory.join("logs")),
        recording_dir: Some(directory.join("dongle")),
        calibration_attempts_dir: Some(directory.join("calibration-attempts")),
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
fn report_never_copies_the_private_calibration_map_archive() {
    let directory = TestDirectory::new().unwrap();
    let request = request(&directory.0);
    let private =
        br#"{"version":1,"maps":[{"synthetic_private_map":"archive-evidence-must-stay-local"}]}"#;
    for root in [
        Some(directory.0.as_path()),
        request.app_log_dir.as_deref(),
        request.recording_dir.as_deref(),
        request.calibration_attempts_dir.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        fs::create_dir_all(root).unwrap();
        fs::write(root.join(crate::calib_history::MAPS_FILENAME), private).unwrap();
    }
    let result = create_report_with(Language::Ja, request, |_| false).unwrap();
    let entries = archive_entries(fs::read(result.path).unwrap());
    assert!(entries.iter().any(|(name, _)| name == "README.txt"));
    for (name, bytes) in entries {
        assert!(!name.contains(crate::calib_history::MAPS_FILENAME));
        assert!(!String::from_utf8_lossy(&bytes).contains("archive-evidence-must-stay-local"));
    }
}

#[test]
fn report_language_changes_only_readme_and_keeps_other_archive_files_identical() -> io::Result<()> {
    let mut original_files = None;
    for language in Language::ALL {
        let directory = TestDirectory::new()?;
        let result = create_report_with(language, request(&directory.0), |_| false).unwrap();
        let entries = archive_entries(fs::read(result.path)?);
        let readme = entries
            .iter()
            .find(|(name, _)| name == "README.txt")
            .unwrap();
        if language == Language::Ja {
            assert!(readme.1.starts_with("OpenUTの問題の報告\n".as_bytes()));
        } else {
            let header = report_text::header(Language::En, report::utc_stamp(NOW, true));
            assert!(readme.1.starts_with(header.as_bytes()));
        }
        let files: Vec<_> = entries
            .into_iter()
            .filter(|(name, _)| name != "README.txt")
            .collect();
        assert!(!files.is_empty());
        if let Some(original) = &original_files {
            assert_eq!(&files, original);
        } else {
            original_files = Some(files);
        }
    }
    Ok(())
}

#[test]
fn zip_budget_rebuilds_keep_the_selected_report_language() {
    let mut bundle = PreparedBundle {
        entries: Vec::new(),
        omissions: Vec::new(),
        omitted_record_lines: 0,
        omitted_log_lines: 0,
        includes_recording: false,
        created_ms: NOW,
        recordings: Vec::new(),
        attempts: (0..2)
            .map(|index| report::AttemptSummary {
                name: format!("calibration-attempts/synthetic-{index}.json"),
                started_ms: NOW,
                end: crate::calib_attempt::AttemptEnd::Completed,
                has_after: false,
            })
            .collect(),
        attempt_omissions: Default::default(),
    };
    let mut seen = Vec::new();
    let bytes = bundle_zip_with(Language::Ko, &mut bundle, 1, 100, |language, bundle| {
        seen.push(language);
        let readme = bundle.readme(language);
        assert!(readme.starts_with(&report_text::header(
            Language::En,
            report::utc_stamp(bundle.created_ms, true),
        )));
        assert!(!readme.contains("完了") && !readme.contains("除きました"));
        Ok(vec![0; if bundle.attempts.is_empty() { 1 } else { 2 }])
    })
    .unwrap();
    assert_eq!(bytes, [0]);
    assert_eq!(seen, [Language::Ko; 3]);
    assert!(bundle.attempts.is_empty());
    assert_eq!(bundle.attempt_omissions[&AttemptOmission::Size], 2);
}

#[test]
fn report_zip_excludes_motion_record_names_and_synthetic_room_coordinates() -> io::Result<()> {
    use crate::motion_record::{AngularVelocity, Header, Pose, Row, Settings};

    let directory = TestDirectory::new()?;
    let session = "20261206-120000";
    let motion = directory.0.join("motion").join(session);
    fs::create_dir_all(&motion)?;
    let path = motion.join(format!("{session}-001.jsonl"));
    let rows = [
        Row::Header(Header::new(
            "0.2.0",
            session.to_owned(),
            NOW as u64,
            None,
            Settings {
                send_velocity: true,
                angular_velocity: AngularVelocity::Local,
                extra_prediction_ms: 0,
                stop_horizon_ms: 0,
                estimate_mode: crate::config::EstimateMode::Hold,
                estimate_report: crate::config::EstimateReport::RotationOnly,
                estimate_runaway: false,
                estimate_method: crate::config::EstimateMethod::Joint,
                estimate_gate: crate::config::EstimateGate::Score,
                estimate_turn_torso_deg: 10,
                estimate_turn_foot_deg: 10,
                estimate_turn_undecided_deg: 10,
            },
        )),
        Row::Pose(Pose {
            t: 1,
            slot: 'A',
            dev: None,
            seq: 1,
            st: 2,
            fl: 0,
            p: Some([1.234567, -7.654321, 9.876543]),
            q: Some([1.0, 0.0, 0.0, 0.0]),
            v: Some([0.0; 3]),
            w: Some([0.0; 3]),
            tt: 0,
            out: None,
        }),
    ];
    let mut original = Vec::new();
    for row in rows {
        serde_json::to_writer(&mut original, &row)?;
        original.push(b'\n');
    }
    for coordinate in ["1.234567", "-7.654321", "9.876543"] {
        assert!(String::from_utf8_lossy(&original).contains(coordinate));
    }
    fs::write(&path, &original)?;
    fs::write(directory.0.join("config.toml"), "[record]\nmotion = true\n")?;
    let result = create_report_with(Language::Ja, request(&directory.0), |_| false).unwrap();
    let entries = archive_entries(fs::read(result.path)?);
    assert!(entries.iter().all(|(name, _)| !name.contains("motion")));
    let environment = entries
        .iter()
        .find(|(name, _)| name == "environment.txt")
        .unwrap();
    assert!(String::from_utf8_lossy(&environment.1).contains("record.motion = true\n"));
    for (_, bytes) in entries {
        let text = String::from_utf8_lossy(&bytes);
        for coordinate in ["1.234567", "-7.654321", "9.876543"] {
            assert!(!text.contains(coordinate));
        }
        assert!(!text.contains("openut.motion-record"));
    }
    assert_eq!(fs::read(path)?, original);
    Ok(())
}

#[test]
fn report_zip_keeps_space_change_magnitudes_without_origin_or_universe_values() -> io::Result<()> {
    use crate::calib_flow::SpaceChangeDiagnostic;
    use openut_space::fingerprint::SpaceFingerprint;
    use openut_space::{Pose, Quat, Vec3};

    let directory = TestDirectory::new()?;
    let saved = SpaceFingerprint::new(
        9_876_543_210,
        Pose {
            position: Vec3::new(1234.5678, 2345.6789, 3456.789),
            rotation: Quat::yaw(0.7654321),
        },
        Some([2.5, 3.0]),
    )
    .unwrap();
    let mut current = saved;
    current.standing_origin.position.x += 0.125;
    current.standing_origin.rotation = Quat::yaw(0.25) * saved.standing_origin.rotation;
    let line = format!(
        "{}\n",
        SpaceChangeDiagnostic {
            difference: saved.difference(&current),
            calibration_age: Some(std::time::Duration::from_secs(39)),
            cause: openut_space::fingerprint::SpaceChangeCause::StandingZeroPoseReset,
            action: crate::calib_flow::OriginChangeAction::Notify,
        }
    );
    fs::create_dir(directory.0.join("logs"))?;
    fs::write(directory.0.join("logs/openut-20261206.log"), &line)?;
    let mut input = request(&directory.0);
    input.known_values.add(SecretKind::Universe, "9876543210");
    input
        .known_values
        .add(SecretKind::Universe, saved.universe_hash.to_string());
    let result = create_report_with(Language::Ja, input, |_| true).unwrap();
    let entries = archive_entries(fs::read(result.path)?);
    let exported = entries
        .iter()
        .find(|(name, _)| name == "logs/openut-20261206.log")
        .unwrap();
    assert_eq!(exported.1, line.as_bytes());
    for (_, bytes) in entries {
        let text = String::from_utf8_lossy(&bytes);
        for private in [
            "9876543210".to_owned(),
            saved.universe_hash.to_string(),
            "1234.5678".to_owned(),
            "2345.6789".to_owned(),
            "3456.789".to_owned(),
            "standing_origin".to_owned(),
            "universe_hash".to_owned(),
        ] {
            assert!(!text.contains(&private), "{private}");
        }
    }
    Ok(())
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
    fs::write(
        directory.0.join("estimate-prior.json"),
        "PRIVATE-ESTIMATE-PRIOR",
    )?;
    fs::write(
        directory.0.join("logs/estimate-prior.json"),
        "PRIVATE-ESTIMATE-PRIOR-IN-LOGS",
    )?;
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
    let result = create_report_with(Language::Ja, input, |path| {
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
            "PRIVATE-ESTIMATE-PRIOR",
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
    create_report_with(Language::Ja, request(&directory.0), |_| false).unwrap();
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
    let first = create_report_with(Language::Ja, request(&directory.0), |_| false).unwrap();
    let bytes = fs::read(&first.path)?;
    assert_eq!(
        create_report_with(Language::Ja, request(&directory.0), |_| panic!(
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

fn write_session(
    directory: &Path,
    session: &str,
    number: u64,
    bytes: &[u8],
) -> io::Result<PathBuf> {
    let directory = directory.join("sessions").join(session);
    fs::create_dir_all(&directory)?;
    let path = directory.join(format!("{session}-{number:03}.jsonl"));
    fs::write(&path, bytes)?;
    Ok(path)
}

fn segment_bytes(start: i64, at: i64, ticks: usize, footer: bool) -> Vec<u8> {
    let complete = completed_recording(start + 1000);
    let header_end = complete.iter().position(|byte| *byte == b'\n').unwrap() + 1;
    let mut bytes = complete[..header_end].to_vec();
    for index in 0..ticks {
        let tick = Record::Tick {
            mono_us: u64::try_from(at.saturating_sub(start)).unwrap_or(0) * 1000 + index as u64,
            wall_ms: at + index as i64,
        };
        bytes.extend(serde_json::to_vec(&tick).unwrap());
        bytes.push(b'\n');
    }
    if footer {
        let mut end: serde_json::Value =
            serde_json::from_slice(complete.split(|byte| *byte == b'\n').nth(1).unwrap()).unwrap();
        end["mono_us"] = serde_json::json!(
            u64::try_from(at.saturating_sub(start)).unwrap_or(0) * 1000 + ticks as u64
        );
        end["wall_ms"] = serde_json::json!(at + ticks as i64);
        bytes.extend(serde_json::to_vec(&end).unwrap());
        bytes.push(b'\n');
    }
    bytes
}

fn gzip_file(path: &Path, bytes: &[u8], modified_ms: i64) -> io::Result<PathBuf> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(bytes)?;
    let mut compressed = path.as_os_str().to_owned();
    compressed.push(".gz");
    let compressed = PathBuf::from(compressed);
    fs::write(&compressed, encoder.finish()?)?;
    OpenOptions::new()
        .write(true)
        .open(&compressed)?
        .set_times(fs::FileTimes::new().set_modified(
            std::time::UNIX_EPOCH + std::time::Duration::from_millis(modified_ms as u64),
        ))?;
    Ok(compressed)
}

fn exported_ticks(bundle: &PreparedBundle) -> Vec<i64> {
    let mut ticks = Vec::new();
    for entry in &bundle.entries {
        if !entry.name.starts_with("dongle/") {
            continue;
        }
        let mut reader =
            openut_dongle::record::RecordReader::new(Cursor::new(&entry.bytes)).unwrap();
        while let Some(record) = reader.read_record().unwrap() {
            if let Record::Tick { wall_ms, .. } = record {
                ticks.push(wall_ms);
            }
        }
        assert_eq!(reader.stats().malformed, 0);
    }
    ticks
}

#[test]
fn active_snapshot_keeps_written_ticks_and_omits_the_incomplete_last_line() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let dongle = directory.0.join("dongle");
    let mut bytes = segment_bytes(NOW - 1000, NOW - 200, 3, false);
    // Even a syntactically complete JSON object is an unfinished row until its
    // newline is written. The ordinary RecordReader would otherwise accept it.
    bytes.extend(
        serde_json::to_vec(&Record::Tick {
            mono_us: 999_999_999,
            wall_ms: NOW + 100,
        })
        .unwrap(),
    );
    write_session(&dongle, "20261206-120000", 1, &bytes)?;
    let result = create_report_with(Language::Ja, request(&directory.0), |_| false).unwrap();
    let entries = archive_entries(fs::read(result.path)?);
    let entry = entries
        .iter()
        .find(|(name, _)| name.starts_with("dongle/"))
        .unwrap();
    let mut reader = openut_dongle::record::RecordReader::new(Cursor::new(&entry.1)).unwrap();
    let mut ticks = 0;
    while let Some(record) = reader.read_record()? {
        assert!(matches!(record, Record::Tick { .. }));
        ticks += 1;
    }
    assert_eq!(ticks, 3);
    assert_eq!(reader.stats().malformed, 0);
    let readme = &entries
        .iter()
        .find(|(name, _)| name == "README.txt")
        .unwrap()
        .1;
    assert!(String::from_utf8_lossy(readme).contains("締めの行: なし"));
    Ok(())
}

#[test]
fn gzip_is_preferred_and_recency_uses_its_timestamp_not_the_raw_file() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let dongle = directory.0.join("dongle");
    let path = write_session(
        &dongle,
        "20261206-120000",
        1,
        &segment_bytes(NOW - 1000, NOW - 900, 1, true),
    )?;
    gzip_file(&path, &segment_bytes(NOW - 1000, NOW - 100, 1, true), NOW)?;
    let old = write_session(&dongle, "20261206-120000", 2, &completed_recording(NOW))?;
    gzip_file(&old, &completed_recording(NOW), NOW - 86_400_001)?;
    let (recordings, omissions) =
        select_recordings(&dongle, NOW, report::RECORD_BYTES, |segment| {
            session::open_snapshot(&segment.path)
        });
    assert!(omissions.is_empty());
    let bundle = report::prepare(
        &Environment::default(),
        None,
        Vec::new(),
        recordings,
        KnownValues::default(),
        NOW,
    )
    .unwrap();
    assert_eq!(exported_ticks(&bundle), vec![NOW - 100]);
    Ok(())
}

#[test]
fn a_raw_file_compressed_after_listing_is_read_from_its_gzip_replacement() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let dongle = directory.0.join("dongle");
    let raw = segment_bytes(NOW - 1000, NOW - 100, 1, true);
    let path = write_session(&dongle, "20261206-120000", 1, &raw)?;
    let mut calls = 0;
    let (recordings, omissions) =
        select_recordings(&dongle, NOW, report::RECORD_BYTES, |segment| {
            calls += 1;
            if calls == 1 {
                gzip_file(&path, &raw, NOW)?;
                fs::remove_file(&path)?;
            }
            session::open_snapshot(&segment.path)
        });
    assert_eq!(calls, 2);
    assert!(omissions.is_empty());
    let bundle = report::prepare(
        &Environment::default(),
        None,
        Vec::new(),
        recordings,
        KnownValues::default(),
        NOW,
    )
    .unwrap();
    assert_eq!(exported_ticks(&bundle), vec![NOW - 100]);
    Ok(())
}

/// Cleanup can be deleting the raw segment at any point after the report listed
/// it. Windows keeps the name for a moment and refuses to open it.
#[cfg(windows)]
#[test]
fn a_raw_file_being_deleted_after_listing_is_read_from_its_gzip_replacement() -> io::Result<()> {
    // The calls are: measure 2, measure 1, join 1, join 2.
    for deleting_at in [2, 3] {
        let directory = TestDirectory::new()?;
        let dongle = directory.0.join("dongle");
        let session = "20261206-120000";
        let closed = segment_bytes(NOW - 1000, NOW - 200, 1, true);
        let path = write_session(&dongle, session, 1, &closed)?;
        write_session(
            &dongle,
            session,
            2,
            &segment_bytes(NOW - 1000, NOW - 100, 1, false),
        )?;
        let mut calls = 0;
        let mut pending = None;
        let (recordings, omissions) =
            select_recordings(&dongle, NOW, report::RECORD_BYTES, |segment| {
                calls += 1;
                if calls == deleting_at {
                    assert_eq!(segment.number, 1);
                    gzip_file(&path, &closed, NOW)?;
                    pending = Some(crate::paths::hold_pending_deletion(&path)?);
                }
                session::open_snapshot(&segment.path)
            });
        assert_eq!(omissions, [], "deleting at call {deleting_at}");
        let bundle = report::prepare(
            &Environment::default(),
            None,
            Vec::new(),
            recordings,
            KnownValues::default(),
            NOW,
        )
        .unwrap();
        assert_eq!(exported_ticks(&bundle), [NOW - 200, NOW - 100]);
        assert_eq!(calls, 4);
        drop(pending);
        assert!(!path.exists());
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn the_end_of_a_raw_file_being_deleted_comes_from_its_gzip_replacement() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let raw = segment_bytes(NOW - 1000, NOW - 100, 1, true);
    let path = write_session(&directory.0, "20261206-120000", 1, &raw)?;
    let segment = Segment {
        number: 1,
        path: path.clone(),
        compressed: false,
    };
    gzip_file(&path, &raw, NOW - 50)?;
    let pending = crate::paths::hold_pending_deletion(&path)?;
    assert_eq!(segment_end(&segment), Some(NOW - 50));
    drop(pending);
    Ok(())
}

#[test]
fn the_open_snapshot_remains_readable_after_another_handle_deletes_its_file() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let dongle = directory.0.join("dongle");
    let path = write_session(
        &dongle,
        "20261206-120000",
        1,
        &segment_bytes(NOW - 1000, NOW - 100, 3, true),
    )?;
    let mut calls = 0;
    let (recordings, omissions) =
        select_recordings(&dongle, NOW, report::RECORD_BYTES, |segment| {
            let input = session::open_snapshot(&segment.path)?;
            calls += 1;
            if calls == 2 {
                fs::remove_file(&path)?;
            }
            Ok(input)
        });
    assert_eq!(calls, 2);
    assert!(!path.exists());
    assert!(omissions.is_empty());
    let bundle = report::prepare(
        &Environment::default(),
        None,
        Vec::new(),
        recordings,
        KnownValues::default(),
        NOW,
    )
    .unwrap();
    assert_eq!(exported_ticks(&bundle), vec![NOW - 100, NOW - 99, NOW - 98]);
    Ok(())
}

#[test]
fn raw_selection_budget_counts_expanded_bytes_and_stops_after_the_reaching_segment()
-> io::Result<()> {
    let directory = TestDirectory::new()?;
    let dongle = directory.0.join("dongle");
    let old = segment_bytes(NOW - 1000, NOW - 900, 100, true);
    let newest = segment_bytes(NOW - 1000, NOW - 200, 100, true);
    for (number, bytes) in [(1, &old), (2, &newest)] {
        let path = write_session(&dongle, "20261206-120000", number, bytes)?;
        let compressed = gzip_file(&path, bytes, NOW)?;
        assert!(fs::metadata(compressed)?.len() < newest.len() as u64 / 2);
        fs::remove_file(path)?;
    }
    let mut opened = Vec::new();
    let (recordings, omissions) = select_recordings(&dongle, NOW, newest.len() / 2, |segment| {
        opened.push(segment.number);
        session::open_snapshot(&segment.path)
    });
    assert_eq!(opened, vec![2, 2]);
    assert!(omissions.is_empty());
    let bundle = report::prepare(
        &Environment::default(),
        None,
        Vec::new(),
        recordings,
        KnownValues::default(),
        NOW,
    )
    .unwrap();
    assert_eq!(exported_ticks(&bundle).len(), 100);
    Ok(())
}

#[test]
fn zip_retries_smaller_budgets_on_the_same_checked_snapshot_before_omitting_it() {
    let checked =
        report::anonymized_recording(Cursor::new(segment_bytes(NOW - 1000, NOW - 500, 500, true)))
            .unwrap();
    let mut bundle = report::prepare(
        &Environment::default(),
        None,
        Vec::new(),
        [report::SessionRecording {
            session: "20261206-120000".to_owned(),
            recording: checked,
        }],
        KnownValues::default(),
        NOW,
    )
    .unwrap();
    bundle.limit_recordings(10_000);
    let mut sizes = Vec::new();
    let bytes = bundle_zip_with(Language::Ja, &mut bundle, 1, 10_000, |_language, bundle| {
        sizes.push(
            bundle
                .entries
                .iter()
                .filter(|entry| entry.name.starts_with("dongle/"))
                .map(|entry| entry.bytes.len())
                .sum::<usize>(),
        );
        Ok(vec![0; if bundle.includes_recording { 2 } else { 1 }])
    })
    .unwrap();
    assert_eq!(sizes.len(), 4);
    for (size, budget) in sizes.into_iter().zip([10_000, 5_000, 2_500, 0]) {
        assert!(size <= budget);
        if budget != 0 {
            assert!(size > 0);
        }
    }
    assert_eq!(bytes, vec![0]);
    assert!(!bundle.includes_recording);
    assert!(bundle.recordings.is_empty());
}

#[test]
fn a_failed_session_does_not_omit_another_checked_session() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let dongle = directory.0.join("dongle");
    let mut broken = completed_recording(NOW);
    let _ = broken.splice(
        ..broken.iter().position(|byte| *byte == b'\n').unwrap(),
        b"invalid header".iter().copied(),
    );
    write_session(&dongle, "20261206-120000", 1, &broken)?;
    write_session(
        &dongle,
        "20261206-110000",
        1,
        &segment_bytes(NOW - 1000, NOW - 200, 1, true),
    )?;
    let (recordings, omissions) =
        select_recordings(&dongle, NOW, report::RECORD_BYTES, |segment| {
            session::open_snapshot(&segment.path)
        });
    assert!(omissions.contains(&Omission::RecordingPrivacy));
    assert_eq!(recordings.len(), 1);
    let bundle = report::prepare(
        &Environment::default(),
        None,
        Vec::new(),
        recordings,
        KnownValues::default(),
        NOW,
    )
    .unwrap();
    assert_eq!(bundle.recordings[0].name, "dongle/20261206-110000.jsonl");
    assert_eq!(exported_ticks(&bundle), vec![NOW - 200]);
    Ok(())
}

#[test]
fn a_raw_segment_at_the_day_boundary_is_included_without_a_footer() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let dongle = directory.0.join("dongle");
    let at = NOW - 86_400_000;
    write_session(
        &dongle,
        "20261205-120000",
        1,
        &segment_bytes(at - 1000, at, 1, false),
    )?;
    let (recordings, omissions) =
        select_recordings(&dongle, NOW, report::RECORD_BYTES, |segment| {
            session::open_snapshot(&segment.path)
        });
    assert!(omissions.is_empty());
    let bundle = report::prepare(
        &Environment::default(),
        None,
        Vec::new(),
        recordings,
        KnownValues::default(),
        NOW,
    )
    .unwrap();
    assert_eq!(exported_ticks(&bundle), vec![at]);
    assert!(!bundle.recordings[0].has_footer);
    Ok(())
}

#[test]
fn a_tick_written_after_the_report_request_is_included_in_the_zip() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let dongle = directory.0.join("dongle");
    let session = "20261206-120000";
    write_session(
        &dongle,
        session,
        1,
        &segment_bytes(NOW - 1000, NOW - 200, 1, true),
    )?;
    let path = write_session(
        &dongle,
        session,
        2,
        &segment_bytes(NOW - 1000, NOW - 50, 1, false),
    )?;
    let pending = request(&directory.0);
    // The UI has captured NOW, but the recorder flushes another complete row
    // before the worker reaches recording selection.
    let tick = Record::Tick {
        mono_us: 1_050_000,
        wall_ms: NOW + 50,
    };
    let mut writer = OpenOptions::new().append(true).open(&path)?;
    serde_json::to_writer(&mut writer, &tick)?;
    writer.write_all(b"\n")?;
    drop(writer);
    let original = fs::read(&path)?;

    let result = create_report_with(Language::Ja, pending, |_| false).unwrap();
    assert!(result.includes_recording);
    let entries = archive_entries(fs::read(result.path)?);
    let (_, bytes) = entries
        .iter()
        .find(|(name, _)| name == "dongle/20261206-120000.jsonl")
        .unwrap();
    let mut reader = openut_dongle::record::RecordReader::new(Cursor::new(bytes)).unwrap();
    let mut ticks = Vec::new();
    while let Some(record) = reader.read_record()? {
        if let Record::Tick { wall_ms, .. } = record {
            ticks.push(wall_ms);
        }
    }
    assert_eq!(ticks, [NOW - 200, NOW - 50, NOW + 50]);
    assert_eq!(reader.stats().malformed, 0);
    let (_, readme) = entries
        .iter()
        .find(|(name, _)| name == "README.txt")
        .unwrap();
    assert!(String::from_utf8_lossy(readme).contains("締めの行: なし"));
    assert_eq!(fs::read(path)?, original);
    Ok(())
}

#[test]
fn raw_and_gzip_segments_keep_the_exact_day_boundary_but_exclude_older_ends() -> io::Result<()> {
    for compressed in [false, true] {
        let directory = TestDirectory::new()?;
        let dongle = directory.0.join("dongle");
        let boundary = NOW - 86_400_000;
        for (number, at) in [(1, boundary - 1), (2, boundary)] {
            let bytes = segment_bytes(at - 1000, at - 1, 1, true);
            let path = write_session(&dongle, "20261205-120000", number, &bytes)?;
            if compressed {
                gzip_file(&path, &bytes, at)?;
                fs::remove_file(path)?;
            }
        }
        let (recordings, omissions) =
            select_recordings(&dongle, NOW, report::RECORD_BYTES, |segment| {
                session::open_snapshot(&segment.path)
            });
        assert!(omissions.is_empty());
        assert_eq!(recordings.len(), 1);
        let bundle = report::prepare(
            &Environment::default(),
            None,
            Vec::new(),
            recordings,
            KnownValues::default(),
            NOW,
        )
        .unwrap();
        assert_eq!(exported_ticks(&bundle), [boundary - 1], "gzip={compressed}");
    }
    Ok(())
}

#[test]
fn raw_and_gzip_segments_with_future_ends_remain_eligible() -> io::Result<()> {
    for offset in [50, 7 * 86_400_000] {
        let future = NOW + offset;
        for compressed in [false, true] {
            let directory = TestDirectory::new()?;
            let dongle = directory.0.join("dongle");
            let bytes = segment_bytes(future - 1000, future - 1, 1, true);
            let path = write_session(&dongle, "20261213-120000", 1, &bytes)?;
            if compressed {
                gzip_file(&path, &bytes, future)?;
                fs::remove_file(path)?;
            }
            let (recordings, omissions) =
                select_recordings(&dongle, NOW, report::RECORD_BYTES, |segment| {
                    session::open_snapshot(&segment.path)
                });
            assert!(omissions.is_empty());
            assert_eq!(recordings.len(), 1, "offset={offset}, gzip={compressed}");
            let bundle = report::prepare(
                &Environment::default(),
                None,
                Vec::new(),
                recordings,
                KnownValues::default(),
                NOW,
            )
            .unwrap();
            assert_eq!(
                exported_ticks(&bundle),
                [future - 1],
                "offset={offset}, gzip={compressed}"
            );
        }
    }
    Ok(())
}

#[test]
fn newest_two_sessions_include_recent_records_and_ignore_manual_and_private_names() -> io::Result<()>
{
    let directory = TestDirectory::new()?;
    let dongle = directory.0.join("dongle");
    fs::create_dir(&dongle)?;
    fs::write(dongle.join("manual.jsonl"), completed_recording(NOW))?;
    write_session(
        &dongle,
        "20261206-110000",
        1,
        &completed_recording(NOW - 1000),
    )?;
    write_session(
        &dongle,
        "20261206-120000",
        1,
        &completed_recording(NOW - 500),
    )?;
    write_session(
        &dongle,
        "20261206-100000",
        1,
        &completed_recording(NOW - 86_400_001),
    )?;
    write_session(
        &dongle,
        "20261206-090000",
        1,
        &completed_recording(NOW - 2000),
    )?;
    write_session(&dongle, "20261206-130000", 1, &completed_recording(NOW + 1))?;
    write_session(&dongle, "PRIVATE-PC", 1, &completed_recording(NOW))?;
    let result = create_report_with(Language::Ja, request(&directory.0), |_| false).unwrap();
    assert!(result.includes_recording);
    let entries = archive_entries(fs::read(result.path)?);
    let records: Vec<_> = entries
        .iter()
        .filter(|(name, _)| name.starts_with("dongle/"))
        .collect();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].0, "dongle/20261206-130000.jsonl");
    assert_eq!(records[1].0, "dongle/20261206-120000.jsonl");
    let (_, readme) = entries
        .iter()
        .find(|(name, _)| name == "README.txt")
        .unwrap();
    let readme = String::from_utf8_lossy(readme);
    assert!(readme.contains("作成日時（UTC）: "));
    assert!(readme.contains("dongle/20261206-130000.jsonl\n"));
    assert!(readme.contains("dongle/20261206-120000.jsonl\n"));
    assert!(readme.contains("締めの行: あり"));
    assert!(!readme.contains("PRIVATE-PC"));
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
    write_session(&dongle, "20261206-120000", 1, &bytes)?;
    let result = create_report_with(Language::Ja, request(&directory.0), |_| false).unwrap();
    assert!(!result.includes_recording);
    assert!(result.omissions.contains(&Omission::RecordingPrivacy));
    let entries = archive_entries(fs::read(result.path)?);
    assert!(entries.iter().all(|(name, _)| !name.starts_with("dongle/")));
    assert!(entries.iter().any(|(name, bytes)| {
        name == "README.txt"
            && String::from_utf8_lossy(bytes)
                .contains(Omission::RecordingPrivacy.message(Language::Ja))
    }));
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
            recordings: Vec::new(),
            attempts: Vec::new(),
            attempt_omissions: Default::default(),
        }
    };
    let mut expected = make();
    expected.omit_recording_for_size();
    let limit = zip_bytes(Language::Ja, &expected).unwrap().len();
    let mut bundle = make();
    let bytes = bundle_zip(Language::Ja, &mut bundle, limit).unwrap();
    assert!(bytes.len() <= limit);
    assert!(!bundle.includes_recording);
    assert!(bundle.omissions.contains(&Omission::RecordingSize));
    assert!(
        archive_entries(bytes)
            .iter()
            .all(|(name, _)| !name.starts_with("dongle/"))
    );
    assert_eq!(
        bundle_zip(Language::Ja, &mut bundle, 1).unwrap_err(),
        ReportError::TooLarge
    );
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
        create_report_with(Language::Ja, request(&directory.0), |_| false).unwrap_err(),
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
    let result = create_report_with(Language::Ja, request(&directory.0), |_| false).unwrap();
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
        let result = create_report_with(Language::Ja, request(&directory.0), |_| false).unwrap();
        assert!(result.omissions.contains(&Omission::LogsPrivacy));
        for (name, bytes) in archive_entries(fs::read(result.path)?) {
            assert!(!name.starts_with("logs/"));
            assert!(!String::from_utf8_lossy(&bytes).contains("SYNTHETIC-PRIVATE-IDENTIFIER"));
        }
    }
    Ok(())
}
