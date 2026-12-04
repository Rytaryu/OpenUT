use std::process::ExitCode;

mod cli;
#[cfg(any(windows, feature = "ui-probe", test))]
mod ui;

fn main() -> ExitCode {
    let args = std::env::args_os().skip(1);
    #[cfg(windows)]
    let args = {
        let mut args = args.peekable();
        match cli::desktop_request(&mut args) {
            Ok(Some(launch)) => return desktop(launch),
            Ok(None) => {}
            Err(error) => {
                eprintln!("{error}");
                openut::restart::show_early_error(openut::restart::is_restarted(), &error);
                return ExitCode::FAILURE;
            }
        }
        args
    };
    match cli::dispatch(args) {
        Ok(0) => ExitCode::SUCCESS,
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("{error}");
            #[cfg(windows)]
            if !ui::trial_window_was_opened() {
                openut::restart::show_early_error(openut::restart::is_restarted(), &error);
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn desktop(launch: openut::autostart::DesktopLaunch) -> ExitCode {
    match ui::run_desktop(launch) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            if launch.opens_on_status(false, true) {
                rfd::MessageDialog::new()
                    .set_title("OpenUT")
                    .set_level(rfd::MessageLevel::Error)
                    .set_description(error)
                    .show();
            } else {
                eprintln!("{error}");
            }
            ExitCode::FAILURE
        }
    }
}
