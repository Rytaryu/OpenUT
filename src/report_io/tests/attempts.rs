use super::*;
use crate::calib_attempt::{AfterEnd, AfterTrace, AttemptEnd, AttemptEvent, AttemptTrace};
use crate::calib_flow::CalibrationFlowConfig;
use openut_space::calib::TimedSample;
use openut_space::{Pose, Quat, Vec3};
use std::time::Duration;

fn name(start: i64, sequence: u64) -> String {
    format!("attempt-{start:020}-{sequence:020}.json")
}

fn trace(start: i64) -> AttemptTrace {
    let sample = TimedSample {
        at: Duration::from_millis(4_100),
        pose: Pose {
            position: Vec3::new(0.1, -0.2, 0.3),
            rotation: Quat::new(0.9, 0.1, -0.2, 0.3),
        },
    };
    AttemptTrace {
        started_at_unix_ms: start as u64,
        button_start: None,
        config: CalibrationFlowConfig::default(),
        elapsed: Duration::from_secs(4),
        events: Vec::new(),
        end: AttemptEnd::Completed,
        diagnostics: None,
        steamvr: None,
        dashboard: None,
        after: Some(AfterTrace {
            tracker: 0,
            controller: 0,
            end: AfterEnd::Shutdown,
            events: vec![
                AttemptEvent::Tracker { device: 0, sample },
                AttemptEvent::Controller { device: 0, sample },
                AttemptEvent::Tick {
                    at: Duration::from_millis(4_200),
                },
            ],
        }),
    }
}

fn write_attempt(directory: &Path, input: &AttemptTrace, sequence: u64) -> PathBuf {
    fs::create_dir_all(directory).unwrap();
    let path = directory.join(name(input.started_at_unix_ms as i64, sequence));
    fs::write(&path, crate::calib_attempt::to_bytes(input).unwrap()).unwrap();
    path
}

#[test]
fn zip_rebuilds_current_attempts_and_replay_reads_the_same_values_including_after() {
    let directory = TestDirectory::new().unwrap();
    let attempts = directory.0.join("calibration-attempts");
    let oldest = trace(NOW - 86_400_000);
    let newest = trace(NOW - 1);
    let first = write_attempt(&attempts, &oldest, 0);
    let second = write_attempt(&attempts, &newest, 0);
    let mut edited: serde_json::Value =
        serde_json::from_slice(&fs::read(&second).unwrap()).unwrap();
    edited["unrecognized"] = serde_json::json!({"pc_name":"SYNTHETIC-PRIVATE-PC-804","path":"C:/Users/synthetic-private-804/location"});
    fs::write(&second, serde_json::to_vec(&edited).unwrap()).unwrap();
    let original = fs::read(&second).unwrap();
    fs::write(
        attempts.join("calibration.json"),
        "SYNTHETIC-PRIVATE-CALIBRATION",
    )
    .unwrap();
    let result = create_report_with(request(&directory.0), |_| false).unwrap();
    let entries = archive_entries(fs::read(result.path).unwrap());
    let saved: Vec<_> = entries
        .iter()
        .filter(|(name, _)| name.starts_with("calibration-attempts/"))
        .collect();
    assert_eq!(saved.len(), 2);
    assert!(saved[0].0.ends_with(&name(NOW - 1, 0)));
    assert!(saved[1].0.ends_with(&name(NOW - 86_400_000, 0)));
    for ((_, bytes), expected) in saved.into_iter().zip([newest, oldest]) {
        let path = directory.0.join("replay.json");
        fs::write(&path, bytes).unwrap();
        assert_eq!(crate::calib_attempt::read(&path).unwrap(), expected);
        assert_eq!(*bytes, crate::calib_attempt::to_bytes(&expected).unwrap());
    }
    for (name, bytes) in entries {
        assert!(!name.contains("calibration.json"));
        let text = String::from_utf8(bytes).unwrap();
        for private in [
            "SYNTHETIC-PRIVATE-PC-804",
            "synthetic-private-804",
            "SYNTHETIC-PRIVATE-CALIBRATION",
        ] {
            assert!(!text.contains(private));
        }
    }
    assert_eq!(fs::read(&second).unwrap(), original);
    assert!(first.is_file());
}

#[test]
fn rejected_attempts_are_counted_without_exporting_private_names_or_parse_errors() {
    let directory = TestDirectory::new().unwrap();
    let attempts = directory.0.join("calibration-attempts");
    write_attempt(&attempts, &trace(NOW - 86_400_001), 0);
    write_attempt(&attempts, &trace(NOW + 1), 0);
    fs::write(attempts.join(".attempt-0-0.json.tmp"), b"partial").unwrap();
    fs::write(
        attempts.join("SYNTHETIC-PRIVATE-FILENAME-804.json"),
        b"private",
    )
    .unwrap();
    fs::write(
        attempts.join(name(NOW - 1, 0)),
        b"invalid SYNTHETIC-PRIVATE-CONTENT-804",
    )
    .unwrap();
    let old_version = write_attempt(&attempts, &trace(NOW - 2), 0);
    let mut value: serde_json::Value =
        serde_json::from_slice(&fs::read(&old_version).unwrap()).unwrap();
    value["version"] = serde_json::json!(2);
    fs::write(&old_version, value.to_string()).unwrap();
    let result = create_report_with(request(&directory.0), |_| false).unwrap();
    let entries = archive_entries(fs::read(result.path).unwrap());
    assert!(
        entries
            .iter()
            .all(|(name, _)| !name.starts_with("calibration-attempts/"))
    );
    let readme = &entries
        .iter()
        .find(|(name, _)| name == "README.txt")
        .unwrap()
        .1;
    let text = std::str::from_utf8(readme).unwrap();
    for line in [
        "calibration-attempts/ のファイルを2件除きました（名前が既定の形式でない）",
        "calibration-attempts/ のファイルを2件除きました（開始時刻が過去24時間の範囲外）",
        "calibration-attempts/ のファイルを1件除きました（読めない）",
        "calibration-attempts/ のファイルを1件除きました（記録のバージョンが3でない）",
    ] {
        assert!(text.contains(line), "missing {line}");
    }
    assert!(!text.contains("SYNTHETIC-PRIVATE"));
}

#[test]
fn missing_and_empty_attempt_directories_preserve_the_existing_report_contents() {
    let mut archives = Vec::new();
    for exists in [false, true] {
        let directory = TestDirectory::new().unwrap();
        if exists {
            fs::create_dir(directory.0.join("calibration-attempts")).unwrap();
        }
        let result = create_report_with(request(&directory.0), |_| false).unwrap();
        archives.push(archive_entries(fs::read(result.path).unwrap()));
    }
    assert_eq!(archives[0], archives[1]);
    assert_eq!(
        archives[0]
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["environment.txt", "README.txt"]
    );
}

#[test]
fn oversized_zip_removes_dongle_data_before_the_oldest_whole_attempt() {
    let make = || {
        let mut attempts = AttemptSelection::new(KnownValues::default(), NOW);
        for start in [NOW, NOW - 1] {
            attempts.include(&name(start, 0), &trace(start));
        }
        report::prepare_with_attempts(
            &Environment::default(),
            None,
            Vec::new(),
            vec![report::SessionRecording {
                session: "20261206-120000".to_owned(),
                recording: report::anonymized_recording(Cursor::new(completed_recording(NOW)))
                    .unwrap(),
            }],
            KnownValues::default(),
            NOW,
            attempts,
        )
        .unwrap()
    };
    let mut expected = make();
    expected.omit_recording_for_size();
    assert!(expected.omit_oldest_attempt_for_size());
    let limit = zip_bytes(&expected).unwrap().len();
    let mut bundle = make();
    let mut states = Vec::new();
    let bytes = bundle_zip_with(&mut bundle, limit, report::RECORD_BYTES, |bundle| {
        states.push((bundle.includes_recording, bundle.attempts.len()));
        zip_bytes(bundle)
    })
    .unwrap();
    assert!(bytes.len() <= limit);
    assert_eq!(
        states,
        [(true, 2), (true, 2), (true, 2), (false, 2), (false, 1)]
    );
    assert!(bundle.attempts[0].name.ends_with(&name(NOW, 0)));
    assert_eq!(bundle.attempt_omissions[&AttemptOmission::Size], 1);
    let entries = archive_entries(bytes);
    assert!(entries.iter().all(|(name, _)| !name.starts_with("dongle/")));
    assert_eq!(
        entries
            .iter()
            .filter(|(name, _)| name.starts_with("calibration-attempts/"))
            .count(),
        1
    );
    let readme = entries
        .iter()
        .find(|(name, _)| name == "README.txt")
        .unwrap();
    assert!(
        std::str::from_utf8(&readme.1)
            .unwrap()
            .contains("calibration-attempts/ のファイルを1件除きました（大きさの上限）")
    );
}

#[test]
fn a_private_inventory_failure_also_omits_attempts_without_exporting_the_private_table() {
    let directory = TestDirectory::new().unwrap();
    write_attempt(&directory.0.join("calibration-attempts"), &trace(NOW), 0);
    fs::write(
        directory.0.join("tracker-names.json"),
        "SYNTHETIC-PRIVATE-INVALID-TABLE",
    )
    .unwrap();
    let result = create_report_with(request(&directory.0), |_| false).unwrap();
    let entries = archive_entries(fs::read(result.path).unwrap());
    assert!(
        entries
            .iter()
            .all(|(name, _)| !name.starts_with("calibration-attempts/"))
    );
    let readme = entries
        .iter()
        .find(|(name, _)| name == "README.txt")
        .unwrap();
    assert!(
        std::str::from_utf8(&readme.1)
            .unwrap()
            .contains("calibration-attempts/ のファイルを1件除きました（個人情報の検査に失敗）")
    );
}
