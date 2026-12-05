//! Settings shared by the existing tracking windows; no watcher worker is started.

use std::path::{Path, PathBuf};

use eframe::egui;
use openut::autostart::{AutostartSettings, DesktopLaunch};
use openut::config::{NotifyConfig, WatchConfig};
use openut::paths::AppPaths;
use openut::run::frequency::{FrequencySettings, FrequencySnapshot};

use super::render;
use crate::ui::view::settings::{self, FrequencyView, SettingRow, SettingsState};

pub(super) struct SettingsWindow {
    open: bool,
    state: SettingsState,
    config: Option<PathBuf>,
    notify: NotifyConfig,
    autostart: AutostartSettings,
    frequency: FrequencySettings,
    snapshot: FrequencySnapshot,
    previous_openings: Option<u32>,
    version: String,
}

impl SettingsWindow {
    pub(super) fn new(config: Option<&Path>, frequency: FrequencySettings) -> Self {
        let config = AppPaths::resolve(config, None).config;
        let (watch, _) = WatchConfig::read(config.as_deref());
        let snapshot = frequency.snapshot();
        Self {
            open: false,
            state: SettingsState::default(),
            config,
            notify: watch.notify,
            autostart: AutostartSettings::start(DesktopLaunch::Manual),
            frequency,
            snapshot,
            previous_openings: None,
            version: settings::version_text(openut::VERSION, cfg!(feature = "unverified-commands")),
        }
    }

    pub(super) fn observe_openings(&mut self, openings: u32) {
        if self.previous_openings != Some(openings) {
            self.state.hidden();
            self.previous_openings = Some(openings);
        }
    }

    pub(super) fn poll_changed(&mut self) -> bool {
        let next = self.frequency.snapshot();
        let changed = self.snapshot != next;
        self.snapshot = next;
        changed
    }

    pub(super) fn open(&mut self) {
        self.autostart.refresh();
        self.notify = WatchConfig::read(self.config.as_deref()).0.notify;
        self.poll_changed();
        self.open = true;
    }

    pub(super) fn close(&mut self) {
        self.open = false;
        self.state.closed();
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    /// Returns true when this frame belongs to the settings, including its closing frame.
    pub(super) fn draw_if_open(&mut self, ui: &mut egui::Ui) -> bool {
        if !self.open {
            return false;
        }
        self.poll_changed();
        let mut selected_notify = self.notify;
        let mut selected_autostart = self.autostart.enabled();
        let response = render::settings(
            ui,
            &mut self.state,
            &mut selected_notify,
            &mut selected_autostart,
            &self.version,
            settings::general_rows(cfg!(feature = "unverified-commands"), true, true),
            Some(FrequencyView {
                hz: self.snapshot.rate.fps(),
                pending: self.snapshot.pending,
            }),
        );
        for (row, previous, selected) in [
            (
                SettingRow::SteamVrNotification,
                self.notify.steamvr,
                selected_notify.steamvr,
            ),
            (
                SettingRow::DesktopNotification,
                self.notify.desktop,
                selected_notify.desktop,
            ),
        ] {
            if previous != selected {
                let result = persist_notify(self.config.as_deref(), row, selected);
                let saved = result.as_ref().ok().copied();
                self.state.save_result(row, result.map(|_| ()));
                if let Some(saved) = saved {
                    self.notify = saved;
                }
                ui.ctx().request_repaint();
            }
        }
        if selected_autostart != self.autostart.enabled() {
            self.autostart.set(selected_autostart);
            self.state.save_result(
                SettingRow::Startup,
                self.autostart
                    .error()
                    .map_or(Ok(()), |error| Err(error.to_owned())),
            );
            ui.ctx().request_repaint();
        }
        if let Some(hz) = response.frequency {
            self.state
                .save_result(SettingRow::PowerFrequency, self.frequency.select(hz));
            self.poll_changed();
            ui.ctx().request_repaint();
        }
        if response.closed {
            self.close();
            ui.ctx().request_repaint();
        }
        true
    }
}

fn persist_notify(
    config: Option<&Path>,
    row: SettingRow,
    enabled: bool,
) -> Result<NotifyConfig, String> {
    let save = || {
        let config = config.ok_or(std::io::ErrorKind::NotFound)?;
        // Read the current file so choosing a notification does not replace its latest log folder.
        let (watch, _) = WatchConfig::read(Some(config));
        let mut notify = watch.notify;
        match row {
            SettingRow::SteamVrNotification => notify.steamvr = enabled,
            SettingRow::DesktopNotification => notify.desktop = enabled,
            SettingRow::Startup | SettingRow::PowerFrequency => {
                return Err(std::io::ErrorKind::InvalidInput.into());
            }
        }
        WatchConfig::save_selections(config, watch.log_dir.as_deref(), notify)?;
        Ok(notify)
    };
    save().map_err(|error: std::io::Error| {
        openut::watcher::log_ui_failure("通知の設定の保存", error.kind());
        "設定を保存できませんでした".to_owned()
    })
}
