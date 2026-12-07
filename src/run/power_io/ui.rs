//! The W14 desktop sends actions; the run thread owns all power state and I/O.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};

use openut_core::display::DisplayModel;
use openut_runtime::power::{PowerAction, PowerBlock, PowerView};

use crate::run::frequency::FrequencySettings;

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

pub(in crate::run) struct PowerUiControl {
    actions: SyncSender<PowerAction>,
    latest: Arc<Mutex<Latest>>,
}

pub(in crate::run) fn channel(
    frequency: FrequencySettings,
    stop: Arc<AtomicBool>,
    quit: Arc<AtomicBool>,
) -> (PowerUiControl, PowerUiRuntime) {
    let (actions, incoming) = mpsc::sync_channel(4);
    let latest = Arc::new(Mutex::new(Latest::default()));
    let runtime = PowerUiRuntime {
        frequency,
        incoming,
        latest: Arc::clone(&latest),
        stop,
        quit,
    };
    (PowerUiControl { actions, latest }, runtime)
}

impl PowerUiControl {
    pub(in crate::run) fn snapshot(&self) -> Option<PowerSnapshot> {
        self.latest.lock().ok()?.snapshot.clone()
    }

    pub(in crate::run) fn take_blocked(&self) -> Option<PowerBlock> {
        self.latest.lock().ok()?.blocked.pop_front()
    }

    pub(in crate::run) fn action(&self, action: PowerAction) -> Result<(), String> {
        self.actions
            .try_send(action)
            .map_err(|_| "操作を受け付けられませんでした。もう一度押してください".to_owned())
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

    #[test]
    fn a_shared_quit_stops_the_runtime_without_enqueuing_a_power_action() {
        let stop = Arc::new(AtomicBool::new(false));
        let quit = Arc::new(AtomicBool::new(false));
        let frequency = FrequencySettings::new(None, CameraRate::Hz60, Source::Default);
        let (_control, runtime) = channel(frequency, Arc::clone(&stop), Arc::clone(&quit));
        assert!(!runtime.quit_requested());
        quit.store(true, Ordering::Relaxed);
        stop.store(true, Ordering::Relaxed);
        assert!(runtime.quit_requested());
        assert!(runtime.stop_flag().load(Ordering::Relaxed));
        assert!(
            runtime.next_action().is_none(),
            "quit cannot enqueue PowerOff"
        );
    }

    #[test]
    fn explicit_power_requests_and_blocked_replies_stay_on_their_channel() {
        let frequency = FrequencySettings::new(None, CameraRate::Hz60, Source::Default);
        let (control, runtime) = channel(
            frequency,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        control.action(PowerAction::AllOff).unwrap();
        assert_eq!(runtime.next_action(), Some(PowerAction::AllOff));
        assert!(runtime.next_action().is_none());
        runtime.blocked(PowerBlock::CaptureOverflow);
        runtime.blocked(PowerBlock::CaptureOverflow);
        assert_eq!(control.take_blocked(), Some(PowerBlock::CaptureOverflow));
        assert_eq!(control.take_blocked(), None);
    }
}
