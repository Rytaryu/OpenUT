//! A version change starts the verified installer without waiting for it.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use super::{Failure, Launch, RESTARTED_ENV};

pub const UPDATED_FROM_ENV: &str = "OPENUT_UPDATED_FROM";

struct Startup {
    previous_version: Option<String>,
    arguments: Vec<OsString>,
}

static STARTUP: OnceLock<Startup> = OnceLock::new();

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartupError {
    InvalidArguments,
    AlreadyInitialized,
}

pub fn updated_from(value: Option<&OsStr>) -> Option<&str> {
    let text = value?.to_str()?;
    semver::Version::parse(text).ok().map(|_| text)
}

pub fn is_updated() -> bool {
    STARTUP
        .get()
        .is_some_and(|startup| startup.previous_version.is_some())
}

/// Consume the installer-only marker before capturing any restart arguments.
/// The old environment variable is deliberately not consulted.
pub fn initialize_startup(arguments: Vec<OsString>) -> Result<Vec<OsString>, StartupError> {
    let startup = parse_startup(arguments).map_err(|()| StartupError::InvalidArguments)?;
    let arguments = startup.arguments.clone();
    STARTUP
        .set(startup)
        .map_err(|_| StartupError::AlreadyInitialized)?;
    Ok(arguments)
}

fn parse_startup(arguments: Vec<OsString>) -> Result<Startup, ()> {
    let mut filtered = Vec::with_capacity(arguments.len());
    let mut previous_version = None;
    let mut seen = false;
    let mut values = arguments.into_iter();
    while let Some(argument) = values.next() {
        if argument == "--config" {
            // A configuration operand is data, even if it looks like a marker.
            // Keep the pair intact for the normal CLI validator to reject it.
            filtered.push(argument);
            filtered.push(values.next().ok_or(())?);
        } else if argument == "--updated-from" {
            if seen {
                return Err(());
            }
            seen = true;
            let value = values.next().ok_or(())?;
            if value.to_str().is_some_and(|value| value.starts_with("--")) {
                return Err(());
            }
            previous_version = updated_from(Some(&value)).map(str::to_owned);
        } else {
            filtered.push(argument);
        }
    }
    if seen && filtered.iter().any(|argument| argument == "--log-watch") {
        return Err(());
    }
    Ok(Startup {
        previous_version,
        arguments: filtered,
    })
}

pub(super) fn restart_arguments() -> Vec<OsString> {
    STARTUP.get().map_or_else(
        || std::env::args_os().skip(1).collect(),
        |startup| startup.arguments.clone(),
    )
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
    pub fn new(
        original: &Launch,
        installer: &Path,
        previous_version: &str,
        version: &str,
    ) -> io::Result<Self> {
        let directory = installer.parent().filter(|path| path.is_absolute());
        if directory.is_none()
            || !installer.is_absolute()
            || !original.directory().is_absolute()
            || semver::Version::parse(previous_version).is_err()
            || semver::Version::parse(version).is_err()
            || installer.file_name().and_then(OsStr::to_str)
                != Some(format!("OpenUT-{version}-windows-x64-setup.exe").as_str())
        {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let directory = directory.ok_or(io::ErrorKind::InvalidInput)?;
        let mut arguments: Vec<OsString> = ["/SILENT", "/NOCANCEL", "/NORESTART", "/SP-"]
            .into_iter()
            .map(OsString::from)
            .collect();
        let mut log = OsString::from("/LOG=");
        log.push(directory.join(format!("setup-{version}.log")));
        arguments.push(log);
        arguments.push(format!("/OPENUTUPDATE={previous_version}").into());
        let mut original_arguments = original.arguments().iter();
        let mut seen_autostart = false;
        let mut seen_config = false;
        let mut seen_record = false;
        while let Some(argument) = original_arguments.next() {
            if argument == "--autostart" && !seen_autostart {
                seen_autostart = true;
                arguments.push("/OPENUTAUTOSTART=1".into());
            } else if argument == "--record" && !seen_record {
                // Recording is unconditional after REC-2; do not copy this legacy flag.
                seen_record = true;
            } else if argument == "--config" && !seen_config {
                seen_config = true;
                let value = original_arguments
                    .next()
                    .filter(|value| !value.is_empty())
                    .ok_or(io::ErrorKind::InvalidInput)?;
                let path = Path::new(value);
                let absolute = if path.is_absolute() {
                    path.to_owned()
                } else {
                    original.directory().join(path)
                };
                if !absolute.is_absolute() {
                    return Err(io::Error::from(io::ErrorKind::InvalidInput));
                }
                let mut value = OsString::from("/OPENUTCONFIG=");
                value.push(absolute);
                arguments.push(value);
            } else {
                return Err(io::Error::from(io::ErrorKind::InvalidInput));
            }
        }
        Ok(Self {
            original: original.clone(),
            executable: installer.to_owned(),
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
            .env_remove(UPDATED_FROM_ENV)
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
    original: &Launch,
    launch: io::Result<UpdateLaunch>,
    restarted: bool,
    close: impl FnOnce() -> Result<(), Failure>,
    observe: impl FnMut(UpdateEvent),
) -> Result<i32, Failure> {
    close_and_launch_planned_with(original, launch, restarted, close, &mut SystemHost, observe)
}

fn close_and_launch_planned_with(
    original: &Launch,
    launch: io::Result<UpdateLaunch>,
    restarted: bool,
    close: impl FnOnce() -> Result<(), Failure>,
    host: &mut impl UpdateHost,
    mut observe: impl FnMut(UpdateEvent),
) -> Result<i32, Failure> {
    match launch {
        Ok(launch) => close_and_launch_with(&launch, restarted, close, host, observe),
        Err(error) => {
            close()?;
            restart_after_failure(
                original,
                restarted,
                Failure::spawn(&error),
                host,
                &mut observe,
            )
        }
    }
}

fn restart_after_failure(
    original: &Launch,
    restarted: bool,
    failure: Failure,
    host: &mut impl UpdateHost,
    observe: &mut impl FnMut(UpdateEvent),
) -> Result<i32, Failure> {
    observe(UpdateEvent::StartFailed(failure));
    host.restart_current(original, restarted, &mut || {
        observe(UpdateEvent::RestartingCurrent)
    })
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
        Err(error) => restart_after_failure(
            &launch.original,
            restarted,
            Failure::spawn(&error),
            host,
            &mut observe,
        ),
    }
}

pub fn start_failure_message(failure: Failure) -> String {
    let mut lines = vec!["インストーラーを起動できませんでした".to_owned()];
    match failure {
        Failure::Spawn { kind, code } | Failure::Wait { kind, code } => match kind {
            io::ErrorKind::NotFound => lines.push("インストーラーが見つかりません".into()),
            io::ErrorKind::PermissionDenied => {
                lines.push("インストーラーへのアクセスが拒否されました".into());
            }
            _ => {
                if let Some(code) = code {
                    lines.push(format!("エラーコード {code}"));
                }
            }
        },
        Failure::CloseTimedOut => lines.push("ドングルとの接続を閉じられませんでした".into()),
    }
    lines.push("いまのバージョンで再起動します".into());
    lines.join("\n")
}

pub fn early_error_message(console_line: &str) -> String {
    format!(
        "OpenUT {}を起動できませんでした\n{console_line}\n前のバージョンのインストーラーを開くと、前のバージョンを使えます",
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
        STARTUP
            .get()
            .and_then(|startup| startup.previous_version.as_deref())
            .map(OsStr::new),
        console_line,
        super::show_dialog,
    )
}

#[cfg(test)]
mod tests;
