#[cfg(windows)]
mod probe;
#[cfg(any(windows, test))]
mod probe_state;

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
