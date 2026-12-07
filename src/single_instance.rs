//! Desktop admission and activation decisions, separate from native event IO.

use std::ffi::{OsStr, OsString};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{DesktopGuard, Listener, enter};

pub const EVENT_NAME: &str = r"Local\OpenUT-Desktop";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventState {
    Created,
    Existing,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartupAction {
    Primary,
    SignalAndExit,
    QuietExit,
}

pub fn startup_action(
    event: EventState,
    restarted: bool,
    supervisor_present: bool,
    autostart: bool,
) -> StartupAction {
    if event != EventState::Existing || restarted && supervisor_present {
        StartupAction::Primary
    } else if autostart {
        StartupAction::QuietExit
    } else {
        StartupAction::SignalAndExit
    }
}

/// The guard stays alive until the complete primary session has returned.
pub enum Entry<G> {
    Primary(G),
    Exit,
}

/// Keep startup lazy so a second invocation cannot open application resources.
pub fn with_primary<G, R>(
    gate: impl FnOnce() -> Entry<G>,
    start: impl FnOnce(&G) -> R,
) -> Option<R> {
    match gate() {
        Entry::Primary(guard) => Some(start(&guard)),
        Entry::Exit => None,
    }
}

pub struct Process {
    pub pid: u32,
    pub name: OsString,
    pub started: u64,
}

/// Grant only the newest matching process that was already running before us.
pub fn foreground_process(
    processes: &[Process],
    own_pid: u32,
    own_started: u64,
    own_name: &OsStr,
) -> Option<u32> {
    processes
        .iter()
        .filter(|process| {
            process.pid > 0
                && process.pid < u32::MAX
                && process.pid != own_pid
                && process.started < own_started
                && process
                    .name
                    .as_encoded_bytes()
                    .eq_ignore_ascii_case(own_name.as_encoded_bytes())
        })
        .max_by_key(|process| (process.started, process.pid))
        .map(|process| process.pid)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RevealAction {
    None,
    Activate,
    RestoreAndActivate,
}

pub fn reveal_action(window_open: bool, minimized: bool) -> RevealAction {
    if !window_open {
        RevealAction::None
    } else if minimized {
        RevealAction::RestoreAndActivate
    } else {
        RevealAction::Activate
    }
}

/// Present only the existing window, restoring it before the shared foreground
/// boundary. Neither callback can replace dialogs or other application state.
pub fn reveal_with(
    window_open: bool,
    minimized: bool,
    restore: impl FnOnce(),
    activate: impl FnOnce() -> Option<crate::restart::foreground::ActivationResult>,
) -> Option<crate::restart::foreground::ActivationResult> {
    match reveal_action(window_open, minimized) {
        RevealAction::None => None,
        RevealAction::Activate => activate(),
        RevealAction::RestoreAndActivate => {
            restore();
            activate()
        }
    }
}

#[cfg(any(windows, test))]
fn notify_with(target: Option<u32>, mut grant: impl FnMut(u32) -> bool, signal: impl FnOnce()) {
    if let Some(pid) = target.filter(|pid| *pid > 0 && *pid < u32::MAX) {
        let _ = grant(pid);
    }
    signal();
}

/// A consumed event remains pending until the UI actually starts handling it.
#[cfg(any(windows, test))]
#[derive(Default)]
struct Delivery {
    stopping: bool,
    pending: bool,
}

#[cfg(any(windows, test))]
impl Delivery {
    fn receive(&mut self) -> bool {
        let queued = self.pending;
        self.pending = true;
        !self.stopping && !queued
    }

    fn take(&mut self) -> bool {
        !self.stopping && std::mem::take(&mut self.pending)
    }

    fn stop(&mut self) {
        self.stopping = true;
    }

    fn take_pending_after_join(&mut self) -> bool {
        std::mem::take(&mut self.pending)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[test]
    fn startup_covers_every_event_and_both_restart_markers() {
        for (restarted, supervisor, autostart, existing) in [
            (false, false, false, StartupAction::SignalAndExit),
            (false, false, true, StartupAction::QuietExit),
            (false, true, false, StartupAction::SignalAndExit),
            (false, true, true, StartupAction::QuietExit),
            (true, false, false, StartupAction::SignalAndExit),
            (true, false, true, StartupAction::QuietExit),
            (true, true, false, StartupAction::Primary),
            (true, true, true, StartupAction::Primary),
        ] {
            for (event, expected) in [
                (EventState::Created, StartupAction::Primary),
                (EventState::Unavailable, StartupAction::Primary),
                (EventState::Existing, existing),
            ] {
                assert_eq!(
                    startup_action(event, restarted, supervisor, autostart),
                    expected
                );
            }
        }
    }

    #[test]
    fn newest_matching_process_excludes_self_newer_and_unrelated_entries() {
        let process = |pid, name: &str, started| Process {
            pid,
            name: name.into(),
            started,
        };
        let mut processes = vec![
            process(10, "OpenUT.exe", 10),
            process(11, "openut.EXE", 20),
            process(12, "OpenUT.exe", 30),
            process(13, "other.exe", 29),
            process(14, "OpenUT.exe", 31),
            process(15, "OpenUT.exe", 30),
            process(0, "OpenUT.exe", 29),
            process(u32::MAX, "OpenUT.exe", 29),
        ];
        assert_eq!(
            foreground_process(&processes, 12, 30, OsStr::new("OPENUT.exe")),
            Some(11)
        );
        processes.reverse();
        assert_eq!(
            foreground_process(&processes, 12, 30, OsStr::new("OPENUT.exe")),
            Some(11)
        );
        assert_eq!(
            foreground_process(&processes, 12, 0, OsStr::new("OPENUT.exe")),
            None
        );
        assert_eq!(
            foreground_process(&processes, 12, 30, OsStr::new("missing.exe")),
            None
        );
    }

    #[test]
    fn notification_grants_once_before_signaling_even_when_permission_is_denied() {
        for granted in [false, true] {
            let calls = RefCell::new(Vec::new());
            notify_with(
                Some(11),
                |pid| {
                    calls.borrow_mut().push(("grant", pid));
                    granted
                },
                || calls.borrow_mut().push(("signal", 0)),
            );
            assert_eq!(*calls.borrow(), [("grant", 11), ("signal", 0)]);
        }
        for target in [None, Some(0), Some(u32::MAX)] {
            let mut signaled = false;
            notify_with(
                target,
                |_| panic!("invalid or absent target must never receive permission"),
                || signaled = true,
            );
            assert!(signaled);
        }
    }

    #[test]
    fn second_invocations_never_enter_application_startup() {
        let calls = RefCell::new(Vec::new());
        assert_eq!(
            with_primary(
                || {
                    calls.borrow_mut().push("gate");
                    Entry::<()>::Exit
                },
                |_| {
                    calls
                        .borrow_mut()
                        .extend(["config", "fonts", "runtime", "dongle"]);
                    1
                }
            ),
            None
        );
        assert_eq!(*calls.borrow(), ["gate"]);
    }

    #[test]
    fn primary_guard_outlives_resource_closing_and_supervised_restart_wait() {
        struct Guard<'a>(&'a RefCell<Vec<&'static str>>);
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                self.0.borrow_mut().push("release-event");
            }
        }
        let calls = RefCell::new(Vec::new());
        assert_eq!(
            with_primary(
                || {
                    calls.borrow_mut().push("create-event");
                    Entry::Primary(Guard(&calls))
                },
                |_| {
                    calls.borrow_mut().extend([
                        "config",
                        "runtime",
                        "close-runtime",
                        "spawn-replacement",
                        "wait-replacement",
                    ]);
                    0
                }
            ),
            Some(0)
        );
        assert_eq!(
            *calls.borrow(),
            [
                "create-event",
                "config",
                "runtime",
                "close-runtime",
                "spawn-replacement",
                "wait-replacement",
                "release-event"
            ]
        );
    }

    #[test]
    fn reveal_only_restores_minimized_windows_and_never_reopens_closed_windows() {
        assert_eq!(reveal_action(false, false), RevealAction::None);
        assert_eq!(reveal_action(false, true), RevealAction::None);
        assert_eq!(reveal_action(true, false), RevealAction::Activate);
        assert_eq!(reveal_action(true, true), RevealAction::RestoreAndActivate);
    }

    #[test]
    fn reveal_restores_before_one_activation_and_requests_attention_only_on_denial() {
        use crate::restart::foreground::{Activation, ActivationResult, WindowHost};

        struct Window<'a> {
            calls: &'a RefCell<Vec<&'static str>>,
            allowed: bool,
        }
        impl WindowHost for Window<'_> {
            fn activate(&mut self) -> bool {
                self.calls.borrow_mut().push("activate");
                self.allowed
            }

            fn request_attention(&mut self) {
                self.calls.borrow_mut().push("attention");
            }
        }

        for (open, minimized, allowed, result, expected) in [
            (false, false, false, None, vec![]),
            (false, true, true, None, vec![]),
            (
                true,
                false,
                true,
                Some(ActivationResult::Foreground),
                vec!["activate"],
            ),
            (
                true,
                false,
                false,
                Some(ActivationResult::AttentionRequested),
                vec!["activate", "attention"],
            ),
            (
                true,
                true,
                true,
                Some(ActivationResult::Foreground),
                vec!["restore", "activate"],
            ),
            (
                true,
                true,
                false,
                Some(ActivationResult::AttentionRequested),
                vec!["restore", "activate", "attention"],
            ),
        ] {
            let calls = RefCell::new(Vec::new());
            let mut window = Window {
                calls: &calls,
                allowed,
            };
            assert_eq!(
                reveal_with(
                    open,
                    minimized,
                    || calls.borrow_mut().push("restore"),
                    || Activation::new(true, true).apply(&mut window),
                ),
                result
            );
            assert_eq!(*calls.borrow(), expected);
        }
    }

    #[test]
    fn stopping_preserves_only_unhandled_activation_signals() {
        let mut handled = Delivery::default();
        assert!(handled.receive());
        assert!(handled.take());
        handled.stop();
        assert!(!handled.take_pending_after_join());

        let mut queued = Delivery::default();
        assert!(queued.receive());
        assert!(!queued.receive());
        queued.stop();
        assert!(!queued.take());
        assert!(queued.take_pending_after_join());
        queued.stop();
        assert!(!queued.take_pending_after_join());

        let mut stopped = Delivery::default();
        stopped.stop();
        assert!(!stopped.receive());
        assert!(stopped.take_pending_after_join());

        let mut again = Delivery::default();
        assert!(again.receive());
        assert!(again.take());
        assert!(again.receive());
        again.stop();
        assert!(again.take_pending_after_join());
    }
}
