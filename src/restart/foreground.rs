//! Transfer restart foreground eligibility without forcing or retrying focus.

#[cfg(any(windows, test))]
use std::ffi::OsStr;

#[cfg(windows)]
#[path = "foreground/windows.rs"]
mod windows;
#[cfg(windows)]
pub(super) use windows::{Ready, configure_child, release_child};
#[cfg(windows)]
pub use windows::{activate_window, prepare_restart, startup};

#[cfg(windows)]
const SUPERVISOR_ENV: &str = "OPENUT_RESTART_SUPERVISOR";
#[cfg(windows)]
const READY_ENV: &str = "OPENUT_RESTART_FOREGROUND_READY";

#[cfg(windows)]
pub fn has_supervisor() -> bool {
    supervisor(std::env::var_os(SUPERVISOR_ENV).as_deref()).is_some()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActivationResult {
    Foreground,
    AttentionRequested,
}

/// The window boundary is replaceable in tests; the native adapter owns its handle.
pub trait WindowHost {
    fn activate(&mut self) -> bool;
    fn request_attention(&mut self);
}

/// One attempt when the restarted main window is first visible, never on redraws.
pub struct Activation {
    pending: bool,
    ready: bool,
}

impl Activation {
    pub fn new(restarted: bool, ready: bool) -> Self {
        Self {
            pending: restarted,
            ready,
        }
    }

    pub fn apply(&mut self, window: &mut impl WindowHost) -> Option<ActivationResult> {
        if !std::mem::take(&mut self.pending) {
            return None;
        }
        if self.ready && window.activate() {
            Some(ActivationResult::Foreground)
        } else {
            window.request_attention();
            Some(ActivationResult::AttentionRequested)
        }
    }
}

#[cfg(any(windows, test))]
fn supervisor(value: Option<&OsStr>) -> Option<u32> {
    let text = value?.to_str()?;
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    // Never grant ASFW_ANY, including when the environment marker is malformed.
    text.parse::<u32>()
        .ok()
        .filter(|pid| *pid > 0 && *pid < u32::MAX)
}

#[cfg(any(windows, test))]
fn prepare_with(
    restarted: bool,
    parent: Option<u32>,
    mut allow: impl FnMut(u32) -> bool,
) -> Option<bool> {
    restarted.then_some(parent).flatten().map(&mut allow)
}

/// Always release the child after the grant attempt, including a denied grant.
#[cfg(any(windows, test))]
fn release_with(mut allow: impl FnMut() -> bool, release: impl FnOnce()) -> bool {
    let granted = allow();
    release();
    granted
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    struct Window {
        allowed: bool,
        calls: Vec<&'static str>,
    }

    impl WindowHost for Window {
        fn activate(&mut self) -> bool {
            self.calls.push("activate");
            self.allowed
        }
        fn request_attention(&mut self) {
            self.calls.push("attention");
        }
    }

    #[test]
    fn every_generation_attempts_once_and_denial_requests_attention() {
        for _generation in 1..=3 {
            for allowed in [false, true] {
                let mut entry = Activation::new(true, true);
                let mut window = Window {
                    allowed,
                    calls: Vec::new(),
                };
                assert_eq!(
                    entry.apply(&mut window),
                    Some(if allowed {
                        ActivationResult::Foreground
                    } else {
                        ActivationResult::AttentionRequested
                    })
                );
                assert_eq!(entry.apply(&mut window), None);
                assert_eq!(
                    window.calls,
                    if allowed {
                        vec!["activate"]
                    } else {
                        vec!["activate", "attention"]
                    }
                );
            }
        }
    }

    #[test]
    fn missing_or_failed_gate_only_requests_attention_and_normal_start_is_unchanged() {
        let mut window = Window {
            allowed: true,
            calls: Vec::new(),
        };
        assert_eq!(Activation::new(false, false).apply(&mut window), None);
        assert!(window.calls.is_empty());
        assert_eq!(
            Activation::new(true, false).apply(&mut window),
            Some(ActivationResult::AttentionRequested)
        );
        assert_eq!(window.calls, ["attention"]);
    }

    #[test]
    fn foreground_child_grants_only_the_explicit_supervisor_before_teardown() {
        let calls = RefCell::new(Vec::new());
        assert_eq!(
            prepare_with(false, Some(12), |_| panic!(
                "original launch has no supervisor"
            )),
            None
        );
        assert_eq!(
            prepare_with(true, None, |_| panic!("missing marker must not grant")),
            None
        );
        for granted in [false, true] {
            assert_eq!(
                prepare_with(true, Some(12), |pid| {
                    calls.borrow_mut().push((pid, "grant"));
                    granted
                }),
                Some(granted)
            );
        }
        assert_eq!(*calls.borrow(), [(12, "grant"), (12, "grant")]);
        for invalid in ["", "0", "-1", "+1", " 1", "4294967295", "4294967296"] {
            assert_eq!(supervisor(Some(OsStr::new(invalid))), None);
        }
        assert_eq!(supervisor(Some(OsStr::new("12"))), Some(12));
    }

    #[test]
    fn startup_gate_is_released_after_grant_attempt_even_when_denied() {
        for granted in [false, true] {
            let calls = RefCell::new(Vec::new());
            assert_eq!(
                release_with(
                    || {
                        calls.borrow_mut().push("grant");
                        granted
                    },
                    || {
                        calls.borrow_mut().push("release");
                    }
                ),
                granted
            );
            assert_eq!(*calls.borrow(), ["grant", "release"]);
        }
    }

    #[test]
    fn supervised_restarts_transfer_permission_back_and_forward_on_every_generation() {
        use crate::restart::{Launch, ProcessHost, after_close_with};
        use openut_runtime::exit::RESTART_EXIT;

        struct Host {
            next: u32,
            permitted: u32,
            foreground: u32,
            shown: Vec<u32>,
        }
        impl ProcessHost for Host {
            type Child = u32;

            fn spawn(&mut self, _: &Launch) -> std::io::Result<u32> {
                self.next += 1;
                Ok(self.next)
            }

            fn allow_foreground(&mut self, child: &u32) {
                // Model Windows: a background supervisor cannot grant after
                // generation 1 unless the foreground child explicitly yields.
                assert_eq!(self.permitted, 10, "supervisor has not received permission");
                release_with(
                    || {
                        self.permitted = *child;
                        true
                    },
                    || {},
                );
                let mut window = Window {
                    allowed: self.permitted == *child,
                    calls: Vec::new(),
                };
                assert_eq!(
                    Activation::new(true, true).apply(&mut window),
                    Some(ActivationResult::Foreground)
                );
                self.foreground = *child;
                self.shown.push(*child);
            }

            fn wait(&mut self, child: &mut u32) -> std::io::Result<i32> {
                if *child == 13 {
                    return Ok(0);
                }
                assert_eq!(
                    prepare_with(true, Some(10), |parent| {
                        assert_eq!(self.foreground, *child);
                        self.permitted = parent;
                        true
                    }),
                    Some(true)
                );
                Ok(RESTART_EXIT)
            }
        }
        let launch = Launch::from_parts("synthetic-openut".into(), Vec::new(), ".".into());
        let mut host = Host {
            next: 10,
            permitted: 10,
            foreground: 10,
            shown: Vec::new(),
        };
        assert_eq!(after_close_with(&launch, false, &mut host, || {}), Ok(0));
        assert_eq!(host.shown, [11, 12, 13]);
    }
}
