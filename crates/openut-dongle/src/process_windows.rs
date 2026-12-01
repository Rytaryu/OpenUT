//! Refresh only the executable names needed by process checks.

use std::ffi::OsStr;
use std::io;

use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

use crate::guard::ServerGuard;

pub struct ProcessList {
    system: System,
}

impl ProcessList {
    pub fn new() -> io::Result<Self> {
        let system =
            System::new().map_err(|_| io::Error::other("プロセス一覧を初期化できません"))?;
        Ok(Self { system })
    }

    pub fn server_running(&mut self, guard: &ServerGuard) -> bool {
        self.refresh();
        guard.server_running(self.names())
    }

    /// Matches whole executable basenames. A failed snapshot cannot prove a process is stopped.
    pub fn any_running(&mut self, names: &[&str]) -> io::Result<bool> {
        if self.refresh() == 0 {
            return Err(io::Error::other("プロセス一覧を取得できません"));
        }
        Ok(any_match(self.names(), names))
    }

    fn refresh(&mut self) -> usize {
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing(),
        )
    }

    fn names(&self) -> impl Iterator<Item = &OsStr> {
        self.system
            .processes()
            .values()
            .map(|process| process.name())
    }
}

fn any_match<'a>(names: impl IntoIterator<Item = &'a OsStr>, expected: &[&str]) -> bool {
    names.into_iter().any(|name| {
        expected
            .iter()
            .any(|expected| name.eq_ignore_ascii_case(OsStr::new(expected)))
    })
}

#[cfg(test)]
#[test]
fn matches_only_exact_process_basenames_without_ascii_case_sensitivity() {
    let steamvr = ["vrserver.exe", "vrmonitor.exe"];
    assert!(any_match([OsStr::new("VRSERVER.EXE")], &steamvr));
    assert!(any_match([OsStr::new("vrMonitor.Exe")], &steamvr));
    assert!(!any_match(
        [
            OsStr::new("vrserver.exe.old"),
            OsStr::new("ViveTrackerServer.exe")
        ],
        &steamvr
    ));
}
