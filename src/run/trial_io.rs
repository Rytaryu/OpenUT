//! One desktop session and one runtime thread for every explicit trial scope.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(windows)]
use std::sync::mpsc::SyncSender;
#[cfg(windows)]
use std::thread;
use std::thread::JoinHandle;

use openut_runtime::pairing::PairingAction;
use openut_runtime::power::{PowerAction, PowerBlock};

#[cfg(windows)]
use super::RunOptions;
use super::frequency::FrequencySettings;
use super::pairing_io::{self, PairingSnapshot, PairingUiControl};
use super::power_io::{self, PowerSnapshot, PowerUiControl};
#[cfg(windows)]
use super::setup_cue::SetupCue;
use super::setup_io::{self, SetupAction, SetupSnapshot, SetupStartError, SetupUiControl};

pub struct TrialUiSession {
    pairing: PairingUiControl,
    setup: SetupUiControl,
    power: PowerUiControl,
    frequency: FrequencySettings,
    stop: Arc<AtomicBool>,
    quit: Arc<AtomicBool>,
    worker: JoinHandle<Result<(), String>>,
}

impl TrialUiSession {
    #[cfg(windows)]
    pub fn spawn(options: RunOptions, cues: SyncSender<SetupCue>) -> Result<Self, String> {
        let frequency = FrequencySettings::open(options.config_path.as_deref());
        let stop = Arc::new(AtomicBool::new(false));
        let quit = Arc::new(AtomicBool::new(false));
        let (pairing, pairing_runtime) = pairing_io::channel(frequency.clone());
        let (setup, setup_runtime) = setup_io::channel(
            frequency.clone(),
            Arc::clone(&stop),
            Arc::clone(&quit),
            cues,
        );
        let (power, power_runtime) =
            power_io::channel(frequency.clone(), Arc::clone(&stop), Arc::clone(&quit));
        let worker = thread::Builder::new()
            .name("openut-trial-runtime".to_owned())
            .spawn(move || {
                super::windows::start_trial(options, pairing_runtime, setup_runtime, power_runtime)
            })
            .map_err(|_| "試し用の処理を開始できませんでした。".to_owned())?;
        Ok(Self {
            pairing,
            setup,
            power,
            frequency,
            stop,
            quit,
            worker,
        })
    }

    pub fn take_pairing_open_reply(
        &self,
    ) -> Option<Result<bool, openut_runtime::pairing::PairingBlock>> {
        self.pairing.take_open_reply()
    }

    pub fn pairing_snapshot(&self) -> Option<PairingSnapshot> {
        self.pairing.snapshot()
    }
    pub fn setup_snapshot(&self) -> Option<SetupSnapshot> {
        self.setup.snapshot()
    }
    pub fn power_snapshot(&self) -> Option<PowerSnapshot> {
        self.power.snapshot()
    }
    pub fn pairing_action(&self, action: PairingAction) -> Result<(), String> {
        self.pairing.action(action)
    }
    pub fn setup_action(&self, action: SetupAction) -> Result<(), String> {
        self.setup.action(action)
    }
    pub fn power_action(&self, action: PowerAction) -> Result<(), String> {
        self.power.action(action)
    }
    pub fn take_start_reply(&self) -> Option<Result<(), SetupStartError>> {
        self.setup.take_start_reply()
    }
    pub fn take_power_blocked(&self) -> Option<PowerBlock> {
        self.power.take_blocked()
    }
    pub fn frequency(&self) -> FrequencySettings {
        self.frequency.clone()
    }
    pub fn finished(&self) -> bool {
        self.worker.is_finished()
    }

    pub fn finish(self, user_quit: bool) -> Result<(), String> {
        // An explicit quit lets the runtime finish pairing admission's close first.
        self.quit.store(true, Ordering::Relaxed);
        self.pairing.quit(user_quit);
        if !user_quit {
            self.stop.store(true, Ordering::Relaxed);
        }
        self.worker
            .join()
            .map_err(|_| "試し用の処理が中断されました。".to_owned())?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub_camera_rate::{CameraRate, Source};
    use openut_runtime::pairing::{Pairing, PairingConfig};
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn one_user_quit_joins_the_shared_worker_without_setup_or_power_actions() {
        let frequency = FrequencySettings::new(None, CameraRate::Hz60, Source::Default);
        let stop = Arc::new(AtomicBool::new(false));
        let quit = Arc::new(AtomicBool::new(false));
        let (pairing, mut pair_runtime) = pairing_io::channel(frequency.clone());
        let (cues, _receiver) = mpsc::sync_channel(1);
        let (setup, setup_runtime) = setup_io::channel(
            frequency.clone(),
            Arc::clone(&stop),
            Arc::clone(&quit),
            cues,
        );
        let (power, power_runtime) =
            power_io::channel(frequency.clone(), Arc::clone(&stop), Arc::clone(&quit));
        let (ready, waiting) = mpsc::sync_channel(1);
        let runtime_quit = Arc::clone(&quit);
        let worker = thread::spawn(move || {
            let view = Pairing::new(PairingConfig::default()).view();
            ready.send(()).unwrap();
            loop {
                match pair_runtime.tick(0, &view, false) {
                    pairing_io::Tick::Actions(actions) => assert!(actions.is_empty()),
                    pairing_io::Tick::Stop => break,
                    pairing_io::Tick::CloseUnconfirmed => panic!("closed admission needs no close"),
                }
                thread::yield_now();
            }
            assert!(runtime_quit.load(Ordering::Relaxed));
            assert!(setup_runtime.quit_requested());
            assert!(power_runtime.quit_requested());
            assert_eq!(setup_runtime.next_action(), None);
            assert_eq!(power_runtime.next_action(), None);
            Ok(())
        });
        waiting.recv_timeout(Duration::from_secs(2)).unwrap();
        let session = TrialUiSession {
            pairing,
            setup,
            power,
            frequency,
            stop,
            quit,
            worker,
        };
        assert_eq!(session.finish(true), Ok(()));
    }
}
