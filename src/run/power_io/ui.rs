//! The W14 desktop sends actions; the run thread owns all power state and I/O.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use openut_core::display::DisplayModel;
use openut_runtime::power::{PowerAction, PowerBlock, PowerView};

use crate::run::frequency::FrequencySettings;
use crate::run::{RunOptions, Trial};

#[derive(Clone, Debug, PartialEq)]
pub struct PowerSnapshot {
    pub display: DisplayModel,
    pub power: PowerView,
    /// Same order as display.devices; retain the action while busy for its slot metadata.
    pub row_actions: Vec<Option<PowerAction>>,
}

#[derive(Default)]
struct Latest {
    snapshot: Option<PowerSnapshot>,
    blocked: VecDeque<PowerBlock>,
}

pub struct PowerUiSession {
    frequency: FrequencySettings,
    actions: SyncSender<PowerAction>,
    latest: Arc<Mutex<Latest>>,
    stop: Arc<AtomicBool>,
    quit: Arc<AtomicBool>,
    worker: JoinHandle<Result<(), String>>,
}

impl PowerUiSession {
    pub fn spawn(options: RunOptions) -> Result<Self, String> {
        if options.trial != Some(Trial::W14) {
            return Err("電源の試験には --try W14 が必要です。".to_owned());
        }
        let frequency = FrequencySettings::open(options.config_path.as_deref());
        let (actions, incoming) = mpsc::sync_channel(4);
        let latest = Arc::new(Mutex::new(Latest::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let quit = Arc::new(AtomicBool::new(false));
        let runtime = PowerUiRuntime {
            frequency: frequency.clone(),
            incoming,
            latest: Arc::clone(&latest),
            stop: Arc::clone(&stop),
            quit: Arc::clone(&quit),
        };
        let worker = thread::Builder::new()
            .name("openut-power-runtime".to_owned())
            .spawn(move || crate::run::windows::start_power(options, runtime))
            .map_err(|_| "電源の試験を開始できませんでした。".to_owned())?;
        Ok(Self {
            frequency,
            actions,
            latest,
            stop,
            quit,
            worker,
        })
    }

    pub fn frequency(&self) -> FrequencySettings {
        self.frequency.clone()
    }

    pub fn snapshot(&self) -> Option<PowerSnapshot> {
        self.latest.lock().ok()?.snapshot.clone()
    }

    pub fn take_blocked(&self) -> Option<PowerBlock> {
        self.latest.lock().ok()?.blocked.pop_front()
    }

    pub fn action(&self, action: PowerAction) -> Result<(), String> {
        self.actions
            .try_send(action)
            .map_err(|_| "電源の操作を受け付けられませんでした。".to_owned())
    }

    pub fn finished(&self) -> bool {
        self.worker.is_finished()
    }

    pub fn finish(self, _user_quit: bool) -> Result<(), String> {
        // Capture also owns `stop`; the separate quit request is never cleared by recovery.
        // Quitting is deliberately not a power action.
        self.quit.store(true, Ordering::Relaxed);
        self.stop.store(true, Ordering::Relaxed);
        self.worker
            .join()
            .map_err(|_| "電源の処理が中断されました。".to_owned())?
    }
}

pub(in crate::run) struct PowerUiRuntime {
    frequency: FrequencySettings,
    incoming: Receiver<PowerAction>,
    latest: Arc<Mutex<Latest>>,
    stop: Arc<AtomicBool>,
    quit: Arc<AtomicBool>,
}

impl PowerUiRuntime {
    pub(in crate::run) fn frequency(&self) -> FrequencySettings {
        self.frequency.clone()
    }
    pub(in crate::run) fn quit_requested(&self) -> bool {
        self.quit.load(Ordering::Relaxed)
    }
    pub(in crate::run) fn stop_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stop)
    }
    pub(in crate::run) fn next_action(&self) -> Option<PowerAction> {
        self.incoming.try_recv().ok()
    }
    pub(in crate::run) fn publish(&self, snapshot: PowerSnapshot) {
        if let Ok(mut latest) = self.latest.lock() {
            latest.snapshot = Some(snapshot);
        }
    }
    pub(in crate::run) fn blocked(&self, reason: PowerBlock) {
        if let Ok(mut latest) = self.latest.lock() {
            // Multiple drops from one AllOff request represent one dialog.
            if latest.blocked.back() != Some(&reason) {
                latest.blocked.push_back(reason);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub_camera_rate::{CameraRate, Source};
    use std::time::Duration;

    #[test]
    fn user_quit_joins_a_worker_already_stopped_by_dongle_removal_without_an_action() {
        let (actions, incoming) = mpsc::sync_channel(4);
        let latest = Arc::new(Mutex::new(Latest::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let quit = Arc::new(AtomicBool::new(false));
        let frequency = FrequencySettings::new(None, CameraRate::Hz60, Source::Default);
        let runtime = PowerUiRuntime {
            frequency: frequency.clone(),
            incoming,
            latest: Arc::clone(&latest),
            stop: Arc::clone(&stop),
            quit: Arc::clone(&quit),
        };
        let (ready, waiting) = mpsc::sync_channel(1);
        let worker = thread::spawn(move || {
            runtime.stop.store(true, Ordering::Relaxed);
            ready.send(()).unwrap();
            while !runtime.quit_requested() {
                thread::yield_now();
            }
            assert!(
                runtime.next_action().is_none(),
                "quit cannot enqueue a power action"
            );
            Ok(())
        });
        waiting.recv_timeout(Duration::from_secs(2)).unwrap();
        let session = PowerUiSession {
            frequency,
            actions,
            latest,
            stop,
            quit,
            worker,
        };
        let (finished, completion) = mpsc::sync_channel(1);
        thread::spawn(move || {
            finished.send(session.finish(true)).unwrap();
        });
        assert_eq!(
            completion.recv_timeout(Duration::from_secs(2)).unwrap(),
            Ok(())
        );
    }
}
