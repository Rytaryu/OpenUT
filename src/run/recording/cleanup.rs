//! Housekeeping of completed segments; the caller holds the recording lock.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use flate2::Compression;
use flate2::write::GzEncoder;

use super::budget::{Budget, Limits};

const COPY_BYTES: usize = 1024 * 1024;

pub(super) trait FileOps: Send + Sync {
    fn remove_file(&self, path: &Path) -> io::Result<()>;
    fn remove_dir(&self, path: &Path) -> io::Result<()> {
        fs::remove_dir(path)
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn before_write(&self, _path: &Path) -> io::Result<()> {
        Ok(())
    }
    fn before_flush(&self, _path: &Path) -> io::Result<()> {
        Ok(())
    }
    fn before_scan(&self, _path: &Path) -> io::Result<()> {
        Ok(())
    }
    fn write_observed(&self, _path: &Path) {}
}

pub(super) struct RealFiles;

impl FileOps for RealFiles {
    fn remove_file(&self, path: &Path) -> io::Result<()> {
        fs::remove_file(path)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct CleanupStats {
    pub compressed: usize,
    pub deleted: usize,
    pub failures: Vec<io::ErrorKind>,
    pub used: u64,
}

/// Count every regular file below the managed root, including abandoned temps.
/// Directory links are never traversed and only the root lock is excluded.
pub(super) fn scan_usage(root: &Path) -> io::Result<u64> {
    fn visit(path: &Path, lock: &Path) -> io::Result<u64> {
        let mut total = 0_u64;
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let path = entry.path();
            if path == lock {
                continue;
            }
            let metadata = fs::symlink_metadata(&path)?;
            let length = if metadata.is_dir() {
                visit(&path, lock)?
            } else if metadata.is_file() {
                metadata.len()
            } else {
                continue;
            };
            total = total
                .checked_add(length)
                .ok_or(io::ErrorKind::InvalidData)?;
        }
        Ok(total)
    }
    visit(root, &root.join(".lock")).map_err(|error| error.kind().into())
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Kind {
    Partial,
    Plain,
    Gzip,
}

struct Segment {
    path: PathBuf,
    session: String,
    number: u64,
    kind: Kind,
    bytes: u64,
    modified: SystemTime,
}

fn segment_kind(session: &str, name: &str) -> Option<(u64, Kind)> {
    let rest = name.strip_prefix(session)?.strip_prefix('-')?;
    let (number, kind) = if let Some(number) = rest.strip_suffix(".jsonl.gz.partial") {
        (number, Kind::Partial)
    } else if let Some(number) = rest.strip_suffix(".jsonl.gz") {
        (number, Kind::Gzip)
    } else {
        (rest.strip_suffix(".jsonl")?, Kind::Plain)
    };
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((number.parse().ok()?, kind))
}

fn segments(root: &Path, failures: &mut Vec<io::ErrorKind>, stop: &AtomicBool) -> Vec<Segment> {
    let folders = match fs::read_dir(root) {
        Ok(folders) => folders,
        Err(error) => {
            failures.push(error.kind());
            return Vec::new();
        }
    };
    let mut result = Vec::new();
    for folder in folders {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let folder = match folder {
            Ok(folder) => folder,
            Err(error) => {
                failures.push(error.kind());
                continue;
            }
        };
        match folder.file_type() {
            Ok(kind) if kind.is_dir() => {}
            Ok(_) => continue,
            Err(error) => {
                failures.push(error.kind());
                continue;
            }
        }
        let Some(session) = folder.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let entries = match fs::read_dir(folder.path()) {
            Ok(entries) => entries,
            Err(error) => {
                failures.push(error.kind());
                continue;
            }
        };
        for entry in entries {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    failures.push(error.kind());
                    continue;
                }
            };
            let name = entry.file_name();
            let Some((number, kind)) = name.to_str().and_then(|name| segment_kind(&session, name))
            else {
                continue;
            };
            let metadata = match fs::symlink_metadata(entry.path()) {
                Ok(metadata) if metadata.is_file() => metadata,
                Ok(_) => continue,
                Err(error) => {
                    failures.push(error.kind());
                    continue;
                }
            };
            let modified = match metadata.modified() {
                Ok(modified) => modified,
                Err(error) => {
                    failures.push(error.kind());
                    continue;
                }
            };
            result.push(Segment {
                path: entry.path(),
                session: session.clone(),
                number,
                kind,
                bytes: metadata.len(),
                modified,
            });
        }
    }
    result.sort_by(|a, b| (&a.session, a.number, a.kind).cmp(&(&b.session, b.number, b.kind)));
    result
}

fn remove(
    segment: &Segment,
    budget: &Budget,
    ops: &(impl FileOps + ?Sized),
    stats: &mut CleanupStats,
) -> bool {
    match ops.remove_file(&segment.path) {
        Ok(()) => {
            budget.release(segment.bytes);
            stats.deleted += 1;
            true
        }
        Err(error) => {
            stats.failures.push(error.kind());
            false
        }
    }
}

struct CompressionFile<'a, O: FileOps + ?Sized> {
    file: File,
    path: &'a Path,
    limit: u64,
    written: &'a AtomicU64,
    stopped: &'a AtomicBool,
    ops: &'a O,
    failed: bool,
}

impl<O: FileOps + ?Sized> Write for CompressionFile<'_, O> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.failed || self.stopped.load(Ordering::Relaxed) {
            self.failed = true;
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        if self
            .written
            .load(Ordering::Relaxed)
            .checked_add(bytes.len() as u64)
            .is_none_or(|next| next >= self.limit)
        {
            self.failed = true;
            return Err(io::ErrorKind::StorageFull.into());
        }
        if let Err(error) = self.ops.before_write(self.path) {
            self.failed = true;
            return Err(terminal_write_error(error));
        }
        let count = match self.file.write(bytes) {
            Ok(count) => count,
            Err(error) => {
                self.failed = true;
                return Err(terminal_write_error(error));
            }
        };
        self.written.fetch_add(count as u64, Ordering::Relaxed);
        self.ops.write_observed(self.path);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.ops.before_flush(self.path)?;
        self.file.flush()
    }
}

fn terminal_write_error(error: io::Error) -> io::Error {
    if error.kind() == io::ErrorKind::Interrupted {
        io::ErrorKind::ConnectionAborted.into()
    } else {
        error
    }
}

fn compress(
    segment: &Segment,
    budget: &Budget,
    stop: &AtomicBool,
    ops: &(impl FileOps + ?Sized),
    stats: &mut CleanupStats,
) -> bool {
    let target = segment.path.with_extension("jsonl.gz");
    let partial = segment.path.with_extension("jsonl.gz.partial");
    // A previous successful rename owns the compressed representation already.
    if target.exists() || partial.exists() || segment.bytes == 0 {
        return false;
    }
    let mut source = match File::open(&segment.path) {
        Ok(source) => source,
        Err(error) => {
            stats.failures.push(error.kind());
            return false;
        }
    };
    if !budget.try_reserve(segment.bytes) {
        return false;
    }
    let file = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)
    {
        Ok(file) => file,
        Err(error) => {
            budget.release(segment.bytes);
            stats.failures.push(error.kind());
            return false;
        }
    };
    let written = AtomicU64::new(0);
    let result: io::Result<u64> = (|| {
        let output = CompressionFile {
            file,
            path: &partial,
            limit: segment.bytes,
            written: &written,
            stopped: stop,
            ops,
            failed: false,
        };
        let mut encoder = GzEncoder::new(output, Compression::default());
        let mut bytes = vec![0; COPY_BYTES];
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            let count = source.read(&mut bytes)?;
            if count == 0 {
                break;
            }
            encoder.write_all(&bytes[..count])?;
        }
        let mut output = encoder.finish()?;
        output.flush()?;
        let length = output.file.metadata()?.len();
        output.file.set_modified(segment.modified)?;
        drop(output);
        if stop.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        ops.rename(&partial, &target)?;
        Ok(length)
    })();
    drop(source);
    match result {
        Ok(length) => {
            budget.release(segment.bytes.saturating_sub(length));
            stats.compressed += 1;
            remove(segment, budget, ops, stats)
        }
        Err(error) => {
            if !stop.load(Ordering::Relaxed) {
                stats.failures.push(error.kind());
            }
            match ops.remove_file(&partial) {
                Ok(()) => budget.release(segment.bytes),
                Err(error) => {
                    stats.failures.push(error.kind());
                    // Keep every byte still on disk charged, but not the unused
                    // portion of the maximum temporary-file reservation.
                    if let Ok(metadata) = fs::metadata(&partial) {
                        budget.release(segment.bytes.saturating_sub(metadata.len()));
                    }
                }
            }
            false
        }
    }
}

/// The active-path mutex is held by the caller through this pass. Only the
/// recording worker mutates it; the tracking input producer never takes it.
pub(super) fn run_once(
    root: &Path,
    budget: &Budget,
    active: Option<&Path>,
    now: SystemTime,
    limits: Limits,
    stop: &AtomicBool,
    ops: &(impl FileOps + ?Sized),
) -> CleanupStats {
    if stop.load(Ordering::Relaxed) {
        return CleanupStats {
            used: budget.used(),
            ..CleanupStats::default()
        };
    }
    let mut stats = CleanupStats::default();
    if let Err(error) = ops.before_scan(root) {
        stats.failures.push(error.kind());
        stats.used = budget.used();
        return stats;
    }
    let candidates = segments(root, &mut stats.failures, stop);
    let paths: BTreeSet<_> = candidates.iter().map(|entry| entry.path.clone()).collect();
    let mut deleted = BTreeSet::new();
    let eligible = |entry: &Segment| active != Some(entry.path.as_path());
    for entry in &candidates {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let duplicate =
            entry.kind == Kind::Plain && paths.contains(&entry.path.with_extension("jsonl.gz"));
        if eligible(entry)
            && (entry.kind == Kind::Partial || duplicate)
            && remove(entry, budget, ops, &mut stats)
        {
            deleted.insert(entry.path.clone());
        }
    }
    for entry in &candidates {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if eligible(entry)
            && !deleted.contains(&entry.path)
            && now
                .duration_since(entry.modified)
                .is_ok_and(|age| age > Duration::from_millis(limits.retention_ms))
            && remove(entry, budget, ops, &mut stats)
        {
            deleted.insert(entry.path.clone());
        }
    }
    for entry in &candidates {
        if stop.load(Ordering::Relaxed) || budget.used() <= limits.cleanup_target() {
            break;
        }
        if eligible(entry)
            && !deleted.contains(&entry.path)
            && remove(entry, budget, ops, &mut stats)
        {
            deleted.insert(entry.path.clone());
        }
    }
    for entry in &candidates {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if entry.kind == Kind::Plain
            && eligible(entry)
            && !deleted.contains(&entry.path)
            && compress(entry, budget, stop, ops, &mut stats)
        {
            deleted.insert(entry.path.clone());
        }
    }
    if !stop.load(Ordering::Relaxed)
        && let Ok(folders) = fs::read_dir(root)
    {
        for folder in folders.flatten() {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            if folder.file_type().is_ok_and(|kind| kind.is_dir())
                && fs::read_dir(folder.path()).is_ok_and(|mut entries| entries.next().is_none())
                && let Err(error) = ops.remove_dir(&folder.path())
            {
                stats.failures.push(error.kind());
            }
        }
    }
    stats.used = budget.used();
    stats
}

#[cfg(test)]
mod tests;
