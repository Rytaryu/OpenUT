//! Local filesystem and ZIP work for an explicitly requested diagnostic report.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use openut_dongle::record::Record;
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

use crate::report::{self, Environment, KnownValues, LogInput, Omission, PreparedBundle};

pub struct ReportRequest {
    pub reports_dir: PathBuf,
    pub app_log_dir: Option<PathBuf>,
    pub recording_dir: Option<PathBuf>,
    pub config_path: Option<PathBuf>,
    pub tracker_names_path: Option<PathBuf>,
    pub environment: Environment,
    pub known_values: KnownValues,
    pub now_ms: i64,
}

#[derive(Debug)]
pub struct ReportResult {
    pub path: PathBuf,
    pub includes_recording: bool,
    pub omissions: Vec<Omission>,
    pub explorer_opened: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReportError {
    NoFiles,
    TooLarge,
    Io,
}

impl fmt::Display for ReportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ファイルを作れませんでした")
    }
}

impl std::error::Error for ReportError {}

/// Call on a worker thread after the user presses the report button.
/// This module has no transport or upload operation.
pub fn create_report(request: ReportRequest) -> Result<ReportResult, ReportError> {
    create_report_with(request, open_explorer)
}

fn create_report_with(
    request: ReportRequest,
    open: impl FnOnce(&Path) -> bool,
) -> Result<ReportResult, ReportError> {
    let mut known = request.known_values;
    // These values are used solely by redaction, never by logging or environment.txt.
    if let Ok(value) = std::env::var("COMPUTERNAME") {
        known.add(report::SecretKind::Pc, value);
    }
    if let Ok(value) = std::env::var("USERNAME") {
        known.add(report::SecretKind::User, value);
    }
    if let Ok(value) = std::env::var("USERPROFILE") {
        known.add_user_profile(&value);
    }
    let config = request
        .config_path
        .as_deref()
        .and_then(|path| fs::read_to_string(path).ok());
    let mut logs = Vec::new();
    let mut initial_omissions = Vec::new();
    let names_available = collect_tracker_names(request.tracker_names_path.as_deref(), &mut known);
    if !names_available {
        // Native logs must not include identifiers. When the private inventory
        // cannot be read, its residual check cannot be claimed for any log.
        initial_omissions.push(Omission::LogsPrivacy);
    }
    if names_available
        && let Some(directory) = request.app_log_dir.as_deref()
        && let Ok(entries) = fs::read_dir(directory)
    {
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
                continue;
            }
            let name = entry.file_name();
            let Some(date) = name.to_str().and_then(report::parse_log_name) else {
                continue;
            };
            match fs::read(entry.path()) {
                Ok(bytes) => logs.push(LogInput { date, bytes }),
                Err(_) => initial_omissions.push(Omission::UnreadableLog),
            }
        }
    }
    let recording = request
        .recording_dir
        .as_deref()
        .and_then(|directory| newest_recording(directory, request.now_ms));
    let recording = recording.and_then(|path| {
        let value = File::open(path)
            .ok()
            .and_then(|file| report::anonymized_recording(BufReader::new(file)));
        if value.is_none() {
            initial_omissions.push(Omission::RecordingPrivacy);
        }
        value
    });
    let mut bundle = report::prepare(
        &request.environment,
        config.as_deref(),
        logs,
        recording,
        known,
        request.now_ms,
    )
    .ok_or(ReportError::NoFiles)?;
    bundle.omissions.extend(initial_omissions);
    bundle.omissions.sort_by_key(|item| *item as u8);
    bundle.omissions.dedup();
    let bytes = bundle_zip(&mut bundle, report::ZIP_BYTES)?;
    fs::create_dir_all(&request.reports_dir).map_err(|_| ReportError::Io)?;
    let name = format!("OpenUT-report-{}", report::utc_stamp(request.now_ms, false));
    let path = request.reports_dir.join(format!("{name}.zip"));
    let partial = request.reports_dir.join(format!("{name}.partial"));
    if path.try_exists().map_err(|_| ReportError::Io)? {
        return Err(ReportError::Io);
    }
    let mut created_partial = false;
    let result = (|| -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&partial)?;
        created_partial = true;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        if path.try_exists()? {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        fs::rename(&partial, &path)
    })();
    if result.is_err() {
        if created_partial {
            let _ = fs::remove_file(&partial);
        }
        return Err(ReportError::Io);
    }
    retain_reports(&request.reports_dir);
    let explorer_opened = open(&path);
    Ok(ReportResult {
        path,
        includes_recording: bundle.includes_recording,
        omissions: bundle.omissions,
        explorer_opened,
    })
}

fn collect_tracker_names(path: Option<&Path>, known: &mut KnownValues) -> bool {
    let Some(path) = path else { return false };
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return true,
        Err(_) => return false,
    };
    // The native table has at most 32 short rows. An edited/oversized file is
    // unavailable, rather than an unbounded allocation or exported parse error.
    const MAX_NAMES_BYTES: u64 = 64 * 1024;
    let mut bytes = Vec::new();
    file.take(MAX_NAMES_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_ok()
        && bytes.len() as u64 <= MAX_NAMES_BYTES
        && known.add_tracker_names(&bytes).is_ok()
}

/// A request is consumed on disk before any recording is opened.
pub fn consume_next_start(requested: bool, clear: impl FnOnce() -> io::Result<()>) -> bool {
    requested && clear().is_ok()
}

fn bundle_zip(bundle: &mut PreparedBundle, limit: usize) -> Result<Vec<u8>, ReportError> {
    let mut bytes = zip_bytes(bundle)?;
    if bytes.len() > limit && bundle.includes_recording {
        bundle.omit_recording_for_size();
        bytes = zip_bytes(bundle)?;
    }
    if bytes.len() > limit {
        return Err(ReportError::TooLarge);
    }
    Ok(bytes)
}

fn zip_bytes(bundle: &PreparedBundle) -> Result<Vec<u8>, ReportError> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(0o600);
    for entry in &bundle.entries {
        writer
            .start_file(&entry.name, options)
            .map_err(|_| ReportError::Io)?;
        writer
            .write_all(&entry.bytes)
            .map_err(|_| ReportError::Io)?;
    }
    writer
        .start_file("README.txt", options)
        .map_err(|_| ReportError::Io)?;
    writer
        .write_all(bundle.readme().as_bytes())
        .map_err(|_| ReportError::Io)?;
    writer
        .finish()
        .map(|cursor| cursor.into_inner())
        .map_err(|_| ReportError::Io)
}

/// Select by the completed recording's footer, not by a caller-controlled name.
fn newest_recording(directory: &Path, now_ms: i64) -> Option<PathBuf> {
    fs::read_dir(directory)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "jsonl")
        })
        .filter_map(|entry| {
            let at = recording_end(&entry.path())?;
            (0..=86_400_000)
                .contains(&now_ms.saturating_sub(at))
                .then_some((at, entry.path()))
        })
        .max_by_key(|(at, _)| *at)
        .map(|(_, path)| path)
}

fn recording_end(path: &Path) -> Option<i64> {
    let mut file = File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    let tail_length = length.min(16_384);
    file.seek(SeekFrom::End(-i64::try_from(tail_length).ok()?))
        .ok()?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail).ok()?;
    if !tail.ends_with(b"\n") {
        return None;
    }
    let line = tail
        .split(|byte| *byte == b'\n')
        .rev()
        .find(|line| !line.is_empty())?;
    match serde_json::from_slice::<Record>(line).ok()? {
        Record::Footer { wall_ms, .. } => wall_ms,
        _ => None,
    }
}

fn is_report_name(name: &str) -> bool {
    name.strip_prefix("OpenUT-report-")
        .and_then(|name| name.strip_suffix(".zip"))
        .is_some_and(|stamp| {
            stamp.len() == 15
                && stamp.as_bytes()[8] == b'-'
                && stamp
                    .bytes()
                    .enumerate()
                    .all(|(index, byte)| index == 8 || byte.is_ascii_digit())
        })
}

fn retain_reports(directory: &Path) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut reports: Vec<_> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter(|entry| entry.file_name().to_str().is_some_and(is_report_name))
        .collect();
    reports.sort_by_key(|entry| entry.file_name());
    let remove = reports.len().saturating_sub(report::KEEP_REPORTS);
    for entry in reports.into_iter().take(remove) {
        let _ = fs::remove_file(entry.path());
    }
}

#[cfg(windows)]
fn open_explorer(path: &Path) -> bool {
    let mut argument = std::ffi::OsString::from("/select,");
    argument.push(path);
    std::process::Command::new("explorer.exe")
        .arg(argument)
        .spawn()
        .is_ok()
}

#[cfg(not(windows))]
fn open_explorer(_path: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests;
