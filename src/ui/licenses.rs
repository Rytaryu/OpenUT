use std::io;
use std::path::{Path, PathBuf};

use openut::language::Language;
use openut::text::settings;

/// Why the folder of the licenses did not open.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OpenError {
    Missing,
    NotOpened,
}

impl OpenError {
    pub(crate) const fn text(self, language: Language) -> &'static str {
        match self {
            Self::Missing => settings::licenses_missing(language),
            Self::NotOpened => settings::licenses_not_opened(language),
        }
    }
}

#[cfg(windows)]
pub(super) fn open() -> Result<(), OpenError> {
    use openut::watcher::log_ui_failure;

    open_with(
        std::env::current_exe().inspect_err(|error| {
            log_ui_failure("ライセンスの場所の取得", error.kind());
        }),
        |dir| {
            std::fs::metadata(dir)
                .map(|metadata| {
                    if !metadata.is_dir() {
                        log_ui_failure("ライセンスフォルダーの確認", io::ErrorKind::NotADirectory);
                    }
                    metadata.is_dir()
                })
                .inspect_err(|error| {
                    log_ui_failure("ライセンスフォルダーの確認", error.kind());
                })
        },
        |dir| {
            launch_explorer(dir).inspect_err(|error| {
                log_ui_failure("ライセンスフォルダーを開く操作", error.kind());
            })
        },
    )
}

fn open_with(
    executable: io::Result<PathBuf>,
    is_directory: impl FnOnce(&Path) -> io::Result<bool>,
    launch: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<(), OpenError> {
    let executable = executable.map_err(|_| OpenError::NotOpened)?;
    let directory = executable
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or(OpenError::NotOpened)?
        .join("licenses");
    match is_directory(&directory) {
        Ok(true) => launch(&directory).map_err(|_| OpenError::NotOpened),
        Ok(false) => Err(OpenError::Missing),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(OpenError::Missing),
        Err(_) => Err(OpenError::NotOpened),
    }
}

#[cfg(windows)]
fn launch_explorer(directory: &Path) -> io::Result<()> {
    // Use the installed Explorer, without searching the application's directory or PATH.
    let windows = ["SystemRoot", "WINDIR"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .find(|root| root.is_absolute())
        .ok_or(io::ErrorKind::NotFound)?;
    std::process::Command::new(windows.join("explorer.exe"))
        .arg(directory)
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::super::view::settings::{SettingRow, SettingsPage, SettingsState};
    use super::*;

    fn executable() -> PathBuf {
        Path::new("packaged app").join("openut.exe")
    }

    #[test]
    fn opens_only_the_directory_next_to_the_executable() {
        let directory = Path::new("packaged app").join("licenses");
        let mut opened = None;
        let result = open_with(
            Ok(executable()),
            |path| {
                assert_eq!(path, directory);
                Ok(true)
            },
            |path| {
                opened = Some(path.to_owned());
                Ok(())
            },
        );
        assert_eq!(result, Ok(()));
        assert_eq!(opened, Some(directory));
    }

    #[test]
    fn missing_folder_or_regular_file_shows_inline_message_without_launching() {
        for response in [Err(io::ErrorKind::NotFound.into()), Ok(false)] {
            assert_eq!(
                open_with(
                    Ok(executable()),
                    |_| response,
                    |_| panic!("unexpected launch")
                ),
                Err(OpenError::Missing),
            );
        }
        assert_eq!(
            OpenError::Missing.text(Language::Ja),
            "ライセンスのファイルが見つかりません"
        );
    }

    #[test]
    fn unavailable_location_or_process_shows_inline_error() {
        assert_eq!(
            open_with(
                Err(io::ErrorKind::PermissionDenied.into()),
                |_| panic!("unexpected directory check"),
                |_| panic!("unexpected launch"),
            ),
            Err(OpenError::NotOpened),
        );
        assert_eq!(
            open_with(
                Ok(executable()),
                |_| Err(io::ErrorKind::PermissionDenied.into()),
                |_| panic!("unexpected launch"),
            ),
            Err(OpenError::NotOpened),
        );
        assert_eq!(
            open_with(
                Ok(executable()),
                |_| Ok(true),
                |_| Err(io::ErrorKind::PermissionDenied.into())
            ),
            Err(OpenError::NotOpened),
        );
        assert_eq!(
            OpenError::NotOpened.text(Language::Ja),
            "ライセンスのフォルダーを開けませんでした"
        );
    }

    #[test]
    fn folder_and_launch_results_follow_the_settings_error_lifecycle() {
        let launches = Cell::new(0);
        let attempt = |folder: io::Result<bool>, launch_result: io::Result<()>| {
            open_with(
                Ok(executable()),
                |_| folder,
                |_| {
                    launches.set(launches.get() + 1);
                    launch_result
                },
            )
        };
        let mut state = SettingsState::default();
        state.change_page(SettingsPage::Version);
        state.save_result(SettingRow::Startup, false);

        state.license_result(attempt(Err(io::ErrorKind::NotFound.into()), Ok(())));
        assert_eq!(state.license_error, Some(OpenError::Missing));
        assert_eq!(launches.get(), 0);

        state.license_result(attempt(
            Ok(true),
            Err(io::ErrorKind::PermissionDenied.into()),
        ));
        assert_eq!(state.license_error, Some(OpenError::NotOpened));
        assert_eq!(launches.get(), 1);

        state.license_result(attempt(Ok(true), Ok(())));
        assert_eq!(state.license_error, None);
        assert_eq!(state.save_error, Some(SettingRow::Startup));
        assert_eq!(launches.get(), 2);

        state.license_result(attempt(Ok(false), Ok(())));
        state.change_page(SettingsPage::General);
        assert_eq!(state.license_error, None);
        assert_eq!(state.save_error, Some(SettingRow::Startup));
        assert_eq!(launches.get(), 2);

        state.change_page(SettingsPage::Version);
        state.license_result(attempt(
            Ok(true),
            Err(io::ErrorKind::PermissionDenied.into()),
        ));
        state.closed();
        assert_eq!(state.license_error, None);
        assert_eq!(state.save_error, None);
        assert_eq!(state.page, SettingsPage::Version);

        state.save_result(SettingRow::DesktopNotification, false);
        state.license_result(attempt(Ok(false), Ok(())));
        state.hidden();
        assert_eq!(state.license_error, None);
        assert_eq!(state.save_error, None);
        assert_eq!(state.page, SettingsPage::Version);
        assert_eq!(launches.get(), 3);
    }
}
