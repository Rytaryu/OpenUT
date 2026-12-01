//! User-controlled startup for the Windows log watcher.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DesktopLaunch {
    Manual,
    Autostart,
}

impl DesktopLaunch {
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

    fn is_registration(value: &[u16]) -> bool {
        let suffix: Vec<_> = "\" --autostart".encode_utf16().collect();
        value.len() <= COMMAND_LIMIT
            && value
                .strip_prefix(&[QUOTE])
                .and_then(|command| command.strip_suffix(suffix.as_slice()))
                .is_some_and(executable_path)
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Build {
        Normal,
        Trial,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct Startup {
        enabled: bool,
        repair: bool,
    }

    fn startup(
        build: Build,
        launch: DesktopLaunch,
        registered: Option<&[u16]>,
        expected: Option<&[u16]>,
    ) -> Startup {
        let enabled = registered.is_some_and(is_registration);
        Startup {
            enabled,
            repair: enabled
                && build == Build::Normal
                && launch == DesktopLaunch::Manual
                && registered != expected,
        }
    }

    trait Registry {
        fn read_openut(&self) -> io::Result<Option<Vec<u16>>>;
        fn write_openut(&self, command: &[u16]) -> io::Result<()>;
        fn remove_openut(&self) -> io::Result<()>;
    }

    struct Switch {
        enabled: bool,
        error: Option<&'static str>,
    }

    impl Switch {
        fn start(
            registry: &impl Registry,
            build: Build,
            launch: DesktopLaunch,
            expected: Option<&[u16]>,
        ) -> Self {
            let Ok(registered) = registry.read_openut() else {
                return Self {
                    enabled: false,
                    error: Some(READ_FAILED),
                };
            };
            let plan = startup(build, launch, registered.as_deref(), expected);
            if plan.repair {
                Self::set(registry, expected, true)
            } else {
                Self {
                    enabled: plan.enabled,
                    error: None,
                }
            }
        }

        fn read(registry: &impl Registry) -> Self {
            match registry.read_openut() {
                Ok(value) => Self {
                    enabled: value.as_deref().is_some_and(is_registration),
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
                command
                    .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))
                    .and_then(|command| registry.write_openut(command))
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

        impl Registry for UserRegistry {
            fn read_openut(&self) -> io::Result<Option<Vec<u16>>> {
                let Some(run) = optional(CURRENT_USER.open(RUN))? else {
                    return Ok(None);
                };
                let Some(value) = optional(run.get_value(OPENUT))? else {
                    return Ok(None);
                };
                if value.ty() != Type::String || !value.len().is_multiple_of(2) {
                    return Ok(None);
                }
                Ok(value.as_wide().strip_suffix(&[0]).map(<[u16]>::to_vec))
            }

            fn write_openut(&self, command: &[u16]) -> io::Result<()> {
                CURRENT_USER
                    .options()
                    .write()
                    .create()
                    .open(RUN)?
                    .set_hstring(OPENUT, &HSTRING::from_wide(command))?;
                Ok(())
            }

            fn remove_openut(&self) -> io::Result<()> {
                if let Some(run) = optional(CURRENT_USER.options().write().open(RUN))? {
                    optional(run.remove_value(OPENUT))?;
                }
                Ok(())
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
                let command = std::env::current_exe().ok().and_then(|executable| {
                    command_for(&executable.as_os_str().encode_wide().collect::<Vec<_>>())
                });
                let build = if cfg!(feature = "unverified-commands") {
                    Build::Trial
                } else {
                    Build::Normal
                };
                let switch = Switch::start(&UserRegistry, build, launch, command.as_deref());
                if switch.error == Some(WRITE_FAILED) {
                    crate::run::AppLog::open().write(format_args!("{WRITE_FAILED}"));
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
    pub use windows::AutostartSettings;

    #[cfg(test)]
    mod tests;
}

#[cfg(windows)]
pub use settings::AutostartSettings;

#[cfg(test)]
mod tests {
    use super::*;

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
