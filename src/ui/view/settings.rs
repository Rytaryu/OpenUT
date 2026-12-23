//! Chooses settings rows and keeps operation results without performing I/O.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum SettingsPage {
    #[default]
    General,
    SteamVr,
    Report,
    Version,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SettingRow {
    Startup,
    SteamVrNotification,
    DesktopNotification,
    EstimateMode,
    PowerFrequency,
    UpdateCheck,
    UpdateBeta,
}

pub(crate) const SAVE_ERROR_TEXT: &str = "設定を保存できませんでした";
pub(crate) const FREQUENCY_PENDING_TEXT: &str = "トラッカーの電源を入れ直すと切り替わります";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FrequencyView {
    pub(crate) hz: u8,
    pub(crate) pending: bool,
}

impl FrequencyView {
    pub(crate) fn pending_notice(self) -> Option<&'static str> {
        self.pending.then_some(FREQUENCY_PENDING_TEXT)
    }
}

#[cfg(test)]
pub(crate) fn pages() -> [SettingsPage; 2] {
    [SettingsPage::General, SettingsPage::Version]
}

pub(crate) fn pages_for(integrated: bool) -> &'static [SettingsPage] {
    if integrated {
        &[
            SettingsPage::General,
            SettingsPage::SteamVr,
            SettingsPage::Report,
            SettingsPage::Version,
        ]
    } else {
        &[SettingsPage::General, SettingsPage::Version]
    }
}

/// The caller supplies whether TC-07 is permitted in the current build and session.
pub(crate) fn general_rows(
    integrated: bool,
    tracking: bool,
    tc07_allowed: bool,
) -> &'static [SettingRow] {
    if !integrated {
        &[
            SettingRow::Startup,
            SettingRow::SteamVrNotification,
            SettingRow::DesktopNotification,
        ]
    } else if tracking && tc07_allowed {
        &[
            SettingRow::Startup,
            SettingRow::SteamVrNotification,
            SettingRow::DesktopNotification,
            SettingRow::EstimateMode,
            SettingRow::PowerFrequency,
        ]
    } else {
        &[
            SettingRow::Startup,
            SettingRow::SteamVrNotification,
            SettingRow::DesktopNotification,
            SettingRow::EstimateMode,
        ]
    }
}

pub(crate) fn version_text(info: openut::build_info::BuildInfo<'_>) -> String {
    info.settings_text()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SettingsState {
    pub(crate) page: SettingsPage,
    pub(crate) estimate_mode: openut::config::EstimateMode,
    pub(crate) save_error: Option<SettingRow>,
    pub(crate) license_error: Option<&'static str>,
    pub(crate) release: crate::ui::release::ReleaseState,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self {
            page: SettingsPage::default(),
            estimate_mode: openut::config::EstimateSettings::default().mode,
            save_error: None,
            license_error: None,
            release: crate::ui::release::ReleaseState::default(),
        }
    }
}

impl SettingsState {
    /// The persistence boundary has already restored the saved value on failure.
    pub(crate) fn save_result(&mut self, row: SettingRow, result: Result<(), String>) {
        self.save_error = result.err().map(|_| row);
    }

    pub(crate) fn license_result(&mut self, result: Result<(), &'static str>) {
        self.license_error = result.err();
    }

    pub(crate) fn change_page(&mut self, page: SettingsPage) {
        if self.page != page {
            self.license_error = None;
            self.release.clear_feedback();
        }
        self.page = page;
    }

    pub(crate) fn closed(&mut self) {
        self.save_error = None;
        self.license_error = None;
        self.release.clear_feedback();
    }

    pub(crate) fn hidden(&mut self) {
        self.closed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MISSING_LICENSE: &str = "ライセンスのファイルが見つかりません";
    const LICENSE_OPEN_FAILED: &str = "ライセンスのフォルダーを開けませんでした";

    #[test]
    fn frequency_row_requires_tracking_and_permission_in_each_build() {
        assert_eq!(
            pages_for(true),
            &[
                SettingsPage::General,
                SettingsPage::SteamVr,
                SettingsPage::Report,
                SettingsPage::Version
            ]
        );
        assert_eq!(pages_for(false), &pages());
        assert_eq!(pages(), [SettingsPage::General, SettingsPage::Version]);
        for trial in [false, true] {
            for tracking in [false, true] {
                for tc07_allowed in [false, true] {
                    let expected = if trial && tracking && tc07_allowed {
                        &[
                            SettingRow::Startup,
                            SettingRow::SteamVrNotification,
                            SettingRow::DesktopNotification,
                            SettingRow::EstimateMode,
                            SettingRow::PowerFrequency,
                        ][..]
                    } else if trial {
                        &[
                            SettingRow::Startup,
                            SettingRow::SteamVrNotification,
                            SettingRow::DesktopNotification,
                            SettingRow::EstimateMode,
                        ][..]
                    } else {
                        &[
                            SettingRow::Startup,
                            SettingRow::SteamVrNotification,
                            SettingRow::DesktopNotification,
                        ][..]
                    };
                    assert_eq!(
                        general_rows(trial, tracking, tc07_allowed),
                        expected,
                        "trial={trial}, tracking={tracking}, tc07_allowed={tc07_allowed}"
                    );
                }
            }
        }
    }

    #[test]
    fn estimate_feedback_preserves_the_effective_mode_until_a_successful_selection() {
        use openut::config::EstimateMode;
        let mut state = SettingsState::default();
        assert_eq!(state.estimate_mode, EstimateMode::Estimate);
        for mode in [EstimateMode::Estimate, EstimateMode::Hold] {
            state.estimate_mode = mode;
            state.save_result(SettingRow::EstimateMode, Err("denied write".to_owned()));
            assert_eq!(state.estimate_mode, mode);
            assert_eq!(state.save_error, Some(SettingRow::EstimateMode));
            state.change_page(SettingsPage::Version);
            assert_eq!(state.estimate_mode, mode);
            assert_eq!(state.save_error, Some(SettingRow::EstimateMode));
            state.save_result(SettingRow::PowerFrequency, Ok(()));
            assert_eq!(state.save_error, None);
        }
    }

    #[test]
    fn release_preference_save_failures_follow_the_same_rollback_feedback_contract() {
        for row in [SettingRow::UpdateCheck, SettingRow::UpdateBeta] {
            let mut state = SettingsState::default();
            state.save_result(row, Err("fake denied write".to_owned()));
            assert_eq!(state.save_error, Some(row));
            state.change_page(SettingsPage::Version);
            assert_eq!(state.save_error, Some(row));
            state.closed();
            assert_eq!(state.save_error, None);
        }
    }

    #[test]
    fn pending_notice_is_independent_of_the_selected_frequency() {
        for hz in [50, 60] {
            let current = FrequencyView { hz, pending: false };
            assert_eq!(current.pending_notice(), None);
            let waiting = FrequencyView {
                pending: true,
                ..current
            };
            assert_eq!(waiting.hz, hz);
            assert_eq!(
                waiting.pending_notice(),
                Some("トラッカーの電源を入れ直すと切り替わります")
            );
        }
    }

    #[test]
    fn version_shows_only_the_unmodified_package_value_for_every_build_kind() {
        use openut::build_info::{BuildInfo, BuildKind};
        for kind in [BuildKind::Development, BuildKind::Release] {
            let info = BuildInfo {
                version: "0.1.0-beta.1",
                commit: "1234567",
                kind,
            };
            assert_eq!(version_text(info), "0.1.0-beta.1");
        }
    }

    #[test]
    fn every_save_result_replaces_the_previous_result_even_on_another_row() {
        let rows = general_rows(true, true, true);
        for &previous in rows {
            for &next in rows {
                let mut state = SettingsState::default();
                state.save_result(previous, Err("first write failed".to_owned()));
                assert_eq!(state.save_error, Some(previous));
                state.save_result(next, Err("next write failed".to_owned()));
                assert_eq!(state.save_error, Some(next));
                state.save_result(previous, Ok(()));
                assert_eq!(state.save_error, None);
            }
        }
        assert_eq!(SAVE_ERROR_TEXT, "設定を保存できませんでした");
    }

    #[test]
    fn changing_page_keeps_the_save_error_and_clears_only_the_license_error() {
        let mut state = SettingsState::default();
        state.change_page(SettingsPage::Version);
        state.save_result(SettingRow::Startup, Err("registry denied".to_owned()));
        state.license_result(Err(MISSING_LICENSE));
        state.change_page(SettingsPage::Version);
        assert_eq!(state.license_error, Some(MISSING_LICENSE));
        state.change_page(SettingsPage::General);
        assert_eq!(state.page, SettingsPage::General);
        assert_eq!(state.save_error, Some(SettingRow::Startup));
        assert_eq!(state.license_error, None);
        state.change_page(SettingsPage::Version);
        assert_eq!(state.save_error, Some(SettingRow::Startup));
    }

    #[test]
    fn each_license_attempt_replaces_the_result_without_changing_the_save_error() {
        let mut state = SettingsState::default();
        state.save_result(
            SettingRow::DesktopNotification,
            Err("settings denied".to_owned()),
        );
        for result in [
            Err(MISSING_LICENSE),
            Err(LICENSE_OPEN_FAILED),
            Err(MISSING_LICENSE),
            Ok(()),
        ] {
            state.license_result(result);
            assert_eq!(state.license_error, result.err());
            assert_eq!(state.save_error, Some(SettingRow::DesktopNotification));
        }
    }

    #[test]
    fn closing_settings_clears_both_errors_and_preserves_the_page() {
        let mut state = SettingsState::default();
        state.change_page(SettingsPage::Version);
        state.save_result(SettingRow::Startup, Err("write failed".to_owned()));
        state.license_result(Err(MISSING_LICENSE));
        state.closed();
        assert_eq!(state.page, SettingsPage::Version);
        assert_eq!(state.save_error, None);
        assert_eq!(state.license_error, None);
        state.closed();
        assert_eq!(state.page, SettingsPage::Version);
    }

    #[test]
    fn hiding_the_main_window_clears_both_errors_and_preserves_the_page() {
        let mut state = SettingsState::default();
        state.change_page(SettingsPage::Version);
        state.save_result(
            SettingRow::SteamVrNotification,
            Err("write failed".to_owned()),
        );
        state.license_result(Err(LICENSE_OPEN_FAILED));
        state.hidden();
        assert_eq!(state.page, SettingsPage::Version);
        assert_eq!(state.save_error, None);
        assert_eq!(state.license_error, None);
    }
}
