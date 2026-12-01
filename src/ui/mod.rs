#[cfg(windows)]
mod desktop;
#[cfg(any(windows, test))]
mod licenses;
#[cfg(all(windows, feature = "ui-probe"))]
mod probe;
#[cfg(any(windows, test))]
mod probe_state;
#[cfg(any(windows, test))]
mod style;
#[cfg(any(windows, test))]
mod view;

#[cfg(windows)]
pub(crate) fn run_desktop() -> Result<(), String> {
    desktop::run()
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
