use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui;
use openut::autostart::{AutostartSettings, DesktopLaunch};
use openut::watcher::WatchSession;
use openut_core::display::DisplayModel;

use super::view;

mod console;
pub(super) mod fonts;
#[cfg(feature = "unverified-commands")]
mod pairing;
#[cfg(feature = "unverified-commands")]
mod power;
pub(super) mod render;
#[cfg(feature = "unverified-commands")]
mod settings;
#[cfg(feature = "unverified-commands")]
mod setup;
pub(super) mod shell;
#[cfg(feature = "unverified-commands")]
mod windows_motion;

#[cfg(feature = "unverified-commands")]
pub(super) use pairing::run as run_pairing;
#[cfg(feature = "unverified-commands")]
pub(super) use power::run as run_power;
#[cfg(feature = "unverified-commands")]
pub(super) use setup::run as run_setup;

pub(super) fn run(launch: DesktopLaunch) -> Result<(), String> {
    console::detach();
    let session = Rc::new(WatchSession::spawn()?);
    let window_session = Rc::clone(&session);
    let display = Rc::new(RefCell::new(Display::new(launch)));
    let window_display = Rc::clone(&display);
    let mut autostart = AutostartSettings::start(launch);
    let mut settings_open = false;
    let mut settings = view::settings::SettingsState::default();
    let trial = cfg!(feature = "unverified-commands");
    let settings_rows = view::settings::general_rows(trial, false, false);
    let version = view::settings::version_text(openut::VERSION, trial);
    let mut previous_openings = 0;
    let mut operation_error = None;

    shell::run(
        "OpenUT",
        egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 640.0])
            .with_min_inner_size([1000.0, 600.0]),
        move |ui, openings| {
            // Hidden windows are not drawn. Clear before the first frame after reopening.
            if previous_openings != openings {
                settings.hidden();
                previous_openings = openings;
            }
            if settings_open {
                let current_notify = window_session.notify();
                let mut selected_notify = current_notify;
                let mut selected_autostart = autostart.enabled();
                settings_open = !render::settings(
                    ui,
                    &mut settings,
                    &mut selected_notify,
                    &mut selected_autostart,
                    &version,
                    settings_rows,
                    None,
                )
                .closed;
                use view::settings::SettingRow;
                for row in [
                    SettingRow::SteamVrNotification,
                    SettingRow::DesktopNotification,
                ] {
                    let mut requested = window_session.notify();
                    match row {
                        SettingRow::SteamVrNotification => {
                            requested.steamvr = selected_notify.steamvr
                        }
                        SettingRow::DesktopNotification => {
                            requested.desktop = selected_notify.desktop
                        }
                        SettingRow::Startup | SettingRow::PowerFrequency => continue,
                    }
                    if requested != window_session.notify() {
                        settings.save_result(row, window_session.set_notify(requested));
                        ui.ctx().request_repaint();
                    }
                }
                if autostart.enabled() != selected_autostart {
                    autostart.set(selected_autostart);
                    let result = autostart
                        .error()
                        .map_or(Ok(()), |error| Err(error.to_owned()));
                    settings.save_result(SettingRow::Startup, result);
                    ui.ctx().request_repaint();
                }
                if !settings_open {
                    settings.closed();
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
                    #[cfg(feature = "unverified-commands")]
                    false,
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
                    autostart.refresh();
                    settings_open = true;
                    ui.ctx().request_repaint();
                }
                #[cfg(feature = "unverified-commands")]
                Some(render::Action::Pairing(_)) => {}
                #[cfg(feature = "unverified-commands")]
                Some(render::Action::Setup) => {}
                #[cfg(feature = "unverified-commands")]
                Some(render::Action::Power(_)) => {}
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
    launch: DesktopLaunch,
    model: DisplayModel,
    first_display: bool,
    error: Option<String>,
}

impl Display {
    fn new(launch: DesktopLaunch) -> Self {
        Self {
            launch,
            model: view::waiting(),
            first_display: true,
            error: None,
        }
    }

    fn refresh(
        &mut self,
        model: Option<DisplayModel>,
        error: Option<String>,
        tracking_wait_s: u64,
    ) -> Option<shell::Refresh> {
        let mut first_missing_folder = false;
        let mut changed = false;
        if let Some(model) = model {
            if self.first_display {
                self.first_display = false;
                first_missing_folder = model.pick_folder;
            }
            if model != self.model {
                self.model = model;
                changed = true;
            }
        }
        let new_error = error.is_some() && error != self.error;
        if error != self.error {
            self.error = error;
            changed = true;
        }
        let open_window = self.launch.opens_on_status(first_missing_folder, new_error);
        if !(changed || open_window) {
            return None;
        }
        let mut tray = view::tray(&self.model, tracking_wait_s);
        if self.launch == DesktopLaunch::Autostart && self.model.pick_folder {
            tray.tooltip = "待機中：VIVE Hubのログが見つかりません".to_owned();
        }
        Some(shell::Refresh {
            overall: tray.overall,
            tooltip: tray.tooltip,
            open_window,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{DesktopLaunch, Display, view};

    #[test]
    fn first_missing_folder_opens_the_window_once_and_terminal_errors_open_it() {
        let mut state = Display::new(DesktopLaunch::Manual);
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

    #[test]
    fn autostart_stays_in_the_tray_with_a_missing_folder_or_watcher_error() {
        let mut state = Display::new(DesktopLaunch::Autostart);
        let mut missing_folder = view::waiting();
        missing_folder.pick_folder = true;
        let refresh = state.refresh(Some(missing_folder), None, 60).unwrap();
        assert!(!refresh.open_window);
        assert!(refresh.tooltip.contains("ログが見つかりません"));
        assert!(
            !state
                .refresh(None, Some("テストのエラー".to_owned()), 60)
                .unwrap()
                .open_window
        );
    }
}
