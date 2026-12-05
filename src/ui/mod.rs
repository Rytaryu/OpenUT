#[cfg(windows)]
mod desktop;
#[cfg(any(windows, test))]
mod exit;

#[cfg(windows)]
static TRIAL_WINDOW_SHOWN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(windows)]
pub(crate) fn trial_window_was_opened() -> bool {
    TRIAL_WINDOW_SHOWN.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(windows)]
pub(in crate::ui) fn note_trial_window_opened() {
    TRIAL_WINDOW_SHOWN.store(true, std::sync::atomic::Ordering::Relaxed);
}
#[cfg(any(windows, test))]
mod licenses;
#[cfg(any(windows, test))]
mod operation_reason;
#[cfg(any(windows, test))]
mod pairing;
#[cfg(any(windows, test))]
mod power;
#[cfg(all(windows, feature = "ui-probe"))]
mod probe;
#[cfg(any(windows, test))]
mod probe_state;
#[cfg(any(windows, test))]
mod release;
#[cfg(any(windows, test))]
mod setup;
#[cfg(any(windows, test))]
mod style;
#[cfg(any(windows, test))]
mod view;
#[cfg(any(windows, test))]
mod window_frame;

#[cfg(windows)]
pub(crate) fn run_desktop(launch: openut::autostart::DesktopLaunch) -> Result<(), String> {
    desktop::run(launch)
}

#[cfg(windows)]
pub(crate) fn run_integrated(options: openut::run::RunOptions) -> Result<i32, String> {
    TRIAL_WINDOW_SHOWN.store(false, std::sync::atomic::Ordering::Relaxed);
    desktop::run_integrated(options)
}

#[cfg(windows)]
pub(crate) fn attach_parent_console() {
    desktop::attach_parent_console();
}

#[cfg(feature = "ui-probe")]
pub(crate) fn run_probe() -> Result<(), String> {
    #[cfg(windows)]
    {
        probe::run()
    }
    #[cfg(not(windows))]
    {
        Err("ウィンドウとトレイの試作は Windows で実行してください。".to_owned())
    }
}
