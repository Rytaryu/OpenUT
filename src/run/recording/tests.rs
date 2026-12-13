//! Acceptance tests for the runtime's independent recording workers.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use openut_bridge::{Packet, Payload, TrackingState};
use openut_dongle::record::session::{list_segments, open_recording, open_snapshot};
use openut_dongle::record::{Device, EndReason, Note, RawReport, Record, RecordReader};
use openut_dongle::run::Stamp;
use openut_space::{AxisMap, BodyRotation};

use super::budget::Limits;
use super::cleanup::{FileOps, RealFiles};
use super::worker::{Config, Notice, mount_index};
use super::{CaptureItem, Recording};
use crate::run::pipeline::Pipeline;

const START_US: u64 = 10_000_000;
const START_WALL: i64 = 1_767_225_600_000;

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-record-worker-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn root(&self) -> PathBuf {
        self.0.join("OpenUT/dongle/sessions")
    }
    fn sessions(&self) -> Vec<PathBuf> {
        let mut folders: Vec<_> = fs::read_dir(self.root())
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        folders.sort();
        folders
    }
    fn lock(&self) -> File {
        fs::create_dir_all(self.root()).unwrap();
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root().join(".lock"))
            .unwrap();
        lock.try_lock().unwrap();
        lock
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn at(elapsed: u64) -> Stamp {
    Stamp {
        mono_us: START_US + elapsed,
        wall_ms: START_WALL + (elapsed / 1000) as i64,
    }
}
fn device() -> Device {
    Device {
        vid: 1,
        pid: 2,
        interface: 0,
        usage_page: 1,
        usage: 2,
    }
}
fn config() -> Config {
    Config {
        limits: Limits {
            segment_us: 600_000_000,
            segment_bytes: 64 * 1024,
            total_bytes: 4 * 1024 * 1024,
            footer_bytes: 512,
            resume_bytes: 4096,
            ..Limits::default()
        },
        capacity: 4096,
        finish_wait: Duration::from_secs(2),
        lock_wait: Duration::from_millis(100),
        lock_retry: Duration::from_millis(2),
        cleanup_interval: Duration::from_millis(20),
        space: Arc::new(|_| None),
        files: Arc::new(RealFiles),
        ..Config::default()
    }
}
fn report(elapsed: u64) -> RawReport {
    let stamp = at(elapsed);
    let mut pose = [0; 37];
    pose[20..22].copy_from_slice(&0x3c00_u16.to_le_bytes());
    pose[36] = 2;
    // Synthetic endpoint used only by the test, unrelated to any hardware.
    let mut bytes = vec![0x28, 0xa0, 0, 0, 0xa0, 0, 0, 0, 1, 0x10, 1, 37];
    bytes.extend(pose);
    RawReport {
        mono_us: stamp.mono_us,
        wall_ms: stamp.wall_ms,
        bytes,
    }
}
fn read(input: impl std::io::BufRead) -> (openut_dongle::record::Header, Vec<Record>) {
    let mut reader = RecordReader::new(input).unwrap();
    let header = reader.header().clone();
    let mut rows = Vec::new();
    while let Some(row) = reader.read_record().unwrap() {
        rows.push(row);
    }
    (header, rows)
}
fn wait(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "recording worker did not reach the expected state"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

// This is an IO-progress watchdog, not a product latency requirement. The
// receiver blocks for actual worker transitions and retains unrelated notices
// because the writer can resume between cleanup's generation update and notice.
fn wait_for_notice(
    receiver: &mpsc::Receiver<Notice>,
    observed: &mut Vec<Notice>,
    phase: &str,
    mut ready: impl FnMut(&Notice) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if observed.iter().any(&mut ready) {
            return;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "recording worker did not reach {phase}: timed out"
        );
        let notice = receiver.recv_timeout(remaining).unwrap_or_else(|error| {
            panic!("recording worker did not reach {phase}: {error}");
        });
        observed.push(notice);
    }
}

#[test]
fn notice_waits_retain_transitions_in_every_cross_worker_delivery_order() {
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let (sender, receiver) = mpsc::channel();
        for transition in order {
            let notice = match transition {
                0 => Notice::Paused(16_000),
                1 => Notice::Resumed(7),
                _ => Notice::Cleanup {
                    compressed: 0,
                    deleted: 1,
                    used: 1_000,
                    failed: 0,
                    kind: None,
                },
            };
            assert!(sender.send(notice).is_ok());
        }
        drop(sender);
        let mut observed = Vec::new();
        wait_for_notice(&receiver, &mut observed, "paused", |n| {
            matches!(n, Notice::Paused(_))
        });
        wait_for_notice(&receiver, &mut observed, "cleanup", |n| {
            matches!(n, Notice::Cleanup { deleted: 1, .. })
        });
        // The channel is disconnected. Success must retain the transition
        // even when Resumed precedes Cleanup or cleanup precedes Paused.
        wait_for_notice(&receiver, &mut observed, "resumed", |n| {
            matches!(n, Notice::Resumed(7))
        });
        assert_eq!(observed.len(), 3);
    }
}

#[test]
fn recording_without_settings_creates_a_session_and_same_second_restarts_get_distinct_names() {
    let directory = Directory::new();
    for suffix in ["20260101-000000", "20260101-000000-2"] {
        let mut recording =
            Recording::open_with(&directory.0, at(0), device(), false, config()).unwrap();
        recording.capture(&CaptureItem::Report(report(1_000_000)), 7);
        let notices = recording.finish_and_join(at(2_000_000), EndReason::Complete);
        assert!(notices.iter().any(|line| line.contains("記録を閉じました")));
        let session = directory.root().join(suffix);
        assert!(session.is_dir());
        assert_eq!(
            list_segments(&session).unwrap()[0]
                .path
                .file_name()
                .unwrap(),
            format!("{suffix}-001.jsonl").as_str()
        );
        let (header, rows) = read(open_recording(&session).unwrap());
        assert_eq!(header.started_wall_ms, START_WALL);
        assert_eq!(header.device, device());
        assert!(
            rows.iter()
                .any(|row| matches!(row, Record::Input(raw) if raw.mono_us == 1_000_000))
        );
        assert!(matches!(
            rows.last(),
            Some(Record::Footer {
                reports: 1,
                dropped_reports: Some(7),
                reason: EndReason::Complete,
                ..
            })
        ));
    }
    assert!(!directory.0.join("config.toml").exists());
}

#[test]
fn time_rotation_preserves_one_header_clock_and_cumulative_footer_counts() {
    let directory = Directory::new();
    let mut cfg = config();
    cfg.limits.segment_us = 2_000_000;
    let mut recording = Recording::open_with(&directory.0, at(0), device(), true, cfg).unwrap();
    for elapsed in [0, 1_000_000, 2_000_000, 3_000_000] {
        recording.capture(&CaptureItem::Report(report(elapsed)), 4);
    }
    recording.finish_and_join(at(4_000_000), EndReason::Complete);
    let folder = &directory.sessions()[0];
    let parts = list_segments(folder).unwrap();
    assert_eq!(parts.len(), 2);
    let mut first_header = None;
    let mut counts = Vec::new();
    for part in &parts {
        let (header, rows) = read(open_snapshot(&part.path).unwrap());
        if let Some(first) = &first_header {
            assert_eq!(first, &header);
        } else {
            first_header = Some(header);
        }
        assert!(!rows.iter().any(|row| matches!(
            row,
            Record::Note {
                text: Note::Duration,
                ..
            }
        )));
        let Record::Footer {
            reports,
            dropped_reports,
            ..
        } = rows.last().unwrap()
        else {
            panic!("closed segment footer");
        };
        assert_eq!(*dropped_reports, Some(4));
        counts.push(*reports);
    }
    assert_eq!(counts, [2, 4]);
    let (_, rows) = read(open_recording(folder).unwrap());
    let times: Vec<_> = rows
        .iter()
        .filter_map(|row| match row {
            Record::Input(raw) => Some(raw.mono_us),
            _ => None,
        })
        .collect();
    assert_eq!(times, [0, 1_000_000, 2_000_000, 3_000_000]);
    assert!(matches!(
        rows.last(),
        Some(Record::Footer {
            reports: 4,
            reason: EndReason::Complete,
            ..
        })
    ));
}

#[test]
fn byte_rotation_accounts_for_automatic_ticks_and_never_grows_a_segment_past_its_limit() {
    let directory = Directory::new();
    let (files, entered) = GateFiles::new();
    let release = ReleaseGate(files.clone());
    let mut cfg = config();
    cfg.limits.segment_bytes = 1024;
    cfg.limits.segment_us = u64::MAX;
    cfg.files = files;
    cfg.finish_wait = Duration::ZERO;
    let mut recording = Recording::open_with(&directory.0, at(0), device(), false, cfg).unwrap();
    entered.recv_timeout(Duration::from_secs(2)).unwrap();
    for n in 0..20 {
        recording.capture(&CaptureItem::Report(report(n * 1_000_000)), 0);
    }
    // Force the bounded shutdown to return while the writer still has queued input.
    let worker = recording.worker.take().unwrap();
    let notices = recording.finish(at(20_000_000), EndReason::Complete);
    assert!(notices.iter().any(|line| line.contains("待ち時間を過ぎた")));
    assert!(!worker.is_finished());
    drop(release);
    // File assertions require completed IO even when the shutdown deadline expires.
    worker.join().unwrap();
    let folder = &directory.sessions()[0];
    let parts = list_segments(folder).unwrap();
    assert!(parts.len() > 1);
    for part in parts {
        let mut bytes = Vec::new();
        open_snapshot(&part.path)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert!(bytes.len() <= 1024, "segment exceeded its byte limit");
    }
    let (_, rows) = read(open_recording(folder).unwrap());
    assert_eq!(
        rows.iter()
            .filter(|row| matches!(row, Record::Input(_)))
            .count(),
        20
    );
    assert_eq!(
        rows.iter()
            .filter(|row| matches!(row, Record::Tick { .. }))
            .count(),
        19
    );
    assert!(matches!(
        rows.last(),
        Some(Record::Footer {
            reports: 20,
            reason: EndReason::Complete,
            ..
        })
    ));
}

struct GateFiles {
    opened: Mutex<bool>,
    changed: Condvar,
    entered: Mutex<Option<mpsc::SyncSender<()>>>,
}
impl GateFiles {
    fn new() -> (Arc<Self>, mpsc::Receiver<()>) {
        let (send, receive) = mpsc::sync_channel(1);
        (
            Arc::new(Self {
                opened: Mutex::new(false),
                changed: Condvar::new(),
                entered: Mutex::new(Some(send)),
            }),
            receive,
        )
    }
    fn release(&self) {
        *self.opened.lock().unwrap() = true;
        self.changed.notify_all();
    }
}
impl FileOps for GateFiles {
    fn remove_file(&self, path: &Path) -> io::Result<()> {
        fs::remove_file(path)
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }
    fn write_observed(&self, _path: &Path) {
        if let Some(entered) = self.entered.lock().unwrap().take() {
            let _ = entered.send(());
        }
        let mut opened = self.opened.lock().unwrap();
        while !*opened {
            opened = self.changed.wait(opened).unwrap();
        }
    }
}
struct ReleaseGate(Arc<GateFiles>);
impl Drop for ReleaseGate {
    fn drop(&mut self) {
        self.0.release();
    }
}

#[test]
fn a_full_writer_queue_never_waits_and_records_the_exact_gap_before_later_input() {
    let directory = Directory::new();
    let (files, entered) = GateFiles::new();
    let release = ReleaseGate(files.clone());
    let mut cfg = config();
    cfg.capacity = 1;
    cfg.files = files;
    let mut recording = Recording::open_with(&directory.0, at(0), device(), false, cfg).unwrap();
    entered.recv_timeout(Duration::from_secs(2)).unwrap();
    let started = Instant::now();
    let mut attempted = 0_u128;
    for n in 0..100 {
        recording.capture(&CaptureItem::Report(report(n * 10_000)), 0);
        attempted += 1;
    }
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(recording.pending_gap > 0);
    drop(release);
    wait(|| {
        recording.capture(
            &CaptureItem::Report(report(2_000_000 + attempted as u64 * 10_000)),
            0,
        );
        attempted += 1;
        recording.pending_gap == 0
    });
    recording.finish_and_join(at(10_000_000), EndReason::Complete);
    let (_, rows) = read(open_recording(&directory.sessions()[0]).unwrap());
    let reports = rows
        .iter()
        .filter(|row| matches!(row, Record::Input(_)))
        .count() as u128;
    let gaps: u128 = rows
        .iter()
        .filter_map(|row| match row {
            Record::Note {
                text: Note::RecordGap(count),
                ..
            } => Some(*count),
            _ => None,
        })
        .sum();
    assert!(gaps > 0);
    assert_eq!(reports + gaps, attempted);
    let position = rows
        .iter()
        .position(|row| {
            matches!(
                row,
                Record::Note {
                    text: Note::RecordGap(_),
                    ..
                }
            )
        })
        .unwrap();
    assert!(matches!(rows.get(position + 1), Some(Record::Input(_))));
}

#[test]
fn items_received_while_waiting_for_the_recording_lock_are_kept() {
    let directory = Directory::new();
    let lock = directory.lock();
    let mut cfg = config();
    cfg.lock_wait = Duration::from_secs(1);
    let mut recording = Recording::open_with(&directory.0, at(0), device(), false, cfg).unwrap();
    for n in 0..3 {
        recording.capture(&CaptureItem::Report(report(n * 20_000)), 0);
    }
    drop(lock);
    recording.finish_and_join(at(1_000_000), EndReason::Complete);
    let (_, rows) = read(open_recording(&directory.sessions()[0]).unwrap());
    assert_eq!(
        rows.iter()
            .filter(|row| matches!(row, Record::Input(_)))
            .count(),
        3
    );
    assert!(!rows.iter().any(|row| matches!(
        row,
        Record::Note {
            text: Note::RecordGap(_),
            ..
        }
    )));
}

fn pipeline_trace(recording: Option<&mut Recording>) -> Vec<Packet> {
    let mut recording = recording;
    let mut pipeline = Pipeline::new(
        NonZeroU32::new(17).unwrap(),
        START_US,
        AxisMap::IDENTITY,
        BodyRotation::IDENTITY,
    )
    .with_identify_wait_ms(0);
    let mut packets = Vec::new();
    for n in 0..4 {
        let raw = report(n * 20_000);
        if let Some(recorder) = recording.as_deref_mut() {
            recorder.capture(&CaptureItem::Report(raw.clone()), 0);
        }
        packets.extend(pipeline.report(&raw, raw.mono_us + 100));
    }
    assert!(packets.iter().any(|packet| matches!(&packet.payload, Payload::Pose(pose) if pose.state == TrackingState::Tracked)));
    packets
}

#[test]
fn missing_destination_low_space_creation_failure_and_lock_timeout_do_not_change_positive_tracking()
{
    let expected = pipeline_trace(None);
    for condition in ["missing", "space", "create", "locked"] {
        let directory = Directory::new();
        let mut cfg = config();
        let mut local = directory.0.clone();
        let mut held_lock = None;
        match condition {
            "missing" => local = PathBuf::new(),
            "space" => cfg.space = Arc::new(|_| Some(0)),
            "create" => {
                local = directory.0.join("SYNTHETIC_PRIVATE_FOLDER");
                fs::write(&local, b"not a directory").unwrap();
            }
            "locked" => {
                held_lock = Some(directory.lock());
                cfg.lock_wait = Duration::from_millis(20);
            }
            _ => unreachable!(),
        }
        let mut recording = Recording::open_with(&local, at(0), device(), false, cfg).unwrap();
        assert_eq!(pipeline_trace(Some(&mut recording)), expected);
        let notices = recording.finish_and_join(at(1_000_000), EndReason::Complete);
        drop(held_lock);
        assert!(!notices.is_empty());
        for notice in &notices {
            assert!(!notice.contains("SYNTHETIC_PRIVATE_FOLDER"));
            assert!(!notice.contains(directory.0.to_string_lossy().as_ref()));
        }
        let joined = notices.join(" ");
        assert!(joined.contains(match condition {
            "missing" => "保存先が見つからない",
            "space" => "空きが少ない",
            "create" => "書き込めなかった",
            "locked" => "ほかの OpenUT",
            _ => unreachable!(),
        }));
    }
}

#[test]
fn finishing_a_stalled_writer_obeys_the_deadline_and_retains_its_lock_until_it_finishes() {
    let directory = Directory::new();
    let (files, entered) = GateFiles::new();
    let release = ReleaseGate(files.clone());
    let mut cfg = config();
    cfg.files = files;
    cfg.finish_wait = Duration::from_millis(25);
    let mut recording = Recording::open_with(&directory.0, at(0), device(), false, cfg).unwrap();
    entered.recv_timeout(Duration::from_secs(2)).unwrap();
    let worker = recording.worker.take().unwrap();
    let started = Instant::now();
    let notices = recording.finish(at(1_000_000), EndReason::Complete);
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(notices.iter().any(|line| line.contains("待ち時間を過ぎた")));
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(directory.root().join(".lock"))
        .unwrap();
    assert!(matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock)));
    drop(release);
    worker.join().unwrap();
    lock.try_lock().unwrap();
}

#[test]
fn the_most_specific_matching_mount_is_selected_without_crossing_path_components() {
    let mounts = [
        PathBuf::from("C:\\"),
        PathBuf::from("D:\\"),
        PathBuf::from("C:\\Users"),
        PathBuf::from("C:\\Users\\test"),
    ];
    assert_eq!(
        mount_index(Path::new("c:\\USERS\\test\\OpenUT"), &mounts),
        Some(3)
    );
    assert_eq!(
        mount_index(Path::new("C:\\Users\\testing"), &mounts),
        Some(2)
    );
    assert_eq!(mount_index(Path::new("D:\\OpenUT"), &mounts), Some(1));
    assert_eq!(mount_index(Path::new("E:\\OpenUT"), &mounts), None);
    assert_eq!(mount_index(Path::new("C:\\OpenUT"), &[]), None);
}

#[test]
fn shutdown_drains_pending_and_queued_reports_and_keeps_the_final_capture_drop_count() {
    let directory = Directory::new();
    let mut recording =
        Recording::open_with(&directory.0, at(0), device(), false, config()).unwrap();
    let stop = AtomicBool::new(false);
    let (sender, receiver) = mpsc::channel();
    sender.send(CaptureItem::Report(report(1_000_000))).unwrap();
    sender.send(CaptureItem::Report(report(2_000_000))).unwrap();
    drop(sender);
    crate::run::capture::drain_after_stop(
        &stop,
        &receiver,
        Some(CaptureItem::Report(report(0))),
        |item| {
            recording.capture(item, 0);
            Ok(())
        },
    )
    .unwrap();
    assert!(stop.load(Ordering::Relaxed));
    recording.set_dropped_reports(7);
    recording.finish_and_join(at(3_000_000), EndReason::Complete);
    let (_, rows) = read(open_recording(&directory.sessions()[0]).unwrap());
    let times: Vec<_> = rows
        .iter()
        .filter_map(|row| match row {
            Record::Input(raw) => Some(raw.mono_us),
            _ => None,
        })
        .collect();
    assert_eq!(times, [0, 1_000_000, 2_000_000]);
    assert!(matches!(
        rows.last(),
        Some(Record::Footer {
            reports: 3,
            dropped_reports: Some(7),
            ..
        })
    ));
}

struct BudgetFiles {
    root: PathBuf,
    limit: u64,
    deny_delete: AtomicBool,
    observations: AtomicUsize,
    scan_lock: Mutex<()>,
}
impl BudgetFiles {
    fn assert_size_within_limit(&self) {
        // Hold paths stable for this independent scan of the actual files.
        let _scan = self.scan_lock.lock().unwrap();
        let bytes = super::cleanup::scan_usage(&self.root).unwrap();
        assert!(bytes <= self.limit, "stored bytes exceeded the hard limit");
    }
}
impl FileOps for BudgetFiles {
    fn remove_file(&self, path: &Path) -> io::Result<()> {
        let _scan = self.scan_lock.lock().unwrap();
        if self.deny_delete.load(Ordering::Relaxed) {
            Err(io::ErrorKind::PermissionDenied.into())
        } else {
            fs::remove_file(path)
        }
    }
    fn remove_dir(&self, path: &Path) -> io::Result<()> {
        let _scan = self.scan_lock.lock().unwrap();
        fs::remove_dir(path)
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        let _scan = self.scan_lock.lock().unwrap();
        fs::rename(from, to)
    }
    fn write_observed(&self, _path: &Path) {
        self.assert_size_within_limit();
        self.observations.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn repeated_delete_failure_with_unknown_free_space_pauses_at_the_limit_and_resumes_with_a_gap() {
    let directory = Directory::new();
    let root = directory.root();
    let old = root.join("20251231-000000");
    fs::create_dir_all(&old).unwrap();
    fs::write(old.join("20251231-000000-001.jsonl"), vec![b'x'; 11_000]).unwrap();
    let legacy = directory.0.join("OpenUT/dongle/legacy.jsonl");
    fs::write(&legacy, b"leave unchanged").unwrap();
    let files = Arc::new(BudgetFiles {
        root: root.clone(),
        limit: 16_384,
        deny_delete: AtomicBool::new(true),
        observations: AtomicUsize::new(0),
        scan_lock: Mutex::new(()),
    });
    let mut cfg = config();
    cfg.limits.total_bytes = 16_384;
    cfg.limits.segment_bytes = 2048;
    cfg.limits.segment_us = 2_000_000;
    cfg.limits.resume_bytes = 4096;
    cfg.cleanup_interval = Duration::from_millis(10);
    cfg.files = files.clone();
    let mut recording = Recording::open_with(&directory.0, at(0), device(), false, cfg).unwrap();
    let expected = pipeline_trace(None);
    assert_eq!(pipeline_trace(Some(&mut recording)), expected);
    for n in 1..100 {
        recording.capture(&CaptureItem::Report(report(n * 1_000_000)), 0);
    }
    let mut notices = Vec::new();
    wait_for_notice(
        &recording.notices,
        &mut notices,
        "paused at the byte limit",
        |notice| matches!(notice, Notice::Paused(_)),
    );
    files.assert_size_within_limit();
    assert!(files.observations.load(Ordering::Relaxed) > 0);
    assert_eq!(pipeline_trace(Some(&mut recording)), expected);
    let current = root.join("20260101-000000");
    let before = list_segments(&current)
        .unwrap()
        .iter()
        .map(|part| part.number)
        .max()
        .unwrap();
    files.deny_delete.store(false, Ordering::Relaxed);
    wait_for_notice(
        &recording.notices,
        &mut notices,
        "cleanup with resume headroom",
        |notice| {
            matches!(notice, Notice::Cleanup { deleted, used, .. }
            if *deleted > 0 && *used <= 16_384 - 4096)
        },
    );
    // Cleanup has already advanced its generation and freed the reservation.
    // One normal idle input must be enough; repeated timed input used to mask
    // the ordering between Paused, cleanup and the generation baseline.
    recording.capture(&CaptureItem::Idle(at(200_000_000)), 0);
    assert_eq!(recording.pending_gap, 0);
    wait_for_notice(
        &recording.notices,
        &mut notices,
        "resumed after cleanup",
        |notice| matches!(notice, Notice::Resumed(gap) if *gap > 0),
    );
    recording.finish_and_join(at(201_000_000), EndReason::Complete);
    let parts = list_segments(&current).unwrap();
    let mut resumed_gap = false;
    for part in parts.into_iter().filter(|part| part.number > before) {
        let (_, rows) = read(open_snapshot(&part.path).unwrap());
        if matches!(rows.first(), Some(Record::Note { text: Note::RecordGap(count), .. }) if *count > 0)
        {
            resumed_gap = true;
        }
    }
    assert!(resumed_gap);
    assert_eq!(fs::read(legacy).unwrap(), b"leave unchanged");
    assert!(super::cleanup::scan_usage(&root).unwrap() <= 16_384);
}

struct FailingFiles {
    condition: &'static str,
    writes: AtomicUsize,
    flushes: AtomicUsize,
}
impl FileOps for FailingFiles {
    fn remove_file(&self, path: &Path) -> io::Result<()> {
        fs::remove_file(path)
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }
    fn before_write(&self, _path: &Path) -> io::Result<()> {
        if self.condition == "write" && self.writes.fetch_add(1, Ordering::Relaxed) == 1 {
            Err(io::ErrorKind::PermissionDenied.into())
        } else {
            Ok(())
        }
    }
    fn before_flush(&self, _path: &Path) -> io::Result<()> {
        if self.condition == "flush" && self.flushes.fetch_add(1, Ordering::Relaxed) == 1 {
            Err(io::ErrorKind::PermissionDenied.into())
        } else {
            Ok(())
        }
    }
    fn before_scan(&self, _path: &Path) -> io::Result<()> {
        if self.condition == "scan" {
            Err(io::ErrorKind::PermissionDenied.into())
        } else {
            Ok(())
        }
    }
}

#[test]
fn scan_write_and_flush_errors_keep_positive_tracking_and_try_a_read_error_footer() {
    let expected = pipeline_trace(None);
    for condition in ["scan", "write", "flush"] {
        let directory = Directory::new();
        let mut cfg = config();
        cfg.files = Arc::new(FailingFiles {
            condition,
            writes: AtomicUsize::new(0),
            flushes: AtomicUsize::new(0),
        });
        let mut recording =
            Recording::open_with(&directory.0, at(0), device(), false, cfg).unwrap();
        recording.capture(&CaptureItem::Report(report(1_000_000)), 0);
        assert_eq!(pipeline_trace(Some(&mut recording)), expected);
        let notices = recording.finish_and_join(at(2_000_000), EndReason::Complete);
        let expected_notice = if condition == "scan" {
            "保存先を読めない"
        } else {
            "書き込めなかった"
        };
        assert!(notices.iter().any(|line| line.contains(expected_notice)));
        if condition != "scan" {
            let (_, rows) = read(open_recording(&directory.sessions()[0]).unwrap());
            assert!(matches!(
                rows.last(),
                Some(Record::Footer {
                    reason: EndReason::ReadError,
                    ..
                })
            ));
        }
    }
}
