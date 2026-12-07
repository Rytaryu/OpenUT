//! Background release work and its UI boundary. No diagnostic upload exists.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use openut::config::ReleaseSettings;
use openut::driver_reg;
use openut::report::{Environment, KnownValues, SecretKind};
use openut::report_io::{ReportError, ReportRequest, ReportResult};
use openut::steamvr_settings::{HubDriverError, HubDriverState, HubToggle};
use openut::update::install::{BlockReason, InstallContext, InstallFailure};
use openut::update::install_io::{DownloadEvent, DownloadHandle, ReadyUpdate};
use openut::update::{CheckFailure, CheckSchedule, CheckTicket, ReleaseNotice};
use openut_core::display::DisplayModel;

use crate::ui::release::{
    self as model, Action, AvailableRelease, Busy, InstallPhase, Omitted, RegistrationNotice,
    ReleaseState, UpdateFailure,
};
use crate::ui::view::settings::{SettingRow, SettingsState};

type CheckResult = Result<Option<ReleaseNotice>, CheckFailure>;
type SaveFlag = fn(&Path, bool) -> std::io::Result<()>;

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
                openut::update_io::start_check(openut::VERSION.to_owned()),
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
            self.checks.complete(ticket, result);
            self.check = None;
            state.checked(self.checks.notice().map(|release| AvailableRelease {
                version: release.version.clone(),
                page_url: release.page_url.clone(),
                notes: release.notes.clone(),
                installable: release.assets.is_some(),
            }));
            changed = true;
        }
        if let Some(reply) = self
            .driver
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok())
        {
            self.driver = None;
            match reply {
                DriverReply::Startup {
                    available,
                    registered,
                    hub,
                    ask,
                    card,
                } => {
                    state.driver.steamvr_available = available;
                    state.driver.registered = registered;
                    state.driver.hub = hub;
                    state.hub_question.queue(ask);
                    state.cards.registration = card;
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
            state.report.finished(
                result
                    .map(|result| {
                        (
                            result.includes_recording,
                            result.explorer_opened,
                            result
                                .omissions
                                .into_iter()
                                .filter_map(|omission| match omission {
                                    openut::report::Omission::EnvironmentPrivacy => {
                                        Some(Omitted::Environment)
                                    }
                                    openut::report::Omission::LogsPrivacy => Some(Omitted::Logs),
                                    openut::report::Omission::RecordingPrivacy => {
                                        Some(Omitted::Recording)
                                    }
                                    openut::report::Omission::RecordingSize => {
                                        Some(Omitted::RecordingTooLarge)
                                    }
                                    openut::report::Omission::LogsSize
                                    | openut::report::Omission::UnreadableLog => None,
                                })
                                .collect(),
                        )
                    })
                    .map_err(|_| ()),
            );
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
            Action::Check(value) | Action::Record(value) | Action::Unconfirmed(value) => {
                let (row, previous, save): (SettingRow, bool, SaveFlag) = match action {
                    Action::Check(_) => (
                        SettingRow::UpdateCheck,
                        self.checks.enabled(),
                        ReleaseSettings::set_update_check,
                    ),
                    Action::Record(_) => (
                        SettingRow::RecordNextStart,
                        ReleaseSettings::read(self.config.as_deref()).record_next_start,
                        ReleaseSettings::set_record_next_start,
                    ),
                    _ => (
                        SettingRow::UnconfirmedCommands,
                        ReleaseSettings::read(self.config.as_deref()).unconfirmed_commands,
                        ReleaseSettings::set_unconfirmed_commands,
                    ),
                };
                let result = self
                    .config
                    .as_deref()
                    .ok_or(std::io::ErrorKind::NotFound.into())
                    .and_then(|path| save(path, value));
                match &result {
                    Ok(()) => {
                        if row == SettingRow::UpdateCheck {
                            self.checks.set_enabled(value, self.origin.elapsed());
                            release.check_enabled(value);
                        }
                    }
                    Err(error) => {
                        match row {
                            SettingRow::UpdateCheck => release.preferences.update_check = previous,
                            SettingRow::RecordNextStart => {
                                release.preferences.record_next_start = previous
                            }
                            _ => release.preferences.unconfirmed_commands = previous,
                        }
                        openut::watcher::log_ui_failure("設定の保存", error.kind());
                    }
                }
                state.save_result(
                    row,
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
    openut::run::restart_notice(&format!("更新　失敗　{}", failure.log_category()));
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
        InstallFailure::Cancelled => {
            state.cancel_install();
            return;
        }
    };
    state.install_failed(failure);
}
