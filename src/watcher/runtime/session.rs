//! Controls the shared watcher loop from the desktop event loop.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};

use openut_core::display::DisplayModel;

use crate::config::{NotifyConfig, WatchConfig};
use crate::discover;
use crate::paths::AppPaths;

use super::{check_output_paths, run_watch, toast_icon_dir};

#[derive(Clone)]
pub(super) struct Selections {
    pub(super) log_dir: Option<PathBuf>,
    pub(super) notify: NotifyConfig,
}

struct State {
    selections: Selections,
    display: Option<DisplayModel>,
    error: Option<String>,
}

pub(super) struct DesktopState {
    state: Mutex<State>,
    stopping: AtomicBool,
}

impl DesktopState {
    fn new(config: &WatchConfig) -> Self {
        Self {
            state: Mutex::new(State {
                selections: Selections {
                    log_dir: config.log_dir.clone(),
                    notify: config.notify,
                },
                display: None,
                error: None,
            }),
            stopping: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn selections(&self) -> Selections {
        self.lock().selections.clone()
    }

    pub(super) fn publish(&self, display: &DisplayModel) {
        let mut state = self.lock();
        if state.display.as_ref() != Some(display) {
            state.display = Some(display.clone());
        }
    }

    pub(super) fn stopping(&self) -> bool {
        self.stopping.load(Ordering::Relaxed)
    }
}

/// The desktop watcher owns one worker. Dropping it finishes writing summaries.
pub struct WatchSession {
    paths: AppPaths,
    state: Arc<DesktopState>,
    worker: Option<JoinHandle<()>>,
    tracking_wait_s: u64,
}

impl WatchSession {
    pub fn spawn() -> Result<Self, String> {
        let paths = AppPaths::resolve(None, None);
        let (config, warning) = WatchConfig::read(paths.config.as_deref());
        let tracking_wait_s = config.engine.rules.r5.wait_s;
        let state = Arc::new(DesktopState::new(&config));
        let worker_state = Arc::clone(&state);
        let worker_paths = paths.clone();
        let worker = thread::Builder::new()
            .name("openut-watch".into())
            .spawn(move || {
                if let Err(error) =
                    run_watch(None, worker_paths, config, warning, Some(&worker_state))
                {
                    worker_state.lock().error = Some(error);
                }
            })
            .map_err(|_| "VIVE Hubのログを読み始められませんでした。".to_owned())?;
        Ok(Self {
            paths,
            state,
            worker: Some(worker),
            tracking_wait_s,
        })
    }

    pub fn display(&self) -> Option<DisplayModel> {
        self.state.lock().display.clone()
    }

    pub fn error(&self) -> Option<String> {
        self.state.lock().error.clone()
    }

    pub fn notify(&self) -> NotifyConfig {
        self.state.lock().selections.notify
    }

    pub fn tracking_wait_s(&self) -> u64 {
        self.tracking_wait_s
    }

    pub fn set_log_dir(&self, path: PathBuf) -> Result<(), String> {
        if !discover::has_server_log(&path) {
            return Err(
                "このフォルダーにはVIVE Hubのログがありません。\n選び直してください".into(),
            );
        }
        let mut state = self.state.lock();
        let selections = Selections {
            log_dir: Some(path),
            notify: state.selections.notify,
        };
        self.save(&mut state, selections)
    }

    pub fn set_notify(&self, notify: NotifyConfig) -> Result<(), String> {
        let mut state = self.state.lock();
        let selections = Selections {
            log_dir: state.selections.log_dir.clone(),
            notify,
        };
        self.save(&mut state, selections)
    }

    fn save(&self, state: &mut State, selections: Selections) -> Result<(), String> {
        if let Some(error) = &state.error {
            return Err(error.clone());
        }
        let config = self
            .paths
            .config
            .as_deref()
            .ok_or("設定の保存先を確認できませんでした")?;
        let discovered = discover::log_dir(None, selections.log_dir.as_deref());
        let icons = toast_icon_dir(&self.paths);
        for input in selections.log_dir.iter().chain(discovered.iter()) {
            check_output_paths(&self.paths, icons.as_deref(), input, true)?;
        }
        WatchConfig::save_selections(config, selections.log_dir.as_deref(), selections.notify)
            .map_err(|error| {
                super::log_ui_failure_in(
                    self.paths.app_log_dir.clone(),
                    "設定の保存",
                    error.kind(),
                );
                "設定を保存できませんでした。".to_owned()
            })?;
        state.selections = selections;
        if let Some(worker) = &self.worker {
            worker.thread().unpark();
        }
        Ok(())
    }
}

impl Drop for WatchSession {
    fn drop(&mut self) {
        self.state.stopping.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use openut_core::display::WatchHealth;
    use openut_core::time::{LogDate, LogTime, UtcOffset};

    use crate::paths::TestDirectory;
    use crate::source_fs::FsLogSource;
    use crate::watcher::Watcher;

    use super::*;

    #[test]
    fn failed_notification_save_keeps_the_saved_switch_then_recovers_without_losing_settings()
    -> Result<(), Box<dyn std::error::Error>> {
        let original = "[watch]\npoll_ms = 750\n\n[notify]\nsteamvr = true\ndesktop = false\n\n[tracker]\ncamera_fps = 60\n\n[k4]\nsend_gap_ms = 17\n";
        for change_steamvr in [true, false] {
            let directory = TestDirectory::new()?;
            let path = directory.0.join("config.toml");
            let backup = directory.0.join("saved-config.toml");
            fs::write(&path, original)?;
            let (config, warning) = WatchConfig::read(Some(&path));
            assert_eq!(warning, None);
            let saved_notify = config.notify;
            let session = WatchSession {
                paths: AppPaths::resolve(Some(&path), Some(&directory.0)),
                state: Arc::new(DesktopState::new(&config)),
                worker: None,
                tracking_wait_s: config.engine.rules.r5.wait_s,
            };
            let requested = if change_steamvr {
                NotifyConfig {
                    steamvr: false,
                    ..saved_notify
                }
            } else {
                NotifyConfig {
                    desktop: true,
                    ..saved_notify
                }
            };

            // A directory cannot be read as a config file, even with elevated permissions.
            fs::rename(&path, &backup)?;
            fs::create_dir(&path)?;
            assert!(session.set_notify(requested).is_err());
            assert_eq!(session.notify(), saved_notify);
            assert_eq!(session.state.selections().notify, saved_notify);
            assert_eq!(fs::read_to_string(&backup)?, original);
            let log_dir = session
                .paths
                .app_log_dir
                .as_ref()
                .ok_or("synthetic log destination")?;
            let logs = fs::read_dir(log_dir)?.collect::<std::io::Result<Vec<_>>>()?;
            assert_eq!(logs.len(), 1);
            let diagnostic = fs::read_to_string(logs[0].path())?;
            assert!(diagnostic.contains("設定の保存に失敗しました（"));
            assert!(!diagnostic.contains(path.to_string_lossy().as_ref()));

            fs::remove_dir(&path)?;
            fs::rename(&backup, &path)?;
            session.set_notify(requested)?;
            assert_eq!(session.notify(), requested);
            assert_eq!(session.state.selections().notify, requested);
            let (saved, warning) = WatchConfig::read(Some(&path));
            assert_eq!(warning, None);
            assert_eq!(saved.notify, requested);

            let mut expected: toml::Table = toml::from_str(original)?;
            let notifications = expected
                .get_mut("notify")
                .and_then(toml::Value::as_table_mut)
                .ok_or("synthetic notification table")?;
            notifications.insert(
                "steamvr".to_owned(),
                toml::Value::Boolean(requested.steamvr),
            );
            notifications.insert(
                "desktop".to_owned(),
                toml::Value::Boolean(requested.desktop),
            );
            let actual: toml::Table = toml::from_str(&fs::read_to_string(&path)?)?;
            assert_eq!(actual, expected);
        }
        Ok(())
    }

    #[test]
    fn choosing_a_log_folder_changes_health_and_preserves_other_settings()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        let logs = directory.0.join("selected");
        fs::create_dir(&logs)?;
        fs::write(&path, "[watch]\npoll_ms = 750\n")?;
        let (config, warning) = WatchConfig::read(Some(&path));
        assert_eq!(warning, None);
        let session = WatchSession {
            paths: AppPaths::resolve(Some(&path), Some(&directory.0)),
            state: Arc::new(DesktopState::new(&config)),
            worker: None,
            tracking_wait_s: config.engine.rules.r5.wait_s,
        };
        let now = LogTime::from_local(
            LogDate {
                year: 2026,
                month: 11,
                day: 27,
            },
            12,
            0,
            0,
            0,
            UtcOffset(540),
        )
        .ok_or("synthetic date")?;
        let initial = Watcher::new(config).poll(&FsLogSource::from_optional(None), now, None);
        assert_eq!(initial.health, WatchHealth::NotFound);
        assert!(initial.display.pick_folder);
        assert!(session.set_log_dir(logs.clone()).is_err());
        assert_eq!(fs::read_to_string(&path)?, "[watch]\npoll_ms = 750\n");

        let line = "[2026-11-27 12:00:00.000 +9 0x1 INFO OETServer::CheckHostIsStarted] [1] Host running state:2 to 2\n";
        let bytes = [0xff, 0xfe]
            .into_iter()
            .chain(line.encode_utf16().flat_map(u16::to_le_bytes))
            .collect::<Vec<_>>();
        fs::write(logs.join("ViveTrackerServer_20261127.txt"), bytes)?;
        session.set_log_dir(logs.clone())?;
        let notify = NotifyConfig {
            steamvr: false,
            desktop: true,
        };
        session.set_notify(notify)?;
        let (saved, warning) = WatchConfig::read(Some(&path));
        assert_eq!(warning, None);
        assert_eq!(saved.log_dir.as_ref(), Some(&logs));
        assert_eq!(saved.poll_ms, 750);
        assert_eq!(saved.notify, notify);
        let active = Watcher::new(saved).poll(&FsLogSource::new(logs), now, None);
        assert_eq!(active.health, WatchHealth::Ok);
        assert!(!active.display.pick_folder);
        Ok(())
    }
}
