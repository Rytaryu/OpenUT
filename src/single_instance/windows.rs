//! Named-event and process boundaries for the current Windows sign-in session.

use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

use super::{Delivery, EVENT_NAME, Entry, EventState, Process, StartupAction};

const WAIT_MS: u32 = 250;

struct Event(usize);

impl Event {
    #[allow(unsafe_code)]
    fn create(name: &str) -> Option<(Self, EventState)> {
        let mut wide: Vec<_> = name.encode_utf16().collect();
        if wide.is_empty() || wide.contains(&0) {
            return None;
        }
        wide.push(0);
        // SAFETY: the terminated UTF-16 name remains live for both calls.
        // Null attributes use the default ACL and disable handle inheritance.
        // This event is auto-reset and initially unsignaled. Capture last-error
        // immediately, before any other native operation can overwrite it.
        let (handle, existed) = unsafe {
            let handle = CreateEventW(std::ptr::null(), 0, 0, wide.as_ptr());
            (handle, GetLastError() == ERROR_ALREADY_EXISTS)
        };
        if handle.is_null() {
            return None;
        }
        Some((
            Self(handle as usize),
            if existed {
                EventState::Existing
            } else {
                EventState::Created
            },
        ))
    }

    #[allow(unsafe_code)]
    fn signal(&self) -> bool {
        // SAFETY: the owned event is retained by this borrow or an Arc for the
        // entire call; only Event::drop closes its non-null handle.
        unsafe { SetEvent(self.0 as HANDLE) != 0 }
    }

    #[allow(unsafe_code)]
    fn wait(&self, timeout: u32) -> Wait {
        // SAFETY: the owned event remains live through this bounded wait. It is
        // used on the listener thread, never as a blocking native UI message loop.
        match unsafe { WaitForSingleObject(self.0 as HANDLE, timeout) } {
            WAIT_OBJECT_0 => Wait::Signaled,
            WAIT_TIMEOUT => Wait::Timeout,
            _ => Wait::Failed,
        }
    }
}

impl Drop for Event {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: Event is constructed only from an owned CreateEventW result,
        // is not Clone, and is dropped exactly once after all Arc owners release.
        unsafe {
            CloseHandle(self.0 as HANDLE);
        }
    }
}

enum Wait {
    Signaled,
    Timeout,
    Failed,
}

#[derive(Clone)]
pub struct DesktopGuard {
    event: Option<Arc<Event>>,
}

pub fn enter(autostart: bool) -> Entry<DesktopGuard> {
    let created = Event::create(EVENT_NAME);
    let event_state = created
        .as_ref()
        .map_or(EventState::Unavailable, |(_, state)| *state);
    match super::startup_action(
        event_state,
        crate::restart::current_generation().is_some(),
        crate::restart::foreground::has_supervisor(),
        autostart,
    ) {
        StartupAction::Primary => {
            if created.is_none() {
                crate::run::AppLog::open()
                    .write(format_args!("OpenUTの二重起動を確認できませんでした"));
            }
            Entry::Primary(DesktopGuard {
                event: created.map(|(event, _)| Arc::new(event)),
            })
        }
        StartupAction::SignalAndExit => {
            if let Some((event, _)) = created {
                super::notify_with(foreground_target(), grant, || {
                    let _ = event.signal();
                });
            }
            Entry::Exit
        }
        StartupAction::QuietExit => Entry::Exit,
    }
}

fn foreground_target() -> Option<u32> {
    let system = crate::installer_io::process_snapshot().ok()?;
    let own_pid = std::process::id();
    let own = system.process(sysinfo::Pid::from_u32(own_pid))?;
    let processes: Vec<_> = system
        .processes()
        .iter()
        .map(|(pid, process)| Process {
            pid: pid.as_u32(),
            name: process.name().to_owned(),
            started: process.start_time(),
        })
        .collect();
    super::foreground_process(&processes, own_pid, own.start_time(), own.name())
}

#[allow(unsafe_code)]
fn grant(pid: u32) -> bool {
    if pid == 0 || pid == u32::MAX {
        return false;
    }
    // SAFETY: this PID was selected from an existing matching process. Neither
    // zero nor ASFW_ANY is accepted, and the best-effort result does not block.
    unsafe { AllowSetForegroundWindow(pid) != 0 }
}

fn lock(shared: &Mutex<Delivery>) -> MutexGuard<'_, Delivery> {
    shared.lock().unwrap_or_else(|poison| poison.into_inner())
}

pub struct Listener {
    event: Arc<Event>,
    delivery: Arc<Mutex<Delivery>>,
    thread: Option<JoinHandle<()>>,
}

impl DesktopGuard {
    /// Call only after the native main window exists. The callback enqueues a UI
    /// wake and returns promptly; it must not take the delivery lock itself.
    pub fn listen(&self, mut notify: impl FnMut() -> bool + Send + 'static) -> Option<Listener> {
        let event = Arc::clone(self.event.as_ref()?);
        let delivery = Arc::new(Mutex::new(Delivery::default()));
        let worker_event = Arc::clone(&event);
        let worker_delivery = Arc::clone(&delivery);
        let thread = thread::Builder::new()
            .name("openut-activation".to_owned())
            .spawn(move || {
                loop {
                    if lock(&worker_delivery).stopping {
                        return;
                    }
                    match worker_event.wait(WAIT_MS) {
                        Wait::Timeout => {}
                        Wait::Failed => return,
                        Wait::Signaled => {
                            let mut state = lock(&worker_delivery);
                            let enqueue = state.receive();
                            if state.stopping {
                                return;
                            }
                            if enqueue && !notify() {
                                state.stop();
                                return;
                            }
                        }
                    }
                }
            })
            .ok()?;
        Some(Listener {
            event,
            delivery,
            thread: Some(thread),
        })
    }
}

impl Listener {
    /// Take immediately before handling the activation, rather than after it:
    /// a signal arriving during presentation must remain a new pending wake.
    pub fn take_activation(&self) -> bool {
        lock(&self.delivery).take()
    }

    /// Join before closing the native window. Unhandled or concurrently consumed
    /// signals are restored once so the replacement desktop can receive them.
    pub fn stop(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        lock(&self.delivery).stop();
        let _ = thread.join();
        let pending = lock(&self.delivery).take_pending_after_join();
        if pending {
            let _ = self.event.signal();
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    fn event() -> (String, Arc<Event>) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "{EVENT_NAME}-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let (event, state) = Event::create(&name).expect("fresh test event");
        assert_eq!(state, EventState::Created);
        (name, Arc::new(event))
    }

    #[test]
    fn native_event_is_auto_reset_and_its_name_disappears_after_the_last_owner() {
        let (name, first) = event();
        let (second, state) = Event::create(&name).expect("existing test event");
        assert_eq!(state, EventState::Existing);
        assert!(first.signal());
        assert!(matches!(second.wait(0), Wait::Signaled));
        assert!(matches!(first.wait(0), Wait::Timeout));
        drop(first);
        drop(second);
        let (_, state) = Event::create(&name).expect("closed event name is reusable");
        assert_eq!(state, EventState::Created);
    }

    #[test]
    fn native_listener_preserves_unhandled_wakes_but_not_acknowledged_ones() {
        for handled in [false, true] {
            let (_, event) = event();
            let guard = DesktopGuard {
                event: Some(Arc::clone(&event)),
            };
            let (sent, received) = mpsc::channel();
            let mut listener = guard.listen(move || sent.send(()).is_ok()).unwrap();
            assert!(event.signal());
            received.recv_timeout(Duration::from_secs(2)).unwrap();
            if handled {
                assert!(listener.take_activation());
            }
            listener.stop();
            assert!(!listener.take_activation());
            assert!(matches!(event.wait(0), Wait::Signaled) != handled);
            listener.stop();
            assert!(matches!(event.wait(0), Wait::Timeout));
        }
    }
}
