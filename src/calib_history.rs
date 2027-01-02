//! Position-free active scale history and a separate, private map archive.

use std::fs;
use std::io;
use std::path::Path;

use openut_core::time::{LogDate, LogTime, UtcOffset};
use openut_space::calib::{
    SCALE_HISTORY_LIMIT, ScaleHistory, ScaleHistoryClear, ScaleHistoryEntry,
};
use serde::{Deserialize, Serialize};

#[cfg(any(windows, test))]
use crate::calib_file::{SavedCalibration, valid_record};
#[cfg(any(windows, test))]
use crate::calib_flow::CalibrationRecord;
#[cfg(any(windows, test))]
use openut_space::calib::{SCALE_HISTORY_MAP_LIMIT, ScaleHistoryMaps, ScaleHistoryUpdate};

#[cfg(any(windows, test))]
pub(crate) const MAPS_FILENAME: &str = "calibration-maps.json";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedHistory {
    version: u32,
    entries: Vec<SavedEntry>,
    suspended: bool,
    cleared_at: Option<String>,
    cleared_by: Option<SavedClear>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedEntry {
    completed_at: String,
    attempt: String,
    scale: f64,
    se: f64,
    deviation: i8,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum SavedClear {
    Setup,
    Reset,
    MapChange,
}

/// Missing files are empty; corrupt or unreadable files let the caller log one warning.
pub fn read(path: &Path) -> io::Result<ScaleHistory> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(ScaleHistory::default()),
        Err(error) => return Err(error),
    };
    let saved: SavedHistory =
        serde_json::from_slice(&bytes).map_err(|_| io::ErrorKind::InvalidData)?;
    saved.into_history()
}

/// A retained setup clear takes precedence over old on-disk evidence until its write succeeds.
#[cfg(any(windows, test))]
pub(crate) fn read_for_attempt(
    path: &Path,
    pending_clear: &mut Option<String>,
) -> io::Result<ScaleHistory> {
    if let Some(at) = pending_clear.as_ref() {
        let mut history = ScaleHistory::default();
        history.clear_for_setup(at.clone());
        clear_after_setup(path, at.clone())?;
        *pending_clear = None;
        return Ok(history);
    }
    read(path)
}

/// Uses the same temporary-file, sync, close and rename path as the saved calibration.
pub fn write(path: &Path, history: &ScaleHistory) -> io::Result<()> {
    crate::calib_file::replace_json(path, &SavedHistory::from_history(history)?)
}

impl SavedHistory {
    fn is_valid(&self) -> bool {
        self.version == 1
            && self.entries.len() <= SCALE_HISTORY_LIMIT
            && self.entries.iter().all(valid_entry)
            && self.cleared_at.as_deref().is_none_or(valid_timestamp)
    }

    fn into_history(self) -> io::Result<ScaleHistory> {
        if !self.is_valid() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(ScaleHistory {
            entries: self
                .entries
                .into_iter()
                .map(|entry| ScaleHistoryEntry {
                    completed_at: entry.completed_at,
                    attempt: entry.attempt,
                    scale: entry.scale,
                    se: entry.se,
                    deviation: entry.deviation,
                })
                .collect(),
            suspended: self.suspended,
            cleared_at: self.cleared_at,
            cleared_by: self.cleared_by.map(|reason| match reason {
                SavedClear::Setup => ScaleHistoryClear::Setup,
                SavedClear::Reset => ScaleHistoryClear::Reset,
                SavedClear::MapChange => ScaleHistoryClear::MapChange,
            }),
        })
    }

    fn from_history(history: &ScaleHistory) -> io::Result<Self> {
        let saved = Self {
            version: 1,
            entries: history
                .entries
                .iter()
                .map(|entry| SavedEntry {
                    completed_at: entry.completed_at.clone(),
                    attempt: entry.attempt.clone(),
                    scale: entry.scale,
                    se: entry.se,
                    deviation: entry.deviation,
                })
                .collect(),
            suspended: history.suspended,
            cleared_at: history.cleared_at.clone(),
            cleared_by: history.cleared_by.map(|reason| match reason {
                ScaleHistoryClear::Setup => SavedClear::Setup,
                ScaleHistoryClear::Reset => SavedClear::Reset,
                ScaleHistoryClear::MapChange => SavedClear::MapChange,
            }),
        };
        if saved.is_valid() {
            Ok(saved)
        } else {
            Err(io::ErrorKind::InvalidInput.into())
        }
    }
}

#[cfg(any(windows, test))]
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedMaps {
    version: u32,
    maps: Vec<SavedMap>,
}

#[cfg(any(windows, test))]
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedMap {
    calibration: SavedCalibration,
    history: SavedHistory,
}

/// The archive is private, using the same record and history schemas.
#[cfg(any(windows, test))]
pub(crate) fn read_maps(path: &Path) -> io::Result<ScaleHistoryMaps<CalibrationRecord>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(ScaleHistoryMaps::default());
        }
        Err(error) => return Err(error),
    };
    let saved: SavedMaps =
        serde_json::from_slice(&bytes).map_err(|_| io::ErrorKind::InvalidData)?;
    if saved.version != 1 || saved.maps.len() > SCALE_HISTORY_MAP_LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let maps = saved
        .maps
        .into_iter()
        .map(|map| {
            Ok((
                map.calibration
                    .into_record()
                    .ok_or(io::ErrorKind::InvalidData)?,
                map.history.into_history()?,
            ))
        })
        .collect::<io::Result<Vec<_>>>()?;
    ScaleHistoryMaps::from_newest_first(maps).ok_or_else(|| io::ErrorKind::InvalidData.into())
}

#[cfg(any(windows, test))]
pub(crate) fn write_maps(
    path: &Path,
    maps: &ScaleHistoryMaps<CalibrationRecord>,
) -> io::Result<()> {
    let maps = maps
        .entries()
        .iter()
        .map(|(record, history)| {
            if !valid_record(record) {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            Ok(SavedMap {
                calibration: SavedCalibration::from(record),
                history: SavedHistory::from_history(history)?,
            })
        })
        .collect::<io::Result<Vec<_>>>()?;
    crate::calib_file::replace_json(path, &SavedMaps { version: 1, maps })
}

#[cfg(any(windows, test))]
pub(crate) fn clear_maps(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Called only once the setup invalidation is retained, never during its rollback window.
#[cfg(any(windows, test))]
pub(crate) fn clear_after_setup(path: &Path, completed_at: String) -> io::Result<()> {
    let mut history = ScaleHistory::default();
    history.clear_for_setup(completed_at);
    write(path, &history)
}

fn valid_entry(entry: &SavedEntry) -> bool {
    entry.scale.is_finite()
        && (0.85..=1.15).contains(&entry.scale)
        && entry.se.is_finite()
        && (0.0..=0.08).contains(&entry.se)
        && (-1..=1).contains(&entry.deviation)
        && !entry.attempt.is_empty()
        && !entry.attempt.contains(['/', '\\', ':'])
        && entry.attempt.starts_with("attempt-")
        && entry.attempt.ends_with(".json")
        && valid_timestamp(&entry.completed_at)
}

fn valid_timestamp(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 24
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
        || bytes[19] != b'.'
        || bytes[23] != b'Z'
        || bytes
            .iter()
            .enumerate()
            .any(|(i, b)| ![4, 7, 10, 13, 16, 19, 23].contains(&i) && !b.is_ascii_digit())
    {
        return false;
    }
    let number = |start: usize, end: usize| text[start..end].parse::<u16>().ok();
    let (Some(year), Some(month), Some(day), Some(hour), Some(minute), Some(second), Some(ms)) = (
        number(0, 4),
        number(5, 7),
        number(8, 10),
        number(11, 13),
        number(14, 16),
        number(17, 19),
        number(20, 23),
    ) else {
        return false;
    };
    LogTime::from_local(
        LogDate {
            year: i32::from(year),
            month: month as u8,
            day: day as u8,
        },
        hour as u8,
        minute as u8,
        second as u8,
        ms,
        UtcOffset(0),
    )
    .is_some()
}

#[cfg(any(windows, test))]
pub(crate) fn timestamp(unix_ms: u64) -> String {
    let at = LogTime(i64::try_from(unix_ms).unwrap_or(i64::MAX));
    let (date, clock) = at.to_local(UtcOffset(0));
    format!(
        "{date}T{:02}:{:02}:{:02}.{:03}Z",
        clock.hour, clock.minute, clock.second, clock.millisecond
    )
}

/// Keeps real attempt names reserved while post-completion sampling is active.
#[cfg(any(windows, test))]
pub(crate) struct AttemptStore {
    directory: Option<std::path::PathBuf>,
    reserved: std::collections::BTreeMap<
        u64,
        std::collections::VecDeque<crate::calib_attempt::ReservedAttempt>,
    >,
}

#[cfg(any(windows, test))]
impl AttemptStore {
    pub(crate) fn new(directory: Option<std::path::PathBuf>) -> Self {
        Self {
            directory,
            reserved: Default::default(),
        }
    }

    pub(crate) fn directory(&self) -> Option<&Path> {
        self.directory.as_deref()
    }

    pub(crate) fn reserve(&mut self, started_at: u64) -> io::Result<String> {
        let directory = self.directory.as_deref().ok_or(io::ErrorKind::NotFound)?;
        let receipt = crate::calib_attempt::reserve_attempt(directory, started_at)
            .map_err(|error| io::Error::new(error.kind(), error.operation()))?;
        let name = receipt.name().to_owned();
        self.reserved
            .entry(started_at)
            .or_default()
            .push_back(receipt);
        Ok(name)
    }

    pub(crate) fn write(&mut self, trace: &crate::calib_attempt::AttemptTrace) -> io::Result<()> {
        let directory = self.directory.as_deref().ok_or(io::ErrorKind::NotFound)?;
        let receipt = if trace.end == crate::calib_attempt::AttemptEnd::Completed {
            self.reserved
                .get_mut(&trace.started_at_unix_ms)
                .and_then(std::collections::VecDeque::pop_front)
        } else {
            None
        };
        let result = match receipt {
            Some(receipt) => crate::calib_attempt::write_reserved_detailed(trace, receipt),
            None => crate::calib_attempt::write_detailed(directory, trace),
        };
        self.reserved.retain(|_, queue| !queue.is_empty());
        result.map_err(|error| io::Error::new(error.kind(), error.operation()))
    }
}

/// Commits history at calibration-save time, independently of the later attempt write.
#[cfg(test)]
pub(crate) fn persist_completed(
    flow: &mut crate::calib_flow::CalibrationFlow,
    path: Option<&Path>,
    storage: &mut AttemptStore,
    completed_at: String,
) -> io::Result<Option<openut_space::calib::ScaleHistoryUpdate>> {
    persist_completed_with_maps(flow, path, storage, completed_at, |_| {})
        .map(|result| result.map(|(update, _)| update))
}

/// The caller has already persisted calibration.json. Persist the archive
/// before the active history; an archive error retains the old reset behavior.
#[cfg(any(windows, test))]
pub(crate) fn persist_completed_with_maps(
    flow: &mut crate::calib_flow::CalibrationFlow,
    path: Option<&Path>,
    storage: &mut AttemptStore,
    completed_at: String,
    on_archive_error: impl FnOnce(io::ErrorKind),
) -> io::Result<Option<(ScaleHistoryUpdate, bool)>> {
    let Some(started_at) = flow.pending_history_attempt() else {
        return Ok(None);
    };
    let name = storage.reserve(started_at)?;
    let previous = flow.scale_history().cloned();
    let archive = flow.prepare_map_archive_commit();
    let archive = archive.and_then(|pending| {
        match path
            .ok_or(io::ErrorKind::NotFound)
            .map_err(io::Error::from)
            .and_then(|history| write_maps(&history.with_file_name(MAPS_FILENAME), &pending.maps))
        {
            Ok(()) => Some(pending),
            Err(error) => {
                on_archive_error(error.kind());
                None
            }
        }
    });
    let restored = archive
        .as_ref()
        .is_some_and(|pending| pending.restored.is_some());
    let Some(update) = flow.commit_scale_history_with_archive(completed_at, name, archive) else {
        return Ok(None);
    };
    if update.added || update.cleared_map_change || restored {
        let result = path
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
            .and_then(|destination| {
                flow.scale_history()
                    .map_or(Ok(()), |history| write(destination, history))
            });
        if let Err(error) = result {
            flow.restore_scale_history(previous);
            return Err(error);
        }
    }
    Ok(Some((update, restored)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);
    fn path() -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "openut-history-{}-{}.json",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn history_roundtrip_preserves_suspension_and_reset_metadata_without_private_fields() {
        let path = path();
        let mut history = ScaleHistory::default();
        history.clear_for_setup(timestamp(1_797_300_000_000));
        for scale in [1.0, 1.0, 1.0, 1.10] {
            history.add(ScaleHistoryEntry {
                completed_at: timestamp(1_797_300_001_000),
                attempt: "attempt-synthetic.json".into(),
                scale,
                se: 0.01,
                deviation: 0,
            });
        }
        write(&path, &history).unwrap();
        assert_eq!(read(&path).unwrap(), history);
        let bytes = fs::read(&path).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        for forbidden in ["position", "serial", "universe", "translation"] {
            assert!(
                !text.contains(forbidden),
                "history must contain only scalar evidence"
            );
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn persisted_timestamps_require_valid_canonical_utc_dates_and_clocks() {
        for value in [
            "Z",
            "2026-02-30T00:00:00.000Z",
            "2026-12-15T24:00:00.000Z",
            "2026-12-15T00:60:00.000Z",
            "2026-12-15T00:00:60.000Z",
            "2026-12-15T00:00:00.000+00:00",
        ] {
            assert!(!valid_timestamp(value));
        }
        assert!(valid_timestamp("2024-02-29T23:59:59.999Z"));
        let path = path();
        fs::write(&path, br#"{"version":1,"entries":[],"suspended":false,"cleared_at":"Z","cleared_by":"setup"}"#).unwrap();
        assert_eq!(read(&path).unwrap_err().kind(), io::ErrorKind::InvalidData);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn missing_corrupt_unknown_version_and_invalid_values_are_distinct() {
        let path = path();
        assert_eq!(read(&path).unwrap(), ScaleHistory::default());
        for bytes in [b"broken".as_slice(), br#"{"version":2,"entries":[],"suspended":false,"cleared_at":null,"cleared_by":null}"#.as_slice(), br#"{"version":1,"entries":[{"completed_at":"2026-12-15T00:00:00.000Z","attempt":"attempt-test.json","scale":1.0,"se":0.09,"deviation":0}],"suspended":false,"cleared_at":null,"cleared_by":null}"#.as_slice()] {
            fs::write(&path, bytes).unwrap();
            assert_eq!(read(&path).unwrap_err().kind(), io::ErrorKind::InvalidData);
        }
        write(&path, &ScaleHistory::default()).unwrap();
        assert_eq!(read(&path).unwrap(), ScaleHistory::default());
        assert!(path.parent().unwrap().read_dir().unwrap().all(|item| {
            !item
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(&format!(
                    "{}.tmp-",
                    path.file_name().unwrap().to_string_lossy()
                ))
        }));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn reserved_attempt_store_links_history_before_after_trace_finishes_and_handles_same_ms() {
        use crate::calib_attempt::{AttemptEnd, AttemptTrace};
        use crate::calib_flow::CalibrationFlowConfig;
        let directory = crate::paths::TestDirectory::new().unwrap();
        let mut store = AttemptStore::new(Some(directory.0.clone()));
        assert_eq!(store.directory(), Some(directory.0.as_path()));
        let names = [store.reserve(123).unwrap(), store.reserve(123).unwrap()];
        assert_ne!(names[0], names[1]);
        let trace = AttemptTrace {
            started_at_unix_ms: 123,
            button_start: None,
            config: CalibrationFlowConfig::default(),
            elapsed: std::time::Duration::from_secs(8),
            events: vec![],
            end: AttemptEnd::Completed,
            diagnostics: None,
            steamvr: None,
            dashboard: None,
            after: None,
        };
        for name in names {
            assert!(!directory.0.join(&name).exists());
            store.write(&trace).unwrap();
            assert_eq!(
                crate::calib_attempt::read(&directory.0.join(name)).unwrap(),
                trace
            );
        }
        assert!(store.reserved.is_empty());
    }

    #[test]
    fn setup_keeps_history_and_archive_during_rollback_and_clears_them_when_retained() {
        let directory = crate::paths::TestDirectory::new().unwrap();
        let calibration = directory.0.join("calibration.json");
        let history_path = directory.0.join("calibration-history.json");
        let maps_path = directory.0.join(MAPS_FILENAME);
        let maps_bytes = br#"{"version":1,"maps":[]}"#;
        fs::write(&calibration, b"previous calibration bytes").unwrap();
        fs::write(&maps_path, maps_bytes).unwrap();
        let mut history = ScaleHistory::default();
        history.add(ScaleHistoryEntry {
            completed_at: timestamp(123_000),
            attempt: "attempt-synthetic.json".into(),
            scale: 1.05,
            se: 0.03,
            deviation: 0,
        });
        write(&history_path, &history).unwrap();
        let rollback = crate::calib_file::SetupInvalidation::prepare(&calibration).unwrap();
        assert_eq!(read(&history_path).unwrap(), history);
        assert_eq!(fs::read(&maps_path).unwrap(), maps_bytes);
        rollback.restore().unwrap();
        assert_eq!(
            fs::read(&calibration).unwrap(),
            b"previous calibration bytes"
        );
        assert_eq!(read(&history_path).unwrap(), history);
        assert_eq!(fs::read(&maps_path).unwrap(), maps_bytes);
        drop(crate::calib_file::SetupInvalidation::prepare(&calibration).unwrap());
        clear_after_setup(&history_path, timestamp(124_000)).unwrap();
        clear_maps(&maps_path).unwrap();
        assert!(!maps_path.exists());
        clear_maps(&maps_path).unwrap();
        let cleared = read(&history_path).unwrap();
        assert!(cleared.entries.is_empty());
        assert_eq!(cleared.cleared_by, Some(ScaleHistoryClear::Setup));
        assert_eq!(cleared.cleared_at, Some(timestamp(124_000)));
        assert!(crate::calib_file::read(&calibration).unwrap().is_none());
    }

    #[test]
    fn transient_setup_clear_failure_never_reloads_stale_history_and_recovers_on_next_attempt() {
        let directory = crate::paths::TestDirectory::new().unwrap();
        let path = directory.0.join("calibration-history.json");
        let backup = directory.0.join("previous.json");
        let mut old = ScaleHistory::default();
        old.add(ScaleHistoryEntry {
            completed_at: timestamp(123_000),
            attempt: "attempt-synthetic.json".into(),
            scale: 1.05,
            se: 0.03,
            deviation: 0,
        });
        write(&path, &old).unwrap();
        fs::rename(&path, &backup).unwrap();
        fs::create_dir(&path).unwrap();
        let mut pending = Some(timestamp(124_000));
        assert!(read_for_attempt(&path, &mut pending).is_err());
        assert_eq!(pending, Some(timestamp(124_000)));
        fs::remove_dir(&path).unwrap();
        fs::rename(&backup, &path).unwrap();
        assert_eq!(read(&path).unwrap(), old);
        let recovered = read_for_attempt(&path, &mut pending).unwrap();
        assert!(recovered.entries.is_empty());
        assert_eq!(recovered.cleared_by, Some(ScaleHistoryClear::Setup));
        assert!(pending.is_none());
        assert_eq!(read(&path).unwrap(), recovered);
    }

    #[test]
    fn explicit_setup_marker_rearms_history_clear_after_restart_without_treating_corrupt_calibration_as_setup()
     {
        let directory = crate::paths::TestDirectory::new().unwrap();
        let calibration = directory.0.join("calibration.json");
        let path = directory.0.join("calibration-history.json");
        assert!(!crate::calib_file::setup_invalidated(&calibration).unwrap());
        fs::write(&calibration, b"broken").unwrap();
        assert!(!crate::calib_file::setup_invalidated(&calibration).unwrap());
        crate::calib_file::invalidate(&calibration).unwrap();
        assert!(crate::calib_file::setup_invalidated(&calibration).unwrap());
        let mut pending = crate::calib_file::setup_invalidated(&calibration)
            .unwrap()
            .then(|| timestamp(124_000));
        let history = read_for_attempt(&path, &mut pending).unwrap();
        assert!(history.entries.is_empty());
        assert_eq!(history.cleared_by, Some(ScaleHistoryClear::Setup));
        assert!(pending.is_none());
    }

    #[test]
    fn previous_eight_entry_history_remains_readable_and_map_clear_round_trips() {
        let path = path();
        let history = ScaleHistory {
            entries: (0..8)
                .map(|index| ScaleHistoryEntry {
                    completed_at: "2026-12-15T00:00:00.000Z".into(),
                    attempt: format!("attempt-synthetic-{index}.json"),
                    scale: 1.02 + f64::from(index) * 0.005,
                    se: 0.03,
                    deviation: 0,
                })
                .collect(),
            ..Default::default()
        };
        write(&path, &history).unwrap();
        assert_eq!(read(&path).unwrap(), history);
        let mut cleared = history;
        cleared.clear_for_map_change("2026-12-23T00:00:00.000Z".into());
        write(&path, &cleared).unwrap();
        assert_eq!(read(&path).unwrap(), cleared);
        let json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(json["version"], 1);
        assert_eq!(json["cleared_by"], "map_change");
        fs::remove_file(path).unwrap();
    }
}
