//! Isolated pre-fix I/O from 8cee55658266d2a8afe875e8f09a8b64d04d2038 for #694.
//!
//! Only operation-tagged errors differ from the original write/reservation path.
//! The codec, validation, sequence parser and directory loop remain unchanged.
//! This module is reachable only from tests; it never replaces production saves.

use std::collections::{BTreeMap, BTreeSet};

use super::*;

const COHORTS: usize = 256;
const SOURCE: &str = "8cee55658266d2a8afe875e8f09a8b64d04d2038";

#[derive(Default)]
struct Observation {
    succeeded: usize,
    files: usize,
    temporary: usize,
    failed_but_committed: usize,
    // Operation, error kind and OS code contain no source-error messages or paths.
    failures: BTreeMap<(&'static str, String, Option<i32>), usize>,
}

#[test]
fn observe_original_four_writer_path_for_256_fresh_cohorts() {
    let mut observed = Observation::default();
    for _ in 0..COHORTS {
        let directory = TestDirectory::new().unwrap();
        let path = &directory.0;
        // Match the original test: no barrier, delay, extra observer or retry.
        let outcomes = std::thread::scope(|scope| {
            [1, 2, 3, 4]
                .map(|millis| {
                    scope.spawn(move || {
                        let result =
                            write_original(path, &trace(100, Duration::from_millis(millis)));
                        (millis, result)
                    })
                })
                .map(|thread| thread.join().unwrap())
        });
        let mut successful = BTreeSet::new();
        for (millis, result) in outcomes {
            match result {
                Ok(()) => {
                    successful.insert(millis);
                    observed.succeeded += 1;
                }
                Err(error) => {
                    assert_ne!(
                        error.operation(),
                        "retention_remove",
                        "four files cannot exceed retention"
                    );
                    *observed
                        .failures
                        .entry((
                            error.operation(),
                            format!("{:?}", error.kind()),
                            error.raw_os_error(),
                        ))
                        .or_default() += 1;
                }
            }
        }
        let mut saved = BTreeSet::new();
        for (_, file) in
            attempt_files_detailed(path, ["probe_list", "probe_entry", "probe_file_type"]).unwrap()
        {
            let decoded = read(&file)
                .map_err(|error| WriteFailure::new("probe_read", error))
                .unwrap();
            let millis = u64::try_from(decoded.elapsed.as_millis()).unwrap();
            assert!((1..=4).contains(&millis), "unexpected synthetic trace");
            assert_eq!(decoded, trace(100, Duration::from_millis(millis)));
            assert!(saved.insert(millis), "a synthetic trace was duplicated");
        }
        assert!(
            successful.is_subset(&saved),
            "a successful save was overwritten"
        );
        let entries = fs::read_dir(path)
            .map_err(|error| WriteFailure::new("probe_final_list", error))
            .unwrap()
            .map(|entry| entry.map_err(|error| WriteFailure::new("probe_final_entry", error)))
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
            .len();
        assert!(entries >= saved.len());
        if successful.len() == 4 {
            assert_eq!(saved.len(), 4);
            assert_eq!(entries, 4);
        }
        observed.failed_but_committed += saved.difference(&successful).count();
        observed.files += saved.len();
        observed.temporary += entries - saved.len();
    }
    let failed: usize = observed.failures.values().sum();
    assert_eq!(observed.succeeded + failed, COHORTS * 4);
    // Bypass libtest's successful-output capture, once after every cohort ended.
    // Old-code failures are observations; current production regressions still fail.
    writeln!(
        io::stderr().lock(),
        "calib-original-694 source={SOURCE} os={} cohorts={COHORTS} writers={} succeeded={} failed={failed} readable_files={} failed_but_committed={} other_entries={} failures={:?}",
        std::env::consts::OS,
        COHORTS * 4,
        observed.succeeded,
        observed.files,
        observed.failed_but_committed,
        observed.temporary,
        observed.failures,
    ).unwrap();
}

fn write_original(directory: &Path, trace: &AttemptTrace) -> Result<(), WriteFailure> {
    if !trace_values_are_finite(trace) {
        return Err(WriteFailure::new(
            "validate_trace",
            io::ErrorKind::InvalidInput.into(),
        ));
    }
    let saved = SavedTrace {
        after: None,
        version: VERSION,
        started_at_unix_ms: trace.started_at_unix_ms,
        button_start: trace.button_start,
        config: TraceConfig(trace.config.clone()),
        elapsed: trace.elapsed,
        events: trace.events.iter().copied().map(SavedEvent::from).collect(),
        end: trace.end,
        diagnostics: trace.diagnostics.clone().map(TraceDiagnostics),
        steamvr: trace.steamvr.clone(),
        dashboard: trace.dashboard.clone(),
    };
    let mut bytes = serde_json::to_vec(&saved)
        .map_err(invalid_write)
        .map_err(|error| WriteFailure::new("serialize_trace", error))?;
    bytes.push(b'\n');
    if bytes.len() > MAX_FILE_BYTES {
        return Err(WriteFailure::new(
            "validate_size",
            io::ErrorKind::InvalidInput.into(),
        ));
    }
    fs::create_dir_all(directory).map_err(|error| WriteFailure::new("create_directory", error))?;
    let (destination, temporary, mut file) = reserve_original(directory, trace.started_at_unix_ms)?;
    let written = file
        .write_all(&bytes)
        .map_err(|error| WriteFailure::new("write_temporary", error))
        .and_then(|()| {
            file.sync_all()
                .map_err(|error| WriteFailure::new("sync_temporary", error))
        });
    drop(file);
    let committed = written.and_then(|()| {
        fs::rename(&temporary, destination)
            .map_err(|error| WriteFailure::new("rename_temporary", error))
    });
    if committed.is_err() {
        let _ = fs::remove_file(temporary);
    }
    committed?;

    let mut files = attempt_files_detailed(
        directory,
        ["retention_list", "retention_entry", "retention_file_type"],
    )?;
    files.sort_unstable_by_key(|(order, _)| Reverse(*order));
    for (_, path) in files.into_iter().skip(RETAINED_ATTEMPTS) {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(WriteFailure::new("retention_remove", error)),
        }
    }
    Ok(())
}

fn reserve_original(
    directory: &Path,
    start_ms: u64,
) -> Result<(PathBuf, PathBuf, File), WriteFailure> {
    let mut sequence = attempt_files_detailed(
        directory,
        [
            "reservation_list",
            "reservation_entry",
            "reservation_file_type",
        ],
    )?
    .into_iter()
    .filter_map(|((time, sequence), _)| (time == start_ms).then_some(sequence))
    .max()
    .map_or(Ok(0), next_sequence)
    .map_err(|error| WriteFailure::new("reservation_sequence", error))?;

    loop {
        let name = format!("attempt-{start_ms:020}-{sequence:020}.json");
        let destination = directory.join(&name);
        // The temporary name reserves the final name across concurrent writers.
        let temporary = directory.join(format!(".{name}.tmp"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => match fs::symlink_metadata(&destination) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Ok((destination, temporary, file));
                }
                result => {
                    drop(file);
                    fs::remove_file(temporary)
                        .map_err(|error| WriteFailure::new("discard_temporary", error))?;
                    result.map_err(|error| WriteFailure::new("inspect_destination", error))?;
                }
            },
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(WriteFailure::new("reserve_temporary", error)),
        }
        sequence = next_sequence(sequence)
            .map_err(|error| WriteFailure::new("reservation_sequence", error))?;
    }
}
