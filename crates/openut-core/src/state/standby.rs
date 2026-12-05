//! Standby survives the end of its connection until this tracker reconnects.

use super::{ConnId, ConnectionChangeKind, Phase, State, StateUpdate};
use crate::event::Event;
use crate::tracker::Serial;

pub(super) struct StandbyMark {
    pub(super) conn: ConnId,
    pub(super) serial: Option<Serial>,
}

impl State {
    pub(super) fn update_standby(&mut self, event: &Event, update: &StateUpdate) {
        for change in &update.connections {
            if change.kind == ConnectionChangeKind::Started {
                self.standby.remove(&change.tracker.key);
            }
        }
        match event {
            Event::Standby { tracker } => {
                let Some(view) = self
                    .trackers
                    .get_mut(tracker)
                    .map(|tracker| &mut tracker.view)
                    .filter(|view| view.phase != Phase::Disconnected)
                else {
                    return;
                };
                view.standby = true;
                self.standby.insert(
                    *tracker,
                    StandbyMark {
                        conn: view.conn,
                        serial: view.serial.clone(),
                    },
                );
            }
            Event::SerialKnown {
                tracker, serial, ..
            } => {
                let Some(conn) = self
                    .trackers
                    .get(tracker)
                    .filter(|tracker| tracker.view.phase != Phase::Disconnected)
                    .map(|tracker| tracker.view.conn)
                else {
                    return;
                };
                self.standby.retain(|key, mark| {
                    if key == tracker && mark.conn == conn {
                        // Late identity data from this standby connection does
                        // not prove that it has established a new connection.
                        mark.serial = Some(serial.clone());
                        true
                    } else {
                        mark.serial.as_ref() != Some(serial)
                    }
                });
                for (key, tracker) in &mut self.trackers {
                    tracker.view.standby = self
                        .standby
                        .get(key)
                        .is_some_and(|mark| mark.conn == tracker.view.conn);
                }
            }
            Event::ServerStarted | Event::ServerStopped => {
                self.standby.clear();
                for tracker in self.trackers.values_mut() {
                    tracker.view.standby = false;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::Timed;
    use crate::time::{LogTime, UtcOffset};
    use crate::tracker::TrackerKey;

    fn apply(state: &mut State, ms: i64, event: Event) {
        state.apply(&Timed {
            event,
            at: LogTime(ms),
            offset: UtcOffset(0),
        });
    }

    fn add(state: &mut State, ms: i64, key: u16, serial: Option<&str>) {
        apply(
            state,
            ms,
            Event::TrackerAdded {
                tracker: TrackerKey(key),
                usb: false,
            },
        );
        if let Some(serial) = serial {
            apply(
                state,
                ms,
                Event::SerialKnown {
                    tracker: TrackerKey(key),
                    serial: Serial(serial.to_owned()),
                    hub_number: None,
                    firmware: None,
                },
            );
        }
    }

    #[test]
    fn known_standby_survives_disconnect_and_clears_on_a_same_slot_connection() {
        let mut state = State::default();
        add(&mut state, 0, 1, Some("STANDBY-SYNTHETIC-1"));
        apply(
            &mut state,
            100,
            Event::Standby {
                tracker: TrackerKey(1),
            },
        );
        apply(
            &mut state,
            350,
            Event::TrackerRemoved {
                tracker: TrackerKey(1),
                usb: false,
            },
        );
        let snapshot = state.snapshot(LogTime(1_000));
        assert_eq!(snapshot.devices.len(), 1);
        assert!(snapshot.devices[0].standby);
        assert_eq!(snapshot.devices[0].key, Some(TrackerKey(1)));
        add(&mut state, 2_000, 1, None);
        assert!(
            state
                .snapshot(LogTime(2_000))
                .devices
                .iter()
                .all(|row| !row.standby)
        );
    }

    #[test]
    fn reconnecting_the_same_serial_in_another_slot_clears_only_that_standby() {
        let mut state = State::default();
        for key in [1, 2] {
            add(
                &mut state,
                0,
                key,
                Some(&format!("STANDBY-SYNTHETIC-{key}")),
            );
            apply(
                &mut state,
                100,
                Event::Standby {
                    tracker: TrackerKey(key),
                },
            );
            apply(
                &mut state,
                350,
                Event::TrackerRemoved {
                    tracker: TrackerKey(key),
                    usb: false,
                },
            );
        }
        add(&mut state, 2_000, 3, Some("STANDBY-SYNTHETIC-1"));
        let snapshot = state.snapshot(LogTime(2_000));
        assert!(
            !snapshot
                .devices
                .iter()
                .find(|row| row.serial.as_ref().unwrap().0.ends_with('1'))
                .unwrap()
                .standby
        );
        assert!(
            snapshot
                .devices
                .iter()
                .find(|row| row.serial.as_ref().unwrap().0.ends_with('2'))
                .unwrap()
                .standby
        );
        assert!(
            !snapshot
                .trackers
                .iter()
                .find(|row| row.key == TrackerKey(1))
                .unwrap()
                .standby
        );
    }

    #[test]
    fn unidentified_standby_has_a_row_after_disconnect_and_stop_clears_it() {
        let mut state = State::default();
        add(&mut state, 0, 1, None);
        apply(
            &mut state,
            100,
            Event::Standby {
                tracker: TrackerKey(1),
            },
        );
        apply(
            &mut state,
            350,
            Event::TrackerRemoved {
                tracker: TrackerKey(1),
                usb: false,
            },
        );
        let snapshot = state.snapshot(LogTime(1_000));
        assert_eq!(snapshot.devices.len(), 1);
        assert!(snapshot.devices[0].standby);
        assert!(snapshot.devices[0].serial.is_none());
        apply(&mut state, 2_000, Event::ServerStopped);
        assert!(state.snapshot(LogTime(2_000)).devices.is_empty());
    }

    #[test]
    fn late_identity_is_not_a_new_connection() {
        let mut state = State::default();
        add(&mut state, 0, 1, None);
        apply(
            &mut state,
            100,
            Event::Standby {
                tracker: TrackerKey(1),
            },
        );
        apply(
            &mut state,
            200,
            Event::SerialKnown {
                tracker: TrackerKey(1),
                serial: Serial("STANDBY-SYNTHETIC-1".into()),
                hub_number: None,
                firmware: None,
            },
        );
        assert!(state.snapshot(LogTime(200)).devices[0].standby);
        apply(
            &mut state,
            350,
            Event::TrackerRemoved {
                tracker: TrackerKey(1),
                usb: false,
            },
        );
        assert!(state.snapshot(LogTime(350)).devices[0].standby);
    }
}
