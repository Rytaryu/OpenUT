//! Drives tracker state, detection, and notices from ordered log records without I/O.

use std::collections::BTreeMap;

use crate::event::{Battery, Event, MapCreationKind, Timed};
use crate::notice::battery::BatteryNotices;
use crate::notice::standby::StandbyNotices;
use crate::notice::{Notice, NoticeConfig, NoticeScheduler, is_sync_rule};
use crate::rules::{Detection, Rules, RulesConfig};
use crate::state::{DEFAULT_DUP_MS, Snapshot, State};
use crate::summary::{Summaries, Summary, SummaryConfig, SummarySource};
use crate::time::{LogDate, LogTime, UtcOffset};
use crate::tracker::TrackerKey;

#[cfg(test)]
mod battery_outlet_tests;
#[cfg(test)]
mod battery_tests;
#[cfg(test)]
mod notices_tests;
#[cfg(test)]
mod standby_tests;
#[cfg(test)]
mod tests;

const DAY_MS: i64 = 86_400_000;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct EngineConfig {
    pub rules: RulesConfig,
    pub state: StateConfig,
    pub notice: NoticeConfig,
    pub summary: SummaryConfig,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StateConfig {
    pub dup_ms: i64,
}

impl Default for StateConfig {
    fn default() -> Self {
        Self {
            dup_ms: DEFAULT_DUP_MS,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileKind {
    Server,
    Driver,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LineQuality {
    Other,
    Unparsed,
    NoHeader,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LineCounts {
    pub lines: u64,
    pub other: u64,
    pub unparsed: u64,
    pub no_header: u64,
}

impl LineCounts {
    fn record(&mut self, quality: Option<LineQuality>) {
        self.lines = self.lines.saturating_add(1);
        let count = match quality {
            Some(LineQuality::Other) => &mut self.other,
            Some(LineQuality::Unparsed) => &mut self.unparsed,
            Some(LineQuality::NoHeader) => &mut self.no_header,
            None => return,
        };
        *count = count.saturating_add(1);
    }

    fn merge(&mut self, other: Self) {
        self.lines = self.lines.saturating_add(other.lines);
        self.other = self.other.saturating_add(other.other);
        self.unparsed = self.unparsed.saturating_add(other.unparsed);
        self.no_header = self.no_header.saturating_add(other.no_header);
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct EngineStats {
    pub time_regressions: u64,
    pub power_offs: u64,
    pub long_losses: u64,
    /// Notification deliveries committed by `Engine::drain`.
    pub pushes: u64,
    pub server: LineCounts,
    pub driver: LineCounts,
    pub driver_days: BTreeMap<LogDate, LineCounts>,
}

impl EngineStats {
    /// Accumulates counts from separate replay segments.
    pub fn merge(&mut self, other: Self) {
        self.time_regressions = self.time_regressions.saturating_add(other.time_regressions);
        self.power_offs = self.power_offs.saturating_add(other.power_offs);
        self.long_losses = self.long_losses.saturating_add(other.long_losses);
        self.pushes = self.pushes.saturating_add(other.pushes);
        self.server.merge(other.server);
        self.driver.merge(other.driver);
        for (day, counts) in other.driver_days {
            self.driver_days.entry(day).or_default().merge(counts);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    Detection(Detection),
    Notice(Notice),
    DayClosed(Box<Summary>),
}

pub struct Engine {
    cfg: EngineConfig,
    state: State,
    rules: Rules,
    now: Option<LogTime>,
    last_server_row: Option<LogTime>,
    offset: UtcOffset,
    detections: Vec<Detection>,
    detection_offsets: Vec<UtcOffset>,
    notices: NoticeScheduler,
    /// The schedule for B1 and N2 with `NoticeConfig::battery_only_outlets`.
    battery_schedule: Option<NoticeScheduler>,
    battery_notices: BatteryNotices,
    standby_notices: StandbyNotices,
    summaries: Summaries,
    closed_days: Vec<Summary>,
    stats: EngineStats,
}

impl Engine {
    pub fn new(mut cfg: EngineConfig) -> Self {
        let r4 = &cfg.rules.r4;
        cfg.summary.map_time_wait_s = cfg.summary.map_time_wait_s.min(u64::MAX - 1);
        cfg.summary.finalize_delay_s = cfg
            .summary
            .finalize_delay_s
            .max(r4.notice_after_s)
            .max(r4.burst_s)
            .max(r4.server_s)
            .max(cfg.rules.r5.wait_s)
            .max(cfg.summary.map_time_wait_s + 1);
        Self {
            state: State::new(cfg.state.dup_ms),
            notices: NoticeScheduler::new(cfg.notice.clone()),
            battery_schedule: cfg
                .notice
                .battery_only_outlets
                .then(|| NoticeScheduler::new(cfg.notice.clone())),
            battery_notices: BatteryNotices::new(cfg.notice.battery_low_percent),
            standby_notices: StandbyNotices::default(),
            cfg,
            rules: Rules::default(),
            now: None,
            last_server_row: None,
            offset: UtcOffset(0),
            detections: Vec::new(),
            detection_offsets: Vec::new(),
            summaries: Summaries::default(),
            closed_days: Vec::new(),
            stats: EngineStats::default(),
        }
    }

    pub fn now(&self) -> Option<LogTime> {
        self.now
    }

    /// Runs rule timers and closes summaries with deadlines strictly before `at`.
    /// Server records at `at` can still cancel rule timers scheduled for that instant.
    pub fn advance_to(&mut self, at: LogTime) {
        let delay_s = self.cfg.summary.finalize_delay_s;
        while let Some(cutoff) = self
            .summaries
            .next_close_deadline(delay_s)
            .filter(|&cutoff| cutoff < at)
        {
            self.advance_timers_to(cutoff);
            self.closed_days
                .extend(self.summaries.close_days(cutoff, delay_s));
        }
        self.advance_timers_to(at);
    }

    fn advance_timers_to(&mut self, at: LogTime) {
        if self.now.is_some_and(|now| now >= at) {
            return;
        }
        let first = self.detections.len();
        let power_offs = self
            .rules
            .advance(at, &self.state, &self.cfg.rules, &mut self.detections);
        self.stats.power_offs = self
            .stats
            .power_offs
            .saturating_add(power_offs.len() as u64);
        for cut in power_offs {
            self.summaries.power_off(
                cut.at,
                cut.offset,
                cut.tracker,
                cut.conn,
                cut.serial.as_ref(),
            );
        }
        self.record_detections(first, false);
        for schedule in self.schedules() {
            schedule.advance_to(at);
        }
        let long_losses = self
            .summaries
            .advance_to(at, self.offset, self.cfg.rules.r5.wait_s);
        self.stats.long_losses = self.stats.long_losses.saturating_add(long_losses);
        self.now = Some(at);
    }

    pub fn apply(&mut self, timed: Timed) {
        let order_at = timed.at;
        self.apply_ordered(timed, order_at);
    }

    /// Applies an event with the order time assigned by its source stream.
    pub fn apply_ordered(&mut self, mut timed: Timed, order_at: LogTime) {
        if let Event::UserPowerOff { tracker } = timed.event {
            self.rules
                .remember_user_power_off(tracker, timed.at, order_at);
            return;
        }
        if let Event::PowerOffNotice { tracker } = timed.event {
            self.record_driver_record(Some((timed.at, timed.offset)), None, Some(order_at), None);
            self.rules
                .remember_driver_event(tracker, timed.at, order_at, &self.cfg.rules);
            return;
        }
        self.stats.server.record(None);
        let logged_offset = timed.offset;
        let before = self.snapshot();
        timed.at = self.observe_server_line(timed.at, timed.offset, order_at, &before, None);
        timed.offset = self.offset;
        let update = self.state.apply(&timed);
        let after = self.snapshot();
        self.summaries.event(&timed, &before, &after, &update);
        self.summaries
            .map_event(&timed, logged_offset, self.cfg.summary.map_time_wait_s);
        if update.out_of_order
            && let Some(source) = self.summaries.source(None)
        {
            source.out_of_order = source.out_of_order.saturating_add(1);
        }
        let first = self.detections.len();
        self.rules.apply(
            &timed,
            &update.connections,
            &self.state,
            &self.cfg.rules,
            &mut self.detections,
        );
        let setup_dismissal = matches!(
            timed.event,
            Event::MapCreation {
                kind: MapCreationKind::Start | MapCreationKind::End
            }
        );
        self.record_detections(first, setup_dismissal);
        self.standby_notices.observe(
            &timed.event,
            &before,
            &after,
            self.battery_schedule.as_mut().unwrap_or(&mut self.notices),
            &mut self.rules,
        );
        self.observe_batteries(&after);
    }

    /// Updates a connected tracker's battery without a log record. Only B1 notices
    /// use it: phases, rules, summaries and other notices stay as they are.
    /// `None` takes the value back, which discards a B1 that is still waiting.
    pub fn observe_battery(&mut self, tracker: TrackerKey, battery: Option<Battery>) {
        if self.state.set_battery(tracker, battery) {
            self.observe_batteries(&self.snapshot());
        }
    }

    fn observe_batteries(&mut self, snapshot: &Snapshot) {
        self.battery_notices.observe(
            snapshot,
            self.battery_schedule.as_mut().unwrap_or(&mut self.notices),
            &mut self.rules,
        );
    }

    fn schedules(&mut self) -> impl Iterator<Item = &mut NoticeScheduler> {
        std::iter::once(&mut self.notices).chain(&mut self.battery_schedule)
    }

    pub fn note_line(&mut self, file: FileKind, at: Option<LogTime>, quality: LineQuality) {
        self.note_line_at(file, at.map(|at| (at, self.offset)), quality);
    }

    /// Records the offset of a line with a parsed header, including a driver's
    /// records outside the server's current day.
    pub fn note_line_at(
        &mut self,
        file: FileKind,
        at: Option<(LogTime, UtcOffset)>,
        quality: LineQuality,
    ) {
        self.note_line_in_file(file, None, at, quality);
    }

    /// Uses the file's date for records without a readable header.
    pub fn note_line_in_file(
        &mut self,
        file: FileKind,
        file_date: Option<LogDate>,
        at: Option<(LogTime, UtcOffset)>,
        quality: LineQuality,
    ) {
        self.note_line_in_file_ordered(file, file_date, at, at.map(|(at, _)| at), quality);
    }

    /// Records a non-event line, retaining its content time and stream order time.
    pub fn note_line_in_file_ordered(
        &mut self,
        file: FileKind,
        file_date: Option<LogDate>,
        at: Option<(LogTime, UtcOffset)>,
        order_at: Option<LogTime>,
        quality: LineQuality,
    ) {
        match file {
            FileKind::Server => {
                self.stats.server.record(Some(quality));
                if let Some((at, offset)) = at {
                    let before = self.snapshot();
                    self.observe_server_line(
                        at,
                        offset,
                        order_at.unwrap_or(at),
                        &before,
                        Some(quality),
                    );
                } else if let Some(source) = self.summary_source(file_date) {
                    count_server_record(source, Some(quality));
                }
            }
            FileKind::Driver => self.record_driver_record(at, file_date, order_at, Some(quality)),
        }
    }

    /// Driver records through this inclusive instant must arrive before server
    /// time can move beyond it.
    pub fn driver_needed_through(&self) -> Option<LogTime> {
        let now = self.now?;
        // Wall ticks may close summaries without changing the server's input day.
        let basis = self.last_server_row.unwrap_or(now);
        let local_ms =
            (basis.0.rem_euclid(DAY_MS) + i64::from(self.offset.0) * 60_000).rem_euclid(DAY_MS);
        let day_end = LogTime(basis.0.saturating_add(DAY_MS - 1 - local_ms));
        if self.cfg.rules.r4.exclude_power_off
            && let Some(deadline) = self.rules.r4_deadline()
        {
            return Some(deadline.min(day_end));
        }
        Some(day_end)
    }

    pub fn next_deadline(&self) -> Option<LogTime> {
        // An idle tick closes a summary as soon as the clock passes its cutoff.
        let summary_tick = self
            .summaries
            .next_close_deadline(self.cfg.summary.finalize_delay_s)
            .and_then(|cutoff| cutoff.0.checked_add(1).map(LogTime));
        self.rules
            .next_deadline()
            .into_iter()
            .chain(self.notices.next_deadline())
            .chain(
                self.battery_schedule
                    .as_ref()
                    .and_then(NoticeScheduler::next_deadline),
            )
            .chain(summary_tick)
            .min()
    }

    pub fn set_catching_up(&mut self, on: bool) {
        let snapshot = self.snapshot();
        self.battery_notices.set_catching_up(
            on,
            &snapshot,
            self.battery_schedule.as_mut().unwrap_or(&mut self.notices),
            &mut self.rules,
        );
        for schedule in self.schedules() {
            schedule.set_catching_up(on, snapshot.at);
        }
    }

    /// Suppresses delivery while the app considers Hub stopped or starting.
    pub fn set_hub_down(&mut self, on: bool) {
        self.battery_notices.set_hub_down(on);
        for schedule in self.schedules() {
            schedule.set_hub_down(on);
        }
    }

    /// Holds map synchronization and initial alignment advice during setup.
    pub fn set_sync_suppressed(&mut self, at: LogTime, on: bool) {
        if self.notices.sync_suppressed() == on {
            return;
        }
        if on {
            self.discard_sync_detections();
        } else {
            // Advance through the grace window with the gate still closed.
            self.advance_to(at);
        }
        self.notices
            .set_sync_suppressed(on, self.now.map_or(at, |now| now.max(at)));
    }

    /// Whether a tracker that switches itself off after a long loss is announced
    /// now (N2). Off by default. Turning it off also withdraws waiting notices.
    pub fn set_standby_notices(&mut self, on: bool) {
        self.standby_notices.set_allowed(
            on,
            self.battery_schedule.as_mut().unwrap_or(&mut self.notices),
        );
    }

    /// Selects the current destination for notices intended for VR.
    pub fn set_steamvr_running(&mut self, on: bool) {
        self.battery_schedule
            .as_mut()
            .unwrap_or(&mut self.notices)
            .set_steamvr_running(on, self.now.unwrap_or(LogTime(0)));
    }

    pub fn rebuild(&mut self) {
        self.state = State::new(self.cfg.state.dup_ms);
        self.rules = Rules::default();
        self.now = None;
        self.last_server_row = None;
        self.summaries = Summaries::default();
        self.closed_days.clear();
        self.offset = UtcOffset(0);
        self.detections.clear();
        self.detection_offsets.clear();
        for schedule in self.schedules() {
            schedule.rebuild();
        }
        self.battery_notices.rebuild();
        self.standby_notices.rebuild();
        self.stats = EngineStats {
            pushes: self.stats.pushes,
            ..EngineStats::default()
        };
    }

    pub fn drain(&mut self) -> Vec<Output> {
        self.detection_offsets.clear();
        let mut notices = Vec::new();
        for schedule in std::iter::once(&mut self.notices).chain(&mut self.battery_schedule) {
            notices.extend(schedule.drain_with(|episode| {
                self.battery_notices.mark_delivered(episode);
                self.standby_notices.mark_delivered(episode);
            }));
        }
        let pushes = notices.iter().filter(|notice| notice.push).count() as u64;
        self.stats.pushes = self.stats.pushes.saturating_add(pushes);
        let run_pushes = self.stats.pushes;
        self.detections
            .drain(..)
            .map(Output::Detection)
            .chain(notices.into_iter().map(Output::Notice))
            .chain(self.closed_days.drain(..).map(|mut day| {
                // The app-run counter reflects deliveries when the summary is emitted.
                day.pushes = run_pushes;
                Output::DayClosed(Box::new(day))
            }))
            .collect()
    }

    /// The log offsets of pending detections, in the order returned by `drain`.
    pub fn pending_detection_offsets(&self) -> &[UtcOffset] {
        &self.detection_offsets
    }

    pub fn live_notices(&self) -> Vec<Notice> {
        self.notices.live()
    }

    pub fn open_summaries(&self) -> Vec<Summary> {
        let mut days = self.summaries.open_summaries();
        for day in &mut days {
            day.pushes = self.stats.pushes;
        }
        days
    }

    /// Closes overdue daily summaries without moving rule or observation time.
    pub fn close_idle_summaries(&mut self, wall: LogTime) {
        if let Some(before) = wall.0.checked_sub(1) {
            self.closed_days.extend(
                self.summaries
                    .close_days(LogTime(before), self.cfg.summary.finalize_delay_s),
            );
        }
    }

    /// Freezes pending prior days at end of input without advancing time.
    /// The latest observed day stays open if its normal cutoff has not arrived.
    pub fn finish_summaries(&mut self) {
        self.closed_days.extend(self.summaries.finish());
    }

    /// Additional parser or reader counters with no effect on observed time.
    pub fn summary_source(&mut self, date: Option<LogDate>) -> Option<&mut SummarySource> {
        self.summaries.source(date)
    }

    pub fn snapshot(&self) -> Snapshot {
        self.state.snapshot(self.now.unwrap_or(LogTime(0)))
    }

    pub fn stats(&self) -> &EngineStats {
        &self.stats
    }

    fn observe_server_line(
        &mut self,
        at: LogTime,
        offset: UtcOffset,
        order_at: LogTime,
        before: &Snapshot,
        quality: Option<LineQuality>,
    ) -> LogTime {
        let ordered = at.max(order_at);
        let (effective, offset) = self
            .now
            .filter(|&now| at < now)
            .map_or((ordered, offset), |now| (ordered.max(now), self.offset));
        let regressed = effective > at;
        // A real row supplies the end of the observation interval. Split it
        // across midnight before advancing timers that can close the prior day.
        self.summaries
            .observe(effective, offset, before, self.cfg.summary.gap_s);
        if !regressed || self.now.is_none_or(|now| effective > now) {
            self.advance_to(effective);
            self.offset = offset;
        }
        if regressed {
            self.stats.time_regressions = self.stats.time_regressions.saturating_add(1);
        }
        self.last_server_row = Some(effective);
        // Rows exactly at the cutoff close the day before their own facts apply.
        self.closed_days.extend(
            self.summaries
                .close_days(effective, self.cfg.summary.finalize_delay_s),
        );
        if let Some(source) = self.summaries.source(None) {
            count_server_record(source, quality);
            if regressed {
                source.time_regressions = source.time_regressions.saturating_add(1);
            }
        }
        effective
    }

    fn record_detections(&mut self, first: usize, setup_dismissal: bool) {
        let sync_suppressed = self.notices.sync_suppressed();
        for detection in &self.detections[first..] {
            self.detection_offsets.push(self.offset);
            if !sync_suppressed || !is_sync_rule(detection.rule) {
                self.summaries.detection(detection, self.offset);
            }
            self.notices.advance_to(detection.at);
            let snapshot = self.state.snapshot(detection.at);
            self.notices.apply(detection, &snapshot, setup_dismissal);
        }
        if sync_suppressed && first < self.detections.len() {
            self.discard_sync_detections();
        }
    }

    fn discard_sync_detections(&mut self) {
        let mut detected = self.detections.iter();
        self.detection_offsets.retain(|_| {
            detected
                .next()
                .is_some_and(|detection| !is_sync_rule(detection.rule))
        });
        self.detections
            .retain(|detection| !is_sync_rule(detection.rule));
    }

    fn record_driver_record(
        &mut self,
        at: Option<(LogTime, UtcOffset)>,
        file_date: Option<LogDate>,
        order_at: Option<LogTime>,
        quality: Option<LineQuality>,
    ) {
        self.stats.driver.record(quality);
        let day = at.map(|(at, offset)| at.to_local(offset).0);
        if let Some(day) = day {
            self.stats
                .driver_days
                .entry(day)
                .or_default()
                .record(quality);
        }
        if let Some(source) = self.summary_source(day.or(file_date)) {
            source.driver.found = true;
            source.driver.lines = source.driver.lines.saturating_add(1);
            if let (Some((at, _)), Some(order_at)) = (at, order_at)
                && at < order_at
            {
                source.driver.time_regressions = source.driver.time_regressions.saturating_add(1);
            }
            if quality == Some(LineQuality::NoHeader) {
                source.driver.no_header = source.driver.no_header.saturating_add(1);
            }
        }
    }
}

fn count_server_record(source: &mut SummarySource, quality: Option<LineQuality>) {
    source.lines = source.lines.saturating_add(1);
    let count = match quality {
        Some(LineQuality::Other) => &mut source.other,
        Some(LineQuality::Unparsed) => &mut source.unparsed,
        Some(LineQuality::NoHeader) => &mut source.no_header,
        None => return,
    };
    *count = count.saturating_add(1);
}
