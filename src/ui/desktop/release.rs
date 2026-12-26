//! Background release work and its UI boundary. No diagnostic upload exists.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use openut::config::ReleaseSettings;
use openut::driver_reg;
use openut::report::{Environment, KnownValues, SecretKind};
use openut::report_io::{ReportError, ReportRequest, ReportResult};
use openut::steamvr_settings::{HubDriverError, HubDriverState, HubToggle};
use openut::update::install::{BlockReason, InstallContext, InstallFailure};
use openut::update::install_io::{DownloadEvent, DownloadHandle, ReadyUpdate};
use openut::update::provenance::ProvenanceFailure;
use openut::update::{CheckFailure, CheckSchedule, CheckTicket, ReleaseNotice};
use openut_core::display::DisplayModel;

use crate::ui::release::{
    self as model, Action, AvailableRelease, Busy, InstallPhase, RegistrationNotice, ReleaseState,
    UpdateFailure,
};
use crate::ui::view::settings::{SettingRow, SettingsState};

type CheckResult = Result<Option<ReleaseNotice>, CheckFailure>;

enum DriverReply {
    Startup {
        available: bool,
        registered: bool,
        hub: HubDriverState,
        ask: bool,
        card: Option<RegistrationNotice>,
    },
    Registered {
        unregister: bool,
        success: bool,
        running: Option<bool>,
    },
    Hub(Result<HubDriverState, HubDriverError>),
}

pub(super) struct ReleaseDesktop {
    config: Option<PathBuf>,
    origin: Instant,
    checks: CheckSchedule,
    check: Option<(CheckTicket, Receiver<CheckResult>)>,
    download: Option<DownloadHandle>,
    ready: Option<ReadyUpdate>,
    driver: Option<Receiver<DriverReply>>,
    report: Option<Receiver<Result<ReportResult, ReportError>>>,
    environment: Environment,
    known_values: KnownValues,
    busy: Busy,
}

impl ReleaseDesktop {
    pub(super) fn new(config: Option<PathBuf>, integrated: bool, state: &ReleaseState) -> Self {
        let ask = state.preferences.ask_hub_off;
        Self {
            config,
            origin: Instant::now(),
            checks: CheckSchedule::new(state.preferences.update_check, Duration::ZERO),
            check: None,
            download: None,
            ready: None,
            driver: integrated.then(|| worker(move || startup(ask))),
            report: None,
            environment: Environment {
                windows_version: sysinfo::System::os_version().ok(),
                ..Environment::default()
            },
            known_values: KnownValues::default(),
            busy: Busy::default(),
        }
    }

    pub(super) fn observe_display(&mut self, display: &DisplayModel) {
        self.environment.dongle_found =
            matches!(display.dongle, openut_core::state::DongleState::Connected);
        self.environment.tracker_firmware = display
            .devices
            .iter()
            .filter(|device| device.connection != openut_core::state::Connection::Disconnected)
            .map(|device| device.firmware.clone())
            .collect();
        for device in &display.devices {
            if let Some(serial) = &device.serial {
                self.known_values
                    .add(SecretKind::Tracker, serial.0.as_str());
            }
        }
    }

    pub(super) fn merge_known_values(&mut self, values: &KnownValues) {
        self.known_values.merge(values);
    }

    pub(super) fn set_busy(&mut self, busy: Busy) {
        self.busy = busy;
    }

    pub(super) fn poll(&mut self, state: &mut ReleaseState) -> bool {
        let mut changed = false;
        if let Some(ticket) = self.checks.tick(self.origin.elapsed()) {
            self.check = Some((
                ticket,
                openut::update_io::start_check(
                    openut::VERSION.to_owned(),
                    state.preferences.update_beta,
                ),
            ));
        }
        if let Some((ticket, result)) =
            self.check
                .as_ref()
                .and_then(|(ticket, receiver)| match receiver.try_recv() {
                    Ok(result) => Some((*ticket, result)),
                    Err(TryRecvError::Disconnected) => {
                        Some((*ticket, Err(CheckFailure::Connection)))
                    }
                    Err(TryRecvError::Empty) => None,
                })
        {
            if let Err(failure) = &result {
                openut::run::restart_notice(&failure.log_line());
            }
            let accepted = self.checks.complete(ticket, result);
            self.check = None;
            if accepted {
                state.checked(self.checks.notice().map(|release| AvailableRelease {
                    version: release.version.clone(),
                    page_url: release.page_url.clone(),
                    notes: release.notes.clone(),
                    installable: release.assets.is_some(),
                }));
                changed = true;
            }
        }
        let driver_result = self
            .driver
            .as_ref()
            .and_then(|receiver| match receiver.try_recv() {
                Ok(reply) => Some(Ok(reply)),
                Err(TryRecvError::Disconnected) => Some(Err(())),
                Err(TryRecvError::Empty) => None,
            });
        if let Some(result) = driver_result {
            self.driver = None;
            // A stopped worker has not confirmed either driver's state. Keep the
            // startup guard rather than presenting the initial values as results.
            if let Ok(reply) = result {
                match reply {
                    DriverReply::Startup {
                        available,
                        registered,
                        hub,
                        ask,
                        card,
                    } => {
                        state.startup_finished(available, registered, hub, ask, card);
                    }
                    DriverReply::Registered {
                        unregister,
                        success,
                        running,
                    } => {
                        state.registration_finished(unregister, success, running);
                    }
                    DriverReply::Hub(result) => {
                        match &result {
                            Ok(hub) => {
                                state.driver.hub = *hub;
                                state.driver.hub_notice = None;
                            }
                            Err(error) => state.driver.hub_notice = Some(model::hub_error(error)),
                        }
                        if state.hub_question.visible {
                            state.hub_question.disabled(result.as_ref().map(|_| ()));
                        }
                    }
                }
                self.environment.steamvr_found = state.driver.steamvr_available;
                self.environment.openut_driver = if state.driver.registered {
                    openut::report::DriverState::Registered
                } else {
                    openut::report::DriverState::Missing
                };
                self.environment.hub_driver = match state.driver.hub {
                    HubDriverState::Absent => openut::report::DriverState::Missing,
                    HubDriverState::Enabled => openut::report::DriverState::Registered,
                    HubDriverState::Disabled => openut::report::DriverState::Disabled,
                };
            }
            changed = true;
        }
        if let Some(result) = self
            .report
            .as_ref()
            .and_then(|receiver| match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Disconnected) => Some(Err(ReportError::Io)),
                Err(TryRecvError::Empty) => None,
            })
        {
            self.report = None;
            state
                .report
                .finished(result.map(|result| result.explorer_opened).map_err(|_| ()));
            changed = true;
        }
        if let Some(download) = &self.download {
            // Observing completion before draining prevents dropping a terminal
            // event that arrives between the last receive and the completion check.
            let finished = download.is_finished();
            while let Some(event) = download.try_event() {
                let cancelled = state.install_phase == InstallPhase::Idle;
                match event {
                    DownloadEvent::Progress { read, total } if !cancelled => {
                        state.install_phase = InstallPhase::Downloading { read, total }
                    }
                    DownloadEvent::Preparing if !cancelled => {
                        state.install_phase = InstallPhase::Preparing
                    }
                    DownloadEvent::ProvenanceVerified => {
                        openut::run::restart_notice("更新　来歴の証明を確認しました");
                    }
                    DownloadEvent::Ready(prepared) if !cancelled => {
                        state.installed = openut::installer_io::is_installed();
                        if !state.installed {
                            drop(prepared);
                            openut::run::restart_notice(
                                "更新　停止　インストールしたOpenUTではない",
                            );
                            state.install_failed(UpdateFailure::NotInstalled);
                            continue;
                        }
                        let context = install_context(self.busy);
                        match prepared.commit(context) {
                            Ok(ready) => {
                                self.ready = Some(ready);
                                state.install_phase = InstallPhase::Restarting;
                            }
                            Err(failure) => fail_install(state, failure),
                        }
                    }
                    DownloadEvent::Failed(failure) if !cancelled => fail_install(state, failure),
                    _ => {}
                }
                changed = true;
            }
            if finished {
                self.download = None;
                state.worker_finished();
                changed = true;
            }
        }
        changed
    }

    pub(super) fn action(&mut self, action: Action, state: &mut SettingsState) {
        let release = &mut state.release;
        match action {
            Action::Check(value) => {
                let previous = self.checks.enabled();
                let result = self
                    .config
                    .as_deref()
                    .ok_or(std::io::ErrorKind::NotFound.into())
                    .and_then(|path| ReleaseSettings::set_update_check(path, value));
                match &result {
                    Ok(()) => {
                        self.checks.set_enabled(value, self.origin.elapsed());
                        release.check_enabled(value);
                    }
                    Err(error) => {
                        release.preferences.update_check = previous;
                        openut::watcher::log_ui_failure("設定の保存", error.kind());
                    }
                }
                state.save_result(
                    SettingRow::UpdateCheck,
                    result.map_err(|_| "設定を保存できませんでした".to_owned()),
                );
            }
            Action::Beta(value) => {
                let result = self
                    .config
                    .as_deref()
                    .ok_or(std::io::ErrorKind::NotFound.into())
                    .and_then(|path| ReleaseSettings::set_update_beta(path, value));
                match &result {
                    Ok(()) => {
                        release.beta_enabled(value);
                        self.checks.reselect(self.origin.elapsed());
                        self.check = None;
                    }
                    Err(error) => openut::watcher::log_ui_failure("設定の保存", error.kind()),
                }
                state.save_result(
                    SettingRow::UpdateBeta,
                    result.map_err(|_| "設定を保存できませんでした".to_owned()),
                );
            }
            Action::Register | Action::Unregister => {
                release.driver.registration_notice = None;
                let unregister = action == Action::Unregister;
                if self.driver.is_none() {
                    let running = driver_reg::steamvr_running().ok();
                    self.driver = Some(worker(move || {
                        let result = driver_reg::registration().and_then(|registration| {
                            if unregister {
                                registration.unregister(openut::run::restart_notice)
                            } else {
                                registration.register(openut::run::restart_notice)
                            }
                        });
                        DriverReply::Registered {
                            unregister,
                            success: result.is_ok(),
                            running,
                        }
                    }));
                }
            }
            Action::DisableHub | Action::RestoreHub => {
                release.driver.hub_notice = None;
                let toggle = if action == Action::DisableHub {
                    HubToggle::Off
                } else {
                    HubToggle::On
                };
                if self.driver.is_none() {
                    self.driver = Some(worker(move || {
                        DriverReply::Hub(
                            driver_reg::toggle_hub_typed(toggle)
                                .and_then(|_| driver_reg::hub_state()),
                        )
                    }));
                }
            }
            Action::CreateReport => {
                if !release.report.begin() {
                    return;
                }
                let Some(local) = std::env::var_os("LOCALAPPDATA")
                    .filter(|local| !local.is_empty())
                    .map(PathBuf::from)
                else {
                    release.report.finished(Err(()));
                    return;
                };
                let paths = openut::paths::AppPaths::resolve(self.config.as_deref(), None);
                let request = ReportRequest {
                    reports_dir: local.join("OpenUT").join("reports"),
                    app_log_dir: paths.app_log_dir,
                    recording_dir: Some(local.join("OpenUT").join("dongle")),
                    calibration_attempts_dir: Some(
                        local.join("OpenUT").join("calibration-attempts"),
                    ),
                    config_path: self.config.clone(),
                    tracker_names_path: paths.tracker_names,
                    environment: self.environment.clone(),
                    known_values: self.known_values.clone(),
                    now_ms: SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .ok()
                        .and_then(|time| i64::try_from(time.as_millis()).ok())
                        .unwrap_or(0),
                };
                let hub_names = openut::config::WatchConfig::read(self.config.as_deref())
                    .0
                    .hub_process_names;
                self.report = Some(worker(move || {
                    let mut request = request;
                    let mut hub = openut::hub_process::HubProcess;
                    request.environment.hub_running = hub.check(&hub_names);
                    openut::report_io::create_report(request)
                }));
            }
            Action::Update => {
                release.installed = openut::installer_io::is_installed();
                let mut busy = self.busy;
                busy.steamvr = driver_reg::steamvr_running().unwrap_or(true);
                if !release.begin_install(busy) {
                    return;
                }
                let Some(latest) = self.checks.notice() else {
                    release.worker_finished();
                    release.install_failed(UpdateFailure::Download);
                    return;
                };
                let Some(assets) = latest.assets.clone() else {
                    release.worker_finished();
                    release.install_failed(UpdateFailure::Download);
                    return;
                };
                let Some(updates) = std::env::var_os("LOCALAPPDATA")
                    .filter(|path| !path.is_empty())
                    .map(|path| PathBuf::from(path).join("OpenUT").join("updates"))
                else {
                    release.worker_finished();
                    release.install_failed(UpdateFailure::Location);
                    return;
                };
                self.download = Some(openut::update::install_io::start_download(
                    latest.version.clone(),
                    assets,
                    updates,
                ));
            }
            Action::CancelUpdate => {
                if let Some(download) = &self.download {
                    download.cancel();
                }
                release.cancel_install();
            }
        }
    }

    pub(super) fn should_ask_hub(&self) -> bool {
        let preferences = ReleaseSettings::read(self.config.as_deref());
        driver_reg::hub_state().is_ok_and(|hub| {
            openut::steamvr_settings::should_ask_hub_off(hub, preferences.ask_hub_off)
        })
    }

    pub(super) fn never_ask(&mut self, state: &mut ReleaseState) {
        let result = self
            .config
            .as_deref()
            .ok_or(std::io::Error::from(std::io::ErrorKind::NotFound))
            .and_then(|path| ReleaseSettings::set_ask_hub_off(path, false));
        if result.is_ok() {
            state.preferences.ask_hub_off = false;
        }
        state.hub_question.saved_never_ask(result.is_ok());
    }

    pub(super) fn take_ready_update(&mut self) -> Option<ReadyUpdate> {
        self.ready.take()
    }
    pub(super) fn elapsed(&self) -> Duration {
        self.origin.elapsed()
    }
}

fn worker<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(work());
    });
    receive
}

fn startup(ask: bool) -> DriverReply {
    let hub = driver_reg::hub_state().unwrap_or(HubDriverState::Absent);
    let Ok(registration) = driver_reg::registration() else {
        return DriverReply::Startup {
            available: false,
            registered: false,
            hub,
            ask: false,
            card: Some(RegistrationNotice::Missing),
        };
    };
    let plan = registration.inspect(hub, ask);
    let mut registered =
        plan.steamvr_available && !plan.registration.add && plan.registration.remove.is_empty();
    let card = if !plan.steamvr_available {
        Some(RegistrationNotice::Missing)
    } else {
        match registration.register(openut::run::restart_notice) {
            Ok(audit) => {
                registered = true;
                audit.changed.then(|| {
                    if driver_reg::steamvr_running().unwrap_or(true) {
                        RegistrationNotice::RegisteredWhileRunning
                    } else {
                        RegistrationNotice::Registered
                    }
                })
            }
            Err(_) => Some(RegistrationNotice::Failed),
        }
    };
    DriverReply::Startup {
        available: plan.steamvr_available,
        registered,
        hub,
        ask: plan.ask_hub_off,
        card,
    }
}

fn install_context(busy: Busy) -> InstallContext {
    InstallContext {
        steamvr_running: driver_reg::steamvr_running().unwrap_or(true),
        pairing_open: busy.pairing,
        setup_active: busy.setup,
        power_active: busy.power,
        ..InstallContext::default()
    }
}

fn fail_install(state: &mut ReleaseState, failure: InstallFailure) {
    openut::run::restart_notice(&failure.log_line());
    let failure = match failure {
        InstallFailure::Blocked(reason) => match reason {
            BlockReason::SteamVr => UpdateFailure::SteamVr,
            BlockReason::Pairing => UpdateFailure::Pairing,
            BlockReason::Setup => UpdateFailure::Setup,
            BlockReason::Power => UpdateFailure::Power,
            BlockReason::Updating | BlockReason::Cancelling => UpdateFailure::Stopping,
        },
        InstallFailure::CannotPlace => UpdateFailure::Location,
        InstallFailure::Download => UpdateFailure::Download,
        InstallFailure::InvalidFile => UpdateFailure::InvalidFile,
        InstallFailure::Provenance(ProvenanceFailure::Clock) => UpdateFailure::Clock,
        InstallFailure::Provenance(_) => UpdateFailure::InvalidFile,
        InstallFailure::Cancelled => {
            state.cancel_install();
            return;
        }
    };
    state.install_failed(failure);
}

#[cfg(test)]
mod tests {
    use super::super::{fonts, frame};
    use super::*;
    use crate::ui::window_frame::WindowFrame;
    use eframe::egui::{self, Pos2, Rect, Shape, vec2};
    use openut::language::Language;
    use openut::update::{ReleaseTransport, RequestSpec, Response, check_with};
    use openut_core::display::Overall;

    #[test]
    fn provenance_reasons_leave_the_app_idle_and_show_only_the_approved_notice() {
        for reason in [
            ProvenanceFailure::DifferentFile,
            ProvenanceFailure::DifferentSource,
            ProvenanceFailure::Signature,
            ProvenanceFailure::UnreadableBundle,
            ProvenanceFailure::NotInTrustedRoot,
            ProvenanceFailure::Component,
            ProvenanceFailure::Clock,
        ] {
            let mut state = ReleaseState {
                install_phase: InstallPhase::Preparing,
                ..ReleaseState::default()
            };
            fail_install(&mut state, InstallFailure::Provenance(reason));
            assert_eq!(state.install_phase, InstallPhase::Idle);
            let notice = state.update_notice.unwrap();
            let expected = if reason == ProvenanceFailure::Clock {
                UpdateFailure::Clock
            } else {
                UpdateFailure::InvalidFile
            }
            .inline("0.2.0");
            assert_eq!(notice, expected);
        }
    }

    #[test]
    fn failed_beta_save_keeps_the_saved_switch_notification_and_install_state() {
        for beta in [false, true] {
            let mut state = SettingsState::default();
            state.release.preferences.update_beta = beta;
            state.release.available = Some(AvailableRelease {
                version: "1.1.0-beta.2".to_owned(),
                page_url: "https://example.invalid".to_owned(),
                notes: None,
                installable: true,
            });
            state
                .release
                .install_target
                .clone_from(&state.release.available);
            state.release.install_phase = InstallPhase::Downloading {
                read: 25,
                total: 100,
            };
            state.release.install_worker_active = true;
            let previous = state.release.clone();
            let mut desktop = ReleaseDesktop::new(None, false, &state.release);
            desktop.action(Action::Beta(!beta), &mut state);
            assert_eq!(state.release, previous);
            assert_eq!(state.save_error, Some(SettingRow::UpdateBeta));
        }
    }

    #[test]
    fn startup_channel_keeps_unknown_values_until_a_reply_and_drops_a_stopped_worker() {
        let preferences = ReleaseSettings {
            update_check: false,
            ..Default::default()
        };
        let mut state = ReleaseState::new(true, false, preferences);
        let mut desktop = ReleaseDesktop::new(None, false, &state);
        let (send, receive) = mpsc::channel();
        desktop.driver = Some(receive);
        assert!(!desktop.poll(&mut state));
        assert!(state.driver.startup_pending);
        assert!(state.cards.registration.is_none());
        send.send(DriverReply::Startup {
            available: true,
            registered: true,
            hub: HubDriverState::Enabled,
            ask: false,
            card: None,
        })
        .unwrap();
        assert!(desktop.poll(&mut state));
        assert!(!state.driver.startup_pending);
        assert!(state.driver.steamvr_available && state.driver.registered);
        assert_eq!(state.driver.hub, HubDriverState::Enabled);
        assert!(desktop.driver.is_none());

        state.driver.startup_pending = true;
        let (send, receive) = mpsc::channel();
        desktop.driver = Some(receive);
        drop(send);
        assert!(desktop.poll(&mut state));
        assert!(desktop.driver.is_none());
        assert!(
            state.driver.startup_pending,
            "a failed worker has not confirmed absence"
        );
        assert!(state.driver.steamvr_available && state.driver.registered);
        assert_eq!(state.driver.hub, HubDriverState::Enabled);
        assert!(state.cards.registration.is_none());
        assert!(!desktop.poll(&mut state));
    }

    #[test]
    fn first_check_result_repaints_the_banner_without_opening_settings_or_connecting_trackers() {
        struct FakeTransport {
            calls: usize,
        }
        impl ReleaseTransport for FakeTransport {
            fn get(&mut self, request: RequestSpec) -> Result<Response, CheckFailure> {
                self.calls += 1;
                assert_eq!(request, openut::update::check_request());
                Ok(Response {
                    status: 200,
                    bytes: br#"[{"draft":false,"tag_name":"v0.2.0","prerelease":true}]"#.to_vec(),
                })
            }
        }

        let mut state = ReleaseState::new(true, false, ReleaseSettings::default());
        // Do not start the driver worker or real HTTP: only the existing result
        // channel is replaced, while the production poll and UI paths run.
        let mut desktop = ReleaseDesktop::new(None, false, &state);
        let ticket = desktop.checks.tick(Duration::ZERO).unwrap();
        let (send, receive) = mpsc::channel();
        desktop.check = Some((ticket, receive));
        assert!(!desktop.poll(&mut state));
        assert!(!state.banner());
        assert!(state.available.is_none());

        let mut transport = FakeTransport { calls: 0 };
        send.send(check_with(true, "0.1.0", false, &mut transport))
            .unwrap();
        assert_eq!(transport.calls, 1);
        assert!(desktop.poll(&mut state));
        assert!(state.banner());
        assert_eq!(state.available.as_ref().unwrap().version, "0.2.0");
        assert!(!desktop.poll(&mut state));

        let context = egui::Context::default();
        context.set_fonts(fonts::load().expect("Windows Japanese UI fonts"));
        let mut bar = frame::Frame::new(WindowFrame::Custom);
        let mut output = None;
        for tick in 0..3 {
            let mut current = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0))),
                    time: Some(tick as f64 / 1000.0),
                    ..Default::default()
                },
                |ui| {
                    bar.reserve(ui);
                    frame::release_banner(ui.ctx(), state.banner(), false);
                    bar.show(ui, Language::Ja, Overall::Waiting);
                },
            );
            // This text-shape test has no GPU renderer to apply texture updates.
            current.textures_delta.clear();
            output = Some(current);
        }
        let output = output.unwrap();
        assert!(output.shapes.iter().any(|clipped| {
            matches!(&clipped.shape, Shape::Text(shape)
                if shape.galley.text() == openut::text::main_window::new_version(Language::Ja))
        }));
    }
}
