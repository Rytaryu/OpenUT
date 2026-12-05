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

#[cfg(all(windows, feature = "unverified-commands"))]
pub(in crate::ui) fn note_trial_window_opened() {
    TRIAL_WINDOW_SHOWN.store(true, std::sync::atomic::Ordering::Relaxed);
}
#[cfg(any(windows, test))]
mod licenses;
#[cfg(all(any(windows, test), feature = "unverified-commands"))]
mod operation_reason;
#[cfg(all(any(windows, test), feature = "unverified-commands"))]
mod pairing;
#[cfg(all(any(windows, test), feature = "unverified-commands"))]
mod power;
#[cfg(all(windows, feature = "ui-probe"))]
mod probe;
#[cfg(any(windows, test))]
mod probe_state;
#[cfg(all(any(windows, test), feature = "unverified-commands"))]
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

#[cfg(all(windows, feature = "unverified-commands"))]
pub(crate) fn run_trial(options: openut::run::RunOptions) -> Result<i32, String> {
    TRIAL_WINDOW_SHOWN.store(false, std::sync::atomic::Ordering::Relaxed);
    desktop::run_trial(options)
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
