use crate::paths::TestDirectory;

use super::*;

fn trace(start_ms: u64, elapsed: Duration) -> AttemptTrace {
    AttemptTrace {
        started_at_unix_ms: start_ms,
        config: CalibrationConfig::default(),
        elapsed,
        events: Vec::new(),
        end: AttemptEnd::Cancelled,
    }
}

#[test]
fn preserves_original_sample_order_and_float_bits_without_identity_fields() {
    let directory = TestDirectory::new().unwrap();
    let mut input = trace(100, Duration::from_secs(20));
    input.config.max_position_rms_m = 0.009_999_999_999_999_998;
    input.end = AttemptEnd::Failed(CalibrationFailure::Fit(CalibrationError::Uncorrelated));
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
    assert_eq!(data["events"][0]["device"], 1);
    assert_eq!(data["events"][1]["kind"], "tick");
    assert_eq!(data["events"][2]["device"], 4);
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
    std::thread::scope(|scope| {
        for millis in [1, 2, 3, 4] {
            scope.spawn(move || write(path, &trace(100, Duration::from_millis(millis))).unwrap());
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
fn invalid_and_unrecognized_files_are_rejected() {
    let directory = TestDirectory::new().unwrap();
    let path = directory.0.join("bad.json");
    for input in [b"{".as_slice(), b"{\"version\":2}"] {
        fs::write(&path, input).unwrap();
        assert_eq!(read(&path).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
    let mut input = trace(10, Duration::ZERO);
    input.config.min_correlation = f64::NAN;
    assert_eq!(
        write(&directory.0, &input).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    assert!(attempt_files(&directory.0).unwrap().is_empty());
}
