use std::io;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler};

static INSTALLED: AtomicBool = AtomicBool::new(false);
static REQUESTED: AtomicBool = AtomicBool::new(false);

pub(super) struct ConsoleStop {
    installed: bool,
}

impl ConsoleStop {
    pub(super) fn for_desktop(desktop: bool) -> io::Result<Self> {
        Ok(Self {
            installed: install_console_handler(desktop, Self::register)?,
        })
    }

    fn register() -> io::Result<()> {
        if INSTALLED.swap(true, Ordering::AcqRel) {
            return Err(io::Error::other(
                "console stop handler is already registered",
            ));
        }
        REQUESTED.store(false, Ordering::Relaxed);
        if let Err(error) = set_installed(true) {
            INSTALLED.store(false, Ordering::Release);
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn requested(&self) -> bool {
        self.installed && REQUESTED.load(Ordering::Relaxed)
    }
}

impl Drop for ConsoleStop {
    fn drop(&mut self) {
        if self.installed && set_installed(false).is_ok() {
            INSTALLED.store(false, Ordering::Release);
        }
    }
}

fn install_console_handler(
    desktop: bool,
    install: impl FnOnce() -> io::Result<()>,
) -> io::Result<bool> {
    if desktop {
        return Ok(false);
    }
    install()?;
    Ok(true)
}

extern "system" fn handle(signal: u32) -> i32 {
    if matches!(signal, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
        REQUESTED.store(true, Ordering::Relaxed);
        1
    } else {
        0
    }
}

#[allow(unsafe_code)]
fn set_installed(install: bool) -> io::Result<()> {
    // SAFETY: the callback has the required ABI and static lifetime. It only sets
    // an atomic flag, so the OS may invoke it from a separate thread.
    if unsafe { SetConsoleCtrlHandler(Some(handle), i32::from(install)) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn ctrl_c_and_break_request_orderly_shutdown() {
    for signal in [CTRL_C_EVENT, CTRL_BREAK_EVENT] {
        REQUESTED.store(false, Ordering::Relaxed);
        assert_eq!(handle(signal), 1);
        assert!(REQUESTED.load(Ordering::Relaxed));
    }
    REQUESTED.store(false, Ordering::Relaxed);
    assert_eq!(handle(u32::MAX), 0);
    assert!(!REQUESTED.load(Ordering::Relaxed));
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn desktop_does_not_call_the_console_installer() {
        assert!(
            !install_console_handler(true, || {
                panic!("desktop startup and restart must not install a console handler")
            })
            .unwrap()
        );
        let guard = ConsoleStop::for_desktop(true).unwrap();
        assert!(!guard.requested());
        drop(guard);
    }

    #[test]
    fn console_installs_once_and_propagates_the_installer_failure() {
        let calls = Cell::new(0);
        assert!(
            install_console_handler(false, || {
                calls.set(calls.get() + 1);
                Ok(())
            })
            .unwrap()
        );
        assert_eq!(calls.get(), 1);
        let result = install_console_handler(false, || {
            calls.set(calls.get() + 1);
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        });
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(calls.get(), 2);
    }
}
