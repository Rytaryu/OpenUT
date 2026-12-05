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
use super::exit_io::{self, ExitSnapshot, ExitUiControl};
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
    exit: ExitUiControl,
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
        let (exit, exit_runtime) = exit_io::channel();
        let worker = thread::Builder::new()
            .name("openut-trial-runtime".to_owned())
            .spawn(move || {
                super::windows::start_trial(
                    options,
                    pairing_runtime,
                    setup_runtime,
                    power_runtime,
                    exit_runtime,
                )
            })
            .map_err(|_| "試し用の処理を開始できませんでした。".to_owned())?;
        Ok(Self {
            pairing,
            setup,
            power,
            frequency,
            exit,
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

    pub fn exit_snapshot(&self) -> Option<ExitSnapshot> {
        self.exit.snapshot()
    }

    pub fn power_off_and_exit(&self) -> Result<(), String> {
        self.exit.power_off()
    }

    pub fn request_restart(&self) {
        self.exit.request_restart();
    }

    /// Only a fully closed runtime and sender may hand ownership to another process.
    pub fn finish_restart(self) -> Result<Option<crate::paths::RestartHandoffWrite>, String> {
        self.request_restart();
        let selected = self
            .exit
            .restart_at()
            .ok_or_else(|| "起動し直しの時刻を取得できませんでした。".to_owned())?;
        self.quit.store(true, Ordering::Relaxed);
        self.pairing.quit(true);
        loop {
            if selected.elapsed().as_millis() > u128::from(openut_runtime::exit::RESTART_CLOSE_MS) {
                self.stop.store(true, Ordering::Relaxed);
                return Err("ドングルとの接続を閉じられませんでした".to_owned());
            }
            if self.worker.is_finished() && self.exit.sender_closed() {
                let _run_result = self
                    .worker
                    .join()
                    .map_err(|_| "試し用の処理が中断されました。".to_owned())?;
                #[cfg(windows)]
                super::restart_notice(&format!(
                    "OpenUT の終了処理を終えました（選んでから {} ms）。",
                    selected.elapsed().as_millis(),
                ));
                // A returned run error is already logged. It does not retain resources;
                // the joined runtime and the sender signal are the ownership boundary.
                return Ok(self.exit.take_handoff());
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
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

    fn closing_session(
        worker: JoinHandle<Result<(), String>>,
    ) -> (TrialUiSession, exit_io::ExitUiRuntime) {
        let frequency = FrequencySettings::new(None, CameraRate::Hz60, Source::Default);
        let stop = Arc::new(AtomicBool::new(false));
        let quit = Arc::new(AtomicBool::new(false));
        let (pairing, _runtime) = pairing_io::channel(frequency.clone());
        let (cues, _receiver) = mpsc::sync_channel(1);
        let (setup, _runtime) = setup_io::channel(
            frequency.clone(),
            Arc::clone(&stop),
            Arc::clone(&quit),
            cues,
        );
        let (power, _runtime) =
            power_io::channel(frequency.clone(), Arc::clone(&stop), Arc::clone(&quit));
        let (exit, runtime) = exit_io::channel();
        (
            TrialUiSession {
                pairing,
                setup,
                power,
                frequency,
                exit,
                stop,
                quit,
                worker,
            },
            runtime,
        )
    }

    #[test]
    fn restart_waits_for_both_runtime_resources_and_the_sender_handle() {
        let (release, closing) = mpsc::channel();
        let (closed_runtime, runtime_closed) = mpsc::channel();
        let worker = thread::spawn(move || {
            closing.recv_timeout(Duration::from_secs(2)).unwrap();
            closed_runtime.send(()).unwrap();
            Ok(())
        });
        let (session, runtime) = closing_session(worker);
        let sender_closed = Arc::new(AtomicBool::new(false));
        runtime.sender_signal(Some(Arc::clone(&sender_closed)));
        let quit = Arc::clone(&session.quit);
        let (done, complete) = mpsc::channel();
        let waiter = thread::spawn(move || done.send(session.finish_restart()).unwrap());
        let limit = std::time::Instant::now() + Duration::from_secs(2);
        while !quit.load(Ordering::Relaxed) {
            assert!(std::time::Instant::now() < limit);
            thread::yield_now();
        }
        release.send(()).unwrap();
        runtime_closed.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(
            complete.recv_timeout(Duration::from_millis(25)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        sender_closed.store(true, Ordering::Release);
        assert!(matches!(
            complete.recv_timeout(Duration::from_secs(2)).unwrap(),
            Ok(None)
        ));
        waiter.join().unwrap();
    }

    #[test]
    fn a_completed_close_after_the_selection_deadline_cannot_restart() {
        let (session, _runtime) = closing_session(thread::spawn(|| Ok(())));
        session
            .exit
            .select_restart_at(std::time::Instant::now() - Duration::from_millis(10_001));
        while !session.worker.is_finished() {
            thread::yield_now();
        }
        assert!(
            matches!(session.finish_restart(), Err(message) if message == "ドングルとの接続を閉じられませんでした")
        );
    }

    #[test]
    fn a_handoff_is_returned_only_after_the_selected_restart_closes() {
        let directory = crate::paths::TestDirectory::new().unwrap();
        let name_path = directory.0.join("tracker-names.json");
        let (session, runtime) = closing_session(thread::spawn(|| Ok(())));
        session.request_restart();
        runtime.prepare_handoff(crate::paths::RestartHandoffWrite::new(
            crate::paths::RestartHandoffFile::new(Some(&name_path)),
            crate::run::handoff::Prepared::default(),
        ));
        let prepared = session.finish_restart().unwrap().unwrap();
        let path = directory.0.join("restart-handoff.json");
        assert!(!path.exists(), "wrote before the caller's closed boundary");
        assert!(!format!("{prepared:?}").contains(&directory.0.display().to_string()));
        assert!(prepared.finish().contains("書きました"));
        assert!(path.exists());
    }

    #[test]
    fn normal_exit_does_not_publish_a_restart_handoff() {
        let directory = crate::paths::TestDirectory::new().unwrap();
        let name_path = directory.0.join("tracker-names.json");
        let (session, runtime) = closing_session(thread::spawn(|| Ok(())));
        runtime.prepare_handoff(crate::paths::RestartHandoffWrite::new(
            crate::paths::RestartHandoffFile::new(Some(&name_path)),
            crate::run::handoff::Prepared::default(),
        ));
        assert!(session.finish(true).is_ok());
        assert!(!directory.0.join("restart-handoff.json").exists());
    }

    #[test]
    fn a_returned_runtime_error_is_not_a_handle_close_timeout() {
        let (session, _runtime) =
            closing_session(thread::spawn(|| Err("synthetic read failure".into())));
        while !session.worker.is_finished() {
            thread::yield_now();
        }
        assert!(session.finish_restart().is_ok());
    }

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
        let (exit, _exit_runtime) = exit_io::channel();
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
            exit,
            stop,
            quit,
            worker,
        };
        assert_eq!(session.finish(true), Ok(()));
    }
}
