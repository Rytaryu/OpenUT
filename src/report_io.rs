//! Local filesystem and ZIP work for an explicitly requested diagnostic report.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use openut_dongle::record::Record;
use openut_dongle::record::session::{self, Segment};
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

use crate::report::{
    self, AttemptOmission, AttemptSelection, Environment, KnownValues, LogInput, Omission,
    PreparedBundle,
};

pub struct ReportRequest {
    pub reports_dir: PathBuf,
    pub app_log_dir: Option<PathBuf>,
    pub recording_dir: Option<PathBuf>,
    pub calibration_attempts_dir: Option<PathBuf>,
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

pub(crate) fn create_report_with(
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
    let recordings = request
        .recording_dir
        .as_deref()
        .map_or_else(Vec::new, |directory| {
            let (recordings, omissions) =
                select_recordings(directory, request.now_ms, report::RECORD_BYTES, |segment| {
                    session::open_snapshot(&segment.path)
                });
            initial_omissions.extend(omissions);
            recordings
        });
    let attempts = collect_attempts(
        request.calibration_attempts_dir.as_deref(),
        &known,
        request.now_ms,
        names_available,
    );
    let mut bundle = report::prepare_with_attempts(
        &request.environment,
        config.as_deref(),
        logs,
        recordings,
        known,
        request.now_ms,
        attempts,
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

fn collect_attempts(
    directory: Option<&Path>,
    known: &KnownValues,
    now_ms: i64,
    names_available: bool,
) -> AttemptSelection {
    let mut selection = AttemptSelection::new(known.clone(), now_ms);
    let Some(directory) = directory else {
        return selection;
    };
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return selection,
        Err(_) => {
            selection.omit(AttemptOmission::Unreadable);
            return selection;
        }
    };
    let mut names = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else {
            selection.omit(AttemptOmission::Unreadable);
            continue;
        };
        match entry.file_type() {
            Ok(kind) if kind.is_file() => {}
            Ok(_) => continue,
            Err(_) => {
                selection.omit(AttemptOmission::Unreadable);
                continue;
            }
        }
        if let Some(name) = entry.file_name().to_str() {
            names.push(name.to_owned());
        } else {
            selection.omit(AttemptOmission::Name);
        }
    }
    for name in selection.candidates(names) {
        if !selection.needs_read() {
            continue;
        }
        if !names_available {
            selection.omit(AttemptOmission::Privacy);
            continue;
        }
        match crate::calib_attempt::read_current(&directory.join(&name)) {
            Ok(trace) => selection.include(&name, &trace),
            Err(error) => selection.omit(if error.kind() == io::ErrorKind::Unsupported {
                AttemptOmission::Version
            } else {
                AttemptOmission::Unreadable
            }),
        }
    }
    selection
}

fn bundle_zip(bundle: &mut PreparedBundle, limit: usize) -> Result<Vec<u8>, ReportError> {
    bundle_zip_with(bundle, limit, report::RECORD_BYTES, zip_bytes)
}

fn bundle_zip_with(
    bundle: &mut PreparedBundle,
    limit: usize,
    recording_limit: usize,
    mut encode: impl FnMut(&PreparedBundle) -> Result<Vec<u8>, ReportError>,
) -> Result<Vec<u8>, ReportError> {
    let mut bytes = encode(bundle)?;
    for reduced in [recording_limit / 2, recording_limit / 4] {
        if bytes.len() <= limit || !bundle.includes_recording {
            break;
        }
        bundle.limit_recordings(reduced);
        bytes = encode(bundle)?;
    }
    if bytes.len() > limit && bundle.includes_recording {
        bundle.omit_recording_for_size();
        bytes = encode(bundle)?;
    }
    while bytes.len() > limit && bundle.omit_oldest_attempt_for_size() {
        bytes = encode(bundle)?;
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

/// Scan only generated session directories, newest first, before joining them.
fn select_recordings(
    directory: &Path,
    now_ms: i64,
    raw_limit: usize,
    mut open: impl FnMut(&Segment) -> io::Result<session::Input>,
) -> (Vec<report::SessionRecording>, Vec<Omission>) {
    let mut directories: Vec<_> = fs::read_dir(directory.join("sessions"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(report::valid_session_name)
        })
        .map(|entry| entry.path())
        .collect();
    directories.sort_unstable();
    directories.reverse();
    let mut recordings = Vec::new();
    let mut omissions = Vec::new();
    let mut scanned = 0_usize;
    let mut considered = 0;
    for directory in directories {
        if considered == 2 || scanned >= raw_limit {
            break;
        }
        let Ok(segments) = session::list_segments(&directory) else {
            continue;
        };
        let mut selected = Vec::new();
        for segment in segments.into_iter().rev() {
            let Some(at) = segment_end(&segment) else {
                continue;
            };
            if !(0..=86_400_000).contains(&now_ms.saturating_sub(at)) {
                continue;
            }
            let size = open(&segment).and_then(|mut input| {
                let mut bytes = [0_u8; 16 * 1024];
                let mut size = 0_usize;
                loop {
                    match input.read(&mut bytes) {
                        Ok(0) => return Ok(size),
                        Ok(count) => {
                            size = size.saturating_add(count);
                            if size >= raw_limit.saturating_sub(scanned) {
                                return Ok(size);
                            }
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                        Err(error) => return Err(error),
                    }
                }
            });
            match size {
                Ok(size) => {
                    scanned = scanned.saturating_add(size);
                    selected.push(segment);
                }
                Err(_) => omissions.push(Omission::RecordingPrivacy),
            }
            if scanned >= raw_limit {
                break;
            }
        }
        if selected.is_empty() {
            continue;
        }
        considered += 1;
        let joined = session::join_segments(selected, |segment: &Segment| open(segment));
        if let Some(recording) = report::anonymized_recording(joined) {
            // The generated name was validated before the directory was opened.
            let name = directory
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            recordings.push(report::SessionRecording {
                session: name.to_owned(),
                recording,
            });
        } else {
            omissions.push(Omission::RecordingPrivacy);
        }
    }
    (recordings, omissions)
}

fn segment_end(segment: &Segment) -> Option<i64> {
    let modified = |path: &Path| -> Option<i64> {
        let at = fs::metadata(path)
            .ok()?
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_millis();
        i64::try_from(at).ok()
    };
    if segment.compressed {
        return modified(&segment.path);
    }
    let mut file = match File::open(&segment.path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut compressed = segment.path.as_os_str().to_owned();
            compressed.push(".gz");
            return modified(Path::new(&compressed));
        }
        Err(_) => return None,
    };
    let length = file.metadata().ok()?.len();
    let tail_length = length.min(16_384);
    file.seek(SeekFrom::Start(length.saturating_sub(tail_length)))
        .ok()?;
    let mut tail = Vec::new();
    file.take(tail_length).read_to_end(&mut tail).ok()?;
    let end = tail.iter().rposition(|byte| *byte == b'\n')?;
    let line = tail[..end]
        .split(|byte| *byte == b'\n')
        .rev()
        .find(|line| !line.is_empty())?;
    report::record_wall_ms(&serde_json::from_slice::<Record>(line).ok()?)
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
