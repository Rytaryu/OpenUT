//! One desktop and one runtime worker for every explicit trial scope.

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui;
use openut::language::Language;
use openut::run::pairing_io::PairingSnapshot;
use openut::run::power_io::PowerSnapshot;
use openut::run::setup_io::{SetupAction, SetupSnapshot, SetupStartError};
use openut::run::trial_io::TrialUiSession;
use openut::run::{ActionRejected, RunOptions};
use openut::text::main_window;
use openut_core::display::{DeviceRow, DisplayModel};
use openut_core::state::Connection;
use openut_runtime::pairing::PairingAction;
use openut_runtime::power::{PowerAction, PowerBlock};
use openut_runtime::setup::{Failure, Stage};

use super::pairing::{Dialogs, notice_text};
use super::settings::SettingsWindow;
use super::{exit, frame, render, setup::blocked_dialog, shell, windows_motion};
use crate::ui::setup::{self, HostHeader, SetupUi, audio::SetupAudio, model};
use crate::ui::{
    exit::ActionEffect,
    pairing::{RowControl, row_control},
    view,
};

const TRACKING_WAIT_S: u64 = 60;

pub(in crate::ui) fn run(
    options: RunOptions,
    instance: &openut::single_instance::DesktopGuard,
) -> openut::early_error::DesktopOutcome {
    let mut state = openut::early_error::DesktopState::default();
    let result = run_inner(options, &mut state, instance);
    openut::early_error::DesktopOutcome { result, state }
}

fn run_inner(
    options: RunOptions,
    state: &mut openut::early_error::DesktopState,
    instance: &openut::single_instance::DesktopGuard,
) -> Result<i32, String> {
    let options = openut::run::prepare_options(options);
    let desktop_launch = openut::autostart::DesktopLaunch::from_autostart(options.autostart);
    let launch = openut::restart::Launch::capture();
    let settings_path = options.config_path.clone();
    let features = openut::run::enabled_features(&options);
    let setup_enabled = features.contains(openut_command::Operation::Setup);
    let audio = setup_enabled.then(SetupAudio::new);
    let cues = audio
        .as_ref()
        .map_or_else(|| std::sync::mpsc::sync_channel(1).0, SetupAudio::sender);
    let session = Rc::new(TrialUiSession::spawn(options, cues)?);
    let settings = SettingsWindow::new(
        settings_path.as_deref(),
        session.frequency(),
        session.estimate(),
        session.notify(),
        desktop_launch,
        features,
    );
    let drawing = Rc::clone(&session);
    let refreshing = Rc::clone(&session);
    let finished = Rc::clone(&session);
    let window = Rc::new(RefCell::new(Window {
        settings: Some(settings),
        features,
        ..Window::default()
    }));
    let refresh_window = Rc::clone(&window);
    let action_window = Rc::clone(&window);
    let action_session = Rc::clone(&session);
    let state_window = Rc::clone(&window);
    let ready_update = Rc::new(RefCell::new(None));
    let refresh_update = Rc::clone(&ready_update);
    let result = shell::run_trial_until(
        "OpenUT",
        egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 640.0])
            .with_min_inner_size([1000.0, 600.0]),
        move |ui, openings| {
            window.borrow_mut().draw(ui, openings, &drawing);
        },
        Some(Box::new(move || {
            let mut window = refresh_window.borrow_mut();
            let refresh = window.refresh(&refreshing);
            if let Some(ready) = window.take_ready_update() {
                // The runtime and native teardown share the close time selected here.
                refreshing.request_restart();
                window.exit.update_ready();
                *refresh_update.borrow_mut() = Some(ready);
            }
            refresh
        })),
        Some(Box::new(move || finished.finished())),
        shell::TrialHooks {
            action: Box::new(move |request, visibility| {
                action_window
                    .borrow_mut()
                    .shell_request(request, visibility, &action_session)
            }),
            state: Box::new(move || state_window.borrow_mut().exit.state()),
        },
        Some(instance),
    );
    *state = result.state;
    let result = result.result;
    let session =
        Rc::try_unwrap(session).map_err(|_| "OpenUTの処理を終了できませんでした。".to_owned())?;
    if let Some(ready) = ready_update.take() {
        state.end = shell::End::Update;
        // run_trial_until returns only after the bounded native close barrier.
        // Even a failed barrier must finish the runtime with its bounded close.
        return Ok(restart_result(finish_update(
            session,
            launch,
            ready,
            matches!(result, Ok(shell::End::Update)),
        )));
    }
    if state.end == shell::End::Restart {
        let finished = session.finish_restart();
        let outcome = match finished {
            Err(_) => Err(openut::restart::Failure::CloseTimedOut),
            Ok(_) if result.is_err() => Err(openut::restart::Failure::CloseTimedOut),
            Ok(handoff) => {
                if let Some(handoff) = handoff {
                    openut::run::restart_notice(&handoff.finish());
                }
                match launch {
                    Err(error) => Err(openut::restart::Failure::spawn(&error)),
                    Ok(launch) => match openut::run::hold_console_for_restart(true) {
                        Err(_) => Err(openut::restart::Failure::Spawn {
                            kind: std::io::ErrorKind::Other,
                            code: None,
                        }),
                        Ok(_console) => openut::restart::after_close_logged(
                            &launch,
                            openut::restart::is_restarted(),
                            || openut::run::restart_notice("OpenUT を起動し直します。"),
                        ),
                    },
                }
            }
        };
        return Ok(restart_result(outcome));
    }
    let outcome = session.finish(state.end == shell::End::UserQuit);
    result.map(|_| 0).and(outcome.map(|()| 0))
}

fn finish_update(
    session: TrialUiSession,
    original: std::io::Result<openut::restart::Launch>,
    ready: openut::update::install_io::ReadyUpdate,
    native_closed: bool,
) -> Result<i32, openut::restart::Failure> {
    use openut::restart::update::{UpdateEvent, UpdateLaunch};
    use openut::restart::{Failure, update};

    let handoff = std::cell::RefCell::new(None);
    let close = || {
        let prepared = session
            .finish_update()
            .map_err(|_| Failure::CloseTimedOut)?;
        if !native_closed {
            return Err(Failure::CloseTimedOut);
        }
        *handoff.borrow_mut() = prepared;
        Ok(())
    };
    let original = match original {
        Ok(original) => original,
        Err(error) => {
            close()?;
            return Err(Failure::spawn(&error));
        }
    };
    let launch = UpdateLaunch::new(&original, &ready.installer, openut::VERSION, &ready.version);
    update::close_and_launch(
        &original,
        launch,
        openut::restart::is_restarted(),
        close,
        |event| match event {
            UpdateEvent::StartingNew => {
                if let Some(handoff) = handoff.borrow().as_ref() {
                    openut::run::restart_notice(&handoff.finish_update(&ready.version.to_string()));
                }
                openut::run::restart_notice(&format!(
                    "更新　{} → {}　インストーラーを起動します",
                    openut::VERSION,
                    ready.version,
                ));
            }
            UpdateEvent::StartFailed(failure) => {
                // The fallback can return directly to the waiting supervisor,
                // so retarget before restart_current, not only before a spawn.
                if let Some(handoff) = handoff.borrow().as_ref() {
                    openut::run::restart_notice(&handoff.finish());
                }
                let message = update::start_failure_message(failure);
                openut::run::restart_notice(&message);
                rfd::MessageDialog::new()
                    .set_title("OpenUT")
                    .set_level(rfd::MessageLevel::Error)
                    .set_description(&message)
                    .show();
            }
            UpdateEvent::RestartingCurrent => {
                openut::run::restart_notice("OpenUT を起動し直します。");
            }
        },
    )
}

fn restart_result(outcome: Result<i32, openut::restart::Failure>) -> i32 {
    match outcome {
        Ok(code) => code,
        Err(failure) => {
            openut::run::restart_notice(&failure.message());
            openut::restart::show_failure(failure);
            openut_runtime::exit::RESTART_FAILURE_EXIT
        }
    }
}

struct Window {
    features: openut_command::FeatureSet,
    settings: Option<SettingsWindow>,
    pairing: Option<PairingSnapshot>,
    setup: Option<SetupSnapshot>,
    power: Option<PowerSnapshot>,
    waiting: DisplayModel,
    dialog: Dialogs,
    host: Option<DeviceRow>,
    setup_open: bool,
    starting: bool,
    previous_stage: Stage,
    setup_state: SetupUi,
    blocked: Option<Failure>,
    focus_blocked: bool,
    power_reason: Option<PowerBlock>,
    focus_power_reason: bool,
    rejected: Option<ActionRejected>,
    exit: exit::Dialog,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            features: openut_command::FeatureSet::none(),
            settings: None,
            pairing: None,
            setup: None,
            power: None,
            waiting: view::waiting(),
            dialog: Dialogs::default(),
            host: None,
            setup_open: false,
            starting: false,
            previous_stage: Stage::Idle,
            setup_state: SetupUi::default(),
            blocked: None,
            focus_blocked: false,
            power_reason: None,
            focus_power_reason: false,
            rejected: None,
            exit: exit::Dialog::default(),
        }
    }
}

impl Window {
    fn take_ready_update(&mut self) -> Option<openut::update::install_io::ReadyUpdate> {
        self.settings.as_mut()?.take_ready_update()
    }

    fn observe(&mut self, session: &TrialUiSession) -> bool {
        let pairing = session.pairing_snapshot();
        let mut changed = match (&self.pairing, &pairing) {
            (Some(old), Some(next)) => {
                old.display != next.display
                    || old.pairing != next.pairing
                    || old.open_available != next.open_available
            }
            (None, None) => false,
            _ => true,
        };
        self.pairing = pairing;
        if let Some(pairing) = &self.pairing {
            changed |= self.dialog.observe(&pairing.pairing);
        }
        while let Some(reply) = session.take_pairing_open_reply() {
            changed |= self.dialog.open_reply(reply);
        }
        changed |= self.observe_setup(session.setup_snapshot(), session.take_start_reply());
        let power = session.power_snapshot();
        changed |= self.power != power;
        self.power = power;
        while let Some(reason) = session.take_power_blocked() {
            self.power_reason = Some(reason);
            self.focus_power_reason = true;
            changed = true;
        }
        changed |= self.exit.observe(session.exit_snapshot().as_ref());
        let display = self.display().clone();
        let busy = crate::ui::release::Busy {
            steamvr: false,
            pairing: self.pairing.as_ref().is_some_and(|snapshot| {
                !matches!(
                    snapshot.pairing.state,
                    openut_runtime::pairing::PairingState::Closed
                        | openut_runtime::pairing::PairingState::Stopped
                )
            }),
            setup: self.setup.as_ref().is_some_and(|snapshot| {
                !matches!(
                    snapshot.view.stage,
                    Stage::Idle | Stage::Done | Stage::SaveUnconfirmed
                )
            }),
            power: self.power.as_ref().is_some_and(|snapshot| {
                snapshot
                    .power
                    .slots
                    .contains(&openut_runtime::power::PowerState::Busy)
            }),
        };
        if let Some(settings) = &mut self.settings {
            settings.set_busy(busy);
            for connected in session.take_steamvr_connections() {
                changed |= settings.observe_steamvr_connection(Some(connected));
            }
            changed |= settings.observe_steamvr_connection(session.steamvr_connected());
            settings.observe_display(&display);
            settings.merge_known_values(&session.report_known_values());
        }
        changed
    }

    fn shell_request(
        &mut self,
        request: shell::Request,
        visibility: shell::WindowVisibility,
        session: &TrialUiSession,
    ) -> shell::Response {
        self.observe(session);
        let can_power_off = session
            .exit_snapshot()
            .is_some_and(|snapshot| snapshot.can_power_off)
            && self.features.contains(openut_command::Operation::Power);
        self.exit_request(request, visibility, can_power_off)
    }

    fn exit_request(
        &mut self,
        request: shell::Request,
        visibility: shell::WindowVisibility,
        can_power_off: bool,
    ) -> shell::Response {
        let was_open = self.exit.visible();
        let response = self.exit.request(request, visibility, can_power_off);
        // A visible window opens the exit dialog without a restoration command.
        if !was_open && self.exit.visible() {
            self.blocked = None;
            self.power_reason = None;
            self.dialog.dismiss_reason();
        }
        response
    }

    fn observe_setup(
        &mut self,
        next: Option<SetupSnapshot>,
        reply: Option<Result<(), SetupStartError>>,
    ) -> bool {
        let mut changed = self.setup != next;
        if let Some(reply) = reply {
            self.starting = false;
            match reply {
                Ok(()) => self.enter_setup(),
                Err(
                    SetupStartError::Blocked(Failure::SendingDisabled)
                    | SetupStartError::RestartRequired(Failure::SendingDisabled),
                ) => {}
                Err(SetupStartError::Blocked(reason)) => self.show_blocked(reason),
                Err(SetupStartError::RestartRequired(reason)) => {
                    self.show_blocked(model::restart_required(reason));
                }
                Err(SetupStartError::AwaitingOutcome) => {}
            }
            changed = true;
        }
        if let Some(next) = &next {
            if next.view.stage == Stage::Identify && self.previous_stage != Stage::Identify {
                self.host = None;
                self.enter_setup();
            }
            if next.view.stage == Stage::Idle && self.previous_stage == Stage::Identify {
                self.setup_open = false;
            }
            self.previous_stage = next.view.stage;
            if let Some(host) = &next.host {
                self.host = Some(host.clone());
            }
        }
        self.setup = next;
        changed
    }

    fn refresh(&mut self, session: &TrialUiSession) -> Option<shell::Refresh> {
        let changed = self.observe(session);
        let settings_changed = self
            .settings
            .as_mut()
            .is_some_and(SettingsWindow::poll_changed);
        (changed || settings_changed).then(|| shell::Refresh {
            overall: view::visible_overall(self.display()),
        })
    }

    fn display(&self) -> &DisplayModel {
        self.pairing
            .as_ref()
            .map_or(&self.waiting, |snapshot| &snapshot.display)
    }

    fn enter_setup(&mut self) {
        if let Some(settings) = &mut self.settings {
            settings.close();
        }
        self.dialog.close();
        self.setup_open = true;
        self.setup_state = SetupUi::default();
        self.blocked = None;
    }

    fn show_blocked(&mut self, reason: Failure) {
        self.setup_open = false;
        self.blocked = Some(reason);
        self.focus_blocked = true;
    }

    fn start(&mut self, session: &TrialUiSession) {
        if self.starting {
            return;
        }
        match session.setup_action(SetupAction::Start) {
            Ok(()) => {
                self.starting = true;
                self.rejected = None;
            }
            Err(rejected) => self.rejected = Some(rejected),
        }
    }

    fn setup_command(&mut self, action: model::Action) -> Option<SetupAction> {
        match action {
            model::Action::Close => {
                self.setup_open = false;
                None
            }
            model::Action::Cancel => Some(SetupAction::Cancel),
            model::Action::Retry => Some(SetupAction::Start),
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui, openings: u32, session: &TrialUiSession) {
        let language = openut::language::current();
        self.observe(session);
        if let Some(settings) = &mut self.settings {
            settings.observe_openings(openings);
        }
        let exit_visible = self.exit.visible();
        let other_modal = exit_visible
            || self.dialog.visible()
            || self.blocked.is_some()
            || self.power_reason.is_some()
            || self.setup_open;
        if let Some(settings) = &mut self.settings {
            if other_modal {
                settings.defer_hub();
            }
            settings.publish_frame(ui.ctx(), other_modal);
        }
        let stage_open = self.setup_open
            && self
                .setup
                .as_ref()
                .is_some_and(|s| s.view.stage != Stage::Idle);
        setup::update_zoom(ui.ctx(), stage_open);
        let serial_tail_length = view::trial_serial_tail_length(
            self.display(),
            self.pairing.as_ref().map(|snapshot| &snapshot.pairing),
        );
        if stage_open && let Some(snapshot) = &self.setup {
            let host = self.host.as_ref().map(|host| {
                let mut shown = view::trial_device(language, host, serial_tail_length);
                shown.notice_tail = view::trial_notice_tail(
                    shown.notice_tail,
                    self.display(),
                    self.pairing.as_ref().map(|snapshot| &snapshot.pairing),
                );
                shown
            });
            let action = ui
                .add_enabled_ui(!exit_visible, |ui| {
                    setup::draw(
                        language,
                        ui,
                        &snapshot.view,
                        host.as_ref().map(|host| HostHeader {
                            name: &host.name,
                            number: host.number,
                            serial: host.serial,
                            notice_tail: host.notice_tail,
                        }),
                        &mut self.setup_state,
                        windows_motion::animations_enabled(),
                        snapshot.reach_angles,
                        snapshot.restart_required,
                    )
                })
                .inner;
            if exit_visible {
                self.draw_exit(ui, language, session);
                return;
            }
            if let Some(action) = action {
                match self.setup_command(action) {
                    Some(SetupAction::Start) => self.start(session),
                    Some(SetupAction::Cancel) => {
                        self.rejected = session.setup_action(SetupAction::Cancel).err()
                    }
                    None => {}
                }
                ui.ctx().request_repaint();
            }
            return;
        }
        let reason_visible =
            self.dialog.visible() || self.blocked.is_some() || self.power_reason.is_some();
        if !reason_visible
            && frame::show_if_open(
                ui,
                self.settings.as_ref().is_some_and(SettingsWindow::is_open),
                !exit_visible
                    && !self
                        .settings
                        .as_ref()
                        .is_some_and(SettingsWindow::modal_visible),
                |ui| {
                    self.settings
                        .as_mut()
                        .is_some_and(|s| s.draw_if_open(ui, language))
                },
            )
            .unwrap_or(false)
        {
            if exit_visible {
                self.draw_exit(ui, language, session);
            } else if let Some(settings) = &mut self.settings {
                settings.hub_dialog(ui, language, false);
            }
            return;
        }
        if let Some(settings) = &mut self.settings {
            let cards = settings.cards(language);
            ui.ctx()
                .data_mut(|data| data.insert_temp(egui::Id::unique("release-cards"), cards));
        }
        let display = self.display();
        let pairing = self.pairing.as_ref().map(|snapshot| &snapshot.pairing);
        let open_available = self
            .pairing
            .as_ref()
            .is_some_and(|snapshot| snapshot.open_available);
        let mut window = view::trial_window_with_tail_length(
            language,
            display,
            TRACKING_WAIT_S,
            serial_tail_length,
        );
        for device in &mut window.devices {
            device.notice_tail = view::trial_notice_tail(device.notice_tail, display, pairing);
        }
        let unpair_controls = display
            .devices
            .iter()
            .map(|row| {
                pairing.map_or(RowControl::Hidden, |shown| {
                    row_control(shown, row.serial.as_ref())
                })
            })
            .collect::<Vec<_>>();
        let power_actions = self
            .power
            .as_ref()
            .map(|snapshot| power_actions(display, snapshot));
        let action = render::draw(
            ui,
            &window,
            self.rejected
                .map(|ActionRejected| main_window::action_rejected(language)),
            pairing.and_then(|shown| notice_text(language, shown.notice, open_available)),
            self.features
                .contains(openut_command::Operation::Pairing)
                .then_some(render::PairingControls {
                    open_available,
                    unpair_controls: &unpair_controls,
                }),
            self.features.contains(openut_command::Operation::Setup),
            self.power
                .as_ref()
                .filter(|_| self.features.contains(openut_command::Operation::Power))
                .zip(power_actions.as_ref())
                .map(|(snapshot, actions)| render::PowerControls {
                    view: &snapshot.power,
                    row_actions: actions,
                }),
        );
        if exit_visible {
            ui.add_enabled_ui(false, |ui| {
                self.dialog
                    .draw_behind_exit(ui, language, pairing, serial_tail_length);
            });
            self.draw_exit(ui, language, session);
            return;
        }
        if self.dialog.visible() {
            if let Some(action) = self.dialog.draw(ui, language, pairing, serial_tail_length) {
                self.send_pairing(ui, session, action);
            }
            return;
        }
        if let Some(reason) = self.blocked {
            if blocked_dialog(
                ui,
                language,
                reason,
                std::mem::take(&mut self.focus_blocked),
            ) {
                self.blocked = None;
                ui.ctx().request_repaint();
            }
            return;
        }
        if let Some(reason) = self.power_reason {
            if render::power::reason(
                ui,
                language,
                reason,
                std::mem::take(&mut self.focus_power_reason),
            ) {
                self.power_reason = None;
                ui.ctx().request_repaint();
            }
            return;
        }
        if let Some(settings) = &mut self.settings
            && settings.hub_dialog(ui, language, false)
        {
            settings.publish_frame(ui.ctx(), true);
            return;
        }
        match action {
            Some(render::Action::Pairing(action)) => self.send_pairing(ui, session, action),
            Some(render::Action::Setup) => {
                self.start(session);
                ui.ctx().request_repaint();
            }
            Some(render::Action::Power(action)) => {
                self.rejected = session.power_action(action).err();
                ui.ctx().request_repaint();
            }
            Some(render::Action::Settings) => {
                if let Some(settings) = &mut self.settings {
                    settings.open();
                }
                ui.ctx().request_repaint();
            }
            Some(render::Action::Folder) | None => {}
        }
    }

    fn draw_exit(&mut self, ui: &mut egui::Ui, language: Language, session: &TrialUiSession) {
        if let Some(action) = self.exit.draw(ui, language) {
            match self.exit.action(action) {
                ActionEffect::Restart => session.request_restart(),
                ActionEffect::PowerOff => {
                    if let Err(rejected) = session.power_off_and_exit() {
                        self.exit.rejected();
                        self.rejected = Some(rejected);
                    }
                }
                ActionEffect::None => {}
            }
            ui.ctx().request_repaint();
        }
    }

    fn send_pairing(&mut self, ui: &egui::Ui, session: &TrialUiSession, action: PairingAction) {
        match session.pairing_action(action.clone()) {
            Ok(()) => {
                if action != PairingAction::Open {
                    self.dialog.request(&action);
                }
                self.rejected = None;
            }
            Err(rejected) => self.rejected = Some(rejected),
        }
        ui.ctx().request_repaint();
    }
}

fn power_actions(display: &DisplayModel, snapshot: &PowerSnapshot) -> Vec<Option<PowerAction>> {
    display
        .devices
        .iter()
        .map(|row| {
            snapshot
                .display
                .devices
                .iter()
                .position(|old| {
                    old.label == row.label
                        && old.serial == row.serial
                        && old.connection == Connection::Dongle
                        && row.connection == Connection::Dongle
                })
                .and_then(|index| snapshot.row_actions.get(index).copied().flatten())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use openut_runtime::setup::{Setup, SetupConfig};

    fn snapshot(stage: Stage) -> SetupSnapshot {
        let mut view = Setup::new(SetupConfig::default()).view();
        view.stage = stage;
        view.step = 1;
        SetupSnapshot {
            display: view::waiting(),
            view,
            restart_required: None,
            host: None,
            reach_angles: SetupConfig::default().scan.reach_angles(),
        }
    }

    #[test]
    fn exit_cancel_keeps_pairing_and_setup_and_dismisses_only_reason_dialogs() {
        for can_power_off in [false, true] {
            for (visibility, show, cancel) in [
                (
                    shell::WindowVisibility::Visible,
                    shell::Response::None,
                    shell::Response::None,
                ),
                (
                    shell::WindowVisibility::Minimized,
                    shell::Response::Show,
                    shell::Response::Minimize,
                ),
            ] {
                let mut window = Window {
                    setup: Some(snapshot(Stage::Identify)),
                    setup_open: true,
                    blocked: Some(model::restart_required(Failure::HubAppeared)),
                    power_reason: Some(PowerBlock::DongleStopped),
                    rejected: Some(ActionRejected),
                    ..Window::default()
                };
                window.dialog.open_reply(Ok(true));
                let setup = window.setup.clone();
                assert_eq!(
                    window.exit_request(shell::Request::Quit, visibility, can_power_off),
                    show,
                );
                assert!(window.exit.visible());
                assert!(window.blocked.is_none() && window.power_reason.is_none());
                // Restoring the minimized window must not change cancellation.
                assert_eq!(
                    window.exit_request(
                        shell::Request::Quit,
                        shell::WindowVisibility::Visible,
                        can_power_off,
                    ),
                    shell::Response::None
                );
                window.exit.action(exit::Action::Cancel);
                assert_eq!(window.exit.state().response, cancel);
                assert_eq!(window.exit.state().response, shell::Response::None);
                assert!(!window.exit.visible());
                assert!(window.dialog.visible() && window.setup_open);
                assert_eq!(window.setup, setup);
                assert_eq!(window.rejected, Some(ActionRejected));
            }
        }
    }

    #[test]
    fn pairing_close_then_setup_and_result_close_use_the_same_window() {
        let mut window = Window::default();
        window.dialog.open_reply(Ok(true));
        assert!(window.dialog.visible());
        window.dialog.request(&PairingAction::Close);
        assert!(!window.dialog.visible());
        window.dialog.open_reply(Ok(false));
        assert!(!window.dialog.visible());
        assert!(window.observe_setup(Some(snapshot(Stage::Identify)), Some(Ok(()))));
        assert!(window.setup_open && !window.dialog.visible());
        assert_eq!(window.previous_stage, Stage::Identify);
        window.observe_setup(Some(snapshot(Stage::Done)), None);
        assert_eq!(window.setup_command(model::Action::Close), None);
        assert!(!window.setup_open);
        assert_eq!(window.setup.as_ref().unwrap().view.stage, Stage::Done);
        assert_eq!(
            window.setup_command(model::Action::Cancel),
            Some(SetupAction::Cancel)
        );
        assert_eq!(
            window.setup_command(model::Action::Retry),
            Some(SetupAction::Start)
        );
    }

    #[test]
    fn unavailable_setup_reply_does_not_open_setup_or_a_legacy_reason_dialog() {
        for error in [
            SetupStartError::Blocked(Failure::SendingDisabled),
            SetupStartError::RestartRequired(Failure::SendingDisabled),
        ] {
            let mut window = Window {
                starting: true,
                ..Window::default()
            };
            assert!(window.observe_setup(None, Some(Err(error))));
            assert!(!window.setup_open && !window.starting);
            assert!(window.blocked.is_none());
        }
    }

    #[test]
    fn retry_from_a_preserved_result_shows_the_runtime_restart_reason() {
        use openut_runtime::setup::{Saving, StartSent};
        for mut result in [
            snapshot(Stage::Starting),
            snapshot(Stage::SaveUnconfirmed),
            snapshot(Stage::Saving),
        ] {
            match result.view.stage {
                Stage::Starting => {
                    result.view.cancelled = true;
                    result.view.start_sent = StartSent::Maybe;
                }
                Stage::SaveUnconfirmed => result.view.saving = Some(Saving::Unknown),
                Stage::Saving => {
                    result.view.saving = Some(Saving::Failed);
                    result.view.failure = Some(Failure::SaveFailed);
                }
                _ => unreachable!(),
            }
            for reason in [
                Failure::HubAppeared,
                Failure::CaptureOverflow,
                Failure::DongleStopped,
            ] {
                result.restart_required = Some(reason);
                let mut window = Window {
                    setup: Some(result.clone()),
                    setup_open: true,
                    ..Window::default()
                };
                assert_eq!(
                    window.setup_command(model::Action::Retry),
                    Some(SetupAction::Start)
                );
                window.observe_setup(
                    Some(result.clone()),
                    Some(Err(SetupStartError::RestartRequired(reason))),
                );
                assert_eq!(window.blocked, Some(model::restart_required(reason)));
                assert!(!window.setup_open);
            }
        }
    }

    #[test]
    fn power_actions_follow_identity_when_snapshot_rows_arrive_in_a_different_order() {
        use openut_core::tracker::{Serial, TrackerLabel};
        use openut_runtime::power::{PowerState, PowerView};
        use openut_runtime::{ConnId, Slot};
        let row = |label: char| DeviceRow {
            identify_stalled: false,
            position_estimated: false,
            standby: false,
            tracking_loss_ms: None,
            label: TrackerLabel {
                serial_tail: Some(label.to_string()),
                ..TrackerLabel::default()
            },
            serial: Some(Serial(format!("SYNTHETIC-{label}"))),
            connection: Connection::Dongle,
            battery: None,
            state: None,
            firmware: None,
            host: false,
        };
        let mut old = view::waiting();
        old.devices = vec![row('A'), row('B')];
        let a = PowerAction::Off {
            slot: Slot::new(0).unwrap(),
            conn: ConnId(1),
        };
        let b = PowerAction::Off {
            slot: Slot::new(1).unwrap(),
            conn: ConnId(2),
        };
        let snapshot = PowerSnapshot {
            display: old.clone(),
            power: PowerView {
                identifying: [false; 5],
                slots: [PowerState::Idle; 5],
                all_off_enabled: true,
                failures: [false; 5],
                blocked: None,
            },
            row_actions: vec![Some(a), Some(b)],
        };
        old.devices.reverse();
        assert_eq!(power_actions(&old, &snapshot), vec![Some(b), Some(a)]);
        old.devices[0].serial = Some(Serial("SYNTHETIC-C".into()));
        old.devices[1].connection = Connection::Disconnected;
        assert_eq!(power_actions(&old, &snapshot), vec![None, None]);
    }
}
