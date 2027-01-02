//! Calibration collection, fitting, and presentation state without I/O.

use std::collections::BTreeMap;
use std::fmt;
use std::ops::RangeInclusive;
use std::time::Duration;

use openut_space::calib::{
    CountProgress, FigureEightCollector, FigureEightConfig, FigureEightDiagnostics, FigureEightFit,
    FigureEightFitStep, FitError, MatchedPair, MotionDiagnostics, PendingFigureEightFit,
    SampleConditions, ScaleHistory, ScaleHistoryMapCheck, ScaleHistoryMaps, ScaleMethod,
    ScalePrior, ScalePriorSource, TimedSample,
};
#[cfg(any(windows, test))]
use openut_space::calib::{ScaleHistoryEntry, ScaleHistoryUpdate, scale_history_candidate};
use openut_space::fingerprint::{SpaceChange, SpaceChangeCause, SpaceDifference, SpaceFingerprint};
use openut_space::origin_change::OriginChangePolicy;
use openut_space::{AxisMap, Calibration, Pose, Quat, Vec3};

use crate::calib_attempt::{
    AfterEnd, AfterTrace, AttemptEnd, AttemptEvent, AttemptTrace, ButtonStart,
};
use crate::steamvr::client::PoseDiagnostics;

mod button;
pub mod devices;
mod origin;

pub use devices::CalibrationDevices;
pub use origin::{CalibrationComparisonDiagnostic, OriginChangeAction, SpaceObservationDiagnostic};

#[cfg(test)]
mod cs3_tests;
#[cfg(test)]
mod cs4_tests;
#[cfg(test)]
mod history_adaptive_tests;

const SAVE_RETRY_INTERVAL: Duration = Duration::from_millis(500);
const SAVE_RETRY_DEADLINE: Duration = Duration::from_secs(2);
const SAVING_MIN_VISIBLE: Duration = Duration::from_millis(500);
const SAVING_ACK_TIMEOUT: Duration = Duration::from_secs(1);
const AFTER_DURATION: Duration = Duration::from_secs(60);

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
    AxisConflict,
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
    pub controller: Option<u32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CalibrationStart {
    LaserOnly,
    ByButton,
}

/// A synchronous writer reports the shared-clock time after the write returns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaveWriteResult {
    pub finished_at: Duration,
    pub result: Result<(), std::io::ErrorKind>,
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
    pub devices: CalibrationDevices,
    pub start: Option<CalibrationStart>,
    pub pair: Option<CalibrationPair>,
}

struct Attempt {
    button_start: Option<ButtonStart>,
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
    pair_selected_at: Option<Duration>,
    events: Vec<AttemptEvent>,
    last_fit: Option<FigureEightDiagnostics>,
    last_fit_error: Option<FitError>,
    pending_fit: Option<Box<PendingFigureEightFit>>,
    history_map_check: Option<ScaleHistoryMapCheck>,
    stage1_applied_at: Option<Duration>,
    stage2_applied_at: Option<Duration>,
    steamvr: Option<PoseDiagnostics>,
}

/// An attempt's private-data-free input trace and the diagnostics produced by its fit.
#[derive(Clone)]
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
    pub stage1_applied_at: Option<Duration>,
    pub stage2_applied_at: Option<Duration>,
    pub pair: Option<MatchedPair>,
    pub samples: Vec<CalibrationSampleDiagnostic>,
    pub first_figure_eight_at: Option<Duration>,
    pub figure_eight_fraction: f64,
    pub save_retries: u32,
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
            let grace_elapsed = self.progress.last_counted.is_some()
                || self
                    .pair_selected_at
                    .is_some_and(|at| now.saturating_sub(at) >= config.fit.count.turn_window);
            return grace_elapsed.then_some(CalibrationHint::Small);
        }
        let tracker_present = self.collector.tracker_observed_since(since, now);
        ((self.button_start.is_some() || tracker_present)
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
        let pair = anonymize_device_slots(
            &mut self.events,
            self.collector.pair(),
            &mut self.button_start,
        );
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
                button_start: self.button_start,
                config: config.clone(),
                elapsed: relative(now),
                events: self.events,
                end,
                steamvr: self.steamvr,
                dashboard: None,
                after: None,
                diagnostics: Some(AttemptDiagnostics {
                    progress: CountProgress {
                        last_counted: self.progress.last_counted.map(relative),
                        ..self.progress
                    },
                    fit: self.last_fit,
                    fit_error: self.last_fit_error,
                    fit_started_at: self.fit_started_at.map(relative),
                    stage1_applied_at: self.stage1_applied_at.map(relative),
                    stage2_applied_at: self.stage2_applied_at.map(relative),
                    pair,
                    samples,
                    first_figure_eight_at,
                    figure_eight_fraction,
                    save_retries: 0,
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
    button_start: &mut Option<ButtonStart>,
) -> Option<MatchedPair> {
    let mut trackers = Vec::new();
    if let Some(start) = button_start {
        trackers.push(start.tracker);
    }
    let mut controllers = Vec::new();
    for event in events.iter() {
        match *event {
            AttemptEvent::Tracker { device, .. }
            | AttemptEvent::TrackerMotion { device, .. }
            | AttemptEvent::SteamvrTracker { device, .. }
            | AttemptEvent::SteamvrTrackerDisplay { device, .. } => trackers.push(device),
            AttemptEvent::Controller { device, .. }
            | AttemptEvent::ControllerDisplay { device, .. } => controllers.push(device),
            AttemptEvent::Tick { .. } => {}
        }
    }
    for slots in [&mut trackers, &mut controllers] {
        // Preserve device ordering because matching breaks ties by slot number.
        slots.sort_unstable();
        slots.dedup();
    }
    let slot = |ids: &[u32], device| ids.partition_point(|&id| id < device) as u32;
    if let Some(start) = button_start {
        start.tracker = slot(&trackers, start.tracker);
    }
    for event in events {
        match event {
            AttemptEvent::Tracker { device, .. }
            | AttemptEvent::TrackerMotion { device, .. }
            | AttemptEvent::SteamvrTracker { device, .. }
            | AttemptEvent::SteamvrTrackerDisplay { device, .. } => {
                *device = slot(&trackers, *device)
            }
            AttemptEvent::Controller { device, .. }
            | AttemptEvent::ControllerDisplay { device, .. } => {
                *device = slot(&controllers, *device)
            }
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
    Saving(Box<SaveSession>),
    Completed,
    Failed(CalibrationFailure),
}

#[derive(Clone, Copy)]
struct SaveSession {
    record: CalibrationRecord,
    pair: Option<CalibrationPair>,
    started_at: Duration,
    last_write_started_at: Option<Duration>,
    written_at: Option<Duration>,
    shown_at: Option<Duration>,
    writes: u32,
    previous_writes: u32,
    comparison: Option<CalibrationComparisonDiagnostic>,
}

struct AfterCollection {
    attempt: CalibrationAttempt,
    pair: CalibrationPair,
    fingerprint: SpaceFingerprint,
    origin: Duration,
    completed_at: Duration,
    deadline: Duration,
}

#[cfg(any(windows, test))]
pub(crate) struct MapArchiveCommit {
    pub(crate) maps: ScaleHistoryMaps<CalibrationRecord>,
    pub(crate) restored: Option<ScaleHistory>,
}

impl SaveSession {
    fn new(record: CalibrationRecord, pair: Option<CalibrationPair>, now: Duration) -> Self {
        Self {
            record,
            pair,
            started_at: now,
            last_write_started_at: None,
            written_at: None,
            shown_at: None,
            writes: 0,
            previous_writes: 0,
            comparison: None,
        }
    }
}

/// Diagnostic evidence contains magnitudes only, never a space identifier or pose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpaceChangeDiagnostic {
    pub difference: SpaceDifference,
    /// `None` means the saved calibration predates this process.
    pub calibration_age: Option<Duration>,
    pub cause: SpaceChangeCause,
    pub action: OriginChangeAction,
}

impl fmt::Display for SpaceChangeDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        struct Number(Option<f64>);
        impl fmt::Display for Number {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self.0 {
                    Some(value) => write!(f, "{value:.3}"),
                    None => f.write_str("unavailable"),
                }
            }
        }
        write!(
            f,
            "SteamVR space changed: universe_same={} origin_translation_m={} origin_rotation_deg={} origin_yaw_deg={} play_area_changed={} calibration_age_s=",
            self.difference.universe_same,
            Number(self.difference.translation_m),
            Number(self.difference.rotation_deg),
            Number(self.difference.yaw_deg),
            self.difference.play_area_changed,
        )?;
        match self.calibration_age {
            Some(age) => write!(f, "{:.3}", age.as_secs_f64()),
            None => f.write_str("before_startup"),
        }?;
        write!(
            f,
            " trigger={} origin_horizontal_m={} origin_vertical_m={} origin_tilt_deg={} action={}",
            self.cause,
            Number(self.difference.horizontal_m),
            Number(self.difference.vertical_m),
            Number(self.difference.tilt_deg),
            self.action
        )
    }
}

pub struct CalibrationFlow {
    config: CalibrationFlowConfig,
    configured_axis: AxisMap,
    record: Option<CalibrationRecord>,
    provisional: Option<(AxisMap, Calibration)>,
    fingerprint: Option<SpaceFingerprint>,
    needs_recalibration: bool,
    pending_space_change: Option<SpaceChangeDiagnostic>,
    origin_change_policy: OriginChangePolicy,
    space_change_cause: SpaceChangeCause,
    space_connection_settled: bool,
    last_space_observation: Option<(Option<SpaceFingerprint>, SpaceChangeCause)>,
    last_judged_space_change: Option<(SpaceChangeCause, OriginChangeAction)>,
    handled_origin: Option<SpaceFingerprint>,
    pending_origin_follow: Option<CalibrationRecord>,
    pending_calibration_comparison: Option<CalibrationComparisonDiagnostic>,
    last_calibration_completed_at: Option<Duration>,
    state: State,
    pending_attempt: Option<CalibrationAttempt>,
    finished_attempts: Vec<CalibrationAttempt>,
    retained_save: Option<SaveSession>,
    retained_attempt: Option<CalibrationAttempt>,
    devices: CalibrationDevices,
    overlay_visible: bool,
    buttons: button::ButtonStarts,
    completed_seen: bool,
    attempt_started_at: Option<Duration>,
    after: Option<AfterCollection>,
    last_observed_at: Duration,
    scale_history: Option<ScaleHistory>,
    scale_history_maps: Option<ScaleHistoryMaps<CalibrationRecord>>,
    scale_history_enabled: bool,
    scale_history_prior: Option<ScalePrior>,
    base_scale_prior_sd: f64,
    pending_history_attempt: Option<u64>,
    #[cfg(any(windows, test))]
    pending_history_previous: Option<CalibrationRecord>,
    pending_history_map_check: Option<ScaleHistoryMapCheck>,
}

impl CalibrationFlow {
    pub fn new(
        config: CalibrationFlowConfig,
        configured_axis: AxisMap,
        saved: Option<CalibrationRecord>,
    ) -> Self {
        let base_scale_prior_sd = config.fit.scale_prior_sd;
        Self {
            config,
            configured_axis,
            record: saved,
            provisional: None,
            fingerprint: None,
            needs_recalibration: false,
            pending_space_change: None,
            origin_change_policy: OriginChangePolicy::default(),
            space_change_cause: SpaceChangeCause::Connection,
            space_connection_settled: true,
            last_space_observation: None,
            last_judged_space_change: None,
            handled_origin: None,
            pending_origin_follow: None,
            pending_calibration_comparison: None,
            last_calibration_completed_at: None,
            state: State::Idle,
            pending_attempt: None,
            finished_attempts: Vec::new(),
            retained_save: None,
            retained_attempt: None,
            devices: CalibrationDevices::default(),
            overlay_visible: false,
            buttons: button::ButtonStarts::default(),
            completed_seen: false,
            attempt_started_at: None,
            after: None,
            last_observed_at: Duration::ZERO,
            scale_history: None,
            scale_history_maps: Some(ScaleHistoryMaps::default()),
            scale_history_enabled: false,
            scale_history_prior: None,
            base_scale_prior_sd,
            pending_history_attempt: None,
            #[cfg(any(windows, test))]
            pending_history_previous: None,
            pending_history_map_check: None,
        }
    }

    /// Supplies freshly loaded evidence before a live attempt, without changing an active fit.
    pub fn set_scale_history(&mut self, history: ScaleHistory, enabled: bool) {
        if !matches!(self.state, State::Collecting(_) | State::Saving(_)) {
            self.scale_history = Some(history);
            self.scale_history_enabled = enabled;
        }
    }

    pub fn scale_history(&self) -> Option<&ScaleHistory> {
        self.scale_history.as_ref()
    }

    #[cfg(any(windows, test))]
    pub(crate) fn set_scale_history_maps(
        &mut self,
        maps: Option<ScaleHistoryMaps<CalibrationRecord>>,
    ) {
        if !matches!(self.state, State::Collecting(_) | State::Saving(_)) {
            self.scale_history_maps = maps;
        }
    }

    #[cfg(any(windows, test))]
    pub(crate) fn restore_scale_history(&mut self, history: Option<ScaleHistory>) {
        self.scale_history = history;
    }

    pub fn scale_history_prior(&self) -> Option<ScalePrior> {
        self.scale_history_prior
    }

    pub fn take_scale_history_map_check(&mut self) -> Option<ScaleHistoryMapCheck> {
        self.pending_history_map_check.take()
    }

    pub fn pending_history_attempt(&self) -> Option<u64> {
        self.pending_history_attempt
    }

    #[cfg(any(windows, test))]
    pub(crate) fn prepare_map_archive_commit(&self) -> Option<MapArchiveCommit> {
        let started_at = self.pending_history_attempt?;
        let previous = self.pending_history_previous?;
        let active = self.scale_history.as_ref()?;
        let attempt = self
            .pending_attempt
            .as_ref()
            .or_else(|| self.after.as_ref().map(|after| &after.attempt))
            .or_else(|| {
                self.finished_attempts
                    .iter()
                    .rev()
                    .find(|attempt| attempt.trace.started_at_unix_ms == started_at)
            })?;
        if attempt.trace.started_at_unix_ms != started_at
            || attempt.trace.end != AttemptEnd::Completed
        {
            return None;
        }
        let check = attempt
            .trace
            .diagnostics
            .as_ref()?
            .fit
            .as_ref()?
            .scale_history_map_check?;
        if !check.changed {
            return None;
        }
        let mut maps = self.scale_history_maps.as_ref()?.clone();
        let restored = maps.switch(previous, active.clone(), check.returned_history_slot);
        Some(MapArchiveCommit { maps, restored })
    }

    /// Adds evidence after calibration persistence succeeds. The caller writes
    /// the optional archive first and reserves the real attempt basename.
    #[cfg(any(windows, test))]
    pub(crate) fn commit_scale_history_with_archive(
        &mut self,
        completed_at: String,
        filename: String,
        archive: Option<MapArchiveCommit>,
    ) -> Option<ScaleHistoryUpdate> {
        let started_at = self.pending_history_attempt.take()?;
        self.pending_history_previous = None;
        let history = self.scale_history.as_mut()?;
        let attempt = self
            .pending_attempt
            .as_mut()
            .or_else(|| self.after.as_mut().map(|after| &mut after.attempt))
            .or_else(|| {
                self.finished_attempts
                    .iter_mut()
                    .rev()
                    .find(|attempt| attempt.trace.started_at_unix_ms == started_at)
            })?;
        if attempt.trace.started_at_unix_ms != started_at
            || attempt.trace.end != AttemptEnd::Completed
        {
            return None;
        }
        let fit = attempt.trace.diagnostics.as_mut()?.fit.as_mut()?;
        let mut cleared_map_change = false;
        if let Some(check) = &mut fit.scale_history_map_check
            && check.changed
        {
            if let Some(archive) = archive {
                self.scale_history_maps = Some(archive.maps);
                if let Some(restored) = archive.restored {
                    *history = restored;
                } else {
                    history.clear_for_map_change(completed_at.clone());
                    cleared_map_change = true;
                }
            } else {
                // An archive write failed. The new calibration is already
                // saved; keep the previous map-change history behavior and
                // don't tell replay that an archive switch was persisted.
                check.returned = None;
                check.returned_distance_m = None;
                check.returned_history_slot = None;
                history.clear_for_map_change(completed_at.clone());
                cleared_map_change = true;
            }
        }
        let mut update = match scale_history_candidate(&attempt.trace.config.fit, fit) {
            Ok((scale, se)) => history.add(ScaleHistoryEntry {
                completed_at,
                attempt: filename,
                scale,
                se,
                deviation: 0,
            }),
            Err(reason) => ScaleHistoryUpdate::skipped(reason),
        };
        update.cleared_map_change = cleared_map_change;
        fit.scale_history_update = Some(update);
        Some(update)
    }

    #[cfg(test)]
    fn commit_scale_history(
        &mut self,
        completed_at: String,
        filename: String,
    ) -> Option<ScaleHistoryUpdate> {
        let archive = self.prepare_map_archive_commit();
        self.commit_scale_history_with_archive(completed_at, filename, archive)
    }

    fn annotate_scale_prior(prior: Option<ScalePrior>, diagnostics: &mut FigureEightDiagnostics) {
        if diagnostics.scale_method == Some(ScaleMethod::Staged)
            && let Some(prior) = prior
        {
            diagnostics.scale_prior_source = Some(prior.source);
            diagnostics.scale_history_count = Some(prior.count);
        }
    }

    /// Returns the entire transform currently applied to raw dongle poses.
    pub fn active(&self) -> (AxisMap, Calibration) {
        if let Some(provisional) = self.provisional {
            return provisional;
        }
        self.record
            .map_or((self.configured_axis, Calibration::IDENTITY), |record| {
                (record.axis_map, record.calibration)
            })
    }

    /// Includes a provisional fit even when it is numerically the identity.
    #[cfg(any(test, windows))]
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn has_active_calibration(&self) -> bool {
        self.provisional.is_some() || self.record.is_some()
    }

    #[cfg(any(test, windows))]
    pub(crate) fn usable_in_current_space(&self) -> bool {
        self.fingerprint.is_some() && self.record.is_some() && !self.needs_recalibration
    }

    pub fn is_collecting(&self) -> bool {
        matches!(self.state, State::Collecting(_))
    }

    /// Whether an active trial is collecting samples or saving its result.
    #[cfg(any(test, windows))]
    pub fn is_calibrating(&self) -> bool {
        matches!(self.state, State::Collecting(_) | State::Saving(_))
    }

    /// The post-calibration recording interval, on the shared monotonic clock.
    pub fn after_window(&self) -> Option<RangeInclusive<Duration>> {
        self.after
            .as_ref()
            .map(|after| after.completed_at..=after.deadline)
    }

    /// The selected runtime devices, retained only while after capture is active.
    pub fn after_pair(&self) -> Option<CalibrationPair> {
        self.after.as_ref().map(|after| after.pair)
    }

    /// Stops post-calibration recording without changing the presentation state.
    pub fn finish_after_at(&mut self, now: Duration, reason: AfterEnd) {
        self.observe_clock(now);
        self.advance_after(now);
        self.finish_after(reason);
    }

    fn advance_after(&mut self, now: Duration) {
        if self
            .after
            .as_ref()
            .is_some_and(|after| now >= after.deadline)
        {
            self.finish_after(AfterEnd::Elapsed);
        }
    }

    fn finish_after(&mut self, reason: AfterEnd) {
        if let Some(mut after) = self.after.take() {
            if let Some(trace) = &mut after.attempt.trace.after {
                trace.end = reason;
            }
            self.finished_attempts.push(after.attempt);
        }
    }

    fn observe_clock(&mut self, at: Duration) {
        self.last_observed_at = self.last_observed_at.max(at);
    }

    /// Inclusive bounds for samples in the active trial, on the shared clock.
    pub fn collection_window(&self) -> Option<RangeInclusive<Duration>> {
        let State::Collecting(attempt) = &self.state else {
            return None;
        };
        if attempt.pending_fit.is_some() {
            return None;
        }
        Some(attempt.started_at..=attempt.deadline)
    }

    /// Starts collecting without replacing an active calibration.
    pub fn start(&mut self, now: Duration) -> bool {
        self.start_at(now, 0)
    }

    /// Starts collecting and associates the attempt with its wall-clock start.
    pub fn start_at(&mut self, now: Duration, started_at_unix_ms: u64) -> bool {
        self.start_attempt(now, started_at_unix_ms, None)
    }

    fn start_attempt(
        &mut self,
        now: Duration,
        started_at_unix_ms: u64,
        button_start: Option<ButtonStart>,
    ) -> bool {
        self.observe_clock(now);
        if matches!(self.state, State::Collecting(_) | State::Saving(_))
            || self.retained_save.is_some()
        {
            return false;
        }
        self.finish_after_at(now, AfterEnd::NewAttempt);
        self.pending_history_map_check = None;
        if let Some(history) = &self.scale_history {
            let mut configured = self.config.fit.clone();
            configured.scale_prior_sd = self.base_scale_prior_sd;
            let prior = history.prior(self.scale_history_enabled, &configured);
            self.config.fit.scale_prior_center = prior.center;
            self.config.fit.scale_prior_sd = prior.sd;
            self.scale_history_prior = Some(prior);
        }
        let Some(fingerprint) = self.fingerprint else {
            let failure = CalibrationFailure::SpaceUnavailable;
            self.state = State::Failed(failure);
            self.finished_attempts.push(CalibrationAttempt {
                trace: AttemptTrace {
                    started_at_unix_ms,
                    button_start,
                    config: self.config.clone(),
                    elapsed: Duration::ZERO,
                    events: Vec::new(),
                    end: AttemptEnd::Failed(failure),
                    steamvr: None,
                    dashboard: None,
                    after: None,
                    diagnostics: Some(AttemptDiagnostics::default()),
                },
            });
            self.refresh_button_context(now);
            return false;
        };
        self.state = State::Collecting(Box::new(Attempt {
            button_start,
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
            pair_selected_at: None,
            events: Vec::new(),
            last_fit: None,
            last_fit_error: None,
            pending_fit: None,
            history_map_check: None,
            stage1_applied_at: None,
            stage2_applied_at: None,
            steamvr: None,
        }));
        self.completed_seen = false;
        self.attempt_started_at = Some(now);
        self.refresh_button_context(now);
        true
    }

    fn refresh_button_context(&mut self, now: Duration) {
        self.buttons.context(now, self.view().status);
    }

    pub fn set_button_start_allowed(&mut self, allowed: bool, now: Duration) {
        self.refresh_button_context(now);
        self.buttons.set_allowed(allowed);
    }

    pub fn observe_button(&mut self, tracker: u32, at: Duration, pressed: bool) {
        self.refresh_button_context(at);
        self.buttons.observe(tracker, at, pressed);
    }

    /// Merge only button values and stamped visibility changes. Missing
    /// transitions apply the latest snapshot conservatively before any button.
    pub fn apply_button_updates(
        &mut self,
        buttons: Vec<(u32, Duration, bool)>,
        visibility: Vec<(bool, Duration)>,
        latest: (bool, Duration, u64),
    ) {
        let generation = self.buttons.generation();
        if generation.wrapping_add(visibility.len() as u64) != latest.2 {
            self.buttons.invalidate();
            self.set_overlay_visible_at(latest.0, latest.1, latest.2);
            for (tracker, at, pressed) in buttons {
                self.observe_button(tracker, at, pressed);
            }
            return;
        }
        enum Input {
            Visibility(bool, u64),
            Button(u32, bool),
        }
        let mut inputs: Vec<_> = visibility
            .into_iter()
            .enumerate()
            .map(|(i, (visible, at))| {
                (
                    at,
                    0,
                    Input::Visibility(visible, generation.wrapping_add(i as u64 + 1)),
                )
            })
            .chain(
                buttons
                    .into_iter()
                    .map(|(tracker, at, pressed)| (at, 1, Input::Button(tracker, pressed))),
            )
            .collect();
        inputs.sort_by_key(|(at, priority, _)| (*at, *priority));
        for (at, _, input) in inputs {
            match input {
                Input::Visibility(visible, generation) => {
                    self.set_overlay_visible_at(visible, at, generation)
                }
                Input::Button(tracker, pressed) => self.observe_button(tracker, at, pressed),
            }
        }
        self.set_overlay_visible_at(latest.0, latest.1, latest.2);
    }

    /// Select one eligible release in this tick, with device order breaking ties.
    pub fn start_button_at(&mut self, now: Duration, unix_ms: u64) -> bool {
        self.refresh_button_context(now);
        let Some(start) = self.buttons.take() else {
            return false;
        };
        let elapsed_ms =
            u64::try_from(now.saturating_sub(start.released_at).as_millis()).unwrap_or(u64::MAX);
        self.start_attempt(
            start.released_at,
            unix_ms.saturating_sub(elapsed_ms),
            Some(start),
        )
    }

    pub fn button_start_pending(&mut self, now: Duration) -> bool {
        self.refresh_button_context(now);
        self.buttons.pending()
    }

    pub fn ignored_button_releases(&self) -> u64 {
        self.buttons.ignored()
    }
    pub fn button_start_allowed(&self) -> bool {
        self.buttons.allowed()
    }

    pub fn cancel(&mut self) {
        let now = match &self.state {
            State::Collecting(attempt) => attempt.last_tick,
            State::Saving(save) if self.provisional.is_some() => save.started_at,
            _ => return,
        };
        self.cancel_at(now);
    }

    pub fn cancel_at(&mut self, now: Duration) {
        self.observe_clock(now);
        if self.is_collecting() {
            self.complete_attempt(now, AttemptEnd::Cancelled, State::Idle);
        } else if self.provisional.is_some() && matches!(self.state, State::Saving(_)) {
            self.provisional = None;
            self.finish_pending_attempt(AttemptEnd::Cancelled);
            self.state = State::Idle;
            self.refresh_button_context(now);
        }
    }

    /// Finishes diagnostic records on application shutdown without starting I/O.
    /// Unlike the UI cancel action, shutdown also abandons an unwritten save.
    pub fn shutdown_at(&mut self, now: Duration) {
        self.finish_after_at(now, AfterEnd::Shutdown);
        match &self.state {
            State::Collecting(_) => self.cancel_at(now),
            State::Saving(save) => {
                let end = if save.written_at.is_some() {
                    AttemptEnd::Completed
                } else {
                    AttemptEnd::Cancelled
                };
                self.finish_pending_attempt(end);
            }
            _ => {}
        }
        self.state = State::Idle;
        self.provisional = None;
        self.retained_save = None;
        self.retained_attempt = None;
        self.completed_seen = false;
        self.refresh_button_context(now);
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

    /// Applies cause-free evidence immediately, including replay and offline tools.
    pub fn set_fingerprint_at(&mut self, fingerprint: Option<SpaceFingerprint>, now: Duration) {
        self.observe_fingerprint_at(fingerprint, now, true);
    }

    fn observe_fingerprint_at(
        &mut self,
        fingerprint: Option<SpaceFingerprint>,
        now: Duration,
        judge: bool,
    ) {
        let was_calibrating = matches!(self.state, State::Collecting(_) | State::Saving(_));
        let previous_diagnostic = self.pending_space_change;
        self.pending_origin_follow = None;
        self.observe_clock(now);
        self.advance_after(now);
        if let Some(after) = &self.after {
            match fingerprint {
                None => self.finish_after(AfterEnd::SteamvrQuit),
                Some(current) if after.fingerprint.compare(&current) == SpaceChange::Changed => {
                    self.finish_after(AfterEnd::SpaceChanged);
                }
                Some(_) => {}
            }
        }
        if self
            .fingerprint
            .zip(fingerprint)
            .is_some_and(|(old, new)| old.compare(&new) == SpaceChange::Changed)
        {
            self.buttons.invalidate();
        }
        if fingerprint.is_none() {
            self.last_space_observation = None;
            self.handled_origin = None;
        }
        self.fingerprint = fingerprint;
        if judge && let Some(current) = fingerprint {
            let changed = self
                .record
                .is_some_and(|record| record.fingerprint.compare(&current) == SpaceChange::Changed);
            if changed
                && !self.needs_recalibration
                && let Some(record) = self.record
            {
                self.pending_space_change = Some(SpaceChangeDiagnostic {
                    difference: record.fingerprint.difference(&current),
                    calibration_age: self
                        .last_calibration_completed_at
                        .map(|completed| now.saturating_sub(completed)),
                    cause: self.space_change_cause,
                    action: OriginChangeAction::Notify,
                });
            }
            self.needs_recalibration = changed;
        }
        if self.retained_save.is_some_and(|saved| {
            fingerprint.is_none_or(|current| {
                saved.record.fingerprint.compare(&current) == SpaceChange::Changed
            })
        }) {
            self.retained_save = None;
            self.retained_attempt = None;
            self.state = State::Idle;
        }
        let expected = match &self.state {
            State::Collecting(attempt) => Some(attempt.fingerprint),
            State::Saving(save) => Some(save.record.fingerprint),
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
        if judge {
            // Read after invalidation, so a trial still active here has survived
            // the same evidence that is about to be judged.
            let trial = match (was_calibrating, &self.state) {
                (false, _) => origin::TrialOutcome::NoTrial,
                (true, State::Collecting(_) | State::Saving(_)) => origin::TrialOutcome::Continued,
                (true, _) => origin::TrialOutcome::Ended,
            };
            self.handle_origin_change(fingerprint, trial, previous_diagnostic, now);
        }
        self.refresh_button_context(now);
    }

    /// The live runtime drains this bounded diagnostic after each space observation.
    pub fn take_space_change(&mut self) -> Option<SpaceChangeDiagnostic> {
        self.pending_space_change.take()
    }

    pub fn add_tracker(&mut self, device: u32, sample: TimedSample) {
        self.add_tracker_motion(device, sample, None);
    }

    /// Motion is saved only after completion, in the received dongle coordinates.
    pub fn add_tracker_with_motion(
        &mut self,
        device: u32,
        sample: TimedSample,
        velocity_mps: Vec3,
        angular_velocity_rps: Vec3,
    ) {
        self.add_tracker_motion(device, sample, Some((velocity_mps, angular_velocity_rps)));
    }

    fn add_tracker_motion(
        &mut self,
        device: u32,
        sample: TimedSample,
        motion: Option<(Vec3, Vec3)>,
    ) {
        if let Some(after) = &mut self.after
            && after.pair.tracker == device
            && sample.at >= after.completed_at
            && sample.at < after.deadline
            && valid_after_pose(sample.pose)
            && let Some(trace) = &mut after.attempt.trace.after
        {
            let device = trace.tracker;
            let sample = relative_sample(sample, after.origin);
            let finite = |value: Vec3| [value.x, value.y, value.z].into_iter().all(f64::is_finite);
            let event = match motion {
                Some((velocity, angular)) if finite(velocity) || finite(angular) => {
                    AttemptEvent::TrackerMotion {
                        device,
                        sample,
                        velocity_mps: finite(velocity).then_some(velocity),
                        angular_velocity_rps: finite(angular).then_some(angular),
                    }
                }
                _ => AttemptEvent::Tracker { device, sample },
            };
            trace.events.push(event);
        }
        if let State::Collecting(attempt) = &mut self.state
            && attempt.pending_fit.is_none()
            && attempt
                .button_start
                .is_none_or(|start| start.tracker == device)
            && sample.at <= attempt.deadline
            && attempt.collector.add_tracker(device, sample)
        {
            attempt.events.push(AttemptEvent::Tracker {
                device,
                sample: relative_sample(sample, attempt.started_at),
            });
        }
    }

    /// SteamVR poses are diagnostic additions to the completed pair only.
    pub fn add_steamvr_tracker(
        &mut self,
        device: u32,
        sample: TimedSample,
        velocity_mps: Vec3,
        angular_velocity_rps: Vec3,
    ) {
        let finite = |value: Vec3| [value.x, value.y, value.z].into_iter().all(f64::is_finite);
        if finite(velocity_mps) && finite(angular_velocity_rps) {
            self.add_after_pose(device, sample, false, |device, sample| {
                AttemptEvent::SteamvrTracker {
                    device,
                    sample,
                    velocity_mps,
                    angular_velocity_rps,
                }
            });
        }
    }

    pub fn add_controller_display(&mut self, device: u32, sample: TimedSample, horizon_s: f64) {
        if (0.0..=0.2).contains(&horizon_s) {
            self.add_after_pose(device, sample, true, |device, sample| {
                AttemptEvent::ControllerDisplay {
                    device,
                    sample,
                    horizon_s,
                }
            });
        }
    }

    pub fn add_steamvr_tracker_display(
        &mut self,
        device: u32,
        sample: TimedSample,
        horizon_s: f64,
    ) {
        if (0.0..=0.2).contains(&horizon_s) {
            self.add_after_pose(device, sample, false, |device, sample| {
                AttemptEvent::SteamvrTrackerDisplay {
                    device,
                    sample,
                    horizon_s,
                }
            });
        }
    }

    fn add_after_pose(
        &mut self,
        device: u32,
        sample: TimedSample,
        controller: bool,
        event: impl FnOnce(u32, TimedSample) -> AttemptEvent,
    ) {
        if let Some(after) = &mut self.after
            && (if controller {
                after.pair.controller == Some(device)
            } else {
                after.pair.tracker == device
            })
            && sample.at >= after.completed_at
            && sample.at < after.deadline
            && valid_after_pose(sample.pose)
            && let Some(trace) = &mut after.attempt.trace.after
        {
            let device = if controller {
                trace.controller
            } else {
                trace.tracker
            };
            trace
                .events
                .push(event(device, relative_sample(sample, after.origin)));
        }
    }

    pub fn add_controller(&mut self, device: u32, sample: TimedSample) -> bool {
        self.add_controller_with_hand(device, sample, None)
    }

    pub fn add_controller_with_hand(
        &mut self,
        device: u32,
        sample: TimedSample,
        _hand: Option<ControllerHand>,
    ) -> bool {
        if let Some(after) = &mut self.after
            && after.pair.controller == Some(device)
            && sample.at >= after.completed_at
            && sample.at < after.deadline
            && valid_after_pose(sample.pose)
            && let Some(trace) = &mut after.attempt.trace.after
        {
            trace.events.push(AttemptEvent::Controller {
                device: trace.controller,
                sample: relative_sample(sample, after.origin),
            });
            return true;
        }
        if let State::Collecting(attempt) = &mut self.state
            && attempt.pending_fit.is_none()
            && sample.at <= attempt.deadline
            && attempt.collector.add_controller(device, sample)
        {
            attempt.events.push(AttemptEvent::Controller {
                device,
                sample: relative_sample(sample, attempt.started_at),
            });
            return true;
        }
        false
    }

    /// Returns a fitted record once it is ready for persistence. Staged fits
    /// expose their provisional transforms through active() before this returns.
    pub fn tick(&mut self, now: Duration, unix_s: u64) -> Option<CalibrationRecord> {
        self.tick_observed(now, unix_s, |_, _, _| {})
    }

    fn tick_observed(
        &mut self,
        now: Duration,
        unix_s: u64,
        observe: impl FnOnce(&FigureEightCollector, &FigureEightConfig, &FigureEightDiagnostics),
    ) -> Option<CalibrationRecord> {
        self.advance_saved(now);
        let record = self.tick_with_steps(
            now,
            unix_s,
            |collector, config| collector.fit_stage_one(config),
            observe,
        );
        self.refresh_button_context(now);
        record
    }

    #[cfg(test)]
    fn tick_with_fitter(
        &mut self,
        now: Duration,
        unix_s: u64,
        fit: impl FnOnce(
            &FigureEightCollector,
            &FigureEightConfig,
        ) -> (Result<FigureEightFit, FitError>, FigureEightDiagnostics),
    ) -> Option<CalibrationRecord> {
        self.tick_with_steps(
            now,
            unix_s,
            |collector, config| {
                let (outcome, diagnostics) = fit(collector, config);
                (outcome.map(FigureEightFitStep::Complete), diagnostics)
            },
            |_, _, _| {},
        )
    }

    fn tick_with_steps(
        &mut self,
        now: Duration,
        unix_s: u64,
        fit: impl FnOnce(
            &FigureEightCollector,
            &FigureEightConfig,
        ) -> (Result<FigureEightFitStep, FitError>, FigureEightDiagnostics),
        observe: impl FnOnce(&FigureEightCollector, &FigureEightConfig, &FigureEightDiagnostics),
    ) -> Option<CalibrationRecord> {
        let State::Collecting(attempt) = &mut self.state else {
            return None;
        };
        attempt.last_tick = now;
        attempt.events.push(AttemptEvent::Tick {
            at: now.saturating_sub(attempt.started_at),
        });
        if let Some(pending) = attempt.pending_fit.take() {
            // No collection, retry throttle, or deadline check may alter the
            // frozen stage-one input at this boundary.
            let (outcome, mut diagnostics) = pending.finish();
            diagnostics.scale_history_map_check = attempt.history_map_check;
            Self::annotate_scale_prior(self.scale_history_prior, &mut diagnostics);
            observe(&attempt.collector, &self.config.fit, &diagnostics);
            attempt.last_fit = Some(diagnostics);
            attempt.last_fit_error = outcome.as_ref().err().copied();
            attempt.last_fit_at = Some(now);
            return match outcome {
                Ok(fit) => self.begin_save(now, unix_s, fit, true),
                Err(error) => {
                    self.fail_attempt(now, fit_failure(error));
                    None
                }
            };
        }
        let expired = now >= attempt.deadline;
        let previous_pair = attempt.collector.pair();
        attempt.progress = attempt.collector.update(now, &self.config.fit);
        let current_pair = attempt.collector.pair();
        if previous_pair.map(|pair| (pair.tracker, pair.controller))
            != current_pair.map(|pair| (pair.tracker, pair.controller))
            || (current_pair.is_some() && attempt.pair_selected_at.is_none())
        {
            attempt.pair_selected_at = current_pair.map(|_| now);
        }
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
        let (mut result, mut diagnostics) = fit(&attempt.collector, &self.config.fit);
        if self.config.fit.scale_method == ScaleMethod::Staged
            && !self.config.fit.fix_scale
            && let (Some(previous), Some(stage1)) = (self.record, diagnostics.stage1)
        {
            let mean = match &result {
                Ok(FigureEightFitStep::Pending(pending)) => pending.first_tracker_mean(),
                _ => attempt.collector.fitted_tracker_mean(
                    stage1.fit.axis_map,
                    stage1.fit.offset_ms,
                    &self.config.fit,
                ),
            };
            if let Some(mean) = mean {
                let mut check = openut_space::origin_change::scale_history_map_check(
                    previous.axis_map,
                    previous.calibration,
                    &previous.fingerprint,
                    stage1.fit.axis_map,
                    stage1.fit.calibration,
                    &attempt.fingerprint,
                    mean,
                );
                let mut returned_prior = None;
                if let Some(check) = &mut check
                    && check.changed
                    && self.scale_history.is_some()
                    && let Some(maps) = &self.scale_history_maps
                {
                    let matched = maps.nearest(|archived| {
                        openut_space::origin_change::scale_history_return_distance(
                            archived.axis_map,
                            archived.calibration,
                            &archived.fingerprint,
                            stage1.fit.axis_map,
                            stage1.fit.calibration,
                            &attempt.fingerprint,
                            mean,
                        )
                    });
                    check.returned = Some(matched.is_some());
                    if let Some((slot, distance)) = matched {
                        check.returned_history_slot = Some(slot);
                        check.returned_distance_m = Some(distance);
                        returned_prior = maps.get(slot).map(|history| {
                            let configured = FigureEightConfig {
                                scale_prior_sd: self.base_scale_prior_sd,
                                ..self.config.fit.clone()
                            };
                            history.prior(self.scale_history_enabled, &configured)
                        });
                    }
                }
                attempt.history_map_check = check;
                diagnostics.scale_history_map_check = check;
                self.pending_history_map_check = check;
                let updated_prior = returned_prior.or_else(|| {
                    check
                        .filter(|check| check.changed)
                        .and(self.scale_history_prior)
                        .filter(|prior| prior.source == ScalePriorSource::History)
                        .map(|prior| ScalePrior {
                            center: 1.0,
                            sd: self.base_scale_prior_sd,
                            source: ScalePriorSource::MapChanged,
                            ..prior
                        })
                });
                if let Some(prior) = updated_prior {
                    if let Ok(FigureEightFitStep::Pending(pending)) = &mut result {
                        match pending.replace_scale_prior(prior.center, prior.sd) {
                            Ok(()) => diagnostics = pending.diagnostics().clone(),
                            Err(error) => result = Err(error),
                        }
                    }
                    diagnostics.scale_history_map_check = check;
                    self.config.fit.scale_prior_center = prior.center;
                    self.config.fit.scale_prior_sd = prior.sd;
                    self.scale_history_prior = Some(prior);
                }
            }
        }
        Self::annotate_scale_prior(self.scale_history_prior, &mut diagnostics);
        observe(&attempt.collector, &self.config.fit, &diagnostics);
        attempt.last_fit = Some(diagnostics);
        attempt.last_fit_error = result.as_ref().err().copied();
        let fit = match result {
            Ok(FigureEightFitStep::Complete(fit)) => fit,
            Ok(FigureEightFitStep::Pending(pending)) => {
                let first = pending.first_fit();
                self.provisional = Some((first.axis_map, first.calibration));
                attempt.stage1_applied_at = Some(now);
                attempt.progress.progress = 99;
                attempt.progress.counting = false;
                attempt.hint = None;
                attempt.pending_fit = Some(pending);
                return None;
            }
            Err(FitError::AxisMismatch | FitError::Unsolved) if !final_fit => return None,
            Err(error) => {
                self.fail_attempt(now, fit_failure(error));
                return None;
            }
        };
        self.begin_save(now, unix_s, fit, false)
    }

    fn begin_save(
        &mut self,
        now: Duration,
        unix_s: u64,
        fit: FigureEightFit,
        provisional: bool,
    ) -> Option<CalibrationRecord> {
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
        let State::Collecting(attempt) = &mut self.state else {
            return None;
        };
        if provisional {
            self.provisional = Some((fit.axis_map, fit.calibration));
            attempt.stage2_applied_at = Some(now);
        }
        let pair = attempt.collector.pair().map(|pair| CalibrationPair {
            tracker: pair.tracker,
            controller: Some(pair.controller),
        });
        let mean =
            attempt
                .collector
                .fitted_tracker_mean(fit.axis_map, fit.offset_ms, &self.config.fit);
        let mut save = SaveSession::new(record, pair, now);
        save.comparison = Some(CalibrationComparisonDiagnostic::between(
            self.record,
            record,
            mean,
            self.origin_change_policy,
            self.last_judged_space_change,
        ));
        if let State::Collecting(attempt) =
            std::mem::replace(&mut self.state, State::Saving(Box::new(save)))
        {
            self.pending_attempt = Some(attempt.finish(now, &self.config, AttemptEnd::Completed));
        }
        Some(record)
    }

    /// Resolves an externally recorded terminal save result during replay.
    /// Live I/O uses poll_save so retries and presentation follow the shared clock.
    pub fn finish_save(&mut self, succeeded: bool) {
        let State::Saving(save) = &self.state else {
            return;
        };
        let mut save = **save;
        self.provisional = None;
        save.writes = save.writes.saturating_add(1);
        self.update_save_retries(save);
        if succeeded {
            self.pending_calibration_comparison = save.comparison;
            self.pending_history_attempt = self.scale_history.as_ref().and_then(|_| {
                self.pending_attempt
                    .as_ref()
                    .map(|attempt| attempt.trace.started_at_unix_ms)
            });
            #[cfg(any(windows, test))]
            {
                self.pending_history_previous = self.record;
            }
            self.record = Some(save.record);
            self.last_judged_space_change = None;
            self.last_calibration_completed_at = Some(self.last_observed_at);
            self.needs_recalibration = self.fingerprint.is_some_and(|current| {
                save.record.fingerprint.compare(&current) == SpaceChange::Changed
            });
            self.state = State::Completed;
            self.completed_seen = self.overlay_visible;
            self.retained_save = None;
            self.retained_attempt = None;
        } else {
            self.retained_save = Some(save);
            self.retained_attempt = self.pending_attempt.clone();
            self.state = State::Failed(CalibrationFailure::SaveFailed);
        }
        let end = if succeeded {
            AttemptEnd::Completed
        } else {
            AttemptEnd::Failed(CalibrationFailure::SaveFailed)
        };
        self.finish_pending_attempt(end);
    }

    /// The live caller supplies the clock after fitting returns, before the first
    /// write. CPU time spent fitting must not consume the save-retry budget.
    pub fn fitted_at(&mut self, at: Duration) {
        if let State::Saving(save) = &mut self.state
            && save.writes == 0
            && save.written_at.is_none()
            && at >= save.started_at
        {
            save.started_at = at;
        }
    }

    /// Performs at most one due synchronous write and records its actual return time.
    /// Unknown destinations fail without invoking the writer.
    pub fn poll_save(
        &mut self,
        now: Duration,
        destination_known: bool,
        mut write: impl FnMut(&CalibrationRecord) -> SaveWriteResult,
    ) -> Option<SaveWriteResult> {
        self.advance_saved(now);
        let State::Saving(save) = &self.state else {
            return None;
        };
        let mut save = **save;
        if save.written_at.is_some() {
            return None;
        }
        if now < save.started_at {
            return None;
        }
        let deadline = save.started_at.saturating_add(SAVE_RETRY_DEADLINE);
        if !destination_known || now > deadline {
            self.save_failed(save);
            return None;
        }
        if save
            .last_write_started_at
            .is_some_and(|started| now < started.saturating_add(SAVE_RETRY_INTERVAL))
        {
            return None;
        }
        save.last_write_started_at = Some(now);
        save.writes = save.writes.saturating_add(1);
        let mut result = write(&save.record);
        result.finished_at = result.finished_at.max(now);
        self.update_save_retries(save);
        match result.result {
            Ok(()) => {
                self.pending_calibration_comparison = save.comparison;
                self.pending_history_attempt = self.scale_history.as_ref().and_then(|_| {
                    self.pending_attempt
                        .as_ref()
                        .map(|attempt| attempt.trace.started_at_unix_ms)
                });
                #[cfg(any(windows, test))]
                {
                    self.pending_history_previous = self.record;
                }
                save.written_at = Some(result.finished_at);
                self.record = Some(save.record);
                self.last_judged_space_change = None;
                self.last_calibration_completed_at = Some(result.finished_at);
                self.provisional = None;
                self.needs_recalibration = self.fingerprint.is_some_and(|current| {
                    save.record.fingerprint.compare(&current) == SpaceChange::Changed
                });
                self.state = State::Saving(Box::new(save));
                self.advance_saved(result.finished_at);
            }
            Err(_) => {
                if now
                    .saturating_add(SAVE_RETRY_INTERVAL)
                    .max(result.finished_at)
                    > deadline
                {
                    self.save_failed(save);
                } else {
                    self.state = State::Saving(Box::new(save));
                }
            }
        }
        Some(result)
    }

    fn update_save_retries(&mut self, save: SaveSession) {
        if let Some(attempt) = &mut self.pending_attempt
            && let Some(diagnostics) = &mut attempt.trace.diagnostics
        {
            diagnostics.save_retries = save
                .previous_writes
                .saturating_add(save.writes)
                .saturating_sub(1);
        }
    }

    fn save_failed(&mut self, save: SaveSession) {
        self.provisional = None;
        self.update_save_retries(save);
        self.retained_save = Some(save);
        self.retained_attempt = self.pending_attempt.clone();
        self.state = State::Failed(CalibrationFailure::SaveFailed);
        self.finish_pending_attempt(AttemptEnd::Failed(CalibrationFailure::SaveFailed));
    }

    fn advance_saved(&mut self, now: Duration) {
        self.observe_clock(now);
        self.advance_after(now);
        let State::Saving(save) = &self.state else {
            return;
        };
        let save = **save;
        let Some(written) = save.written_at else {
            return;
        };
        let ready = !self.overlay_visible
            || save.shown_at.map_or_else(
                || now.saturating_sub(written) >= SAVING_ACK_TIMEOUT,
                |shown| now.saturating_sub(shown) >= SAVING_MIN_VISIBLE,
            );
        if ready {
            self.state = State::Completed;
            self.completed_seen = self.overlay_visible;
            self.retained_save = None;
            self.retained_attempt = None;
            self.begin_after(save, now.max(written));
        }
    }

    /// Accepts the first successful Saving-image acknowledgement for this save.
    pub fn saving_shown(&mut self, at: Duration) {
        if let State::Saving(save) = &mut self.state
            && save.shown_at.is_none()
            && at >= save.started_at
        {
            save.shown_at = Some(at);
        }
    }

    /// Reuses the fitted result and pair after a failed save, without recollecting.
    pub fn retry_save(&mut self, now: Duration) -> bool {
        if !matches!(self.state, State::Failed(CalibrationFailure::SaveFailed)) {
            return false;
        }
        let Some(previous) = self.retained_save.take() else {
            return false;
        };
        let mut save = SaveSession::new(previous.record, previous.pair, now);
        save.comparison = previous.comparison;
        save.previous_writes = previous.previous_writes.saturating_add(previous.writes);
        self.pending_attempt = self.retained_attempt.take();
        self.state = State::Saving(Box::new(save));
        true
    }

    pub fn set_devices(&mut self, devices: CalibrationDevices) {
        self.devices = devices;
    }

    /// Dismisses the successful result without starting a trial or ending its recording.
    pub fn acknowledge_completed(&mut self, now: Duration) -> bool {
        if !matches!(self.view().status, CalibrationStatus::Completed { .. }) {
            return false;
        }
        self.observe_clock(now);
        self.state = State::Idle;
        self.completed_seen = false;
        self.refresh_button_context(now);
        true
    }

    /// A Completed result remains until acknowledged, or visible and then hidden.
    pub fn set_overlay_visible(&mut self, visible: bool) {
        let at = self.buttons.now();
        let generation = self
            .buttons
            .generation()
            .saturating_add(u64::from(visible != self.overlay_visible));
        self.set_overlay_visible_at(visible, at, generation);
    }

    pub fn set_overlay_visible_at(&mut self, visible: bool, at: Duration, generation: u64) {
        self.buttons.visibility(visible, at, generation);
        let was_visible = std::mem::replace(&mut self.overlay_visible, visible);
        if matches!(self.state, State::Completed) {
            self.completed_seen |= visible;
            if was_visible && !visible && self.completed_seen {
                self.state = State::Idle;
            }
        } else if !visible {
            // A successful write need not wait for an image nobody can see.
            self.advance_saved(at);
        }
        self.refresh_button_context(at);
    }

    fn finish_pending_attempt(&mut self, end: AttemptEnd) {
        if let Some(mut attempt) = self.pending_attempt.take() {
            attempt.trace.end = end;
            self.finished_attempts.push(attempt);
        }
    }

    fn begin_after(&mut self, save: SaveSession, now: Duration) {
        let now = now.max(self.last_observed_at);
        let pair = save.pair.filter(|pair| pair.controller.is_some());
        let anonymous = self
            .pending_attempt
            .as_ref()
            .and_then(|attempt| attempt.trace.diagnostics.as_ref())
            .and_then(|diagnostics| diagnostics.pair);
        let (Some(pair), Some(anonymous), Some(origin)) =
            (pair, anonymous, self.attempt_started_at)
        else {
            self.finish_pending_attempt(AttemptEnd::Completed);
            return;
        };
        if let Some(mut attempt) = self.pending_attempt.take() {
            attempt.trace.end = AttemptEnd::Completed;
            attempt.trace.after = Some(AfterTrace {
                tracker: anonymous.tracker,
                controller: anonymous.controller,
                end: AfterEnd::Elapsed,
                events: Vec::new(),
            });
            self.after = Some(AfterCollection {
                attempt,
                pair,
                fingerprint: save.record.fingerprint,
                origin,
                completed_at: now,
                deadline: now.saturating_add(AFTER_DURATION),
            });
        }
    }

    /// Completed attempts are delivered once, including cancelled attempts.
    pub fn take_attempts(&mut self) -> Vec<CalibrationAttempt> {
        std::mem::take(&mut self.finished_attempts)
    }

    /// Attaches the worker snapshot after collection ends, before saving or reporting.
    pub fn attach_steamvr_diagnostics(&mut self, diagnostics: PoseDiagnostics) {
        if let State::Collecting(attempt) = &mut self.state {
            attempt.steamvr = Some(diagnostics);
            return;
        }
        let attempt = self
            .pending_attempt
            .as_mut()
            .or_else(|| self.after.as_mut().map(|after| &mut after.attempt))
            .or_else(|| self.finished_attempts.last_mut());
        if let Some(attempt) = attempt {
            attempt.trace.steamvr = Some(diagnostics);
        }
    }

    fn fail_attempt(&mut self, now: Duration, failure: CalibrationFailure) {
        self.provisional = None;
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
        self.provisional = None;
        if let State::Collecting(attempt) = std::mem::replace(&mut self.state, state) {
            self.finished_attempts
                .push(attempt.finish(now, &self.config, end));
        }
        self.refresh_button_context(now);
    }

    pub fn view(&self) -> CalibrationView {
        let pair = match &self.state {
            State::Collecting(attempt) => attempt
                .collector
                .pair()
                .map(|pair| CalibrationPair {
                    tracker: pair.tracker,
                    controller: Some(pair.controller),
                })
                .or_else(|| {
                    attempt.button_start.map(|start| CalibrationPair {
                        tracker: start.tracker,
                        controller: None,
                    })
                }),
            State::Saving(save) => save.pair,
            State::Failed(CalibrationFailure::SaveFailed) => {
                self.retained_save.and_then(|save| save.pair)
            }
            _ => None,
        };
        let status = match (&self.state, self.record) {
            (State::Collecting(attempt), _) => CalibrationStatus::Collecting {
                progress: attempt.progress.progress,
                counting: attempt.progress.counting,
                counted_ms: attempt.progress.counted_ms,
                hint: attempt.hint,
                remaining_s: remaining_seconds(attempt.deadline, attempt.last_tick),
                pair,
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
            devices: self.devices,
            start: matches!(
                status,
                CalibrationStatus::Needed
                    | CalibrationStatus::NeedsRecalibration
                    | CalibrationStatus::Failed(_)
            )
            .then_some(if self.buttons.available(status) {
                CalibrationStart::ByButton
            } else {
                CalibrationStart::LaserOnly
            }),
            pair,
        }
    }
}

fn fit_failure(error: FitError) -> CalibrationFailure {
    match error {
        FitError::GripSlipped => CalibrationFailure::GripSlipped,
        FitError::ScaleOutOfRange => CalibrationFailure::ScaleOutOfRange,
        FitError::AxisMismatch | FitError::Unsolved => CalibrationFailure::AxisMismatch,
        FitError::AxisConflict => CalibrationFailure::AxisConflict,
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
    replay_attempt_observed(trace, config, |_, _, _| {})
}

/// Adds replay-only motion analysis from the same selected and counted collector samples.
pub fn replay_attempt_with_motion(
    trace: &AttemptTrace,
    config: CalibrationFlowConfig,
) -> Option<(CalibrationAttempt, Option<MotionDiagnostics>)> {
    let mut motion = None;
    let attempt = replay_attempt_observed(trace, config, |collector, config, diagnostics| {
        // Replace even with None: an earlier retry must not supply stale diagnostics.
        motion = collector.motion_diagnostics(config, diagnostics);
    })?;
    Some((attempt, motion))
}

fn replay_attempt_observed(
    trace: &AttemptTrace,
    config: CalibrationFlowConfig,
    mut observe: impl FnMut(&FigureEightCollector, &FigureEightConfig, &FigureEightDiagnostics),
) -> Option<CalibrationAttempt> {
    let recorded_config = config == trace.config;
    const REPLAY_ORIGIN: Pose = Pose {
        position: Vec3::ZERO,
        rotation: Quat::IDENTITY,
    };
    let mut flow = CalibrationFlow::new(config, AxisMap::IDENTITY, None);
    flow.set_origin_change_policy(OriginChangePolicy::Notify);
    flow.set_fingerprint(SpaceFingerprint::new(1, REPLAY_ORIGIN, None));
    flow.start_attempt(Duration::ZERO, trace.started_at_unix_ms, trace.button_start);
    for event in &trace.events {
        match *event {
            AttemptEvent::Tracker { device, sample }
            | AttemptEvent::TrackerMotion { device, sample, .. } => {
                flow.add_tracker(device, sample)
            }
            AttemptEvent::SteamvrTracker { .. }
            | AttemptEvent::ControllerDisplay { .. }
            | AttemptEvent::SteamvrTrackerDisplay { .. } => {}
            AttemptEvent::Controller { device, sample } => {
                flow.add_controller(device, sample);
            }
            AttemptEvent::Tick { at } => {
                if flow
                    .tick_observed(at, trace.started_at_unix_ms / 1_000, &mut observe)
                    .is_some()
                {
                    finish_replay_save(&mut flow, trace);
                }
            }
        }
        if !flow.is_collecting() {
            break;
        }
    }
    // A legacy single-call trace can be compared with Staged even though its
    // recording ends at the original fitting tick. Only this hypothetical
    // comparison supplies the missing next poll; native two-stage traces keep
    // their recorded tick times and cancellation boundaries exactly.
    let legacy_pending = matches!(&flow.state, State::Collecting(attempt)
        if attempt.pending_fit.is_some())
        && trace
            .diagnostics
            .as_ref()
            .is_none_or(|d| d.stage1_applied_at.is_none())
        && !matches!(
            trace.end,
            AttemptEnd::Cancelled
                | AttemptEnd::Failed(
                    CalibrationFailure::SpaceUnavailable | CalibrationFailure::SpaceChanged
                )
        );
    if legacy_pending {
        let next = flow
            .last_observed_at
            .max(trace.elapsed)
            .saturating_add(Duration::from_millis(35));
        if flow
            .tick_observed(next, trace.started_at_unix_ms / 1_000, &mut observe)
            .is_some()
        {
            finish_replay_save(&mut flow, trace);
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
    attempt.trace.dashboard.clone_from(&trace.dashboard);
    attempt.trace.after.clone_from(&trace.after);
    if let (Some(recorded), Some(replayed)) = (&trace.diagnostics, &mut attempt.trace.diagnostics) {
        // Disk writes are external events; pose replay cannot reproduce their count.
        replayed.save_retries = recorded.save_retries;
        if recorded_config
            && let (Some(recorded), Some(replayed)) = (&recorded.fit, &mut replayed.fit)
        {
            // The previous calibration is not in a trace. Retain its recorded
            // map comparison as provenance, without recomputing it or changing
            // the observer's numerical inputs. Overrides describe another fit.
            replayed.scale_history_map_check = recorded.scale_history_map_check;
        }
    }
    Some(attempt)
}

fn finish_replay_save(flow: &mut CalibrationFlow, trace: &AttemptTrace) {
    match trace.end {
        AttemptEnd::Cancelled => flow.shutdown_at(trace.elapsed),
        AttemptEnd::Failed(CalibrationFailure::SpaceUnavailable) => {
            flow.set_fingerprint_at(None, trace.elapsed);
        }
        AttemptEnd::Failed(CalibrationFailure::SpaceChanged) => {
            flow.set_fingerprint_at(
                SpaceFingerprint::new(
                    2,
                    Pose {
                        position: Vec3::ZERO,
                        rotation: Quat::IDENTITY,
                    },
                    None,
                ),
                trace.elapsed,
            );
        }
        _ => flow.finish_save(trace.end != AttemptEnd::Failed(CalibrationFailure::SaveFailed)),
    }
}

fn valid_after_pose(pose: Pose) -> bool {
    [pose.position.x, pose.position.y, pose.position.z]
        .into_iter()
        .all(f64::is_finite)
        && pose.rotation.normalized().is_some()
}

#[cfg(test)]
mod tests {
    use openut_space::calib::ScaleMode;
    use openut_space::{Pose, Quat, Vec3};

    use super::*;

    #[test]
    fn active_calibration_presence_includes_a_provisional_identity_fit() {
        let mut flow =
            CalibrationFlow::new(CalibrationFlowConfig::default(), AxisMap::IDENTITY, None);
        assert!(!flow.has_active_calibration());
        flow.provisional = Some((AxisMap::IDENTITY, Calibration::IDENTITY));
        assert_eq!(flow.active(), (AxisMap::IDENTITY, Calibration::IDENTITY));
        assert!(!flow.view().has_calibration);
        assert!(flow.has_active_calibration());
        flow.provisional = None;
        assert!(!flow.has_active_calibration());
    }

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
    fn calibration_activity_ends_on_cancel_or_terminal_save_result() {
        let (_, candidate) = saving_fixture();
        for saved in [None, Some(candidate)] {
            let mut flow =
                CalibrationFlow::new(CalibrationFlowConfig::default(), AxisMap::IDENTITY, saved);
            flow.set_fingerprint(Some(candidate.fingerprint));
            assert!(!flow.is_calibrating());
            assert_eq!(flow.usable_in_current_space(), saved.is_some());

            assert!(flow.start(Duration::ZERO));
            assert!(flow.is_calibrating());
            assert!(flow.is_collecting());
            flow.cancel();
            assert!(!flow.is_calibrating());
            assert_eq!(flow.usable_in_current_space(), saved.is_some());

            assert!(flow.start(Duration::from_secs(1)));
            assert!(flow.is_calibrating());
            flow.state = State::Saving(Box::new(SaveSession::new(
                candidate,
                None,
                Duration::from_secs(1),
            )));
            assert!(flow.is_calibrating());
            assert!(!flow.is_collecting());
            flow.finish_save(false);
            assert!(!flow.is_calibrating());
            assert_eq!(
                flow.view().status,
                CalibrationStatus::Failed(CalibrationFailure::SaveFailed)
            );
            assert_eq!(flow.usable_in_current_space(), saved.is_some());

            assert!(flow.retry_save(Duration::from_secs(2)));
            assert!(flow.is_calibrating());
            flow.finish_save(true);
            assert!(!flow.is_calibrating());
            assert!(flow.usable_in_current_space());
            assert!(matches!(
                flow.view().status,
                CalibrationStatus::Completed { .. }
            ));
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
                            controller: Some(2)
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
    fn axis_conflict_fails_on_the_first_fit_without_saving_and_allows_a_clean_retry() {
        let mut flow = timing_flow();
        let previous = CalibrationRecord {
            axis_map: "+z+y-x".parse().unwrap(),
            calibration: Calibration::new(0.2, Vec3::new(3.0, 2.0, 1.0), 0.99),
            position_rms_m: 0.01,
            sample_count: 45,
            offset_ms: -20,
            created_at_unix_s: 10,
            fingerprint: fingerprint(1),
        };
        flow.record = Some(previous);
        let mut first_fit = None;
        for elapsed_ms in (0..=3_000).step_by(5) {
            varying_speed_samples(&mut flow, 0, elapsed_ms);
            let now = Duration::from_millis(elapsed_ms);
            assert!(
                flow.tick_with_fitter(now, 99, |_, _| {
                    assert!(first_fit.replace(now).is_none());
                    (
                        Err(FitError::AxisConflict),
                        FigureEightDiagnostics::default(),
                    )
                })
                .is_none()
            );
            if first_fit.is_some() {
                assert_eq!(
                    flow.view().status,
                    CalibrationStatus::Failed(CalibrationFailure::AxisConflict)
                );
                assert_eq!(flow.record, Some(previous));
                assert_eq!(flow.active(), (previous.axis_map, previous.calibration));
                assert!(!flow.is_collecting());
                assert!(flow.pending_attempt.is_none());
                assert!(flow.retained_save.is_none());
                assert!(
                    flow.tick_with_fitter(now + Duration::from_secs(10), 100, |_, _| panic!(
                        "terminal failure must not fit again"
                    ))
                    .is_none()
                );
                let attempts = flow.take_attempts();
                assert_eq!(attempts.len(), 1);
                assert_eq!(
                    attempts[0].trace.end,
                    AttemptEnd::Failed(CalibrationFailure::AxisConflict)
                );
                let diagnostics = attempts[0].trace.diagnostics.as_ref().unwrap();
                assert_eq!(diagnostics.fit_started_at, Some(now));
                assert_eq!(diagnostics.fit_error, Some(FitError::AxisConflict));
                assert!(flow.take_attempts().is_empty());
                assert!(flow.start_at(now + Duration::from_secs(11), 123));
                let State::Collecting(retry) = &flow.state else {
                    panic!("retry started")
                };
                assert_eq!(retry.fit_started_at, None);
                assert_eq!(retry.last_fit_error, None);
                assert_eq!(retry.progress.progress, 0);
                assert_eq!(flow.active(), (previous.axis_map, previous.calibration));
                return;
            }
            assert!(matches!(
                flow.view().status,
                CalibrationStatus::Collecting { .. }
            ));
        }
        panic!("the test stream never reached the first fit");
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
    fn space_change_diagnostics_replay_connection_and_runtime_observations_once() {
        let (_, saved) = saving_fixture();
        let mut moved = saved.fingerprint;
        moved.standing_origin.position.x += 0.125;
        let mut flow = CalibrationFlow::new(
            CalibrationFlowConfig::default(),
            AxisMap::IDENTITY,
            Some(saved),
        );
        flow.set_origin_change_policy(OriginChangePolicy::Notify);
        let active = flow.active();
        let mut lines = Vec::new();
        // Include both observations in a live poll, disconnect/reconnect, and
        // recovery to the saved space before another change.
        for (seconds, observed, expected_changed) in [
            (1, None, false),
            (2, Some(moved), true),
            (2, Some(moved), true),
            (3, None, true),
            (4, Some(moved), true),
            (5, Some(saved.fingerprint), false),
            (6, Some(moved), true),
            (7, Some(moved), true),
        ] {
            flow.set_fingerprint_at(observed, Duration::from_secs(seconds));
            assert_eq!(flow.view().needs_recalibration, expected_changed);
            assert_eq!(flow.active(), active);
            if let Some(diagnostic) = flow.take_space_change() {
                assert_eq!(diagnostic.calibration_age, None);
                lines.push(diagnostic.to_string());
            }
            assert!(flow.take_space_change().is_none());
        }
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], lines[1]);
        assert_eq!(
            lines[0],
            "SteamVR space changed: universe_same=true origin_translation_m=0.125 origin_rotation_deg=0.000 origin_yaw_deg=0.000 play_area_changed=false calibration_age_s=before_startup trigger=connection origin_horizontal_m=0.125 origin_vertical_m=0.000 origin_tilt_deg=0.000 action=notify"
        );

        let mut flow =
            CalibrationFlow::new(CalibrationFlowConfig::default(), AxisMap::IDENTITY, None);
        flow.set_fingerprint_at(Some(moved), Duration::from_secs(1));
        assert!(!flow.view().needs_recalibration);
        assert!(flow.take_space_change().is_none());
    }

    #[test]
    fn diagnostic_age_uses_the_last_successful_write_in_live_and_replay_paths() {
        let (mut flow, candidate) = saving_fixture();
        assert!(
            flow.poll_save(Duration::ZERO, true, |_| write_result(20, true))
                .unwrap()
                .result
                .is_ok()
        );
        let mut moved = candidate.fingerprint;
        moved.standing_origin.position.x += 0.125;
        flow.set_fingerprint_at(Some(moved), Duration::from_millis(39_020));
        let diagnostic = flow.take_space_change().unwrap();
        assert_eq!(diagnostic.calibration_age, Some(Duration::from_secs(39)));
        assert_eq!(
            diagnostic.to_string(),
            "SteamVR space changed: universe_same=true origin_translation_m=0.125 origin_rotation_deg=0.000 origin_yaw_deg=0.000 play_area_changed=false calibration_age_s=39.000 trigger=connection origin_horizontal_m=0.125 origin_vertical_m=0.000 origin_tilt_deg=0.000 action=notify"
        );

        // A later unsuccessful save must not reset the age of the active record.
        flow.set_fingerprint_at(Some(candidate.fingerprint), Duration::from_secs(40));
        flow.state = State::Saving(Box::new(SaveSession::new(
            candidate,
            None,
            Duration::from_secs(40),
        )));
        flow.finish_save(false);
        flow.set_fingerprint_at(Some(moved), Duration::from_millis(42_020));
        assert_eq!(
            flow.take_space_change().unwrap().calibration_age,
            Some(Duration::from_secs(42))
        );

        let (mut replay, candidate) = saving_fixture();
        replay.set_fingerprint_at(Some(candidate.fingerprint), Duration::from_secs(8));
        replay.finish_save(true);
        replay.set_fingerprint_at(Some(moved), Duration::from_secs(47));
        assert_eq!(
            replay.take_space_change().unwrap().calibration_age,
            Some(Duration::from_secs(39))
        );
    }

    #[test]
    fn play_area_only_changes_remain_same_and_diagnostics_do_not_expose_pose_or_ids() {
        let (_, mut saved) = saving_fixture();
        saved.fingerprint = SpaceFingerprint::new(
            9_876_543_210,
            Pose {
                position: Vec3::new(1234.5678, 2345.6789, 3456.789),
                rotation: Quat::yaw(0.7654321),
            },
            Some([2.5, 3.0]),
        )
        .unwrap();
        let mut current = saved.fingerprint;
        current.play_area_m = Some([4.0, 3.0]);
        let mut flow = CalibrationFlow::new(
            CalibrationFlowConfig::default(),
            AxisMap::IDENTITY,
            Some(saved),
        );
        flow.set_fingerprint_at(Some(current), Duration::from_secs(1));
        assert!(!flow.view().needs_recalibration);
        assert!(flow.take_space_change().is_none());
        current.standing_origin.position.x += 0.125;
        flow.set_fingerprint_at(Some(current), Duration::from_secs(2));
        let diagnostic = flow.take_space_change().unwrap();
        assert!(diagnostic.difference.play_area_changed);
        let line = diagnostic.to_string();
        let debug = format!("{diagnostic:?}");
        for secret in [
            "9876543210".to_owned(),
            saved.fingerprint.universe_hash.to_string(),
            "1234.5678".to_owned(),
            "2345.6789".to_owned(),
            "3456.789".to_owned(),
            "standing_origin".to_owned(),
            "universe_hash".to_owned(),
            "Quat".to_owned(),
        ] {
            assert!(
                !line.contains(&secret),
                "unexpected private field in log output"
            );
            assert!(
                !debug.contains(&secret),
                "unexpected private field in debug output"
            );
        }
        let mut known = crate::report::KnownValues::default();
        known.add(crate::report::SecretKind::Universe, "9876543210");
        known.add(
            crate::report::SecretKind::Universe,
            saved.fingerprint.universe_hash.to_string(),
        );
        let mut redactor = crate::report::Redactor::new(known);
        assert!(redactor.check(&line));
        assert_eq!(redactor.redact(&line), Some(line));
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
            flow.state = State::Saving(Box::new(SaveSession::new(candidate, None, Duration::ZERO)));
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

            assert!(!flow.start(Duration::from_secs(1)));
            assert!(flow.retry_save(Duration::from_secs(1)));
            assert_eq!(flow.view().status, CalibrationStatus::Saving);
            assert!(!flow.is_collecting());
            assert_eq!(flow.active(), active);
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

    fn saving_fixture() -> (CalibrationFlow, CalibrationRecord) {
        let candidate = CalibrationRecord {
            axis_map: "+x+z-y".parse().unwrap(),
            calibration: Calibration::new(0.5, Vec3::new(1.0, 2.0, 3.0), 1.03),
            position_rms_m: 0.01,
            sample_count: 45,
            offset_ms: -20,
            created_at_unix_s: 2,
            fingerprint: fingerprint(1),
        };
        let mut flow = CalibrationFlow::new(
            CalibrationFlowConfig::default(),
            AxisMap::IDENTITY,
            Some(CalibrationRecord {
                calibration: Calibration::IDENTITY,
                ..candidate
            }),
        );
        flow.set_fingerprint(Some(candidate.fingerprint));
        flow.set_overlay_visible(true);
        flow.state = State::Saving(Box::new(SaveSession::new(
            candidate,
            Some(CalibrationPair {
                tracker: 1,
                controller: Some(5),
            }),
            Duration::ZERO,
        )));
        flow.pending_attempt = Some(CalibrationAttempt {
            trace: AttemptTrace {
                started_at_unix_ms: 0,
                button_start: None,
                config: CalibrationFlowConfig::default(),
                elapsed: Duration::ZERO,
                events: vec![],
                end: AttemptEnd::Completed,
                diagnostics: Some(AttemptDiagnostics::default()),
                steamvr: None,
                dashboard: None,
                after: None,
            },
        });
        (flow, candidate)
    }

    fn write_result(ms: u64, succeeds: bool) -> SaveWriteResult {
        SaveWriteResult {
            finished_at: Duration::from_millis(ms),
            result: if succeeds {
                Ok(())
            } else {
                Err(std::io::ErrorKind::PermissionDenied)
            },
        }
    }

    #[test]
    fn acknowledging_completion_does_not_affect_other_screens_or_repeat_the_save() {
        let (mut flow, candidate) = saving_fixture();
        let saving = flow.view();
        let previous = flow.active();
        assert!(!flow.acknowledge_completed(Duration::from_millis(1)));
        assert_eq!(flow.view(), saving);
        assert_eq!(flow.active(), previous);

        flow.finish_save(false);
        let failed = flow.view();
        assert!(!flow.acknowledge_completed(Duration::from_millis(2)));
        assert_eq!(flow.view(), failed);
        assert_eq!(flow.active(), previous);
        assert!(flow.retry_save(Duration::from_millis(3)));
        flow.finish_save(true);
        assert_eq!(flow.active(), (candidate.axis_map, candidate.calibration));
        let attempts = flow.take_attempts();
        assert_eq!(attempts.len(), 2);

        flow.set_fingerprint_at(Some(fingerprint(2)), Duration::from_millis(4));
        assert!(!flow.acknowledge_completed(Duration::from_millis(4)));
        assert_eq!(flow.view().status, CalibrationStatus::NeedsRecalibration);
        flow.set_fingerprint_at(Some(fingerprint(1)), Duration::from_millis(4));
        assert!(flow.acknowledge_completed(Duration::from_millis(4)));
        assert_eq!(flow.view().status, CalibrationStatus::Calibrated);
        assert!(!flow.acknowledge_completed(Duration::from_millis(5)));
        assert!(!flow.retry_save(Duration::from_millis(6)));
        assert_eq!(flow.active(), (candidate.axis_map, candidate.calibration));
        assert!(flow.take_attempts().is_empty());

        assert!(flow.start(Duration::from_millis(7)));
        let collecting = flow.view();
        assert!(!flow.acknowledge_completed(Duration::from_millis(8)));
        assert_eq!(flow.view(), collecting);
        flow.cancel_at(Duration::from_millis(9));
        assert_eq!(flow.view().status, CalibrationStatus::Calibrated);
        flow.take_attempts();
        flow.set_fingerprint_at(Some(fingerprint(2)), Duration::from_millis(10));
        assert!(!flow.acknowledge_completed(Duration::from_millis(11)));
        assert_eq!(flow.view().status, CalibrationStatus::NeedsRecalibration);
        assert_eq!(flow.active(), (candidate.axis_map, candidate.calibration));
        assert!(flow.take_attempts().is_empty());

        let mut needed =
            CalibrationFlow::new(CalibrationFlowConfig::default(), AxisMap::IDENTITY, None);
        assert!(!needed.acknowledge_completed(Duration::ZERO));
        assert_eq!(needed.view().status, CalibrationStatus::Needed);
        needed.state = State::Failed(CalibrationFailure::NoMotion);
        let failed = needed.view();
        assert!(!needed.acknowledge_completed(Duration::from_millis(1)));
        assert_eq!(needed.view(), failed);
        assert!(needed.take_attempts().is_empty());
    }

    #[test]
    fn a_slow_fit_does_not_consume_the_first_write_or_its_retry_budget() {
        let (mut flow, _) = saving_fixture();
        flow.fitted_at(Duration::from_secs(3));
        let mut calls = 0;
        let first = flow.poll_save(Duration::from_secs(3), true, |_| {
            calls += 1;
            write_result(3010, false)
        });
        assert!(first.is_some());
        assert_eq!(
            calls, 1,
            "a fit longer than two seconds still starts its first write"
        );
        assert_eq!(flow.view().status, CalibrationStatus::Saving);
        flow.poll_save(Duration::from_secs(5), true, |_| {
            calls += 1;
            write_result(5010, false)
        });
        assert_eq!(
            calls, 2,
            "the inclusive retry deadline is two seconds after fitting returns"
        );
        assert_eq!(
            flow.view().status,
            CalibrationStatus::Failed(CalibrationFailure::SaveFailed)
        );
        assert!(flow.retry_save(Duration::from_secs(8)));
        assert!(
            flow.poll_save(Duration::from_secs(8), true, |_| write_result(8010, true))
                .is_some()
        );
    }

    #[test]
    fn saving_uses_the_acknowledged_image_clock_and_activates_the_transform_at_write_return() {
        for (written_ms, shown_ms, before_ms, completed_ms) in [
            (10, 50, 540, 550),
            (420, 450, 940, 950),
            (10, 800, 1290, 1300),
        ] {
            let (mut flow, record) = saving_fixture();
            assert_ne!(flow.active().1, record.calibration);
            assert_eq!(
                flow.poll_save(Duration::ZERO, true, |_| write_result(written_ms, true)),
                Some(write_result(written_ms, true))
            );
            assert_eq!(flow.active(), (record.axis_map, record.calibration));
            assert_eq!(flow.view().status, CalibrationStatus::Saving);
            flow.saving_shown(Duration::from_millis(shown_ms));
            flow.saving_shown(Duration::from_millis(shown_ms + 200));
            flow.tick(Duration::from_millis(before_ms), 0);
            assert_eq!(flow.view().status, CalibrationStatus::Saving);
            flow.tick(Duration::from_millis(completed_ms), 0);
            assert!(matches!(
                flow.view().status,
                CalibrationStatus::Completed { .. }
            ));
            assert_eq!(flow.take_attempts().len(), 1);
        }
    }

    #[test]
    fn missing_image_ack_times_out_from_successful_write_and_hidden_completion_is_shown_once() {
        let (mut flow, _) = saving_fixture();
        flow.poll_save(Duration::ZERO, true, |_| write_result(10, true));
        flow.tick(Duration::from_millis(1000), 0);
        assert_eq!(flow.view().status, CalibrationStatus::Saving);
        flow.tick(Duration::from_millis(1010), 0);
        assert!(matches!(
            flow.view().status,
            CalibrationStatus::Completed { .. }
        ));
        flow.set_overlay_visible(false);
        assert_eq!(flow.view().status, CalibrationStatus::Calibrated);

        let (mut flow, _) = saving_fixture();
        flow.set_overlay_visible(false);
        flow.poll_save(Duration::ZERO, true, |_| write_result(10, true));
        assert!(matches!(
            flow.view().status,
            CalibrationStatus::Completed { .. }
        ));
        flow.set_overlay_visible(false);
        assert!(matches!(
            flow.view().status,
            CalibrationStatus::Completed { .. }
        ));
        flow.set_overlay_visible(true);
        assert!(matches!(
            flow.view().status,
            CalibrationStatus::Completed { .. }
        ));
        flow.set_overlay_visible(false);
        assert_eq!(flow.view().status, CalibrationStatus::Calibrated);

        let (mut flow, _) = saving_fixture();
        flow.poll_save(Duration::ZERO, true, |_| write_result(10, true));
        flow.set_overlay_visible(false);
        assert!(matches!(
            flow.view().status,
            CalibrationStatus::Completed { .. }
        ));
    }

    #[test]
    fn retries_start_at_half_second_boundaries_and_never_after_the_two_second_deadline() {
        for last_tick in [2000, 2030] {
            let (mut flow, _) = saving_fixture();
            let active = flow.active();
            let mut writes = Vec::new();
            for at_ms in [0, 499, 500, 999, 1000, 1499, 1500, 1999, last_tick] {
                flow.poll_save(Duration::from_millis(at_ms), true, |_| {
                    writes.push(at_ms);
                    write_result(at_ms, false)
                });
            }
            assert_eq!(
                writes,
                if last_tick == 2000 {
                    vec![0, 500, 1000, 1500, 2000]
                } else {
                    vec![0, 500, 1000, 1500]
                }
            );
            assert_eq!(
                flow.view().status,
                CalibrationStatus::Failed(CalibrationFailure::SaveFailed)
            );
            assert_eq!(flow.active(), active);
            let attempt = flow.take_attempts().pop().unwrap();
            assert_eq!(
                attempt.trace.diagnostics.unwrap().save_retries as usize,
                writes.len() - 1
            );
        }
    }

    #[test]
    fn slow_last_writes_finish_after_the_deadline_without_starting_another_write() {
        for succeeds in [false, true] {
            let (mut flow, record) = saving_fixture();
            flow.saving_shown(Duration::from_millis(50));
            for ms in [0, 500, 1000, 1500] {
                flow.poll_save(Duration::from_millis(ms), true, |_| write_result(ms, false));
            }
            flow.poll_save(Duration::from_secs(2), true, |_| {
                write_result(2200, succeeds)
            });
            assert!(if succeeds {
                flow.active() == (record.axis_map, record.calibration)
                    && matches!(flow.view().status, CalibrationStatus::Completed { .. })
            } else {
                flow.view().status == CalibrationStatus::Failed(CalibrationFailure::SaveFailed)
            });
            assert!(
                flow.poll_save(Duration::from_millis(2300), true, |_| panic!(
                    "no sixth write"
                ))
                .is_none()
            );
        }
        let (mut flow, _) = saving_fixture();
        let mut starts = Vec::new();
        for ms in [0, 701, 1402] {
            flow.poll_save(Duration::from_millis(ms), true, |_| {
                starts.push(ms);
                write_result(ms + 700, false)
            });
        }
        assert_eq!(starts, [0, 701, 1402]);
        assert_eq!(
            flow.view().status,
            CalibrationStatus::Failed(CalibrationFailure::SaveFailed)
        );
        assert!(
            flow.poll_save(Duration::from_millis(2102), true, |_| panic!(
                "deadline passed"
            ))
            .is_none()
        );
    }

    #[test]
    fn unknown_destination_fails_without_io_and_manual_retry_keeps_result_pair_and_retries() {
        let (mut flow, record) = saving_fixture();
        let pair = flow.view().pair;
        flow.poll_save(Duration::ZERO, false, |_| panic!("unknown destination"));
        assert_eq!(
            flow.view().status,
            CalibrationStatus::Failed(CalibrationFailure::SaveFailed)
        );
        assert_eq!(flow.view().pair, pair);
        assert!(!flow.start(Duration::from_secs(4)));
        let first = flow.take_attempts().pop().unwrap();
        assert_eq!(first.trace.diagnostics.unwrap().save_retries, 0);
        assert!(flow.retry_save(Duration::from_secs(4)));
        assert_eq!(flow.view().pair, pair);
        assert!(!flow.add_controller(99, raw_sample(4001, Quat::IDENTITY)));
        flow.add_tracker(55, raw_sample(4001, Quat::IDENTITY));
        flow.cancel_at(Duration::from_millis(4001));
        assert_eq!(flow.view().status, CalibrationStatus::Saving);
        flow.saving_shown(Duration::from_millis(4050));
        flow.poll_save(Duration::from_secs(4), true, |saved| {
            assert_eq!(*saved, record);
            write_result(4010, true)
        });
        flow.tick(Duration::from_millis(4550), 0);
        assert!(matches!(
            flow.view().status,
            CalibrationStatus::Completed { .. }
        ));
        assert_eq!(flow.active(), (record.axis_map, record.calibration));
        assert_eq!(flow.take_attempts().len(), 1);
    }

    #[test]
    fn failed_save_is_discarded_on_space_change_or_disconnection() {
        for after in [None, Some(fingerprint(2))] {
            let (mut flow, _) = saving_fixture();
            flow.poll_save(Duration::ZERO, false, |_| unreachable!());
            flow.set_fingerprint_at(after, Duration::from_secs(1));
            assert_eq!(flow.view().pair, None);
            assert!(!flow.retry_save(Duration::from_secs(2)));
            assert_eq!(
                flow.view().status,
                if after.is_none() {
                    CalibrationStatus::Calibrated
                } else {
                    CalibrationStatus::NeedsRecalibration
                }
            );

            let (mut flow, _) = saving_fixture();
            flow.record = None;
            flow.poll_save(Duration::ZERO, false, |_| unreachable!());
            flow.set_fingerprint_at(after, Duration::from_secs(1));
            assert_eq!(flow.view().status, CalibrationStatus::Needed);
        }
    }

    #[test]
    fn start_policy_is_laser_only_for_startable_states_and_absent_while_busy_or_calibrated() {
        let (mut flow, _) = saving_fixture();
        let devices = CalibrationDevices::default();
        flow.set_devices(devices);
        for (state, expected) in [
            (State::Idle, false),
            (
                State::Saving(Box::new(SaveSession::new(
                    flow.record.unwrap(),
                    None,
                    Duration::ZERO,
                ))),
                false,
            ),
            (State::Completed, false),
            (State::Failed(CalibrationFailure::NoMotion), true),
        ] {
            flow.state = state;
            assert_eq!(
                flow.view().start,
                expected.then_some(CalibrationStart::LaserOnly)
            );
            assert_eq!(flow.view().devices, devices);
        }
        flow.state = State::Idle;
        flow.record = None;
        assert_eq!(flow.view().start, Some(CalibrationStart::LaserOnly));
        assert!(flow.start(Duration::ZERO));
        assert_eq!(flow.view().start, None);
        assert_eq!(flow.view().devices, devices);
    }

    #[test]
    fn small_hint_waits_for_the_latest_pair_window_until_any_sample_is_counted() {
        let mut flow = timing_flow();
        flow.config.fit.count.min_turn_rad = 100.0;
        let mut selected = None;
        let mut checked_boundary = false;
        for ms in (0..=6000).step_by(10) {
            let mut sample = raw_sample(ms, Quat::IDENTITY);
            let seconds = ms as f64 / 1000.0;
            sample.pose.position.x = seconds * seconds * 0.4;
            flow.add_tracker(1, sample);
            flow.add_controller(2, sample);
            flow.tick(sample.at, 0);
            let State::Collecting(attempt) = &flow.state else {
                panic!("still collecting");
            };
            if let Some(at) = attempt.pair_selected_at {
                let first = *selected.get_or_insert(at);
                let age = sample.at.saturating_sub(first);
                if age == Duration::from_millis(1990) {
                    assert_eq!(attempt.hint, None);
                }
                if age == Duration::from_secs(2) {
                    assert_eq!(attempt.hint, Some(CalibrationHint::Small));
                    checked_boundary = true;
                    break;
                }
            }
        }
        assert!(checked_boundary);
        let State::Collecting(attempt) = &mut flow.state else {
            unreachable!()
        };
        let now = attempt.last_tick;
        // A replacement pair restarts exactly the same C4-sized grace period.
        attempt.pair_selected_at = Some(now);
        assert_eq!(attempt.hint(now, &flow.config), None);
        attempt.pair_selected_at = Some(now.saturating_sub(flow.config.fit.count.turn_window));
        assert_eq!(
            attempt.hint(now, &flow.config),
            Some(CalibrationHint::Small)
        );
        attempt.pair_selected_at = Some(now);
        attempt.progress.last_counted = Some(now.saturating_sub(flow.config.hint_delay));
        assert_eq!(
            attempt.hint(now, &flow.config),
            Some(CalibrationHint::Small)
        );
    }

    #[test]
    fn a_third_successful_write_finishes_after_the_ack_window_and_counts_two_retries() {
        let (mut flow, record) = saving_fixture();
        flow.saving_shown(Duration::from_millis(50));
        let pair = flow.view().pair;
        for ms in [0, 500] {
            flow.poll_save(Duration::from_millis(ms), true, |_| write_result(ms, false));
        }
        flow.poll_save(Duration::from_millis(1000), true, |candidate| {
            assert_eq!(*candidate, record);
            write_result(1000, true)
        });
        assert!(matches!(
            flow.view().status,
            CalibrationStatus::Completed { .. }
        ));
        let trace = flow.take_attempts().pop().unwrap().trace;
        assert_eq!(trace.diagnostics.unwrap().save_retries, 2);
        assert_eq!(
            pair,
            Some(CalibrationPair {
                tracker: 1,
                controller: Some(5)
            })
        );
    }

    #[test]
    fn shutdown_records_an_unwritten_save_once_and_keeps_a_successful_transform() {
        let (mut flow, _) = saving_fixture();
        let active = flow.active();
        flow.poll_save(Duration::ZERO, true, |_| write_result(10, false));
        flow.cancel_at(Duration::from_millis(250));
        assert_eq!(
            flow.view().status,
            CalibrationStatus::Saving,
            "the UI cancel remains ignored"
        );
        flow.shutdown_at(Duration::from_millis(250));
        assert_eq!(flow.active(), active);
        assert_eq!(flow.view().status, CalibrationStatus::Calibrated);
        assert!(!flow.retry_save(Duration::from_secs(1)));
        let attempts = flow.take_attempts();
        assert_eq!(attempts.len(), 1);
        assert_eq!(attempts[0].trace.end, AttemptEnd::Cancelled);
        flow.shutdown_at(Duration::from_secs(1));
        assert!(flow.take_attempts().is_empty());

        let (mut flow, record) = saving_fixture();
        flow.poll_save(Duration::ZERO, true, |_| write_result(10, true));
        assert_eq!(flow.view().status, CalibrationStatus::Saving);
        flow.shutdown_at(Duration::from_millis(20));
        assert_eq!(flow.active(), (record.axis_map, record.calibration));
        assert_eq!(flow.view().status, CalibrationStatus::Calibrated);
        let attempts = flow.take_attempts();
        assert_eq!(attempts.len(), 1);
        assert_eq!(attempts[0].trace.end, AttemptEnd::Completed);
    }

    #[test]
    fn shutdown_discards_a_retained_failed_save_without_duplicating_its_trace() {
        let (mut flow, _) = saving_fixture();
        flow.poll_save(Duration::ZERO, false, |_| unreachable!());
        assert_eq!(
            flow.view().status,
            CalibrationStatus::Failed(CalibrationFailure::SaveFailed)
        );
        flow.shutdown_at(Duration::from_secs(1));
        assert!(!flow.retry_save(Duration::from_secs(2)));
        let attempts = flow.take_attempts();
        assert_eq!(attempts.len(), 1);
        assert_eq!(
            attempts[0].trace.end,
            AttemptEnd::Failed(CalibrationFailure::SaveFailed)
        );

        let mut flow = timing_flow();
        flow.shutdown_at(Duration::from_millis(250));
        assert_eq!(flow.view().status, CalibrationStatus::Needed);
        let attempts = flow.take_attempts();
        assert_eq!(attempts.len(), 1);
        assert_eq!(attempts[0].trace.end, AttemptEnd::Cancelled);
    }

    #[test]
    fn suppressed_small_is_not_replaced_by_another_controllers_apart_hint() {
        let mut flow = timing_flow();
        flow.config.fit.count.min_turn_rad = 100.0;
        flow.config.fit.pair.switch_after = Duration::from_secs(60);
        for ms in (0..=3000).step_by(10) {
            let seconds = ms as f64 / 1000.0;
            let mut paired = raw_sample(ms, Quat::IDENTITY);
            paired.pose.position.x = seconds * seconds * 0.4;
            flow.add_tracker(1, paired);
            flow.add_controller(2, paired);
            let mut apart = paired;
            apart.pose.position.x = (seconds * 5.0).sin() * 0.25;
            apart.pose.position.y = (seconds * 7.0).cos() * 0.25;
            flow.add_controller(20, apart);
            flow.tick(paired.at, 0);
        }
        let State::Collecting(attempt) = &mut flow.state else {
            unreachable!()
        };
        assert_eq!(attempt.collector.pair().unwrap().controller, 2);
        let now = attempt.last_tick;
        let since = now.saturating_sub(flow.config.hint_delay);
        let apart_motion = attempt
            .collector
            .observations()
            .iter()
            .filter(|sample| {
                sample.controller == 20
                    && sample.at >= since
                    && sample.conditions.c2
                    && !sample.matching_tracker
            })
            .map(|sample| sample.interval.min(sample.at - since))
            .sum::<Duration>();
        assert!(apart_motion >= flow.config.hint_min_motion);
        assert!(attempt.progress.last_counted.is_none());
        attempt.pair_selected_at = Some(now);
        assert_eq!(
            attempt.hint(now, &flow.config),
            None,
            "a matched pair in grace must not show another controller's Apart"
        );
        attempt.pair_selected_at = Some(now.saturating_sub(flow.config.fit.count.turn_window));
        assert_eq!(
            attempt.hint(now, &flow.config),
            Some(CalibrationHint::Small)
        );
    }

    fn history_saving_fixture(enabled: bool) -> CalibrationFlow {
        use openut_space::calib::{ScaleEstimator, ScaleHistoryEntry};
        let mut flow = timing_flow();
        flow.cancel_at(Duration::ZERO);
        flow.take_attempts();
        let history = ScaleHistory {
            entries: [1.02, 1.04]
                .into_iter()
                .map(|scale| ScaleHistoryEntry {
                    completed_at: "2026-12-15T00:00:00.000Z".into(),
                    attempt: "attempt-synthetic.json".into(),
                    scale,
                    se: 0.04,
                    deviation: 0,
                })
                .collect(),
            ..Default::default()
        };
        flow.set_scale_history(history, enabled);
        assert!(flow.start_at(Duration::ZERO, 1_797_300_000_000));
        assert_eq!(flow.config.fit.scale_prior_center, 1.0);
        for ms in (0..=3_000).step_by(5) {
            varying_speed_samples(&mut flow, 0, ms);
        }
        flow.tick_with_fitter(Duration::from_secs(3), 1_797_300_003, |_, config| {
            assert_eq!(config.scale_prior_center, 1.0);
            (
                Ok(FigureEightFit {
                    scale_mode: ScaleMode::Shrunk,
                    ..fake_success()
                }),
                FigureEightDiagnostics {
                    scale_method: Some(ScaleMethod::Staged),
                    scale_mode: Some(ScaleMode::Shrunk),
                    scale_estimator_used: Some(ScaleEstimator::Accel),
                    accel_scale: Some(1.08),
                    scale_se_used: Some(0.04),
                    ..Default::default()
                },
            )
        })
        .unwrap();
        flow
    }

    #[test]
    fn history_commit_precedes_after_recording_and_next_attempt_uses_updated_snapshot() {
        use openut_space::calib::ScalePriorSource;
        let mut flow = history_saving_fixture(true);
        assert_eq!(flow.scale_history().unwrap().entries.len(), 2);
        assert!(flow.pending_history_attempt().is_none());
        let frozen = flow.config.fit.clone();
        flow.set_scale_history(ScaleHistory::default(), false);
        assert_eq!(flow.config.fit, frozen);
        assert_eq!(flow.scale_history().unwrap().entries.len(), 2);
        flow.poll_save(Duration::from_millis(3_001), true, |_| {
            write_result(3_002, true)
        });
        assert!(flow.after_window().is_some());
        assert_eq!(flow.pending_history_attempt(), Some(1_797_300_000_000));
        let update = flow
            .commit_scale_history(
                "2026-12-15T00:00:03.002Z".into(),
                "attempt-synthetic.json".into(),
            )
            .unwrap();
        assert!(update.added);
        assert_eq!(
            flow.scale_history().unwrap().entries.last().unwrap().scale,
            1.08
        );
        let fit = flow
            .after
            .as_ref()
            .unwrap()
            .attempt
            .trace
            .diagnostics
            .as_ref()
            .unwrap()
            .fit
            .as_ref()
            .unwrap();
        assert_eq!(fit.scale_prior_source, Some(ScalePriorSource::TooFew));
        assert_eq!(fit.scale_history_count, Some(2));
        assert_eq!(fit.scale_history_update, Some(update));
        assert!(
            flow.commit_scale_history("2026-12-15T00:00:03.002Z".into(), "duplicate.json".into())
                .is_none()
        );
        assert!(flow.start_at(Duration::from_secs(4), 1_797_300_004_000));
        let expected = flow.scale_history().unwrap().raw_prior().unwrap();
        assert_eq!(flow.config.fit.scale_prior_center, expected.0);
        assert_eq!(flow.config.fit.scale_prior_sd, expected.1);
        assert_eq!(
            flow.scale_history_prior().unwrap().source,
            ScalePriorSource::History
        );
        assert_eq!(flow.take_attempts().len(), 1);
    }

    #[test]
    fn disabled_history_still_accumulates_and_failed_save_or_cancel_does_not() {
        let mut disabled = history_saving_fixture(false);
        disabled.finish_save(true);
        assert!(
            disabled
                .commit_scale_history(
                    "2026-12-15T00:00:03.000Z".into(),
                    "attempt-synthetic.json".into()
                )
                .unwrap()
                .added
        );
        assert!(disabled.start_at(Duration::from_secs(4), 4_000));
        assert_eq!(disabled.config.fit.scale_prior_center, 1.0);
        assert_eq!(disabled.config.fit.scale_prior_sd, 0.05);
        assert_eq!(disabled.scale_history().unwrap().entries.len(), 3);
        for cancel in [false, true] {
            let mut flow = history_saving_fixture(true);
            if cancel {
                flow.cancel_at(Duration::from_secs(3));
            } else {
                flow.finish_save(false);
            }
            assert!(flow.pending_history_attempt().is_none());
            assert_eq!(flow.scale_history().unwrap().entries.len(), 2);
            for attempt in flow.take_attempts() {
                assert!(
                    attempt
                        .trace
                        .diagnostics
                        .unwrap()
                        .fit
                        .unwrap()
                        .scale_history_update
                        .is_none()
                );
            }
        }
    }

    #[test]
    fn history_write_failure_preserves_applied_calibration_and_reload_uses_only_persisted_evidence()
    {
        let mut flow = history_saving_fixture(true);
        flow.finish_save(true);
        let previous = flow.scale_history().unwrap().clone();
        let applied = flow.active();
        let directory = crate::paths::TestDirectory::new().unwrap();
        let mut storage =
            crate::calib_history::AttemptStore::new(Some(directory.0.join("attempts")));
        assert!(
            crate::calib_history::persist_completed(
                &mut flow,
                Some(&directory.0),
                &mut storage,
                "2026-12-15T00:00:03.000Z".into()
            )
            .is_err()
        );
        assert_eq!(flow.active(), applied);
        assert_eq!(flow.scale_history(), Some(&previous));
        assert!(matches!(
            flow.view().status,
            CalibrationStatus::Completed { .. }
        ));
        flow.set_scale_history(ScaleHistory::default(), true);
        assert!(flow.start_at(Duration::from_secs(4), 4_000));
        assert_eq!(flow.config.fit.scale_prior_center, 1.0);
        assert_eq!(flow.config.fit.scale_prior_sd, 0.05);
    }
}
