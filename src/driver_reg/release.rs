//! Installation registration decisions and their filesystem boundary (REL-3).

use super::*;
use crate::steamvr_settings::{HubDriverState, should_ask_hub_off};

/// The information read from one external-driver registration.
#[derive(Clone, Eq, PartialEq)]
pub struct ExternalDriver {
    pub path: String,
    pub folder_exists: bool,
    pub manifest_name: Option<String>,
}

impl ExternalDriver {
    fn is_openut(&self) -> bool {
        self.manifest_name.as_deref() == Some("openut")
            || (!self.folder_exists && last_component(&self.path).eq_ignore_ascii_case("openut"))
    }
}

/// Only OpenUT registrations may be removed by this plan.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct RegistrationPlan {
    pub remove: Vec<String>,
    pub add: bool,
}

/// A pure startup decision; paths are deliberately absent from its Debug output.
#[derive(Clone, Eq, PartialEq)]
pub struct StartupPlan {
    pub steamvr_available: bool,
    pub registration: RegistrationPlan,
    pub ask_hub_off: bool,
}

impl fmt::Debug for StartupPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StartupPlan")
            .field("steamvr_available", &self.steamvr_available)
            .field("remove_count", &self.registration.remove.len())
            .field("add", &self.registration.add)
            .field("ask_hub_off", &self.ask_hub_off)
            .finish()
    }
}

/// Implements release.md 2.1 without reading files or changing registrations.
pub fn startup_plan(
    steamvr_available: bool,
    external: &[ExternalDriver],
    own_driver: &str,
    hub: HubDriverState,
    ask_hub_off: bool,
) -> StartupPlan {
    if !steamvr_available {
        return StartupPlan {
            steamvr_available: false,
            registration: RegistrationPlan::default(),
            ask_hub_off: false,
        };
    }
    let mut own_count = 0;
    let mut remove: Vec<String> = Vec::new();
    for driver in external.iter().filter(|driver| driver.is_openut()) {
        if same_path(&driver.path, own_driver) {
            own_count += 1;
        } else if !remove.iter().any(|path| same_path(path, &driver.path)) {
            remove.push(driver.path.clone());
        }
    }
    // A duplicate of this location also needs a remove-and-add normalization.
    if own_count > 1 {
        remove.push(own_driver.to_owned());
    }
    let add = own_count != 1 || !remove.is_empty();
    StartupPlan {
        steamvr_available: true,
        registration: RegistrationPlan { remove, add },
        ask_hub_off: should_ask_hub_off(hub, ask_hub_off),
    }
}

fn last_component(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
}

fn same_path(left: &str, right: &str) -> bool {
    left.replace('\\', "/")
        .trim_end_matches('/')
        .eq_ignore_ascii_case(right.replace('\\', "/").trim_end_matches('/'))
}

/// A path-free result suitable for UI decisions and audit logging.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RegistrationAudit {
    pub changed: bool,
    pub removed: usize,
}

/// An installation's registry and the driver beside its executable.
pub struct DriverRegistration {
    registry: PathBuf,
    own_driver: PathBuf,
}

impl DriverRegistration {
    pub fn new(local_app_data: &Path, executable: &Path) -> Self {
        Self {
            registry: registry_path(local_app_data),
            own_driver: executable.with_file_name("openut"),
        }
    }

    /// Inspect the current files afresh; no first-run marker is kept.
    pub fn inspect(&self, hub: HubDriverState, ask_hub_off: bool) -> StartupPlan {
        let Ok((_, drivers)) = self.snapshot() else {
            return startup_plan(false, &[], "", hub, ask_hub_off);
        };
        startup_plan(
            true,
            &drivers,
            &self.own_driver.to_string_lossy(),
            hub,
            ask_hub_off,
        )
    }

    /// Remove other OpenUT installations, add this one, then re-read the registry.
    pub fn register(&self, log: impl FnOnce(&str)) -> Result<RegistrationAudit, DriverError> {
        self.register_using(run_utility, log)
    }

    fn register_using(
        &self,
        mut execute: impl FnMut(&Path, DriverAction, &Path) -> Result<(), DriverError>,
        log: impl FnOnce(&str),
    ) -> Result<RegistrationAudit, DriverError> {
        let mut removed = 0;
        let mut changed = false;
        let result = (|| {
            let (utility, drivers) = self.snapshot()?;
            let own = self.own_driver.to_string_lossy();
            let plan = startup_plan(true, &drivers, &own, HubDriverState::Absent, false);
            for path in &plan.registration.remove {
                execute(&utility, DriverAction::Unregister, Path::new(path))?;
                removed += 1;
                changed = true;
            }
            if plan.registration.add {
                execute(&utility, DriverAction::Register, &self.own_driver)?;
                changed = true;
            }
            let (_, actual) = self.snapshot()?;
            let registered: Vec<_> = actual.iter().filter(|driver| driver.is_openut()).collect();
            if registered.len() != 1 || !same_path(&registered[0].path, &own) {
                return Err(Failure::Verify.into());
            }
            Ok(RegistrationAudit { changed, removed })
        })();
        log(&format!(
            "SteamVRドライバー登録　登録{}　外した数 {removed}　確認 {}",
            if changed { "した" } else { "していない" },
            result
                .as_ref()
                .map_or_else(|error| format!("失敗（{error}）"), |_| "成功".to_owned(),),
        ));
        result
    }

    /// Remove this installation only, retaining other drivers and installations.
    pub fn unregister(&self, log: impl FnOnce(&str)) -> Result<RegistrationAudit, DriverError> {
        let result = (|| {
            let (utility, _) = self.snapshot()?;
            run_utility(&utility, DriverAction::Unregister, &self.own_driver)?;
            let (_, actual) = self.snapshot()?;
            if actual
                .iter()
                .any(|driver| same_path(&driver.path, &self.own_driver.to_string_lossy()))
            {
                return Err(Failure::Verify.into());
            }
            Ok(RegistrationAudit {
                changed: true,
                removed: 1,
            })
        })();
        log(&result.as_ref().map_or_else(
            |error| format!("SteamVRドライバー解除　確認 失敗（{error}）"),
            |_| "SteamVRドライバー解除　確認 成功".to_owned(),
        ));
        result
    }

    fn snapshot(&self) -> Result<(PathBuf, Vec<ExternalDriver>), DriverError> {
        let utility = find_vrpathreg(&self.registry)?;
        if !utility.is_file() {
            return Err(Failure::MissingUtility.into());
        }
        let bytes =
            fs::read(&self.registry).map_err(|error| Failure::ReadRegistry(error.kind()))?;
        let registry: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| Failure::InvalidRegistry)?;
        let drivers = external_drivers(&registry)
            .map(|path| {
                let directory = Path::new(path);
                let manifest_name = fs::read(directory.join("driver.vrdrivermanifest"))
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                    .and_then(|value| {
                        value
                            .get("name")
                            .and_then(|name| name.as_str())
                            .map(str::to_owned)
                    });
                ExternalDriver {
                    path: path.to_owned(),
                    // An unreadable directory is not proof that it disappeared.
                    folder_exists: directory.try_exists().unwrap_or(true),
                    manifest_name,
                }
            })
            .collect();
        Ok((utility, drivers))
    }
}

fn run_utility(utility: &Path, action: DriverAction, directory: &Path) -> Result<(), DriverError> {
    let status = Command::new(utility)
        .arg(action.argument())
        .arg(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|error| Failure::StartUtility(error.kind()))?;
    if status.success() {
        Ok(())
    } else {
        Err(Failure::UtilityExit(status.code()).into())
    }
}

/// Locate this Windows installation without exposing its paths to callers' logs.
pub fn registration() -> Result<DriverRegistration, DriverError> {
    if !cfg!(windows) {
        return Err(Failure::UnsupportedPlatform.into());
    }
    let local = std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .ok_or(Failure::MissingLocalAppData)?;
    let executable =
        std::env::current_exe().map_err(|error| Failure::FindExecutable(error.kind()))?;
    Ok(DriverRegistration::new(Path::new(&local), &executable))
}

#[cfg(test)]
mod tests;
