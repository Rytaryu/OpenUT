use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui;
use openut::watcher::WatchSession;
use openut_core::display::DisplayModel;

use super::view;

mod console;
pub(super) mod fonts;
#[cfg(feature = "unverified-commands")]
mod pairing;
mod render;
pub(super) mod shell;
#[cfg(feature = "unverified-commands")]
mod windows_motion;

#[cfg(feature = "unverified-commands")]
pub(super) use pairing::run as run_pairing;

pub(super) fn run() -> Result<(), String> {
    console::detach();
    let session = Rc::new(WatchSession::spawn()?);
    let window_session = Rc::clone(&session);
    let display = Rc::new(RefCell::new(Display::default()));
    let window_display = Rc::clone(&display);
    let mut settings_open = false;
    let mut settings_page = render::SettingsPage::General;
    let mut operation_error = None;

    shell::run(
        "OpenUT",
        egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 640.0])
            .with_min_inner_size([1000.0, 600.0]),
        move |ui, _| {
            if settings_open {
                let current = window_display.borrow();
                let current_notify = window_session.notify();
                let mut selected = current_notify;
                settings_open = !render::settings(
                    ui,
                    &mut settings_page,
                    &mut selected,
                    operation_error.as_deref().or(current.error.as_deref()),
                );
                if current_notify != selected {
                    operation_error = window_session.set_notify(selected).err();
                    ui.ctx().request_repaint();
                }
                if !settings_open {
                    ui.ctx().request_repaint();
                }
                return;
            }
            let clicked = {
                let current = window_display.borrow();
                let view = view::window(&current.model, window_session.tracking_wait_s());
                render::draw(
                    ui,
                    &view,
                    current.error.as_deref(),
                    operation_error.as_deref(),
                    #[cfg(feature = "unverified-commands")]
                    None,
                )
            };
            match clicked {
                Some(render::Action::Folder) => {
                    if let Some(folder) = rfd::FileDialog::new()
                        .set_title("VIVE Hubのログのフォルダーを選ぶ")
                        .pick_folder()
                    {
                        operation_error = window_session.set_log_dir(folder).err();
                        ui.ctx().request_repaint();
                    }
                }
                Some(render::Action::Settings) => {
                    settings_open = true;
                    ui.ctx().request_repaint();
                }
                #[cfg(feature = "unverified-commands")]
                Some(render::Action::Pairing(_)) => {}
                None => {}
            }
        },
        Some(Box::new(move || {
            display.borrow_mut().refresh(
                session.display(),
                session.error(),
                session.tracking_wait_s(),
            )
        })),
    )
}

struct Display {
    model: DisplayModel,
    first_display: bool,
    error: Option<String>,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            model: view::waiting(),
            first_display: true,
            error: None,
        }
    }
}

impl Display {
    fn refresh(
        &mut self,
        model: Option<DisplayModel>,
        error: Option<String>,
        tracking_wait_s: u64,
    ) -> Option<shell::Refresh> {
        let mut open_window = false;
        let mut changed = false;
        if let Some(model) = model {
            if self.first_display {
                self.first_display = false;
                open_window = model.pick_folder;
            }
            if model != self.model {
                self.model = model;
                changed = true;
            }
        }
        if error != self.error {
            open_window |= error.is_some();
            self.error = error;
            changed = true;
        }
        if !(changed || open_window) {
            return None;
        }
        let tray = view::tray(&self.model, tracking_wait_s);
        Some(shell::Refresh {
            overall: tray.overall,
            tooltip: tray.tooltip,
            open_window,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Display, view};

    #[test]
    fn first_missing_folder_opens_the_window_once_and_terminal_errors_open_it() {
        let mut state = Display::default();
        let mut missing_folder = view::waiting();
        missing_folder.pick_folder = true;
        assert!(state.refresh(None, None, 60).is_none());
        assert!(
            state
                .refresh(Some(missing_folder.clone()), None, 60)
                .unwrap()
                .open_window
        );
        assert!(
            state
                .refresh(Some(missing_folder.clone()), None, 60)
                .is_none()
        );
        assert!(
            !state
                .refresh(Some(view::waiting()), None, 60)
                .unwrap()
                .open_window
        );
        assert!(
            !state
                .refresh(Some(missing_folder), None, 60)
                .unwrap()
                .open_window
        );
        assert!(
            state
                .refresh(None, Some("テストのエラー".to_owned()), 60)
                .unwrap()
                .open_window
        );
    }
}
