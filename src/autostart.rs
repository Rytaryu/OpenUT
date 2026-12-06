//! User-controlled Windows startup for the integrated application.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DesktopLaunch {
    Manual,
    Autostart,
}

impl DesktopLaunch {
    pub fn from_autostart(autostart: bool) -> Self {
        if autostart {
            Self::Autostart
        } else {
            Self::Manual
        }
    }

    pub fn opens_initial_window(self) -> bool {
        self == Self::Manual
    }

    pub fn opens_on_status(self, missing_folder: bool, watcher_error: bool) -> bool {
        self == Self::Manual && (missing_folder || watcher_error)
    }
}

#[cfg(any(windows, test))]
mod settings {
    use std::io;

    use super::DesktopLaunch;

    const COMMAND_LIMIT: usize = 260;
    const QUOTE: u16 = b'"' as u16;
    const READ_FAILED: &str = "Windowsの起動時に起動する設定を読み取れませんでした。";
    const WRITE_FAILED: &str = "Windowsの起動時に起動する設定を変更できませんでした。";

    fn command_for(executable: &[u16]) -> Option<Vec<u16>> {
        if !executable_path(executable) {
            return None;
        }
        let command: Vec<_> = [QUOTE]
            .into_iter()
            .chain(executable.iter().copied())
            .chain("\" --autostart".encode_utf16())
            .collect();
        (command.len() <= COMMAND_LIMIT).then_some(command)
    }

    fn executable_path(path: &[u16]) -> bool {
        let absolute = matches!(path, [65..=90 | 97..=122, 58, 47 | 92, _, ..])
            || matches!(path, [92, 92, _, ..]);
        absolute && !path.iter().any(|&unit| matches!(unit, 0 | QUOTE))
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct Startup {
        enabled: bool,
        repair: bool,
    }

    #[derive(Clone, Debug, Eq, PartialEq)]
    enum RunValue {
        Command(Vec<u16>),
        Other,
    }

    fn startup(
        launch: DesktopLaunch,
        updated: bool,
        registered: Option<&RunValue>,
        expected: Option<&[u16]>,
    ) -> Startup {
        let enabled = registered.is_some();
        let matches = matches!(
            (registered, expected),
            (Some(RunValue::Command(actual)), Some(expected)) if actual.as_slice() == expected
        );
        Startup {
            enabled,
            repair: enabled && (launch == DesktopLaunch::Manual || updated) && !matches,
        }
    }

    trait Registry {
        fn read_openut(&self) -> io::Result<Option<RunValue>>;
        fn write_openut(&self, command: &[u16]) -> io::Result<()>;
        fn remove_openut(&self) -> io::Result<()>;
    }

    fn owns_command_with(
        command: &[u16],
        executable: &[u16],
        compare: impl Fn(&[u16], &[u16]) -> Result<bool, crate::windows_path::CompareError>,
    ) -> Result<bool, crate::windows_path::CompareError> {
        if !executable_path(executable) || command.contains(&0) {
            return Ok(false);
        }
        let Ok(command) = String::from_utf16(command) else {
            return Ok(false);
        };
        if String::from_utf16(executable).is_err() {
            return Ok(false);
        }
        let command = command.trim_start();
        let target = if let Some(quoted) = command.strip_prefix('"') {
            let Some((target, arguments)) = quoted.split_once('"') else {
                return Ok(false);
            };
            if !arguments.is_empty() && !arguments.starts_with(char::is_whitespace) {
                return Ok(false);
            }
            target
        } else {
            command.split_whitespace().next().unwrap_or_default()
        };
        let target: Vec<_> = target.encode_utf16().collect();
        if !executable_path(&target) {
            return Ok(false);
        }
        compare(&target, executable)
    }

    fn remove_owned(registry: &impl Registry, executable: &[u16]) -> io::Result<bool> {
        remove_owned_with(registry, executable, crate::windows_path::equal)
    }

    fn remove_owned_with(
        registry: &impl Registry,
        executable: &[u16],
        compare: impl Fn(&[u16], &[u16]) -> Result<bool, crate::windows_path::CompareError>,
    ) -> io::Result<bool> {
        let owned = match registry.read_openut()? {
            Some(RunValue::Command(command)) => owns_command_with(&command, executable, compare)
                .map_err(|_| {
                    io::Error::other("Windowsの自動起動の登録先を比較できませんでした。")
                })?,
            Some(RunValue::Other) | None => false,
        };
        if owned {
            registry.remove_openut()?;
        }
        Ok(owned)
    }

    fn write_registration(registry: &impl Registry, command: Option<&[u16]>) -> io::Result<()> {
        registry.write_openut(command.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?)
    }

    struct Switch {
        enabled: bool,
        error: Option<&'static str>,
    }

    impl Switch {
        fn start(
            registry: &impl Registry,
            launch: DesktopLaunch,
            updated: bool,
            expected: Option<&[u16]>,
        ) -> (Self, Option<io::ErrorKind>) {
            let Ok(registered) = registry.read_openut() else {
                return (
                    Self {
                        enabled: false,
                        error: Some(READ_FAILED),
                    },
                    None,
                );
            };
            let plan = startup(launch, updated, registered.as_ref(), expected);
            let repair_error = plan
                .repair
                .then(|| write_registration(registry, expected))
                .and_then(Result::err)
                .map(|error| error.kind());
            (
                Self {
                    enabled: plan.enabled,
                    error: None,
                },
                repair_error,
            )
        }

        fn read(registry: &impl Registry) -> Self {
            match registry.read_openut() {
                Ok(value) => Self {
                    enabled: value.is_some(),
                    error: None,
                },
                Err(_) => Self {
                    enabled: false,
                    error: Some(READ_FAILED),
                },
            }
        }

        fn set(registry: &impl Registry, command: Option<&[u16]>, enabled: bool) -> Self {
            let result = if enabled {
                write_registration(registry, command)
            } else {
                registry.remove_openut()
            };
            let mut switch = Self::read(registry);
            if result.is_err() {
                switch.error = Some(WRITE_FAILED);
            }
            switch
        }
    }

    #[cfg(windows)]
    mod windows {
        use std::os::windows::ffi::OsStrExt;

        use windows_registry::{CURRENT_USER, HSTRING, Type};

        use super::*;

        const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
        const OPENUT: &str = "OpenUT";

        struct UserRegistry;

        pub fn remove_if_owned(executable: &std::path::Path) -> io::Result<bool> {
            remove_owned(
                &UserRegistry,
                &executable.as_os_str().encode_wide().collect::<Vec<_>>(),
            )
        }

        impl Registry for UserRegistry {
            fn read_openut(&self) -> io::Result<Option<RunValue>> {
                let Some(run) = optional(CURRENT_USER.open(RUN))? else {
                    return Ok(None);
                };
                let Some(value) = optional(run.get_value(OPENUT))? else {
                    return Ok(None);
                };
                let value = if value.ty() == Type::String && value.len().is_multiple_of(2) {
                    value.as_wide().strip_suffix(&[0]).map(<[u16]>::to_vec)
                } else {
                    None
                };
                Ok(Some(value.map_or(RunValue::Other, RunValue::Command)))
            }

            fn write_openut(&self, command: &[u16]) -> io::Result<()> {
                let result: io::Result<()> = (|| {
                    CURRENT_USER
                        .options()
                        .write()
                        .create()
                        .open(RUN)?
                        .set_hstring(OPENUT, &HSTRING::from_wide(command))?;
                    Ok(())
                })();
                result.inspect_err(|error| {
                    crate::watcher::log_ui_failure("Windows の自動起動の登録", error.kind());
                })
            }

            fn remove_openut(&self) -> io::Result<()> {
                let result: io::Result<()> = (|| {
                    if let Some(run) = optional(CURRENT_USER.options().write().open(RUN))? {
                        optional(run.remove_value(OPENUT))?;
                    }
                    Ok(())
                })();
                result.inspect_err(|error| {
                    crate::watcher::log_ui_failure("Windows の自動起動の解除", error.kind());
                })
            }
        }

        fn optional<T>(result: windows_registry::Result<T>) -> io::Result<Option<T>> {
            match result {
                Ok(value) => Ok(Some(value)),
                // HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND / ERROR_PATH_NOT_FOUND).
                Err(error) if matches!(error.code().0 as u32, 0x8007_0002 | 0x8007_0003) => {
                    Ok(None)
                }
                Err(error) => Err(error.into()),
            }
        }

        pub struct AutostartSettings {
            command: Option<Vec<u16>>,
            switch: Switch,
        }

        impl AutostartSettings {
            pub fn start(launch: DesktopLaunch) -> Self {
                Self::start_after_update(launch, crate::restart::update::is_updated())
            }

            pub fn start_after_update(launch: DesktopLaunch, updated: bool) -> Self {
                let command = std::env::current_exe().ok().and_then(|executable| {
                    command_for(&executable.as_os_str().encode_wide().collect::<Vec<_>>())
                });
                let (switch, repair_error) =
                    Switch::start(&UserRegistry, launch, updated, command.as_deref());
                if let Some(error) = repair_error {
                    crate::run::AppLog::open().write(format_args!(
                        "Windows の自動起動の登録を起動時に修復できませんでした（{error:?}）。"
                    ));
                }
                Self { command, switch }
            }

            pub fn refresh(&mut self) {
                let mut updated = Switch::read(&UserRegistry);
                if self.switch.error == Some(WRITE_FAILED) && updated.error.is_none() {
                    updated.error = self.switch.error;
                }
                self.switch = updated;
            }

            pub fn set(&mut self, enabled: bool) {
                if enabled && self.command.is_none() {
                    crate::watcher::log_ui_failure(
                        "Windows の自動起動の登録",
                        io::ErrorKind::InvalidInput,
                    );
                }
                self.switch = Switch::set(&UserRegistry, self.command.as_deref(), enabled);
            }

            pub fn enabled(&self) -> bool {
                self.switch.enabled
            }

            pub fn error(&self) -> Option<&'static str> {
                self.switch.error
            }
        }
    }

    #[cfg(windows)]
    pub use windows::{AutostartSettings, remove_if_owned};

    #[cfg(test)]
    mod tests;
}

#[cfg(windows)]
pub use settings::{AutostartSettings, remove_if_owned};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integrated_start_opens_only_for_manual_launches() {
        for automatic in [false, true] {
            let launch = DesktopLaunch::from_autostart(automatic);
            assert_eq!(launch.opens_initial_window(), !automatic);
        }
    }

    #[test]
    fn autostart_has_no_window_open_from_watcher_state() {
        for missing in [false, true] {
            for error in [false, true] {
                assert!(!DesktopLaunch::Autostart.opens_on_status(missing, error));
                assert_eq!(
                    DesktopLaunch::Manual.opens_on_status(missing, error),
                    missing || error
                );
            }
        }
    }
}
