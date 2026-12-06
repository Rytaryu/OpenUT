//! Visible failures for desktop launches, independent of the native dialog and exit.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DesktopEnd {
    #[default]
    RuntimeFinished,
    UserQuit,
    Restart,
    Update,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DesktopState {
    pub window_opened: bool,
    pub end: DesktopEnd,
}

pub struct DesktopOutcome {
    pub result: Result<i32, String>,
    pub state: DesktopState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Scene {
    Arguments,
    RemovedTry,
    Desktop,
    Subcommand,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Context {
    pub scene: Scene,
    pub autostart: bool,
    pub desktop: DesktopState,
    pub restarted: bool,
    pub updated: bool,
}

/// Apply release.md 1.9 in one place. A current explicit exit choice belongs to
/// its existing close/restart/update notification, even in a relaunched process.
pub fn message(context: Context, console_line: &str) -> Option<String> {
    if context.desktop.end != DesktopEnd::RuntimeFinished {
        return None;
    }
    if !context.desktop.window_opened {
        if context.updated {
            return Some(crate::restart::update::early_error_message(console_line));
        }
        if context.restarted {
            return Some(crate::restart::early_error_message(console_line));
        }
    }
    match context.scene {
        Scene::RemovedTry => Some(console_line.to_owned()),
        Scene::Arguments => Some(format!("起動の引数が正しくありません\n{console_line}")),
        Scene::Desktop if context.autostart && !context.desktop.window_opened => None,
        Scene::Desktop => {
            if console_line == crate::paths::TrackerNamesLoadNotice::Busy.message() {
                Some(console_line.to_owned())
            } else {
                Some(format!("エラーのため、OpenUTを終了します\n{console_line}"))
            }
        }
        Scene::Subcommand => None,
    }
}

/// Native dialogs are synchronous. Keep the exit behind their return boundary;
/// tests supply a fake exit instead of terminating the test process.
pub fn finish_with<T>(
    context: Context,
    console_line: &str,
    mut show: impl FnMut(&str),
    exit: impl FnOnce() -> T,
) -> T {
    if let Some(message) = message(context, console_line) {
        show(&message);
    }
    exit()
}

/// Native cleanup errors are fixed text. Never forward OS error details to the
/// application log, including after a user choice suppresses the dialog.
pub fn native_cleanup_with<E>(
    result: Result<(), E>,
    record: impl FnOnce(&str),
) -> Result<(), String> {
    result.map_err(|_| {
        let line = "ウィンドウとトレイの処理が途中で終了しました。";
        record(line);
        line.to_owned()
    })
}

#[cfg(windows)]
pub fn native_cleanup<E>(result: Result<(), E>) -> Result<(), String> {
    native_cleanup_with(result, |line| {
        crate::run::AppLog::open().write(format_args!("{line}"))
    })
}

#[cfg(windows)]
pub fn show(message: &str) {
    crate::restart::show_dialog(message);
}

#[cfg(test)]
mod tests;
