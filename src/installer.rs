//! Pure installer lifecycle decisions; no device, configuration, or OS access.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const APP_ID: &str = "{85D42131-E667-4ED4-A17F-1886E05D6D74}";
pub const APP_USER_MODEL_ID: &str = "Rytaryu.OpenUT";
pub const INSTALL_REGISTRY_KEY: &str = r"Software\OpenUT";
pub const INSTALL_DIR_VALUE: &str = "InstallDir";
pub const POLL_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    Prepare,
    Uninstall,
}

impl Operation {
    pub fn timeout(self) -> Duration {
        Duration::from_secs(match self {
            Self::Prepare => 30,
            Self::Uninstall => 10,
        })
    }
}

/// Paths deliberately have no Debug implementation and never enter audit lines.
#[derive(Clone)]
pub struct Process {
    pub pid: u32,
    pub name: OsString,
    pub executable: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckResult {
    Ready,
    Wait,
    OpenUtRunning,
    SteamVrRunning,
    Unknown,
}

impl CheckResult {
    pub fn exit_code(self) -> i32 {
        match self {
            Self::Ready => 0,
            Self::OpenUtRunning => 10,
            Self::SteamVrRunning => 11,
            Self::Wait | Self::Unknown => 1,
        }
    }

    pub fn line(self) -> &'static str {
        match self {
            Self::Ready => "インストーラーの確認　結果 成功",
            Self::Wait => "インストーラーの確認　結果 OpenUT の終了待ち",
            Self::OpenUtRunning => "インストーラーの確認　結果 OpenUT が動作中",
            Self::SteamVrRunning => "インストーラーの確認　結果 SteamVR が動作中",
            Self::Unknown => "インストーラーの確認　結果 確認できませんでした",
        }
    }
}

fn normalized(path: &Path) -> Vec<u8> {
    let mut bytes: Vec<_> = path
        .as_os_str()
        .as_encoded_bytes()
        .iter()
        .map(|byte| match byte {
            b'\\' => b'/',
            other => other.to_ascii_lowercase(),
        })
        .collect();
    while bytes.last() == Some(&b'/') {
        bytes.pop();
    }
    bytes
}

fn absolute(path: &Path) -> bool {
    if path.as_os_str().as_encoded_bytes().contains(&0) {
        return false;
    }
    #[cfg(windows)]
    {
        path.is_absolute()
    }
    #[cfg(not(windows))]
    {
        // Accept Windows fixtures on Unix, without treating a single leading
        // backslash (relative to the current Windows drive) as an absolute path.
        let bytes = path.as_os_str().as_encoded_bytes();
        path.is_absolute()
            || matches!(bytes, [b'a'..=b'z' | b'A'..=b'Z', b':', b'/' | b'\\', ..])
            || bytes.starts_with(b"\\\\")
    }
}

/// Compare the application's own registry value with its executable's directory.
pub fn is_installed(registered: Option<&Path>, executable: &Path) -> bool {
    let Some(registered) = registered.filter(|path| absolute(path)) else {
        return false;
    };
    if !absolute(executable) {
        return false;
    }
    let executable = normalized(executable);
    let Some(separator) = executable.iter().rposition(|byte| *byte == b'/') else {
        return false;
    };
    executable[separator + 1..] == *b"openut.exe"
        && normalized(registered) == executable[..separator]
}

pub fn check(
    operation: Operation,
    folder: &Path,
    own_pid: u32,
    driver_folder_exists: bool,
    elapsed: Duration,
    processes: Result<&[Process], ()>,
) -> CheckResult {
    if !absolute(folder) {
        return CheckResult::Unknown;
    }
    let Ok(processes) = processes else {
        return CheckResult::Unknown;
    };
    let mut openut_running = false;
    let mut unknown = false;
    let mut steamvr_running = false;
    for process in processes.iter().filter(|process| process.pid != own_pid) {
        let name = process.name.as_encoded_bytes();
        steamvr_running |= name.eq_ignore_ascii_case(b"vrserver.exe")
            || name.eq_ignore_ascii_case(b"vrmonitor.exe");
        match process.executable.as_deref().filter(|path| absolute(path)) {
            Some(path) => openut_running |= is_installed(Some(folder), path),
            None if name.eq_ignore_ascii_case(b"openut.exe") => unknown = true,
            None => {}
        }
    }
    if openut_running {
        return if elapsed < operation.timeout() {
            CheckResult::Wait
        } else {
            CheckResult::OpenUtRunning
        };
    }
    if unknown {
        return CheckResult::Unknown;
    }
    if steamvr_running && (operation == Operation::Uninstall || driver_folder_exists) {
        CheckResult::SteamVrRunning
    } else {
        CheckResult::Ready
    }
}

/// Aggregate independent cleanup failures without exposing OS errors or paths.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Cleanup {
    pub removed: usize,
    pub hub_restored: bool,
    pub autostart_removed: bool,
    pub driver_failed: bool,
    pub hub_failed: bool,
    pub other_failed: bool,
}

impl Cleanup {
    pub fn exit_code(self) -> i32 {
        match (self.driver_failed, self.hub_failed) {
            (true, true) => 22,
            (true, false) => 20,
            (false, true) => 21,
            (false, false) if self.other_failed => 1,
            (false, false) => 0,
        }
    }

    pub fn line(self) -> String {
        format!(
            "アンインストールの準備　外した登録 {}　VIVE Hub 復元 {}　自動起動の解除 {}　その他の失敗 {}　結果 {}",
            self.removed,
            self.hub_restored,
            self.autostart_removed,
            self.other_failed,
            self.exit_code(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, name: &str, path: Option<&str>) -> Process {
        Process {
            pid,
            name: name.into(),
            executable: path.map(PathBuf::from),
        }
    }

    #[test]
    fn installed_directory_matches_windows_case_separators_and_trailing_separator() {
        for folder in [r"C:\Apps\OpenUT", "c:/apps/openut/", r"C:\APPS\OPENUT\\"] {
            assert!(is_installed(
                Some(Path::new(folder)),
                Path::new(r"C:\Apps\OpenUT\OpenUT.exe")
            ));
        }
        for folder in [
            None,
            Some(Path::new(r"C:\Apps\Other")),
            Some(Path::new("")),
            Some(Path::new(r"\Apps\OpenUT")),
            Some(Path::new(r"C:Apps\OpenUT")),
        ] {
            assert!(!is_installed(
                folder,
                Path::new(r"C:\Apps\OpenUT\OpenUT.exe")
            ));
        }
        for executable in [r"\Apps\OpenUT\OpenUT.exe", r"C:Apps\OpenUT\OpenUT.exe", ""] {
            assert!(!is_installed(
                Some(Path::new(r"C:\Apps\OpenUT")),
                Path::new(executable)
            ));
        }
    }

    #[test]
    fn checks_only_target_installation_and_excludes_own_process_before_path_access() {
        let entries = [
            process(1, "OpenUT.exe", None),
            process(2, "OpenUT.exe", Some(r"D:\Dev\OpenUT.exe")),
        ];
        assert_eq!(
            check(
                Operation::Prepare,
                Path::new(r"C:\Apps\OpenUT"),
                1,
                true,
                Duration::ZERO,
                Ok(&entries)
            ),
            CheckResult::Ready
        );
        let entries = [process(2, "OPENUT.EXE", Some(r"c:/apps/openut/OpenUT.exe"))];
        for folder in [r"C:\Apps\OpenUT\", "c:/APPS/OPENUT/"] {
            assert_eq!(
                check(
                    Operation::Prepare,
                    Path::new(folder),
                    1,
                    true,
                    Duration::ZERO,
                    Ok(&entries)
                ),
                CheckResult::Wait
            );
        }
        for operation in [Operation::Prepare, Operation::Uninstall] {
            assert_eq!(
                check(
                    operation,
                    Path::new(r"C:\Apps\OpenUT"),
                    1,
                    true,
                    operation.timeout() - Duration::from_millis(1),
                    Ok(&entries)
                ),
                CheckResult::Wait
            );
            assert_eq!(
                check(
                    operation,
                    Path::new(r"C:\Apps\OpenUT"),
                    1,
                    true,
                    operation.timeout(),
                    Ok(&entries)
                ),
                CheckResult::OpenUtRunning
            );
        }
    }

    #[test]
    fn inaccessible_candidate_paths_and_failed_snapshots_are_unknown() {
        for path in [
            None,
            Some(""),
            Some("OpenUT.exe"),
            Some(r"\Apps\OpenUT\OpenUT.exe"),
            Some(r"C:Apps\OpenUT\OpenUT.exe"),
        ] {
            let entries = [process(2, "OpenUT.exe", path)];
            assert_eq!(
                check(
                    Operation::Prepare,
                    Path::new(r"C:\Apps\OpenUT"),
                    1,
                    true,
                    Duration::ZERO,
                    Ok(&entries)
                ),
                CheckResult::Unknown
            );
        }
        assert_eq!(
            check(
                Operation::Prepare,
                Path::new(r"C:\Apps\OpenUT"),
                1,
                false,
                Duration::ZERO,
                Err(())
            ),
            CheckResult::Unknown
        );
        assert!(![0, 10, 11].contains(&CheckResult::Unknown.exit_code()));
    }

    #[test]
    fn steamvr_blocks_existing_installations_and_every_uninstall_only() {
        for name in ["VRSERVER.EXE", "vrmonitor.exe"] {
            let entries = [process(2, name, None)];
            for (operation, exists, expected) in [
                (Operation::Prepare, false, CheckResult::Ready),
                (Operation::Prepare, true, CheckResult::SteamVrRunning),
                (Operation::Uninstall, false, CheckResult::SteamVrRunning),
            ] {
                assert_eq!(
                    check(
                        operation,
                        Path::new(r"C:\Apps\OpenUT"),
                        1,
                        exists,
                        Duration::ZERO,
                        Ok(&entries)
                    ),
                    expected
                );
            }
        }
    }

    #[test]
    fn cleanup_codes_preserve_both_independent_failures_and_path_free_audit() {
        for (driver_failed, hub_failed, expected) in [
            (false, false, 0),
            (true, false, 20),
            (false, true, 21),
            (true, true, 22),
        ] {
            let cleanup = Cleanup {
                driver_failed,
                hub_failed,
                ..Default::default()
            };
            assert_eq!(cleanup.exit_code(), expected);
            assert!(!cleanup.line().contains(['\\', '/']));
        }
        assert_eq!(
            Cleanup {
                other_failed: true,
                ..Default::default()
            }
            .exit_code(),
            1
        );
    }
}
