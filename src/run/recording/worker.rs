//! Filesystem work stays outside the input/tracking loop.
use super::SessionName;
use super::budget::{Budget, Limits};
use super::cleanup::{self, FileOps};
use crate::motion_record::{self as motion, Row as MotionRow};
use openut_core::time::{LogTime, UtcOffset};
use openut_dongle::decode::{Decoder, DongleEvent};
use openut_dongle::record::{
    Device, EndReason, Header, Mode, Note, RawReport, Record, RecordWriter,
};
use openut_dongle::run::Stamp;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

const TICK_US: u64 = 1_000_000;
type Space = Arc<dyn Fn(&Path) -> Option<u64> + Send + Sync>;
#[derive(Clone)]
pub(crate) struct Config {
    pub motion: Option<MotionConfig>,
    pub cleanup_only: bool,
    pub limits: Limits,
    pub capacity: usize,
    pub finish_wait: Duration,
    pub lock_wait: Duration,
    pub lock_retry: Duration,
    pub cleanup_interval: Duration,
    pub minimum_space: u64,
    pub space: Space,
    pub files: Arc<dyn FileOps>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            motion: None,
            cleanup_only: false,
            limits: Limits::default(),
            capacity: 16_384,
            finish_wait: Duration::from_secs(5),
            lock_wait: Duration::from_secs(10),
            lock_retry: Duration::from_secs(1),
            cleanup_interval: Duration::from_secs(60),
            minimum_space: 1024 * 1024 * 1024,
            space: Arc::new(free_space),
            files: Arc::new(cleanup::RealFiles),
        }
    }
}
#[derive(Clone)]
pub(crate) struct MotionConfig {
    pub settings: motion::Settings,
    pub initial_space: motion::Space,
    pub dongle_session: Option<SessionName>,
}
pub(crate) struct Finish {
    pub at: Stamp,
    pub reason: EndReason,
    pub gap: u64,
}
pub(crate) enum Input {
    Report(RawReport),
    Idle(Stamp),
    Motion(MotionRow, Stamp),
}
impl Input {
    fn at(&self) -> Stamp {
        match self {
            Self::Report(r) => Stamp {
                mono_us: r.mono_us,
                wall_ms: r.wall_ms,
            },
            Self::Idle(s) | Self::Motion(_, s) => *s,
        }
    }
}
pub(crate) struct Message {
    pub input: Input,
    pub gap: u64,
}
pub(crate) enum Notice {
    Missing,
    Scan(io::ErrorKind),
    Busy,
    LowSpace(u64),
    Write(io::ErrorKind),
    Started(String),
    Closed(u64),
    MotionClosed(u64, u64),
    Paused(u64),
    Resumed(u64),
    Cleanup {
        compressed: usize,
        deleted: usize,
        used: u64,
        failed: usize,
        kind: Option<io::ErrorKind>,
    },
}
impl Notice {
    pub fn line(self) -> String {
        match self {
            Self::Missing => "記録の保存先が見つからないため、記録を取りません。".to_owned(),
            Self::Scan(k) => format!("記録の保存先を読めないため、記録を取りません（{k:?}）。"),
            Self::Busy => "ほかの OpenUT が記録しているため、記録を取りません。".to_owned(),
            Self::LowSpace(n) => format!(
                "ディスクの空きが少ないため、記録を止めました（空き {} MB）。",
                n / 1_000_000
            ),
            Self::Write(k) => format!("記録を書き込めなかったため、記録を止めました（{k:?}）。"),
            Self::Started(n) => format!("記録を始めました（sessions\\{n}）。"),
            Self::MotionClosed(n, gaps) => {
                format!("動きの記録を閉じました（セグメント {n} 個、入らなかった項目 {gaps} 件）。")
            }
            Self::Closed(n) => format!("記録を閉じました（セグメント {n} 個）。"),
            Self::Paused(n) => format!(
                "古い記録を消せず、記録の保存先が上限に達したため、記録を一時止めました（使用量 {} MB）。",
                n / 1_000_000
            ),
            Self::Resumed(n) => format!("記録を再開しました（入らなかった項目 {n} 件）。"),
            Self::Cleanup {
                compressed,
                deleted,
                used,
                failed,
                kind,
            } => {
                let kind = kind.map_or_else(String::new, |kind| format!("、種類 {kind:?}"));
                format!(
                    "記録を片づけました（圧縮 {compressed} 個、削除 {deleted} 個、使用量 {} MB、扱えなかったファイル {failed} 個{kind}）。",
                    used / 1_000_000
                )
            }
        }
    }
}
pub(crate) struct Args {
    pub session_name: SessionName,
    pub local: PathBuf,
    pub at: Stamp,
    pub device: Device,
    pub hub: bool,
    pub receiver: Receiver<Message>,
    pub notices: Sender<Notice>,
    pub ending: Arc<Mutex<Finish>>,
    pub cleanup_stop: Arc<AtomicBool>,
    pub dropped: Arc<AtomicU64>,
    pub config: Config,
}

pub(crate) fn run(args: Args) {
    run_inner(&args);
    args.session_name.complete();
}
fn run_inner(args: &Args) {
    if args.local.as_os_str().is_empty() {
        let _ = args.notices.send(Notice::Missing);
        return;
    }
    let root = if args.config.motion.is_some() {
        args.local.join("OpenUT").join("motion")
    } else {
        args.local.join("OpenUT").join("dongle").join("sessions")
    };
    if args.config.motion.is_some() {
        match fs::symlink_metadata(&root) {
            Ok(metadata) if !metadata.is_dir() || metadata.file_type().is_symlink() => {
                let _ = args.notices.send(Notice::Scan(io::ErrorKind::InvalidData));
                return;
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound && args.config.cleanup_only => {
                return;
            }
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                let _ = args.notices.send(Notice::Scan(error.kind()));
                return;
            }
            Err(_) => {}
        }
    }
    let setup = || -> io::Result<File> {
        fs::create_dir_all(&root)?;
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join(".lock"))
    };
    let lock = match setup() {
        Ok(file) => file,
        Err(e) => {
            let _ = args.notices.send(Notice::Write(e.kind()));
            return;
        }
    };
    let deadline = Instant::now() + args.config.lock_wait;
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => thread::sleep(
                args.config
                    .lock_retry
                    .min(deadline.saturating_duration_since(Instant::now())),
            ),
            Err(fs::TryLockError::WouldBlock) => {
                let _ = args.notices.send(Notice::Busy);
                return;
            }
            Err(fs::TryLockError::Error(e)) => {
                let _ = args.notices.send(Notice::Write(e.kind()));
                return;
            }
        }
    }
    let used = match args
        .config
        .files
        .before_scan(&root)
        .and_then(|()| cleanup::scan_usage(&root))
    {
        Ok(n) => n,
        Err(e) => {
            let _ = args.notices.send(Notice::Scan(e.kind()));
            return;
        }
    };
    let budget = Arc::new(Budget::new(used, args.config.limits.total_bytes));
    if args.config.cleanup_only {
        let stats = cleanup::run_once(
            &root,
            &budget,
            None,
            SystemTime::now(),
            args.config.limits,
            &AtomicBool::new(false),
            &*args.config.files,
        );
        let _ = args.notices.send(Notice::Cleanup {
            compressed: stats.compressed,
            deleted: stats.deleted,
            used: stats.used,
            failed: stats.failures.len(),
            kind: stats.failures.first().copied(),
        });
        return;
    }
    let active = Arc::new(Mutex::new(None));
    let lock = Arc::new(lock);
    let cleaner = match Cleaner::start(
        root.clone(),
        Arc::clone(&budget),
        Arc::clone(&active),
        Arc::clone(&lock),
        args,
    ) {
        Ok(c) => c,
        Err(e) => {
            let _ = args.notices.send(Notice::Write(e.kind()));
            return;
        }
    };
    if let Err(e) = record(&root, &budget, &active, &cleaner, args) {
        let _ = args.notices.send(Notice::Write(e.kind()));
    }
    cleaner.finish();
}

struct Cleaner {
    sender: SyncSender<()>,
    generation: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
impl Cleaner {
    fn start(
        root: PathBuf,
        budget: Arc<Budget>,
        active: Arc<Mutex<Option<PathBuf>>>,
        lock: Arc<File>,
        args: &Args,
    ) -> io::Result<Self> {
        let (sender, receiver) = mpsc::sync_channel(1);
        let generation = Arc::new(AtomicU64::new(0));
        let completed = Arc::clone(&generation);
        let stop = Arc::clone(&args.cleanup_stop);
        let stopping = Arc::clone(&stop);
        let config = args.config.clone();
        let notices = args.notices.clone();
        let thread = thread::Builder::new()
            .name("openut-record-cleanup".to_owned())
            .spawn(move || {
                let _lock = lock;
                let mut last = None;
                loop {
                    if stopping.load(Ordering::Relaxed) {
                        break;
                    }
                    // Only IO workers acquire this guard. Keeping it for the pass
                    // prevents rotation from making a new active file a candidate.
                    let current = active.lock().unwrap_or_else(|e| e.into_inner());
                    let stats = cleanup::run_once(
                        &root,
                        &budget,
                        current.as_deref(),
                        SystemTime::now(),
                        config.limits,
                        &stopping,
                        &*config.files,
                    );
                    drop(current);
                    completed.fetch_add(1, Ordering::Release);
                    let result = (
                        stats.compressed,
                        stats.deleted,
                        stats.used,
                        stats.failures.len(),
                        stats.failures.first().copied(),
                    );
                    if (result.0 > 0 || result.1 > 0 || result.3 > 0) && last != Some(result) {
                        let _ = notices.send(Notice::Cleanup {
                            compressed: result.0,
                            deleted: result.1,
                            used: result.2,
                            failed: result.3,
                            kind: result.4,
                        });
                    }
                    last = Some(result);
                    match receiver.recv_timeout(config.cleanup_interval) {
                        Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
            })?;
        Ok(Self {
            sender,
            generation,
            stop,
            thread: Some(thread),
        })
    }
    fn request(&self) {
        let _ = self.sender.try_send(());
    }
    fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }
    fn finish(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.request();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Segment {
    output: BufWriter<File>,
    path: PathBuf,
    bytes: u64,
    first_us: u64,
    footer: u64,
}
impl Segment {
    fn append(&mut self, bytes: &[u8], budget: &Budget, ops: &dyn FileOps) -> io::Result<bool> {
        if !budget.try_reserve(bytes.len() as u64) {
            return Ok(false);
        }
        ops.before_write(&self.path)?;
        self.output.write_all(bytes)?;
        self.bytes = self.bytes.saturating_add(bytes.len() as u64);
        ops.write_observed(&self.path);
        Ok(true)
    }
    fn close(mut self, bytes: &[u8], budget: &Budget, ops: &dyn FileOps) -> io::Result<()> {
        if bytes.len() as u64 > self.footer {
            return Err(io::ErrorKind::InvalidData.into());
        }
        ops.before_write(&self.path)?;
        self.output.write_all(bytes)?;
        ops.before_flush(&self.path)?;
        self.output.flush()?;
        ops.write_observed(&self.path);
        budget.release(self.footer - bytes.len() as u64);
        Ok(())
    }
}
fn line(record: &Record) -> io::Result<Vec<u8>> {
    #[cfg(test)]
    tests::ENCODED_LINES.with(|count| count.set(count.get() + 1));
    let mut bytes = serde_json::to_vec(record)?;
    bytes.push(b'\n');
    Ok(bytes)
}

#[cfg(test)]
mod motion_tests;
#[cfg(test)]
mod tests;

#[derive(Default)]
struct MotionState {
    latest_space: Option<motion::Space>,
    last_main_t: u64,
    lines: BTreeMap<String, u64>,
    limit_dropped: u64,
    pending_limit: u64,
    last_received_t: u64,
    last_clock: u64,
    held_pending: bool,
}

struct Session<'a> {
    motion: Option<MotionState>,
    root: &'a Path,
    directory: PathBuf,
    name: String,
    header_line: Vec<u8>,
    index: u64,
    segment: Option<Segment>,
    budget: &'a Budget,
    active: &'a Mutex<Option<PathBuf>>,
    cleaner: &'a Cleaner,
    args: &'a Args,
    decoder: Decoder,
    last_us: u64,
    last_wall: i64,
    last_tick: u64,
    reports: u64,
    malformed: u64,
    reversed: u64,
    gap: u64,
    paused_generation: u64,
    paused: bool,
}
fn record(
    root: &Path,
    budget: &Budget,
    active: &Mutex<Option<PathBuf>>,
    cleaner: &Cleaner,
    args: &Args,
) -> io::Result<()> {
    if let Some(n) = (args.config.space)(root).filter(|n| *n < args.config.minimum_space) {
        let _ = args.notices.send(Notice::LowSpace(n));
        return Ok(());
    }
    let (name, directory) = create_session(root, args.at)?;
    args.session_name.publish(name.clone());
    let header = Header {
        tool: format!("openut {}", env!("CARGO_PKG_VERSION")),
        mode: Mode::Record,
        started_wall_ms: args.at.wall_ms,
        device: args.device,
        server_running_at_start: args.hub,
        anonymized: false,
    };
    let header_line = if let Some(config) = &args.config.motion {
        let dongle_session = config.dongle_session.as_ref().and_then(|session| {
            let deadline = Instant::now() + args.config.lock_wait;
            loop {
                if let Some(name) = session.get() {
                    break Some(name);
                }
                if session.is_complete() || Instant::now() >= deadline {
                    break None;
                }
                thread::sleep(Duration::from_millis(1));
            }
        });
        motion_line(&MotionRow::Header(motion::Header::new(
            env!("CARGO_PKG_VERSION"),
            name.clone(),
            u64::try_from(args.at.wall_ms).unwrap_or(0),
            dongle_session,
            config.settings,
        )))?
    } else {
        RecordWriter::new(Vec::new(), &header)?.into_inner()
    };
    let mut session = Session {
        motion: args.config.motion.as_ref().map(|config| MotionState {
            latest_space: Some(motion::Space {
                t: 0,
                ..config.initial_space.clone()
            }),
            ..MotionState::default()
        }),
        root,
        directory,
        name,
        header_line,
        index: 0,
        segment: None,
        budget,
        active,
        cleaner,
        args,
        decoder: Decoder::default(),
        last_us: 0,
        last_wall: args.at.wall_ms,
        last_tick: 0,
        reports: 0,
        malformed: 0,
        reversed: 0,
        gap: 0,
        paused_generation: 0,
        paused: false,
    };
    if session.motion.is_none() {
        let _ = args.notices.send(Notice::Started(session.name.clone()));
    }
    if !session.open(0)? {
        return Ok(());
    }
    let recorded = (|| -> io::Result<()> {
        loop {
            match args.receiver.recv_timeout(Duration::from_millis(100)) {
                Ok(message) => {
                    if !session.process(message)? {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout)
                    if args.config.motion.is_some()
                        && args.cleanup_stop.load(Ordering::Relaxed) =>
                {
                    break;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        Ok(())
    })();
    if let Err(error) = recorded {
        // A one-off IO failure may still permit the reserved footer. Never
        // propagate the error to tracking or wait for another input to close.
        let _ = session.close(session.last_us, session.last_wall, EndReason::ReadError);
        return Err(error);
    }
    let finish = args.ending.lock().unwrap_or_else(|e| e.into_inner());
    session.gap = session.gap.saturating_add(finish.gap);
    if session.motion.is_none() && session.segment.is_some() && session.gap > 0 {
        let bytes = line(&Record::Note {
            mono_us: session.last_us,
            wall_ms: session.last_wall,
            text: Note::RecordGap(u128::from(session.gap)),
        })?;
        let _ = session.append(session.last_us, &bytes)?;
    }
    session.close(
        finish
            .at
            .mono_us
            .saturating_sub(args.at.mono_us)
            .max(session.last_us),
        finish.at.wall_ms,
        finish.reason,
    )?;
    let notice = if let Some(state) = &session.motion {
        Notice::MotionClosed(
            session.index,
            state
                .limit_dropped
                .saturating_add(args.dropped.load(Ordering::Relaxed)),
        )
    } else {
        Notice::Closed(session.index)
    };
    let _ = args.notices.send(notice);
    Ok(())
}
impl Session<'_> {
    fn footer(&self, mono: u64, wall: i64, reason: EndReason) -> Record {
        Record::Footer {
            mono_us: mono,
            wall_ms: Some(wall),
            reports: self.reports,
            malformed: self.malformed,
            estimated_lost: None,
            dropped_reports: Some(self.args.dropped.load(Ordering::Relaxed)),
            reason,
            time_reversed: self.reversed,
        }
    }
    fn close(&mut self, mono: u64, wall: i64, reason: EndReason) -> io::Result<()> {
        if self.segment.is_none() {
            return Ok(());
        }
        let footer = if let Some(state) = &self.motion {
            let reason = match reason {
                EndReason::Complete => motion::FooterReason::Complete,
                EndReason::Duration => motion::FooterReason::Duration,
                _ => motion::FooterReason::Stopped,
            };
            motion_line(&MotionRow::Footer(motion::Footer {
                t: self.last_us,
                reason: if self.paused {
                    motion::FooterReason::Limit
                } else {
                    reason
                },
                lines: state.lines.clone(),
                gap_items: state
                    .limit_dropped
                    .saturating_add(self.args.dropped.load(Ordering::Relaxed)),
            }))?
        } else {
            line(&self.footer(mono, wall, reason))?
        };
        let result = if let Some(segment) = self.segment.take() {
            segment.close(&footer, self.budget, &*self.args.config.files)
        } else {
            Ok(())
        };
        *self.active.lock().unwrap_or_else(|e| e.into_inner()) = None;
        result
    }
    fn pause(&mut self, mono: u64, wall: i64) -> io::Result<()> {
        let announce = !self.paused;
        self.paused = true;
        self.close(mono, wall, EndReason::Duration)?;
        let used = self.budget.used();
        self.paused_generation = self.cleaner.generation();
        self.cleaner.request();
        // A recipient may release cleanup and submit the only next input as
        // soon as it sees this notice. Publish the generation baseline first.
        if announce {
            let _ = self.args.notices.send(Notice::Paused(used));
        }
        Ok(())
    }
    fn open(&mut self, mono: u64) -> io::Result<bool> {
        if self.budget.remaining() < self.args.config.limits.resume_bytes {
            self.pause(mono, self.last_wall)?;
            return Ok(true);
        }
        if let Some(n) =
            (self.args.config.space)(self.root).filter(|n| *n < self.args.config.minimum_space)
        {
            let _ = self.args.notices.send(Notice::LowSpace(n));
            return Ok(false);
        }
        let opening_space = self.motion.as_ref().and_then(|state| {
            state.latest_space.clone().map(|mut space| {
                space.t = state.last_main_t;
                MotionRow::Space(space)
            })
        });
        let mut prefix = self.header_line.clone();
        if let Some(row) = &opening_space {
            prefix.extend(motion_line(row)?);
        }
        let required = self
            .args
            .config
            .limits
            .footer_bytes
            .saturating_add(prefix.len() as u64);
        if required > self.args.config.limits.segment_bytes || !self.budget.try_reserve(required) {
            self.pause(mono, self.last_wall)?;
            return Ok(true);
        }
        self.index = self
            .index
            .checked_add(1)
            .ok_or(io::ErrorKind::FileTooLarge)?;
        let path = self
            .directory
            .join(format!("{}-{:03}.jsonl", self.name, self.index));
        let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(error) = fs::create_dir_all(&self.directory) {
            self.budget.release(required);
            return Err(error);
        }
        let file = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(e) => {
                self.budget.release(required);
                return Err(e);
            }
        };
        *active = Some(path.clone());
        drop(active);
        let mut output = BufWriter::new(file);
        self.args.config.files.before_write(&path)?;
        output.write_all(&prefix)?;
        self.args.config.files.before_flush(&path)?;
        output.flush()?;
        self.args.config.files.write_observed(&path);
        if let Some(state) = &mut self.motion {
            state.lines.clear();
            state.lines.insert("header".into(), 1);
        }
        self.segment = Some(Segment {
            output,
            path,
            bytes: prefix.len() as u64,
            first_us: mono,
            footer: self.args.config.limits.footer_bytes,
        });
        if let Some(row) = opening_space {
            self.last_us = self.last_us.max(row.t().unwrap_or(0));
            self.count_motion(&row);
        }
        if self.motion.is_some() && self.index == 1 && self.segment.is_some() {
            let _ = self.args.notices.send(Notice::Started(self.name.clone()));
        }
        Ok(true)
    }
    fn append(&mut self, mono: u64, bytes: &[u8]) -> io::Result<bool> {
        let Some(segment) = self.segment.as_mut() else {
            return Ok(false);
        };
        if segment.append(bytes, self.budget, &*self.args.config.files)? {
            Ok(true)
        } else {
            self.pause(mono, self.last_wall)?;
            Ok(false)
        }
    }
    fn process(&mut self, message: Message) -> io::Result<bool> {
        if self.motion.is_some() {
            return self.process_motion(message);
        }
        let at = message.input.at();
        let elapsed = at.mono_us.saturating_sub(self.args.at.mono_us);
        let mono = elapsed.max(self.last_us);
        self.last_wall = at.wall_ms;
        self.gap = self.gap.saturating_add(message.gap);
        if self.segment.is_none() {
            if self.cleaner.generation() != self.paused_generation
                && self.budget.remaining() >= self.args.config.limits.resume_bytes
            {
                if !self.open(mono)? {
                    return Ok(false);
                }
                if self.segment.is_some() {
                    self.paused = false;
                    let _ = self.args.notices.send(Notice::Resumed(self.gap));
                }
            }
            if self.segment.is_none() {
                self.gap = self.gap.saturating_add(1);
                return Ok(true);
            }
        }
        let record = match message.input {
            Input::Report(raw) => Record::Input(RawReport {
                mono_us: mono,
                ..raw
            }),
            Input::Motion(_, _) => return Ok(true),
            Input::Idle(_) => Record::Tick {
                mono_us: mono,
                wall_ms: at.wall_ms,
            },
        };
        // Keep each complete line, including its newline, for both the byte
        // limit check and the eventual write (even when a segment rotates).
        let bytes = line(&record)?;
        let gap_bytes = if self.gap > 0 {
            Some(line(&Record::Note {
                mono_us: mono,
                wall_ms: at.wall_ms,
                text: Note::RecordGap(u128::from(self.gap)),
            })?)
        } else {
            None
        };
        let tick_bytes = if matches!(record, Record::Input(_))
            && mono.saturating_sub(self.last_tick) >= TICK_US
        {
            Some(line(&Record::Tick {
                mono_us: mono,
                wall_ms: at.wall_ms,
            })?)
        } else {
            None
        };
        let rotate = self.segment.as_ref().is_some_and(|s| {
            mono.saturating_sub(s.first_us) >= self.args.config.limits.segment_us
                || s.bytes
                    .saturating_add(bytes.len() as u64)
                    .saturating_add(gap_bytes.as_ref().map_or(0, |bytes| bytes.len() as u64))
                    .saturating_add(tick_bytes.as_ref().map_or(0, |bytes| bytes.len() as u64))
                    .saturating_add(s.footer)
                    > self.args.config.limits.segment_bytes
        });
        if rotate {
            self.close(mono, at.wall_ms, EndReason::Duration)?;
            if !self.open(mono)? {
                return Ok(false);
            }
            self.cleaner.request();
        }
        if self.segment.is_none() {
            self.gap = self.gap.saturating_add(1);
            return Ok(true);
        }
        if let Some(bytes) = gap_bytes {
            if !self.append(mono, &bytes)? {
                self.gap = self.gap.saturating_add(1);
                return Ok(true);
            }
            self.gap = 0;
        }
        if matches!(record, Record::Tick { .. }) && mono.saturating_sub(self.last_tick) < TICK_US {
            return Ok(true);
        }
        if !self.append(mono, &bytes)? {
            self.gap = self.gap.saturating_add(1);
            return Ok(true);
        }
        if let Record::Input(ref raw) = record {
            self.reports = self.reports.saturating_add(1);
            self.malformed = self.malformed.saturating_add(u64::from(matches!(
                self.decoder.decode(&raw.bytes),
                DongleEvent::Malformed { .. }
            )));
            self.reversed = self.reversed.saturating_add(u64::from(
                at.mono_us < self.args.at.mono_us || elapsed < self.last_us,
            ));
        }
        self.last_us = mono;
        if mono.saturating_sub(self.last_tick) >= TICK_US {
            if let Some(bytes) = tick_bytes
                && !self.append(mono, &bytes)?
            {
                return Ok(true);
            }
            if let Some(s) = &mut self.segment {
                self.args.config.files.before_flush(&s.path)?;
                s.output.flush()?;
                self.args.config.files.write_observed(&s.path);
            }
            self.last_tick = mono;
        }
        Ok(true)
    }
}
fn create_session(root: &Path, at: Stamp) -> io::Result<(String, PathBuf)> {
    let (d, t) = LogTime(at.wall_ms).to_local(UtcOffset(0));
    let base = format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        d.year, d.month, d.day, t.hour, t.minute, t.second
    );
    let mut n = 1u64;
    loop {
        let name = if n == 1 {
            base.clone()
        } else {
            format!("{base}-{n}")
        };
        let path = root.join(&name);
        match fs::create_dir(&path) {
            Ok(()) => return Ok((name, path)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                n = n.checked_add(1).ok_or(io::ErrorKind::AlreadyExists)?
            }
            Err(e) => return Err(e),
        }
    }
}
#[cfg(windows)]
fn free_space(path: &Path) -> Option<u64> {
    let disks = sysinfo::Disks::new_with_refreshed_list().ok()?;
    let mounts: Vec<_> = disks
        .iter()
        .map(|d| d.mount_point().to_path_buf())
        .collect();
    Some(disks[mount_index(path, &mounts)?].available_space())
}
#[cfg(not(windows))]
fn free_space(_path: &Path) -> Option<u64> {
    None
}

#[cfg(any(windows, test))]
pub(crate) fn mount_index(path: &Path, mounts: &[PathBuf]) -> Option<usize> {
    fn normalized(path: &Path) -> String {
        path.to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase()
            .trim_end_matches('/')
            .to_owned()
    }
    let path = normalized(path);
    mounts
        .iter()
        .enumerate()
        .filter_map(|(i, m)| {
            let m = normalized(m);
            (m.is_empty() || path == m || path.strip_prefix(&m).is_some_and(|p| p.starts_with('/')))
                .then_some((i, m.len()))
        })
        .max_by_key(|(_, len)| *len)
        .map(|(i, _)| i)
}

fn motion_line(row: &MotionRow) -> io::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(row)?;
    bytes.push(b'\n');
    Ok(bytes)
}

impl Session<'_> {
    fn count_motion(&mut self, row: &MotionRow) {
        let key = match row {
            MotionRow::Header(_) => "header",
            MotionRow::Pose(_) => "pose",
            MotionRow::Vr(_) => "vr",
            MotionRow::Space(_) => "space",
            MotionRow::SteamVr(_) => "steamvr",
            MotionRow::Gap(_) => "gap",
            MotionRow::Est(_) => "est",
            MotionRow::Setting(_) => "setting",
            MotionRow::Host(_) => "host",
            MotionRow::Restart(_) => "restart",
            MotionRow::Clock(_) => "clock",
            MotionRow::Footer(_) => "footer",
        };
        if let Some(state) = &mut self.motion {
            *state.lines.entry(key.to_owned()).or_default() += 1;
        }
    }

    fn lose_motion(&mut self, row: &MotionRow) {
        let Some(state) = &mut self.motion else {
            return;
        };
        match row {
            // A writer clock wakeup is not a collected main/client item.
            MotionRow::Clock(_) => {}
            MotionRow::Space(_) => {
                if state.held_pending {
                    state.pending_limit = state.pending_limit.saturating_add(1);
                    state.limit_dropped = state.limit_dropped.saturating_add(1);
                }
                state.held_pending = true;
            }
            MotionRow::Gap(gap) => {
                state.pending_limit = state.pending_limit.saturating_add(gap.items)
            }
            _ => {
                state.pending_limit = state.pending_limit.saturating_add(1);
                state.limit_dropped = state.limit_dropped.saturating_add(1);
            }
        }
    }

    fn process_motion(&mut self, message: Message) -> io::Result<bool> {
        let at = message.input.at();
        let row = match message.input {
            Input::Motion(row, _) => row,
            Input::Idle(at) => {
                let t = at.mono_us.saturating_sub(self.args.at.mono_us);
                if self
                    .motion
                    .as_ref()
                    .is_none_or(|state| t.saturating_sub(state.last_clock) < 60_000_000)
                {
                    return Ok(true);
                }
                MotionRow::Clock(motion::Clock {
                    t,
                    wall_ms: u64::try_from(at.wall_ms).unwrap_or(0),
                })
            }
            Input::Report(_) => return Ok(true),
        };
        let Some(t) = row.t() else {
            return Ok(true);
        };
        self.last_wall = at.wall_ms;
        if let Some(state) = &mut self.motion {
            if !matches!(row, MotionRow::Clock(_)) {
                state.last_received_t = state.last_received_t.max(t);
            }
            if matches!(
                &row,
                MotionRow::Space(_)
                    | MotionRow::Pose(_)
                    | MotionRow::Gap(motion::Gap {
                        src: Some(motion::GapSource::Main),
                        ..
                    })
            ) {
                state.last_main_t = state.last_main_t.max(t);
            }
            if let MotionRow::Space(space) = &row {
                state.latest_space = Some(space.clone());
            }
        }
        if self.segment.is_none() {
            if self.cleaner.generation() != self.paused_generation
                && self.budget.remaining() >= self.args.config.limits.resume_bytes
            {
                if !self.open(t)? {
                    return Ok(false);
                }
                if self.segment.is_some() {
                    self.paused = false;
                    if let Some(state) = &mut self.motion {
                        state.held_pending = false;
                    }
                    let _ = self.args.notices.send(Notice::Resumed(
                        self.motion.as_ref().map_or(0, |s| s.pending_limit),
                    ));
                }
            }
            if self.segment.is_none() {
                self.lose_motion(&row);
                return Ok(true);
            }
        }
        let bytes = motion_line(&row)?;
        let limit = self.motion.as_ref().and_then(|state| {
            (state.pending_limit > 0).then_some(MotionRow::Gap(motion::Gap::limit(
                state.last_received_t,
                state.pending_limit,
            )))
        });
        let limit_bytes = limit.as_ref().map(motion_line).transpose()?;
        let clock = self.motion.as_ref().and_then(|state| {
            (!matches!(row, MotionRow::Clock(_))
                && t.saturating_sub(state.last_clock) >= 60_000_000)
                .then_some(MotionRow::Clock(motion::Clock {
                    t,
                    wall_ms: u64::try_from(at.wall_ms).unwrap_or(0),
                }))
        });
        let clock_bytes = clock.as_ref().map(motion_line).transpose()?;
        let rotate = self.segment.as_ref().is_some_and(|segment| {
            t.saturating_sub(segment.first_us) >= self.args.config.limits.segment_us
                || segment
                    .bytes
                    .saturating_add(bytes.len() as u64)
                    .saturating_add(limit_bytes.as_ref().map_or(0, |bytes| bytes.len() as u64))
                    .saturating_add(clock_bytes.as_ref().map_or(0, |bytes| bytes.len() as u64))
                    .saturating_add(segment.footer)
                    > self.args.config.limits.segment_bytes
        });
        if rotate {
            self.close(self.last_us, self.last_wall, EndReason::Duration)?;
            if !self.open(t)? {
                return Ok(false);
            }
            self.cleaner.request();
        }
        if self.segment.is_none() {
            self.lose_motion(&row);
            return Ok(true);
        }
        if let Some(limit_bytes) = limit_bytes {
            if !self.append(t, &limit_bytes)? {
                self.lose_motion(&row);
                return Ok(true);
            }
            if let Some(limit) = limit {
                self.count_motion(&limit);
            }
            if let Some(state) = &mut self.motion {
                state.pending_limit = 0;
            }
        }
        if !self.append(t, &bytes)? {
            self.lose_motion(&row);
            return Ok(true);
        }
        self.count_motion(&row);
        if matches!(row, MotionRow::Clock(_))
            && let Some(state) = &mut self.motion
        {
            state.last_clock = t;
        }
        self.last_us = self.last_us.max(t);
        if let Some(state) = &mut self.motion
            && matches!(row, MotionRow::Space(_))
        {
            state.held_pending = false;
        }
        if let Some(clock_bytes) = clock_bytes {
            if !self.append(t, &clock_bytes)? {
                return Ok(true);
            }
            if let Some(clock) = clock {
                self.count_motion(&clock);
            }
            if let Some(state) = &mut self.motion {
                state.last_clock = t;
            }
        }
        if t.saturating_sub(self.last_tick) >= TICK_US {
            if let Some(segment) = &mut self.segment {
                self.args.config.files.before_flush(&segment.path)?;
                segment.output.flush()?;
                self.args.config.files.write_observed(&segment.path);
            }
            self.last_tick = t;
        }
        Ok(true)
    }
}
