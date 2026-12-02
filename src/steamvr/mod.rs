//! SteamVR client thread, raw tracking samples, and dashboard overlay access.

#[cfg(any(windows, test))]
pub mod board;
pub mod client;
#[cfg(any(windows, test))]
pub(crate) mod font;
pub(crate) mod image_path;

#[cfg(windows)]
mod ffi;

/// Starts the native SteamVR client. The origin must match the tracker clock.
#[cfg(windows)]
pub fn start(origin: std::time::Instant) -> std::io::Result<client::Client> {
    client::Client::start(origin, ffi::OpenVrBackend::default)
}

/// Connects the log watcher only to an already running SteamVR instance.
#[cfg(windows)]
pub(crate) fn start_watcher(origin: std::time::Instant) -> std::io::Result<client::Client> {
    client::Client::start(origin, ffi::OpenVrBackend::running_only)
}

#[cfg(all(windows, test))]
#[test]
fn links_the_native_client_without_starting_steamvr() {
    let entry: fn(std::time::Instant) -> std::io::Result<client::Client> = start;
    std::hint::black_box(entry);
}
