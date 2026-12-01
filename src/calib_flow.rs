//! Calibration collection, fitting, and presentation state without I/O.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::time::Duration;

use openut_space::calib::{
    CountProgress, FigureEightCollector, FigureEightConfig, FigureEightDiagnostics, FigureEightFit,
    FitError, MatchedPair, SampleConditions, TimedSample,
};
use openut_space::fingerprint::{SpaceChange, SpaceFingerprint};
use openut_space::{AxisMap, Calibration, Pose, Quat, Vec3};

use crate::calib_attempt::{AttemptEnd, AttemptEvent, AttemptTrace};
use crate::steamvr::client::PoseDiagnostics;

/// The fit settings and presentation timing recorded with an attempt.
#[derive(Clone, Debug, PartialEq)]
pub struct CalibrationFlowConfig {
    pub fit: FigureEightConfig,
    pub fit_retry_interval: Duration,
    pub fit_grace: Duration,
    pub hint_delay: Duration,
    pub hint_min_motion: Duration,
    pub uncorrelated_min_motion: Duration,
    pub small_min_duration: Duration,
}

impl Default for CalibrationFlowConfig {
    fn default() -> Self {
        Self {
            fit: FigureEightConfig::default(),
            fit_retry_interval: Duration::from_millis(500),
            fit_grace: Duration::from_secs(3),
            hint_delay: Duration::from_millis(1_500),
            hint_min_motion: Duration::from_millis(500),
            uncorrelated_min_motion: Duration::from_secs(1),
            small_min_duration: Duration::from_secs(1),
        }
    }
}

/// A calibration and the raw-space axis map it was fitted with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalibrationRecord {
    pub axis_map: AxisMap,
    pub calibration: Calibration,
    pub position_rms_m: f64,
    pub sample_count: usize,
    pub offset_ms: i32,
    pub created_at_unix_s: u64,
    pub fingerprint: SpaceFingerprint,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CalibrationFailure {
    NoMotion,
    Small,
    Uncorrelated,
    GripSlipped,
    AxisMismatch,
    ScaleOutOfRange,
    SpaceUnavailable,
    SpaceChanged,
    SaveFailed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CalibrationHint {
    Small,
    Apart,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControllerHand {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CalibrationPair {
    pub tracker: u32,
    pub hand: Option<ControllerHand>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CalibrationStatus {
    Needed,
    Calibrated,
    Collecting {
        progress: u8,
        counting: bool,
        counted_ms: u64,
        hint: Option<CalibrationHint>,
        remaining_s: u64,
        pair: Option<CalibrationPair>,
    },
    Saving,
    Completed {
        position_rms_m: f64,
        sample_count: usize,
    },
    Failed(CalibrationFailure),
    NeedsRecalibration,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalibrationView {
    pub status: CalibrationStatus,
    pub has_calibration: bool,
    pub needs_recalibration: bool,
}

struct Attempt {
    collector: FigureEightCollector,
    fingerprint: SpaceFingerprint,
    started_at: Duration,
    started_at_unix_ms: u64,
    deadline: Duration,
    fit_started_at: Option<Duration>,
    last_fit_at: Option<Duration>,
    last_tick: Duration,
    progress: CountProgress,
    hint: Option<CalibrationHint>,
    hands: BTreeMap<u32, ControllerHand>,
    events: Vec<AttemptEvent>,
    last_fit: Option<FigureEightDiagnostics>,
    last_fit_error: Option<FitError>,
}

/// An attempt's private-data-free input trace and the diagnostics produced by its fit.
pub struct CalibrationAttempt {
    pub trace: AttemptTrace,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalibrationSampleDiagnostic {
    pub at: Duration,
    pub interval: Duration,
    pub conditions: SampleConditions,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AttemptDiagnostics {
    pub progress: CountProgress,
    pub fit: Option<FigureEightDiagnostics>,
    pub fit_error: Option<FitError>,
    pub fit_started_at: Option<Duration>,
    pub pair: Option<MatchedPair>,
    pub samples: Vec<CalibrationSampleDiagnostic>,
    pub first_figure_eight_at: Option<Duration>,
    pub figure_eight_fraction: f64,
}

impl Attempt {
    fn hint(&self, now: Duration, config: &CalibrationFlowConfig) -> Option<CalibrationHint> {
        let last_counted = self.progress.last_counted.unwrap_or(self.started_at);
        if now.saturating_sub(last_counted) < config.hint_delay {
            return None;
        }
        let since = now.saturating_sub(config.hint_delay);
        let pair = self.collector.pair();
        let mut paired_motion = Duration::ZERO;
        let mut controller_motion = BTreeMap::<u32, (Duration, bool)>::new();
        for sample in self.collector.observations() {
            if sample.at < since || !sample.conditions.c2 {
                continue;
            }
            let elapsed = sample.interval.min(sample.at - since);
            let motion = controller_motion.entry(sample.controller).or_default();
            motion.0 = motion.0.saturating_add(elapsed);
            let paired = sample.conditions.c1 && sample.conditions.c3;
            motion.1 |= sample.matching_tracker;
            if paired
                && !sample.conditions.counted
                && pair.zip(sample.pair).is_some_and(|(current, observed)| {
                    current.tracker == observed.tracker && current.controller == observed.controller
                })
            {
                paired_motion = paired_motion.saturating_add(elapsed);
            }
        }
        if paired_motion >= config.hint_min_motion {
            return Some(CalibrationHint::Small);
        }
        let tracker_present = self.collector.tracker_observed_since(since, now);
        (tracker_present
            && controller_motion
                .values()
                .any(|&(motion, paired)| !paired && motion >= config.hint_min_motion))
        .then_some(CalibrationHint::Apart)
    }

    fn deadline_failure(&self, config: &CalibrationFlowConfig) -> CalibrationFailure {
        if self.fit_started_at.is_some() {
            return CalibrationFailure::AxisMismatch;
        }
        if self.collector.pair().is_none() {
            let mut moving = BTreeMap::<u32, Duration>::new();
            for sample in self.collector.observations() {
                if sample.conditions.c2 {
                    let elapsed = moving.entry(sample.controller).or_default();
                    *elapsed = elapsed.saturating_add(sample.interval);
                    if *elapsed >= config.uncorrelated_min_motion {
                        return CalibrationFailure::Uncorrelated;
                    }
                }
            }
        }
        let progress = self.progress;
        let count = &config.fit.count;
        let time_ratio = ratio(
            progress.duration.as_secs_f64(),
            count.required_duration.as_secs_f64(),
        );
        let spread_ratio = ratio(progress.horizontal_std_m, count.required_horizontal_std_m)
            .min(ratio(progress.second_std_m, count.required_second_std_m));
        if progress.duration >= config.small_min_duration && spread_ratio <= time_ratio {
            CalibrationFailure::Small
        } else {
            CalibrationFailure::NoMotion
        }
    }

    fn finish(
        mut self,
        now: Duration,
        config: &CalibrationFlowConfig,
        end: AttemptEnd,
    ) -> CalibrationAttempt {
        let relative = |at: Duration| at.saturating_sub(self.started_at);
        let pair = anonymize_device_slots(&mut self.events, self.collector.pair());
        let observations = self.collector.observations();
        let paired_samples = observations
            .iter()
            .filter(|sample| sample.pair.is_some())
            .count();
        let mut samples: Vec<_> = observations
            .iter()
            .map(|sample| CalibrationSampleDiagnostic {
                at: relative(sample.at),
                interval: sample.interval,
                conditions: sample.conditions,
            })
            .collect();
        samples.sort_by_key(|sample| sample.at);
        let figure_eight = samples
            .iter()
            .filter(|sample| sample.conditions.figure_eight());
        let first_figure_eight_at = figure_eight.clone().next().map(|sample| sample.at);
        let figure_eight_fraction = if paired_samples == 0 {
            0.0
        } else {
            figure_eight.count() as f64 / paired_samples as f64
        };
        CalibrationAttempt {
            trace: AttemptTrace {
                started_at_unix_ms: self.started_at_unix_ms,
                config: config.clone(),
                elapsed: relative(now),
                events: self.events,
                end,
                steamvr: None,
                diagnostics: Some(AttemptDiagnostics {
                    progress: CountProgress {
                        last_counted: self.progress.last_counted.map(relative),
                        ..self.progress
                    },
                    fit: self.last_fit,
                    fit_error: self.last_fit_error,
                    fit_started_at: self.fit_started_at.map(relative),
                    pair,
                    samples,
                    first_figure_eight_at,
                    figure_eight_fraction,
                }),
            },
        }
    }
}

fn ratio(value: f64, required: f64) -> f64 {
    if required > 0.0 {
        value / required
    } else {
        1.0
    }
}

fn anonymize_device_slots(
    events: &mut [AttemptEvent],
    pair: Option<MatchedPair>,
) -> Option<MatchedPair> {
    let mut trackers = Vec::new();
    let mut controllers = Vec::new();
    for event in events.iter() {
        match *event {
            AttemptEvent::Tracker { device, .. } => trackers.push(device),
            AttemptEvent::Controller { device, .. } => controllers.push(device),
            AttemptEvent::Tick { .. } => {}
        }
    }
    for slots in [&mut trackers, &mut controllers] {
        // Preserve device ordering because matching breaks ties by slot number.
        slots.sort_unstable();
        slots.dedup();
    }
    let slot = |ids: &[u32], device| ids.partition_point(|&id| id < device) as u32;
    for event in events {
        match event {
            AttemptEvent::Tracker { device, .. } => *device = slot(&trackers, *device),
            AttemptEvent::Controller { device, .. } => *device = slot(&controllers, *device),
            AttemptEvent::Tick { .. } => {}
        }
    }
    pair.map(|pair| MatchedPair {
        tracker: slot(&trackers, pair.tracker),
        controller: slot(&controllers, pair.controller),
        ..pair
    })
}

enum State {
    Idle,
    Collecting(Box<Attempt>),
    Saving(CalibrationRecord),
    Completed,
    Failed(CalibrationFailure),
}

pub struct CalibrationFlow {
    config: CalibrationFlowConfig,
    configured_axis: AxisMap,
    record: Option<CalibrationRecord>,
    fingerprint: Option<SpaceFingerprint>,
    needs_recalibration: bool,
    state: State,
    pending_attempt: Option<CalibrationAttempt>,
    finished_attempts: Vec<CalibrationAttempt>,
}

impl CalibrationFlow {
    pub fn new(
        config: CalibrationFlowConfig,
        configured_axis: AxisMap,
        saved: Option<CalibrationRecord>,
    ) -> Self {
        Self {
            config,
            configured_axis,
            record: saved,
            fingerprint: None,
            needs_recalibration: false,
            state: State::Idle,
            pending_attempt: None,
            finished_attempts: Vec::new(),
        }
    }

    /// Returns the entire transform currently applied to raw dongle poses.
    pub fn active(&self) -> (AxisMap, Calibration) {
        self.record
            .map_or((self.configured_axis, Calibration::IDENTITY), |record| {
                (record.axis_map, record.calibration)
            })
    }

    #[cfg(any(test, windows))]
    pub(crate) fn usable_in_current_space(&self) -> bool {
        self.fingerprint.is_some() && self.record.is_some() && !self.needs_recalibration
    }

    pub fn is_collecting(&self) -> bool {
        matches!(self.state, State::Collecting(_))
    }

    /// Inclusive bounds for samples in the active trial, on the shared clock.
    pub fn collection_window(&self) -> Option<RangeInclusive<Duration>> {
        let State::Collecting(attempt) = &self.state else {
            return None;
        };
        Some(attempt.started_at..=attempt.deadline)
    }

    /// Starts collecting without replacing an active calibration.
    pub fn start(&mut self, now: Duration) -> bool {
        self.start_at(now, 0)
    }

    /// Starts collecting and associates the attempt with its wall-clock start.
    pub fn start_at(&mut self, now: Duration, started_at_unix_ms: u64) -> bool {
        if matches!(self.state, State::Collecting(_) | State::Saving(_)) {
            return false;
        }
        let Some(fingerprint) = self.fingerprint else {
            let failure = CalibrationFailure::SpaceUnavailable;
            self.state = State::Failed(failure);
            self.finished_attempts.push(CalibrationAttempt {
                trace: AttemptTrace {
                    started_at_unix_ms,
                    config: self.config.clone(),
                    elapsed: Duration::ZERO,
                    events: Vec::new(),
                    end: AttemptEnd::Failed(failure),
                    steamvr: None,
                    diagnostics: Some(AttemptDiagnostics::default()),
                },
            });
            return false;
        };
        self.state = State::Collecting(Box::new(Attempt {
            collector: FigureEightCollector::new(now),
            fingerprint,
            started_at: now,
            started_at_unix_ms,
            deadline: now.saturating_add(self.config.fit.timeout),
            fit_started_at: None,
            last_fit_at: None,
            last_tick: now,
            progress: CountProgress::default(),
            hint: None,
            hands: BTreeMap::new(),
            events: Vec::new(),
            last_fit: None,
            last_fit_error: None,
        }));
        true
    }

    pub fn cancel(&mut self) {
        if let State::Collecting(attempt) = &self.state {
            self.cancel_at(attempt.last_tick);
        }
    }

    pub fn cancel_at(&mut self, now: Duration) {
        if self.is_collecting() {
            self.complete_attempt(now, AttemptEnd::Cancelled, State::Idle);
        }
    }

    /// Supplies current space evidence. Pass `None` on disconnect or when the
    /// SteamVR connection changes to avoid carrying samples between sessions.
    pub fn set_fingerprint(&mut self, fingerprint: Option<SpaceFingerprint>) {
        let now = match &self.state {
            State::Collecting(attempt) => attempt.last_tick,
            _ => Duration::ZERO,
        };
        self.set_fingerprint_at(fingerprint, now);
    }

    pub fn set_fingerprint_at(&mut self, fingerprint: Option<SpaceFingerprint>, now: Duration) {
        self.fingerprint = fingerprint;
        if let Some(current) = fingerprint {
            self.needs_recalibration = self
                .record
                .is_some_and(|record| record.fingerprint.compare(&current) == SpaceChange::Changed);
        }
        let expected = match &self.state {
            State::Collecting(attempt) => Some(attempt.fingerprint),
            State::Saving(record) => Some(record.fingerprint),
            _ => None,
        };
        if let Some(expected) = expected {
            let failure = match fingerprint {
                None => Some(CalibrationFailure::SpaceUnavailable),
                Some(current) if expected.compare(&current) == SpaceChange::Changed => {
                    Some(CalibrationFailure::SpaceChanged)
                }
                Some(_) => None,
            };
            if let Some(failure) = failure {
                self.fail_attempt(now, failure);
            }
        }
    }

    pub fn add_tracker(&mut self, device: u32, sample: TimedSample) {
        if let State::Collecting(attempt) = &mut self.state
            && sample.at <= attempt.deadline
            && attempt.collector.add_tracker(device, sample)
        {
            attempt.events.push(AttemptEvent::Tracker {
                device,
                sample: relative_sample(sample, attempt.started_at),
            });
        }
    }

    pub fn add_controller(&mut self, device: u32, sample: TimedSample) -> bool {
        self.add_controller_with_hand(device, sample, None)
    }

    pub fn add_controller_with_hand(
        &mut self,
        device: u32,
        sample: TimedSample,
        hand: Option<ControllerHand>,
    ) -> bool {
        if let State::Collecting(attempt) = &mut self.state
            && sample.at <= attempt.deadline
            && attempt.collector.add_controller(device, sample)
        {
            if let Some(hand) = hand {
                attempt.hands.insert(device, hand);
            } else {
                attempt.hands.remove(&device);
            }
            attempt.events.push(AttemptEvent::Controller {
                device,
                sample: relative_sample(sample, attempt.started_at),
            });
            return true;
        }
        false
    }

    /// Returns a fitted record once for the caller to save before applying it.
    pub fn tick(&mut self, now: Duration, unix_s: u64) -> Option<CalibrationRecord> {
        self.tick_with_fitter(now, unix_s, FigureEightCollector::fit)
    }

    fn tick_with_fitter(
        &mut self,
        now: Duration,
        unix_s: u64,
        fit: impl FnOnce(
            &FigureEightCollector,
            &FigureEightConfig,
        ) -> (Result<FigureEightFit, FitError>, FigureEightDiagnostics),
    ) -> Option<CalibrationRecord> {
        let State::Collecting(attempt) = &mut self.state else {
            return None;
        };
        attempt.last_tick = now;
        attempt.events.push(AttemptEvent::Tick {
            at: now.saturating_sub(attempt.started_at),
        });
        let expired = now >= attempt.deadline;
        attempt.progress = attempt.collector.update(now, &self.config.fit);
        if attempt.fit_started_at.is_none()
            && attempt.progress.ready
            && attempt.collector.lock_pair()
        {
            attempt.fit_started_at = Some(now);
            attempt.progress.progress = 99;
        }
        attempt.hint = attempt.hint(now, &self.config);
        let Some(fit_started_at) = attempt.fit_started_at else {
            if expired {
                let failure = attempt.deadline_failure(&self.config);
                self.fail_attempt(now, failure);
            }
            return None;
        };
        let final_fit = expired || now.saturating_sub(fit_started_at) >= self.config.fit_grace;
        let waiting_to_retry = attempt
            .last_fit_at
            .is_some_and(|at| now.saturating_sub(at) < self.config.fit_retry_interval);
        if !final_fit && waiting_to_retry {
            return None;
        }
        if final_fit && !expired {
            // The collection deadline already flushes on update. The fit
            // deadline can arrive earlier, with the same mature poses waiting.
            attempt.collector.flush_mature_fit_samples(&self.config.fit);
        }
        attempt.last_fit_at = Some(now);
        let (result, diagnostics) = fit(&attempt.collector, &self.config.fit);
        attempt.last_fit = Some(diagnostics);
        attempt.last_fit_error = result.as_ref().err().copied();
        let fit = match result {
            Ok(fit) => fit,
            Err(FitError::AxisMismatch | FitError::Unsolved) if !final_fit => return None,
            Err(error) => {
                let failure = match error {
                    FitError::GripSlipped => CalibrationFailure::GripSlipped,
                    FitError::ScaleOutOfRange => CalibrationFailure::ScaleOutOfRange,
                    FitError::AxisMismatch | FitError::Unsolved => CalibrationFailure::AxisMismatch,
                };
                self.fail_attempt(now, failure);
                return None;
            }
        };
        let Some(fingerprint) = self.fingerprint else {
            self.fail_attempt(now, CalibrationFailure::SpaceUnavailable);
            return None;
        };
        let record = CalibrationRecord {
            axis_map: fit.axis_map,
            calibration: fit.calibration,
            position_rms_m: fit.position_rms_m,
            sample_count: fit.sample_count,
            offset_ms: fit.offset_ms,
            created_at_unix_s: unix_s,
            fingerprint,
        };
        if let State::Collecting(attempt) =
            std::mem::replace(&mut self.state, State::Saving(record))
        {
            self.pending_attempt = Some(attempt.finish(now, &self.config, AttemptEnd::Completed));
        }
        Some(record)
    }

    /// Resolves the pending save. A failure leaves the previous transform active.
    pub fn finish_save(&mut self, succeeded: bool) {
        let State::Saving(record) = self.state else {
            return;
        };
        if succeeded {
            self.record = Some(record);
            self.needs_recalibration = self.fingerprint.is_some_and(|current| {
                record.fingerprint.compare(&current) == SpaceChange::Changed
            });
            self.state = State::Completed;
        } else {
            self.state = State::Failed(CalibrationFailure::SaveFailed);
        }
        let end = if succeeded {
            AttemptEnd::Completed
        } else {
            AttemptEnd::Failed(CalibrationFailure::SaveFailed)
        };
        self.finish_pending_attempt(end);
    }

    fn finish_pending_attempt(&mut self, end: AttemptEnd) {
        if let Some(mut attempt) = self.pending_attempt.take() {
            attempt.trace.end = end;
            self.finished_attempts.push(attempt);
        }
    }

    /// Completed attempts are delivered once, including cancelled attempts.
    pub fn take_attempts(&mut self) -> Vec<CalibrationAttempt> {
        std::mem::take(&mut self.finished_attempts)
    }

    /// Attaches the worker snapshot after collection ends, before saving or reporting.
    pub fn attach_steamvr_diagnostics(&mut self, diagnostics: PoseDiagnostics) {
        let attempt = self
            .pending_attempt
            .as_mut()
            .or_else(|| self.finished_attempts.last_mut());
        if let Some(attempt) = attempt {
            attempt.trace.steamvr = Some(diagnostics);
        }
    }

    fn fail_attempt(&mut self, now: Duration, failure: CalibrationFailure) {
        let end = AttemptEnd::Failed(failure);
        let failed = State::Failed(failure);
        if matches!(self.state, State::Saving(_)) {
            self.state = failed;
            self.finish_pending_attempt(end);
        } else {
            self.complete_attempt(now, end, failed);
        }
    }

    fn complete_attempt(&mut self, now: Duration, end: AttemptEnd, state: State) {
        if let State::Collecting(attempt) = std::mem::replace(&mut self.state, state) {
            self.finished_attempts
                .push(attempt.finish(now, &self.config, end));
        }
    }

    pub fn view(&self) -> CalibrationView {
        let status = match (&self.state, self.record) {
            (State::Collecting(attempt), _) => CalibrationStatus::Collecting {
                progress: attempt.progress.progress,
                counting: attempt.progress.counting,
                counted_ms: attempt.progress.counted_ms,
                hint: attempt.hint,
                remaining_s: remaining_seconds(attempt.deadline, attempt.last_tick),
                pair: attempt.collector.pair().map(|pair| CalibrationPair {
                    tracker: pair.tracker,
                    hand: attempt.hands.get(&pair.controller).copied(),
                }),
            },
            (State::Saving(_), _) => CalibrationStatus::Saving,
            (State::Failed(failure), _) => CalibrationStatus::Failed(*failure),
            (_, _) if self.needs_recalibration => CalibrationStatus::NeedsRecalibration,
            (State::Completed, Some(record)) => CalibrationStatus::Completed {
                position_rms_m: record.position_rms_m,
                sample_count: record.sample_count,
            },
            (_, Some(_)) => CalibrationStatus::Calibrated,
            (_, None) => CalibrationStatus::Needed,
        };
        CalibrationView {
            status,
            has_calibration: self.record.is_some(),
            needs_recalibration: self.needs_recalibration,
        }
    }
}

fn relative_sample(sample: TimedSample, origin: Duration) -> TimedSample {
    TimedSample {
        at: sample.at.saturating_sub(origin),
        ..sample
    }
}

fn remaining_seconds(deadline: Duration, now: Duration) -> u64 {
    let remaining = deadline.saturating_sub(now);
    remaining
        .as_secs()
        .saturating_add(u64::from(remaining.subsec_nanos() != 0))
}

/// Replays the accepted inputs and poll boundaries without a SteamVR connection.
/// The saved ending supplies only external events such as cancellation or save failure.
pub fn replay_attempt(
    trace: &AttemptTrace,
    config: CalibrationFlowConfig,
) -> Option<CalibrationAttempt> {
    const REPLAY_ORIGIN: Pose = Pose {
        position: Vec3::ZERO,
        rotation: Quat::IDENTITY,
    };
    let mut flow = CalibrationFlow::new(config, AxisMap::IDENTITY, None);
    flow.set_fingerprint(SpaceFingerprint::new(1, REPLAY_ORIGIN, None));
    flow.start_at(Duration::ZERO, trace.started_at_unix_ms);
    for event in &trace.events {
        match *event {
            AttemptEvent::Tracker { device, sample } => flow.add_tracker(device, sample),
            AttemptEvent::Controller { device, sample } => {
                flow.add_controller(device, sample);
            }
            AttemptEvent::Tick { at } => {
                if flow.tick(at, trace.started_at_unix_ms / 1_000).is_some() {
                    match trace.end {
                        AttemptEnd::Failed(CalibrationFailure::SpaceUnavailable) => {
                            flow.set_fingerprint_at(None, trace.elapsed);
                        }
                        AttemptEnd::Failed(CalibrationFailure::SpaceChanged) => {
                            flow.set_fingerprint_at(
                                SpaceFingerprint::new(2, REPLAY_ORIGIN, None),
                                trace.elapsed,
                            );
                        }
                        _ => flow.finish_save(
                            trace.end != AttemptEnd::Failed(CalibrationFailure::SaveFailed),
                        ),
                    }
                }
            }
        }
        if !flow.is_collecting() {
            break;
        }
    }
    if flow.is_collecting() {
        match trace.end {
            AttemptEnd::Cancelled => flow.cancel_at(trace.elapsed),
            AttemptEnd::Failed(CalibrationFailure::SpaceUnavailable) => {
                flow.set_fingerprint_at(None, trace.elapsed);
            }
            AttemptEnd::Failed(CalibrationFailure::SpaceChanged) => {
                flow.set_fingerprint_at(
                    SpaceFingerprint::new(2, REPLAY_ORIGIN, None),
                    trace.elapsed,
                );
            }
            _ => flow.complete_attempt(trace.elapsed, AttemptEnd::Incomplete, State::Idle),
        }
    }
    let mut attempt = flow.take_attempts().pop()?;
    attempt.trace.steamvr.clone_from(&trace.steamvr);
    Some(attempt)
}

#[cfg(test)]
mod tests {
    use openut_space::calib::ScaleMode;
    use openut_space::{Pose, Quat, Vec3};

    use super::*;

    fn fingerprint(id: u64) -> SpaceFingerprint {
        SpaceFingerprint::new(
            id,
            Pose {
                position: Vec3::ZERO,
                rotation: Quat::IDENTITY,
            },
            None,
        )
        .unwrap()
    }

    fn raw_sample(ms: u64, rotation: Quat) -> TimedSample {
        TimedSample {
            at: Duration::from_millis(ms),
            pose: Pose {
                position: Vec3::ZERO,
                rotation,
            },
        }
    }

    #[test]
    fn countdown_rounds_up_and_empty_attempt_ends_at_deadline() {
        let mut flow =
            CalibrationFlow::new(CalibrationFlowConfig::default(), AxisMap::IDENTITY, None);
        assert_eq!(flow.view().status, CalibrationStatus::Needed);
        assert!(!flow.start(Duration::ZERO));
        assert_eq!(
            flow.view().status,
            CalibrationStatus::Failed(CalibrationFailure::SpaceUnavailable)
        );

        flow.set_fingerprint(Some(fingerprint(1)));
        let start = Duration::from_secs(1);
        assert!(flow.start(start));
        assert!(!flow.start(Duration::from_secs(2)));

        for (now, remaining_s) in [(1_000, 20), (1_001, 20), (2_000, 19), (20_999, 1)] {
            assert!(flow.tick(Duration::from_millis(now), 0).is_none());
            assert_eq!(
                flow.view().status,
                CalibrationStatus::Collecting {
                    progress: 0,
                    counting: false,
                    counted_ms: 0,
                    hint: None,
                    remaining_s,
                    pair: None,
                }
            );
        }
        assert!(flow.tick(Duration::from_secs(21), 0).is_none());
        assert_eq!(
            flow.view().status,
            CalibrationStatus::Failed(CalibrationFailure::NoMotion)
        );
        assert_eq!(flow.active(), (AxisMap::IDENTITY, Calibration::IDENTITY));
        assert!(!flow.view().has_calibration);
    }

    #[test]
    fn samples_outside_the_trial_are_rejected_and_one_valid_sample_is_still_insufficient() {
        let mut flow =
            CalibrationFlow::new(CalibrationFlowConfig::default(), AxisMap::IDENTITY, None);
        flow.set_fingerprint(Some(fingerprint(1)));
        assert!(flow.start(Duration::from_secs(1)));
        assert!(!flow.add_controller(2, raw_sample(999, Quat::IDENTITY)));
        assert!(!flow.add_controller(2, raw_sample(21_001, Quat::IDENTITY)));
        assert!(flow.add_controller(2, raw_sample(1_001, Quat::IDENTITY)));

        assert!(flow.tick(Duration::from_secs(21), 0).is_none());
        assert_eq!(
            flow.view().status,
            CalibrationStatus::Failed(CalibrationFailure::NoMotion)
        );
        let mut attempts = flow.take_attempts();
        assert_eq!(attempts.len(), 1);
        let attempt = attempts.pop().unwrap();
        assert_eq!(attempt.trace.events.len(), 2);
        assert!(matches!(
            attempt.trace.events[0],
            AttemptEvent::Controller { .. }
        ));
    }

    fn timing_flow() -> CalibrationFlow {
        let mut config = CalibrationFlowConfig::default();
        // The synthetic stream has varying speed and intentionally zero spread.
        // Isolate the timing requirement to exercise exact 5 ms increments.
        config.fit.max_offset_ms = 0;
        config.fit.count.min_turn_rad = 0.0;
        config.fit.count.min_turn_second_std_m = 0.0;
        config.fit.count.required_horizontal_std_m = 0.0;
        config.fit.count.required_second_std_m = 0.0;
        config.fit.count.required_duration = Duration::from_secs(1);
        let mut flow = CalibrationFlow::new(config, AxisMap::IDENTITY, None);
        flow.set_fingerprint(Some(fingerprint(1)));
        assert!(flow.start(Duration::ZERO));
        flow
    }

    fn varying_speed_samples(flow: &mut CalibrationFlow, start_ms: u64, elapsed_ms: u64) {
        let seconds = elapsed_ms as f64 / 1_000.0;
        let sample = TimedSample {
            at: Duration::from_millis(start_ms + elapsed_ms),
            pose: Pose {
                position: Vec3::new(seconds * seconds * 0.4, 0.0, 0.0),
                rotation: Quat::IDENTITY,
            },
        };
        flow.add_tracker(1, sample);
        assert!(flow.add_controller_with_hand(2, sample, Some(ControllerHand::Left)));
    }

    fn fake_success() -> FigureEightFit {
        FigureEightFit {
            axis_map: AxisMap::IDENTITY,
            calibration: Calibration::IDENTITY,
            offset_ms: 0,
            sample_count: 1,
            position_rms_m: 0.0,
            orientation_spread_rad: 0.0,
            lever_arm_m: Vec3::ZERO,
            lever_m: 0.0,
            lever_se_m: 0.0,
            axis_residual_ratio: None,
            scale_mode: ScaleMode::FixedByConfig,
            off_pivot_rms_m: 0.0,
        }
    }

    #[test]
    fn near_ready_does_not_fit_and_first_ready_tick_fits_immediately() {
        let mut flow = timing_flow();
        let mut started = None;
        let mut saw_near_ready = false;
        for elapsed_ms in (0..=3_000).step_by(5) {
            varying_speed_samples(&mut flow, 0, elapsed_ms);
            let now = Duration::from_millis(elapsed_ms);
            flow.tick_with_fitter(now, 0, |_, _| {
                assert!(started.replace(now).is_none());
                (Err(FitError::Unsolved), FigureEightDiagnostics::default())
            });
            let State::Collecting(attempt) = &flow.state else {
                panic!("fit retry should leave the attempt collecting");
            };
            if attempt.progress.duration == Duration::from_millis(995) {
                assert!((attempt.progress.peak - 0.995).abs() < f64::EPSILON);
                assert_eq!(attempt.progress.progress, 98);
                assert!(started.is_none());
                saw_near_ready = true;
            }
            if started.is_some() {
                assert_eq!(attempt.fit_started_at, Some(now));
                assert_eq!(attempt.progress.progress, 99);
                assert!(matches!(
                    flow.view().status,
                    CalibrationStatus::Collecting {
                        pair: Some(CalibrationPair {
                            tracker: 1,
                            hand: Some(ControllerHand::Left)
                        }),
                        ..
                    }
                ));
                break;
            }
        }
        assert!(saw_near_ready);
        assert!(started.is_some());
    }

    #[test]
    fn fit_retries_use_the_grace_and_attempt_deadline_ticks_even_when_early() {
        for (start, ticks, expected) in [
            (
                3_000,
                &[0, 500, 1_000, 1_500, 2_000, 2_500, 2_900, 3_000][..],
                &[0, 500, 1_000, 1_500, 2_000, 2_500, 3_000][..],
            ),
            (
                3_000,
                &[0, 550, 1_100, 1_650, 2_200, 2_750, 2_900, 3_000][..],
                &[0, 550, 1_100, 1_650, 2_200, 2_750, 3_000][..],
            ),
            (
                18_800,
                &[0, 500, 1_000, 1_200][..],
                &[0, 500, 1_000, 1_200][..],
            ),
        ] {
            for succeeds in [false, true] {
                let mut flow = timing_flow();
                for elapsed_ms in (0..=3_000).step_by(5) {
                    varying_speed_samples(&mut flow, start - 3_000, elapsed_ms);
                }
                let final_tick = *ticks.last().unwrap();
                let mut fits = Vec::new();
                for &offset in ticks {
                    let terminal_success = succeeds && offset == final_tick;
                    let record = flow.tick_with_fitter(
                        Duration::from_millis(start + offset),
                        0,
                        |collector, _| {
                            assert_eq!(collector.pair().map(|pair| pair.tracker), Some(1));
                            fits.push(offset);
                            let result = if terminal_success {
                                Ok(fake_success())
                            } else {
                                Err(FitError::Unsolved)
                            };
                            (result, FigureEightDiagnostics::default())
                        },
                    );
                    assert_eq!(record.is_some(), terminal_success);
                    if offset < final_tick {
                        assert!(matches!(
                            flow.view().status,
                            CalibrationStatus::Collecting { progress: 99, .. }
                        ));
                    }
                }
                assert_eq!(fits, expected);
                let expected_status = if succeeds {
                    CalibrationStatus::Saving
                } else {
                    CalibrationStatus::Failed(CalibrationFailure::AxisMismatch)
                };
                assert_eq!(flow.view().status, expected_status);
                if succeeds {
                    flow.cancel();
                    assert_eq!(flow.view().status, CalibrationStatus::Saving);
                    flow.finish_save(true);
                }
                let attempt = flow.take_attempts().pop().unwrap();
                let diagnostics = attempt.trace.diagnostics.unwrap();
                assert_eq!(
                    diagnostics.fit_started_at,
                    Some(Duration::from_millis(start))
                );
                assert_eq!(
                    diagnostics.fit_error,
                    if succeeds {
                        None
                    } else {
                        Some(FitError::Unsolved)
                    }
                );
            }
        }
    }

    #[test]
    fn last_fit_at_either_deadline_uses_all_mature_samples_once() {
        let frame_at = |frame: u64| Duration::from_nanos(frame * 1_000_000_000 / 30);
        let run = |timeout, fit_grace| {
            let mut config = CalibrationFlowConfig::default();
            config.fit.timeout = timeout;
            config.fit_grace = fit_grace;
            config.fit_retry_interval = Duration::from_millis(550);
            let mut flow = CalibrationFlow::new(config, AxisMap::IDENTITY, None);
            flow.set_fingerprint(Some(fingerprint(1)));
            assert!(flow.start(Duration::ZERO));
            let mut calls = Vec::new();
            for frame in 0..=600 {
                let now = frame_at(frame);
                let phase = now.as_secs_f64() * std::f64::consts::TAU / 3.0;
                let sample = TimedSample {
                    at: now,
                    pose: Pose {
                        position: Vec3::new(0.25 * phase.sin(), 0.15 * (2.0 * phase).sin(), -0.55),
                        rotation: Quat::IDENTITY,
                    },
                };
                flow.add_tracker(1, sample);
                assert!(flow.add_controller(2, sample));
                flow.tick_with_fitter(now, 0, |collector, _| {
                    assert_eq!(collector.pair().unwrap().offset_ms, 0);
                    let samples = collector
                        .observations()
                        .iter()
                        .filter(|sample| sample.conditions.figure_eight())
                        .map(|sample| sample.at)
                        .collect::<Vec<_>>();
                    calls.push((now, samples));
                    (
                        Err(FitError::AxisMismatch),
                        FigureEightDiagnostics::default(),
                    )
                });
                if flow.view().status == CalibrationStatus::Failed(CalibrationFailure::AxisMismatch)
                {
                    assert_eq!(calls.last().unwrap().0, now);
                    assert_eq!(
                        calls.last().unwrap().1.last(),
                        Some(&frame_at(frame - 2)),
                        "the last sample with enough poses for the full 100 ms window"
                    );
                    flow.tick_with_fitter(now, 0, |_, _| panic!("the final fit already ran"));
                    return calls;
                }
            }
            panic!("the fit never reached its deadline");
        };
        let fit_timeout = run(Duration::from_secs(20), Duration::from_secs(3));
        let fit_started_at = fit_timeout.first().unwrap().0;
        let final_fit_at = fit_timeout.last().unwrap().0;
        assert_eq!(final_fit_at - fit_started_at, Duration::from_secs(3));
        let previous_fit_at = fit_timeout[fit_timeout.len() - 2].0;
        assert!(final_fit_at - previous_fit_at < Duration::from_millis(550));
        assert!(fit_timeout.windows(2).all(|calls| calls[0].0 < calls[1].0));
        let collection_timeout = run(final_fit_at, Duration::from_secs(6));
        assert_eq!(collection_timeout, fit_timeout);
    }

    #[test]
    fn another_moving_controller_with_a_matching_tracker_does_not_trigger_apart() {
        for second_tracker in [false, true] {
            let mut flow = timing_flow();
            flow.config.fit.count.min_turn_rad = 100.0;
            flow.config.fit.pair.switch_after = Duration::from_secs(60);
            for ms in (0..=4_000).step_by(10) {
                let seconds = ms as f64 / 1_000.0;
                let mut first = raw_sample(ms, Quat::IDENTITY);
                let first_time = seconds.min(1.5);
                first.pose.position.x = first_time * first_time * 0.4;
                flow.add_tracker(1, first);
                assert!(flow.add_controller(2, first));
                let mut second = first;
                let second_time = (seconds - 1.5).max(0.0);
                second.pose.position.x = second_time * second_time * 0.3;
                assert!(flow.add_controller(20, second));
                if second_tracker {
                    flow.add_tracker(10, second);
                }
                assert!(flow.tick(first.at, 0).is_none());
            }
            let CalibrationStatus::Collecting { pair, hint, .. } = flow.view().status else {
                panic!("still collecting");
            };
            assert_eq!(pair.map(|pair| pair.tracker), Some(1));
            assert_eq!(hint, (!second_tracker).then_some(CalibrationHint::Apart));
        }
    }

    #[test]
    fn fingerprint_changes_before_save_preserve_previous_calibration() {
        for (fingerprint_after, failure) in [
            (None, CalibrationFailure::SpaceUnavailable),
            (Some(fingerprint(2)), CalibrationFailure::SpaceChanged),
        ] {
            let mut flow = timing_flow();
            let previous = CalibrationRecord {
                axis_map: AxisMap::IDENTITY,
                calibration: Calibration::new(0.2, Vec3::new(3.0, 2.0, 1.0), 0.99),
                position_rms_m: 0.01,
                sample_count: 45,
                offset_ms: -20,
                created_at_unix_s: 0,
                fingerprint: fingerprint(1),
            };
            flow.record = Some(previous);
            for ms in (0..=3_000).step_by(5) {
                varying_speed_samples(&mut flow, 0, ms);
            }
            let candidate = flow.tick_with_fitter(Duration::from_secs(3), 0, |_, _| {
                (Ok(fake_success()), FigureEightDiagnostics::default())
            });
            assert!(candidate.is_some());
            assert_eq!(flow.view().status, CalibrationStatus::Saving);
            flow.set_fingerprint_at(fingerprint_after, Duration::from_millis(3_001));
            assert_eq!(flow.view().status, CalibrationStatus::Failed(failure));
            flow.finish_save(true);
            assert_eq!(flow.active(), (previous.axis_map, previous.calibration));
            let attempts = flow.take_attempts();
            assert_eq!(attempts.len(), 1);
            assert_eq!(attempts[0].trace.end, AttemptEnd::Failed(failure));
        }
    }

    #[test]
    fn space_change_and_cancel_keep_the_saved_axis_and_transform_together() {
        let old = fingerprint(1);
        let current = fingerprint(2);
        let saved = CalibrationRecord {
            axis_map: "+x+z-y".parse().unwrap(),
            calibration: Calibration::new(0.5, Vec3::new(1.0, 2.0, 3.0), 1.03),
            position_rms_m: 0.01,
            sample_count: 45,
            offset_ms: -20,
            created_at_unix_s: 0,
            fingerprint: old,
        };
        let mut flow = CalibrationFlow::new(
            CalibrationFlowConfig::default(),
            AxisMap::IDENTITY,
            Some(saved),
        );
        assert_eq!(flow.view().status, CalibrationStatus::Calibrated);
        assert!(!flow.usable_in_current_space());
        flow.set_fingerprint(Some(current));
        assert!(!flow.usable_in_current_space());
        assert_eq!(flow.view().status, CalibrationStatus::NeedsRecalibration);
        assert!(flow.start(Duration::ZERO));
        assert!(flow.view().needs_recalibration);
        flow.cancel();
        assert_eq!(flow.view().status, CalibrationStatus::NeedsRecalibration);

        assert!(flow.start(Duration::from_secs(1)));
        flow.set_fingerprint(Some(old));
        assert_eq!(
            flow.view().status,
            CalibrationStatus::Failed(CalibrationFailure::SpaceChanged)
        );
        assert!(!flow.view().needs_recalibration);
        assert!(flow.usable_in_current_space());
        assert!(flow.start(Duration::from_secs(2)));
        flow.set_fingerprint(None);
        assert!(!flow.usable_in_current_space());
        assert_eq!(
            flow.view().status,
            CalibrationStatus::Failed(CalibrationFailure::SpaceUnavailable)
        );
        assert!(flow.tick(Duration::from_secs(3), 0).is_none());
        assert_eq!(flow.active(), (saved.axis_map, saved.calibration));
    }

    #[test]
    fn save_acknowledgments_control_the_active_pair_and_board_completion() {
        let candidate = CalibrationRecord {
            axis_map: "+x+z-y".parse().unwrap(),
            calibration: Calibration::new(0.5, Vec3::new(1.0, 2.0, 3.0), 1.03),
            position_rms_m: 0.01,
            sample_count: 45,
            offset_ms: -20,
            created_at_unix_s: 2,
            fingerprint: fingerprint(2),
        };
        let previous = CalibrationRecord {
            axis_map: "+z+y-x".parse().unwrap(),
            calibration: Calibration::new(0.2, Vec3::new(3.0, 2.0, 1.0), 0.99),
            fingerprint: fingerprint(1),
            ..candidate
        };
        for saved in [None, Some(previous)] {
            let mut flow =
                CalibrationFlow::new(CalibrationFlowConfig::default(), AxisMap::IDENTITY, saved);
            flow.set_fingerprint(Some(candidate.fingerprint));
            let active = flow.active();
            flow.state = State::Saving(candidate);
            assert_eq!(flow.active(), active);
            assert!(!flow.is_collecting());
            assert_eq!(flow.view().status, CalibrationStatus::Saving);
            flow.cancel();
            assert_eq!(flow.view().status, CalibrationStatus::Saving);
            assert!(flow.tick(Duration::ZERO, 0).is_none());
            assert!(!flow.start(Duration::ZERO));

            flow.finish_save(false);
            let failed = flow.view();
            assert_eq!(
                failed.status,
                CalibrationStatus::Failed(CalibrationFailure::SaveFailed)
            );
            assert_eq!(failed.has_calibration, saved.is_some());
            assert_eq!(failed.needs_recalibration, saved.is_some());
            flow.finish_save(true);
            assert_eq!(flow.view(), failed);
            assert_eq!(flow.active(), active);

            assert!(flow.start(Duration::from_secs(1)));
            flow.finish_save(true);
            assert!(flow.is_collecting());
            assert_eq!(flow.active(), active);

            flow.state = State::Saving(candidate);
            flow.finish_save(true);
            assert_eq!(flow.active(), (candidate.axis_map, candidate.calibration));
            let completed = flow.view();
            assert_eq!(
                completed.status,
                CalibrationStatus::Completed {
                    position_rms_m: candidate.position_rms_m,
                    sample_count: candidate.sample_count,
                }
            );
            assert!(!completed.needs_recalibration);
            flow.finish_save(false);
            assert_eq!(flow.view(), completed);
        }
    }
}
