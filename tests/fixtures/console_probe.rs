//! Standalone Windows console fixture, compiled only by the registration test.
//! This file is not linked into OpenUT or the SteamVR driver.

use std::ffi::c_void;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetConsoleWindow() -> *mut c_void;
}

fn main() {
    // SAFETY: GetConsoleWindow takes no arguments and returns a borrowed handle.
    // We only compare it with null, without dereferencing or closing it.
    let attached = unsafe { !GetConsoleWindow().is_null() };
    std::process::exit(if attached { 73 } else { 0 });
}
