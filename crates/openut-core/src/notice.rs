//! Log-time notice delivery and live notice state (watcher design §7.1).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use crate::rules::{Detection, RuleId, Step, after};
use crate::state::{ConnId, Snapshot};
use crate::time::LogTime;
use crate::tracker::{Serial, TrackerKey, TrackerLabel, host_label, target_label};

pub(crate) mod battery;
pub(crate) mod standby;
#[cfg(test)]
mod tests;

const RECONNECTED_DISPLAY_S: u64 = 30;
const CHANNELS: [Channel; 2] = [Channel::Vr, Channel::Desktop];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Channel {
    Vr,
    #[default]
    Desktop,
}

impl Channel {
    const fn index(self) -> usize {
        match self {
            Self::Vr => 0,
            Self::Desktop => 1,
        }
    }
}

/// Selects the push destination at the current SteamVR state.
pub const fn route(rule: RuleId, steamvr_running: bool) -> Option<Channel> {
    match rule {
        RuleId::R4 | RuleId::R5 => None,
        RuleId::B1 | RuleId::N2 if steamvr_running => Some(Channel::Vr),
        // The main window already says so on the desktop.
        RuleId::N2 => None,
        RuleId::R1 | RuleId::R2 | RuleId::R3 | RuleId::B1 => Some(Channel::Desktop),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NoticeConfig {
    pub cooldown_s: u64,
    pub min_gap_s: u64,
    pub battery_low_percent: u8,
    /// How long VR shows a notice. The next one waits at least this long, so that
    /// waiting notices can still be withdrawn, grouped and ordered here.
    pub vr_show_s: u64,
    /// Only B1 and N2 reach an outlet, so they get a minimum gap and grouping of their own.
    /// The other notices keep theirs, and SteamVR's state does not affect them.
    pub battery_only_outlets: bool,
}

impl Default for NoticeConfig {
    fn default() -> Self {
        Self {
            cooldown_s: 300,
            min_gap_s: 10,
            battery_low_percent: 20,
            vr_show_s: 0,
            battery_only_outlets: false,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Notice {
    pub rule: RuleId,
    pub tracker: Option<TrackerKey>,
    pub episode: u64,
    pub serial: Option<Serial>,
    pub conn: Option<ConnId>,
    pub step: Step,
    pub at: LogTime,
    pub target: TrackerLabel,
    pub host: Option<TrackerLabel>,
    /// Number of occurrences of a repeated disconnect, including this one.
    pub repetitions: u64,
    /// Number of remaining notices grouped with this push.
    pub other_count: usize,
    pub push: bool,
    pub priority: u8,
    /// The destination of a push. Display-only records have no destination.
    pub channel: Option<Channel>,
    pub battery_percent: Option<u8>,
}

impl Notice {
    fn from_detection(detection: &Detection, snapshot: &Snapshot) -> Self {
        Self {
            rule: detection.rule,
            tracker: detection.tracker,
            episode: detection.episode,
            serial: detection.serial.clone(),
            conn: detection.conn,
            step: detection.step,
            at: detection.at,
            target: target_label(snapshot, detection),
            host: (detection.rule == RuleId::R2 && detection.step == Step::Raised)
                .then(|| host_label(snapshot)),
            repetitions: 1,
            other_count: 0,
            push: false,
            priority: priority(detection.rule),
            channel: None,
            battery_percent: None,
        }
    }
}

struct Subject {
    rule: RuleId,
    tracker: Option<TrackerKey>,
    serial: Option<Serial>,
}

impl Subject {
    fn of(notice: &Notice) -> Self {
        Self {
            rule: notice.rule,
            tracker: notice.tracker,
            serial: notice.serial.clone(),
        }
    }

    fn matches(&self, notice: &Notice) -> bool {
        self.rule == notice.rule
            && match (&self.serial, &notice.serial) {
                (Some(earlier), Some(current)) => earlier == current,
                _ => self.tracker == notice.tracker,
            }
    }
}

struct Active {
    notice: Notice,
    delivered: Option<Delivered>,
    muted: bool,
}

struct Delivered {
    subject: Subject,
    step: Step,
}

struct CooldownEnd {
    subject: Subject,
    at: LogTime,
    undrained_episode: Option<u64>,
}

struct DisconnectSeries {
    subject: Subject,
    at: LogTime,
    repeats: u64,
}

enum Outgoing {
    Notice(Notice),
    Prepared {
        channel: Channel,
        at: LogTime,
        candidates: Vec<Notice>,
    },
}

struct Waiting {
    notice: Notice,
    channel: Channel,
    since: LogTime,
}

pub(crate) struct NoticeScheduler {
    cfg: NoticeConfig,
    catching_up: bool,
    hub_down: bool,
    sync_suppressed: bool,
    steamvr_running: bool,
    active: BTreeMap<u64, Active>,
    reconnected: BTreeMap<u64, (LogTime, Notice)>,
    waiting: BTreeMap<u64, Waiting>,
    outbox: Vec<Outgoing>,
    last_delivered: [Option<LogTime>; CHANNELS.len()],
    cooldown_ends: Vec<CooldownEnd>,
    disconnects: Vec<DisconnectSeries>,
    rebuilding: Vec<Delivered>,
}

impl NoticeScheduler {
    pub(crate) fn new(cfg: NoticeConfig) -> Self {
        Self {
            cfg,
            catching_up: false,
            hub_down: false,
            sync_suppressed: false,
            steamvr_running: false,
            active: BTreeMap::new(),
            reconnected: BTreeMap::new(),
            waiting: BTreeMap::new(),
            outbox: Vec::new(),
            last_delivered: [None; CHANNELS.len()],
            cooldown_ends: Vec::new(),
            disconnects: Vec::new(),
            rebuilding: Vec::new(),
        }
    }

    pub(crate) fn apply(
        &mut self,
        detection: &Detection,
        snapshot: &Snapshot,
        setup_dismissal: bool,
    ) {
        if !self.catching_up {
            // A replay can rebuild without reopening catch-up. Its live detections
            // must not leave matching candidates for a later rebuild.
            self.rebuilding.clear();
        }
        let mut notice = Notice::from_detection(detection, snapshot);
        let sync_suppressed = self.sync_suppressed && is_sync_rule(notice.rule);
        let channel = route(notice.rule, self.steamvr_running);
        let allowed = channel.is_some() && !self.catching_up && !self.hub_down && !sync_suppressed;
        let previous = self.active.remove(&notice.episode);
        let mut push = false;
        match notice.step {
            Step::Raised | Step::Escalated => {
                if notice.rule == RuleId::R4 && notice.step == Step::Raised {
                    self.count_disconnect(&mut notice);
                }
                let muted = self.hub_down || previous.as_ref().is_some_and(|active| active.muted);
                let delivered = previous.and_then(|active| active.delivered);
                push = allowed
                    && !muted
                    && !already_delivered(delivered.as_ref(), notice.step)
                    && self.eligible(&notice);
                self.active.insert(
                    notice.episode,
                    Active {
                        notice: notice.clone(),
                        delivered,
                        muted,
                    },
                );
            }
            Step::Resolved | Step::Ended => {
                self.waiting.remove(&notice.episode);
                let was_prepared = self.cancel_prepared(notice.episode);
                if let Some(active) = previous.filter(|active| !active.muted) {
                    push = allowed && notice.rule == RuleId::R1 && notice.step == Step::Resolved;
                    // OpenUT holds sync advice at the scheduler. VIVE Hub
                    // setup closes the current sync episode in the rule.
                    let suppressed_end =
                        sync_suppressed || (setup_dismissal && notice.step == Step::Ended);
                    if !self.catching_up && !suppressed_end && cooldown_after_end(notice.rule) {
                        self.cooldown_ends.push(CooldownEnd {
                            subject: Subject::of(&active.notice),
                            at: notice.at,
                            undrained_episode: Some(notice.episode),
                        });
                    }
                }
                if was_prepared {
                    self.prepare_before(notice.at);
                }
                if notice.rule == RuleId::R4 && notice.step == Step::Resolved {
                    self.reconnected.insert(
                        notice.episode,
                        (after(notice.at, RECONNECTED_DISPLAY_S), notice.clone()),
                    );
                }
            }
        }
        if !sync_suppressed {
            self.emit(notice, channel.filter(|_| push));
        }
    }

    pub(crate) fn battery_low(&mut self, detection: &Detection, snapshot: &Snapshot, percent: u8) {
        if self.hub_down {
            return;
        }
        let mut notice = Notice::from_detection(detection, snapshot);
        notice.battery_percent = Some(percent);
        let channel = route(RuleId::B1, self.steamvr_running);
        if self.catching_up {
            if let Some(channel) = channel {
                self.enqueue(notice, channel);
            }
        } else {
            self.emit(notice, channel);
        }
    }

    /// Hands over an N2 for VR. There is no other outlet for it, so without
    /// SteamVR it is dropped instead of being recorded for later.
    pub(crate) fn standby(&mut self, detection: &Detection, snapshot: &Snapshot) -> bool {
        let channel =
            route(RuleId::N2, self.steamvr_running).filter(|_| !self.catching_up && !self.hub_down);
        if channel.is_some() {
            self.emit(Notice::from_detection(detection, snapshot), channel);
        }
        channel.is_some()
    }

    /// Withdraws a B1 or N2 that the caller has not taken yet.
    pub(crate) fn cancel(&mut self, episode: u64) {
        self.waiting.remove(&episode);
        self.cancel_prepared(episode);
    }

    fn gap_s(&self, channel: Channel) -> u64 {
        match channel {
            Channel::Vr => self.cfg.min_gap_s.max(self.cfg.vr_show_s),
            Channel::Desktop => self.cfg.min_gap_s,
        }
    }

    fn count_disconnect(&mut self, notice: &mut Notice) {
        // The display groups repeated disconnects by event time, independently
        // of which notifications are delivered.
        if let Some(previous) = self.disconnects.iter_mut().rev().find(|previous| {
            within_cooldown(previous.at, notice.at, self.cfg.cooldown_s)
                && previous.subject.matches(notice)
        }) {
            previous.repeats = previous.repeats.saturating_add(1);
            notice.repetitions = previous.repeats;
        } else {
            self.disconnects.push(DisconnectSeries {
                subject: Subject::of(notice),
                at: notice.at,
                repeats: 1,
            });
        }
    }

    fn eligible(&self, notice: &Notice) -> bool {
        if notice.step != Step::Raised {
            return notice.rule == RuleId::R1 && notice.step == Step::Escalated;
        }
        if cooldown_after_end(notice.rule) {
            return !self.cooldown_ends.iter().any(|previous| {
                within_cooldown(previous.at, notice.at, self.cfg.cooldown_s)
                    && previous.subject.matches(notice)
            });
        }
        true
    }

    fn emit(&mut self, notice: Notice, destination: Option<Channel>) {
        if let Some(channel) = destination {
            let gap_elapsed = self
                .last_push(channel)
                .is_none_or(|last| after(last, self.gap_s(channel)) <= notice.at);
            if gap_elapsed && self.waiting.values().all(|entry| entry.channel != channel) {
                let at = notice.at;
                self.prepare(vec![notice], channel, at);
                return;
            }
            self.enqueue(notice.clone(), channel);
        }
        self.outbox.push(Outgoing::Notice(notice));
    }

    fn enqueue(&mut self, notice: Notice, channel: Channel) {
        self.waiting.insert(
            notice.episode,
            Waiting {
                channel,
                since: notice.at,
                notice,
            },
        );
    }

    fn last_push(&self, channel: Channel) -> Option<LogTime> {
        self.outbox
            .iter()
            .rev()
            .find_map(|outgoing| match outgoing {
                Outgoing::Prepared {
                    channel: prepared,
                    at,
                    ..
                } if *prepared == channel => Some(*at),
                _ => None,
            })
            .or(self.last_delivered[channel.index()])
    }

    fn push_deadline(&self, channel: Channel) -> Option<LogTime> {
        let first = self
            .waiting
            .values()
            .filter(|entry| entry.channel == channel)
            .map(|entry| entry.since)
            .min()?;
        Some(
            self.last_push(channel)
                .map_or(first, |last| first.max(after(last, self.gap_s(channel)))),
        )
    }

    fn next_push(&self) -> Option<(Channel, LogTime)> {
        CHANNELS
            .into_iter()
            .filter_map(|channel| self.push_deadline(channel).map(|at| (channel, at)))
            .min_by_key(|(_, at)| *at)
    }

    pub(crate) fn next_deadline(&self) -> Option<LogTime> {
        self.next_push()
            .into_iter()
            .map(|(_, at)| at)
            .chain(self.reconnected.values().map(|(until, _)| *until))
            .min()
    }

    pub(crate) fn advance_to(&mut self, to: LogTime) {
        self.prepare_before(to);
        self.reconnected.retain(|_, (until, _)| *until > to);
        let cooldown = self.cfg.cooldown_s;
        self.disconnects
            .retain(|previous| after(previous.at, cooldown) >= to);
        if !self.catching_up && self.rebuilding.is_empty() {
            self.cooldown_ends
                .retain(|previous| after(previous.at, cooldown) >= to);
        }
    }

    fn prepare_before(&mut self, to: LogTime) {
        while let Some((channel, at)) = self.next_push().filter(|(_, at)| *at < to) {
            self.prepare_batch(channel, at);
        }
    }

    fn prepare_batch(&mut self, channel: Channel, at: LogTime) {
        let due = |entry: &Waiting| entry.channel == channel && entry.since <= at;
        // An N2 goes first and is only counted together with other N2s, because a
        // low battery asks for something else. The rest waits for the next gap.
        let standby = self
            .waiting
            .values()
            .any(|entry| due(entry) && entry.notice.rule == RuleId::N2);
        let mut waiting = Vec::new();
        self.waiting.retain(|_, entry| {
            if due(entry) && (!standby || entry.notice.rule == RuleId::N2) {
                waiting.push(entry.notice.clone());
                false
            } else {
                true
            }
        });
        waiting.sort_by_key(|notice| (Reverse(notice.priority), notice.at, notice.episode));
        if self.gap_s(channel) == 0 {
            for notice in waiting {
                self.prepare(vec![notice], channel, at);
            }
        } else {
            self.prepare(waiting, channel, at);
        }
    }

    fn prepare(&mut self, candidates: Vec<Notice>, channel: Channel, at: LogTime) {
        if !candidates.is_empty() {
            self.outbox.push(Outgoing::Prepared {
                channel,
                at,
                candidates,
            });
        }
    }

    fn cancel_prepared(&mut self, episode: u64) -> bool {
        let mut cancelled = false;
        for outgoing in &mut self.outbox {
            let Outgoing::Prepared { at, candidates, .. } = outgoing else {
                continue;
            };
            let Some(index) = candidates
                .iter()
                .position(|notice| notice.episode == episode)
            else {
                continue;
            };
            cancelled = true;
            let mut withdrawn = candidates.remove(index);
            if candidates.is_empty() {
                withdrawn.at = *at;
                *outgoing = Outgoing::Notice(withdrawn);
            }
        }
        cancelled
    }

    pub(crate) fn live(&self) -> Vec<Notice> {
        self.active
            .values()
            .filter(|active| !self.sync_suppressed || !is_sync_rule(active.notice.rule))
            .map(|active| active.notice.clone())
            .chain(self.reconnected.values().map(|(_, notice)| notice.clone()))
            .collect()
    }

    pub(crate) fn sync_suppressed(&self) -> bool {
        self.sync_suppressed
    }

    pub(crate) fn set_sync_suppressed(&mut self, on: bool, now: LogTime) {
        self.sync_suppressed = on;
        if on {
            self.waiting
                .retain(|_, waiting| !is_sync_rule(waiting.notice.rule));
            self.outbox.retain_mut(|outgoing| match outgoing {
                Outgoing::Notice(notice) => !is_sync_rule(notice.rule),
                Outgoing::Prepared { candidates, .. } => {
                    candidates.retain(|notice| !is_sync_rule(notice.rule));
                    !candidates.is_empty()
                }
            });
            return;
        }
        if self.catching_up || self.hub_down {
            return;
        }
        let resumed: Vec<_> = self
            .active
            .values()
            .filter_map(|active| {
                let notice = &active.notice;
                if !is_sync_rule(notice.rule)
                    || active.muted
                    || already_delivered(active.delivered.as_ref(), notice.step)
                    || !self.eligible(notice)
                {
                    return None;
                }
                let channel = route(notice.rule, self.steamvr_running)?;
                let mut notice = notice.clone();
                notice.at = now;
                Some((notice, channel))
            })
            .collect();
        for (notice, channel) in resumed {
            self.enqueue(notice, channel);
        }
        self.prepare_ready(now);
    }

    pub(crate) fn set_steamvr_running(&mut self, on: bool, now: LogTime) {
        if self.steamvr_running == on {
            return;
        }
        self.steamvr_running = on;
        self.waiting.retain(|_, entry| {
            let Some(channel) = route(entry.notice.rule, on) else {
                return false;
            };
            if entry.channel != channel {
                entry.channel = channel;
                entry.since = entry.since.max(now);
            }
            true
        });

        // A staged candidate has not left the engine until drain. Keep its old
        // slot only if its destination still matches the current SteamVR state.
        let mut moved = Vec::new();
        self.outbox.retain_mut(|outgoing| {
            let Outgoing::Prepared {
                channel,
                candidates,
                ..
            } = outgoing
            else {
                return true;
            };
            candidates.retain(|notice| {
                let Some(destination) = route(notice.rule, on) else {
                    return false;
                };
                if destination == *channel {
                    return true;
                }
                moved.push(Waiting {
                    notice: notice.clone(),
                    channel: destination,
                    since: notice.at.max(now),
                });
                false
            });
            !candidates.is_empty()
        });
        for entry in moved {
            self.waiting.insert(entry.notice.episode, entry);
        }
        if !self.catching_up {
            self.prepare_ready(now);
        }
    }

    pub(crate) fn set_catching_up(&mut self, on: bool, now: LogTime) {
        if self.catching_up == on {
            return;
        }
        self.catching_up = on;
        if on {
            self.cancel_undrained(false);
            return;
        }

        let mut previous = std::mem::take(&mut self.rebuilding);
        let mut active = std::mem::take(&mut self.active);
        for entry in active.values_mut() {
            let Some(channel) = route(entry.notice.rule, self.steamvr_running) else {
                continue;
            };
            if let Some((index, _)) = previous
                .iter()
                .enumerate()
                .filter(|(_, push)| push.subject.matches(&entry.notice))
                .max_by_key(|(_, push)| {
                    push.subject.serial.is_some() && entry.notice.serial.is_some()
                })
            {
                entry.delivered = Some(previous.remove(index));
            }
            entry.muted |= self.hub_down;
            if !entry.muted
                && (!self.sync_suppressed || !is_sync_rule(entry.notice.rule))
                && !already_delivered(entry.delivered.as_ref(), entry.notice.step)
                && self.eligible(&entry.notice)
            {
                let mut notice = entry.notice.clone();
                notice.at = now;
                self.enqueue(notice, channel);
            }
        }
        self.active = active;
        self.prepare_ready(now);
    }

    fn prepare_ready(&mut self, now: LogTime) {
        for channel in CHANNELS {
            if self
                .push_deadline(channel)
                .is_some_and(|deadline| deadline <= now)
            {
                self.prepare_batch(channel, now);
            }
        }
    }

    pub(crate) fn set_hub_down(&mut self, on: bool) {
        self.hub_down = on;
        if on {
            self.cancel_undrained(true);
        }
    }

    fn cancel_undrained(&mut self, mute: bool) {
        let mut cancelled: BTreeSet<_> = self.waiting.keys().copied().collect();
        self.waiting.clear();
        for outgoing in &mut self.outbox {
            if let Outgoing::Prepared { at, candidates, .. } = outgoing {
                cancelled.extend(candidates.iter().map(|notice| notice.episode));
                if !candidates.is_empty() {
                    // Preserve the original selection as a non-delivery record.
                    let mut withdrawn = candidates.remove(0);
                    withdrawn.at = *at;
                    *outgoing = Outgoing::Notice(withdrawn);
                }
            }
        }
        if mute {
            for episode in &cancelled {
                if let Some(active) = self.active.get_mut(episode) {
                    active.muted = true;
                }
            }
        }
        self.cooldown_ends.retain(|end| {
            end.undrained_episode
                .is_none_or(|episode| !cancelled.contains(&episode))
        });
    }

    pub(crate) fn rebuild(&mut self) {
        self.cancel_undrained(false);
        self.rebuilding.extend(
            std::mem::take(&mut self.active)
                .into_values()
                .filter_map(|active| active.delivered),
        );
        self.reconnected.clear();
        self.disconnects.clear();
        self.outbox.clear();
    }

    /// Delivery counts only once the caller takes the notice output.
    #[cfg(test)]
    pub(crate) fn drain(&mut self) -> Vec<Notice> {
        self.drain_with(|_| {})
    }

    /// Reports the episode of every B1 and N2 taken, including grouped ones.
    pub(crate) fn drain_with(&mut self, mut delivered: impl FnMut(u64)) -> Vec<Notice> {
        let mut output = Vec::new();
        for outgoing in std::mem::take(&mut self.outbox) {
            match outgoing {
                Outgoing::Notice(notice) => output.push(notice),
                Outgoing::Prepared {
                    channel,
                    at,
                    candidates,
                } => {
                    self.last_delivered[channel.index()] = Some(at);
                    for candidate in &candidates {
                        self.mark_delivered(candidate);
                        if matches!(candidate.rule, RuleId::B1 | RuleId::N2) {
                            delivered(candidate.episode);
                        }
                    }
                    let other_count = candidates.len().saturating_sub(1);
                    if let Some(mut winner) = candidates.into_iter().next() {
                        winner.at = at;
                        winner.other_count = other_count;
                        winner.push = true;
                        winner.channel = Some(channel);
                        output.push(winner);
                    }
                }
            }
        }
        for end in &mut self.cooldown_ends {
            end.undrained_episode = None;
        }
        output
    }

    fn mark_delivered(&mut self, notice: &Notice) {
        if let Some(active) = self.active.get_mut(&notice.episode) {
            active.delivered = Some(Delivered {
                subject: Subject::of(notice),
                step: notice.step,
            });
        }
    }
}

fn already_delivered(delivered: Option<&Delivered>, step: Step) -> bool {
    delivered.is_some_and(|push| push.step == step || push.step == Step::Escalated)
}

fn within_cooldown(previous: LogTime, current: LogTime, seconds: u64) -> bool {
    previous <= current && current < after(previous, seconds)
}

pub(crate) fn is_sync_rule(rule: RuleId) -> bool {
    matches!(rule, RuleId::R2 | RuleId::R3)
}

fn cooldown_after_end(rule: RuleId) -> bool {
    is_sync_rule(rule)
}

fn priority(rule: RuleId) -> u8 {
    match rule {
        RuleId::R1 => 5,
        RuleId::R4 => 4,
        RuleId::R3 => 3,
        RuleId::R2 => 2,
        RuleId::R5 => 1,
        RuleId::B1 | RuleId::N2 => 0,
    }
}
