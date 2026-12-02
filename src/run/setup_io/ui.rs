//! Carries UI controls and setup snapshots across the runtime thread boundary.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use openut_core::display::{DeviceRow, DisplayModel};
use openut_runtime::setup::{Failure, SetupView};

use crate::run::frequency::FrequencySettings;
use crate::run::{RunOptions, Trial, setup_cue::SetupCue};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetupAction {
    Start,
    Cancel,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetupStartError {
    Blocked(Failure),
    RestartRequired(Failure),
    AwaitingOutcome,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SetupSnapshot {
    pub display: DisplayModel,
    pub view: SetupView,
    pub restart_required: Option<Failure>,
    pub host: Option<DeviceRow>,
    pub reach_tol_deg: f64,
}

#[derive(Default)]
struct Latest {
    snapshot: Option<SetupSnapshot>,
    start_reply: Option<Result<(), SetupStartError>>,
}

pub struct SetupUiSession {
    actions: SyncSender<SetupAction>,
    frequency: FrequencySettings,
    latest: Arc<Mutex<Latest>>,
    stop: Arc<AtomicBool>,
    quit: Arc<AtomicBool>,
    worker: JoinHandle<Result<(), String>>,
}

impl SetupUiSession {
    pub fn spawn(options: RunOptions, cues: SyncSender<SetupCue>) -> Result<Self, String> {
        if options.trial != Some(Trial::K6) {
            return Err("セットアップの試験には --try K6 が必要です。".to_owned());
        }
        let (actions, incoming) = mpsc::sync_channel(4);
        let frequency = FrequencySettings::open(options.config_path.as_deref());
        let latest = Arc::new(Mutex::new(Latest::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let quit = Arc::new(AtomicBool::new(false));
        let runtime = SetupUiRuntime {
            incoming,
            frequency: frequency.clone(),
            latest: Arc::clone(&latest),
            stop: Arc::clone(&stop),
            quit: Arc::clone(&quit),
            cues,
        };
        let worker = thread::Builder::new()
            .name("openut-setup-runtime".to_owned())
            .spawn(move || crate::run::windows::start_setup_ui(options, runtime))
            .map_err(|_| "セットアップの試験を開始できませんでした。".to_owned())?;
        Ok(Self {
            actions,
            frequency,
            latest,
            stop,
            quit,
            worker,
        })
    }

    pub fn snapshot(&self) -> Option<SetupSnapshot> {
        self.latest.lock().ok()?.snapshot.clone()
    }

    pub fn frequency(&self) -> FrequencySettings {
        self.frequency.clone()
    }

    pub fn take_start_reply(&self) -> Option<Result<(), SetupStartError>> {
        self.latest.lock().ok()?.start_reply.take()
    }

    pub fn action(&self, action: SetupAction) -> Result<(), String> {
        self.actions
            .try_send(action)
            .map_err(|_| "セットアップの操作を受け付けられませんでした。".to_owned())
    }

    pub fn finished(&self) -> bool {
        self.worker.is_finished()
    }

    pub fn finish(self) -> Result<(), String> {
        self.quit.store(true, Ordering::Relaxed);
        self.stop.store(true, Ordering::Relaxed);
        self.worker
            .join()
            .map_err(|_| "セットアップの処理が中断されました。".to_owned())?
    }
}

pub(in crate::run) struct SetupUiRuntime {
    incoming: Receiver<SetupAction>,
    frequency: FrequencySettings,
    latest: Arc<Mutex<Latest>>,
    stop: Arc<AtomicBool>,
    quit: Arc<AtomicBool>,
    cues: SyncSender<SetupCue>,
}

impl SetupUiRuntime {
    pub(in crate::run) fn frequency(&self) -> FrequencySettings {
        self.frequency.clone()
    }

    pub(in crate::run) fn stop_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stop)
    }

    pub(in crate::run) fn quit_requested(&self) -> bool {
        self.quit.load(Ordering::Relaxed)
    }

    pub(in crate::run) fn cue_sender(&self) -> SyncSender<SetupCue> {
        self.cues.clone()
    }

    pub(in crate::run) fn next_action(&self) -> Option<SetupAction> {
        self.incoming.try_recv().ok()
    }

    pub(in crate::run) fn publish(&self, snapshot: SetupSnapshot) {
        if let Ok(mut latest) = self.latest.lock() {
            latest.snapshot = Some(snapshot);
        }
    }

    pub(in crate::run) fn reply_to_start(&self, reply: Result<(), SetupStartError>) {
        if let Ok(mut latest) = self.latest.lock() {
            latest.start_reply = Some(reply);
        }
    }
}
