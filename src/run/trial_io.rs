//! One desktop session and one runtime thread for every explicit trial scope.

use crate::failure::Failure as AppFailure;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(windows)]
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};
#[cfg(windows)]
use std::thread;
use std::thread::JoinHandle;

use openut_runtime::pairing::PairingAction;
use openut_runtime::power::{PowerAction, PowerBlock};

use super::ActionRejected;
#[cfg(windows)]
use super::RunOptions;
use super::battery_notice::NotifyControl;
use super::estimate_io::EstimateControl;
use super::exit_io::{self, ExitSnapshot, ExitUiControl};
use super::frequency::FrequencySettings;
use super::pairing_io::{self, PairingSnapshot, PairingUiControl};
use super::power_io::{self, PowerSnapshot, PowerUiControl};
#[cfg(windows)]
use super::setup_cue::SetupAudioCue;
use super::setup_io::{self, SetupAction, SetupSnapshot, SetupStartError, SetupUiControl};

/// The client state is unknown until its first successful connection. Retain
/// enough changes between UI refreshes to preserve a connected-to-disconnected
/// pair, even when the UI is temporarily busy.
#[derive(Default)]
pub(super) struct SteamVrConnection {
    current: Option<bool>,
    changes: Vec<bool>,
}

impl SteamVrConnection {
    pub(super) fn observe(&mut self, state: Option<crate::steamvr::client::ClientState>) {
        let connected = state
            .filter(|state| state.connected || state.connection_epoch != 0)
            .map(|state| state.connected);
        if self.current != connected {
            self.current = connected;
            // Changes alternate. Their first three entries contain every
            // possible connected-to-disconnected pair; current keeps the end.
            if let Some(connected) = connected
                && self.changes.len() < 3
            {
                self.changes.push(connected);
            }
        }
    }
}

pub struct TrialUiSession {
    pairing: PairingUiControl,
    setup: SetupUiControl,
    power: PowerUiControl,
    frequency: FrequencySettings,
    estimate: EstimateControl,
    notify: NotifyControl,
    exit: ExitUiControl,
    stop: Arc<AtomicBool>,
    quit: Arc<AtomicBool>,
    known_values: Arc<Mutex<crate::report::KnownValues>>,
    steamvr: Arc<Mutex<SteamVrConnection>>,
    worker: JoinHandle<Result<(), AppFailure>>,
}

impl TrialUiSession {
    #[cfg(windows)]
    pub fn spawn(options: RunOptions, cues: SyncSender<SetupAudioCue>) -> Result<Self, AppFailure> {
        let frequency = FrequencySettings::open(options.config_path.as_deref());
        let estimate = EstimateControl::open(options.config_path.as_deref());
        let runtime_estimate = estimate.clone();
        let notify = NotifyControl::open(options.config_path.as_deref());
        let runtime_notify = notify.clone();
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
        let known_values = Arc::new(Mutex::new(crate::report::KnownValues::default()));
        let runtime_known = Arc::clone(&known_values);
        let steamvr = Arc::new(Mutex::new(SteamVrConnection::default()));
        let runtime_steamvr = Arc::clone(&steamvr);
        let worker = thread::Builder::new()
            .name("openut-runtime".to_owned())
            .spawn(move || {
                let result = super::windows::start_integrated(
                    options,
                    super::windows::RuntimeUi {
                        pairing: Some(pairing_runtime),
                        setup: Some(setup_runtime),
                        power: Some(power_runtime),
                        exit: Some(exit_runtime),
                        known_values: Some(runtime_known),
                        steamvr: Some(runtime_steamvr),
                        estimate: Some(runtime_estimate.clone()),
                        notify: Some(runtime_notify),
                    },
                );
                runtime_estimate.close();
                result
            })
            .map_err(|_| AppFailure::RuntimeStart)?;
        Ok(Self {
            pairing,
            setup,
            power,
            frequency,
            estimate,
            notify,
            exit,
            stop,
            quit,
            known_values,
            steamvr,
            worker,
        })
    }

    /// Reads only the existing SteamVR client's state, without a process probe.
    pub fn steamvr_connected(&self) -> Option<bool> {
        self.steamvr.lock().ok().and_then(|state| state.current)
    }

    /// Consume before rendering the main window so pre-display changes remain
    /// distinguishable from changes after a registration card was shown.
    pub fn take_steamvr_connections(&self) -> Vec<bool> {
        self.steamvr.lock().map_or_else(
            |_| Vec::new(),
            |mut state| std::mem::take(&mut state.changes),
        )
    }

    /// Private values are copied only into the local report privacy filter.
    pub fn report_known_values(&self) -> crate::report::KnownValues {
        self.known_values.lock().map_or_else(
            |_| crate::report::KnownValues::default(),
            |values| values.clone(),
        )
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
    pub fn pairing_action(&self, action: PairingAction) -> Result<(), ActionRejected> {
        self.pairing.action(action)
    }
    pub fn setup_action(&self, action: SetupAction) -> Result<(), ActionRejected> {
        self.setup.action(action)
    }
    pub fn power_action(&self, action: PowerAction) -> Result<(), ActionRejected> {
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
    pub fn estimate(&self) -> EstimateControl {
        self.estimate.clone()
    }
    pub fn notify(&self) -> NotifyControl {
        self.notify.clone()
    }
    pub fn finished(&self) -> bool {
        self.worker.is_finished()
    }

    pub fn exit_snapshot(&self) -> Option<ExitSnapshot> {
        self.exit.snapshot()
    }

    pub fn power_off_and_exit(&self) -> Result<(), ActionRejected> {
        self.exit.power_off()?;
        self.estimate.close();
        Ok(())
    }

    pub fn request_restart(&self) {
        self.estimate.close();
        self.exit.request_restart();
    }

    /// Only a fully closed runtime and sender may hand ownership to another process.
    pub fn finish_restart(self) -> Result<Option<crate::paths::RestartHandoffWrite>, AppFailure> {
        self.request_restart();
        let selected = self.exit.restart_at().ok_or(AppFailure::RestartTime)?;
        self.quit.store(true, Ordering::Relaxed);
        self.pairing.quit(true);
        loop {
            if selected.elapsed().as_millis() > u128::from(openut_runtime::exit::RESTART_CLOSE_MS) {
                self.stop.store(true, Ordering::Relaxed);
                return Err(AppFailure::DongleClose);
            }
            if self.worker.is_finished() && self.exit.sender_closed() {
                let _run_result = self
                    .worker
                    .join()
                    .map_err(|_| AppFailure::RuntimeInterrupted)?;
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

    /// A version change may publish its handoff only after this close boundary.
    pub fn finish_update(self) -> Result<Option<crate::paths::RestartHandoffWrite>, AppFailure> {
        self.finish_restart()
    }

    pub fn finish(self, user_quit: bool) -> Result<(), AppFailure> {
        self.estimate.close();
        // An explicit quit lets the runtime finish pairing admission's close first.
        self.quit.store(true, Ordering::Relaxed);
        self.pairing.quit(user_quit);
        if !user_quit {
            self.stop.store(true, Ordering::Relaxed);
        }
        self.worker
            .join()
            .map_err(|_| AppFailure::RuntimeInterrupted)?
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
        worker: JoinHandle<Result<(), AppFailure>>,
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
                estimate: EstimateControl::new(None, crate::config::EstimateMode::Estimate),
                notify: NotifyControl::new(crate::config::NotifyConfig::default()),
                exit,
                stop,
                quit,
                known_values: Default::default(),
                steamvr: Default::default(),
                worker,
            },
            runtime,
        )
    }

    fn client_state(connected: bool, connection_epoch: u64) -> crate::steamvr::client::ClientState {
        crate::steamvr::client::ClientState {
            connected,
            connection_epoch,
            ..Default::default()
        }
    }

    #[test]
    fn steamvr_is_unknown_until_the_existing_client_has_connected() {
        let (session, _runtime) = closing_session(thread::spawn(|| Ok(())));
        assert_eq!(session.steamvr_connected(), None);
        for state in [None, Some(client_state(false, 0))] {
            session.steamvr.lock().unwrap().observe(state);
            assert_eq!(session.steamvr_connected(), None);
            assert!(session.take_steamvr_connections().is_empty());
        }
        session
            .steamvr
            .lock()
            .unwrap()
            .observe(Some(client_state(true, 1)));
        assert_eq!(session.steamvr_connected(), Some(true));
        assert_eq!(session.take_steamvr_connections(), [true]);
        session
            .steamvr
            .lock()
            .unwrap()
            .observe(Some(client_state(false, 1)));
        assert_eq!(session.steamvr_connected(), Some(false));
        assert_eq!(session.take_steamvr_connections(), [false]);
        assert!(session.take_steamvr_connections().is_empty());
        assert!(session.finish(false).is_ok());
    }

    #[test]
    fn chronological_client_changes_survive_a_delayed_desktop_refresh() {
        let mut observed = SteamVrConnection::default();
        for state in [
            client_state(false, 0),
            client_state(true, 1),
            client_state(true, 1),
            client_state(false, 1),
            client_state(false, 1),
            client_state(true, 2),
        ] {
            observed.observe(Some(state));
        }
        assert_eq!(observed.changes, [true, false, true]);
        assert_eq!(observed.current, Some(true));
    }

    #[test]
    fn client_history_is_bounded_and_keeps_a_disconnect_pair_and_latest_state() {
        let mut observed = SteamVrConnection::default();
        // The first sampled state may already be a known disconnect.
        observed.observe(Some(client_state(false, 1)));
        for epoch in 2..100 {
            observed.observe(Some(client_state(true, epoch)));
            observed.observe(Some(client_state(false, epoch)));
        }
        observed.observe(Some(client_state(true, 100)));
        assert_eq!(observed.changes, [false, true, false]);
        assert_eq!(observed.current, Some(true));
        assert_eq!(observed.changes.len(), 3);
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
            matches!(session.finish_restart(), Err(message) if message.message(crate::language::Language::Ja) == "ドングルとの接続を閉じられませんでした")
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
    fn a_version_change_returns_identity_after_close_and_publishes_only_its_target() {
        let directory = crate::paths::TestDirectory::new().unwrap();
        let name_path = directory.0.join("tracker-names.json");
        let (session, runtime) = closing_session(thread::spawn(|| Ok(())));
        session.request_restart();
        runtime.prepare_handoff(crate::paths::RestartHandoffWrite::new(
            crate::paths::RestartHandoffFile::new(Some(&name_path)),
            crate::run::handoff::Prepared::default(),
        ));
        let prepared = session.finish_update().unwrap().unwrap();
        let path = directory.0.join("restart-handoff.json");
        assert!(
            !path.exists(),
            "published before the updated process was selected"
        );
        assert!(
            prepared
                .finish_update("0.1.1-beta.2")
                .contains("書きました")
        );
        let file: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(file["schema"], 2);
        assert_eq!(
            file["target"],
            serde_json::json!({"kind":"update","value":"0.1.1-beta.2"})
        );
        // Failed spawn rewrites before returning RESTART_EXIT to a waiting
        // supervisor, which does not itself own the tracking snapshot.
        assert!(prepared.finish().contains("書きました"));
        let fallback: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(fallback["target"]["kind"], "restart");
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
            estimate: EstimateControl::new(None, crate::config::EstimateMode::Estimate),
            notify: NotifyControl::new(crate::config::NotifyConfig::default()),
            exit,
            stop,
            quit,
            known_values: Default::default(),
            steamvr: Default::default(),
            worker,
        };
        assert_eq!(session.finish(true), Ok(()));
    }
}
