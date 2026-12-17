//! SteamVR client thread, raw tracking samples, and dashboard overlay access.

#[cfg(any(windows, test))]
pub mod board;
pub mod client;
#[cfg(any(windows, test))]
pub(crate) mod font;
pub(crate) mod image_path;

#[cfg(windows)]
mod ffi;

/// Opens only the read-only background interface used by pose comparison.
#[cfg(windows)]
pub(crate) fn pose_compare_backend() -> Result<impl crate::pose_compare::sample::Backend, String> {
    ffi::ComparisonBackend::connect()
}

/// Joins an already running SteamVR instance, retrying while it is absent.
/// The origin must match the tracker clock.
#[cfg(windows)]
pub fn start(origin: std::time::Instant) -> std::io::Result<client::Client> {
    client::Client::start(origin, ffi::OpenVrBackend::running_only)
}

/// One native read serves estimation and motion collection.
#[cfg(windows)]
pub(crate) fn start_with_estimation(
    origin: std::time::Instant,
    motion: Option<crate::run::motion::ClientProducer>,
    estimate_enabled: bool,
) -> std::io::Result<client::Client> {
    client::Client::start_with_estimation(
        origin,
        ffi::OpenVrBackend::running_only,
        motion,
        estimate_enabled,
    )
}

/// Connects the log watcher only to an already running SteamVR instance.
#[cfg(windows)]
pub(crate) fn start_watcher(origin: std::time::Instant) -> std::io::Result<client::Client> {
    client::Client::start(origin, ffi::OpenVrBackend::running_only)
}

/// Keep runtime initialization behind the same check on every connection attempt.
#[cfg(any(windows, test))]
fn connect_running<T>(
    server_running: Option<bool>,
    initialize: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    if server_running != Some(true) {
        return Err("SteamVR server is not running or could not be checked".to_owned());
    }
    initialize()
}

#[cfg(all(windows, test))]
#[test]
fn links_the_native_client_without_starting_steamvr() {
    let entry: fn(std::time::Instant) -> std::io::Result<client::Client> = start;
    std::hint::black_box(entry);
}
