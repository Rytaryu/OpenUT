//! Replaceable installer IO. This module never opens devices or application config.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;
#[cfg(any(windows, test))]
use std::time::Duration;

#[cfg(any(windows, test))]
use crate::installer::{self, Cleanup, Process};
use crate::installer::{CheckResult, Operation, VerifyResult};
use crate::update::provenance;
use sha2::{Digest, Sha256};

#[cfg(windows)]
pub(crate) use windows::process_snapshot;

#[cfg(any(windows, test))]
trait Host {
    fn processes(&mut self) -> io::Result<Vec<Process>>;
    fn elapsed(&self) -> Duration;
    fn sleep(&mut self, duration: Duration);
    fn driver_folder_exists(&self, folder: &Path) -> io::Result<bool>;
    fn remove_drivers(&mut self) -> io::Result<usize>;
    fn restore_hub(&mut self) -> io::Result<bool>;
    fn remove_autostart(&mut self) -> io::Result<bool>;
    fn log(&mut self, line: &str);
}

#[cfg(any(windows, test))]
fn execute(host: &mut impl Host, operation: Operation, folder: &Path, own_pid: u32) -> i32 {
    let exists = match operation {
        Operation::Uninstall => false,
        Operation::Prepare => match host.driver_folder_exists(folder) {
            Ok(exists) => exists,
            Err(_) => {
                host.log(CheckResult::Unknown.line());
                return CheckResult::Unknown.exit_code();
            }
        },
    };
    loop {
        let processes = host.processes();
        let result = installer::check(
            operation,
            folder,
            own_pid,
            exists,
            host.elapsed(),
            processes.as_deref().map_err(|_| ()),
        );
        if result == CheckResult::Wait {
            host.sleep(
                installer::POLL_INTERVAL.min(operation.timeout().saturating_sub(host.elapsed())),
            );
            continue;
        }
        if result != CheckResult::Ready || operation == Operation::Prepare {
            host.log(result.line());
            return result.exit_code();
        }
        break;
    }
    let mut result = Cleanup::default();
    match host.remove_drivers() {
        Ok(removed) => result.removed = removed,
        Err(_) => result.driver_failed = true,
    }
    match host.restore_hub() {
        Ok(restored) => result.hub_restored = restored,
        Err(_) => result.hub_failed = true,
    }
    match host.remove_autostart() {
        Ok(removed) => result.autostart_removed = removed,
        // Run-value cleanup is audit-only; driver/Hub failures retain their codes.
        Err(_) => result.other_failed = true,
    }
    host.log(&result.line());
    result.exit_code()
}

/// The CLI already attached a parent console if one is available.
pub fn run(operation: Operation, folder: Option<&Path>) -> i32 {
    #[cfg(windows)]
    {
        windows::run(operation, folder)
    }
    #[cfg(not(windows))]
    {
        let _ = (operation, folder);
        println!("{}", CheckResult::Unknown.line());
        CheckResult::Unknown.exit_code()
    }
}

/// The same check as the application's own update, on two local files. Unlike `run`,
/// it writes only its one result line, never the application log.
pub fn verify(installer: &Path, bundle: &Path, version: &str) -> i32 {
    let result = verify_files(installer, bundle, version);
    println!("{}", result.line());
    result.exit_code()
}

fn verify_files(installer: &Path, bundle: &Path, version: &str) -> VerifyResult {
    let Ok((sha256, bundle)) = read_inputs(installer, bundle) else {
        return VerifyResult::UnreadableFile;
    };
    match provenance::verify(provenance::TRUSTED_ROOT, &bundle, sha256, version) {
        Ok(()) => VerifyResult::Confirmed,
        Err(failure) => VerifyResult::Rejected(failure),
    }
}

fn read_inputs(installer: &Path, bundle: &Path) -> io::Result<([u8; 32], Vec<u8>)> {
    let mut hasher = Sha256::new();
    let mut installer = BufReader::with_capacity(64 * 1024, File::open(installer)?);
    loop {
        let buffer = installer.fill_buf()?;
        if buffer.is_empty() {
            break;
        }
        hasher.update(buffer);
        let read = buffer.len();
        installer.consume(read);
    }
    // One byte over the limit is enough for the check to refuse the file.
    let mut bytes = Vec::new();
    File::open(bundle)?
        .take(provenance::BUNDLE_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    Ok((hasher.finalize().into(), bytes))
}

/// Failed or absent registry reads mean this is not an installed application.
pub fn is_installed() -> bool {
    #[cfg(windows)]
    {
        windows::is_installed()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
mod windows {
    use std::path::PathBuf;
    use std::time::Instant;

    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    use windows_registry::CURRENT_USER;

    use super::*;
    use crate::driver_reg::DriverRegistration;
    use crate::steamvr_settings::HubDriver;

    struct WindowsHost {
        executable: PathBuf,
        local: PathBuf,
        started: Instant,
    }

    pub(crate) fn process_snapshot() -> io::Result<System> {
        // Never reuse cached process metadata after a PID is reused.
        let mut system = System::new().map_err(|_| io::Error::other("process snapshot"))?;
        if system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
        ) == 0
        {
            return Err(io::Error::other("process snapshot"));
        }
        Ok(system)
    }

    impl Host for WindowsHost {
        fn processes(&mut self) -> io::Result<Vec<Process>> {
            let system = process_snapshot()?;
            Ok(system
                .processes()
                .iter()
                .map(|(pid, process)| Process {
                    pid: pid.as_u32(),
                    name: process.name().to_owned(),
                    executable: process.exe().map(Path::to_path_buf),
                })
                .collect())
        }

        fn elapsed(&self) -> Duration {
            self.started.elapsed()
        }
        fn sleep(&mut self, duration: Duration) {
            std::thread::sleep(duration);
        }
        fn driver_folder_exists(&self, folder: &Path) -> io::Result<bool> {
            folder.join("openut").try_exists()
        }
        fn remove_drivers(&mut self) -> io::Result<usize> {
            DriverRegistration::new(&self.local, &self.executable)
                .uninstall(|_| {})
                .map(|audit| audit.removed)
                .map_err(|_| io::Error::other("driver cleanup"))
        }
        fn restore_hub(&mut self) -> io::Result<bool> {
            HubDriver::new(&self.local, &self.executable)
                .restore_recorded(crate::driver_reg::steamvr_running, |_| {})
                .map_err(|_| io::Error::other("Hub restore"))
        }
        fn remove_autostart(&mut self) -> io::Result<bool> {
            crate::autostart::remove_if_owned(&self.executable)
        }
        fn log(&mut self, line: &str) {
            crate::run::AppLog::open().write(format_args!("{line}"));
            println!("{line}");
        }
    }

    pub(super) fn run(operation: Operation, folder: Option<&Path>) -> i32 {
        let context = (|| {
            let executable = std::env::current_exe()?;
            let local = std::env::var_os("LOCALAPPDATA")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .ok_or_else(|| io::Error::other("local application data"))?;
            let folder = match operation {
                Operation::Prepare => folder.map(Path::to_path_buf),
                Operation::Uninstall => executable.parent().map(Path::to_path_buf),
            }
            .ok_or_else(|| io::Error::other("installation directory"))?;
            Ok::<_, io::Error>((
                WindowsHost {
                    executable,
                    local,
                    started: Instant::now(),
                },
                folder,
            ))
        })();
        match context {
            Ok((mut host, folder)) => execute(&mut host, operation, &folder, std::process::id()),
            Err(_) => {
                println!("{}", CheckResult::Unknown.line());
                CheckResult::Unknown.exit_code()
            }
        }
    }

    pub(super) fn is_installed() -> bool {
        let Ok(executable) = std::env::current_exe() else {
            return false;
        };
        let registered = CURRENT_USER
            .open(installer::INSTALL_REGISTRY_KEY)
            .and_then(|key| key.get_string(installer::INSTALL_DIR_VALUE))
            .ok()
            .map(PathBuf::from);
        installer::is_installed(registered.as_deref(), &executable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::path::PathBuf;

    struct Fake {
        at: Duration,
        snapshots: VecDeque<io::Result<Vec<Process>>>,
        exists: bool,
        cleanup: [bool; 3],
        calls: Vec<&'static str>,
        logs: Vec<String>,
    }
    impl Default for Fake {
        fn default() -> Self {
            Self {
                at: Duration::ZERO,
                snapshots: VecDeque::new(),
                exists: true,
                cleanup: [true; 3],
                calls: Vec::new(),
                logs: Vec::new(),
            }
        }
    }
    impl Host for Fake {
        fn processes(&mut self) -> io::Result<Vec<Process>> {
            self.snapshots.pop_front().unwrap_or_else(|| Ok(vec![]))
        }
        fn elapsed(&self) -> Duration {
            self.at
        }
        fn sleep(&mut self, duration: Duration) {
            self.at += duration;
        }
        fn driver_folder_exists(&self, _: &Path) -> io::Result<bool> {
            Ok(self.exists)
        }
        fn remove_drivers(&mut self) -> io::Result<usize> {
            self.calls.push("drivers");
            self.cleanup[0]
                .then_some(2)
                .ok_or_else(|| io::Error::other("fake"))
        }
        fn restore_hub(&mut self) -> io::Result<bool> {
            self.calls.push("hub");
            self.cleanup[1]
                .then_some(true)
                .ok_or_else(|| io::Error::other("fake"))
        }
        fn remove_autostart(&mut self) -> io::Result<bool> {
            self.calls.push("autostart");
            self.cleanup[2]
                .then_some(true)
                .ok_or_else(|| io::Error::other("fake"))
        }
        fn log(&mut self, line: &str) {
            self.logs.push(line.to_owned());
        }
    }
    fn target() -> Process {
        Process {
            pid: 2,
            name: "OpenUT.exe".into(),
            executable: Some(PathBuf::from(r"C:\Apps\OpenUT\OpenUT.exe")),
        }
    }

    #[test]
    fn replay_waits_for_exit_then_cleans_in_order_once() {
        // Synthetic timeline: target at 0 ms and 500 ms, stopped at 1000 ms.
        let mut fake = Fake {
            snapshots: [Ok(vec![target()]), Ok(vec![target()]), Ok(vec![])].into(),
            ..Default::default()
        };
        assert_eq!(
            execute(
                &mut fake,
                Operation::Uninstall,
                Path::new(r"C:\Apps\OpenUT"),
                1
            ),
            0
        );
        assert_eq!(fake.at, Duration::from_secs(1));
        assert_eq!(fake.calls, ["drivers", "hub", "autostart"]);
        assert_eq!(fake.logs.len(), 1);
        assert!(!fake.logs[0].contains(['\\', '/']));
    }

    #[test]
    fn deadlines_and_unknown_snapshots_never_clean_up() {
        for operation in [Operation::Prepare, Operation::Uninstall] {
            for mixed_unknown in [false, true] {
                let mut fake = Fake {
                    snapshots: (0..=operation.timeout().as_millis() / 500)
                        .map(|_| {
                            let mut entries = vec![target()];
                            if mixed_unknown {
                                entries.push(Process {
                                    pid: 3,
                                    executable: None,
                                    ..target()
                                });
                                entries.push(Process {
                                    pid: 4,
                                    name: "vrserver.exe".into(),
                                    executable: None,
                                });
                            }
                            Ok(entries)
                        })
                        .collect(),
                    ..Default::default()
                };
                assert_eq!(
                    execute(&mut fake, operation, Path::new(r"C:\Apps\OpenUT"), 1),
                    10
                );
                assert_eq!(fake.at, operation.timeout());
                assert!(fake.calls.is_empty());
            }
        }
        for operation in [Operation::Prepare, Operation::Uninstall] {
            for wait_first in [false, true] {
                let mut fake = Fake::default();
                if wait_first {
                    fake.snapshots.push_back(Ok(vec![target()]));
                }
                fake.snapshots.push_back(Err(io::Error::other("snapshot")));
                assert_eq!(
                    execute(&mut fake, operation, Path::new(r"C:\Apps\OpenUT"), 1),
                    12
                );
                assert_eq!(
                    fake.at,
                    if wait_first {
                        installer::POLL_INTERVAL
                    } else {
                        Duration::ZERO
                    }
                );
                assert!(fake.calls.is_empty());
                assert_eq!(fake.logs, [CheckResult::Unknown.line()]);
            }
        }
    }

    #[test]
    fn unknown_candidates_keep_known_stop_reasons_and_never_run_cleanup() {
        for name in ["vrserver.exe", "vrmonitor.exe"] {
            for (operation, exists, expected) in [
                (Operation::Prepare, true, 11),
                (Operation::Prepare, false, 12),
                (Operation::Uninstall, false, 11),
            ] {
                let mut fake = Fake {
                    exists,
                    snapshots: [Ok(vec![
                        Process {
                            executable: None,
                            ..target()
                        },
                        Process {
                            pid: 3,
                            name: name.into(),
                            executable: Some(PathBuf::from(format!(r"C:\SteamVR\{name}"))),
                        },
                    ])]
                    .into(),
                    ..Default::default()
                };
                assert_eq!(
                    execute(&mut fake, operation, Path::new(r"C:\Apps\OpenUT"), 1),
                    expected
                );
                assert_eq!(fake.at, Duration::ZERO);
                assert!(fake.calls.is_empty());
                assert_eq!(fake.logs.len(), 1);
                assert!(!fake.logs[0].contains(['\\', '/']));
            }
        }
    }

    #[test]
    fn a_comparison_failure_returns_unknown_without_running_cleanup() {
        let folder = PathBuf::from(format!(r"C:\{}", "a".repeat(32_768)));
        for operation in [Operation::Prepare, Operation::Uninstall] {
            let mut fake = Fake {
                snapshots: [Ok(vec![Process {
                    executable: Some(folder.join("OpenUT.exe")),
                    ..target()
                }])]
                .into(),
                ..Default::default()
            };
            assert_eq!(execute(&mut fake, operation, &folder, 1), 12);
            assert_eq!(fake.at, Duration::ZERO);
            assert!(fake.calls.is_empty());
            assert_eq!(fake.logs, [CheckResult::Unknown.line()]);
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn unsupported_platform_returns_the_unknown_code() {
        for operation in [Operation::Prepare, Operation::Uninstall] {
            assert_eq!(run(operation, None), 12);
        }
    }

    #[test]
    fn steamvr_prevents_every_cleanup_and_prepare_never_mutates() {
        let mut fake = Fake::default();
        fake.snapshots.push_back(Ok(vec![Process {
            pid: 2,
            name: "vrserver.exe".into(),
            executable: None,
        }]));
        assert_eq!(
            execute(
                &mut fake,
                Operation::Uninstall,
                Path::new(r"C:\Apps\OpenUT"),
                1
            ),
            11
        );
        assert!(fake.calls.is_empty());
        assert_eq!(
            execute(
                &mut fake,
                Operation::Prepare,
                Path::new(r"C:\Apps\OpenUT"),
                1
            ),
            0
        );
        assert!(fake.calls.is_empty());
    }

    #[test]
    fn independent_cleanup_failures_do_not_skip_later_steps() {
        for (cleanup, expected) in [
            ([true, true, true], 0),
            ([false, true, true], 20),
            ([true, false, true], 21),
            ([false, false, true], 22),
            ([true, true, false], 0),
            ([false, true, false], 20),
            ([true, false, false], 21),
            ([false, false, false], 22),
        ] {
            let mut fake = Fake {
                cleanup,
                ..Default::default()
            };
            assert_eq!(
                execute(
                    &mut fake,
                    Operation::Uninstall,
                    Path::new(r"C:\Apps\OpenUT"),
                    1
                ),
                expected
            );
            assert_eq!(fake.calls, ["drivers", "hub", "autostart"]);
            assert_eq!(fake.logs.len(), 1);
            assert!(!fake.logs[0].contains(['\\', '/']));
            assert_eq!(fake.logs[0].contains("その他の失敗 true"), !cleanup[2]);
        }
    }
}
