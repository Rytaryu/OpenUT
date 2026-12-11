//! Pure streaming loss analysis. Times are unshifted tracker timestamps.
use crate::join::JoinedRow;
use crate::kinds::{self, RunawayCheck};
pub use crate::report::*;
use crate::tombstone::{CrashRecord, Precision, Tombstones};
use crate::window::{Aggregate, Sample, distance, median, micros, seconds, summarize};
use crate::{Column, Timestamp};
use std::collections::{BTreeMap, VecDeque};
use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub struct LossConfig {
    pub inlier_ok: f64,
    pub inlier_low: f64,
    pub window_base_start_s: f64,
    pub window_base_end_s: f64,
    pub window_pre_s: f64,
    pub window_post_s: f64,
    pub window_min_rows: usize,
    pub chain_gap_s: f64,
    pub chain_min_good_s: f64,
    pub runaway_window_s: f64,
    pub runaway_bin_s: f64,
    pub runaway_min_bin_m: f64,
    pub runaway_cos: f64,
    pub runaway_min_m: f64,
    pub runaway_accel: f64,
    pub runaway_max_turn_deg: Option<f64>,
    pub runaway_others_max_m: f64,
    pub runaway_pose: Column,
    pub dark_luma_ratio: f64,
    pub dark_sat_ratio: f64,
    pub dark_gain_max: Option<f64>,
    pub dark_exp_max: Option<f64>,
    pub fov_keep_ratio: f64,
    pub fov_drop_ratio: f64,
    pub visual_split: bool,
    pub frame_gap_s: f64,
    pub drift_min_m: f64,
    pub crash_window_s: f64,
    pub crash_process: String,
}
impl Default for LossConfig {
    fn default() -> Self {
        Self {
            inlier_ok: 60.0,
            inlier_low: 30.0,
            window_base_start_s: 120.0,
            window_base_end_s: 30.0,
            window_pre_s: 10.0,
            window_post_s: 10.0,
            window_min_rows: 25,
            chain_gap_s: 120.0,
            chain_min_good_s: 30.0,
            runaway_window_s: 30.0,
            runaway_bin_s: 0.5,
            runaway_min_bin_m: 0.05,
            runaway_cos: 0.9,
            runaway_min_m: 1.0,
            runaway_accel: 2.0,
            runaway_max_turn_deg: None,
            runaway_others_max_m: 0.3,
            runaway_pose: Column::ImuPos,
            dark_luma_ratio: 0.6,
            dark_sat_ratio: 0.95,
            dark_gain_max: None,
            dark_exp_max: None,
            fov_keep_ratio: 0.8,
            fov_drop_ratio: 0.5,
            visual_split: false,
            frame_gap_s: 0.3,
            drift_min_m: 1.0,
            crash_window_s: 30.0,
            crash_process: "horusd".to_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LossError {
    InvalidConfig,
    OutOfOrder,
}
impl fmt::Display for LossError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidConfig => "invalid loss thresholds",
            Self::OutOfOrder => "loss input is not ordered",
        })
    }
}
impl std::error::Error for LossError {}

/// The application supplies bounded/replayable other-tracker access. None means
/// that a configured tracker cannot be checked over the requested interval.
pub trait OtherTrackers {
    fn max_displacement(&mut self, start: Timestamp, end: Timestamp, pose: Column) -> Option<f64>;
}

struct OpenLoss {
    loss: Loss,
    reference: Option<[f64; 3]>,
    aggregate: Aggregate,
    reloc_before: Option<f64>,
    reloc_last: Option<f64>,
    runaway: RunawayCheck,
    good_before: bool,
}
struct PendingLoss {
    loss: Loss,
    post: Option<Aggregate>,
    runaway: RunawayCheck,
    good_before: bool,
}
struct StartupState {
    start: Timestamp,
    aggregate: Aggregate,
}
struct Session {
    id: u64,
    history: VecDeque<Sample>,
    previous: Option<Sample>,
    last_tracked: Option<Sample>,
    startup: Option<StartupState>,
    seen_tracked: bool,
    open: Option<OpenLoss>,
    pending: Vec<PendingLoss>,
    maxima: BTreeMap<Column, f64>,
    good_window: VecDeque<(i64, f64)>,
    good: bool,
    candidates: Vec<Runaway>,
    last_candidate_tick: Option<i64>,
}
impl Session {
    fn new(id: u64) -> Self {
        Self {
            id,
            history: VecDeque::new(),
            previous: None,
            last_tracked: None,
            startup: None,
            seen_tracked: false,
            open: None,
            pending: Vec::new(),
            maxima: BTreeMap::new(),
            good_window: VecDeque::new(),
            good: false,
            candidates: Vec::new(),
            last_candidate_tick: None,
        }
    }
}

/// Accumulates only the configured recent row window and loss scalar aggregates.
/// Call finish after the final joined row. No paths, positions or raw CSV fields
/// are exposed in its report.
pub struct LossAnalyzer<'a> {
    config: LossConfig,
    others: Option<&'a mut dyn OtherTrackers>,
    current: Option<Session>,
    report: LossReport,
    next_id: u64,
    tombstones: Tombstones,
}
impl<'a> LossAnalyzer<'a> {
    pub fn new(config: LossConfig) -> Result<Self, LossError> {
        if !valid(&config) {
            return Err(LossError::InvalidConfig);
        }
        Ok(Self {
            config,
            others: None,
            current: None,
            report: LossReport::default(),
            next_id: 1,
            tombstones: Tombstones::missing(),
        })
    }
    pub fn with_others(mut self, others: &'a mut dyn OtherTrackers) -> Self {
        self.others = Some(others);
        self
    }

    /// Supply crash records before replaying input so every session sees them.
    pub fn with_tombstones(mut self, tombstones: Tombstones) -> Self {
        self.tombstones = tombstones;
        self
    }

    pub fn push(&mut self, input: JoinedRow) -> Result<(), LossError> {
        if self
            .current
            .as_ref()
            .is_some_and(|session| session.id != input.session)
        {
            self.end_session();
        }
        let session = self
            .current
            .get_or_insert_with(|| Session::new(input.session));
        let row = Sample::from_joined(input);
        if session.previous.as_ref().is_some_and(|previous| {
            row.time.base != previous.time.base || row.time.micros < previous.time.micros
        }) {
            return Err(LossError::OutOfOrder);
        }
        let at = row.time.micros;
        if let Some(previous) = &session.previous {
            if previous.status == 200 {
                self.report.totals.tracking_s += seconds(previous.time.micros, at);
            }
            let gap = seconds(previous.time.micros, at);
            for pending in &mut session.pending {
                update_gap(&mut pending.loss, previous, &row, gap);
            }
            if let Some(open) = &mut session.open {
                update_gap(&mut open.loss, previous, &row, gap);
            }
        }
        for (&column, &value) in &row.numbers {
            session
                .maxima
                .entry(column)
                .and_modify(|max| *max = max.max(value))
                .or_insert(value);
        }
        for pending in &mut session.pending {
            if let Some(post) = &mut pending.post {
                if at
                    <= pending
                        .loss
                        .end
                        .micros
                        .saturating_add(micros(self.config.window_post_s))
                {
                    if row.status == 200 {
                        post.add(&row);
                    }
                } else {
                    finish_post(pending, &self.config);
                }
            }
        }
        let retention = self
            .config
            .window_base_start_s
            .max(self.config.window_pre_s)
            .max(self.config.runaway_window_s)
            .max(1.5);
        session.history.push_back(row.clone());
        while session
            .history
            .front()
            .is_some_and(|old| old.time.micros < at.saturating_sub(micros(retention)))
        {
            session.history.pop_front();
        }
        if !session.seen_tracked {
            if row.status != 200 {
                let startup = session.startup.get_or_insert_with(|| StartupState {
                    start: row.time,
                    aggregate: Aggregate::default(),
                });
                startup.aggregate.rows += 1;
                for column in [Column::Inlier, Column::RelocTime, Column::RelocRejected] {
                    if let Some(value) = row.number(column) {
                        startup
                            .aggregate
                            .values
                            .entry(column)
                            .or_default()
                            .push(value);
                    }
                }
            } else {
                session.seen_tracked = true;
                if let Some(startup) = session.startup.take() {
                    self.report
                        .startup
                        .push(startup_report(session.id, startup, row.time, false));
                }
            }
        } else if row.status != 200 {
            if session.open.is_none() {
                // The preceding tracked sample remains active until this loss.
                // Include that final interval when it completes the good span.
                update_good(session, at, &self.config);
                let history: Vec<_> = session.history.iter().cloned().collect();
                let base = window(
                    &history,
                    at.saturating_sub(micros(self.config.window_base_start_s)),
                    at.saturating_sub(micros(self.config.window_base_end_s)),
                    self.config.window_min_rows,
                );
                let pre = window(
                    &history,
                    at.saturating_sub(micros(self.config.window_pre_s)),
                    at,
                    self.config.window_min_rows,
                );
                let runaway = kinds::find_runaway(
                    &history,
                    at.saturating_sub(micros(self.config.runaway_window_s)),
                    at,
                    &self.config,
                    &mut self.others,
                    true,
                );
                let mut loss = empty_loss(self.next_id, session.id, row.time, base, pre);
                self.next_id += 1;
                if let Some(previous) = &session.previous {
                    update_gap(&mut loss, previous, &row, seconds(previous.time.micros, at));
                }
                for pair in history.windows(2) {
                    update_gap(
                        &mut loss,
                        &pair[0],
                        &pair[1],
                        seconds(pair[0].time.micros, pair[1].time.micros),
                    );
                }
                let reference = session.last_tracked.as_ref().and_then(|row| row.imu_pos);
                let reloc_before = session
                    .last_tracked
                    .as_ref()
                    .and_then(|row| row.number(Column::RelocSuccess));
                session.open = Some(OpenLoss {
                    loss,
                    reference,
                    aggregate: Aggregate::default(),
                    reloc_before,
                    reloc_last: None,
                    runaway,
                    good_before: session.good,
                });
                session.good = false;
                session.good_window.clear();
            }
            let open = session
                .open
                .as_mut()
                .expect("a nontracking row starts a loss");
            open.loss.frames += 1;
            open.loss.end = row.time;
            open.aggregate.add(&row);
            open.reloc_before = open
                .reloc_before
                .or_else(|| row.number(Column::RelocSuccess));
            open.reloc_last = row.number(Column::RelocSuccess).or(open.reloc_last);
            if let Some(value) = row
                .imu_pos
                .zip(open.reference)
                .and_then(|(position, reference)| distance(position, reference))
            {
                if open.loss.drift_m.is_none_or(|previous| value > previous) {
                    open.loss.drift_m = Some(value);
                    open.loss.drift_max_at = Some(row.time);
                }
                open.loss.drift_end_m = Some(value);
            }
        } else if let Some(open) = session.open.take() {
            let mut pending = close_loss(open, row.time, false, &self.config);
            pending.loss.jump_m = row
                .imu_pos
                .zip(session.last_tracked.as_ref().and_then(|row| row.imu_pos))
                .and_then(|(left, right)| distance(left, right));
            pending.post = Some(Aggregate::default());
            pending.post.as_mut().expect("post aggregate").add(&row);
            session.pending.push(pending);
            session.good = false;
            session.good_window.clear();
        }
        if row.status == 200 {
            session.last_tracked = Some(row.clone());
            if let Some(value) = row.number(Column::Inlier) {
                session.good_window.push_back((at, value));
                update_good(session, at, &self.config);
            }
            if session
                .last_candidate_tick
                .is_none_or(|last| at.saturating_sub(last) >= micros(self.config.runaway_bin_s))
            {
                session.last_candidate_tick = Some(at);
                let history: Vec<_> = session.history.iter().cloned().collect();
                let mut none = None;
                let found = kinds::find_runaway(
                    &history,
                    at.saturating_sub(micros(self.config.runaway_window_s)),
                    at,
                    &self.config,
                    &mut none,
                    false,
                );
                if let Some(candidate) = found.runaway {
                    if let Some(previous) = session
                        .candidates
                        .last_mut()
                        .filter(|previous| candidate.start.micros <= previous.end.micros)
                    {
                        if candidate.path_m >= previous.path_m {
                            *previous = candidate;
                        }
                    } else {
                        session.candidates.push(candidate);
                    }
                }
            }
        }
        session.previous = Some(row);
        Ok(())
    }

    /// The active loss ID and whether the current row began that loss.
    pub(crate) fn open_loss(&self) -> Option<(u64, bool)> {
        let open = self.current.as_ref()?.open.as_ref()?;
        Some((open.loss.id, open.loss.frames == 1))
    }

    fn end_session(&mut self) {
        let Some(mut session) = self.current.take() else {
            return;
        };
        let Some(last) = session.previous.as_ref().map(|row| row.time) else {
            return;
        };
        if let Some(startup) = session.startup.take() {
            self.report
                .startup
                .push(startup_report(session.id, startup, last, true));
        }
        if let Some(open) = session.open.take() {
            session
                .pending
                .push(close_loss(open, last, true, &self.config));
        }
        for pending in &mut session.pending {
            finish_post(pending, &self.config);
        }
        let good: Vec<_> = session
            .pending
            .iter()
            .map(|pending| pending.good_before)
            .collect();
        let mut losses: Vec<_> = session
            .pending
            .iter()
            .map(|pending| pending.loss.clone())
            .collect();
        crate::chain::link(&mut losses, &good, &self.config);
        let mut inherited = BTreeMap::new();
        for (loss, pending) in losses.iter_mut().zip(session.pending) {
            if loss.in_chain {
                loss.kind = inherited[&loss.chain];
                for name in [
                    "crash",
                    "frame_gap",
                    "runaway",
                    "visual_dark",
                    "visual_features",
                ] {
                    loss.checks.insert(name, None);
                    loss.unchecked.insert(name, "chain inherits its first loss");
                }
            } else {
                loss.crash = match_crash(loss, &self.tombstones, self.config.crash_window_s);
                let crash_check = if !self.tombstones.found {
                    Err("tombstones not found")
                } else if loss.unfinished
                    && !self.tombstones.crashes.is_empty()
                    && !self
                        .tombstones
                        .crashes
                        .iter()
                        .any(|record| record.at.base == loss.end.base)
                {
                    Err("tombstone and loss clocks differ")
                } else {
                    Ok(loss.crash.is_some())
                };
                kinds::classify(
                    loss,
                    &session.maxima,
                    &self.config,
                    pending.runaway,
                    crash_check,
                );
                inherited.insert(loss.chain, loss.kind);
            }
            self.report.totals.lost_s += loss.duration_s;
            self.report.totals.losses += 1;
            *self
                .report
                .totals
                .by_kind
                .entry(loss.kind.as_str())
                .or_default() += 1;
        }
        for runaway in session.candidates {
            if !losses.iter().any(|loss| {
                runaway.start.micros
                    >= loss
                        .start
                        .micros
                        .saturating_sub(micros(self.config.runaway_window_s))
                    && runaway.end.micros <= loss.start.micros
            }) {
                self.report.runaway_candidates.push(RunawayCandidate {
                    session: session.id,
                    lost: false,
                    runaway,
                });
            }
        }
        self.report.chains.extend(crate::chain::summarize(&losses));
        self.report.losses.extend(losses);
    }
    pub fn finish(mut self) -> LossReport {
        self.end_session();
        self.tombstones.crashes.sort_by_key(|record| record.at);
        for record in &mut self.tombstones.crashes {
            record.loss = self
                .report
                .losses
                .iter()
                .filter(|loss| !loss.in_chain)
                .filter(|loss| {
                    loss.crash.as_ref().is_some_and(|crash| {
                        crash.at == record.at
                            && crash.precision == record.precision
                            && crash.source == record.source
                            && crash.thread == record.thread
                            && crash.signal == record.signal
                    })
                })
                .min_by_key(|loss| (crash_distance(record, loss.end), loss.id))
                .map(|loss| loss.id);
        }
        self.report.tombstones = TombstoneSummary {
            found: self.tombstones.found,
            records: self.tombstones.records,
            used: self.tombstones.used,
            other_process: self.tombstones.other_process,
            unreadable: self.tombstones.unreadable,
        };
        self.report.crashes = self.tombstones.crashes;
        self.report
    }
}

fn crash_distance(record: &CrashRecord, end: Timestamp) -> i128 {
    if record.at.base != end.base {
        return i128::MAX;
    }
    let start = i128::from(record.at.micros);
    let finish = start
        + if record.precision == Precision::Minute {
            60_000_000
        } else {
            0
        };
    let end = i128::from(end.micros);
    (start - end).max(end - finish).max(0)
}

fn match_crash(loss: &Loss, tombstones: &Tombstones, window_s: f64) -> Option<CrashEvidence> {
    if !loss.unfinished || !tombstones.found {
        return None;
    }
    let window = i128::from(micros(window_s));
    let end = i128::from(loss.end.micros);
    let record = tombstones
        .crashes
        .iter()
        .filter(|record| record.at.base == loss.end.base)
        .filter(|record| {
            let start = i128::from(record.at.micros);
            match record.precision {
                Precision::Minute => start - window <= end && end < start + 60_000_000 + window,
                Precision::Millisecond => start - window <= end && end <= start + window,
            }
        })
        .min_by_key(|record| (crash_distance(record, loss.end), record.at))?;
    Some(CrashEvidence {
        at: record.at,
        precision: record.precision,
        source: record.source,
        thread: record.thread.clone(),
        signal: record.signal.clone(),
        distance_s: crash_distance(record, loss.end) as f64 / 1_000_000.0,
    })
}

fn valid(config: &LossConfig) -> bool {
    let values = [
        config.inlier_ok,
        config.inlier_low,
        config.window_base_start_s,
        config.window_base_end_s,
        config.window_pre_s,
        config.window_post_s,
        config.chain_gap_s,
        config.chain_min_good_s,
        config.runaway_window_s,
        config.runaway_bin_s,
        config.runaway_min_bin_m,
        config.runaway_min_m,
        config.runaway_accel,
        config.runaway_others_max_m,
        config.dark_luma_ratio,
        config.dark_sat_ratio,
        config.fov_keep_ratio,
        config.fov_drop_ratio,
        config.frame_gap_s,
        config.drift_min_m,
        config.crash_window_s,
    ];
    values
        .into_iter()
        .all(|value| value.is_finite() && value >= 0.0)
        && config.window_min_rows > 0
        && config.runaway_bin_s > 0.0
        && config.runaway_window_s >= config.runaway_bin_s
        && config.window_base_start_s >= config.window_base_end_s
        && config.chain_gap_s > 0.0
        && config.runaway_cos.is_finite()
        && (-1.0..=1.0).contains(&config.runaway_cos)
        && matches!(config.runaway_pose, Column::ImuPos | Column::CvPos)
        && config
            .runaway_max_turn_deg
            .is_none_or(|value| value.is_finite() && value >= 0.0)
        && config
            .dark_gain_max
            .is_none_or(|value| value.is_finite() && value >= 0.0)
        && config
            .dark_exp_max
            .is_none_or(|value| value.is_finite() && value >= 0.0)
}
fn window(samples: &[Sample], start: i64, end: i64, minimum: usize) -> Option<WindowValues> {
    let rows: Vec<_> = samples
        .iter()
        .filter(|row| row.status == 200 && row.time.micros >= start && row.time.micros <= end)
        .cloned()
        .collect();
    summarize(&rows, minimum)
}
fn empty_loss(
    id: u64,
    session: u64,
    at: Timestamp,
    base: Option<WindowValues>,
    pre: Option<WindowValues>,
) -> Loss {
    Loss {
        id,
        session,
        start: at,
        end: at,
        duration_s: 0.0,
        frames: 0,
        unfinished: false,
        kind: Kind::Unknown,
        chain: id,
        in_chain: false,
        checks: BTreeMap::new(),
        unchecked: BTreeMap::new(),
        reason: Reason::default(),
        drift_m: None,
        drift: None,
        drift_max_at: None,
        drift_end_m: None,
        weak_recovery: None,
        post_inlier: None,
        jump_m: None,
        values: LossValues {
            base,
            pre,
            loss: None,
            post: None,
        },
        runaway: None,
        runaway_nearest: None,
        crash: None,
    }
}
fn update_gap(loss: &mut Loss, previous: &Sample, row: &Sample, gap: f64) {
    if row.time.micros >= loss.start.micros.saturating_sub(1_000_000)
        && row.time.micros <= loss.start.micros.saturating_add(500_000)
        && loss.reason.gap_s.is_none_or(|old| gap > old)
    {
        loss.reason.gap_s = Some(gap);
        loss.reason.rotation = Some(previous.file != row.file);
    }
}
fn update_good(session: &mut Session, at: i64, config: &LossConfig) {
    if session
        .good_window
        .front()
        .is_some_and(|first| seconds(first.0, at) >= config.chain_min_good_s)
    {
        let values: Vec<_> = session
            .good_window
            .iter()
            .map(|(_, value)| *value)
            .collect();
        if median(&values).is_some_and(|value| value >= config.inlier_ok) {
            session.good = true;
        }
    }
    while session
        .good_window
        .front()
        .is_some_and(|first| seconds(first.0, at) > config.chain_min_good_s)
    {
        session.good_window.pop_front();
    }
}

fn close_loss(
    mut open: OpenLoss,
    end: Timestamp,
    unfinished: bool,
    config: &LossConfig,
) -> PendingLoss {
    open.loss.end = end;
    open.loss.duration_s = seconds(open.loss.start.micros, end.micros);
    open.loss.unfinished = unfinished;
    open.loss.drift = open
        .loss
        .drift_m
        .map(|distance| distance >= config.drift_min_m);
    open.loss.reason.reloc_success =
        open.reloc_before
            .zip(open.reloc_last)
            .and_then(|(first, last)| {
                let delta = last - first;
                if delta.is_finite() {
                    Some(delta.max(0.0))
                } else {
                    open.loss
                        .unchecked
                        .insert("reloc_success", "relocation counter delta is not finite");
                    None
                }
            });
    open.loss.values.loss = open.aggregate.summary(config.window_min_rows);
    PendingLoss {
        loss: open.loss,
        post: None,
        runaway: open.runaway,
        good_before: open.good_before,
    }
}
fn finish_post(pending: &mut PendingLoss, config: &LossConfig) {
    if let Some(post) = pending.post.take() {
        pending.loss.values.post = post.summary(config.window_min_rows);
        pending.loss.post_inlier = pending
            .loss
            .values
            .post
            .as_ref()
            .and_then(|post| post.get(Column::Inlier));
        pending.loss.weak_recovery = pending
            .loss
            .post_inlier
            .map(|value| value <= config.inlier_low);
    }
}
fn startup_report(session: u64, state: StartupState, end: Timestamp, unfinished: bool) -> Startup {
    Startup {
        session,
        start: state.start,
        end,
        duration_s: seconds(state.start.micros, end.micros),
        unfinished,
        reloc_time_max: state.aggregate.max(Column::RelocTime),
        reloc_rejected_max: state.aggregate.max(Column::RelocRejected),
        inlier: state
            .aggregate
            .values
            .get(&Column::Inlier)
            .and_then(|values| median(values)),
    }
}
