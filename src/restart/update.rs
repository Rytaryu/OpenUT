//! A version change spawns a new supervisor and never waits for that process.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::{Failure, Launch, RESTARTED_ENV};

pub const UPDATED_FROM_ENV: &str = "OPENUT_UPDATED_FROM";

pub fn updated_from(value: Option<&OsStr>) -> Option<&str> {
    let text = value?.to_str()?;
    semver::Version::parse(text).ok().map(|_| text)
}

pub fn is_updated() -> bool {
    updated_from(std::env::var_os(UPDATED_FROM_ENV).as_deref()).is_some()
}

/// Paths and arguments deliberately have no Debug implementation.
#[derive(Clone)]
pub struct UpdateLaunch {
    original: Launch,
    executable: PathBuf,
    arguments: Vec<OsString>,
    directory: PathBuf,
    previous_version: String,
}

impl UpdateLaunch {
    pub fn new(original: &Launch, directory: &Path, previous_version: &str) -> io::Result<Self> {
        if !directory.is_absolute()
            || !original.directory().is_absolute()
            || semver::Version::parse(previous_version).is_err()
        {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let mut arguments = original.arguments().to_vec();
        for index in 0..arguments.len() {
            if arguments[index] == "--config" {
                let Some(value) = arguments.get_mut(index + 1) else {
                    return Err(io::Error::from(io::ErrorKind::InvalidInput));
                };
                let path = Path::new(value);
                if path.is_relative() {
                    *value = original.directory().join(path).into_os_string();
                }
            }
        }
        Ok(Self {
            original: original.clone(),
            executable: directory.join("OpenUT.exe"),
            arguments,
            directory: directory.to_owned(),
            previous_version: previous_version.to_owned(),
        })
    }

    pub fn executable(&self) -> &Path {
        &self.executable
    }

    pub fn arguments(&self) -> &[OsString] {
        &self.arguments
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn previous_version(&self) -> &str {
        &self.previous_version
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.executable);
        command
            .args(&self.arguments)
            .current_dir(&self.directory)
            .env_remove(RESTARTED_ENV)
            .env_remove("OPENUT_RESTART_SUPERVISOR")
            .env_remove("OPENUT_RESTART_FOREGROUND_READY")
            .env(UPDATED_FROM_ENV, &self.previous_version)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        command
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UpdateEvent {
    StartingNew,
    StartFailed(Failure),
    RestartingCurrent,
}

/// There is intentionally no operation for waiting for the updated process.
pub trait UpdateHost {
    fn spawn_updated(&mut self, launch: &UpdateLaunch) -> io::Result<()>;
    fn restart_current(
        &mut self,
        original: &Launch,
        restarted: bool,
        before_spawn: &mut dyn FnMut(),
    ) -> Result<i32, Failure>;
}

struct SystemHost;

impl UpdateHost for SystemHost {
    fn spawn_updated(&mut self, launch: &UpdateLaunch) -> io::Result<()> {
        // Dropping Child releases the handle; it neither kills nor waits for it.
        launch.command().spawn().map(drop)
    }

    fn restart_current(
        &mut self,
        original: &Launch,
        restarted: bool,
        before_spawn: &mut dyn FnMut(),
    ) -> Result<i32, Failure> {
        super::after_close_logged(original, restarted, before_spawn)
    }
}

/// The close callback must include the existing bounded native close barrier.
pub fn close_and_launch(
    launch: &UpdateLaunch,
    restarted: bool,
    close: impl FnOnce() -> Result<(), Failure>,
    observe: impl FnMut(UpdateEvent),
) -> Result<i32, Failure> {
    close_and_launch_with(launch, restarted, close, &mut SystemHost, observe)
}

pub fn close_and_launch_with(
    launch: &UpdateLaunch,
    restarted: bool,
    close: impl FnOnce() -> Result<(), Failure>,
    host: &mut impl UpdateHost,
    mut observe: impl FnMut(UpdateEvent),
) -> Result<i32, Failure> {
    close()?;
    observe(UpdateEvent::StartingNew);
    match host.spawn_updated(launch) {
        Ok(()) => Ok(0),
        Err(error) => {
            observe(UpdateEvent::StartFailed(Failure::spawn(&error)));
            host.restart_current(&launch.original, restarted, &mut || {
                observe(UpdateEvent::RestartingCurrent);
            })
        }
    }
}

pub fn start_failure_message(failure: Failure) -> String {
    let mut lines = vec!["新しいバージョンを起動できませんでした".to_owned()];
    match failure {
        Failure::Spawn { kind, code } | Failure::Wait { kind, code } => match kind {
            io::ErrorKind::NotFound => lines.push("OpenUTの実行ファイルが見つかりません".into()),
            io::ErrorKind::PermissionDenied => {
                lines.push("OpenUTの実行ファイルへのアクセスが拒否されました".into());
            }
            _ => {
                if let Some(code) = code {
                    lines.push(format!("エラーコード {code}"));
                }
            }
        },
        Failure::CloseTimedOut => lines.push("ドングルとの接続を閉じられませんでした".into()),
    }
    lines.push("いまのバージョンで起動し直します".into());
    lines.join("\n")
}

pub fn early_error_message(console_line: &str) -> String {
    format!(
        "OpenUT {}を起動できませんでした\n{console_line}\n前のバージョンは前のフォルダーに残っています。\nそのOpenUT.exeを開くと、前のバージョンを使えます",
        crate::VERSION
    )
}

pub fn notify_early_error_with(
    marker: Option<&OsStr>,
    console_line: &str,
    mut show: impl FnMut(&str),
) -> bool {
    if updated_from(marker).is_none() {
        return false;
    }
    show(&early_error_message(console_line));
    true
}

#[cfg(windows)]
pub fn show_early_error(console_line: &str) -> bool {
    notify_early_error_with(
        std::env::var_os(UPDATED_FROM_ENV).as_deref(),
        console_line,
        super::show_dialog,
    )
}

#[cfg(test)]
mod tests;
