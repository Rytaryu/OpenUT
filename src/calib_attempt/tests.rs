use crate::paths::TestDirectory;
use crate::steamvr::client::fake_pose_diagnostics;

use super::*;

mod original_io;

#[test]
fn report_read_rebuilds_only_current_typed_fields_and_preserves_after_values() {
    let directory = TestDirectory::new().unwrap();
    let mut input = trace(100, Duration::from_secs(4));
    input.end = AttemptEnd::Completed;
    input.after = Some(AfterTrace {
        tracker: 1,
        controller: 2,
        end: AfterEnd::Shutdown,
        events: vec![AttemptEvent::Tracker {
            device: 1,
            sample: TimedSample {
                at: Duration::from_millis(4_030),
                pose: Pose {
                    position: Vec3::new(-0.0, 0.100_000_000_000_000_02, 0.3),
                    rotation: Quat::new(0.9, 0.1, 0.2, 0.3),
                },
            },
        }],
    });
    write(&directory.0, &input).unwrap();
    let path = attempt_files(&directory.0).unwrap().remove(0).1;
    let canonical = to_bytes(&input).unwrap();
    assert_eq!(fs::read(&path).unwrap(), canonical);
    let mut edited: serde_json::Value = serde_json::from_slice(&canonical).unwrap();
    edited["private_unknown_field"] = serde_json::json!("SYNTHETIC-PRIVATE-804");
    fs::write(&path, serde_json::to_vec(&edited).unwrap()).unwrap();
    let read = read_current(&path).unwrap();
    assert_eq!(read, input);
    assert_eq!(to_bytes(&read).unwrap(), canonical);
    assert!(
        !String::from_utf8(to_bytes(&read).unwrap())
            .unwrap()
            .contains("SYNTHETIC-PRIVATE-804")
    );
    for version in [1, 2, 4] {
        edited["version"] = serde_json::json!(version);
        fs::write(&path, serde_json::to_vec(&edited).unwrap()).unwrap();
        assert_eq!(
            read_current(&path).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }
}

#[test]
fn report_read_is_bounded_and_rebuilding_rejects_nonfinite_values() {
    let directory = TestDirectory::new().unwrap();
    let path = directory.0.join("oversized.json");
    let file = File::create(&path).unwrap();
    file.set_len(MAX_FILE_BYTES as u64 + 1).unwrap();
    assert_eq!(
        read_current(&path).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    let mut input = trace(100, Duration::ZERO);
    input.config.fit.max_position_rms_m = f64::INFINITY;
    assert_eq!(
        to_bytes(&input).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
}

thread_local! {
    static BEFORE_RETENTION_REMOVE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        std::cell::RefCell::new(None);
}

pub(super) fn before_retention_remove() {
    if let Some(hook) = BEFORE_RETENTION_REMOVE.with_borrow_mut(Option::take) {
        hook();
    }
}

fn trace(start_ms: u64, elapsed: Duration) -> AttemptTrace {
    AttemptTrace {
        started_at_unix_ms: start_ms,
        button_start: None,
        config: CalibrationFlowConfig::default(),
        elapsed,
        events: Vec::new(),
        end: AttemptEnd::Cancelled,
        diagnostics: None,
        steamvr: None,
        dashboard: None,
        after: None,
    }
}

#[test]
fn a_poisoned_write_lock_returns_an_error_without_panicking() {
    let lock = Mutex::new(());
    let poisoned = std::panic::catch_unwind(|| {
        let _guard = lock.lock().unwrap();
        panic!("synthetic write lock poison");
    });
    assert!(poisoned.is_err());
    let failure = lock_write(&lock).unwrap_err();
    assert_eq!(failure.operation(), "write_lock");
    assert_eq!(failure.kind(), io::ErrorKind::Other);
    assert_eq!(failure.raw_os_error(), None);
    assert_eq!(failure.into_io_error().kind(), io::ErrorKind::Other);
}

#[test]
fn write_failure_preserves_the_original_os_error() {
    let source = io::Error::from_raw_os_error(5);
    let kind = source.kind();
    let message = source.to_string();
    let failure = WriteFailure::new("retention_remove", source);
    assert_eq!(failure.operation(), "retention_remove");
    assert_eq!(failure.kind(), kind);
    assert_eq!(failure.raw_os_error(), Some(5));
    assert!(failure.to_string().contains("retention_remove"));
    assert!(format!("{failure:?}").contains("os=Some(5)"));

    let source = failure.into_io_error();
    assert_eq!(source.kind(), kind);
    assert_eq!(source.raw_os_error(), Some(5));
    assert_eq!(source.to_string(), message);
}

#[test]
fn write_failure_diagnostics_hide_private_messages_without_ignoring_permission_errors() {
    let private_message = "synthetic-private-message private/location/trace.json";
    let failure = WriteFailure::new(
        "reserve_temporary",
        io::Error::new(io::ErrorKind::PermissionDenied, private_message),
    );
    // The runtime logs this Display value; Debug also appears in failed test output.
    for diagnostic in [
        format!("キャリブレーションの試行を保存できません（{failure}）。"),
        format!("{failure:?}"),
    ] {
        assert!(diagnostic.contains("reserve_temporary"));
        assert!(diagnostic.contains(&io::ErrorKind::PermissionDenied.to_string()));
        assert!(!diagnostic.contains("synthetic-private-message"));
        assert!(!diagnostic.contains("private/location"));
    }
    let source = failure.into_io_error();
    assert_eq!(source.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(source.to_string(), private_message);
}

#[test]
fn detailed_write_identifies_directory_creation_and_public_write_keeps_its_io_error() {
    let directory = TestDirectory::new().unwrap();
    let blocked = directory.0.join("not-a-directory");
    fs::write(&blocked, b"unrelated").unwrap();
    let original = fs::create_dir_all(&blocked).unwrap_err();
    let failure = write_detailed(&blocked, &trace(100, Duration::ZERO)).unwrap_err();
    assert_eq!(failure.operation(), "create_directory");
    assert_eq!(failure.kind(), original.kind());
    assert_eq!(failure.raw_os_error(), original.raw_os_error());
    let public_error: io::Error = write(&blocked, &trace(100, Duration::ZERO)).unwrap_err();
    assert_eq!(public_error.kind(), original.kind());
    assert_eq!(public_error.raw_os_error(), original.raw_os_error());
    assert_eq!(public_error.to_string(), original.to_string());
    assert_eq!(fs::read(blocked).unwrap(), b"unrelated");
}

#[test]
fn preserves_original_sample_order_and_float_bits_without_identity_fields() {
    let directory = TestDirectory::new().unwrap();
    let mut input = trace(100, Duration::from_secs(20));
    input.config.fit.max_position_rms_m = 0.009_999_999_999_999_998;
    input.end = AttemptEnd::Failed(CalibrationFailure::Uncorrelated);
    let pose = Pose {
        position: Vec3::new(0.100_000_000_000_000_02, -0.0, f64::MIN_POSITIVE),
        rotation: Quat::new(2.0, 0.857_959_243_745_689_8, 0.0, 0.25),
    };
    input.events = vec![
        AttemptEvent::Tracker {
            device: 1,
            sample: TimedSample {
                at: Duration::from_nanos(9_999_999),
                pose,
            },
        },
        AttemptEvent::Tick {
            at: Duration::from_nanos(10_001_001),
        },
        AttemptEvent::Controller {
            device: 4,
            sample: TimedSample {
                at: Duration::from_nanos(9_999_990),
                pose,
            },
        },
    ];
    write(&directory.0, &input).unwrap();
    let files = attempt_files(&directory.0).unwrap();
    assert_eq!(files.len(), 1);
    let path = &files[0].1;
    let decoded = read(path).unwrap();
    assert_eq!(decoded, input);
    let AttemptEvent::Tracker { sample, .. } = decoded.events[0] else {
        panic!("tracker sample must remain first");
    };
    assert_eq!(sample.pose.position.y.to_bits(), (-0.0_f64).to_bits());
    let json = fs::read_to_string(path).unwrap();
    for key in ["fingerprint", "serial", "address", "pc_name", "path"] {
        assert!(!json.contains(key));
    }
    let data: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(data["version"], VERSION);
    assert_eq!(data["events"][0]["device"], 1);
    assert_eq!(data["events"][1]["kind"], "tick");
    assert_eq!(data["events"][2]["device"], 4);
}

#[test]
fn migrates_only_tracker_rotations_from_version_two() {
    let directory = TestDirectory::new().unwrap();
    let position = Vec3::new(1.0, 2.0, 3.0);
    let rotation = Quat::new(0.1, 0.2, 0.3, 0.4);
    let tracker = TimedSample {
        at: Duration::from_millis(10),
        pose: Pose { position, rotation },
    };
    let controller = TimedSample {
        at: Duration::from_millis(20),
        pose: Pose { position, rotation },
    };
    let mut input = trace(100, Duration::from_secs(1));
    input.events = vec![
        AttemptEvent::Tracker {
            device: 3,
            sample: tracker,
        },
        AttemptEvent::Tick {
            at: Duration::from_millis(15),
        },
        AttemptEvent::Controller {
            device: 4,
            sample: controller,
        },
    ];
    write(&directory.0, &input).unwrap();
    let path = &attempt_files(&directory.0).unwrap()[0].1;
    let mut saved: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    saved["version"] = serde_json::json!(2);
    fs::write(path, serde_json::to_vec(&saved).unwrap()).unwrap();

    let decoded = read(path).unwrap();
    assert_eq!(decoded.events.len(), 3);
    assert!(matches!(
        decoded.events[0],
        AttemptEvent::Tracker { device: 3, sample }
            if sample.at == tracker.at
                && sample.pose.position == tracker.pose.position
                && sample.pose.rotation == Quat::new(0.2, 0.1, 0.4, 0.3)
    ));
    assert_eq!(
        decoded.events[1],
        AttemptEvent::Tick {
            at: Duration::from_millis(15)
        }
    );
    assert_eq!(
        decoded.events[2],
        AttemptEvent::Controller {
            device: 4,
            sample: controller
        }
    );
}

#[test]
fn retains_the_latest_twenty_by_start_and_keeps_unrelated_files() {
    let directory = TestDirectory::new().unwrap();
    let other = directory.0.join("keep.json");
    fs::write(&other, b"other data").unwrap();
    let attempt_like_directory = directory
        .0
        .join("attempt-00000000000000000000-00000000000000000000.json");
    fs::create_dir(&attempt_like_directory).unwrap();
    for start_ms in (1..=22).rev() {
        write(&directory.0, &trace(start_ms, Duration::ZERO)).unwrap();
    }
    let mut actual: Vec<_> = attempt_files(&directory.0)
        .unwrap()
        .into_iter()
        .map(|((time, _), _)| time)
        .collect();
    actual.sort_unstable();
    assert_eq!(actual, (3..=22).collect::<Vec<_>>());
    assert_eq!(fs::read(other).unwrap(), b"other data");
    assert!(attempt_like_directory.is_dir());
}

#[test]
fn simultaneous_writes_with_the_same_start_time_keep_separate_traces() {
    let directory = TestDirectory::new().unwrap();
    let path = &directory.0;
    let start = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        for millis in [1, 2, 3, 4] {
            let start = &start;
            scope.spawn(move || {
                start.wait();
                write_detailed(path, &trace(100, Duration::from_millis(millis))).unwrap();
            });
        }
    });
    let mut traces: Vec<_> = attempt_files(path)
        .unwrap()
        .into_iter()
        .map(|(_, path)| read(&path).unwrap().elapsed.as_millis())
        .collect();
    traces.sort_unstable();
    assert_eq!(traces, [1, 2, 3, 4]);
    assert_eq!(fs::read_dir(path).unwrap().count(), traces.len());
}

#[test]
fn a_name_committed_after_the_initial_scan_is_not_overwritten() {
    let directory = TestDirectory::new().unwrap();
    let original = trace(100, Duration::from_millis(1));
    write(&directory.0, &original).unwrap();
    let committed = attempt_files(&directory.0).unwrap().pop().unwrap().1;
    let bytes = fs::read(&committed).unwrap();

    // A writer may already have selected zero when another writer commits it.
    let (destination, temporary, file) = reserve_file_from_sequence(&directory.0, 100, 0).unwrap();
    assert_eq!(
        attempt_order(destination.file_name().unwrap().to_str().unwrap()),
        Some((100, 1))
    );
    drop(file);
    fs::remove_file(temporary).unwrap();
    assert_eq!(fs::read(&committed).unwrap(), bytes);
    assert_eq!(read(&committed).unwrap(), original);
}

#[test]
fn concurrent_writes_keep_the_latest_twenty_and_unrelated_files() {
    concurrent_retention_cohort();
}

#[test]
fn a_save_holds_the_write_lock_until_retention_finishes() {
    let directory = TestDirectory::new().unwrap();
    let path = &directory.0;
    let unrelated = path.join("keep.json");
    fs::write(&unrelated, b"other data").unwrap();
    for start_ms in 1..=20 {
        write(path, &trace(start_ms, Duration::ZERO)).unwrap();
    }

    std::thread::scope(|scope| {
        let (pruning, at_prune) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let first = scope.spawn(move || {
            BEFORE_RETENTION_REMOVE.with_borrow_mut(|hook| {
                *hook = Some(Box::new(move || {
                    // This is the real delete boundary, after rename and pruning's snapshot.
                    assert!(matches!(
                        WRITE_LOCK.try_lock(),
                        Err(std::sync::TryLockError::WouldBlock)
                    ));
                    pruning.send(()).unwrap();
                    let _ = released.recv();
                }));
            });
            write_detailed(path, &trace(100, Duration::from_millis(1))).unwrap();
        });
        at_prune.recv().unwrap();
        let (contending, contended) = std::sync::mpsc::channel();
        let second = scope.spawn(move || {
            assert!(matches!(
                WRITE_LOCK.try_lock(),
                Err(std::sync::TryLockError::WouldBlock)
            ));
            contending.send(()).unwrap();
            write_detailed(path, &trace(100, Duration::from_millis(2))).unwrap();
        });
        contended.recv().unwrap();
        // The first committed trace is visible, but its old deletion target still exists.
        let before_delete = attempt_files(path);
        release.send(()).unwrap();
        first.join().unwrap();
        second.join().unwrap();
        let before_delete = before_delete.unwrap();
        assert_eq!(before_delete.len(), 21);
        assert!(before_delete.iter().any(|(order, _)| *order == (1, 0)));
        assert!(before_delete.iter().any(|(order, _)| *order == (100, 0)));
        assert!(!before_delete.iter().any(|(order, _)| *order == (100, 1)));
    });

    let mut actual: Vec<_> = attempt_files(path)
        .unwrap()
        .into_iter()
        .map(|(_, path)| {
            let saved = read(&path).unwrap();
            (saved.started_at_unix_ms, saved.elapsed.as_millis())
        })
        .collect();
    actual.sort_unstable();
    let mut expected: Vec<_> = (3..=20).map(|start_ms| (start_ms, 0)).collect();
    expected.extend([(100, 1), (100, 2)]);
    assert_eq!(actual, expected);
    assert_eq!(fs::read(unrelated).unwrap(), b"other data");
    assert_eq!(fs::read_dir(path).unwrap().count(), 21);
}

#[test]
fn sixty_four_concurrent_retention_cohorts() {
    // Each cohort uses a fresh directory; failure ends this fixed observation run.
    for _ in 0..64 {
        concurrent_retention_cohort();
    }
}

fn concurrent_retention_cohort() {
    let directory = TestDirectory::new().unwrap();
    let unrelated = directory.0.join("keep.json");
    fs::write(&unrelated, b"other data").unwrap();
    for start_ms in 1..=19 {
        write(&directory.0, &trace(start_ms, Duration::ZERO)).unwrap();
    }
    let start = std::sync::Barrier::new(4);
    let path = &directory.0;
    std::thread::scope(|scope| {
        for millis in [1, 2, 3, 4] {
            let start = &start;
            scope.spawn(move || {
                start.wait();
                write_detailed(path, &trace(100, Duration::from_millis(millis))).unwrap();
            });
        }
    });
    let traces: Vec<_> = attempt_files(path)
        .unwrap()
        .into_iter()
        .map(|(_, path)| read(&path).unwrap())
        .collect();
    assert_eq!(traces.len(), 20);
    let mut old: Vec<_> = traces
        .iter()
        .filter(|trace| trace.started_at_unix_ms != 100)
        .map(|trace| trace.started_at_unix_ms)
        .collect();
    old.sort_unstable();
    assert_eq!(old, (4..=19).collect::<Vec<_>>());
    let mut new: Vec<_> = traces
        .iter()
        .filter(|trace| trace.started_at_unix_ms == 100)
        .map(|trace| trace.elapsed.as_millis())
        .collect();
    new.sort_unstable();
    assert_eq!(new, [1, 2, 3, 4]);
    assert_eq!(fs::read(unrelated).unwrap(), b"other data");
    assert_eq!(fs::read_dir(path).unwrap().count(), 21);
}

#[cfg(windows)]
fn delete_pending_file(path: &Path) -> File {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
    let delete_on_close = OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(path)
        .unwrap();
    // A separate open creates another file object; try_clone would share one.
    let file = File::open(path).unwrap();
    drop(delete_on_close);
    // Closing the delete-on-close object marks deletion while this one survives.
    // Avoid remove_file: Windows may unlink its name immediately with POSIX deletion.
    let error = match OpenOptions::new().write(true).create_new(true).open(path) {
        Err(error) => error,
        Ok(_) => panic!("the delete-on-close fixture must keep the name reserved"),
    };
    assert_eq!(error.raw_os_error(), Some(5));
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    file
}

#[cfg(windows)]
#[test]
fn delete_pending_temporary_name_is_skipped_only_for_an_occupied_final_name() {
    let directory = TestDirectory::new().unwrap();
    let original = trace(100, Duration::from_millis(1));
    write(&directory.0, &original).unwrap();
    let committed = attempt_files(&directory.0).unwrap().pop().unwrap().1;
    let temporary = directory
        .0
        .join(".attempt-00000000000000000100-00000000000000000000.json.tmp");
    let pending = delete_pending_file(&temporary);

    let (destination, temporary, file) = reserve_file_from_sequence(&directory.0, 100, 0).unwrap();
    assert_eq!(
        attempt_order(destination.file_name().unwrap().to_str().unwrap()),
        Some((100, 1))
    );
    drop(file);
    fs::remove_file(temporary).unwrap();
    assert_eq!(read(&committed).unwrap(), original);
    drop(pending);
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1);
}

#[cfg(windows)]
#[test]
fn delete_pending_temporary_without_a_committed_name_returns_access_denied() {
    let directory = TestDirectory::new().unwrap();
    let temporary = directory
        .0
        .join(".attempt-00000000000000000100-00000000000000000000.json.tmp");
    let pending = delete_pending_file(&temporary);
    let error = match reserve_file_from_sequence(&directory.0, 100, 0) {
        Err(error) => error,
        Ok(_) => panic!("an uncommitted name must preserve the reservation error"),
    };
    assert_eq!(error.raw_os_error(), Some(5));
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(attempt_files(&directory.0).unwrap().is_empty());
    drop(pending);
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 0);
}

#[test]
fn unconfirmed_collisions_preserve_the_reservation_error() {
    for metadata_error in [io::ErrorKind::NotFound, io::ErrorKind::PermissionDenied] {
        let error = check_occupied_name(
            io::Error::new(io::ErrorKind::PermissionDenied, "reservation denied"),
            Err(metadata_error.into()),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(error.to_string(), "reservation denied");
    }
    let directory = TestDirectory::new().unwrap();
    let error = check_occupied_name(
        io::Error::new(io::ErrorKind::WriteZero, "reservation failed"),
        fs::symlink_metadata(&directory.0),
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WriteZero);
    assert_eq!(error.to_string(), "reservation failed");
}

#[test]
fn retry_counts_round_trip_and_older_diagnostics_default_to_zero() {
    let directory = TestDirectory::new().unwrap();
    let mut input = trace(21, Duration::from_secs(2));
    input.diagnostics = Some(AttemptDiagnostics {
        save_retries: 4,
        ..Default::default()
    });
    write(&directory.0, &input).unwrap();
    let path = attempt_files(&directory.0).unwrap().pop().unwrap().1;
    assert_eq!(read(&path).unwrap().diagnostics.unwrap().save_retries, 4);
    let mut json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    json["diagnostics"]
        .as_object_mut()
        .unwrap()
        .remove("save_retries");
    fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
    assert_eq!(read(&path).unwrap().diagnostics.unwrap().save_retries, 0);
}

#[test]
fn invalid_and_unrecognized_files_are_rejected() {
    let directory = TestDirectory::new().unwrap();
    let path = directory.0.join("bad.json");
    for input in [b"{".as_slice(), b"{\"version\":99}"] {
        fs::write(&path, input).unwrap();
        assert_eq!(read(&path).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
    let mut input = trace(10, Duration::ZERO);
    input.config.fit.min_correlation = f64::NAN;
    assert_eq!(
        write(&directory.0, &input).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    input.config.fit.min_correlation = 0.8;
    input.diagnostics = Some(AttemptDiagnostics {
        figure_eight_fraction: f64::INFINITY,
        ..AttemptDiagnostics::default()
    });
    assert_eq!(
        write(&directory.0, &input).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    assert!(attempt_files(&directory.0).unwrap().is_empty());
}

#[test]
fn replays_version_one_traces_and_ignores_unknown_record_kinds() {
    let directory = TestDirectory::new().unwrap();
    let path = directory.0.join("version-one.json");
    let saved = serde_json::json!({
        "version": 1,
        "started_at_unix_ms": 10,
        "config": {
            "sample_hz": 30,
            "timeout": { "secs": 20, "nanos": 0 },
            "max_offset_ms": 150,
            "offset_step_ms": 5,
            "min_correlation": 0.82,
            "max_sample_gap": { "secs": 0, "nanos": 50000000 },
            "min_motion_rad": 0.523,
            "min_axis_separation_rad": 0.785,
            "min_pair_rotation_rad": 0.262,
            "min_pivot_ratio": 0.000001,
            "max_position_rms_m": 0.02,
            "max_orientation_spread_rad": 0.05,
            "max_vertical_axis_error": 0.1,
            "min_axis_residual_ratio": 1.5,
            "min_scale": 0.9,
            "max_scale": 1.1,
            "fix_scale": false
        },
        "elapsed": { "secs": 1, "nanos": 0 },
        "events": [
            {"kind": "future_diagnostic", "value": 7},
            {"kind": "tracker", "device": 3, "at": {"secs": 0, "nanos": 50000000},
                "position_m": [0.0, 2.0, 3.0], "rotation_wxyz": [0.0, 0.0, 0.0, 1.0]},
            {"kind": "controller", "device": 4, "at": {"secs": 0, "nanos": 100000000},
                "position_m": [1.0, 0.0, 0.0], "rotation_wxyz": [0.1, 0.2, 0.3, 0.4]},
            {"kind": "tick", "at": {"secs": 1, "nanos": 0}}
        ],
        "end": "cancelled"
    });
    fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();

    let decoded = read(&path).unwrap();
    assert_eq!(decoded.started_at_unix_ms, 10);
    assert_eq!(decoded.config.fit.min_correlation, 0.82);
    assert_eq!(decoded.config.fit.count, CountConfig::default());
    assert_eq!(decoded.events.len(), 3);
    assert!(matches!(
        decoded.events[0],
        AttemptEvent::Tracker { device: 3, sample }
            if sample.at == Duration::from_millis(50)
                && sample.pose.position == Vec3::new(0.0, 2.0, 3.0)
                && sample.pose.rotation == Quat::new(0.0, 0.0, 1.0, 0.0)
    ));
    assert!(matches!(
        decoded.events[1],
        AttemptEvent::Controller { device: 4, sample }
            if sample.at == Duration::from_millis(100)
                && sample.pose.position == Vec3::new(1.0, 0.0, 0.0)
                && sample.pose.rotation == Quat::new(0.1, 0.2, 0.3, 0.4)
    ));
    assert_eq!(decoded.end, AttemptEnd::Cancelled);
    assert!(decoded.diagnostics.is_none());

    let replayed = crate::calib_flow::replay_attempt(&decoded, decoded.config.clone()).unwrap();
    assert!(matches!(
        replayed.trace.events[0],
        AttemptEvent::Tracker { device: 0, sample }
            if sample.at == Duration::from_millis(50)
                && sample.pose.position == Vec3::new(0.0, 2.0, 3.0)
                && sample.pose.rotation == Quat::new(0.0, 0.0, 1.0, 0.0)
    ));
    assert!(matches!(
        replayed.trace.events[1],
        AttemptEvent::Controller { device: 0, sample }
            if sample.at == Duration::from_millis(100)
    ));
    assert_eq!(replayed.trace.events[2], decoded.events[2]);
    assert_eq!(replayed.trace.end, decoded.end);
    assert!(replayed.trace.diagnostics.is_some());

    let mut old_save_failure = saved;
    old_save_failure["end"] = serde_json::json!({"failed": "save_failed"});
    fs::write(&path, serde_json::to_vec(&old_save_failure).unwrap()).unwrap();
    assert_eq!(
        read(&path).unwrap().end,
        AttemptEnd::Failed(CalibrationFailure::SaveFailed)
    );
}

#[test]
fn saves_and_reports_steamvr_rejections_without_identifiers() {
    let directory = TestDirectory::new().unwrap();
    let mut input = trace(10, Duration::from_secs(1));
    let mut diagnostics = fake_pose_diagnostics();
    diagnostics.time_dropped = 1;
    input.steamvr = Some(diagnostics);
    write(&directory.0, &input).unwrap();
    let path = &attempt_files(&directory.0).unwrap()[0].1;
    let json = fs::read_to_string(path).unwrap();
    for field in [
        "fingerprint",
        "serial",
        "address",
        "pc_name",
        "path",
        "\"device\"",
    ] {
        assert!(!json.contains(field), "{field}");
    }
    let raw: serde_json::Value = serde_json::from_str(&json).unwrap();
    let rejections = &raw["steamvr"]["rejected_controllers"];
    let rejection = &rejections[0];
    assert_eq!(rejection["at_ms"], 1000);
    assert_eq!(rejection["reason"], "invalid_matrix");
    assert_eq!(rejection["valid"], true);
    assert_eq!(rejection["tracking_result"], 200);
    assert_eq!(
        rejection["matrix"][0],
        serde_json::json!(["NaN", "Infinity", "-Infinity", 0.0])
    );
    assert_eq!(rejections[1]["reason"], "invalid_tracking");
    assert_eq!(rejections[1]["valid"], false);
    assert_eq!(rejections[2]["tracking_result"], 201);

    let decoded = read(path).unwrap();
    assert_eq!(decoded, input);
    let replayed = crate::calib_flow::replay_attempt(&decoded, decoded.config.clone()).unwrap();
    let mut output = Vec::new();
    crate::calib_attempt_report::write_report(&mut output, &replayed).unwrap();
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains("HMD 2 台　コントローラー 4 台　その他 1 台"));
    assert!(output.contains("未接続 2　行列が無効 2　対象外のクラス 2"));
    assert!(output.contains("{200: 2, 201: 2}"));
    assert!(output.contains("キュー送信失敗 2　接続の世代違い 2　試行の時間外 1"));
}

#[test]
fn dashboard_aggregates_round_trip_replay_and_accept_older_traces_without_them() {
    let directory = TestDirectory::new().unwrap();
    let mut input = trace(321, Duration::from_secs(2));
    input.button_start = Some(ButtonStart {
        tracker: 0,
        pressed_at: Duration::from_millis(42_000),
        released_at: Duration::from_millis(42_100),
    });
    input.dashboard = Some(DashboardDiagnostics {
        draws: 23,
        uploads: 22,
        texture_uploads: 20,
        raw_uploads: 2,
        upload_median_ms: 5.125,
        upload_max_ms: 9.5,
        draw_median_ms: 2.25,
        draw_max_ms: 4.5,
        lowered: true,
    });
    write(&directory.0, &input).unwrap();
    let path = &attempt_files(&directory.0).unwrap()[0].1;
    let decoded = read(path).unwrap();
    assert_eq!(decoded, input);
    let replayed = crate::calib_flow::replay_attempt(&decoded, decoded.config.clone()).unwrap();
    assert_eq!(replayed.trace.button_start, input.button_start);
    assert_eq!(replayed.trace.dashboard, input.dashboard);
    let mut report = Vec::new();
    crate::calib_attempt_report::write_summary(&mut report, &replayed).unwrap();
    let report = String::from_utf8(report).unwrap();
    assert!(report.contains("描画 23 回（中央値 2.250 ms、最大 4.500 ms）"));
    assert!(report.contains("受け渡し 22 回（中央値 5.125 ms、最大 9.500 ms）"));
    assert!(report.contains("Texture 20 回、Raw 2 回"));
    assert!(report.contains("間隔の引き下げ 1"));
    let mut saved: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    // Traces written before path counts were added still load, without claiming a path.
    let dashboard = saved["dashboard"].as_object_mut().unwrap();
    dashboard.remove("texture_uploads");
    dashboard.remove("raw_uploads");
    fs::write(path, serde_json::to_vec(&saved).unwrap()).unwrap();
    let legacy = read(path).unwrap();
    let legacy_stats = legacy.dashboard.as_ref().unwrap();
    assert_eq!(legacy_stats.texture_uploads, 0);
    assert_eq!(legacy_stats.raw_uploads, 0);
    let mut report = Vec::new();
    crate::calib_attempt_report::write_dashboard_summary(&mut report, legacy_stats).unwrap();
    let report = String::from_utf8(report).unwrap();
    assert!(report.contains("渡し方未記録"));
    assert!(!report.contains("テクスチャー"));
    saved.as_object_mut().unwrap().remove("dashboard");
    fs::write(path, serde_json::to_vec(&saved).unwrap()).unwrap();
    assert!(read(path).unwrap().dashboard.is_none());
}

#[test]
fn dashboard_aggregates_reject_negative_and_nonfinite_timings() {
    for value in [-1.0, f64::NAN, f64::INFINITY] {
        let directory = TestDirectory::new().unwrap();
        let mut input = trace(322, Duration::ZERO);
        input.dashboard = Some(DashboardDiagnostics {
            upload_median_ms: value,
            ..Default::default()
        });
        assert_eq!(
            write(&directory.0, &input).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(attempt_files(&directory.0).unwrap().is_empty());
    }
    let directory = TestDirectory::new().unwrap();
    let mut input = trace(323, Duration::ZERO);
    input.dashboard = Some(DashboardDiagnostics::default());
    write(&directory.0, &input).unwrap();
    let path = &attempt_files(&directory.0).unwrap()[0].1;
    let mut saved: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    saved["dashboard"]["draw_max_ms"] = serde_json::json!(-1.0);
    fs::write(path, serde_json::to_vec(&saved).unwrap()).unwrap();
    assert_eq!(read(path).unwrap_err().kind(), io::ErrorKind::InvalidData);
}

#[test]
fn scale_precision_evidence_roundtrips_and_older_traces_default_only_missing_settings() {
    let directory = TestDirectory::new().unwrap();
    let mut input = trace(324, Duration::from_secs(2));
    input.config.fit.scale_se_max = 0.0123;
    input.config.fit.scale_jackknife_blocks = 8;
    input.diagnostics = Some(AttemptDiagnostics {
        fit: Some(FigureEightDiagnostics {
            scale_mode: Some(ScaleMode::FixedImprecise),
            scale_se: Some(0.046),
            estimated_scale: Some(0.94),
            ..Default::default()
        }),
        ..Default::default()
    });
    write(&directory.0, &input).unwrap();
    let path = attempt_files(&directory.0).unwrap().pop().unwrap().1;
    let (decoded, defaults) = read_with_refinement_defaults(&path).unwrap();
    assert!(!defaults);
    assert_eq!(decoded, input);
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["version"], 3);
    assert_eq!(saved["diagnostics"]["fit"]["scale_mode"], "fixed_imprecise");
    assert_eq!(saved["diagnostics"]["fit"]["scale_se"], 0.046);
    assert_eq!(saved["diagnostics"]["fit"]["estimated_scale"], 0.94);

    for removed in [
        vec!["scale_se_max"],
        vec!["scale_jackknife_blocks"],
        vec!["scale_se_max", "scale_jackknife_blocks"],
    ] {
        let mut old = saved.clone();
        for field in &removed {
            old["config"]["fit"].as_object_mut().unwrap().remove(*field);
        }
        let fit = old["diagnostics"]["fit"].as_object_mut().unwrap();
        fit.insert("scale_mode".into(), serde_json::json!("estimated"));
        fit.remove("scale_se");
        fit.remove("estimated_scale");
        let bytes = serde_json::to_vec(&old).unwrap();
        fs::write(&path, &bytes).unwrap();
        let (legacy, defaults) = read_with_refinement_defaults(&path).unwrap();
        assert!(defaults);
        assert_eq!(
            legacy.config.fit.scale_se_max,
            if removed.contains(&"scale_se_max") {
                0.015
            } else {
                0.0123
            }
        );
        assert_eq!(
            legacy.config.fit.scale_jackknife_blocks,
            if removed.contains(&"scale_jackknife_blocks") {
                6
            } else {
                8
            }
        );
        let fit = legacy.diagnostics.unwrap().fit.unwrap();
        assert_eq!(fit.scale_mode, Some(ScaleMode::Estimated));
        assert_eq!(fit.scale_se, None);
        assert_eq!(fit.estimated_scale, None);
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn nonfinite_scale_precision_evidence_is_rejected_without_writing_a_partial_attempt() {
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for field in [
            "scale_se",
            "estimated_scale",
            "scale_se_max",
            "scale_se_hac",
            "scale_se_used",
            "scale_weight",
            "scale_post_sd",
            "tilt_deg",
            "tilt_up_x",
            "tilt_up_z",
            "tilt_orientation_spread_rad",
            "scale_tilt_removed",
            "scale_prior_sd",
            "scale_se_inflation",
            "scale_se_floor",
        ] {
            let directory = TestDirectory::new().unwrap();
            let mut input = trace(325, Duration::ZERO);
            let mut fit = FigureEightDiagnostics {
                scale_mode: Some(ScaleMode::FixedImprecise),
                scale_se: Some(0.046),
                estimated_scale: Some(0.94),
                ..Default::default()
            };
            match field {
                "scale_se" => fit.scale_se = Some(value),
                "estimated_scale" => fit.estimated_scale = Some(value),
                "scale_se_max" => input.config.fit.scale_se_max = value,
                "scale_se_hac" => fit.scale_se_hac = Some(value),
                "scale_se_used" => fit.scale_se_used = Some(value),
                "scale_weight" => fit.scale_weight = Some(value),
                "scale_post_sd" => fit.scale_post_sd = Some(value),
                "tilt_deg" => fit.tilt_deg = Some(value),
                "tilt_up_x" => fit.tilt_up_x = Some(value),
                "tilt_up_z" => fit.tilt_up_z = Some(value),
                "tilt_orientation_spread_rad" => fit.tilt_orientation_spread_rad = Some(value),
                "scale_tilt_removed" => fit.scale_tilt_removed = Some(value),
                "scale_prior_sd" => input.config.fit.scale_prior_sd = value,
                "scale_se_inflation" => input.config.fit.scale_se_inflation = value,
                "scale_se_floor" => input.config.fit.scale_se_floor = value,
                _ => unreachable!(),
            }
            input.diagnostics = Some(AttemptDiagnostics {
                fit: Some(fit),
                ..Default::default()
            });
            assert_eq!(
                write(&directory.0, &input).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
            assert!(attempt_files(&directory.0).unwrap().is_empty());
            assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 0);
        }
    }
}

#[test]
fn tilt_diagnostics_roundtrip_reach_reports_and_remain_optional_in_version_three() {
    let directory = TestDirectory::new().unwrap();
    let mut input = trace(328, Duration::from_secs(2));
    input.diagnostics = Some(AttemptDiagnostics {
        fit: Some(FigureEightDiagnostics {
            tilt_deg: Some(0.7),
            tilt_up_x: Some(-0.0122),
            tilt_up_z: Some(-0.0015),
            tilt_orientation_spread_rad: Some(0.009),
            scale_tilt_removed: Some(1.02),
            ..Default::default()
        }),
        ..Default::default()
    });
    write(&directory.0, &input).unwrap();
    let path = attempt_files(&directory.0).unwrap().pop().unwrap().1;
    let (decoded, defaults) = read_with_refinement_defaults(&path).unwrap();
    assert_eq!(decoded, input);
    assert!(!defaults);
    let mut saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["version"], 3);
    for (field, value) in [
        ("tilt_deg", 0.7),
        ("tilt_up_x", -0.0122),
        ("tilt_up_z", -0.0015),
        ("tilt_orientation_spread_rad", 0.009),
        ("scale_tilt_removed", 1.02),
    ] {
        assert_eq!(saved["diagnostics"]["fit"][field].as_f64(), Some(value));
    }
    let mut report = Vec::new();
    crate::calib_attempt_report::write_report(
        &mut report,
        &crate::calib_flow::CalibrationAttempt { trace: decoded },
    )
    .unwrap();
    let report = String::from_utf8(report).unwrap();
    for field in [
        "tilt_deg 0.700000",
        "tilt_up_x -0.012200",
        "tilt_up_z -0.001500",
        "tilt_orientation_spread_rad 0.009000",
        "scale_tilt_removed 1.020000",
    ] {
        assert!(report.contains(field), "missing {field}");
    }

    // Earlier version-three records omitted every tilt diagnostic.
    let fields = [
        "tilt_deg",
        "tilt_up_x",
        "tilt_up_z",
        "tilt_orientation_spread_rad",
        "scale_tilt_removed",
    ];
    for field in fields {
        saved["diagnostics"]["fit"]
            .as_object_mut()
            .unwrap()
            .remove(field);
    }
    let legacy_bytes = serde_json::to_vec(&saved).unwrap();
    fs::write(&path, &legacy_bytes).unwrap();
    let (legacy, defaults) = read_with_refinement_defaults(&path).unwrap();
    assert!(!defaults);
    assert_eq!(
        legacy.diagnostics.as_ref().unwrap().fit,
        Some(FigureEightDiagnostics::default())
    );
    assert_eq!(fs::read(&path).unwrap(), legacy_bytes);
    let rewritten = TestDirectory::new().unwrap();
    write(&rewritten.0, &legacy).unwrap();
    let path = attempt_files(&rewritten.0).unwrap().pop().unwrap().1;
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    for field in fields {
        assert!(
            !saved["diagnostics"]["fit"]
                .as_object()
                .unwrap()
                .contains_key(field)
        );
    }
}

#[test]
fn shrunk_evidence_roundtrips_without_changing_the_record_version_and_reaches_live_logs() {
    let directory = TestDirectory::new().unwrap();
    let mut input = trace(326, Duration::from_secs(2));
    input.config.fit.scale_prior_sd = 0.04;
    input.config.fit.scale_se_inflation = 1.5;
    input.config.fit.scale_se_floor = 0.015;
    input.config.fit.scale_hac_lag = 4;
    input.diagnostics = Some(AttemptDiagnostics {
        fit: Some(FigureEightDiagnostics {
            scale_mode: Some(ScaleMode::Shrunk),
            scale_se: Some(0.046),
            estimated_scale: Some(0.94),
            scale_se_hac: Some(0.031),
            scale_se_used: Some(0.058),
            scale_weight: Some(0.2125),
            scale_post_sd: Some(0.0266),
            ..Default::default()
        }),
        ..Default::default()
    });
    write(&directory.0, &input).unwrap();
    let path = attempt_files(&directory.0).unwrap().pop().unwrap().1;
    let (decoded, defaults) = read_with_refinement_defaults(&path).unwrap();
    assert!(!defaults);
    assert_eq!(decoded, input);
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(saved["version"], 3);
    assert_eq!(saved["diagnostics"]["fit"]["scale_mode"], "shrunk");
    let mut summary = Vec::new();
    crate::calib_attempt_report::write_summary(
        &mut summary,
        &crate::calib_flow::CalibrationAttempt {
            trace: decoded.clone(),
        },
    )
    .unwrap();
    let summary = String::from_utf8(summary).unwrap();
    for field in [
        "scale_mode Shrunk",
        "estimated_scale 0.940000",
        "scale_se 0.046000",
        "scale_se_hac 0.031000",
        "scale_se_used 0.058000",
        "scale_weight 0.212500",
        "scale_post_sd 0.026600",
        "scale_prior_sd 0.040000",
        "scale_se_inflation 1.500000",
        "scale_se_floor 0.015000",
        "scale_hac_lag 4",
    ] {
        assert!(summary.contains(field), "{field}: {summary}");
    }

    // Settings are part of the live log even when an attempt ends before fitting.
    let mut unfinished = decoded;
    unfinished.diagnostics = None;
    let mut log = Vec::new();
    crate::calib_attempt_report::write_summary(
        &mut log,
        &crate::calib_flow::CalibrationAttempt { trace: unfinished },
    )
    .unwrap();
    assert!(String::from_utf8(log).unwrap().contains("scale_hac_lag 4"));
}

#[test]
fn older_attempts_default_only_missing_shrinkage_settings_and_omit_optional_evidence() {
    let directory = TestDirectory::new().unwrap();
    let mut input = trace(327, Duration::from_secs(1));
    input.config.fit.scale_prior_sd = 0.04;
    input.config.fit.scale_se_inflation = 1.5;
    input.config.fit.scale_se_floor = 0.015;
    input.config.fit.scale_hac_lag = 4;
    input.diagnostics = Some(AttemptDiagnostics {
        fit: Some(FigureEightDiagnostics {
            scale_mode: Some(ScaleMode::Estimated),
            estimated_scale: Some(0.94),
            ..Default::default()
        }),
        ..Default::default()
    });
    write(&directory.0, &input).unwrap();
    let path = attempt_files(&directory.0).unwrap().pop().unwrap().1;
    let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let fields = [
        "scale_prior_sd",
        "scale_se_inflation",
        "scale_se_floor",
        "scale_hac_lag",
    ];
    for field in [
        "scale_se_hac",
        "scale_se_used",
        "scale_weight",
        "scale_post_sd",
    ] {
        assert!(
            !saved["diagnostics"]["fit"]
                .as_object()
                .unwrap()
                .contains_key(field)
        );
    }
    for removed in fields
        .iter()
        .map(|field| vec![*field])
        .chain(std::iter::once(fields.to_vec()))
    {
        let mut legacy = saved.clone();
        for field in &removed {
            legacy["config"]["fit"]
                .as_object_mut()
                .unwrap()
                .remove(*field);
        }
        let bytes = serde_json::to_vec(&legacy).unwrap();
        fs::write(&path, &bytes).unwrap();
        let (decoded, defaults) = read_with_refinement_defaults(&path).unwrap();
        assert!(defaults);
        assert_eq!(
            decoded.config.fit.scale_prior_sd,
            if removed.contains(&"scale_prior_sd") {
                0.03
            } else {
                0.04
            }
        );
        assert_eq!(
            decoded.config.fit.scale_se_inflation,
            if removed.contains(&"scale_se_inflation") {
                1.25
            } else {
                1.5
            }
        );
        assert_eq!(
            decoded.config.fit.scale_se_floor,
            if removed.contains(&"scale_se_floor") {
                0.01
            } else {
                0.015
            }
        );
        assert_eq!(
            decoded.config.fit.scale_hac_lag,
            if removed.contains(&"scale_hac_lag") {
                10
            } else {
                4
            }
        );
        let fit = decoded.diagnostics.unwrap().fit.unwrap();
        assert_eq!(fit.estimated_scale, Some(0.94));
        assert_eq!(fit.scale_mode, Some(ScaleMode::Estimated));
        assert_eq!(
            (
                fit.scale_se_hac,
                fit.scale_se_used,
                fit.scale_weight,
                fit.scale_post_sd
            ),
            (None, None, None, None)
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}
