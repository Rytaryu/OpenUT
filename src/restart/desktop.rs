//! Finish desktop destruction before the caller can spawn or wait for a child.

use std::time::{Duration, Instant};

#[derive(Debug, Eq, PartialEq)]
pub enum DesktopCloseError<E> {
    Post(E),
    Pump(E),
    TimedOut,
}

/// Drop every desktop resource, then process events through a posted marker.
///
/// `post` must enqueue a marker after the resources' destruction messages, and
/// `pump` must return true only after that marker has been processed. It must
/// also respect the supplied maximum wait. The deadline includes resource
/// destruction and posting, and an acknowledgment after it is not accepted.
pub fn finish_desktop<T, E>(
    desktop: T,
    timeout: Duration,
    post: impl FnOnce() -> Result<(), E>,
    pump: impl FnMut(Duration) -> Result<bool, E>,
) -> Result<(), DesktopCloseError<E>> {
    let started = Instant::now();
    finish_desktop_with(desktop, timeout, post, pump, || started.elapsed())
}

fn finish_desktop_with<T, E>(
    desktop: T,
    timeout: Duration,
    post: impl FnOnce() -> Result<(), E>,
    mut pump: impl FnMut(Duration) -> Result<bool, E>,
    mut elapsed: impl FnMut() -> Duration,
) -> Result<(), DesktopCloseError<E>> {
    drop(desktop);
    if elapsed() >= timeout {
        return Err(DesktopCloseError::TimedOut);
    }
    post().map_err(DesktopCloseError::Post)?;
    loop {
        let remaining = timeout.saturating_sub(elapsed());
        if remaining.is_zero() {
            return Err(DesktopCloseError::TimedOut);
        }
        let acknowledged =
            pump(remaining.min(Duration::from_millis(50))).map_err(DesktopCloseError::Pump)?;
        if elapsed() >= timeout {
            return Err(DesktopCloseError::TimedOut);
        }
        if acknowledged {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::rc::Rc;

    use super::*;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Event {
        Redraw,
        Destroy,
        Marker,
    }

    struct Desktop {
        events: Rc<RefCell<VecDeque<Event>>>,
        trace: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Drop for Desktop {
        fn drop(&mut self) {
            self.trace.borrow_mut().extend(["drop_tray", "drop_app"]);
            self.events.borrow_mut().push_back(Event::Destroy);
        }
    }

    #[test]
    fn queued_redraw_and_native_destroy_finish_before_spawn_or_wait() {
        let events = Rc::new(RefCell::new(VecDeque::from([Event::Redraw])));
        let trace = Rc::new(RefCell::new(Vec::new()));
        let desktop = Desktop {
            events: Rc::clone(&events),
            trace: Rc::clone(&trace),
        };
        let result = finish_desktop(
            desktop,
            Duration::from_secs(1),
            || {
                trace.borrow_mut().push("post_marker");
                events.borrow_mut().push_back(Event::Marker);
                Ok::<_, ()>(())
            },
            |remaining| {
                assert!(!remaining.is_zero());
                assert!(remaining <= Duration::from_millis(50));
                assert!(!trace.borrow().contains(&"spawn"));
                assert!(!trace.borrow().contains(&"wait"));
                match events.borrow_mut().pop_front() {
                    Some(Event::Redraw) => {
                        trace.borrow_mut().push("redraw_interrupt");
                        Ok(false)
                    }
                    Some(Event::Destroy) => {
                        trace.borrow_mut().push("native_destroy");
                        Ok(false)
                    }
                    Some(Event::Marker) => {
                        trace.borrow_mut().push("marker");
                        Ok(true)
                    }
                    None => panic!("the posted marker must follow native destruction"),
                }
            },
        );
        assert_eq!(result, Ok(()));
        trace.borrow_mut().extend(["spawn", "wait"]);
        assert_eq!(
            *trace.borrow(),
            [
                "drop_tray",
                "drop_app",
                "post_marker",
                "redraw_interrupt",
                "native_destroy",
                "marker",
                "spawn",
                "wait",
            ]
        );
        assert!(events.borrow().is_empty());
    }

    struct Dropped(Rc<Cell<bool>>);

    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }

    #[test]
    fn post_failure_keeps_the_desktop_dropped_and_never_pumps() {
        let dropped = Rc::new(Cell::new(false));
        let result = finish_desktop(
            Dropped(Rc::clone(&dropped)),
            Duration::from_secs(1),
            || {
                assert!(dropped.get());
                Err("post")
            },
            |_| panic!("a failed marker post must not enter the pump"),
        );
        assert_eq!(result, Err(DesktopCloseError::Post("post")));
        assert!(dropped.get());
    }

    #[test]
    fn pump_failure_does_not_return_a_completed_close() {
        let result = finish_desktop((), Duration::from_secs(1), || Ok(()), |_| Err("pump"));
        assert_eq!(result, Err(DesktopCloseError::Pump("pump")));
    }

    #[test]
    fn zero_timeout_still_drops_resources_but_does_not_post_or_pump() {
        let dropped = Rc::new(Cell::new(false));
        let result: Result<(), DesktopCloseError<()>> = finish_desktop(
            Dropped(Rc::clone(&dropped)),
            Duration::ZERO,
            || panic!("an expired close must not post"),
            |_| panic!("an expired close must not pump"),
        );
        assert_eq!(result, Err(DesktopCloseError::TimedOut));
        assert!(dropped.get());
    }

    const TIMEOUT: Duration = Duration::from_millis(100);

    #[test]
    fn posting_uses_the_same_deadline_as_event_processing() {
        let elapsed = Cell::new(Duration::ZERO);
        let result: Result<(), DesktopCloseError<()>> = finish_desktop_with(
            (),
            TIMEOUT,
            || {
                elapsed.set(TIMEOUT);
                Ok(())
            },
            |_| panic!("posting consumed the complete deadline"),
            || elapsed.get(),
        );
        assert_eq!(result, Err(DesktopCloseError::TimedOut));
    }

    #[test]
    fn a_late_marker_is_not_accepted_even_when_pump_reports_success() {
        let elapsed = Cell::new(Duration::ZERO);
        let result = finish_desktop_with(
            (),
            TIMEOUT,
            || Ok::<_, ()>(()),
            |remaining| {
                assert_eq!(remaining, Duration::from_millis(50));
                elapsed.set(TIMEOUT);
                Ok(true)
            },
            || elapsed.get(),
        );
        assert_eq!(result, Err(DesktopCloseError::TimedOut));
    }

    #[test]
    fn a_missing_marker_times_out_instead_of_allowing_the_caller_to_continue() {
        let continued = Cell::new(false);
        let elapsed = Cell::new(Duration::ZERO);
        let result = finish_desktop_with(
            (),
            TIMEOUT,
            || Ok::<_, ()>(()),
            |_| {
                elapsed.set(TIMEOUT);
                Ok(false)
            },
            || elapsed.get(),
        )
        .map(|()| continued.set(true));
        assert_eq!(result, Err(DesktopCloseError::TimedOut));
        assert!(!continued.get());
    }

    #[test]
    fn each_pump_receives_only_the_remaining_time() {
        let elapsed = Cell::new(Duration::ZERO);
        let mut waits = Vec::new();
        assert_eq!(
            finish_desktop_with(
                (),
                TIMEOUT,
                || Ok::<_, ()>(()),
                |remaining| {
                    waits.push(remaining);
                    elapsed.set(elapsed.get() + Duration::from_millis(40));
                    Ok(false)
                },
                || elapsed.get(),
            ),
            Err(DesktopCloseError::TimedOut)
        );
        assert_eq!(
            waits,
            [
                Duration::from_millis(50),
                Duration::from_millis(50),
                Duration::from_millis(20)
            ]
        );
    }

    #[test]
    fn resource_destruction_counts_toward_the_deadline() {
        struct SlowDesktop<'a>(&'a Cell<Duration>);

        impl Drop for SlowDesktop<'_> {
            fn drop(&mut self) {
                self.0.set(TIMEOUT);
            }
        }

        let elapsed = Cell::new(Duration::ZERO);
        let result: Result<(), DesktopCloseError<()>> = finish_desktop_with(
            SlowDesktop(&elapsed),
            TIMEOUT,
            || panic!("resource destruction consumed the complete deadline"),
            |_| panic!("resource destruction consumed the complete deadline"),
            || elapsed.get(),
        );
        assert_eq!(result, Err(DesktopCloseError::TimedOut));
    }
}
