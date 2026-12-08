//! Installation registration decisions and their filesystem boundary (REL-3).

use super::*;
use crate::steamvr_settings::{HubDriverState, should_ask_hub_off};
use crate::windows_path::CompareError;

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
    startup_plan_with(
        steamvr_available,
        external,
        own_driver,
        hub,
        ask_hub_off,
        &mut same_path,
    )
    .unwrap_or_else(|_| unavailable_plan())
}

fn unavailable_plan() -> StartupPlan {
    StartupPlan {
        steamvr_available: false,
        registration: RegistrationPlan::default(),
        ask_hub_off: false,
    }
}

fn startup_plan_with(
    steamvr_available: bool,
    external: &[ExternalDriver],
    own_driver: &str,
    hub: HubDriverState,
    ask_hub_off: bool,
    compare: &mut impl FnMut(&str, &str) -> Result<bool, CompareError>,
) -> Result<StartupPlan, CompareError> {
    if !steamvr_available {
        return Ok(unavailable_plan());
    }
    compare(own_driver, own_driver)?;
    let mut own_count = 0;
    let mut remove: Vec<String> = Vec::new();
    for driver in external.iter().filter(|driver| driver.is_openut()) {
        if compare(&driver.path, own_driver)? {
            own_count += 1;
        } else if !contains_path(&remove, &driver.path, compare)? {
            remove.push(driver.path.clone());
        }
    }
    // A duplicate of this location also needs a remove-and-add normalization.
    if own_count > 1 {
        remove.push(own_driver.to_owned());
    }
    let add = own_count != 1 || !remove.is_empty();
    Ok(StartupPlan {
        steamvr_available: true,
        registration: RegistrationPlan { remove, add },
        ask_hub_off: should_ask_hub_off(hub, ask_hub_off),
    })
}

/// Remove this installation and missing OpenUT folders, retaining every other installation.
pub fn uninstall_plan(external: &[ExternalDriver], own_driver: &str) -> RegistrationPlan {
    uninstall_plan_with(external, own_driver, &mut same_path).unwrap_or_default()
}

fn uninstall_plan_with(
    external: &[ExternalDriver],
    own_driver: &str,
    compare: &mut impl FnMut(&str, &str) -> Result<bool, CompareError>,
) -> Result<RegistrationPlan, CompareError> {
    compare(own_driver, own_driver)?;
    let mut remove: Vec<String> = Vec::new();
    for driver in external {
        let selected = compare(&driver.path, own_driver)?
            || (!driver.folder_exists
                && last_component(&driver.path).eq_ignore_ascii_case("openut"));
        if selected && !contains_path(&remove, &driver.path, compare)? {
            remove.push(driver.path.clone());
        }
    }
    Ok(RegistrationPlan { remove, add: false })
}

fn contains_path(
    paths: &[String],
    expected: &str,
    compare: &mut impl FnMut(&str, &str) -> Result<bool, CompareError>,
) -> Result<bool, CompareError> {
    let mut found = false;
    for path in paths {
        found |= compare(path, expected)?;
    }
    Ok(found)
}

fn last_component(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
}

fn same_path(left: &str, right: &str) -> Result<bool, CompareError> {
    crate::windows_path::equal(
        &left.encode_utf16().collect::<Vec<_>>(),
        &right.encode_utf16().collect::<Vec<_>>(),
    )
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
        let Some(own) = self.own_driver.to_str() else {
            return unavailable_plan();
        };
        startup_plan(true, &drivers, own, hub, ask_hub_off)
    }

    /// Remove other OpenUT installations, add this one, then re-read the registry.
    pub fn register(&self, log: impl FnOnce(&str)) -> Result<RegistrationAudit, DriverError> {
        self.register_using(run_utility, log)
    }

    fn register_using(
        &self,
        execute: impl FnMut(&Path, DriverAction, &Path) -> Result<(), DriverError>,
        log: impl FnOnce(&str),
    ) -> Result<RegistrationAudit, DriverError> {
        self.register_with(execute, same_path, log)
    }

    fn register_with(
        &self,
        execute: impl FnMut(&Path, DriverAction, &Path) -> Result<(), DriverError>,
        compare: impl FnMut(&str, &str) -> Result<bool, CompareError>,
        log: impl FnOnce(&str),
    ) -> Result<RegistrationAudit, DriverError> {
        self.register_with_snapshot(execute, compare, || self.snapshot(), log)
    }

    fn register_with_snapshot(
        &self,
        mut execute: impl FnMut(&Path, DriverAction, &Path) -> Result<(), DriverError>,
        mut compare: impl FnMut(&str, &str) -> Result<bool, CompareError>,
        mut snapshot: impl FnMut() -> Result<(PathBuf, Vec<ExternalDriver>), DriverError>,
        log: impl FnOnce(&str),
    ) -> Result<RegistrationAudit, DriverError> {
        let mut observed = None;
        let mut added = None;
        let mut removed_successfully = 0;
        let mut added_successfully = false;
        let mut operation = "inspect";
        let mut remove_exit = "未実行".to_owned();
        let mut add_exit = "未実行".to_owned();
        let mut recheck = "未実施".to_owned();
        let mut recovered = false;
        let result = (|| {
            let (utility, drivers) = snapshot()?;
            let own = self.own_driver.to_str().ok_or(Failure::Verify)?;
            let plan = startup_plan_with(
                true,
                &drivers,
                own,
                HubDriverState::Absent,
                false,
                &mut compare,
            )
            .map_err(|_| Failure::Verify)?;
            let mut command_error = None;
            for path in &plan.registration.remove {
                operation = "removedriver";
                let outcome = execute(&utility, DriverAction::Unregister, Path::new(path));
                remove_exit = utility_outcome(&outcome);
                if let Err(error) = outcome {
                    command_error = Some(error);
                    break;
                }
                removed_successfully += 1;
            }
            // A failed removal must not be followed by another mutating command.
            if command_error.is_none() && plan.registration.add {
                operation = "adddriver";
                let outcome = execute(&utility, DriverAction::Register, &self.own_driver);
                add_exit = utility_outcome(&outcome);
                if let Err(error) = outcome {
                    command_error = Some(error);
                } else {
                    added_successfully = true;
                }
            }
            // A spawn error did not run the utility. Do not re-read or run any
            // remaining operation to reinterpret that failure as success.
            let command_error = match command_error {
                Some(error) if !matches!(error.failure, Failure::UtilityExit(_)) => {
                    return Err(error);
                }
                outcome => outcome,
            };
            if command_error.is_none() {
                operation = "verify";
            }
            // Utilities may update openvrpaths.vrpath before returning a nonzero status.
            // Read fresh state even then; the exit code alone cannot prove either outcome.
            let verification = (|| {
                let (_, actual) = snapshot().map_err(|error| {
                    recheck = format!("失敗（読取失敗：{error}）");
                    error
                })?;
                let (audit, inserted) = registration_changes(
                    &drivers,
                    &actual,
                    &plan.registration.remove,
                    own,
                    &mut compare,
                )
                .map_err(|_| {
                    recheck = "失敗（パス比較失敗）".to_owned();
                    Failure::Verify
                })?;
                observed = Some(audit);
                added = Some(inserted);
                verify_registration(
                    &drivers,
                    &actual,
                    own,
                    command_error.is_some(),
                    &mut compare,
                )
                .map_err(|reason| {
                    recheck = format!("失敗（{}）", reason.description());
                    DriverError::from(Failure::Verify)
                })?;
                recheck = if command_error.is_some() {
                    "成功（異常終了後の再確認）".to_owned()
                } else {
                    "成功".to_owned()
                };
                Ok(RegistrationAudit {
                    changed: command_error.is_some()
                        || removed_successfully != 0
                        || added_successfully,
                    removed: removed_successfully,
                })
            })();
            if let Some(error) = command_error {
                if verification.is_err() {
                    return Err(error);
                }
                recovered = true;
            }
            verification
        })();
        let yes_no = |value| if value { "あり" } else { "なし" };
        log(&format!(
            "SteamVRドライバー登録　操作 {operation}　removedriver {remove_exit}　adddriver {add_exit}　外した数 {removed_successfully}　adddriver成功 {}　実状態の変更 {}　実状態の追加 {}　実状態の解除数 {}　再確認 {recheck}　復旧 {}　確認 {}",
            if added_successfully {
                "はい"
            } else {
                "いいえ"
            },
            observed.map_or("不明", |audit| yes_no(audit.changed)),
            added.map_or("不明", yes_no),
            observed.map_or_else(|| "不明".to_owned(), |audit| audit.removed.to_string()),
            yes_no(recovered),
            result
                .as_ref()
                .map_or_else(|error| format!("失敗（{error}）"), |_| "成功".to_owned(),),
        ));
        result
    }

    /// Remove this installation only, retaining other drivers and installations.
    pub fn unregister(&self, log: impl FnOnce(&str)) -> Result<RegistrationAudit, DriverError> {
        self.unregister_with(run_utility, same_path, log)
    }

    fn unregister_with(
        &self,
        mut execute: impl FnMut(&Path, DriverAction, &Path) -> Result<(), DriverError>,
        mut compare: impl FnMut(&str, &str) -> Result<bool, CompareError>,
        log: impl FnOnce(&str),
    ) -> Result<RegistrationAudit, DriverError> {
        let result = (|| {
            let (utility, drivers) = self.snapshot()?;
            let own = self.own_driver.to_str().ok_or(Failure::Verify)?;
            // Validate comparisons before invoking a mutating utility, even for a no-op removal.
            registered_here(&drivers, own, &mut compare).map_err(|_| Failure::Verify)?;
            execute(&utility, DriverAction::Unregister, &self.own_driver)?;
            let (_, actual) = self.snapshot()?;
            if registered_here(&actual, own, &mut compare).map_err(|_| Failure::Verify)? {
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

    /// Remove this installation and stale registrations before its files are deleted.
    pub fn uninstall(&self, log: impl FnOnce(&str)) -> Result<RegistrationAudit, DriverError> {
        self.uninstall_using(run_utility, log)
    }

    fn uninstall_using(
        &self,
        execute: impl FnMut(&Path, DriverAction, &Path) -> Result<(), DriverError>,
        log: impl FnOnce(&str),
    ) -> Result<RegistrationAudit, DriverError> {
        self.uninstall_with(execute, same_path, log)
    }

    fn uninstall_with(
        &self,
        mut execute: impl FnMut(&Path, DriverAction, &Path) -> Result<(), DriverError>,
        mut compare: impl FnMut(&str, &str) -> Result<bool, CompareError>,
        log: impl FnOnce(&str),
    ) -> Result<RegistrationAudit, DriverError> {
        let mut removed = 0;
        let result = (|| {
            let Some((utility, drivers)) = self.uninstall_snapshot()? else {
                return Ok(RegistrationAudit {
                    changed: false,
                    removed: 0,
                });
            };
            let own = self.own_driver.to_str().ok_or(Failure::Verify)?;
            let plan =
                uninstall_plan_with(&drivers, own, &mut compare).map_err(|_| Failure::Verify)?;
            for path in &plan.remove {
                execute(&utility, DriverAction::Unregister, Path::new(path))?;
                removed += 1;
            }
            // Once SteamVR was found, disappearing or unreadable state cannot prove success.
            let (_, actual) = self.snapshot()?;
            if !uninstall_plan_with(&actual, own, &mut compare)
                .map_err(|_| Failure::Verify)?
                .remove
                .is_empty()
            {
                return Err(Failure::Verify.into());
            }
            Ok(RegistrationAudit {
                changed: removed != 0,
                removed,
            })
        })();
        log(&format!(
            "SteamVRドライバー解除　外した数 {removed}　確認 {}",
            result
                .as_ref()
                .map_or_else(|error| format!("失敗（{error}）"), |_| "成功".to_owned()),
        ));
        result
    }

    fn uninstall_snapshot(&self) -> Result<Option<(PathBuf, Vec<ExternalDriver>)>, DriverError> {
        let bytes = match fs::read(&self.registry) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(Failure::ReadRegistry(error.kind()).into()),
        };
        let registry: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| Failure::InvalidRegistry)?;
        let object = registry.as_object().ok_or(Failure::InvalidRegistry)?;
        let runtime = match object.get("runtime") {
            None => return Ok(None),
            Some(serde_json::Value::Array(entries)) if entries.is_empty() => return Ok(None),
            Some(serde_json::Value::Array(entries)) => entries
                .first()
                .and_then(serde_json::Value::as_str)
                .filter(|entry| !entry.is_empty() && !entry.contains('\0'))
                .map(Path::new)
                .filter(|path| path.is_absolute())
                .ok_or(Failure::MissingRuntime)?,
            Some(_) => return Err(Failure::MissingRuntime.into()),
        };
        let utility = runtime.join("bin").join("win64").join("vrpathreg.exe");
        match fs::metadata(&utility) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Err(Failure::MissingUtility.into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(Failure::ReadUtility(error.kind()).into()),
        }
        Ok(Some((utility, driver_entries(&registry))))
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
        Ok((utility, driver_entries(&registry)))
    }
}

fn registered_here(
    drivers: &[ExternalDriver],
    own_driver: &str,
    compare: &mut impl FnMut(&str, &str) -> Result<bool, CompareError>,
) -> Result<bool, CompareError> {
    compare(own_driver, own_driver)?;
    let mut found = false;
    for driver in drivers {
        found |= compare(&driver.path, own_driver)?;
    }
    Ok(found)
}

fn utility_outcome(result: &Result<(), DriverError>) -> String {
    match result {
        Ok(()) => "終了コード 0".to_owned(),
        Err(DriverError {
            failure: Failure::UtilityExit(Some(code)),
            ..
        }) => format!("終了コード {code} (0x{:08X})", *code as u32),
        Err(DriverError {
            failure: Failure::UtilityExit(None),
            ..
        }) => "終了コード なし".to_owned(),
        Err(error) => format!("失敗（{error}）"),
    }
}

fn registration_changes(
    before: &[ExternalDriver],
    after: &[ExternalDriver],
    removals: &[String],
    own: &str,
    compare: &mut impl FnMut(&str, &str) -> Result<bool, CompareError>,
) -> Result<(RegistrationAudit, bool), CompareError> {
    let mut count = |drivers: &[ExternalDriver], path: &str| {
        let mut total = 0;
        for driver in drivers.iter().filter(|driver| driver.is_openut()) {
            total += usize::from(compare(&driver.path, path)?);
        }
        Ok::<_, CompareError>(total)
    };
    let added = count(after, own)? > count(before, own)?;
    let mut removed = 0;
    for path in removals {
        removed += usize::from(count(after, path)? < count(before, path)?);
    }
    Ok((
        RegistrationAudit {
            changed: added || removed != 0,
            removed,
        },
        added,
    ))
}

#[derive(Clone, Copy)]
enum RegistrationCheckFailure {
    Unregistered,
    DuplicateCurrent,
    StaleOpenUt,
    MissingOther,
    Compare,
}

impl RegistrationCheckFailure {
    fn description(self) -> &'static str {
        match self {
            Self::Unregistered => "未登録",
            Self::DuplicateCurrent => "現在の登録が重複",
            Self::StaleOpenUt => "旧OpenUT登録が残存",
            Self::MissingOther => "他社登録が欠落",
            Self::Compare => "パス比較失敗",
        }
    }
}

fn verify_registration(
    before: &[ExternalDriver],
    after: &[ExternalDriver],
    own: &str,
    preserve_others: bool,
    compare: &mut impl FnMut(&str, &str) -> Result<bool, CompareError>,
) -> Result<(), RegistrationCheckFailure> {
    let mut current = 0;
    let mut stale = false;
    for driver in after.iter().filter(|driver| driver.is_openut()) {
        if compare(&driver.path, own).map_err(|_| RegistrationCheckFailure::Compare)? {
            current += 1;
        } else {
            stale = true;
        }
    }
    if current > 1 {
        return Err(RegistrationCheckFailure::DuplicateCurrent);
    }
    if stale {
        return Err(RegistrationCheckFailure::StaleOpenUt);
    }
    if current == 0 {
        return Err(RegistrationCheckFailure::Unregistered);
    }
    // Normal successful utilities retain the original OpenUT-only check.
    if !preserve_others {
        return Ok(());
    }
    // After abnormal exit, every prior unrelated registration must remain.
    // New registrations may have been added concurrently and are ignored.
    let before_other: Vec<_> = before.iter().filter(|driver| !driver.is_openut()).collect();
    let mut available: Vec<_> = after.iter().collect();
    for previous in before_other {
        let mut found = None;
        let mut comparison_failed = false;
        for (index, actual) in available.iter().enumerate() {
            match compare(&previous.path, &actual.path) {
                Ok(true) => {
                    found = Some(index);
                    break;
                }
                Ok(false) => {}
                Err(_) => comparison_failed = true,
            }
        }
        let index = found.ok_or(if comparison_failed {
            RegistrationCheckFailure::Compare
        } else {
            RegistrationCheckFailure::MissingOther
        })?;
        available.swap_remove(index);
    }
    Ok(())
}

fn driver_entries(registry: &serde_json::Value) -> Vec<ExternalDriver> {
    external_drivers(registry)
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
        .collect()
}

fn run_utility(utility: &Path, action: DriverAction, directory: &Path) -> Result<(), DriverError> {
    let mut command = Command::new(utility);
    command.arg(action.argument()).arg(directory);
    configure_utility_command(&mut command);
    let status = command
        .status()
        .map_err(|error| Failure::StartUtility(error.kind()))?;
    if status.success() {
        Ok(())
    } else {
        Err(Failure::UtilityExit(status.code()).into())
    }
}

fn configure_utility_command(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        // vrpathreg is a console utility. Stream redirection alone does not
        // prevent it from creating or inheriting a console from the GUI launch.
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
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
