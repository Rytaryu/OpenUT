#[cfg(windows)]
mod desktop;
#[cfg(any(windows, test))]
mod exit;
#[cfg(any(windows, test))]
mod icons;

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
mod text;
#[cfg(any(windows, test))]
mod view;
#[cfg(any(windows, test))]
mod window_frame;

#[cfg(windows)]
pub(crate) fn run_desktop_report(
    launch: openut::autostart::DesktopLaunch,
    instance: &openut::single_instance::DesktopGuard,
) -> openut::early_error::DesktopOutcome {
    desktop::run(launch, instance)
}

#[cfg(windows)]
pub(crate) fn run_integrated_report(
    options: openut::run::RunOptions,
    instance: &openut::single_instance::DesktopGuard,
) -> openut::early_error::DesktopOutcome {
    desktop::run_integrated(options, instance)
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
        Err("ウィンドウの試作は Windows で実行してください。".to_owned())
    }
}
