//! Release screen state and its texts, without filesystem or network work.

use std::time::Duration;

use openut::config::ReleaseSettings;
use openut::language::Language;
use openut::steamvr_settings::{HubDriverError, HubDriverState};
use openut::text::{common, main_window, settings};

#[cfg(any(windows, test))]
pub(crate) const ISSUE_URL: &str =
    "https://github.com/Rytaryu/OpenUT/issues/new?template=bug_report.yml";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Tone {
    #[cfg_attr(not(windows), allow(dead_code))]
    Hint,
    Ok,
    Waiting,
    Fault,
    Working,
}

/// One line under a settings row, worded for the frame that draws it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Inline {
    pub(crate) tone: Tone,
    pub(crate) text: &'static str,
    pub(crate) help: bool,
}

impl Inline {
    pub(crate) const fn new(tone: Tone, text: &'static str) -> Self {
        Self {
            tone,
            text,
            help: false,
        }
    }

    const fn with_help(self) -> Self {
        Self { help: true, ..self }
    }
}

/// What a line that stays on the screen says. The state keeps this instead of
/// the text, so a line that is already shown follows a change of the language.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Notice {
    SaveFailed,
    HubDriver(HubDriverError),
    DriverChanged,
    RegisterFailed,
    UnregisterFailed,
    CreatingReport,
    ReportCreated,
    ReportFailed,
    ReportFolderFailed,
    Update(UpdateFailure),
}

impl Notice {
    pub(crate) const fn inline(self, language: Language) -> Inline {
        match self {
            Self::SaveFailed => Inline::new(Tone::Fault, common::save_failed(language)),
            Self::HubDriver(error) => hub_error(language, error),
            Self::DriverChanged => Inline::new(
                Tone::Waiting,
                settings::driver_changes_after_restart(language),
            ),
            Self::RegisterFailed => {
                Inline::new(Tone::Fault, settings::register_failed(language)).with_help()
            }
            Self::UnregisterFailed => {
                Inline::new(Tone::Fault, settings::unregister_failed(language))
            }
            Self::CreatingReport => Inline::new(Tone::Working, settings::creating_report(language)),
            Self::ReportCreated => Inline::new(Tone::Ok, settings::report_created(language)),
            Self::ReportFailed => Inline::new(Tone::Fault, settings::report_failed(language)),
            Self::ReportFolderFailed => {
                Inline::new(Tone::Fault, settings::report_folder_failed(language))
            }
            Self::Update(failure) => failure.inline(language),
        }
    }
}

const fn hub_error(language: Language, error: HubDriverError) -> Inline {
    use HubDriverError as E;
    match error {
        E::SteamVrRunning => Inline::new(
            Tone::Waiting,
            common::quit_steamvr_and_press_again(language),
        ),
        E::ProcessUnavailable => Inline::new(Tone::Fault, common::steamvr_state_unknown(language)),
        E::MissingSettings | E::ReadSettings(_) | E::InvalidSettings => {
            Inline::new(Tone::Fault, common::steamvr_settings_unreadable(language))
        }
        E::Lock(_) | E::Backup(_) | E::RestoreRecord(_) | E::Write(_) | E::Verify => {
            Inline::new(Tone::Fault, common::steamvr_settings_not_written(language))
        }
        E::RecordDestination | E::UnboundRecord => {
            Inline::new(Tone::Fault, common::hub_driver_not_switched(language)).with_help()
        }
        E::Changed => Inline::new(Tone::Waiting, common::steamvr_settings_changed(language)),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct AvailableRelease {
    pub(crate) version: String,
    pub(crate) page_url: String,
    pub(crate) notes: Option<String>,
    pub(crate) installable: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum InstallPhase {
    #[default]
    Idle,
    Downloading {
        read: u64,
        total: u64,
    },
    #[cfg_attr(not(windows), allow(dead_code))]
    Preparing,
    #[cfg_attr(not(windows), allow(dead_code))]
    Restarting,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Busy {
    pub(crate) steamvr: bool,
    pub(crate) pairing: bool,
    pub(crate) setup: bool,
    pub(crate) power: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UpdateFailure {
    NotInstalled,
    SteamVr,
    Pairing,
    Setup,
    Power,
    Stopping,
    Location,
    Download,
    InvalidFile,
    Clock,
}

impl UpdateFailure {
    const fn inline(self, language: Language) -> Inline {
        use UpdateFailure as F;
        let (tone, text) = match self {
            F::NotInstalled => (
                Tone::Waiting,
                settings::install_from_download_page(language),
            ),
            F::SteamVr => (
                Tone::Waiting,
                common::quit_steamvr_and_press_again(language),
            ),
            F::Pairing => (Tone::Waiting, settings::press_again_after_pairing(language)),
            F::Setup => (Tone::Waiting, settings::press_again_after_setup(language)),
            F::Power => (
                Tone::Waiting,
                settings::press_again_after_power_off(language),
            ),
            F::Stopping => (Tone::Waiting, settings::press_again_later(language)),
            F::Location => (Tone::Fault, settings::update_failed(language)),
            F::Download => (Tone::Fault, settings::download_failed(language)),
            F::InvalidFile => (Tone::Fault, settings::download_invalid(language)),
            F::Clock => (
                Tone::Waiting,
                settings::adjust_clock_and_press_again(language),
            ),
        };
        Inline::new(tone, text)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ReportState {
    pub(crate) working: bool,
    pub(crate) notices: Vec<Notice>,
}

impl ReportState {
    pub(crate) fn begin(&mut self) -> bool {
        if self.working {
            return false;
        }
        self.working = true;
        self.notices = vec![Notice::CreatingReport];
        true
    }

    /// Export contents stay in the report README; only opening the folder needs an action.
    pub(crate) fn finished(&mut self, result: Result<bool, ()>) {
        self.working = false;
        self.notices.clear();
        let Ok(explorer_opened) = result else {
            self.notices.push(Notice::ReportFailed);
            return;
        };
        self.notices.push(Notice::ReportCreated);
        if !explorer_opened {
            self.notices.push(Notice::ReportFolderFailed);
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DriverState {
    pub(crate) startup_pending: bool,
    pub(crate) steamvr_available: bool,
    pub(crate) registered: bool,
    pub(crate) hub: HubDriverState,
    pub(crate) registration_notice: Option<Notice>,
    pub(crate) hub_notice: Option<Notice>,
}

impl Default for DriverState {
    fn default() -> Self {
        Self {
            startup_pending: true,
            steamvr_available: false,
            registered: false,
            hub: HubDriverState::Absent,
            registration_notice: None,
            hub_notice: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HubChoice {
    NeverAsk,
    Later,
    Disable,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct HubQuestion {
    pending: bool,
    shown: bool,
    deferred: bool,
    pub(crate) visible: bool,
    pub(crate) notice: Option<Notice>,
}

impl HubQuestion {
    pub(crate) fn queue(&mut self, should_ask: bool) {
        if !self.shown {
            self.pending = should_ask;
        }
    }

    pub(crate) fn defer(&mut self) {
        if !self.shown {
            self.deferred = true;
        }
    }

    pub(crate) fn needs_recheck(&self) -> bool {
        self.pending && !self.shown && self.deferred
    }

    pub(crate) fn rechecked(&mut self, should_ask: bool) {
        self.pending &= should_ask;
        self.deferred = false;
    }

    pub(crate) fn show_when_available(&mut self, visible: bool, other_dialog: bool) -> bool {
        if self.pending && (!visible || other_dialog) {
            self.defer();
        }
        if self.pending && !self.shown && !self.deferred && visible && !other_dialog {
            self.pending = false;
            self.shown = true;
            self.visible = true;
            self.notice = None;
            return true;
        }
        false
    }

    pub(crate) fn choose(&mut self, choice: HubChoice) -> bool {
        if !self.visible {
            return false;
        }
        self.notice = None;
        if choice == HubChoice::Later {
            self.visible = false;
        }
        true
    }

    pub(crate) fn saved_never_ask(&mut self, success: bool) {
        if success {
            self.visible = false;
        } else {
            self.notice = Some(Notice::SaveFailed);
        }
    }

    pub(crate) fn disabled(&mut self, result: Result<(), HubDriverError>) {
        match result {
            Ok(()) => {
                self.visible = false;
                self.notice = None;
            }
            Err(error) => self.notice = Some(Notice::HubDriver(error)),
        }
    }
}

/// One card of the main window, worded for the frame that draws it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Card {
    pub(crate) tone: Tone,
    pub(crate) headline: String,
    pub(crate) action: Option<&'static str>,
    pub(crate) help: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RegistrationNotice {
    Registered,
    RegisteredWhileRunning,
    Missing,
    Failed,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Cards {
    pub(crate) registration: Option<RegistrationNotice>,
    registration_shown: bool,
    connected_since_shown: bool,
    pub(crate) updated_version: Option<String>,
}

impl Cards {
    pub(crate) fn observe_connection(&mut self, connected: Option<bool>) -> bool {
        if self.registration != Some(RegistrationNotice::RegisteredWhileRunning) {
            return false;
        }
        if registration_disconnected(
            self.registration_shown,
            self.connected_since_shown,
            connected,
        ) {
            self.registration = None;
            return true;
        }
        if self.registration_shown && connected == Some(true) {
            self.connected_since_shown = true;
        }
        false
    }

    pub(crate) fn visible(
        &mut self,
        language: Language,
        _now: Duration,
        connected: Option<bool>,
    ) -> Vec<Card> {
        if self.registration == Some(RegistrationNotice::Registered) {
            self.registration = None;
        }
        self.registration_shown |= self.registration.is_some();
        self.observe_connection(connected);
        let mut result = Vec::new();
        let registration = match self.registration {
            Some(RegistrationNotice::Registered) | None => None,
            Some(RegistrationNotice::RegisteredWhileRunning) => Some((
                Tone::Waiting,
                main_window::trackers_after_steamvr_restart(language),
                None,
                false,
            )),
            Some(RegistrationNotice::Missing) => Some((
                Tone::Waiting,
                common::steamvr_not_found(language),
                Some(main_window::install_steamvr(language)),
                false,
            )),
            Some(RegistrationNotice::Failed) => Some((
                Tone::Fault,
                main_window::driver_register_failed(language),
                None,
                true,
            )),
        };
        if let Some((tone, headline, action, help)) = registration {
            result.push(Card {
                tone,
                headline: headline.to_owned(),
                action,
                help,
            });
        }
        if let Some(version) = &self.updated_version {
            result.push(Card {
                tone: Tone::Ok,
                headline: main_window::updated(language, version),
                action: None,
                help: false,
            });
        }
        result
    }
}

/// A known disconnect matters only after this card was shown and a connection was observed.
fn registration_disconnected(
    shown: bool,
    connected_since_shown: bool,
    connected: Option<bool>,
) -> bool {
    shown && connected_since_shown && connected == Some(false)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ReleaseState {
    pub(crate) integrated: bool,
    pub(crate) installed: bool,
    pub(crate) preferences: ReleaseSettings,
    pub(crate) available: Option<AvailableRelease>,
    pub(crate) install_target: Option<AvailableRelease>,
    pub(crate) install_phase: InstallPhase,
    pub(crate) install_worker_active: bool,
    pub(crate) update_notice: Option<Notice>,
    pub(crate) report: ReportState,
    pub(crate) driver: DriverState,
    pub(crate) hub_question: HubQuestion,
    pub(crate) cards: Cards,
}

impl Default for ReleaseState {
    fn default() -> Self {
        Self::new(false, false, ReleaseSettings::default())
    }
}

impl ReleaseState {
    pub(crate) fn new(integrated: bool, _development: bool, preferences: ReleaseSettings) -> Self {
        Self {
            integrated,
            installed: false,
            preferences,
            available: None,
            install_target: None,
            install_phase: InstallPhase::Idle,
            install_worker_active: false,
            update_notice: None,
            report: ReportState::default(),
            driver: DriverState {
                startup_pending: integrated,
                ..DriverState::default()
            },
            hub_question: HubQuestion::default(),
            cards: Cards::default(),
        }
    }

    pub(crate) fn startup_finished(
        &mut self,
        available: bool,
        registered: bool,
        hub: HubDriverState,
        ask: bool,
        card: Option<RegistrationNotice>,
    ) {
        self.driver.startup_pending = false;
        self.driver.steamvr_available = available;
        self.driver.registered = registered;
        self.driver.hub = hub;
        self.hub_question.queue(ask);
        self.cards.registration = card;
    }

    pub(crate) fn banner(&self) -> bool {
        self.preferences.update_check && self.available.is_some()
    }
    pub(crate) fn can_offer_install(&self) -> bool {
        self.integrated
            && self.installed
            && self
                .available
                .as_ref()
                .is_some_and(|release| release.installable)
    }

    /// Progress belongs to the release chosen when installation began, even
    /// when a preference change selects a different update in the meantime.
    pub(crate) fn displayed_release(&self) -> Option<&AvailableRelease> {
        if self.install_phase == InstallPhase::Idle {
            self.available.as_ref().or(self.install_target.as_ref())
        } else {
            self.install_target.as_ref().or(self.available.as_ref())
        }
    }

    pub(crate) fn checked(&mut self, latest: Option<AvailableRelease>) {
        if self.preferences.update_check {
            self.available = latest;
        }
    }

    pub(crate) fn check_enabled(&mut self, enabled: bool) {
        self.preferences.update_check = enabled;
        if !enabled {
            self.available = None;
        }
    }

    pub(crate) fn beta_enabled(&mut self, enabled: bool) {
        self.preferences.update_beta = enabled;
        self.available = None;
    }

    pub(crate) fn beta_waiting(&self, version: &str) -> bool {
        self.preferences.update_check
            && !self.preferences.update_beta
            && self.available.is_none()
            && self.install_target.is_none()
            && semver::Version::parse(version)
                .is_ok_and(|version| version.major >= 1 && !version.pre.is_empty())
    }

    pub(crate) fn begin_install(&mut self, busy: Busy) -> bool {
        let reason = if !self.installed {
            Some(UpdateFailure::NotInstalled)
        } else if self.install_worker_active {
            Some(UpdateFailure::Stopping)
        } else if busy.steamvr {
            Some(UpdateFailure::SteamVr)
        } else if busy.pairing {
            Some(UpdateFailure::Pairing)
        } else if busy.setup {
            Some(UpdateFailure::Setup)
        } else if busy.power {
            Some(UpdateFailure::Power)
        } else {
            None
        };
        self.update_notice = None;
        if let Some(reason) = reason {
            self.install_failed(reason);
            return false;
        }
        if !self.can_offer_install() {
            return false;
        }
        self.install_target.clone_from(&self.available);
        self.install_worker_active = true;
        self.install_phase = InstallPhase::Downloading { read: 0, total: 0 };
        true
    }

    pub(crate) fn install_failed(&mut self, failure: UpdateFailure) {
        self.update_notice = Some(Notice::Update(failure));
        self.install_phase = InstallPhase::Idle;
    }

    pub(crate) fn cancel_install(&mut self) {
        self.install_phase = InstallPhase::Idle;
        self.update_notice = None;
    }

    pub(crate) fn worker_finished(&mut self) {
        self.install_worker_active = false;
    }

    pub(crate) fn registration_finished(
        &mut self,
        unregister: bool,
        success: bool,
        running: Option<bool>,
    ) {
        if success {
            self.driver.registered = !unregister;
            self.driver.registration_notice =
                running.unwrap_or(true).then_some(Notice::DriverChanged);
            if !unregister && self.cards.registration == Some(RegistrationNotice::Failed) {
                self.cards.registration = None;
            }
        } else {
            self.driver.registration_notice = Some(if unregister {
                Notice::UnregisterFailed
            } else {
                Notice::RegisterFailed
            });
        }
    }

    pub(crate) fn clear_feedback(&mut self) {
        if self.install_phase == InstallPhase::Idle && !self.install_worker_active {
            self.install_target = None;
        }
        self.update_notice = None;
        self.report.notices.clear();
        self.driver.registration_notice = None;
        self.driver.hub_notice = None;
    }
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Action {
    Register,
    Unregister,
    DisableHub,
    RestoreHub,
    CreateReport,
    Update,
    CancelUpdate,
    Check(bool),
    Beta(bool),
}

pub(crate) fn beta_row_visible(version: &str) -> bool {
    semver::Version::parse(version).is_ok_and(|version| version.major >= 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const JA: Language = Language::Ja;

    fn shown(notice: Option<Notice>) -> Inline {
        notice.expect("a line is shown").inline(JA)
    }

    fn lines(report: &ReportState) -> Vec<Inline> {
        report
            .notices
            .iter()
            .map(|notice| notice.inline(JA))
            .collect()
    }

    #[test]
    fn every_line_keeps_its_approved_text_mark_and_button() {
        use std::io::ErrorKind::PermissionDenied;

        use HubDriverError as E;
        use Notice as N;
        use UpdateFailure as F;

        const READ: &str = "SteamVRの設定を読めませんでした";
        const WRITE: &str = "SteamVRの設定を書き換えられませんでした";
        const BY_HAND: &str = "VIVE Hubのドライバーを自動で切り替えられませんでした";
        const QUIT_STEAMVR: &str = "SteamVRを終了してから、もう一度押してください";
        for (notice, tone, text) in [
            (N::SaveFailed, Tone::Fault, "設定を保存できませんでした"),
            (N::HubDriver(E::SteamVrRunning), Tone::Waiting, QUIT_STEAMVR),
            (
                N::HubDriver(E::ProcessUnavailable),
                Tone::Fault,
                "SteamVRが終了しているかを確かめられませんでした",
            ),
            (N::HubDriver(E::MissingSettings), Tone::Fault, READ),
            (
                N::HubDriver(E::ReadSettings(PermissionDenied)),
                Tone::Fault,
                READ,
            ),
            (N::HubDriver(E::InvalidSettings), Tone::Fault, READ),
            (N::HubDriver(E::Lock(PermissionDenied)), Tone::Fault, WRITE),
            (
                N::HubDriver(E::Backup(PermissionDenied)),
                Tone::Fault,
                WRITE,
            ),
            (
                N::HubDriver(E::RestoreRecord(PermissionDenied)),
                Tone::Fault,
                WRITE,
            ),
            (N::HubDriver(E::Write(PermissionDenied)), Tone::Fault, WRITE),
            (N::HubDriver(E::Verify), Tone::Fault, WRITE),
            (N::HubDriver(E::RecordDestination), Tone::Fault, BY_HAND),
            (N::HubDriver(E::UnboundRecord), Tone::Fault, BY_HAND),
            (
                N::HubDriver(E::Changed),
                Tone::Waiting,
                "SteamVRの設定が変わりました。\nもう一度押してください",
            ),
            (
                N::DriverChanged,
                Tone::Waiting,
                "SteamVRを再起動すると切り替わります",
            ),
            (N::RegisterFailed, Tone::Fault, "登録できませんでした"),
            (
                N::UnregisterFailed,
                Tone::Fault,
                "登録を解除できませんでした",
            ),
            (N::CreatingReport, Tone::Working, "ファイルを作成しています"),
            (
                N::ReportCreated,
                Tone::Ok,
                "匿名化した報告用のファイルを作成しました",
            ),
            (
                N::ReportFailed,
                Tone::Fault,
                "ファイルを作成できませんでした",
            ),
            (
                N::ReportFolderFailed,
                Tone::Fault,
                "フォルダーを開けませんでした。\nファイルは%LOCALAPPDATA%\\OpenUT\\reportsにあります",
            ),
            (N::Update(F::SteamVr), Tone::Waiting, QUIT_STEAMVR),
            (
                N::Update(F::Pairing),
                Tone::Waiting,
                "ペアリングが終わってから、もう一度押してください",
            ),
            (
                N::Update(F::Setup),
                Tone::Waiting,
                "セットアップが終わってから、もう一度押してください",
            ),
            (
                N::Update(F::Power),
                Tone::Waiting,
                "トラッカーの電源が切れてから、もう一度押してください",
            ),
            (
                N::Update(F::Stopping),
                Tone::Waiting,
                "少し待ってから、もう一度押してください",
            ),
        ] {
            let help = matches!(
                notice,
                N::RegisterFailed | N::HubDriver(E::RecordDestination | E::UnboundRecord)
            );
            assert_eq!(notice.inline(JA), Inline { tone, text, help });
        }
    }

    #[test]
    fn displayed_release_uses_the_install_target_in_every_active_phase() {
        let mut target = latest();
        target.version = "1.1.0-beta.1".to_owned();
        target.notes = Some("beta notes".to_owned());
        let mut available = latest();
        available.version = "1.0.1".to_owned();
        available.notes = Some("stable notes".to_owned());
        for phase in [
            InstallPhase::Idle,
            InstallPhase::Downloading {
                read: 25,
                total: 100,
            },
            InstallPhase::Preparing,
            InstallPhase::Restarting,
        ] {
            let mut state = ReleaseState {
                install_phase: phase,
                install_target: Some(target.clone()),
                available: Some(available.clone()),
                ..ReleaseState::default()
            };
            assert_eq!(
                state.displayed_release(),
                Some(if phase == InstallPhase::Idle {
                    &available
                } else {
                    &target
                })
            );
            state.install_target = None;
            assert_eq!(state.displayed_release(), Some(&available));
            state.available = None;
            assert!(state.displayed_release().is_none());
            state.install_target = Some(target.clone());
            assert_eq!(state.displayed_release(), Some(&target));
        }
    }

    #[test]
    fn beta_controls_follow_the_running_version_and_wait_only_without_another_update() {
        for (version, row, hint) in [
            ("0.9.3", false, false),
            ("1.0.0", true, false),
            ("1.1.0", true, false),
            ("1.1.0-beta.1", true, true),
            ("invalid", false, false),
        ] {
            assert_eq!(beta_row_visible(version), row);
            for check in [false, true] {
                for beta in [false, true] {
                    let mut state = ReleaseState::default();
                    state.preferences.update_check = check;
                    state.preferences.update_beta = beta;
                    assert_eq!(state.beta_waiting(version), hint && check && !beta);
                    state.available = Some(latest());
                    assert!(!state.beta_waiting(version));
                    state.available = None;
                    state.install_target = Some(latest());
                    assert!(!state.beta_waiting(version));
                }
            }
        }
    }

    #[test]
    fn changing_beta_preference_clears_the_notification_and_preserves_each_install_phase() {
        for check in [false, true] {
            for phase in [
                InstallPhase::Idle,
                InstallPhase::Downloading {
                    read: 25,
                    total: 100,
                },
                InstallPhase::Preparing,
                InstallPhase::Restarting,
            ] {
                let mut state = ReleaseState::new(true, false, ReleaseSettings::default());
                state.preferences.update_check = check;
                state.available = Some(latest());
                state.install_target = Some(latest());
                state.install_phase = phase;
                state.install_worker_active = true;
                for beta in [true, false] {
                    state.beta_enabled(beta);
                    assert_eq!(state.preferences.update_beta, beta);
                    assert!(state.available.is_none());
                    assert!(!state.banner());
                    assert_eq!(state.install_target, Some(latest()));
                    assert_eq!(state.install_phase, phase);
                    assert!(state.install_worker_active);
                }
            }
        }
    }

    #[test]
    fn startup_driver_values_are_unknown_until_a_complete_result_arrives() {
        let mut state = ReleaseState::new(true, false, ReleaseSettings::default());
        assert!(state.driver.startup_pending);
        assert!(state.cards.registration.is_none());
        for (available, registered, hub, card) in [
            (true, true, HubDriverState::Enabled, None),
            (
                true,
                false,
                HubDriverState::Disabled,
                Some(RegistrationNotice::Failed),
            ),
            (
                false,
                false,
                HubDriverState::Absent,
                Some(RegistrationNotice::Missing),
            ),
        ] {
            state.driver.startup_pending = true;
            state.startup_finished(available, registered, hub, false, card);
            assert!(!state.driver.startup_pending);
            assert_eq!(state.driver.steamvr_available, available);
            assert_eq!(state.driver.registered, registered);
            assert_eq!(state.driver.hub, hub);
            assert_eq!(state.cards.registration, card);
            state.registration_finished(false, false, None);
            assert!(
                !state.driver.startup_pending,
                "later actions keep the inspected values"
            );
        }
        assert!(!ReleaseState::default().driver.startup_pending);
    }

    #[test]
    fn report_url_opens_the_bug_report_template() {
        assert_eq!(
            ISSUE_URL,
            "https://github.com/Rytaryu/OpenUT/issues/new?template=bug_report.yml"
        );
    }

    fn latest() -> AvailableRelease {
        AvailableRelease {
            version: "0.1.0-beta.2".to_owned(),
            page_url: "https://github.com/Rytaryu/OpenUT/releases/tag/v0.1.0-beta.2".to_owned(),
            notes: Some("直したこと\n- 架空の修正".to_owned()),
            installable: true,
        }
    }

    #[test]
    fn disabled_check_drops_banner_and_old_results_until_enabled() {
        let mut state = ReleaseState::new(true, true, ReleaseSettings::default());
        state.installed = true;
        state.checked(Some(latest()));
        assert!(state.banner());
        state.check_enabled(false);
        assert!(!state.banner());
        assert!(state.available.is_none());
        state.checked(Some(latest()));
        assert!(state.available.is_none());
        state.check_enabled(true);
        state.checked(Some(latest()));
        assert!(state.banner());
        state.checked(None);
        assert!(!state.banner());
    }

    #[test]
    fn only_installed_integrated_releases_offer_update_regardless_of_build_kind() {
        for integrated in [false, true] {
            for development in [false, true] {
                let mut state =
                    ReleaseState::new(integrated, development, ReleaseSettings::default());
                state.checked(Some(latest()));
                assert!(!state.can_offer_install());
                assert!(!state.begin_install(Busy::default()));
                assert_eq!(
                    shown(state.update_notice).text,
                    "ダウンロードページからインストールしてください"
                );
                state.installed = true;
                assert_eq!(state.can_offer_install(), integrated);
            }
        }
    }

    #[test]
    fn cancellation_restores_buttons_before_worker_exit_but_cannot_start_another_worker() {
        let mut state = ReleaseState::new(true, true, ReleaseSettings::default());
        state.installed = true;
        state.checked(Some(latest()));
        assert!(state.begin_install(Busy::default()));
        state.cancel_install();
        assert_eq!(state.install_phase, InstallPhase::Idle);
        assert!(state.update_notice.is_none());
        assert!(state.install_worker_active);
        assert!(!state.begin_install(Busy::default()));
        assert_eq!(shown(state.update_notice).tone, Tone::Waiting);
        assert!(
            shown(state.update_notice)
                .text
                .contains("少し待ってから、もう一度押してください")
        );
        state.worker_finished();
        assert!(state.begin_install(Busy::default()));
    }

    #[test]
    fn busy_actions_show_the_specific_reason_and_do_not_start_a_worker() {
        for (busy, expected) in [
            (
                Busy {
                    steamvr: true,
                    ..Busy::default()
                },
                "SteamVRを終了",
            ),
            (
                Busy {
                    pairing: true,
                    ..Busy::default()
                },
                "ペアリングが終わって",
            ),
            (
                Busy {
                    setup: true,
                    ..Busy::default()
                },
                "セットアップが終わって",
            ),
            (
                Busy {
                    power: true,
                    ..Busy::default()
                },
                "トラッカーの電源が切れて",
            ),
        ] {
            let mut state = ReleaseState::new(true, true, ReleaseSettings::default());
            state.installed = true;
            state.checked(Some(latest()));
            assert!(!state.begin_install(busy));
            assert!(!state.install_worker_active);
            assert!(shown(state.update_notice).text.contains(expected));
        }
    }

    #[test]
    fn install_failure_copy_keeps_recoverable_conditions_separate_from_failed_operations() {
        for (reason, expected, tone) in [
            (
                UpdateFailure::NotInstalled,
                "ダウンロードページからインストールしてください",
                Tone::Waiting,
            ),
            (
                UpdateFailure::Location,
                "更新できませんでした。ダウンロードページからインストールしてください",
                Tone::Fault,
            ),
            (
                UpdateFailure::Download,
                "ダウンロードできませんでした",
                Tone::Fault,
            ),
            (
                UpdateFailure::InvalidFile,
                "ダウンロードしたファイルが正規のものか確認できませんでした",
                Tone::Fault,
            ),
            (
                UpdateFailure::Clock,
                "PCの日付と時刻を合わせてから、もう一度押してください",
                Tone::Waiting,
            ),
        ] {
            let notice = Notice::Update(reason).inline(JA);
            assert_eq!(notice.tone, tone);
            assert_eq!(notice.text, expected);
            assert_eq!(notice.text.lines().count(), 1);
            assert!(!notice.text.contains("https://"));
        }
        let mut missing = Cards {
            registration: Some(RegistrationNotice::Missing),
            ..Default::default()
        };
        let output = missing.visible(JA, Duration::ZERO, None);
        assert_eq!(output[0].tone, Tone::Waiting);
        assert_eq!(output[0].headline, "SteamVRが見つかりません");
        assert!(
            output[0]
                .action
                .as_ref()
                .unwrap()
                .contains("SteamVRを入れてから")
        );
    }

    #[test]
    fn report_success_is_one_line_and_keeps_folder_opening_errors() {
        let mut state = ReportState::default();
        assert!(state.begin());
        assert_eq!(
            lines(&state),
            vec![Inline::new(Tone::Working, "ファイルを作成しています")]
        );
        assert!(!state.begin());
        state.finished(Ok(false));
        assert!(!state.working);
        let notices = lines(&state);
        assert_eq!(notices.len(), 2);
        assert_eq!(
            notices[0],
            Inline::new(Tone::Ok, "匿名化した報告用のファイルを作成しました")
        );
        assert_eq!(notices[1].tone, Tone::Fault);
        assert!(notices[1].text.contains("%LOCALAPPDATA%\\OpenUT\\reports"));
        assert!(state.begin());
        state.finished(Err(()));
        assert_eq!(
            lines(&state),
            vec![Inline::new(Tone::Fault, "ファイルを作成できませんでした")]
        );
    }

    #[test]
    fn report_success_has_no_content_summary() {
        let mut report = ReportState::default();
        assert!(report.begin());
        report.finished(Ok(true));
        assert_eq!(
            lines(&report),
            vec![Inline::new(
                Tone::Ok,
                "匿名化した報告用のファイルを作成しました"
            )]
        );
    }

    #[test]
    fn hub_question_waits_for_visible_main_window_and_other_dialogs_and_keeps_failures_open() {
        let mut question = HubQuestion::default();
        question.queue(true);
        assert!(!question.show_when_available(false, false));
        assert!(!question.show_when_available(true, true));
        assert!(question.needs_recheck());
        question.rechecked(true);
        assert!(question.show_when_available(true, false));
        assert!(question.choose(HubChoice::Disable));
        question.disabled(Err(HubDriverError::SteamVrRunning));
        assert!(question.visible);
        assert_eq!(shown(question.notice).tone, Tone::Waiting);
        assert!(question.choose(HubChoice::NeverAsk));
        question.saved_never_ask(false);
        assert!(question.visible);
        assert_eq!(shown(question.notice).text, "設定を保存できませんでした");
        question.saved_never_ask(true);
        assert!(!question.visible);
    }

    #[test]
    fn escaping_the_hub_question_is_later_and_does_not_save_a_preference() {
        let mut question = HubQuestion::default();
        question.queue(true);
        question.show_when_available(true, false);
        assert!(question.choose(HubChoice::Later));
        assert!(!question.visible);
        assert!(!question.show_when_available(true, false));
    }

    #[test]
    fn registration_while_steamvr_is_stopped_never_shows_a_card() {
        let mut cards = Cards {
            registration: Some(RegistrationNotice::Registered),
            ..Cards::default()
        };
        for at in [0, 30, 900] {
            assert!(cards.visible(JA, Duration::from_secs(at), None).is_empty());
        }
    }

    #[test]
    fn running_registration_waits_for_a_known_connection_then_disconnect_after_first_display() {
        let mut cards = Cards {
            registration: Some(RegistrationNotice::RegisteredWhileRunning),
            ..Default::default()
        };
        assert!(!cards.observe_connection(Some(true)));
        assert!(!cards.observe_connection(Some(false)));
        let visible = cards.visible(JA, Duration::from_secs(900), Some(false));
        assert_eq!(visible.len(), 1);
        assert_eq!(
            visible[0].headline,
            "SteamVRを再起動すると、トラッカーが出ます"
        );
        assert!(visible[0].action.is_none());
        for connected in [None, Some(false), None] {
            assert!(!cards.observe_connection(connected));
        }
        assert!(!cards.observe_connection(Some(true)));
        assert!(!cards.observe_connection(None));
        assert!(cards.observe_connection(Some(false)));
        assert!(
            cards
                .visible(JA, Duration::from_secs(901), Some(false))
                .is_empty()
        );
        assert!(!registration_disconnected(false, true, Some(false)));
        assert!(!registration_disconnected(true, false, Some(false)));
    }

    #[test]
    fn successful_register_or_reregister_clears_failure_and_unknown_process_keeps_restart_advice() {
        let mut state = ReleaseState::default();
        for running in [None, Some(true), Some(false)] {
            state.cards.registration = Some(RegistrationNotice::Failed);
            state.registration_finished(false, false, running);
            assert_eq!(state.cards.registration, Some(RegistrationNotice::Failed));
            state.registration_finished(true, true, running);
            assert_eq!(state.cards.registration, Some(RegistrationNotice::Failed));
            state.registration_finished(false, true, running);
            assert!(state.driver.registered);
            assert_eq!(state.cards.registration, None);
            assert_eq!(
                state.driver.registration_notice.is_some(),
                running != Some(false)
            );
        }
    }

    #[test]
    fn a_suppressed_registration_does_not_hide_the_update_card() {
        let mut cards = Cards {
            registration: Some(RegistrationNotice::Registered),
            updated_version: Some("0.1.0-beta.2".to_owned()),
            ..Default::default()
        };
        for at in [0, 30, 900] {
            let shown = cards.visible(JA, Duration::from_secs(at), None);
            assert_eq!(shown.len(), 1);
            assert_eq!(shown[0].headline, "OpenUT 0.1.0-beta.2に更新しました");
        }
    }

    #[test]
    fn deferred_hub_prompt_revalidates_and_later_never_reopens_in_the_same_boot() {
        let mut question = HubQuestion::default();
        question.defer();
        question.queue(true);
        assert!(question.needs_recheck());
        assert!(!question.show_when_available(true, false));
        question.rechecked(false);
        assert!(!question.show_when_available(true, false));
        assert!(!question.needs_recheck());

        let mut question = HubQuestion::default();
        question.queue(true);
        assert!(!question.needs_recheck());
        assert!(question.show_when_available(true, false));
        assert!(question.choose(HubChoice::Later));
        question.defer();
        question.queue(true);
        assert!(!question.needs_recheck());
        assert!(!question.show_when_available(true, false));
    }

    #[test]
    fn main_cards_keep_registration_then_update_order_without_paths() {
        let mut cards = Cards {
            registration: Some(RegistrationNotice::Failed),
            updated_version: Some("0.1.0-beta.2".to_owned()),
            ..Cards::default()
        };
        let output = cards.visible(JA, Duration::ZERO, None);
        assert_eq!(output.len(), 2);
        assert_eq!(output[0].headline, "SteamVRにOpenUTを登録できませんでした");
        assert!(output[0].help);
        assert!(output[1].headline.contains("に更新しました"));
        assert_eq!(output[1].action, None);
    }
}

#[cfg(test)]
mod replay_tests {
    use super::*;

    #[test]
    fn beta_switch_replay_discards_previous_results_without_interrupting_downloads() {
        use openut::update::{CheckSchedule, select_release};
        let mut state = ReleaseState::new(true, false, ReleaseSettings::default());
        state.installed = true;
        let mut schedule = CheckSchedule::new(true, Duration::ZERO);
        let response = br#"[{"draft":false,"prerelease":false,"tag_name":"v1.0.1","body":"stable notes"},{"draft":false,"prerelease":true,"tag_name":"v1.1.0-beta.1","body":"beta notes"}]"#;
        let view = |notice: &openut::update::ReleaseNotice| AvailableRelease {
            version: notice.version.clone(),
            page_url: notice.page_url.clone(),
            notes: notice.notes.clone(),
            installable: true,
        };
        let mut previous_check = None;
        let mut previous_at = Duration::ZERO;
        for line in include_str!("../../tests/fixtures/release/beta-flow.csv")
            .lines()
            .skip(1)
        {
            let (at, event) = line.split_once(',').unwrap();
            let now = Duration::from_millis(at.parse().unwrap());
            assert!(now >= previous_at);
            previous_at = now;
            match event {
                "check-before-switch" => previous_check = schedule.tick(now),
                "beta-on" | "beta-off" | "beta-on-while-disabled" => {
                    state.beta_enabled(event != "beta-off");
                    schedule.reselect(now);
                    assert!(!state.banner());
                    assert!(state.available.is_none());
                    if event != "beta-on" {
                        assert_eq!(
                            state.install_target.as_ref().unwrap().version,
                            "1.1.0-beta.1"
                        );
                        assert_eq!(
                            state.install_phase,
                            InstallPhase::Downloading {
                                read: 25,
                                total: 100
                            }
                        );
                        assert!(state.install_worker_active);
                    }
                }
                "old-result" => assert!(!schedule.complete(
                    previous_check.unwrap(),
                    select_release("1.0.0", false, response)
                )),
                "check-beta" | "check-stable" => {
                    let ticket = schedule.tick(now).unwrap();
                    assert!(schedule.tick(now).is_none());
                    assert!(schedule.complete(
                        ticket,
                        select_release("1.0.0", state.preferences.update_beta, response)
                    ));
                    state.checked(schedule.notice().map(view));
                    assert_eq!(
                        state.available.as_ref().unwrap().version,
                        if event == "check-beta" {
                            "1.1.0-beta.1"
                        } else {
                            "1.0.1"
                        }
                    );
                    let displayed = state.displayed_release().unwrap();
                    assert_eq!(displayed.version, "1.1.0-beta.1");
                    assert_eq!(displayed.notes.as_deref(), Some("beta notes"));
                    if event == "check-stable" {
                        assert_eq!(
                            state.install_phase,
                            InstallPhase::Downloading {
                                read: 25,
                                total: 100,
                            }
                        );
                    }
                }
                "begin-update" => assert!(state.begin_install(Busy::default())),
                "download-progress" => {
                    state.install_phase = InstallPhase::Downloading {
                        read: 25,
                        total: 100,
                    }
                }
                "disable-check" => {
                    state.check_enabled(false);
                    schedule.set_enabled(false, now);
                    assert!(!state.preferences.update_beta);
                }
                "no-disabled-check" => assert!(schedule.tick(now).is_none()),
                _ => panic!("unknown synthetic beta event"),
            }
        }
    }

    #[test]
    fn recorded_desktop_events_preserve_prompts_and_cancelled_worker_order() {
        let mut state = ReleaseState::new(true, true, ReleaseSettings::default());
        state.installed = true;
        let mut previous = 0;
        for line in include_str!("../../tests/fixtures/release/desktop-flow.csv")
            .lines()
            .skip(1)
        {
            let (at, event) = line.split_once(',').unwrap();
            let at: u64 = at.parse().unwrap();
            assert!(at >= previous);
            previous = at;
            match event {
                "autostart" => {
                    state.hub_question.defer();
                    assert!(!state.hub_question.visible);
                }
                "driver-ready" => state.hub_question.queue(true),
                "new-release" => state.checked(Some(AvailableRelease {
                    version: "0.1.0-beta.2".to_owned(),
                    page_url: "https://github.com/Rytaryu/OpenUT/releases/tag/v0.1.0-beta.2"
                        .to_owned(),
                    notes: None,
                    installable: true,
                })),
                "open-with-other-dialog" => {
                    assert!(!state.hub_question.show_when_available(true, true))
                }
                "close-other-dialog" => {
                    assert!(state.hub_question.needs_recheck());
                    state.hub_question.rechecked(true);
                    assert!(state.hub_question.show_when_available(true, false))
                }
                "disable-hub-blocked" => {
                    state.hub_question.choose(HubChoice::Disable);
                    state
                        .hub_question
                        .disabled(Err(HubDriverError::SteamVrRunning));
                    assert!(state.hub_question.visible);
                }
                "disable-hub-done" => {
                    state.hub_question.disabled(Ok(()));
                    assert!(!state.hub_question.visible);
                }
                "begin-update" => assert!(state.begin_install(Busy::default())),
                "disable-check" => {
                    state.check_enabled(false);
                    assert!(!state.banner());
                    assert!(state.available.is_none());
                    assert!(state.install_target.is_some());
                    assert!(matches!(
                        state.install_phase,
                        InstallPhase::Downloading { .. }
                    ));
                }
                "cancel-update" => {
                    state.cancel_install();
                    assert_eq!(state.install_phase, InstallPhase::Idle);
                    assert!(state.install_worker_active);
                }
                "retry-before-worker-exit" => assert!(!state.begin_install(Busy::default())),
                "worker-exited" => {
                    state.worker_finished();
                    assert!(!state.install_worker_active);
                }
                _ => panic!("unknown synthetic desktop event"),
            }
        }
    }
}
