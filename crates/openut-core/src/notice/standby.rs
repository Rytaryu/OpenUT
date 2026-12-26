//! One VR notice for each connection that ended in standby after a long loss.

use std::collections::BTreeMap;

use crate::event::Event;
use crate::rules::{Detection, RuleId, Rules, Step};
use crate::state::{ConnId, Snapshot};
use crate::tracker::TrackerKey;

use super::NoticeScheduler;

#[derive(Default)]
pub(crate) struct StandbyNotices {
    allowed: bool,
    /// The episodes the caller has not taken yet, by the connection that ended.
    pending: BTreeMap<ConnId, u64>,
}

impl StandbyNotices {
    /// A tracker that goes off while this is not allowed is never announced later.
    pub(crate) fn set_allowed(&mut self, on: bool, notices: &mut NoticeScheduler) {
        self.allowed = on;
        if !on {
            for episode in std::mem::take(&mut self.pending).into_values() {
                notices.cancel(episode);
            }
        }
    }

    pub(crate) fn observe(
        &mut self,
        event: &Event,
        before: &Snapshot,
        after: &Snapshot,
        notices: &mut NoticeScheduler,
        rules: &mut Rules,
    ) {
        // The mark outlives the connection and ends when the tracker is back,
        // under the same key or with the same serial.
        self.pending.retain(|&conn, episode| {
            let off = after
                .trackers
                .iter()
                .any(|tracker| tracker.conn == conn && tracker.standby);
            if !off {
                notices.cancel(*episode);
            }
            off
        });
        let Event::Standby { tracker: key } = event else {
            return;
        };
        let standby = |snapshot: &Snapshot, key: TrackerKey| {
            snapshot
                .trackers
                .iter()
                .find(|tracker| tracker.key == key && tracker.standby)
                .cloned()
        };
        let Some(tracker) = standby(after, *key) else {
            return;
        };
        let repeated = standby(before, *key).is_some_and(|earlier| earlier.conn == tracker.conn);
        if repeated || !self.allowed {
            return;
        }
        let episode = rules.allocate_episode();
        let queued = notices.standby(
            &Detection {
                rule: RuleId::N2,
                tracker: Some(tracker.key),
                episode,
                serial: tracker.serial,
                conn: Some(tracker.conn),
                host_wifi_queried: None,
                at: after.at,
                step: Step::Raised,
            },
            after,
        );
        if queued {
            self.pending.insert(tracker.conn, episode);
        }
    }

    /// The connections and episodes are numbered from the start again.
    pub(crate) fn rebuild(&mut self) {
        self.pending.clear();
    }

    pub(crate) fn mark_delivered(&mut self, episode: u64) {
        self.pending.retain(|_, pending| *pending != episode);
    }
}
