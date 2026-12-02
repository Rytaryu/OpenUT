//! Main-window setup UI for the explicitly requested K6 trial.

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui;
use openut::run::RunOptions;
use openut::run::setup_io::{SetupAction, SetupSnapshot, SetupStartError, SetupUiSession};
use openut_core::display::{DeviceRow, DisplayModel};
use openut_runtime::setup::Stage;

use super::settings::SettingsWindow;
use super::{fonts, render, shell, windows_motion};
use crate::ui::setup::{self, HostHeader, SetupUi, audio::SetupAudio, model};
use crate::ui::view;

const TRACKING_WAIT_S: u64 = 60;

pub(in crate::ui) fn run(options: RunOptions) -> Result<(), String> {
    let audio = SetupAudio::new();
    let settings_path = options.config_path.clone();
    let session = Rc::new(SetupUiSession::spawn(options, audio.sender())?);
    let settings = SettingsWindow::new(settings_path.as_deref(), session.frequency());
    let drawing = Rc::clone(&session);
    let refreshing = Rc::clone(&session);
    let finished = Rc::clone(&session);
    let window = Rc::new(RefCell::new(Window {
        settings: Some(settings),
        ..Window::default()
    }));
    let refresh_window = Rc::clone(&window);
    let result = shell::run_until(
        "OpenUT",
        egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 640.0])
            .with_min_inner_size([1000.0, 600.0]),
        move |ui, openings| {
            let mut window = window.borrow_mut();
            if let Some(settings) = &mut window.settings {
                settings.observe_openings(openings);
            }
            window.draw(ui, &drawing);
        },
        Some(Box::new(move || {
            refresh_window.borrow_mut().refresh(&refreshing)
        })),
        Some(Box::new(move || finished.finished())),
    );
    let session = Rc::try_unwrap(session)
        .map_err(|_| "セットアップの処理を終了できませんでした。".to_owned())?;
    let outcome = session.finish();
    result.map(|_| ()).and(outcome)
}

struct Window {
    settings: Option<SettingsWindow>,
    snapshot: Option<SetupSnapshot>,
    waiting: DisplayModel,
    host: Option<DeviceRow>,
    tray: view::TrayView,
    first_refresh: bool,
    open: bool,
    starting: bool,
    previous_stage: Stage,
    blocked: Option<model::Blocked>,
    focus_blocked: bool,
    setup: SetupUi,
    error: Option<String>,
}

impl Default for Window {
    fn default() -> Self {
        let waiting = view::waiting();
        Self {
            settings: None,
            tray: view::tray(&waiting, TRACKING_WAIT_S),
            waiting,
            snapshot: None,
            host: None,
            first_refresh: true,
            open: false,
            starting: false,
            previous_stage: Stage::Idle,
            blocked: None,
            focus_blocked: false,
            setup: SetupUi::default(),
            error: None,
        }
    }
}

impl Window {
    fn refresh(&mut self, session: &SetupUiSession) -> Option<shell::Refresh> {
        let settings_changed = self
            .settings
            .as_mut()
            .is_some_and(SettingsWindow::poll_changed);
        let changed = self.observe(session) || settings_changed;
        let open_window = std::mem::take(&mut self.first_refresh);
        let tray = view::tray(self.display(), TRACKING_WAIT_S);
        let tray_changed = tray.overall != self.tray.overall || tray.tooltip != self.tray.tooltip;
        self.tray = tray;
        (open_window || changed || tray_changed).then(|| shell::Refresh {
            overall: self.tray.overall,
            tooltip: self.tray.tooltip.clone(),
            open_window,
        })
    }

    fn observe(&mut self, session: &SetupUiSession) -> bool {
        let next = session.snapshot();
        let mut changed = next != self.snapshot;
        if let Some(reply) = session.take_start_reply() {
            self.starting = false;
            match reply {
                Ok(()) => self.enter_setup(),
                Err(SetupStartError::Blocked(reason)) => self.show_blocked(model::blocked(reason)),
                Err(SetupStartError::RestartRequired(reason)) => {
                    self.show_blocked(model::restart_required(reason));
                }
                Err(SetupStartError::AwaitingOutcome) => {}
            }
            changed = true;
        }
        if let Some(next) = next.as_ref() {
            let stage = next.view.stage;
            if stage == Stage::Identify && self.previous_stage != Stage::Identify {
                self.host = None;
                self.enter_setup();
            }
            if stage == Stage::Idle && self.previous_stage == Stage::Identify {
                self.open = false;
            }
            self.previous_stage = stage;
            if let Some(host) = &next.host {
                self.host = Some(host.clone());
            }
        }
        self.snapshot = next;
        changed
    }

    fn display(&self) -> &DisplayModel {
        self.snapshot
            .as_ref()
            .map_or(&self.waiting, |snapshot| &snapshot.display)
    }

    fn enter_setup(&mut self) {
        if let Some(settings) = &mut self.settings {
            settings.close();
        }
        self.open = true;
        self.setup = SetupUi::default();
        self.blocked = None;
    }

    fn show_blocked(&mut self, message: model::Blocked) {
        self.open = false;
        self.blocked = Some(message);
        self.focus_blocked = true;
    }

    fn start(&mut self, session: &SetupUiSession) {
        if self.starting {
            return;
        }
        match session.action(SetupAction::Start) {
            Ok(()) => {
                self.starting = true;
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui, session: &SetupUiSession) {
        self.observe(session);
        let stage_open = self.open
            && self
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.view.stage != Stage::Idle);
        setup::update_zoom(ui.ctx(), stage_open);

        if stage_open && let Some(snapshot) = &self.snapshot {
            let host = self.host.as_ref().map(view::device);
            let action = setup::draw(
                ui,
                &snapshot.view,
                host.as_ref().map(|tracker| HostHeader {
                    name: &tracker.name,
                    serial: tracker.serial,
                }),
                &mut self.setup,
                windows_motion::animations_enabled(),
                snapshot.reach_tol_deg,
                snapshot.restart_required,
            );
            match action {
                Some(model::Action::Close) => self.open = false,
                Some(model::Action::Retry) => self.start(session),
                Some(model::Action::Cancel) => {
                    if let Err(error) = session.action(SetupAction::Cancel) {
                        self.error = Some(error);
                    }
                }
                None => return,
            }
            ui.ctx().request_repaint();
            return;
        }

        if self
            .settings
            .as_mut()
            .is_some_and(|settings| settings.draw_if_open(ui))
        {
            return;
        }
        let view = view::window(self.display(), TRACKING_WAIT_S);
        let action = render::draw(ui, &view, None, self.error.as_deref(), None, true, None);
        if let Some(message) = self.blocked {
            if blocked_dialog(ui, message, std::mem::take(&mut self.focus_blocked)) {
                self.blocked = None;
                ui.ctx().request_repaint();
            }
        } else if matches!(action, Some(render::Action::Settings)) {
            if let Some(settings) = &mut self.settings {
                settings.open();
            }
            ui.ctx().request_repaint();
        } else if matches!(action, Some(render::Action::Setup)) && self.snapshot.is_some() {
            self.start(session);
            ui.ctx().request_repaint();
        }
    }
}

fn blocked_dialog(ui: &mut egui::Ui, message: model::Blocked, focus: bool) -> bool {
    let modal = egui::Modal::new(egui::Id::unique("setup-entry-blocked"))
        .backdrop_color(egui::Color32::from_rgba_unmultiplied(8, 10, 14, 158))
        .frame(
            egui::Frame::NONE
                .corner_radius(8)
                .fill(egui::Color32::from_rgb(0x1c, 0x21, 0x2b))
                .inner_margin(24),
        )
        .show(ui.ctx(), |ui| {
            ui.set_width(392.0);
            let font = |size, family| egui::FontId::new(size, family);
            ui.label(
                egui::RichText::new(message.heading.replace('|', ""))
                    .font(font(16.0, fonts::bold_family())),
            );
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(message.detail.replace('|', ""))
                    .font(font(14.0, egui::FontFamily::Proportional))
                    .color(egui::Color32::from_rgb(0xa2, 0xab, 0xba)),
            );
            ui.add_space(24.0);
            let (row, _) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::hover());
            let rect = egui::Rect::from_min_size(
                row.right_top() - egui::vec2(88.0, 0.0),
                egui::vec2(88.0, 34.0),
            );
            if focus {
                ui.memory_mut(|memory| memory.request_focus(ui.scope_id().with("閉じる")));
            }
            render::pill(ui, rect, "閉じる", true, true)
        });
    modal.inner
        || modal.is_top_modal
            && !modal.any_popup_open
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
}
