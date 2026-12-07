use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui;
use openut::autostart::{AutostartSettings, DesktopLaunch};
use openut::watcher::WatchSession;
use openut_core::display::DisplayModel;

use super::view;

mod console;
#[cfg(test)]
mod copy_screenshots;
pub(super) mod fonts;
pub(super) mod frame;

mod pairing;
pub(super) mod render;

mod release;
mod settings;

mod setup;
#[cfg(test)]
mod setup_loss_tests;
pub(super) mod shell;

mod trial;

mod windows_motion;

pub(super) use trial::run as run_integrated;

pub(super) fn attach_parent_console() {
    console::attach_parent();
}

pub(super) fn run(launch: DesktopLaunch) -> openut::early_error::DesktopOutcome {
    let mut state = openut::early_error::DesktopState::default();
    let result = run_inner(launch, &mut state);
    openut::early_error::DesktopOutcome { result, state }
}

fn run_inner(
    launch: DesktopLaunch,
    state: &mut openut::early_error::DesktopState,
) -> Result<i32, String> {
    let session = Rc::new(WatchSession::spawn()?);
    let window_session = Rc::clone(&session);
    let display = Rc::new(RefCell::new(Display::new(launch)));
    let window_display = Rc::clone(&display);
    let mut autostart = AutostartSettings::start(launch);
    let mut settings_open = false;
    let config = openut::paths::AppPaths::resolve(None, None).config;
    let preferences = openut::config::ReleaseSettings::read(config.as_deref());
    let release_state = crate::ui::release::ReleaseState::new(
        false,
        openut::build_info::current().kind == openut::build_info::BuildKind::Development,
        preferences,
    );
    let release = Rc::new(RefCell::new(release::ReleaseDesktop::new(
        config,
        false,
        &release_state,
    )));
    let settings = Rc::new(RefCell::new(view::settings::SettingsState {
        release: release_state,
        ..Default::default()
    }));
    let window_settings = Rc::clone(&settings);
    let window_release = Rc::clone(&release);
    let refresh_settings = Rc::clone(&settings);
    let refresh_release = Rc::clone(&release);
    let trial = true;
    let settings_rows = view::settings::general_rows(trial, false, false);
    let version = view::settings::version_text(openut::build_info::current());
    let mut previous_openings = 0;
    let mut operation_error = None;

    let outcome = shell::run_report(
        "OpenUT",
        egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 640.0])
            .with_min_inner_size([1000.0, 600.0]),
        move |ui, openings| {
            let mut settings = window_settings.borrow_mut();
            let mut release = window_release.borrow_mut();
            frame::release_banner(ui.ctx(), settings.release.banner(), false);
            if frame::take_release_open(ui.ctx()) {
                settings_open = true;
                settings.change_page(view::settings::SettingsPage::Version);
            }
            ui.ctx().data_mut(|data| {
                data.insert_temp(
                    egui::Id::unique("release-cards"),
                    Vec::<crate::ui::release::Card>::new(),
                )
            });
            // Hidden windows are not drawn. Clear before the first frame after reopening.
            if previous_openings != openings {
                settings.hidden();
                previous_openings = openings;
            }
            if settings_open {
                let current_notify = window_session.notify();
                let mut selected_notify = current_notify;
                let mut selected_autostart = autostart.enabled();
                let response = render::settings(
                    ui,
                    &mut settings,
                    &mut selected_notify,
                    &mut selected_autostart,
                    &version,
                    settings_rows,
                    None,
                );
                settings_open = !response.closed;
                if let Some(action) = response.action {
                    release.action(action, &mut settings);
                    ui.ctx().request_repaint();
                }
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
                        SettingRow::Startup
                        | SettingRow::PowerFrequency
                        | SettingRow::UpdateCheck
                        | SettingRow::RecordNextStart
                        | SettingRow::UnconfirmedCommands => continue,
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
                    None,
                    false,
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

                Some(render::Action::Pairing(_)) => {}

                Some(render::Action::Setup) => {}

                Some(render::Action::Power(_)) => {}
                None => {}
            }
        },
        Some(Box::new(move || {
            let mut settings = refresh_settings.borrow_mut();
            let changed = refresh_release.borrow_mut().poll(&mut settings.release);
            let mut display = display.borrow_mut();
            let refreshed = display.refresh(
                session.display(),
                session.error(),
                session.tracking_wait_s(),
            );
            if changed {
                refreshed.or_else(|| {
                    let tray = view::tray(&display.model, session.tracking_wait_s());
                    Some(shell::Refresh {
                        overall: tray.overall,
                        tooltip: tray.tooltip,
                        open_window: false,
                    })
                })
            } else {
                refreshed
            }
        })),
    );
    *state = outcome.state;
    outcome.result.map(|_| 0)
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

mod exit;
