use std::process::ExitCode;

mod cli;
#[cfg(any(windows, feature = "ui-probe", test))]
mod ui;

fn main() -> ExitCode {
    let args = std::env::args_os().skip(1);
    #[cfg(windows)]
    let args = {
        let mut args = args.peekable();
        if args.peek().is_none() {
            return desktop();
        }
        args
    };
    match cli::dispatch(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn desktop() -> ExitCode {
    match ui::run_desktop() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            rfd::MessageDialog::new()
                .set_title("OpenUT")
                .set_level(rfd::MessageLevel::Error)
                .set_description(error)
                .show();
            ExitCode::FAILURE
        }
    }
}
