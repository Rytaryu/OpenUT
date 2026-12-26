//! N2: a tracker switched itself off at the end of a long loss.

use super::{Engine, EngineConfig, Output};
use crate::event::{Battery, Event, PoseStatus, Timed};
use crate::notice::{Channel, Notice, route};
use crate::rules::{RuleId, Step};
use crate::time::{LogTime, UtcOffset};
use crate::tracker::{Serial, TrackerKey};

const FIRST: TrackerKey = TrackerKey(1);
const SECOND: TrackerKey = TrackerKey(2);
const THIRD: TrackerKey = TrackerKey(3);
const SPARE: TrackerKey = TrackerKey(4);

struct Run {
    engine: Engine,
    seconds: i64,
}

impl Run {
    fn with_show_s(vr_show_s: u64) -> Self {
        let mut config = EngineConfig::default();
        config.notice.battery_only_outlets = true;
        config.notice.vr_show_s = vr_show_s;
        let mut run = Self {
            engine: Engine::new(config),
            seconds: 0,
        };
        for tracker in [FIRST, SECOND, THIRD] {
            run.connect(tracker, tracker);
        }
        run.engine.set_steamvr_running(true);
        run.engine.set_standby_notices(true);
        assert!(run.take().is_empty());
        run
    }

    /// Three connected trackers, with SteamVR running and the notice allowed.
    fn new() -> Self {
        Self::with_show_s(10)
    }

    fn event(&mut self, event: Event) {
        self.engine.apply(Timed {
            at: LogTime(self.seconds * 1_000),
            offset: UtcOffset(0),
            event,
        });
    }

    fn connect(&mut self, tracker: TrackerKey, identity: TrackerKey) {
        self.event(Event::TrackerAdded {
            tracker,
            usb: false,
        });
        self.event(Event::SerialKnown {
            tracker,
            serial: serial(identity),
            hub_number: None,
            firmware: None,
        });
    }

    fn remove(&mut self, tracker: TrackerKey) {
        self.event(Event::TrackerRemoved {
            tracker,
            usb: false,
        });
    }

    /// The status text arrives a moment before the connection ends.
    fn standby(&mut self, tracker: TrackerKey) {
        self.event(Event::Standby { tracker });
        self.remove(tracker);
    }

    fn battery(&mut self, tracker: TrackerKey, percent: u8) {
        self.engine.observe_battery(
            tracker,
            Some(Battery {
                percent,
                charging: None,
            }),
        );
    }

    fn take(&mut self) -> Vec<Notice> {
        self.engine
            .drain()
            .into_iter()
            .filter_map(|output| match output {
                Output::Notice(notice) if notice.push => Some(notice),
                _ => None,
            })
            .collect()
    }

    /// Advances in one-second steps and returns when each notice was due.
    fn until(&mut self, seconds: i64) -> Vec<(i64, RuleId, TrackerKey, usize)> {
        let mut shown = Vec::new();
        loop {
            self.engine.advance_to(LogTime(self.seconds * 1_000));
            shown.extend(self.take().into_iter().map(|notice| {
                assert_eq!(notice.channel, Some(Channel::Vr));
                (
                    notice.at.0 / 1_000,
                    notice.rule,
                    notice.tracker.unwrap(),
                    notice.other_count,
                )
            }));
            if self.seconds == seconds {
                return shown;
            }
            self.seconds += 1;
        }
    }
}

fn serial(tracker: TrackerKey) -> Serial {
    Serial(format!("SYNTHETIC000{}", tracker.0))
}

#[test]
fn each_connection_that_ends_in_standby_is_announced_once() {
    let mut run = Run::new();
    run.until(900);
    run.event(Event::Standby { tracker: FIRST });
    run.event(Event::Standby { tracker: FIRST });
    let notices = run.take();
    let [notice] = notices.as_slice() else {
        panic!("expected one notice");
    };
    assert_eq!((notice.rule, notice.step), (RuleId::N2, Step::Raised));
    assert_eq!(notice.at, LogTime(900_000));
    assert_eq!(notice.serial, Some(serial(FIRST)));
    assert_eq!(notice.target.serial_tail.as_deref(), Some("0001"));
    assert_eq!(notice.channel, Some(Channel::Vr));

    run.event(Event::Standby { tracker: FIRST });
    run.remove(FIRST);
    assert!(run.until(1_000).is_empty());

    run.connect(FIRST, FIRST);
    run.standby(FIRST);
    assert_eq!(run.until(1_000), [(1_000, RuleId::N2, FIRST, 0)]);
    assert!(run.until(1_100).is_empty());
}

#[test]
fn a_loss_or_an_ordinary_power_off_is_not_announced() {
    let mut run = Run::new();
    for status in [PoseStatus::Ok, PoseStatus::Lost] {
        run.event(Event::Pose {
            tracker: FIRST,
            status,
        });
    }
    for seconds in [720, 899, 1_800] {
        assert!(run.until(seconds).is_empty());
        run.event(Event::Pose {
            tracker: FIRST,
            status: PoseStatus::Lost,
        });
    }
    run.event(Event::PowerOffNotice { tracker: FIRST });
    run.remove(FIRST);
    run.remove(SECOND);
    // Without a connection there is nothing to announce either.
    run.event(Event::Standby { tracker: SECOND });
    run.event(Event::Standby { tracker: SPARE });
    assert!(run.until(1_900).is_empty());
}

#[test]
fn a_standby_that_nobody_could_see_is_not_announced_later() {
    for allowed in [false, true] {
        let mut run = Run::new();
        run.engine.set_standby_notices(allowed);
        run.engine.set_steamvr_running(!allowed);
        run.standby(FIRST);
        assert!(run.until(5).is_empty());
        run.engine.set_standby_notices(true);
        run.engine.set_steamvr_running(true);
        assert!(run.until(60).is_empty());
        // The dropped notice does not delay the next one.
        run.standby(SECOND);
        assert_eq!(run.until(60), [(60, RuleId::N2, SECOND, 0)]);
    }
    assert_eq!(route(RuleId::N2, false), None);
    // An engine that never allowed it stays silent.
    let mut watcher = Engine::new(EngineConfig::default());
    watcher.set_steamvr_running(true);
    for event in [
        Event::TrackerAdded {
            tracker: FIRST,
            usb: false,
        },
        Event::Standby { tracker: FIRST },
    ] {
        watcher.apply(Timed {
            at: LogTime(0),
            offset: UtcOffset(0),
            event,
        });
    }
    assert!(
        watcher
            .drain()
            .iter()
            .all(|output| !matches!(output, Output::Notice(_)))
    );
}

#[test]
fn a_waiting_standby_is_withdrawn_when_it_no_longer_applies() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum End {
        None,
        SameSlot,
        OtherSlot,
        NotAllowed,
        SteamVrStopped,
    }
    for end in [
        End::None,
        End::SameSlot,
        End::OtherSlot,
        End::NotAllowed,
        End::SteamVrStopped,
    ] {
        let mut run = Run::new();
        run.standby(FIRST);
        assert_eq!(run.until(3), [(0, RuleId::N2, FIRST, 0)]);
        run.standby(SECOND);
        assert!(run.until(6).is_empty());
        match end {
            End::None => {}
            End::SameSlot => run.connect(SECOND, SECOND),
            End::OtherSlot => run.connect(SPARE, SECOND),
            End::NotAllowed => {
                run.engine.set_standby_notices(false);
                run.engine.set_standby_notices(true);
            }
            End::SteamVrStopped => {
                run.engine.set_steamvr_running(false);
                run.engine.set_steamvr_running(true);
            }
        }
        // Another tracker in the empty slot does not mean the first one is back.
        if end == End::None {
            run.connect(SPARE, SPARE);
        }
        let expected: &[_] = match end {
            End::None => &[(10, RuleId::N2, SECOND, 0)],
            _ => &[],
        };
        assert_eq!(run.until(40), expected, "{end:?}");
    }
}

#[test]
fn a_reconnected_tracker_leaves_the_group_of_waiting_notices() {
    let mut run = Run::new();
    run.battery(THIRD, 18);
    assert_eq!(run.until(2), [(0, RuleId::B1, THIRD, 0)]);
    run.standby(FIRST);
    run.until(4);
    run.standby(SECOND);
    run.until(6);
    run.connect(FIRST, FIRST);
    assert_eq!(run.until(40), [(10, RuleId::N2, SECOND, 0)]);
}

#[test]
fn standbys_are_grouped_and_go_before_a_waiting_low_battery() {
    let mut run = Run::new();
    run.connect(SPARE, SPARE);
    run.battery(SPARE, 18);
    assert_eq!(run.until(2), [(0, RuleId::B1, SPARE, 0)]);
    // The low battery comes first here, but does not count as another standby.
    run.battery(THIRD, 16);
    run.until(4);
    run.standby(FIRST);
    run.until(6);
    run.standby(SECOND);
    assert_eq!(
        run.until(60),
        [(10, RuleId::N2, FIRST, 1), (20, RuleId::B1, THIRD, 0)]
    );
    assert_eq!(run.engine.stats().pushes, 3);
}

#[test]
fn a_notice_waits_until_the_previous_one_has_left_vr() {
    let mut run = Run::with_show_s(30);
    run.battery(THIRD, 18);
    assert_eq!(run.until(5), [(0, RuleId::B1, THIRD, 0)]);
    run.standby(FIRST);
    run.until(15);
    run.standby(SECOND);
    assert!(run.until(20).is_empty());
    run.connect(SECOND, SECOND);
    assert_eq!(run.until(70), [(30, RuleId::N2, FIRST, 0)]);

    // Desktop notices keep the ordinary gap.
    let mut run = Run::with_show_s(30);
    run.engine.set_steamvr_running(false);
    run.battery(FIRST, 18);
    run.battery(SECOND, 18);
    run.engine.advance_to(LogTime(11_000));
    assert_eq!(
        run.take()
            .iter()
            .map(|notice| (notice.at, notice.channel))
            .collect::<Vec<_>>(),
        [
            (LogTime(0), Some(Channel::Desktop)),
            (LogTime(10_000), Some(Channel::Desktop)),
        ]
    );
}
