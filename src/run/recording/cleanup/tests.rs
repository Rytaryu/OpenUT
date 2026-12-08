use std::sync::Arc;

use flate2::read::GzDecoder;

use super::*;

struct Directory(PathBuf);

impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "openut-record-cleanup-{}-{number}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn segment(&self, session: &str, number: u64, bytes: &[u8]) -> PathBuf {
        let directory = self.0.join(session);
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join(format!("{session}-{number:03}.jsonl"));
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct ObservedFiles {
    root: PathBuf,
    limit: u64,
    deny_remove: AtomicBool,
    deny_partial: AtomicBool,
    deny_write: AtomicBool,
    interrupt_write: AtomicBool,
    deny_flush: AtomicBool,
    deny_scan: AtomicBool,
    deny_rename: bool,
    denied_path: Option<PathBuf>,
    observations: AtomicU64,
    stop_on_write: Option<Arc<AtomicBool>>,
}

impl ObservedFiles {
    fn new(root: &Path, limit: u64) -> Self {
        Self {
            root: root.to_owned(),
            limit,
            deny_remove: AtomicBool::new(false),
            deny_partial: AtomicBool::new(false),
            deny_write: AtomicBool::new(false),
            interrupt_write: AtomicBool::new(false),
            deny_flush: AtomicBool::new(false),
            deny_scan: AtomicBool::new(false),
            deny_rename: false,
            denied_path: None,
            observations: AtomicU64::new(0),
            stop_on_write: None,
        }
    }

    fn assert_accounted(&self, budget: &Budget) {
        let actual = scan_usage(&self.root).unwrap();
        assert!(actual <= self.limit, "stored files exceed their hard limit");
        assert_eq!(budget.used(), actual);
    }
}

impl FileOps for ObservedFiles {
    fn remove_file(&self, path: &Path) -> io::Result<()> {
        if self.deny_remove.load(Ordering::Relaxed)
            || self.denied_path.as_deref() == Some(path)
            || self.deny_partial.load(Ordering::Relaxed)
                && path
                    .extension()
                    .is_some_and(|extension| extension == "partial")
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        fs::remove_file(path)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        if self.deny_rename {
            Err(io::ErrorKind::PermissionDenied.into())
        } else {
            fs::rename(from, to)
        }
    }

    fn write_observed(&self, _path: &Path) {
        assert!(scan_usage(&self.root).unwrap() <= self.limit);
        self.observations.fetch_add(1, Ordering::Relaxed);
        if let Some(stop) = &self.stop_on_write {
            stop.store(true, Ordering::Relaxed);
        }
    }

    fn before_write(&self, _path: &Path) -> io::Result<()> {
        if self.interrupt_write.load(Ordering::Relaxed) {
            Err(io::ErrorKind::Interrupted.into())
        } else if self.deny_write.load(Ordering::Relaxed) {
            Err(io::ErrorKind::PermissionDenied.into())
        } else {
            Ok(())
        }
    }

    fn before_flush(&self, _path: &Path) -> io::Result<()> {
        if self.deny_flush.load(Ordering::Relaxed) {
            Err(io::ErrorKind::PermissionDenied.into())
        } else {
            Ok(())
        }
    }

    fn before_scan(&self, _path: &Path) -> io::Result<()> {
        if self.deny_scan.load(Ordering::Relaxed) {
            Err(io::ErrorKind::PermissionDenied.into())
        } else {
            Ok(())
        }
    }
}

fn limits(total: u64, segment: u64) -> Limits {
    Limits {
        total_bytes: total,
        segment_bytes: segment,
        ..Limits::default()
    }
}

fn pass(
    directory: &Directory,
    budget: &Budget,
    active: Option<&Path>,
    limits: Limits,
    files: &impl FileOps,
) -> CleanupStats {
    run_once(
        &directory.0,
        budget,
        active,
        SystemTime::now(),
        limits,
        &AtomicBool::new(false),
        files,
    )
}

#[test]
fn initial_scan_includes_partial_and_other_files_but_excludes_only_the_root_lock() {
    let directory = Directory::new();
    let path = directory.segment("20260101-000000", 1, &[1; 13]);
    fs::write(path.with_extension("jsonl.gz.partial"), [2; 17]).unwrap();
    fs::write(directory.0.join(".lock"), [0; 100]).unwrap();
    fs::write(directory.0.join("unrecognized"), [3; 19]).unwrap();
    fs::write(path.parent().unwrap().join(".lock"), [4; 23]).unwrap();
    assert_eq!(scan_usage(&directory.0).unwrap(), 13 + 17 + 19 + 23);
    assert!(scan_usage(&directory.0.join("missing")).is_err());
    assert!(scan_usage(&path).is_err());
}

#[cfg(unix)]
#[test]
fn initial_scan_does_not_follow_links_outside_the_managed_directory() {
    let directory = Directory::new();
    let outside = Directory::new();
    fs::write(outside.0.join("private"), [0; 1024]).unwrap();
    std::os::unix::fs::symlink(&outside.0, directory.0.join("linked")).unwrap();
    std::os::unix::fs::symlink(outside.0.join("private"), directory.0.join("linked-file")).unwrap();
    assert_eq!(scan_usage(&directory.0).unwrap(), 0);
}

#[test]
fn compression_uses_a_temporary_file_preserves_modification_time_and_returns_unused_bytes() {
    let directory = Directory::new();
    let bytes = vec![b'x'; 4096];
    let path = directory.segment("20260101-000000", 1, &bytes);
    let modified = SystemTime::now() - Duration::from_secs(123);
    OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let budget = Budget::new(scan_usage(&directory.0).unwrap(), 16384);
    let files = ObservedFiles::new(&directory.0, 16384);
    let stats = pass(&directory, &budget, None, limits(16384, 4096), &files);
    assert_eq!(stats.compressed, 1);
    assert_eq!(stats.deleted, 1);
    assert!(stats.failures.is_empty());
    assert!(!path.exists());
    assert!(!path.with_extension("jsonl.gz.partial").exists());
    let compressed = path.with_extension("jsonl.gz");
    assert_eq!(
        fs::metadata(&compressed).unwrap().modified().unwrap(),
        modified
    );
    let mut restored = Vec::new();
    GzDecoder::new(File::open(compressed).unwrap())
        .read_to_end(&mut restored)
        .unwrap();
    assert_eq!(restored, bytes);
    assert!(files.observations.load(Ordering::Relaxed) > 0);
    files.assert_accounted(&budget);
}

#[test]
fn preexisting_compressed_representation_only_removes_the_plain_duplicate() {
    let directory = Directory::new();
    let path = directory.segment("20260101-000000", 1, &[b'x'; 4096]);
    fs::write(path.with_extension("jsonl.gz"), [1; 100]).unwrap();
    let budget = Budget::new(scan_usage(&directory.0).unwrap(), 16384);
    let files = ObservedFiles::new(&directory.0, 16384);
    let stats = pass(&directory, &budget, None, limits(16384, 4096), &files);
    assert_eq!(stats.deleted, 1);
    assert_eq!(stats.compressed, 0);
    assert_eq!(budget.used(), 100);
    assert_eq!(files.observations.load(Ordering::Relaxed), 0);
    files.assert_accounted(&budget);
}

#[test]
fn an_unfinished_temporary_file_is_removed_before_a_new_compression_attempt() {
    let directory = Directory::new();
    let path = directory.segment("20260101-000000", 1, &[b'x'; 4096]);
    fs::write(path.with_extension("jsonl.gz.partial"), [2; 500]).unwrap();
    let budget = Budget::new(scan_usage(&directory.0).unwrap(), 16384);
    let files = ObservedFiles::new(&directory.0, 16384);
    let stats = pass(&directory, &budget, None, limits(16384, 4096), &files);
    assert_eq!(stats.compressed, 1);
    assert_eq!(stats.deleted, 2);
    assert!(stats.failures.is_empty());
    files.assert_accounted(&budget);
}

#[test]
fn failed_rename_keeps_the_source_and_returns_the_whole_removed_temp_reservation() {
    let directory = Directory::new();
    let path = directory.segment("20260101-000000", 1, &[b'x'; 4096]);
    let budget = Budget::new(4096, 16384);
    let mut files = ObservedFiles::new(&directory.0, 16384);
    files.deny_rename = true;
    let stats = pass(&directory, &budget, None, limits(16384, 4096), &files);
    assert_eq!(stats.compressed, 0);
    assert_eq!(stats.failures, [io::ErrorKind::PermissionDenied]);
    assert!(path.exists());
    assert!(!path.with_extension("jsonl.gz").exists());
    assert!(!path.with_extension("jsonl.gz.partial").exists());
    files.assert_accounted(&budget);
}

#[test]
fn failed_write_or_flush_preserves_the_source_and_removes_the_owned_temp() {
    for flush in [false, true] {
        let directory = Directory::new();
        let path = directory.segment("20260101-000000", 1, &[b'x'; 4096]);
        let budget = Budget::new(4096, 16384);
        let files = ObservedFiles::new(&directory.0, 16384);
        if flush {
            files.deny_flush.store(true, Ordering::Relaxed);
        } else {
            files.deny_write.store(true, Ordering::Relaxed);
        }
        let stats = pass(&directory, &budget, None, limits(16384, 4096), &files);
        assert_eq!(stats.compressed, 0);
        assert!(stats.failures.contains(&io::ErrorKind::PermissionDenied));
        assert!(path.exists());
        assert!(!path.with_extension("jsonl.gz").exists());
        assert!(!path.with_extension("jsonl.gz.partial").exists());
        files.assert_accounted(&budget);
    }
}

#[test]
fn a_failed_cleanup_scan_does_not_change_existing_usage() {
    let directory = Directory::new();
    let path = directory.segment("20260101-000000", 1, &[b'x'; 4096]);
    let budget = Budget::new(4096, 16384);
    let files = ObservedFiles::new(&directory.0, 16384);
    files.deny_scan.store(true, Ordering::Relaxed);
    let stats = pass(&directory, &budget, None, limits(16384, 4096), &files);
    assert_eq!(stats.failures, [io::ErrorKind::PermissionDenied]);
    assert_eq!(stats.used, 4096);
    assert!(path.exists());
    files.assert_accounted(&budget);
}

#[test]
fn rename_success_followed_by_failed_source_deletion_keeps_both_files_charged() {
    let directory = Directory::new();
    let path = directory.segment("20260101-000000", 1, &[b'x'; 4096]);
    let budget = Budget::new(4096, 16384);
    let mut files = ObservedFiles::new(&directory.0, 16384);
    files.denied_path = Some(path.clone());
    let stats = pass(&directory, &budget, None, limits(16384, 4096), &files);
    assert_eq!(stats.compressed, 1);
    assert_eq!(stats.deleted, 0);
    assert_eq!(stats.failures, [io::ErrorKind::PermissionDenied]);
    assert!(path.exists());
    assert!(path.with_extension("jsonl.gz").exists());
    assert!(budget.used() > 4096);
    files.assert_accounted(&budget);
    let next = pass(&directory, &budget, None, limits(16384, 4096), &files);
    assert_eq!(next.compressed, 0);
    files.assert_accounted(&budget);
    let real = RealFiles;
    pass(&directory, &budget, None, limits(16384, 4096), &real);
    assert!(!path.exists());
    files.assert_accounted(&budget);
}

fn incompressible_bytes(length: usize) -> Vec<u8> {
    let mut state = 0x1234_5678_u32;
    (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect()
}

#[test]
fn failed_compression_and_failed_temp_deletion_retain_only_the_actual_temp_bytes() {
    let directory = Directory::new();
    let path = directory.segment("20260101-000000", 1, &incompressible_bytes(4096));
    let budget = Budget::new(4096, 16384);
    let files = ObservedFiles::new(&directory.0, 16384);
    files.deny_partial.store(true, Ordering::Relaxed);
    let stats = pass(&directory, &budget, None, limits(16384, 4096), &files);
    assert_eq!(stats.compressed, 0);
    assert!(stats.failures.contains(&io::ErrorKind::StorageFull));
    assert!(stats.failures.contains(&io::ErrorKind::PermissionDenied));
    let partial = path.with_extension("jsonl.gz.partial");
    assert!(partial.exists());
    assert_eq!(budget.used(), 4096 + fs::metadata(partial).unwrap().len());
    files.assert_accounted(&budget);
    files.deny_partial.store(false, Ordering::Relaxed);
    pass(&directory, &budget, None, limits(16384, 4096), &files);
    assert_eq!(budget.used(), 4096);
    assert!(path.exists());
    assert!(!path.with_extension("jsonl.gz.partial").exists());
    files.assert_accounted(&budget);
}

#[test]
fn compression_without_reserved_space_does_not_create_a_temporary_file() {
    let directory = Directory::new();
    let path = directory.segment("20260101-000000", 1, &[b'x'; 4096]);
    fs::write(directory.0.join("unrecognized"), [0; 4096]).unwrap();
    let budget = Budget::new(8192, 8200);
    let files = ObservedFiles::new(&directory.0, 8200);
    files.deny_remove.store(true, Ordering::Relaxed);
    let stats = pass(&directory, &budget, None, limits(8200, 1024), &files);
    assert_eq!(stats.compressed, 0);
    assert_eq!(files.observations.load(Ordering::Relaxed), 0);
    assert!(path.exists());
    assert!(!path.with_extension("jsonl.gz.partial").exists());
    files.assert_accounted(&budget);
}

#[test]
fn deletion_skips_a_failed_oldest_file_and_never_removes_the_active_segment() {
    let directory = Directory::new();
    let oldest = directory.segment("20260101-000000", 1, &[b'a'; 600]);
    let next = directory.segment("20260102-000000", 1, &[b'b'; 600]);
    let active = directory.segment("20260103-000000", 1, &[b'c'; 600]);
    let budget = Budget::new(1800, 2048);
    let mut files = ObservedFiles::new(&directory.0, 2048);
    files.denied_path = Some(oldest.clone());
    let stats = pass(
        &directory,
        &budget,
        Some(&active),
        limits(2048, 512),
        &files,
    );
    assert!(oldest.exists());
    assert!(!next.exists());
    assert!(active.exists());
    assert!(!active.with_extension("jsonl.gz").exists());
    assert_eq!(stats.deleted, 1);
    files.assert_accounted(&budget);
}

#[test]
fn numeric_segment_order_preserves_newer_segments_after_three_digits() {
    let directory = Directory::new();
    let old = directory.segment("20260101-000000", 999, &[b'a'; 100]);
    let later = directory.segment("20260101-000000", 1000, &[b'b'; 100]);
    let active = directory.segment("20260101-000000", 1001, &[b'c'; 100]);
    let budget = Budget::new(300, 400);
    let files = ObservedFiles::new(&directory.0, 400);
    pass(&directory, &budget, Some(&active), limits(400, 75), &files);
    assert!(!old.exists());
    assert!(later.with_extension("jsonl.gz").exists());
    assert!(active.exists());
    files.assert_accounted(&budget);
}

#[test]
fn an_already_stopped_cleanup_does_not_open_the_directory() {
    let directory = Directory::new();
    let budget = Budget::new(71, 100);
    let stats = run_once(
        &directory.0.join("missing"),
        &budget,
        None,
        SystemTime::now(),
        Limits::default(),
        &AtomicBool::new(true),
        &RealFiles,
    );
    assert_eq!(stats.used, 71);
    assert!(stats.failures.is_empty());
}

#[test]
fn expiry_removes_old_segments_and_empty_folders_but_not_the_active_file() {
    let directory = Directory::new();
    let old = directory.segment("20260101-000000", 1, &[b'a'; 100]);
    let active = directory.segment("20260102-000000", 1, &[b'b'; 100]);
    let now = SystemTime::now();
    for path in [&old, &active] {
        OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(now - Duration::from_secs(8 * 24 * 60 * 60))
            .unwrap();
    }
    let manual = directory
        .0
        .parent()
        .unwrap()
        .join(format!("manual-record-{}.jsonl", std::process::id()));
    fs::write(&manual, b"manual").unwrap();
    let budget = Budget::new(200, 16384);
    let files = ObservedFiles::new(&directory.0, 16384);
    let stats = run_once(
        &directory.0,
        &budget,
        Some(&active),
        now,
        limits(16384, 4096),
        &AtomicBool::new(false),
        &files,
    );
    assert_eq!(stats.deleted, 1);
    assert!(!old.parent().unwrap().exists());
    assert!(active.exists());
    assert_eq!(fs::read(&manual).unwrap(), b"manual");
    let _ = fs::remove_file(manual);
    files.assert_accounted(&budget);
}

#[test]
fn stopping_during_compression_removes_the_partial_and_keeps_the_source() {
    let directory = Directory::new();
    let bytes = vec![b'x'; 2 * COPY_BYTES];
    let path = directory.segment("20260101-000000", 1, &bytes);
    let budget = Budget::new(2 * COPY_BYTES as u64, 4 * COPY_BYTES as u64);
    let stop = Arc::new(AtomicBool::new(false));
    let mut files = ObservedFiles::new(&directory.0, 4 * COPY_BYTES as u64);
    files.stop_on_write = Some(stop.clone());
    let budget = Arc::new(budget);
    let files = Arc::new(files);
    let root = directory.0.clone();
    let task_budget = Arc::clone(&budget);
    let task_stop = Arc::clone(&stop);
    let task_files = Arc::clone(&files);
    let (done, complete) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let stats = run_once(
            &root,
            &task_budget,
            None,
            SystemTime::now(),
            limits(4 * COPY_BYTES as u64, COPY_BYTES as u64),
            &task_stop,
            &*task_files,
        );
        let _ = done.send(stats);
    });
    let stats = complete
        .recv_timeout(Duration::from_secs(2))
        .expect("cleanup must not retry a planned stop indefinitely");
    worker.join().unwrap();
    assert!(stop.load(Ordering::Relaxed));
    assert_eq!(stats.compressed, 0);
    assert!(stats.failures.is_empty());
    assert!(path.exists());
    assert!(!path.with_extension("jsonl.gz").exists());
    assert!(!path.with_extension("jsonl.gz.partial").exists());
    files.assert_accounted(&budget);
}

#[test]
fn write_all_does_not_retry_an_already_stopped_or_interrupted_writer() {
    for stopped in [false, true] {
        let directory = Directory::new();
        let path = directory.0.join("temporary");
        let file = File::create(&path).unwrap();
        let ops = ObservedFiles::new(&directory.0, 4096);
        ops.interrupt_write.store(!stopped, Ordering::Relaxed);
        let (done, complete) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let written = AtomicU64::new(0);
            let stop = AtomicBool::new(stopped);
            let mut output = CompressionFile {
                file,
                path: &path,
                limit: 4096,
                written: &written,
                stopped: &stop,
                ops: &ops,
                failed: false,
            };
            let first = output.write_all(b"input").map_err(|error| error.kind());
            let second = output.write_all(b"input").map_err(|error| error.kind());
            let _ = done.send((first, second));
        });
        let (first, second) = complete
            .recv_timeout(Duration::from_secs(2))
            .expect("write_all must receive a terminal error");
        worker.join().unwrap();
        assert_eq!(first, Err(io::ErrorKind::ConnectionAborted));
        assert_eq!(second, Err(io::ErrorKind::ConnectionAborted));
        assert_eq!(scan_usage(&directory.0).unwrap(), 0);
    }
}
