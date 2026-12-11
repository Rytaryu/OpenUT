//! SteamVR driver commands and the shared OpenVR path registry layout.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(windows)]
use crate::run::AppLog;
#[cfg(windows)]
use crate::steamvr_settings::HubDriver;
use crate::steamvr_settings::HubToggle;

mod release;
pub use release::{
    DriverRegistration, ExternalDriver, RegistrationAudit, RegistrationPlan, StartupPlan,
    registration, startup_plan, uninstall_plan,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DriverAction {
    Register,
    Unregister,
}

impl DriverAction {
    fn argument(self) -> &'static str {
        match self {
            Self::Register => "adddriver",
            Self::Unregister => "removedriver",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Failure {
    UnsupportedPlatform,
    MissingLocalAppData,
    ReadRegistry(io::ErrorKind),
    InvalidRegistry,
    RegistryEncoding,
    MissingRuntime,
    MissingUtility,
    ReadUtility(io::ErrorKind),
    FindExecutable(io::ErrorKind),
    StartUtility(io::ErrorKind),
    UtilityExit(Option<i32>),
    Verify,
}

#[derive(Debug, Eq, PartialEq)]
pub struct DriverError {
    failure: Failure,
    manual: Option<DriverAction>,
}

impl From<Failure> for DriverError {
    fn from(failure: Failure) -> Self {
        Self {
            failure,
            manual: None,
        }
    }
}

impl From<crate::vrpaths::ReadError> for DriverError {
    fn from(error: crate::vrpaths::ReadError) -> Self {
        match error {
            crate::vrpaths::ReadError::Io(kind) => Failure::ReadRegistry(kind),
            crate::vrpaths::ReadError::Encoding => Failure::RegistryEncoding,
            crate::vrpaths::ReadError::Json => Failure::InvalidRegistry,
        }
        .into()
    }
}

impl DriverError {
    fn with_manual(mut self, action: DriverAction) -> Self {
        self.manual = Some(action);
        self
    }
}

impl fmt::Display for DriverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.failure {
            Failure::UnsupportedPlatform => {
                write!(f, "ドライバーの登録・解除は Windows で実行してください。")
            }
            Failure::MissingLocalAppData => write!(f, "LOCALAPPDATA を取得できませんでした。"),
            Failure::ReadRegistry(kind) => write!(
                f,
                "SteamVR の openvrpaths.vrpath を読めませんでした（{kind}）。"
            ),
            Failure::InvalidRegistry => write!(
                f,
                "SteamVR の openvrpaths.vrpath を JSON として読めませんでした。"
            ),
            Failure::RegistryEncoding => write!(
                f,
                "SteamVR の openvrpaths.vrpath の文字コードを判別できませんでした。"
            ),
            Failure::MissingRuntime => write!(
                f,
                "SteamVR の openvrpaths.vrpath に有効な runtime がありません。"
            ),
            Failure::MissingUtility => {
                write!(f, "SteamVR の vrpathreg.exe が見つかりませんでした。")
            }
            Failure::ReadUtility(kind) => write!(
                f,
                "SteamVR の vrpathreg.exe を確認できませんでした（{kind}）。"
            ),
            Failure::FindExecutable(kind) => write!(
                f,
                "OpenUT の実行ファイルの場所を取得できませんでした（{kind}）。"
            ),
            Failure::StartUtility(kind) => write!(
                f,
                "SteamVR の vrpathreg.exe を起動できませんでした（{kind}）。"
            ),
            Failure::UtilityExit(Some(code)) => write!(
                f,
                "SteamVR の vrpathreg.exe が終了コード {code} を返しました。"
            ),
            Failure::UtilityExit(None) => {
                write!(f, "SteamVR の vrpathreg.exe が途中で終了しました。")
            }
            Failure::Verify => write!(f, "SteamVR のドライバーの登録を確認できませんでした。"),
        }?;
        if let Some(action) = self.manual {
            write!(
                f,
                "\nフォルダーの場所を置き換えて PowerShell で実行してください。\n& \"<SteamVR のフォルダー>\\bin\\win64\\vrpathreg.exe\" {} \"<openut.exe のフォルダー>\\openut\"",
                action.argument(),
            )?;
        }
        Ok(())
    }
}

impl std::error::Error for DriverError {}

pub(crate) fn registry_path(local_app_data: &Path) -> PathBuf {
    local_app_data.join("openvr").join("openvrpaths.vrpath")
}

pub(crate) fn external_drivers(registry: &serde_json::Value) -> impl Iterator<Item = &str> {
    registry
        .get("external_drivers")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .filter(|path| !path.is_empty() && !path.contains('\0'))
}

/// Resolves the utility path using only the first runtime entry in the registry.
pub fn find_vrpathreg(registry: &Path) -> Result<PathBuf, DriverError> {
    let registry = crate::vrpaths::read(registry)?;
    runtime_utility(&registry)
}

fn runtime_utility(registry: &serde_json::Value) -> Result<PathBuf, DriverError> {
    let runtime = registry
        .get("runtime")
        .and_then(serde_json::Value::as_array)
        .and_then(|entries| entries.first())
        .and_then(serde_json::Value::as_str)
        .filter(|entry| !entry.contains('\0'))
        .map(Path::new)
        .filter(|path| path.is_absolute())
        .ok_or(Failure::MissingRuntime)?;
    Ok(runtime.join("bin").join("win64").join("vrpathreg.exe"))
}

/// Runs SteamVR's registration or removal command for the driver beside this executable.
pub fn run(action: DriverAction) -> Result<(), DriverError> {
    if !cfg!(windows) {
        return Err(Failure::UnsupportedPlatform.into());
    }
    let registration = registration().map_err(|error| error.with_manual(action))?;
    match action {
        DriverAction::Register => registration.register(|_| {}).map(|_| ()),
        DriverAction::Unregister => registration.unregister(|_| {}).map(|_| ()),
    }
    .map_err(|error| error.with_manual(action))
}

#[cfg(not(windows))]
const HUB_DRIVER_WINDOWS_ONLY: &str =
    "VIVE Hub の SteamVR ドライバーの操作は Windows で実行してください。";

#[cfg(windows)]
pub(crate) fn hub_driver() -> Result<HubDriver, String> {
    let local = std::env::var_os("LOCALAPPDATA")
        .filter(|directory| !directory.is_empty())
        .ok_or_else(|| DriverError::from(Failure::MissingLocalAppData).to_string())?;
    let executable = std::env::current_exe()
        .map_err(|error| DriverError::from(Failure::FindExecutable(error.kind())).to_string())?;
    Ok(HubDriver::new(Path::new(&local), &executable))
}

#[cfg(windows)]
pub fn steamvr_running() -> io::Result<bool> {
    use openut_dongle::process_windows::ProcessList;

    // Use a fresh snapshot for each check so a reused PID cannot retain its old name.
    ProcessList::new()?.any_running(&["vrserver.exe", "vrmonitor.exe"])
}

#[cfg(not(windows))]
pub fn steamvr_running() -> io::Result<bool> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

/// Read the Hub driver's state without exposing installation paths.
pub fn hub_state()
-> Result<crate::steamvr_settings::HubDriverState, crate::steamvr_settings::HubDriverError> {
    #[cfg(windows)]
    {
        hub_driver()
            .map_err(|_| crate::steamvr_settings::HubDriverError::MissingSettings)?
            .state()
    }
    #[cfg(not(windows))]
    {
        Err(crate::steamvr_settings::HubDriverError::ProcessUnavailable)
    }
}

pub fn toggle_hub(action: HubToggle) -> Result<&'static str, String> {
    #[cfg(windows)]
    {
        toggle_hub_typed(action).map_err(|error| error.to_string())
    }
    #[cfg(not(windows))]
    {
        let _ = action;
        Err(HUB_DRIVER_WINDOWS_ONLY.to_owned())
    }
}

/// Apply the same guarded Hub toggle while retaining the UI's error category.
pub fn toggle_hub_typed(
    action: HubToggle,
) -> Result<&'static str, crate::steamvr_settings::HubDriverError> {
    #[cfg(windows)]
    {
        let driver =
            hub_driver().map_err(|_| crate::steamvr_settings::HubDriverError::MissingSettings)?;
        let mut log = AppLog::open();
        driver.toggle(action, steamvr_running, |line| {
            log.write(format_args!("{line}"))
        })
    }
    #[cfg(not(windows))]
    {
        let _ = action;
        Err(crate::steamvr_settings::HubDriverError::ProcessUnavailable)
    }
}

pub fn hub_status() -> Result<String, String> {
    #[cfg(windows)]
    {
        hub_driver()?
            .status(steamvr_running().ok())
            .map_err(|error| error.to_string())
    }
    #[cfg(not(windows))]
    {
        Err(HUB_DRIVER_WINDOWS_ONLY.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct RegistryFixture(PathBuf);

    impl RegistryFixture {
        fn new() -> Self {
            use std::sync::atomic::{AtomicU32, Ordering};

            static NEXT_ID: AtomicU32 = AtomicU32::new(0);
            let directory = std::env::temp_dir().join(format!(
                "openut-vrpath-{}-{}",
                std::process::id(),
                NEXT_ID.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&directory).unwrap();
            Self(directory)
        }

        fn write(&self, source: impl AsRef<[u8]>) -> PathBuf {
            let registry = self.0.join("openvrpaths.vrpath");
            fs::write(&registry, source).unwrap();
            registry
        }
    }

    impl Drop for RegistryFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn uses_the_first_runtime_and_keeps_spaces_in_the_path() {
        let fixture = RegistryFixture::new();
        let runtime = fixture.0.join("SteamVR with spaces");
        let other = fixture.0.join("Previous SteamVR installation");
        let registry = fixture.write(
            serde_json::json!({ "runtime": [&runtime, &other], "external_drivers": [] })
                .to_string(),
        );
        assert_eq!(
            find_vrpathreg(&registry).unwrap(),
            runtime.join("bin/win64/vrpathreg.exe")
        );
    }

    #[test]
    fn rejects_missing_or_invalid_runtime_and_malformed_json() {
        let fixture = RegistryFixture::new();
        for source in [
            "{}",
            r#"{"runtime":[]}"#,
            r#"{"runtime":null}"#,
            r#"{"runtime":"wrong shape"}"#,
            r#"{"runtime":[null]}"#,
            r#"{"runtime":[42]}"#,
            r#"{"runtime":[""]}"#,
            r#"{"runtime":["relative SteamVR"]}"#,
        ] {
            let registry = fixture.write(source);
            assert_eq!(
                find_vrpathreg(&registry).unwrap_err().failure,
                Failure::MissingRuntime
            );
        }
        let registry = fixture.write("not json");
        assert_eq!(
            find_vrpathreg(&registry).unwrap_err().failure,
            Failure::InvalidRegistry
        );
        fs::remove_file(&registry).unwrap();
        assert_eq!(
            find_vrpathreg(&registry).unwrap_err().failure,
            Failure::ReadRegistry(io::ErrorKind::NotFound)
        );
    }

    #[test]
    fn manual_fallback_gives_the_matching_command_without_local_paths() {
        for (action, expected) in [
            (DriverAction::Register, "adddriver"),
            (DriverAction::Unregister, "removedriver"),
        ] {
            let message = DriverError::from(Failure::MissingUtility)
                .with_manual(action)
                .to_string();
            assert!(message.contains(&format!(
                "& \"<SteamVR のフォルダー>\\bin\\win64\\vrpathreg.exe\" {expected} \"<openut.exe のフォルダー>\\openut\""
            )));
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn does_not_attempt_registration_on_other_platforms() {
        assert_eq!(
            run(DriverAction::Register).unwrap_err().failure,
            Failure::UnsupportedPlatform
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn hub_driver_commands_report_unsupported_platform() {
        for action in [HubToggle::Off, HubToggle::On] {
            assert_eq!(toggle_hub(action).unwrap_err(), HUB_DRIVER_WINDOWS_ONLY);
        }
        assert_eq!(hub_status().unwrap_err(), HUB_DRIVER_WINDOWS_ONLY);
    }
}
