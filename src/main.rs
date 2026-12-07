#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;

#[cfg(windows)]
mod app_id_windows;
mod cli;
#[cfg(any(windows, feature = "ui-probe", test))]
mod ui;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    #[cfg(windows)]
    let args = if cli::is_desktop_arguments(args.first().map(std::ffi::OsString::as_os_str)) {
        match openut::restart::update::initialize_startup(args) {
            Ok(args) => args,
            Err(_) => {
                ui::attach_parent_console();
                eprintln!("{}", cli::DESKTOP_USAGE);
                return failure_exit(
                    cli::argument_error(cli::DESKTOP_USAGE.to_owned()),
                    Default::default(),
                    false,
                );
            }
        }
    } else {
        args
    };
    #[cfg(windows)]
    if openut::restart::update::is_updated()
        && let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty())
    {
        openut::update::install_io::cleanup_after_update(
            &std::path::PathBuf::from(local)
                .join("OpenUT")
                .join("updates"),
        );
    }
    let args = args.into_iter();
    #[cfg(windows)]
    let args = {
        let mut args = args.peekable();
        let request = cli::desktop_request(&mut args);
        if let Ok(request) = &request
            && request.is_some()
            && cli::use_process_app_id(request.as_ref(), openut::installer_io::is_installed())
            && let Err(error) = app_id_windows::set_process_id()
        {
            eprintln!(
                "OpenUT の通知とタスクバーの識別子を設定できませんでした（エラーコード 0x{:08X}）。",
                error.code().0 as u32
            );
        }
        match request {
            Ok(Some(launch)) => return desktop(launch),
            Ok(None) => {}
            Err(error) => {
                ui::attach_parent_console();
                eprintln!("{error}");
                return failure_exit(cli::argument_error(error), Default::default(), false);
            }
        }
        args
    };
    #[cfg(windows)]
    ui::attach_parent_console();
    match cli::dispatch_checked(args) {
        Ok(0) => ExitCode::SUCCESS,
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("{}", error.line);
            #[cfg(windows)]
            {
                failure_exit(error, Default::default(), false)
            }
            #[cfg(not(windows))]
            {
                let _scene = error.scene;
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(windows)]
fn desktop(request: cli::DesktopRequest) -> ExitCode {
    let background =
        matches!(&request, cli::DesktopRequest::Integrated(options) if options.autostart);
    let result = match request {
        cli::DesktopRequest::Integrated(options) => ui::run_integrated_report(options),
        cli::DesktopRequest::LogWatch => {
            ui::run_desktop_report(openut::autostart::DesktopLaunch::Manual)
        }
    };
    match result.result {
        Ok(0) => ExitCode::SUCCESS,
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("{error}");
            failure_exit(
                cli::CommandError {
                    scene: openut::early_error::Scene::Desktop,
                    line: error,
                },
                result.state,
                background,
            )
        }
    }
}

#[cfg(windows)]
fn failure_exit(
    error: cli::CommandError,
    desktop: openut::early_error::DesktopState,
    autostart: bool,
) -> ExitCode {
    openut::early_error::finish_with(
        openut::early_error::Context {
            scene: error.scene,
            autostart,
            desktop,
            restarted: openut::restart::is_restarted(),
            updated: openut::restart::update::is_updated(),
        },
        &error.line,
        openut::early_error::show,
        || ExitCode::FAILURE,
    )
}
