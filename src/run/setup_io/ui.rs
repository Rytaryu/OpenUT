//! Carries UI controls and setup snapshots across the runtime thread boundary.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};

use openut_core::display::{DeviceRow, DisplayModel};
use openut_runtime::setup::scan::ReachAngles;
use openut_runtime::setup::{Failure, SetupView};

use super::SetupStartError;
use crate::run::ActionRejected;
use crate::run::frequency::FrequencySettings;
use crate::run::setup_cue::SetupAudioCue;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetupAction {
    Start,
    Cancel,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SetupSnapshot {
    pub display: DisplayModel,
    pub view: SetupView,
    pub restart_required: Option<Failure>,
    pub host: Option<DeviceRow>,
    pub reach_angles: ReachAngles,
}

#[derive(Default)]
struct Latest {
    snapshot: Option<SetupSnapshot>,
    start_reply: Option<Result<(), SetupStartError>>,
}

pub(in crate::run) struct SetupUiControl {
    actions: SyncSender<SetupAction>,
    latest: Arc<Mutex<Latest>>,
}

pub(in crate::run) fn channel(
    frequency: FrequencySettings,
    stop: Arc<AtomicBool>,
    quit: Arc<AtomicBool>,
    cues: SyncSender<SetupAudioCue>,
) -> (SetupUiControl, SetupUiRuntime) {
    let (actions, incoming) = mpsc::sync_channel(4);
    let latest = Arc::new(Mutex::new(Latest::default()));
    let runtime = SetupUiRuntime {
        incoming,
        frequency,
        latest: Arc::clone(&latest),
        stop,
        quit,
        cues,
    };
    (SetupUiControl { actions, latest }, runtime)
}

impl SetupUiControl {
    pub(in crate::run) fn snapshot(&self) -> Option<SetupSnapshot> {
        self.latest.lock().ok()?.snapshot.clone()
    }

    pub(in crate::run) fn take_start_reply(&self) -> Option<Result<(), SetupStartError>> {
        self.latest.lock().ok()?.start_reply.take()
    }

    pub(in crate::run) fn action(&self, action: SetupAction) -> Result<(), ActionRejected> {
        self.actions.try_send(action).map_err(|_| ActionRejected)
    }
}

pub(in crate::run) struct SetupUiRuntime {
    incoming: Receiver<SetupAction>,
    frequency: FrequencySettings,
    latest: Arc<Mutex<Latest>>,
    stop: Arc<AtomicBool>,
    quit: Arc<AtomicBool>,
    cues: SyncSender<SetupAudioCue>,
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

    pub(in crate::run) fn cue_sender(&self) -> SyncSender<SetupAudioCue> {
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
