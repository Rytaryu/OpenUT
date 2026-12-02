//! Desktop shell for explicit W14 power-off actions; closing never powers a tracker off.

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui;
use openut::run::RunOptions;
use openut::run::power_io::{PowerSnapshot, PowerUiSession};
use openut_core::display::DisplayModel;
use openut_runtime::power::PowerBlock;

use super::settings::SettingsWindow;
use super::{render, shell};
use crate::ui::view;

const TRACKING_WAIT_S: u64 = 60;

pub(in crate::ui) fn run(options: RunOptions) -> Result<(), String> {
    let config_path = options.config_path.clone();
    let session = Rc::new(PowerUiSession::spawn(options)?);
    let settings = SettingsWindow::new(config_path.as_deref(), session.frequency());
    let drawing = Rc::clone(&session);
    let refreshing = Rc::clone(&session);
    let finished = Rc::clone(&session);
    let window = Rc::new(RefCell::new(Window::new(settings)));
    let refresh_window = Rc::clone(&window);
    let result = shell::run_until(
        "OpenUT",
        egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 640.0])
            .with_min_inner_size([1000.0, 600.0]),
        move |ui, openings| window.borrow_mut().draw(ui, openings, &drawing),
        Some(Box::new(move || {
            refresh_window.borrow_mut().refresh(&refreshing)
        })),
        Some(Box::new(move || finished.finished())),
    );
    let session =
        Rc::try_unwrap(session).map_err(|_| "電源操作の処理を終了できませんでした。".to_owned())?;
    let outcome = session.finish(matches!(result, Ok(shell::End::UserQuit)));
    result.map(|_| ()).and(outcome)
}

struct Window {
    snapshot: Option<PowerSnapshot>,
    waiting: DisplayModel,
    first_refresh: bool,
    reason: Option<PowerBlock>,
    focus_reason: bool,
    error: Option<String>,
    settings: SettingsWindow,
}

impl Window {
    fn new(settings: SettingsWindow) -> Self {
        Self {
            snapshot: None,
            waiting: view::waiting(),
            first_refresh: true,
            reason: None,
            focus_reason: false,
            error: None,
            settings,
        }
    }

    fn observe(&mut self, session: &PowerUiSession) -> bool {
        let next = session.snapshot();
        let mut changed = match (&self.snapshot, &next) {
            (Some(previous), Some(next)) => {
                previous.display != next.display
                    || previous.power != next.power
                    || previous.row_actions != next.row_actions
            }
            (None, None) => false,
            _ => true,
        };
        self.snapshot = next;
        // Consume actual runtime results rather than interpreting a stale blocked snapshot.
        while let Some(reason) = session.take_blocked() {
            self.reason = Some(reason);
            self.focus_reason = true;
            changed = true;
        }
        changed
    }

    fn refresh(&mut self, session: &PowerUiSession) -> Option<shell::Refresh> {
        let changed = self.observe(session);
        let settings_changed = self.settings.poll_changed();
        let open_window = std::mem::take(&mut self.first_refresh);
        (open_window || changed || settings_changed).then(|| {
            let tray = view::tray(self.display(), TRACKING_WAIT_S);
            shell::Refresh {
                overall: tray.overall,
                tooltip: tray.tooltip,
                open_window,
            }
        })
    }

    fn display(&self) -> &DisplayModel {
        self.snapshot
            .as_ref()
            .map_or(&self.waiting, |snapshot| &snapshot.display)
    }

    fn draw(&mut self, ui: &mut egui::Ui, openings: u32, session: &PowerUiSession) {
        self.observe(session);
        self.settings.observe_openings(openings);
        if self.reason.is_none() && self.settings.draw_if_open(ui) {
            return;
        }
        let view = view::window(self.display(), TRACKING_WAIT_S);
        let action = render::draw(
            ui,
            &view,
            None,
            self.error.as_deref(),
            None,
            false,
            self.snapshot
                .as_ref()
                .map(|snapshot| render::PowerControls {
                    view: &snapshot.power,
                    row_actions: &snapshot.row_actions,
                }),
        );
        if let Some(reason) = self.reason {
            if render::power::reason(ui, reason, std::mem::take(&mut self.focus_reason)) {
                self.reason = None;
                ui.ctx().request_repaint();
            }
            return;
        }
        match action {
            Some(render::Action::Power(action)) => {
                self.error = session.action(action).err();
                ui.ctx().request_repaint();
            }
            Some(render::Action::Settings) => {
                self.settings.open();
                ui.ctx().request_repaint();
            }
            _ => {}
        }
    }
}
