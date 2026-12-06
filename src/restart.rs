//! Restart only after the caller has closed every runtime resource.

pub mod desktop;
pub mod foreground;
pub mod update;

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use openut_runtime::exit::{Restart, RestartFailure, RestartInput, RestartOutput};

pub const RESTARTED_ENV: &str = "OPENUT_RESTARTED";

/// The original launch, captured before the running application can change it.
/// This deliberately has no Debug implementation: paths and arguments are private.
#[derive(Clone)]
pub struct Launch {
    executable: PathBuf,
    arguments: Vec<OsString>,
    directory: PathBuf,
    generation: u64,
}

impl Launch {
    pub fn capture() -> io::Result<Self> {
        Ok(Self {
            executable: std::env::current_exe()?,
            arguments: std::env::args_os().skip(1).collect(),
            directory: std::env::current_dir()?,
            generation: 1,
        })
    }

    pub fn from_parts(executable: PathBuf, arguments: Vec<OsString>, directory: PathBuf) -> Self {
        Self {
            executable,
            arguments,
            directory,
            generation: 1,
        }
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

    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.executable);
        command
            .args(&self.arguments)
            .current_dir(&self.directory)
            .env_remove(update::UPDATED_FROM_ENV)
            .env(RESTARTED_ENV, self.generation.to_string())
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        command
    }
}

pub fn is_restarted() -> bool {
    std::env::var_os(RESTARTED_ENV).is_some()
}

/// A present but malformed marker is still a restarted launch, without reusable identity.
pub fn current_generation() -> Option<u64> {
    parse_generation(std::env::var_os(RESTARTED_ENV).as_deref())
}

pub fn next_generation() -> Option<u64> {
    match std::env::var_os(RESTARTED_ENV) {
        None => Some(1),
        Some(value) => parse_generation(Some(&value))?.checked_add(1),
    }
}

fn parse_generation(value: Option<&std::ffi::OsStr>) -> Option<u64> {
    let text = value?.to_str()?;
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse::<u64>().ok().filter(|value| *value > 0)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    CloseTimedOut,
    Spawn {
        kind: io::ErrorKind,
        code: Option<i32>,
    },
    Wait {
        kind: io::ErrorKind,
        code: Option<i32>,
    },
}

impl Failure {
    pub fn spawn(error: &io::Error) -> Self {
        Self::Spawn {
            kind: error.kind(),
            code: error.raw_os_error(),
        }
    }

    fn wait(error: &io::Error) -> Self {
        Self::Wait {
            kind: error.kind(),
            code: error.raw_os_error(),
        }
    }

    /// The approved message contains neither paths nor the OS error's free text.
    pub fn message(self) -> String {
        let mut lines = vec!["OpenUTを再起動できませんでした".to_owned()];
        match self {
            Self::CloseTimedOut => lines.push("ドングルとの接続を閉じられませんでした".into()),
            Self::Spawn { kind, code } | Self::Wait { kind, code } => match kind {
                io::ErrorKind::NotFound => {
                    lines.push("OpenUTの実行ファイルが見つかりません".into());
                }
                io::ErrorKind::PermissionDenied => {
                    lines.push("OpenUTの実行ファイルへのアクセスが拒否されました".into());
                }
                _ => {
                    if let Some(code) = code {
                        lines.push(format!("エラーコード {code}"));
                    }
                }
            },
        }
        lines.push("OpenUTをもう一度起動してください".into());
        lines.join("\n")
    }

    pub fn notify_with(self, mut show: impl FnMut(&str)) {
        show(&self.message());
    }
}

/// The process boundary stays replaceable for tests of ordering and failures.
pub trait ProcessHost {
    type Child;

    fn spawn(&mut self, launch: &Launch) -> io::Result<Self::Child>;
    /// Grant before the child's startup gate is released, on every generation.
    fn allow_foreground(&mut self, _child: &Self::Child) {}
    fn wait(&mut self, child: &mut Self::Child) -> io::Result<i32>;
}

#[derive(Default)]
struct SystemHost {
    #[cfg(windows)]
    ready: Option<foreground::Ready>,
}

impl ProcessHost for SystemHost {
    type Child = Child;

    fn spawn(&mut self, launch: &Launch) -> io::Result<Child> {
        let mut command = launch.command();
        #[cfg(windows)]
        {
            self.ready = foreground::Ready::create(launch.generation);
            foreground::configure_child(&mut command, self.ready.as_ref());
        }
        command.spawn()
    }

    fn allow_foreground(&mut self, child: &Child) {
        #[cfg(windows)]
        foreground::release_child(child.id(), self.ready.as_ref());
        #[cfg(not(windows))]
        let _ = child;
    }

    fn wait(&mut self, child: &mut Child) -> io::Result<i32> {
        let result = child.wait().map(|status| status.code().unwrap_or(1));
        #[cfg(windows)]
        if !result
            .as_ref()
            .is_err_and(|error| error.kind() == io::ErrorKind::Interrupted)
        {
            self.ready.take();
        }
        result
    }
}

/// The caller must have closed the runtime, writer, recording and SteamVR first.
/// Its console handler must remain installed while this function waits.
pub fn after_close(launch: &Launch, restarted: bool) -> Result<i32, Failure> {
    after_close_logged(launch, restarted, || {})
}

/// `before_spawn` records the restart line and must release its log handle before returning.
pub fn after_close_logged(
    launch: &Launch,
    restarted: bool,
    mut before_spawn: impl FnMut(),
) -> Result<i32, Failure> {
    after_close_with(
        launch,
        restarted,
        &mut SystemHost::default(),
        &mut before_spawn,
    )
}

pub fn after_close_with(
    launch: &Launch,
    restarted: bool,
    host: &mut impl ProcessHost,
    mut before_spawn: impl FnMut(),
) -> Result<i32, Failure> {
    // Resource closing and its deadline are the caller's responsibility. Start
    // this portion at the already-completed close boundary, not a second clock.
    let mut flow = Restart::new(0, restarted);
    let mut output = VecDeque::from(flow.apply(0, RestartInput::Closed));
    let mut spawn_failure = None;
    let mut generation = 1_u64;
    while let Some(next) = output.pop_front() {
        match next {
            RestartOutput::Spawn => {
                before_spawn();
                let mut next_launch = launch.clone();
                next_launch.generation = generation;
                let mut child = match host.spawn(&next_launch) {
                    Ok(child) => child,
                    Err(error) => {
                        spawn_failure = Some(Failure::spawn(&error));
                        output.extend(flow.apply(0, RestartInput::SpawnResult(false)));
                        continue;
                    }
                };
                host.allow_foreground(&child);
                output.extend(flow.apply(0, RestartInput::SpawnResult(true)));
                let code = loop {
                    match host.wait(&mut child) {
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(error) => return Err(Failure::wait(&error)),
                        Ok(code) => break code,
                    }
                };
                output.extend(flow.apply(0, RestartInput::ChildExited(code)));
                generation = generation.checked_add(1).ok_or(Failure::Wait {
                    kind: io::ErrorKind::InvalidInput,
                    code: None,
                })?;
            }
            RestartOutput::Exit(code) => return Ok(code),
            RestartOutput::Failure(reason) => {
                return Err(match reason {
                    RestartFailure::CloseTimedOut => Failure::CloseTimedOut,
                    RestartFailure::SpawnFailed => spawn_failure.unwrap_or(Failure::Spawn {
                        kind: io::ErrorKind::Other,
                        code: None,
                    }),
                });
            }
        }
    }
    Err(Failure::Wait {
        kind: io::ErrorKind::Other,
        code: None,
    })
}

pub fn early_error_message(console_line: &str) -> String {
    format!("OpenUTを再起動できませんでした\n{console_line}")
}

pub fn notify_early_error_with(restarted: bool, console_line: &str, mut show: impl FnMut(&str)) {
    if restarted {
        show(&early_error_message(console_line));
    }
}

#[cfg(windows)]
pub(crate) fn show_dialog(message: &str) {
    rfd::MessageDialog::new()
        .set_title("OpenUT")
        .set_level(rfd::MessageLevel::Error)
        .set_buttons(rfd::MessageButtons::Ok)
        .set_description(message)
        .show();
}

#[cfg(windows)]
pub fn show_failure(failure: Failure) {
    failure.notify_with(show_dialog);
}

#[cfg(windows)]
pub fn show_early_error(restarted: bool, console_line: &str) {
    notify_early_error_with(restarted, console_line, show_dialog);
}

#[cfg(test)]
mod tests;
