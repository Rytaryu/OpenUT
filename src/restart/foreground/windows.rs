//! The only native restart foreground and event-handle operations.

use std::ffi::OsString;
use std::os::windows::ffi::OsStrExt;
#[cfg(test)]
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CreateEventW, OpenEventW, SYNCHRONIZATION_SYNCHRONIZE, SetEvent, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx,
    GetForegroundWindow, SetForegroundWindow,
};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

use super::{Activation, ActivationResult, READY_ENV, SUPERVISOR_ENV, WindowHost};

pub(crate) struct Ready {
    handle: OwnedHandle,
    name: OsString,
}

impl Ready {
    #[allow(unsafe_code)]
    pub(crate) fn create(generation: u64) -> Option<Self> {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_nanos();
        let name = OsString::from(format!(
            "{}{}",
            event_prefix(std::process::id(), generation),
            nonce,
        ));
        let wide = terminated(&name)?;
        // SAFETY: the terminated name lives through the call; null attributes
        // select the creator's default ACL and a non-inheritable event handle.
        let raw = unsafe { CreateEventW(std::ptr::null(), 1, 0, wide.as_ptr()) };
        if raw.is_null() {
            eprintln!("restart: foreground gate unavailable");
            return None;
        }
        // SAFETY: CreateEventW returned an owned, non-null handle. OwnedHandle
        // closes it once, on spawn/wait failure or after this child's exit.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        // SAFETY: GetLastError has no pointer or lifetime preconditions.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            eprintln!("restart: foreground gate collision");
            return None;
        }
        Some(Self { handle, name })
    }

    #[allow(unsafe_code)]
    fn signal(&self) {
        // SAFETY: this owned event handle remains open through the call.
        let released = unsafe { SetEvent(self.handle.as_raw_handle()) } != 0;
        eprintln!("restart: foreground gate released={released}");
    }
}

pub(crate) fn configure_child(command: &mut Command, ready: Option<&Ready>) {
    command
        .env(SUPERVISOR_ENV, std::process::id().to_string())
        .env_remove(READY_ENV);
    if let Some(ready) = ready {
        command.env(READY_ENV, &ready.name);
    }
}

pub(crate) fn release_child(pid: u32, ready: Option<&Ready>) {
    let granted = super::release_with(
        || allow(pid),
        || {
            if let Some(ready) = ready {
                ready.signal();
            }
        },
    );
    eprintln!("restart: foreground grant to replacement={granted}");
}

/// Called while the user's restart dialog still owns the foreground window.
pub fn prepare_restart() {
    let parent = super::supervisor(std::env::var_os(SUPERVISOR_ENV).as_deref());
    if let Some(granted) =
        super::prepare_with(super::super::current_generation().is_some(), parent, allow)
    {
        eprintln!("restart: foreground grant to supervisor={granted}");
    }
}

/// Wait before creating any window, never while a native message loop is live.
pub fn startup() -> Activation {
    let restarted = super::super::is_restarted();
    Activation::new(restarted, !restarted || wait_ready())
}

#[allow(unsafe_code)]
fn allow(pid: u32) -> bool {
    // SAFETY: the scalar PID is the active child or the explicitly marked
    // supervisor. Neither zero nor ASFW_ANY is passed by these entry points.
    unsafe { AllowSetForegroundWindow(pid) != 0 }
}

fn event_prefix(parent: u32, generation: u64) -> String {
    format!("Local\\OpenUT-Restart-Foreground-{parent}-{generation}-")
}

fn terminated(name: &std::ffi::OsStr) -> Option<Vec<u16>> {
    let mut wide: Vec<_> = name.encode_wide().collect();
    if wide.is_empty() || wide.len() >= 260 || wide.contains(&0) {
        return None;
    }
    wide.push(0);
    Some(wide)
}

fn wait_ready() -> bool {
    let Some((parent, generation, name)) =
        super::supervisor(std::env::var_os(SUPERVISOR_ENV).as_deref())
            .zip(super::super::current_generation())
            .zip(std::env::var_os(READY_ENV))
            .map(|((parent, generation), name)| (parent, generation, name))
    else {
        eprintln!("restart: foreground gate missing");
        return false;
    };
    if !name
        .to_str()
        .is_some_and(|name| name.starts_with(&event_prefix(parent, generation)))
    {
        eprintln!("restart: foreground gate invalid");
        return false;
    }
    let ready = wait_named(&name, openut_runtime::exit::RESTART_CLOSE_MS as u32);
    eprintln!("restart: foreground gate ready={ready}");
    ready
}

#[allow(unsafe_code)]
fn wait_named(name: &std::ffi::OsStr, timeout_ms: u32) -> bool {
    let Some(wide) = terminated(name) else {
        return false;
    };
    // SAFETY: the name is terminated and live. Request only wait access, with
    // no inheritance; the supervisor retains its handle until this child exits.
    let raw = unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, 0, wide.as_ptr()) };
    if raw.is_null() {
        return false;
    }
    // SAFETY: OpenEventW returned an owned handle; RAII keeps it live for wait.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    // SAFETY: the owned event cannot close during this bounded wait. startup()
    // calls this before creating a desktop/event loop, so no messages are starved.
    unsafe { WaitForSingleObject(handle.as_raw_handle(), timeout_ms) == WAIT_OBJECT_0 }
}

struct NativeWindow<'a>(&'a winit::window::Window);

fn hwnd(window: &winit::window::Window) -> Option<HWND> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as HWND),
        _ => None,
    }
}

impl WindowHost for NativeWindow<'_> {
    #[allow(unsafe_code)]
    fn activate(&mut self) -> bool {
        let Some(handle) = hwnd(self.0) else {
            return false;
        };
        // SAFETY: the handle is borrowed from this live winit window on its UI
        // thread, and is used only during this call. Honor the OS return value.
        unsafe { GetForegroundWindow() == handle || SetForegroundWindow(handle) != 0 }
    }

    #[allow(unsafe_code)]
    fn request_attention(&mut self) {
        let Some(handle) = hwnd(self.0) else {
            return;
        };
        let flash = FLASHWINFO {
            cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
            hwnd: handle,
            dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
            uCount: 0,
            dwTimeout: 0,
        };
        // SAFETY: the struct and the borrowed live window outlive this call.
        // FlashWindowEx reports prior activation, not success, so do not treat
        // its BOOL as a success code. It never raises or makes the window topmost.
        unsafe {
            FlashWindowEx(&flash);
        }
    }
}

impl Activation {
    pub fn show(&mut self, window: &winit::window::Window) -> Option<ActivationResult> {
        if window.is_visible() == Some(false) {
            return None;
        }
        let result = self.apply(&mut NativeWindow(window));
        if let Some(result) = result {
            eprintln!("restart: foreground activation={result:?}");
        }
        result
    }
}

/// Reuse the restart boundary for a single activation requested by another
/// desktop invocation. Restoration remains the caller's responsibility.
pub fn activate_window(window: &winit::window::Window) -> Option<ActivationResult> {
    Activation::new(true, true).show(window)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_gate_remains_open_until_release_and_opens_only_for_this_generation() {
        let ready = Ready::create(73).expect("a fresh local test event");
        assert!(!wait_named(&ready.name, 0));
        ready.signal();
        assert!(wait_named(&ready.name, 0));
        let name = ready.name.clone();
        drop(ready);
        assert!(!wait_named(&name, 0));
        assert!(
            name.to_str()
                .unwrap()
                .starts_with(&event_prefix(std::process::id(), 73))
        );
    }

    #[test]
    fn native_gate_rejects_invalid_names_without_waiting() {
        assert_eq!(terminated(std::ffi::OsStr::new("")), None);
        assert_eq!(terminated(&OsString::from_wide(&[65, 0, 66])), None);
        assert_eq!(terminated(std::ffi::OsStr::new(&"x".repeat(260))), None);
    }
}
