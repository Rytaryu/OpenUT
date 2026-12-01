//! Calibration collection, fitting, and presentation state without I/O.

use std::ops::RangeInclusive;
use std::time::Duration;

use openut_space::calib::{
    CalibrationConfig, CalibrationError, CalibrationStage, CollectionDiagnostics, Collector,
    FitDiagnostics, PairDiagnostic, TimedSample,
};
use openut_space::fingerprint::{SpaceChange, SpaceFingerprint};
use openut_space::{AxisMap, Calibration, Pose, Quat, Vec3};

use crate::calib_attempt::{AttemptEnd, AttemptEvent, AttemptTrace};
use crate::steamvr::client::PoseDiagnostics;

pub use openut_space::calib::RotationProgress;

const FIT_RETRY_INTERVAL: Duration = Duration::from_millis(500);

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
    Fit(CalibrationError),
    MissingControllerSamples,
    InsufficientTrackerMotion,
    InsufficientPairedMotion,
    AxisSolveFailed,
    SpaceUnavailable,
    SpaceChanged,
    SaveFailed,
}

impl CalibrationFailure {
    fn from_fit(error: CalibrationError, stage: CalibrationStage) -> Self {
        match stage {
            CalibrationStage::MissingControllerSamples => Self::MissingControllerSamples,
            CalibrationStage::InsufficientTrackerMotion => Self::InsufficientTrackerMotion,
            CalibrationStage::InsufficientPairedMotion => Self::InsufficientPairedMotion,
            CalibrationStage::AxisSolveFailed => Self::AxisSolveFailed,
            _ => Self::Fit(error),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CalibrationStatus {
    Needed,
    Calibrated,
    Collecting {
        motion: RotationProgress,
        remaining_seconds: u64,
    },
    Completed {
        position_rms_m: f64,
        sample_count: usize,
    },
    Failed(CalibrationFailure),
    ControllerPoseUnavailable,
    NeedsRecalibration,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalibrationView {
    pub status: CalibrationStatus,
    pub has_calibration: bool,
    pub needs_recalibration: bool,
}

struct Attempt {
    collector: Collector,
    fingerprint: SpaceFingerprint,
    started_at: Duration,
    started_at_unix_ms: u64,
    deadline: Duration,
    next_fit: Duration,
    last_tick: Duration,
    motion: RotationProgress,
    events: Vec<AttemptEvent>,
    last_fit: Option<FitDiagnostics>,
}

/// An attempt's private-data-free input trace and the diagnostics produced by its fit.
pub struct CalibrationAttempt {
    pub trace: AttemptTrace,
    pub collection: CollectionDiagnostics,
    pub fit: Option<FitDiagnostics>,
    pub unfit_pairs: Vec<PairDiagnostic>,
}

impl CalibrationAttempt {
    pub fn pairs(&self) -> &[PairDiagnostic] {
        self.fit
            .as_ref()
            .map_or(&self.unfit_pairs, |fit| &fit.pairs)
    }
}

impl Attempt {
    fn finish(
        self,
        now: Duration,
        config: &CalibrationConfig,
        end: AttemptEnd,
    ) -> CalibrationAttempt {
        let unfit_pairs = if self.last_fit.is_none() {
            self.collector.pair_diagnostics(now, config)
        } else {
            Vec::new()
        };
        CalibrationAttempt {
            trace: AttemptTrace {
                started_at_unix_ms: self.started_at_unix_ms,
                config: config.clone(),
                elapsed: now.saturating_sub(self.started_at),
                events: self.events,
                end,
                steamvr: None,
            },
            collection: self.collector.collection_diagnostics(now, config),
            fit: self.last_fit,
            unfit_pairs,
        }
    }
}

enum State {
    Idle,
    Collecting(Attempt),
    Saving(CalibrationRecord),
    Completed,
    Failed(CalibrationFailure),
    ControllerPoseUnavailable,
}

pub struct CalibrationFlow {
    config: CalibrationConfig,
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
        config: CalibrationConfig,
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
                },
                collection: Collector::new(now).collection_diagnostics(now, &self.config),
                fit: None,
                unfit_pairs: Vec::new(),
            });
            return false;
        };
        self.state = State::Collecting(Attempt {
            collector: Collector::new(now),
            fingerprint,
            started_at: now,
            started_at_unix_ms,
            deadline: now.saturating_add(self.config.timeout),
            next_fit: now,
            last_tick: now,
            motion: RotationProgress::None,
            events: Vec::new(),
            last_fit: None,
        });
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
        if let State::Collecting(attempt) = &self.state {
            let failure = match fingerprint {
                None => Some(CalibrationFailure::SpaceUnavailable),
                Some(current) if attempt.fingerprint.compare(&current) == SpaceChange::Changed => {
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
        if let State::Collecting(attempt) = &mut self.state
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

    /// Returns a fitted record once for the caller to save before applying it.
    pub fn tick(&mut self, now: Duration, unix_s: u64) -> Option<CalibrationRecord> {
        let State::Collecting(attempt) = &mut self.state else {
            return None;
        };
        attempt.last_tick = now;
        attempt.events.push(AttemptEvent::Tick {
            at: now.saturating_sub(attempt.started_at),
        });
        let expired = now >= attempt.deadline;
        attempt.motion = attempt.collector.rotation_progress(now, &self.config);
        let controller_ready = (expired || attempt.motion == RotationProgress::Ready)
            && attempt.collector.has_controller_samples(now, &self.config);
        if attempt.motion != RotationProgress::Ready || !controller_ready {
            if expired {
                let failure = if controller_ready {
                    CalibrationFailure::InsufficientTrackerMotion
                } else {
                    CalibrationFailure::MissingControllerSamples
                };
                self.fail_attempt(now, failure);
            }
            return None;
        }
        if !expired && now < attempt.next_fit {
            return None;
        }
        attempt.next_fit = now.saturating_add(FIT_RETRY_INTERVAL);
        let (result, diagnostics) = attempt.collector.calibrate_detailed(now, &self.config);
        let stage = diagnostics.stage;
        attempt.last_fit = Some(diagnostics);
        let fit = match result {
            Ok(fit) => fit,
            Err(CalibrationError::MoreRotation) if !expired => return None,
            Err(error) => {
                self.fail_attempt(now, CalibrationFailure::from_fit(error, stage));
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
        if let Some(mut attempt) = self.pending_attempt.take() {
            if !succeeded {
                attempt.trace.end = AttemptEnd::Failed(CalibrationFailure::SaveFailed);
            }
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
        let no_controller_pose = failure == CalibrationFailure::MissingControllerSamples
            && matches!(&self.state, State::Collecting(attempt) if !attempt.events.iter().any(
                |event| matches!(event, AttemptEvent::Controller { .. })
            ));
        let state = if no_controller_pose {
            State::ControllerPoseUnavailable
        } else {
            State::Failed(failure)
        };
        self.complete_attempt(now, AttemptEnd::Failed(failure), state);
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
                motion: attempt.motion,
                remaining_seconds: remaining_seconds(attempt.deadline, attempt.last_tick),
            },
            (State::Saving(_), _) => CalibrationStatus::Collecting {
                motion: RotationProgress::Ready,
                remaining_seconds: 0,
            },
            (State::Failed(failure), _) => CalibrationStatus::Failed(*failure),
            (State::ControllerPoseUnavailable, _) => CalibrationStatus::ControllerPoseUnavailable,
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
    config: CalibrationConfig,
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
                    flow.finish_save(
                        trace.end != AttemptEnd::Failed(CalibrationFailure::SaveFailed),
                    );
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
    use std::f64::consts::FRAC_PI_6;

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
    fn deadlines_and_progress_use_the_current_trials_clipped_tracker_stream() {
        let mut flow = CalibrationFlow::new(CalibrationConfig::default(), AxisMap::IDENTITY, None);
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

        let turn = FRAC_PI_6;
        let pitch = Quat::new(turn.cos(), turn.sin(), 0.0, 0.0);
        flow.add_tracker(1, raw_sample(1_000, Quat::IDENTITY));
        flow.add_tracker(1, raw_sample(1_200, Quat::yaw(1.0)));
        flow.add_tracker(2, raw_sample(1_000, Quat::IDENTITY));
        flow.add_tracker(2, raw_sample(1_200, pitch));
        flow.add_tracker(1, raw_sample(21_001, pitch));
        assert!(flow.tick(Duration::from_millis(20_999), 0).is_none());
        assert_eq!(
            flow.view().status,
            CalibrationStatus::Collecting {
                motion: RotationProgress::OneAxis,
                remaining_seconds: 1,
            }
        );

        flow.add_tracker(1, raw_sample(20_999, pitch));
        assert!(flow.tick(Duration::from_millis(20_999), 0).is_none());
        assert_eq!(
            flow.view().status,
            CalibrationStatus::Collecting {
                motion: RotationProgress::Ready,
                remaining_seconds: 1,
            }
        );
        assert!(flow.tick(Duration::from_secs(21), 0).is_none());
        assert_eq!(
            flow.view().status,
            CalibrationStatus::ControllerPoseUnavailable
        );
        assert_eq!(flow.active(), (AxisMap::IDENTITY, Calibration::IDENTITY));
        assert!(!flow.view().has_calibration);
    }

    #[test]
    fn samples_outside_the_trial_are_rejected_and_one_valid_sample_is_still_insufficient() {
        let mut flow = CalibrationFlow::new(CalibrationConfig::default(), AxisMap::IDENTITY, None);
        flow.set_fingerprint(Some(fingerprint(1)));
        assert!(flow.start(Duration::from_secs(1)));
        assert!(!flow.add_controller(2, raw_sample(999, Quat::IDENTITY)));
        assert!(!flow.add_controller(2, raw_sample(21_001, Quat::IDENTITY)));
        assert!(flow.add_controller(2, raw_sample(1_001, Quat::IDENTITY)));

        assert!(flow.tick(Duration::from_secs(21), 0).is_none());
        assert_eq!(
            flow.view().status,
            CalibrationStatus::Failed(CalibrationFailure::MissingControllerSamples)
        );
        let mut attempts = flow.take_attempts();
        assert_eq!(attempts.len(), 1);
        let attempt = attempts.pop().unwrap();
        assert_eq!(attempt.collection.controllers[0].sample_count, 1);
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
        let mut flow =
            CalibrationFlow::new(CalibrationConfig::default(), AxisMap::IDENTITY, Some(saved));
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
                CalibrationFlow::new(CalibrationConfig::default(), AxisMap::IDENTITY, saved);
            flow.set_fingerprint(Some(candidate.fingerprint));
            let active = flow.active();
            flow.state = State::Saving(candidate);
            assert_eq!(flow.active(), active);
            assert!(!flow.is_collecting());
            assert_eq!(
                flow.view().status,
                CalibrationStatus::Collecting {
                    motion: RotationProgress::Ready,
                    remaining_seconds: 0,
                }
            );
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
