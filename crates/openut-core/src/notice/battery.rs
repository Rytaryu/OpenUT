//! One-shot battery notices derived from connected trackers' latest readings.

use std::collections::{BTreeMap, BTreeSet};

use crate::event::Battery;
use crate::rules::{Detection, RuleId, Rules, Step};
use crate::state::{ConnId, Phase, Snapshot};
use crate::tracker::Serial;

use super::NoticeScheduler;

#[derive(Default)]
struct Reading {
    battery: Option<Battery>,
    serial: Option<Serial>,
    announced_without_serial: bool,
    pending: Option<u64>,
}

pub(crate) struct BatteryNotices {
    threshold: u8,
    readings: BTreeMap<ConnId, Reading>,
    announced: BTreeSet<Serial>,
    catching_up: bool,
    hub_down: bool,
}

impl BatteryNotices {
    pub(crate) fn new(threshold: u8) -> Self {
        Self {
            threshold,
            readings: BTreeMap::new(),
            announced: BTreeSet::new(),
            catching_up: false,
            hub_down: false,
        }
    }

    pub(crate) fn observe(
        &mut self,
        snapshot: &Snapshot,
        notices: &mut NoticeScheduler,
        rules: &mut Rules,
    ) {
        self.refresh(snapshot, notices, rules, false);
    }

    pub(crate) fn set_catching_up(
        &mut self,
        on: bool,
        snapshot: &Snapshot,
        notices: &mut NoticeScheduler,
        rules: &mut Rules,
    ) {
        if self.catching_up == on {
            return;
        }
        self.catching_up = on;
        if on {
            self.clear_pending();
        } else {
            self.refresh(snapshot, notices, rules, true);
        }
    }

    pub(crate) fn set_hub_down(&mut self, on: bool) {
        self.hub_down = on;
        if on {
            self.clear_pending();
        }
    }

    pub(crate) fn rebuild(&mut self) {
        self.readings.clear();
    }

    pub(crate) fn mark_delivered(&mut self, episode: u64) {
        if let Some(reading) = self
            .readings
            .values_mut()
            .find(|reading| reading.pending == Some(episode))
        {
            reading.pending = None;
            if let Some(serial) = &reading.serial {
                self.announced.insert(serial.clone());
            } else {
                reading.announced_without_serial = true;
            }
        }
    }

    fn clear_pending(&mut self) {
        for reading in self.readings.values_mut() {
            reading.pending = None;
        }
    }

    fn refresh(
        &mut self,
        snapshot: &Snapshot,
        notices: &mut NoticeScheduler,
        rules: &mut Rules,
        resumed: bool,
    ) {
        let connected = || {
            snapshot
                .trackers
                .iter()
                .filter(|tracker| tracker.phase != Phase::Disconnected)
        };
        self.readings.retain(|conn, reading| {
            let active = connected().any(|tracker| tracker.conn == *conn);
            if !active && let Some(episode) = reading.pending {
                notices.cancel_battery(episode);
            }
            active
        });
        for tracker in connected() {
            let reading = self.readings.entry(tracker.conn).or_default();
            reading.serial.clone_from(&tracker.serial);
            if let Some(serial) = &reading.serial
                && reading.announced_without_serial
            {
                // Learning a serial links the current connection to future ones.
                self.announced.insert(serial.clone());
                reading.announced_without_serial = false;
            }
            let Some(battery) = tracker.battery else {
                // Log records never clear a known value. A direct update can take
                // it back, and the next value then starts over.
                if reading.battery.take().is_some()
                    && let Some(episode) = reading.pending.take()
                {
                    notices.cancel_battery(episode);
                }
                continue;
            };
            let previous = reading.battery.replace(battery);
            let charging = battery.charging == Some(true);
            // Historical readings during rebuild cannot reset a delivered notice.
            // The current reading at the end of catch-up can reset it.
            if !self.catching_up
                && (charging || battery.percent >= self.threshold.saturating_add(5))
            {
                if let Some(serial) = &reading.serial {
                    self.announced.remove(serial);
                }
                reading.announced_without_serial = false;
            }
            if charging || battery.percent >= self.threshold {
                if let Some(episode) = reading.pending.take() {
                    notices.cancel_battery(episode);
                }
                continue;
            }
            let was_above = previous.is_none_or(|value| value.percent >= self.threshold);
            let already_announced = reading.announced_without_serial
                || reading
                    .serial
                    .as_ref()
                    .is_some_and(|serial| self.announced.contains(serial));
            if !self.catching_up
                && !self.hub_down
                && (resumed || was_above)
                && !already_announced
                && reading.pending.is_none()
            {
                let episode = rules.allocate_episode();
                reading.pending = Some(episode);
                notices.battery_low(
                    &Detection {
                        rule: RuleId::B1,
                        tracker: Some(tracker.key),
                        episode,
                        serial: reading.serial.clone(),
                        conn: Some(tracker.conn),
                        host_wifi_queried: None,
                        at: snapshot.at,
                        step: Step::Raised,
                    },
                    snapshot,
                    battery.percent,
                );
            }
        }
    }
}
