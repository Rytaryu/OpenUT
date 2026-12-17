//! Persist UI choices before making them available to the pose loop.

use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::config::{EstimateMode, RunConfig};

#[cfg(any(windows, test))]
pub(super) fn mode_log(mode: EstimateMode) -> &'static str {
    match mode {
        EstimateMode::Hold => "位置の推定の設定を変更しました（estimate_mode=hold）。",
        EstimateMode::Estimate => "位置の推定の設定を変更しました（estimate_mode=estimate）。",
    }
}

struct State {
    mode: EstimateMode,
    pending: VecDeque<EstimateMode>,
    closed: bool,
}

#[derive(Clone)]
pub struct EstimateControl {
    config: Option<PathBuf>,
    state: Arc<Mutex<State>>,
    writer: Arc<Mutex<()>>,
}

impl EstimateControl {
    pub fn open(config_path: Option<&Path>) -> Self {
        let paths = crate::paths::AppPaths::resolve(config_path, None);
        let (config, _) = RunConfig::read(paths.config.as_deref());
        Self::new(paths.config, config.estimate.mode)
    }

    pub(super) fn new(config: Option<PathBuf>, mode: EstimateMode) -> Self {
        Self {
            config,
            state: Arc::new(Mutex::new(State {
                mode,
                pending: VecDeque::new(),
                closed: false,
            })),
            writer: Arc::new(Mutex::new(())),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn snapshot(&self) -> EstimateMode {
        self.lock().mode
    }

    pub fn select(&self, mode: EstimateMode) -> Result<(), String> {
        self.select_with(mode, RunConfig::save_estimate_mode)
            .map_err(|error| {
                crate::watcher::log_ui_failure("位置の推定の設定の保存", error.kind());
                "設定を保存できませんでした".to_owned()
            })
    }

    fn select_with(
        &self,
        mode: EstimateMode,
        persist: impl FnOnce(&Path, EstimateMode) -> io::Result<()>,
    ) -> io::Result<()> {
        // Serialize read/modify/write operations without holding the short
        // publication lock across file IO. An earlier success remains drainable.
        let _writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        if self.lock().closed {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let path = self.config.as_deref().ok_or(io::ErrorKind::NotFound)?;
        persist(path, mode)?;
        let mut state = self.lock();
        if state.closed {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        if state.mode != mode {
            state.mode = mode;
            state.pending.push_back(mode);
        }
        Ok(())
    }

    #[cfg(any(windows, test))]
    pub(super) fn take_pending(&self) -> VecDeque<EstimateMode> {
        match self.state.try_lock() {
            Ok(mut state) => std::mem::take(&mut state.pending),
            Err(std::sync::TryLockError::Poisoned(error)) => {
                std::mem::take(&mut error.into_inner().pending)
            }
            Err(std::sync::TryLockError::WouldBlock) => VecDeque::new(),
        }
    }

    #[cfg(any(windows, test))]
    pub(super) fn close(&self) {
        self.lock().closed = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn control() -> EstimateControl {
        EstimateControl::new(
            Some(PathBuf::from("synthetic-config.toml")),
            EstimateMode::Estimate,
        )
    }

    #[test]
    fn failed_persistence_leaves_both_switch_and_runtime_unchanged() {
        let control = control();
        assert!(
            control
                .select_with(EstimateMode::Hold, |_, _| Err(
                    io::ErrorKind::PermissionDenied.into()
                ))
                .is_err()
        );
        assert_eq!(control.snapshot(), EstimateMode::Estimate);
        assert!(control.take_pending().is_empty());
    }

    #[test]
    fn successful_changes_retain_fifo_order_until_the_next_pose_loop() {
        let control = control();
        for mode in [
            EstimateMode::Hold,
            EstimateMode::Estimate,
            EstimateMode::Hold,
        ] {
            control.select_with(mode, |_, _| Ok(())).unwrap();
        }
        assert_eq!(
            control.take_pending(),
            [
                EstimateMode::Hold,
                EstimateMode::Estimate,
                EstimateMode::Hold
            ]
        );
        assert!(control.take_pending().is_empty());
    }

    #[test]
    fn shutdown_rejects_new_changes_without_touching_the_file() {
        let control = control();
        control
            .select_with(EstimateMode::Hold, |_, _| Ok(()))
            .unwrap();
        control.close();
        assert!(
            control
                .select_with(EstimateMode::Estimate, |_, _| panic!(
                    "closed UI must not write"
                ))
                .is_err()
        );
        assert_eq!(control.take_pending(), [EstimateMode::Hold]);
        assert_eq!(control.snapshot(), EstimateMode::Hold);
    }

    #[test]
    fn a_slow_settings_write_never_waits_on_the_pose_thread() {
        let control = control();
        let writer = control.clone();
        let (started, writing) = std::sync::mpsc::sync_channel(0);
        let (release, released) = std::sync::mpsc::sync_channel(0);
        let thread = std::thread::spawn(move || {
            writer
                .select_with(EstimateMode::Hold, |_, _| {
                    started.send(()).unwrap();
                    released.recv().unwrap();
                    Ok(())
                })
                .unwrap();
        });
        writing.recv().unwrap();
        assert!(control.take_pending().is_empty());
        release.send(()).unwrap();
        thread.join().unwrap();
        assert_eq!(control.take_pending(), [EstimateMode::Hold]);
    }

    #[test]
    fn an_earlier_success_remains_available_during_the_next_slow_write() {
        let control = control();
        control
            .select_with(EstimateMode::Hold, |_, _| Ok(()))
            .unwrap();
        let writer = control.clone();
        let (started, writing) = std::sync::mpsc::sync_channel(0);
        let (release, released) = std::sync::mpsc::sync_channel(0);
        let thread = std::thread::spawn(move || {
            writer
                .select_with(EstimateMode::Estimate, |_, _| {
                    started.send(()).unwrap();
                    released.recv().unwrap();
                    Ok(())
                })
                .unwrap();
        });
        writing.recv().unwrap();
        assert_eq!(control.snapshot(), EstimateMode::Hold);
        assert_eq!(control.take_pending(), [EstimateMode::Hold]);
        release.send(()).unwrap();
        thread.join().unwrap();
        assert_eq!(control.take_pending(), [EstimateMode::Estimate]);
    }

    #[test]
    fn shutdown_during_a_write_does_not_publish_its_late_result() {
        let control = control();
        control
            .select_with(EstimateMode::Hold, |_, _| Ok(()))
            .unwrap();
        let writer = control.clone();
        let (started, writing) = std::sync::mpsc::sync_channel(0);
        let (release, released) = std::sync::mpsc::sync_channel(0);
        let thread = std::thread::spawn(move || {
            writer.select_with(EstimateMode::Estimate, |_, _| {
                started.send(()).unwrap();
                released.recv().unwrap();
                Ok(())
            })
        });
        writing.recv().unwrap();
        control.close();
        assert_eq!(control.take_pending(), [EstimateMode::Hold]);
        release.send(()).unwrap();
        assert_eq!(
            thread.join().unwrap().unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        assert_eq!(control.snapshot(), EstimateMode::Hold);
        assert!(control.take_pending().is_empty());
    }

    #[test]
    fn mode_log_contains_only_a_single_coordinate_free_setting_line() {
        for (mode, name) in [
            (EstimateMode::Hold, "hold"),
            (EstimateMode::Estimate, "estimate"),
        ] {
            let line = mode_log(mode);
            assert_eq!(line.lines().count(), 1);
            assert!(line.contains(&format!("estimate_mode={name}")));
            assert!(!line.contains("source"));
            assert!(!line.contains("position"));
            assert!(!line.contains("rotation"));
        }
    }
}
