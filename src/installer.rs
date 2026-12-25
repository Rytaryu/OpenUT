//! Installer lifecycle decisions without device, configuration, or filesystem IO.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::update::provenance::ProvenanceFailure;
use crate::windows_path::{self, CompareError};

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
            Self::Wait => 1,
            Self::Unknown => 12,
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

/// Result of `installer verify`, which `release.yml` runs on a freshly built installer
/// (docs/design/release.md 16.8). Codes start at 30 to stay clear of `prepare` and `uninstall`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VerifyResult {
    Confirmed,
    Rejected(ProvenanceFailure),
    UnreadableFile,
}

impl VerifyResult {
    pub fn exit_code(self) -> i32 {
        match self {
            Self::Confirmed => 0,
            // The workflow retries only this one: its clock can lag behind the log.
            Self::Rejected(ProvenanceFailure::Clock) => 31,
            Self::Rejected(_) => 30,
            Self::UnreadableFile => 32,
        }
    }

    pub fn line(self) -> String {
        let reason = match self {
            Self::Confirmed => return "来歴の証明を確認しました".to_owned(),
            Self::Rejected(failure) => failure.log_category(),
            Self::UnreadableFile => "ファイルを読めない",
        };
        format!("来歴の証明を確認できませんでした　{reason}")
    }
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
    installed_with(registered, executable, &windows_path::equal).unwrap_or(false)
}

fn installed_with(
    registered: Option<&Path>,
    executable: &Path,
    compare: &impl Fn(&[u16], &[u16]) -> Result<bool, CompareError>,
) -> Result<bool, CompareError> {
    let Some(registered) = registered.filter(|path| absolute(path)) else {
        return Ok(false);
    };
    if !absolute(executable) {
        return Ok(false);
    }
    let mut executable = windows_path::units(executable)?;
    while matches!(executable.last(), Some(47 | 92)) {
        executable.pop();
    }
    let Some(separator) = executable.iter().rposition(|unit| matches!(*unit, 47 | 92)) else {
        return Ok(false);
    };
    let name = &executable[separator + 1..];
    if name.len() != b"openut.exe".len()
        || !name
            .iter()
            .zip(b"openut.exe")
            .all(|(&unit, expected)| unit <= 127 && (unit as u8).eq_ignore_ascii_case(expected))
    {
        return Ok(false);
    }
    compare(&windows_path::units(registered)?, &executable[..separator])
}

pub fn check(
    operation: Operation,
    folder: &Path,
    own_pid: u32,
    driver_folder_exists: bool,
    elapsed: Duration,
    processes: Result<&[Process], ()>,
) -> CheckResult {
    check_with(
        operation,
        folder,
        own_pid,
        driver_folder_exists,
        elapsed,
        processes,
        &windows_path::equal,
    )
}

fn check_with(
    operation: Operation,
    folder: &Path,
    own_pid: u32,
    driver_folder_exists: bool,
    elapsed: Duration,
    processes: Result<&[Process], ()>,
    compare: &impl Fn(&[u16], &[u16]) -> Result<bool, CompareError>,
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
            Some(path) => match installed_with(Some(folder), path, compare) {
                Ok(same) => openut_running |= same,
                Err(_) => unknown = true,
            },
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
    if steamvr_running && (operation == Operation::Uninstall || driver_folder_exists) {
        CheckResult::SteamVrRunning
    } else if unknown {
        CheckResult::Unknown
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
    /// Startup-value cleanup failures are audited without changing the driver/Hub result.
    pub other_failed: bool,
}

impl Cleanup {
    pub fn exit_code(self) -> i32 {
        match (self.driver_failed, self.hub_failed) {
            (true, true) => 22,
            (true, false) => 20,
            (false, true) => 21,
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
        assert_eq!(CheckResult::Unknown.exit_code(), 12);
        assert_eq!(CheckResult::Wait.exit_code(), 1);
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
    fn known_steamvr_stop_takes_priority_over_unknown_candidate_paths() {
        let fail = |_: &[u16], _: &[u16]| Err(CompareError::Unavailable);
        for name in ["vrserver.exe", "vrmonitor.exe"] {
            for path in [None, Some(r"C:\Other\OpenUT.exe")] {
                let entries = [
                    process(2, "OpenUT.exe", path),
                    process(3, name, Some(&format!(r"C:\SteamVR\{name}"))),
                ];
                for entries in [entries.to_vec(), entries.into_iter().rev().collect()] {
                    for (operation, exists, expected) in [
                        (Operation::Prepare, true, CheckResult::SteamVrRunning),
                        (Operation::Prepare, false, CheckResult::Unknown),
                        (Operation::Uninstall, true, CheckResult::SteamVrRunning),
                        (Operation::Uninstall, false, CheckResult::SteamVrRunning),
                    ] {
                        let result = check_with(
                            operation,
                            Path::new(r"C:\Apps\OpenUT"),
                            1,
                            exists,
                            Duration::ZERO,
                            Ok(&entries),
                            &fail,
                        );
                        assert_eq!(result, expected);
                        assert_eq!(result.exit_code(), expected.exit_code());
                    }
                }
            }
        }
    }

    #[test]
    fn known_openut_wait_and_deadline_take_priority_over_unknown_candidates() {
        let compare = |left: &[u16], right: &[u16]| {
            if left == right {
                Ok(true)
            } else {
                Err(CompareError::Unavailable)
            }
        };
        let entries = [
            process(2, "OpenUT.exe", Some(r"C:\Apps\OpenUT\OpenUT.exe")),
            process(3, "OpenUT.exe", Some(r"C:\Other\OpenUT.exe")),
            process(4, "vrserver.exe", Some(r"C:\SteamVR\vrserver.exe")),
        ];
        for operation in [Operation::Prepare, Operation::Uninstall] {
            for (elapsed, expected) in [
                (operation.timeout() - POLL_INTERVAL, CheckResult::Wait),
                (operation.timeout(), CheckResult::OpenUtRunning),
            ] {
                let result = check_with(
                    operation,
                    Path::new(r"C:\Apps\OpenUT"),
                    1,
                    true,
                    elapsed,
                    Ok(&entries),
                    &compare,
                );
                assert_eq!(result, expected);
                assert_eq!(
                    result.exit_code(),
                    if expected == CheckResult::Wait { 1 } else { 10 }
                );
            }
        }
    }

    #[test]
    fn portable_unicode_comparison_routes_installed_and_waiting_without_expansion() {
        let compare = crate::windows_path::tests::fixture_equal;
        for (left, right, same) in [
            ("Équipe", "équipe", true),
            ("Ärea", "ärea", true),
            ("Straße", "STRASSE", false),
            ("ʏ", "Y", false),
            ("é", "e\u{0301}", false),
        ] {
            let folder = PathBuf::from(format!(r"C:\Apps\{left}"));
            let executable = PathBuf::from(format!(r"c:\apps\{right}\OpenUT.exe"));
            assert_eq!(
                installed_with(Some(&folder), &executable, &compare),
                Ok(same)
            );
            let entries = [Process {
                pid: 2,
                name: "OpenUT.exe".into(),
                executable: Some(executable),
            }];
            for operation in [Operation::Prepare, Operation::Uninstall] {
                assert_eq!(
                    check_with(
                        operation,
                        &folder,
                        1,
                        true,
                        Duration::ZERO,
                        Ok(&entries),
                        &compare
                    ),
                    if same {
                        CheckResult::Wait
                    } else {
                        CheckResult::Ready
                    }
                );
            }
        }
    }

    #[test]
    fn failed_path_comparison_cannot_prove_a_running_installation_stopped() {
        let folder = Path::new(r"C:\Apps\Équipe");
        let executable = Path::new(r"C:\Apps\équipe\OpenUT.exe");
        let fail = |_: &[u16], _: &[u16]| Err(CompareError::Unavailable);
        assert_eq!(
            installed_with(Some(folder), executable, &fail),
            Err(CompareError::Unavailable)
        );
        let entries = [process(2, "OpenUT.exe", Some(r"C:\Apps\équipe\OpenUT.exe"))];
        for operation in [Operation::Prepare, Operation::Uninstall] {
            let result = check_with(
                operation,
                folder,
                1,
                true,
                Duration::ZERO,
                Ok(&entries),
                &fail,
            );
            assert_eq!(result, CheckResult::Unknown);
            assert_eq!(result.exit_code(), 12);
        }
    }

    #[cfg(windows)]
    #[test]
    fn native_unicode_paths_are_installed_and_waited_for_without_expansion() {
        for (left, right, same) in [
            ("Équipe", "équipe", true),
            ("Ärea", "ärea", true),
            ("Straße", "STRASSE", false),
            ("ʏ", "Y", false),
            ("é", "e\u{0301}", false),
        ] {
            let folder = PathBuf::from(format!(r"C:\Apps\{left}"));
            let executable = PathBuf::from(format!(r"c:\apps\{right}\OpenUT.exe"));
            assert_eq!(is_installed(Some(&folder), &executable), same);
            let entries = [Process {
                pid: 2,
                name: "OpenUT.exe".into(),
                executable: Some(executable),
            }];
            for operation in [Operation::Prepare, Operation::Uninstall] {
                assert_eq!(
                    check(operation, &folder, 1, true, Duration::ZERO, Ok(&entries)),
                    if same {
                        CheckResult::Wait
                    } else {
                        CheckResult::Ready
                    }
                );
            }
        }
    }

    #[test]
    fn verify_codes_separate_the_retryable_clock_and_unreadable_files() {
        for (result, code, line) in [
            (VerifyResult::Confirmed, 0, "来歴の証明を確認しました"),
            (
                VerifyResult::Rejected(ProvenanceFailure::DifferentFile),
                30,
                "来歴の証明を確認できませんでした　ファイルが違う",
            ),
            (
                VerifyResult::Rejected(ProvenanceFailure::Component),
                30,
                "来歴の証明を確認できませんでした　検証の部品",
            ),
            (
                VerifyResult::Rejected(ProvenanceFailure::Clock),
                31,
                "来歴の証明を確認できませんでした　PC の時計",
            ),
            (
                VerifyResult::UnreadableFile,
                32,
                "来歴の証明を確認できませんでした　ファイルを読めない",
            ),
        ] {
            assert_eq!((result.exit_code(), result.line().as_str()), (code, line));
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
            0
        );
    }
}
