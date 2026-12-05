#![cfg_attr(windows, windows_subsystem = "windows")]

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
                ui::attach_parent_console();
                eprintln!("{error}");
                show_early_error(&error);
                return ExitCode::FAILURE;
            }
        }
        args
    };
    #[cfg(windows)]
    ui::attach_parent_console();
    match cli::dispatch(args) {
        Ok(0) => ExitCode::SUCCESS,
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("{error}");
            #[cfg(windows)]
            if !ui::trial_window_was_opened() {
                show_early_error(&error);
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn desktop(request: cli::DesktopRequest) -> ExitCode {
    let background =
        matches!(&request, cli::DesktopRequest::Integrated(options) if options.autostart);
    let result = match request {
        cli::DesktopRequest::Integrated(options) => ui::run_integrated(options),
        cli::DesktopRequest::LogWatch => {
            ui::run_desktop(openut::autostart::DesktopLaunch::Manual).map(|()| 0)
        }
    };
    match result {
        Ok(0) => ExitCode::SUCCESS,
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("{error}");
            if !ui::trial_window_was_opened()
                && (!background || openut::restart::update::is_updated())
            {
                show_early_error(&error);
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
fn show_early_error(error: &str) {
    if !openut::restart::update::show_early_error(error) {
        openut::restart::show_early_error(openut::restart::is_restarted(), error);
    }
}
