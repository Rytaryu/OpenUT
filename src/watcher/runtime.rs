//! Filesystem, console, and wall-time adapters for the watcher.

use crate::failure::Failure as AppFailure;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
#[cfg(windows)]
use std::time::Instant;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use openut_core::display::{DisplayModel, Line, WatchHealth};
use openut_core::engine::Output;
use openut_core::notice::{Channel, Notice};
use openut_core::summary::Summary;
use openut_core::time::{LogDate, LogTime, UtcOffset};

use crate::config::{ConfigWarning, NotifyConfig, WatchConfig};
use crate::discover;
use crate::hub_process::HubProcess;
use crate::notify::{Console, NoticeSink};
#[cfg(windows)]
use crate::notify::{DesktopToast, SteamVrNotice};
use crate::paths::AppPaths;
use crate::source_fs::FsLogSource;
use crate::steamvr::client::Client;
#[cfg(windows)]
use crate::steamvr::{self, client::ClientEvent};
use crate::summary_io::SummaryWriter;

use super::{ProcessCheck, SummarySink, SummaryWrite, WatchRound, Watcher};

#[cfg(any(windows, test))]
mod hmd_distance;
mod session;
#[cfg(windows)]
use hmd_distance::HmdDistanceLog;
use session::DesktopState;
pub use session::WatchSession;

pub fn watch(
    log_dir: Option<PathBuf>,
    config_path: Option<PathBuf>,
    data_dir: Option<PathBuf>,
) -> Result<(), AppFailure> {
    let paths = AppPaths::resolve(config_path.as_deref(), data_dir.as_deref());
    let (config, warning) = WatchConfig::read(paths.config.as_deref());
    run_watch(log_dir, paths, config, warning, None)
}

fn run_watch(
    log_dir: Option<PathBuf>,
    paths: AppPaths,
    mut config: WatchConfig,
    warning: Option<ConfigWarning>,
    desktop: Option<&DesktopState>,
) -> Result<(), AppFailure> {
    let root = discover::log_dir(log_dir.as_deref(), config.log_dir.as_deref());
    let toast_icons = (cfg!(windows) && (config.notify.desktop || desktop.is_some()))
        .then(|| paths.toast_icon_dir())
        .flatten();
    if let Some(input) = root
        .as_deref()
        .or(log_dir.as_deref())
        .or(config.log_dir.as_deref())
    {
        check_output_paths(&paths, toast_icons.as_deref(), input, desktop.is_some())?;
    }
    let mut log = AppLog::new(paths.app_log_dir.clone(), wall_time());
    let startup_at = wall_time();
    log.startup(startup_at);
    if desktop.is_some() {
        log.write(startup_at, &crate::language::display_language().log_line());
    }
    if let Some(warning) = warning {
        log.write(wall_time(), warning.message());
    }

    let poll = Duration::from_millis(config.poll_ms);
    let mut source = FsLogSource::from_optional(root);
    let mut summaries = paths.summary_dir.clone().map(SummaryPersistence::new);
    let mut process = HubProcess;
    let mut check = |names: &[String]| process.check(names);
    let mut console =
        Console::new(io::stdout()).with_tracking_wait_s(config.engine.rules.r5.wait_s);
    #[cfg(windows)]
    let mut toast = config
        .notify
        .desktop
        .then(|| DesktopToast::new(config.engine.rules.r5.wait_s, toast_icons.as_deref()));
    #[cfg(windows)]
    let mut vr = VrNotices::start(&config, wall_time(), &mut log);
    let mut previous_line = None;
    let mut watcher = Watcher::new(config.clone());
    let stop = desktop.is_none().then(console_stop).transpose()?;
    let sleep = if desktop.is_some() {
        thread::park_timeout
    } else {
        thread::sleep
    };
    let result = drive(poll, wall_time, sleep, |now, poll_logs| {
        if stop
            .as_ref()
            .is_some_and(|stop| stop.load(Ordering::Relaxed))
            || desktop.is_some_and(DesktopState::stopping)
        {
            return Ok(None);
        }
        let log_changed = if let Some(desktop) = desktop {
            let selections = desktop.selections();
            if config.notify != selections.notify {
                #[cfg(windows)]
                let previous = config.notify;
                config.notify = selections.notify;
                #[cfg(windows)]
                {
                    if config.notify.desktop != previous.desktop {
                        toast = config.notify.desktop.then(|| {
                            DesktopToast::new(config.engine.rules.r5.wait_s, toast_icons.as_deref())
                        });
                    }
                    if config.notify.steamvr != previous.steamvr {
                        stop_vr_notices(&mut vr);
                        vr = VrNotices::start(&config, now, &mut log);
                    }
                }
            }
            if config.log_dir != selections.log_dir {
                if let Some(summaries) = &mut summaries {
                    summaries.finish(&watcher, now, &mut log);
                }
                config.log_dir = selections.log_dir;
                source = FsLogSource::from_optional(config.log_dir.clone());
                watcher = Watcher::new(config.clone());
                true
            } else {
                false
            }
        } else {
            false
        };
        #[cfg(windows)]
        if let Some(vr) = &mut vr {
            vr.service(now, &mut log);
        }
        let more_logs = if poll_logs || log_changed {
            if !source.has_root()
                && let Some(input) =
                    discover::log_dir(log_dir.as_deref(), config.log_dir.as_deref())
            {
                check_output_paths(&paths, toast_icons.as_deref(), &input, desktop.is_some())?;
                source = FsLogSource::new(input);
            }
            let process = if cfg!(windows) {
                Some(&mut check as &mut ProcessCheck<'_>)
            } else {
                None
            };
            #[cfg(windows)]
            let (client, overlay) = match &mut vr {
                Some(vr) => (
                    (!config.notify.steamvr || vr.sink.is_some()).then_some(&vr.client),
                    vr.sink.as_mut().map(|sink| sink as &mut dyn NoticeSink),
                ),
                None => (None, None),
            };
            let mut notices = NoticeOutlets {
                config: config.notify,
                console: &mut console,
                #[cfg(windows)]
                client,
                #[cfg(not(windows))]
                client: None,
                #[cfg(windows)]
                desktop: toast.as_mut().map(|sink| sink as &mut dyn NoticeSink),
                #[cfg(not(windows))]
                desktop: None,
                #[cfg(windows)]
                overlay,
                #[cfg(not(windows))]
                overlay: None,
            };
            let round = notices.poll(
                &mut watcher,
                &source,
                now,
                process,
                Some(&mut |action| {
                    if let Some(summaries) = &mut summaries {
                        summaries.write(action, now, &mut log);
                    }
                }),
            );
            if let Some(desktop) = desktop {
                desktop.publish(&round.display);
            }
            let more = round.more;
            report(
                round,
                now,
                summaries.as_mut(),
                &mut notices,
                &mut previous_line,
                &mut log,
            );
            more
        } else {
            false
        };
        #[cfg(windows)]
        let notice_wait = vr.as_ref().and_then(VrNotices::next_service_in);
        #[cfg(not(windows))]
        let notice_wait = None;
        Ok(Some(NextWake {
            more_logs,
            notice_wait,
        }))
    });
    #[cfg(windows)]
    stop_vr_notices(&mut vr);
    result?;
    if let Some(summaries) = &mut summaries {
        summaries.finish(&watcher, wall_time(), &mut log);
    }
    Ok(())
}

#[cfg(windows)]
fn stop_vr_notices(vr: &mut Option<VrNotices>) {
    if let Some(vr) = vr {
        vr.distance.service(&vr.client);
        vr.client.set_hmd_distance(false);
        if let Some(sink) = &mut vr.sink {
            sink.shutdown(&vr.client);
        }
    }
}

struct NoticeOutlets<'a> {
    config: NotifyConfig,
    client: Option<&'a Client>,
    console: &'a mut dyn NoticeSink,
    desktop: Option<&'a mut dyn NoticeSink>,
    overlay: Option<&'a mut dyn NoticeSink>,
}

impl NoticeOutlets<'_> {
    fn poll(
        &self,
        watcher: &mut Watcher,
        source: &FsLogSource,
        now: LogTime,
        process: Option<&mut ProcessCheck<'_>>,
        before_rebuild: Option<&mut SummarySink<'_>>,
    ) -> WatchRound {
        watcher.set_steamvr_running(self.client.is_some_and(|client| client.state().connected));
        watcher.poll_with_rebuild_sink(source, now, process, before_rebuild)
    }

    fn push(&mut self, notice: &Notice, mut on_error: impl FnMut(io::Error)) {
        if let Err(error) = self.console.push(notice) {
            on_error(error);
        }
        let outlet = match notice.channel {
            Some(Channel::Vr) if self.config.steamvr => &mut self.overlay,
            Some(Channel::Desktop) if self.config.desktop => &mut self.desktop,
            _ => return,
        };
        if let Some(sink) = outlet
            && let Err(error) = sink.push(notice)
        {
            on_error(error);
        }
    }
}

#[cfg(windows)]
struct VrNotices {
    client: Client,
    sink: Option<SteamVrNotice>,
    distance: HmdDistanceLog,
}

#[cfg(windows)]
impl VrNotices {
    fn start(config: &WatchConfig, now: LogTime, log: &mut AppLog) -> Option<Self> {
        let sink = if config.notify.steamvr {
            match SteamVrNotice::from_system_fonts(Duration::from_secs(config.steamvr_show_s)) {
                Some(sink) => Some(sink),
                None => {
                    log.write(now, "VR 内の通知に使う日本語フォントが見つかりません。");
                    if !config.hmd_distance {
                        return None;
                    }
                    None
                }
            }
        } else {
            // A connected client still routes battery notices to the disabled outlet.
            None
        };
        let origin = Instant::now();
        let distance_origin = wall_time();
        match steamvr::start_watcher(origin) {
            Ok(client) => {
                let distance =
                    HmdDistanceLog::new(config.hmd_distance, log.root.clone(), distance_origin);
                client.set_hmd_distance(config.hmd_distance);
                Some(Self {
                    client,
                    sink,
                    distance,
                })
            }
            Err(error) => {
                log.write(
                    now,
                    &format!("SteamVRの状態を確認できません（{}）。", error.kind()),
                );
                None
            }
        }
    }

    fn service(&mut self, now: LogTime, log: &mut AppLog) {
        self.distance.service(&self.client);
        for event in self.client.events() {
            if let ClientEvent::OverlayImageFailed {
                handle,
                connection_epoch,
            } = event
                && let Some(sink) = &mut self.sink
            {
                sink.image_failed(connection_epoch, handle);
            }
        }
        if let Some(sink) = &mut self.sink
            && let Err(error) = sink.update(&self.client, Instant::now())
        {
            log.write(
                now,
                &format!("VR 内に通知を表示できません（{}）。", error.kind()),
            );
        }
        if let Some(line) = self
            .sink
            .as_mut()
            .and_then(SteamVrNotice::take_layer_warning)
        {
            log.write(now, &line);
        }
    }

    fn next_service_in(&self) -> Option<Duration> {
        self.distance.next_service_in(
            self.sink
                .as_ref()
                .and_then(|sink| sink.next_service_in(Instant::now())),
        )
    }
}

struct NextWake {
    more_logs: bool,
    notice_wait: Option<Duration>,
}

fn drive(
    poll: Duration,
    mut clock: impl FnMut() -> LogTime,
    mut sleep: impl FnMut(Duration),
    mut cycle: impl FnMut(LogTime, bool) -> Result<Option<NextWake>, AppFailure>,
) -> Result<(), AppFailure> {
    let mut until_log_poll = Duration::ZERO;
    while let Some(next) = cycle(clock(), until_log_poll.is_zero())? {
        if until_log_poll.is_zero() && !next.more_logs {
            until_log_poll = poll;
        }
        let delay = next
            .notice_wait
            .map_or(until_log_poll, |wait| until_log_poll.min(wait));
        if !delay.is_zero() {
            sleep(delay);
            until_log_poll -= delay;
        }
    }
    Ok(())
}

fn check_output_paths(
    paths: &AppPaths,
    toast_icons: Option<&Path>,
    input: &Path,
    writes_config: bool,
) -> Result<(), AppFailure> {
    let input_absolute = std::path::absolute(input).map_err(|_| AppFailure::WatchInputPath)?;
    let input_resolved = fs::canonicalize(&input_absolute).ok();
    for output in [
        paths.summary_dir.as_deref(),
        paths.app_log_dir.as_deref(),
        toast_icons,
        writes_config.then_some(paths.config.as_deref()).flatten(),
    ]
    .into_iter()
    .flatten()
    {
        let output = std::path::absolute(output).map_err(|_| AppFailure::WatchOutputPath)?;
        let aliases_input = input_resolved.as_ref().is_some_and(|root| {
            output
                .ancestors()
                .find_map(|path| fs::canonicalize(path).ok())
                .is_some_and(|parent| parent.starts_with(root))
        });
        if output.starts_with(&input_absolute) || aliases_input {
            return Err(AppFailure::WatchOwnData);
        }
    }
    Ok(())
}

fn report(
    round: WatchRound,
    now: LogTime,
    summaries: Option<&mut SummaryPersistence>,
    notices: &mut NoticeOutlets<'_>,
    previous_line: &mut Option<&'static str>,
    log: &mut AppLog,
) {
    for diagnostic in &round.diagnostics {
        log.write(now, diagnostic);
    }
    for output in &round.outputs {
        if let Output::Notice(notice) = output
            && notice.push
        {
            notices.push(notice, |error| {
                log.write(now, &format!("通知を出力できません（{}）。", error.kind()));
            });
        }
    }
    let line = status_text(&round.display);
    if line != *previous_line {
        if let Some(line) = line {
            let _ = writeln!(io::stdout().lock(), "{line}");
        }
        *previous_line = line;
    }
    if let Some(summaries) = summaries {
        if round.periodic_summary {
            summaries.retry_finals(now, log);
        }
        for action in round.summaries {
            summaries.write(action, now, log);
        }
    }
}

struct SummaryPersistence {
    writer: SummaryWriter,
    // The engine releases a finalized summary only once. Keep it ahead of any
    // later snapshot for the same day until it is on disk.
    pending_finals: BTreeMap<String, Summary>,
}

impl SummaryPersistence {
    fn new(path: PathBuf) -> Self {
        Self {
            writer: SummaryWriter::new(path),
            pending_finals: BTreeMap::new(),
        }
    }

    fn write(&mut self, action: SummaryWrite, now: LogTime, log: &mut AppLog) {
        let result = match &action {
            SummaryWrite::Daily(summary) => {
                if self.pending_finals.contains_key(&summary.date) {
                    return;
                }
                self.writer.write(summary).map(|_| ())
            }
            SummaryWrite::BeforeRebuild(summary) => {
                self.writer.save_before_rebuild(summary).map(|_| ())
            }
        };
        if let Err(error) = result {
            log_summary_failure(now, log, &error);
            if let SummaryWrite::Daily(summary) = action
                && summary.is_final
            {
                self.pending_finals.insert(summary.date.clone(), summary);
            }
        }
    }

    fn retry_finals(&mut self, now: LogTime, log: &mut AppLog) {
        self.pending_finals
            .retain(|_, summary| match self.writer.write(summary) {
                Ok(_) => false,
                Err(error) => {
                    log_summary_failure(now, log, &error);
                    true
                }
            });
    }

    fn finish(&mut self, watcher: &Watcher, now: LogTime, log: &mut AppLog) {
        self.retry_finals(now, log);
        if watcher.catching_up {
            return;
        }
        for summary in watcher.open_summaries() {
            if !self.pending_finals.contains_key(&summary.date)
                && let Err(error) = self.writer.write(&summary)
            {
                log.write(
                    now,
                    &format!("終了時の日次集計を保存できません（{}）。", error.kind()),
                );
            }
        }
    }
}

fn log_summary_failure(now: LogTime, log: &mut AppLog, error: &io::Error) {
    log.write(
        now,
        &format!("日次集計を保存できません（{}）。", error.kind()),
    );
}

fn status_text(display: &DisplayModel) -> Option<&'static str> {
    if display.pick_folder || matches!(display.line, Some(Line::Health(WatchHealth::NotFound))) {
        return Some("VIVE Hub のログが見つかりません。ログのフォルダーを確認してください。");
    }
    match display.line.as_ref() {
        Some(Line::Health(WatchHealth::Unreadable)) => {
            Some("ログを読み取れません。フォルダーのアクセス権を確認してください。")
        }
        Some(Line::Health(WatchHealth::Stalled)) => Some("VIVE Hub のログの更新が止まっています。"),
        Some(Line::Health(WatchHealth::FormatMismatch)) => {
            Some("VIVE Hub のログ形式を確認できません。OpenUT のログを確認してください。")
        }
        _ => None,
    }
}

fn console_stop() -> Result<Arc<AtomicBool>, AppFailure> {
    if io::stdin().is_terminal() {
        println!("Enter キーでログ監視を終了します。");
    }
    let stop = Arc::new(AtomicBool::new(false));
    let done = Arc::clone(&stop);
    thread::Builder::new()
        .spawn(move || {
            if io::stdin()
                .read_line(&mut String::new())
                .is_ok_and(|n| n > 0)
            {
                done.store(true, Ordering::Relaxed);
            }
        })
        .map_err(|_| AppFailure::WatchQuit)?;
    Ok(stop)
}

fn wall_time() -> LogTime {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    LogTime(i64::try_from(time).unwrap_or(i64::MAX))
}

/// Records a fixed operation label and error kind, without error messages or paths.
pub fn log_ui_failure(operation: &str, reason: io::ErrorKind) {
    log_ui_failure_in(AppPaths::resolve(None, None).app_log_dir, operation, reason);
}

fn log_ui_failure_in(root: Option<PathBuf>, operation: &str, reason: io::ErrorKind) {
    let now = wall_time();
    AppLog::new(root, now).write(now, &format!("{operation}に失敗しました（{reason:?}）。"));
}

struct AppLog {
    root: Option<PathBuf>,
    open: Option<(LogDate, File)>,
    prefix: &'static str,
}

impl AppLog {
    fn new(root: Option<PathBuf>, now: LogTime) -> Self {
        Self::with_prefix(root, now, "openut-")
    }

    fn with_prefix(root: Option<PathBuf>, now: LogTime, prefix: &'static str) -> Self {
        if let Some(folder) = root.as_deref() {
            expire_old_logs(folder, now.to_local(UtcOffset(0)).0);
        }
        Self {
            root,
            open: None,
            prefix,
        }
    }

    fn startup(&mut self, now: LogTime) {
        self.write(now, &crate::build_info::current().startup_line());
    }

    fn write(&mut self, now: LogTime, text: &str) {
        let date = now.to_local(UtcOffset(0)).0;
        if self.open.as_ref().is_none_or(|(open, _)| *open != date) {
            self.open = self.root.as_deref().and_then(|folder| {
                fs::create_dir_all(folder).ok()?;
                let file = folder.join(format!(
                    "{}{:04}{:02}{:02}.log",
                    self.prefix, date.year, date.month, date.day
                ));
                let file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(file)
                    .ok()?;
                Some((date, file))
            });
        }
        if let Some((_, file)) = &mut self.open {
            let _ = writeln!(file, "{now} UTC {text}");
        }
    }
}

fn expire_old_logs(folder: &Path, today: LogDate) {
    let Some(today) = today.days_since_epoch() else {
        return;
    };
    let Ok(files) = fs::read_dir(folder) else {
        return;
    };
    for entry in files.flatten() {
        let name = entry.file_name();
        if log_day(name.to_str().unwrap_or_default())
            .is_some_and(|day| today.saturating_sub(day) > 14)
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn log_day(name: &str) -> Option<i64> {
    let date = name
        .strip_prefix("openut-panic-")
        .or_else(|| name.strip_prefix("openut-"))
        .or_else(|| name.strip_prefix("hmd-distance-"))?
        .strip_suffix(".log")?;
    if date.len() != 8 || !date.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    LogDate {
        year: date[..4].parse().ok()?,
        month: date[4..6].parse().ok()?,
        day: date[6..].parse().ok()?,
    }
    .days_since_epoch()
}

#[cfg(test)]
mod notice_outlets_tests;

#[cfg(test)]
mod tests {
    use openut_core::notice::{Channel, Notice};
    use openut_core::rules::{RuleId, Step};
    use openut_core::tracker::TrackerLabel;

    use super::*;
    use crate::paths::TestDirectory;

    #[test]
    fn retention_removes_old_panic_logs_and_preserves_recent_ones() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let cases = [
            ("openut-panic-20260101.log", false),
            ("openut-panic-20260102.log", true),
            ("openut-panic-other.log", true),
        ];
        for (name, _) in cases {
            fs::write(directory.0.join(name), "")?;
        }
        let today = LogDate {
            year: 2026,
            month: 1,
            day: 16,
        };
        expire_old_logs(&directory.0, today);
        for (name, kept) in cases {
            assert_eq!(directory.0.join(name).try_exists()?, kept, "{name}");
        }
        Ok(())
    }

    #[test]
    fn replayed_startups_write_identity_before_the_first_notice_at_each_boot() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let startup = crate::build_info::current().startup_line();
        for (at, notice) in [
            (LogTime(1_795_900_000_000), "first notice"),
            (LogTime(1_795_900_000_020), "second notice"),
        ] {
            let mut log = AppLog::new(Some(directory.0.clone()), at);
            log.startup(at);
            log.write(LogTime(at.0 + 1), notice);
        }
        let files = fs::read_dir(&directory.0)?.collect::<io::Result<Vec<_>>>()?;
        assert_eq!(files.len(), 1);
        let text = fs::read_to_string(files[0].path())?;
        let records: Vec<_> = text
            .lines()
            .map(|line| line.split_once(" UTC ").unwrap().1)
            .collect();
        assert_eq!(
            records,
            [
                startup.as_str(),
                "first notice",
                startup.as_str(),
                "second notice"
            ]
        );
        assert!(!text.contains(directory.0.to_string_lossy().as_ref()));
        Ok(())
    }

    #[test]
    fn ui_failure_log_keeps_the_reason_without_the_error_message_or_paths() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let sensitive_message = "synthetic-private-folder/do-not-log";
        let error = io::Error::new(io::ErrorKind::PermissionDenied, sensitive_message);
        log_ui_failure_in(Some(directory.0.clone()), "設定の保存", error.kind());
        let files = fs::read_dir(&directory.0)?.collect::<io::Result<Vec<_>>>()?;
        assert_eq!(files.len(), 1);
        let text = fs::read_to_string(files[0].path())?;
        assert!(text.contains("設定の保存に失敗しました（PermissionDenied）。"));
        assert!(!text.contains(sensitive_message));
        assert!(!text.contains(directory.0.to_string_lossy().as_ref()));
        Ok(())
    }

    #[test]
    fn shutdown_and_catch_up_use_the_injected_clock_and_sleep() {
        let mut now = 0;
        let mut observed = Vec::new();
        let mut sleeps = Vec::new();
        drive(
            Duration::from_millis(500),
            || {
                now += 1;
                LogTime(now)
            },
            |delay| sleeps.push(delay),
            |at, poll_logs| {
                observed.push((at, poll_logs));
                Ok(match at.0 {
                    1 => Some(NextWake {
                        more_logs: true,
                        notice_wait: None,
                    }),
                    2 => Some(NextWake {
                        more_logs: false,
                        notice_wait: Some(Duration::from_millis(80)),
                    }),
                    3 => Some(NextWake {
                        more_logs: false,
                        notice_wait: None,
                    }),
                    _ => None,
                })
            },
        )
        .unwrap();
        assert_eq!(
            observed,
            [
                (LogTime(1), true),
                (LogTime(2), true),
                (LogTime(3), false),
                (LogTime(4), true)
            ]
        );
        assert_eq!(
            sleeps,
            [Duration::from_millis(80), Duration::from_millis(420)]
        );
    }

    #[test]
    fn watcher_never_places_its_output_in_the_hub_log_folder() {
        let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/replay/synthetic-midnight");
        let inside = AppPaths::resolve(None, Some(&input));
        assert!(check_output_paths(&inside, None, &input, false).is_err());
        let outside = AppPaths::resolve(None, Some(input.parent().unwrap()));
        assert!(check_output_paths(&outside, None, &input, false).is_ok());
        assert!(check_output_paths(&outside, Some(&input.join("icons")), &input, false).is_err());
    }

    #[test]
    fn fanout_delivers_pushes_even_when_one_sink_fails() {
        struct RecordSink(Vec<RuleId>, bool);

        impl NoticeSink for RecordSink {
            fn push(&mut self, notice: &Notice) -> io::Result<()> {
                self.0.push(notice.rule);
                if self.1 {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                Ok(())
            }
        }

        let now = LogTime(0);
        let mut watcher = Watcher::new(WatchConfig::default());
        let mut round = watcher.poll(&FsLogSource::from_optional(None), now, None);
        let mut previous_line = status_text(&round.display);
        let push = Notice {
            rule: RuleId::R1,
            tracker: None,
            episode: 1,
            serial: None,
            conn: None,
            step: Step::Raised,
            at: now,
            target: TrackerLabel::default(),
            host: None,
            repetitions: 1,
            other_count: 0,
            push: true,
            priority: 1,
            channel: Some(Channel::Desktop),
            battery_percent: None,
        };
        round.outputs = vec![
            Output::Notice(Notice {
                push: false,
                ..push.clone()
            }),
            Output::Notice(push),
        ];
        let mut console = RecordSink(Vec::new(), true);
        let mut toast = RecordSink(Vec::new(), false);
        let mut notices = NoticeOutlets {
            config: NotifyConfig::default(),
            client: None,
            console: &mut console,
            desktop: Some(&mut toast),
            overlay: None,
        };
        report(
            round,
            now,
            None,
            &mut notices,
            &mut previous_line,
            &mut AppLog::new(None, now),
        );
        assert_eq!(console.0, [RuleId::R1]);
        assert_eq!(toast.0, [RuleId::R1]);
    }

    #[test]
    fn retries_failed_final_summary_at_periodic_save_or_shutdown() {
        const PRIOR_DATE: &str = "2026-11-27";
        const MIDNIGHT: i64 = 1_795_824_000_000;
        enum Retry {
            Periodic,
            Shutdown,
            ShutdownDuringCatchUp,
        }

        for retry in [
            Retry::Periodic,
            Retry::Shutdown,
            Retry::ShutdownDuringCatchUp,
        ] {
            let scratch = TestDirectory::new().unwrap();
            let input = scratch.0.join("hub-logs");
            let output = scratch.0.join("summary");
            let final_path = output.join(format!("{PRIOR_DATE}.json"));
            fs::create_dir(&input).unwrap();
            fs::write(
                input.join("ViveTrackerServer_20261127.txt"),
                "[2026-11-27 23:59:59.000 +0 0x1 INFO Test] [1] Tracker Server Starts.\n",
            )
            .unwrap();
            fs::write(
                input.join("ViveTrackerServer_20261128.txt"),
                "[2026-11-28 00:00:01.000 +0 0x1 INFO Test] [1] First row after midnight\n",
            )
            .unwrap();
            fs::write(&output, "file blocking summary directory").unwrap();

            let source = FsLogSource::new(input);
            let mut watcher = Watcher::new(WatchConfig::default());
            let mut summaries = SummaryPersistence::new(output.clone());
            let mut console = Console::new(Vec::new());
            let mut notices = NoticeOutlets {
                config: NotifyConfig::default(),
                client: None,
                console: &mut console,
                desktop: None,
                overlay: None,
            };
            let mut previous_line = None;
            let start = LogTime(MIDNIGHT + 1_000);
            let cutoff = LogTime(MIDNIGHT + 601_000);
            let mut log = AppLog::new(None, start);
            // The tailer reads each startup file in its own round.
            for catching_up in [true, false] {
                let round = watcher.poll(&source, start, None);
                assert_eq!(round.catching_up, catching_up);
                report(
                    round,
                    start,
                    Some(&mut summaries),
                    &mut notices,
                    &mut previous_line,
                    &mut log,
                );
            }

            let round = watcher.poll(&source, cutoff, None);
            let expected = round
                .summaries
                .iter()
                .find_map(|write| match write {
                    SummaryWrite::Daily(day) if day.date == PRIOR_DATE && day.is_final => {
                        Some(serde_json::to_value(day).unwrap())
                    }
                    _ => None,
                })
                .expect("prior day is finalized before the failed write");
            report(
                round,
                cutoff,
                Some(&mut summaries),
                &mut notices,
                &mut previous_line,
                &mut log,
            );
            assert!(!final_path.is_file());
            assert!(summaries.pending_finals.contains_key(PRIOR_DATE));
            fs::remove_file(&output).unwrap();

            match retry {
                Retry::Periodic => {
                    let now = LogTime(cutoff.0 + 60_000);
                    let round = watcher.poll(&source, now, None);
                    assert!(round.periodic_summary);
                    assert!(round.summaries.iter().all(|write| {
                        !matches!(write, SummaryWrite::Daily(day) if day.date == PRIOR_DATE)
                    }));
                    report(
                        round,
                        now,
                        Some(&mut summaries),
                        &mut notices,
                        &mut previous_line,
                        &mut log,
                    );
                }
                Retry::Shutdown | Retry::ShutdownDuringCatchUp => {
                    watcher.catching_up = matches!(retry, Retry::ShutdownDuringCatchUp);
                    summaries.finish(&watcher, LogTime(cutoff.0 + 1_000), &mut log);
                    assert_eq!(
                        output.join("2026-11-28.json").is_file(),
                        !watcher.catching_up
                    );
                }
            }
            assert!(summaries.pending_finals.is_empty());
            let actual: serde_json::Value =
                serde_json::from_slice(&fs::read(final_path).unwrap()).unwrap();
            assert_eq!(actual, expected);
        }
    }

    #[cfg(windows)]
    #[test]
    fn measures_read_only_process_probe_with_both_server_inventories() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/replay/synthetic-midnight");
        let source = FsLogSource::new(root);
        let mut process = HubProcess;
        let mut watcher = Watcher::new(WatchConfig::default());
        for _ in 0..5 {
            let mut data = Vec::new();
            watcher.probe(
                &source,
                wall_time(),
                &mut |names| process.check(names),
                &mut data,
            );
            let timing = data.first().expect("process timing diagnostic");
            // Write directly so CI records the measurement on success too.
            writeln!(io::stderr().lock(), "OPENUT_PROCESS_PROBE {timing}").unwrap();
        }
    }
}
