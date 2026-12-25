//! Origin policies and private-data-free completion diagnostics.

use std::io::ErrorKind;

use openut_space::origin_change::{CalibrationComparison, OriginDelta, compare_calibrations};

use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OriginChangeAction {
    Notify,
    Kept,
    Followed,
    FollowSaveFailed(ErrorKind),
}

impl fmt::Display for OriginChangeAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Notify => f.write_str("notify"),
            Self::Kept => f.write_str("keep"),
            Self::Followed => f.write_str("follow"),
            Self::FollowSaveFailed(kind) => write!(f, "follow_save_failed:{kind:?}"),
        }
    }
}

/// What one judged read did to the trial that was active when it arrived.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum TrialOutcome {
    NoTrial,
    /// The read matches the space in which the trial started.
    Continued,
    /// The read invalidated the trial.
    Ended,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CalibrationComparisonDiagnostic {
    Compared {
        previous_age_s: u64,
        comparison: CalibrationComparison,
        policy: OriginChangePolicy,
        space_change: Option<(SpaceChangeCause, OriginChangeAction)>,
    },
    Skipped(&'static str),
}

impl CalibrationComparisonDiagnostic {
    pub(super) fn between(
        previous: Option<CalibrationRecord>,
        current: CalibrationRecord,
        hand_mean: Option<Vec3>,
        policy: OriginChangePolicy,
        space_change: Option<(SpaceChangeCause, OriginChangeAction)>,
    ) -> Self {
        let Some(previous) = previous else {
            return Self::Skipped("no_previous");
        };
        if previous.axis_map != current.axis_map {
            return Self::Skipped("axis_map_changed");
        }
        let Some(hand_mean) = hand_mean else {
            return Self::Skipped("no_figure_eight_samples");
        };
        let Some(comparison) = compare_calibrations(
            previous.calibration,
            current.calibration,
            &previous.fingerprint,
            &current.fingerprint,
            hand_mean,
        ) else {
            return Self::Skipped("invalid_input");
        };
        Self::Compared {
            previous_age_s: current
                .created_at_unix_s
                .saturating_sub(previous.created_at_unix_s),
            comparison,
            policy,
            space_change,
        }
    }
}

impl fmt::Display for CalibrationComparisonDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("前のキャリブレーションとの照合: ")?;
        let (previous_age_s, comparison, policy, space_change) = match self {
            Self::Skipped(reason) => return write!(f, "skipped={reason}"),
            Self::Compared {
                previous_age_s,
                comparison,
                policy,
                space_change,
            } => (previous_age_s, comparison, policy, space_change),
        };
        let yaw = comparison
            .origin
            .yaw_deg
            .map_or_else(|| "unavailable".to_owned(), |angle| format!("{angle:.3}"));
        let followed_yaw = comparison
            .follow_yaw_deg
            .map_or_else(|| "unavailable".to_owned(), |angle| format!("{angle:.3}"));
        write!(
            f,
            "universe_same={} previous_age_s={} origin_horizontal_m={:.3} origin_vertical_m={:.3} origin_yaw_deg={} origin_tilt_deg={:.3} prediction_separation_hand_mm={:.3} prediction_separation_below_hand_mm={:.3} keep_hand_mm={:.3} keep_below_hand_mm={:.3} keep_yaw_deg={:.3} follow_hand_mm={:.3} follow_below_hand_mm={:.3} follow_yaw_deg={} inverse_reading_hand_mm={:.3} inverse_reading_below_hand_mm={:.3}",
            comparison.origin.universe_same,
            previous_age_s,
            comparison.origin.horizontal_m,
            comparison.origin.vertical_m,
            yaw,
            comparison.origin.tilt_deg,
            comparison.prediction_separation.hand_m * 1_000.0,
            comparison.prediction_separation.below_hand_m * 1_000.0,
            comparison.keep.hand_m * 1_000.0,
            comparison.keep.below_hand_m * 1_000.0,
            comparison.keep_yaw_deg,
            comparison.follow.hand_m * 1_000.0,
            comparison.follow.below_hand_m * 1_000.0,
            followed_yaw,
            comparison.inverse_reading.hand_m * 1_000.0,
            comparison.inverse_reading.below_hand_m * 1_000.0,
        )?;
        write!(
            f,
            " conclusion={} policy={} space_change=",
            comparison.conclusion(),
            policy.name(),
        )?;
        match space_change {
            Some((cause, action)) => write!(f, "{cause}:{action}"),
            None => f.write_str("none"),
        }
    }
}

/// One observed fingerprint reduced to public diagnostic magnitudes and labels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpaceObservationDiagnostic {
    pub cause: SpaceChangeCause,
    pub since_connection: Duration,
    pub saved: bool,
    pub difference: Option<SpaceDifference>,
    pub play_area: Option<&'static str>,
    pub origin_identity: Option<bool>,
    pub judged: &'static str,
}

impl fmt::Display for SpaceObservationDiagnostic {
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
            "SteamVR space observed: trigger={} since_connection_s={:.3} saved={}",
            self.cause,
            self.since_connection.as_secs_f64(),
            if self.saved { "yes" } else { "no" },
        )?;
        if self.saved {
            write!(
                f,
                " universe_same={} origin_translation_m={} origin_rotation_deg={} origin_yaw_deg={} play_area={}",
                self.difference.map_or_else(
                    || "unavailable".to_owned(),
                    |difference| difference.universe_same.to_string()
                ),
                Number(
                    self.difference
                        .and_then(|difference| difference.translation_m)
                ),
                Number(
                    self.difference
                        .and_then(|difference| difference.rotation_deg)
                ),
                Number(self.difference.and_then(|difference| difference.yaw_deg)),
                self.play_area.unwrap_or("unavailable"),
            )?;
        }
        write!(
            f,
            " origin_identity={} judged={}",
            self.origin_identity
                .map_or_else(|| "unavailable".to_owned(), |identity| identity.to_string()),
            self.judged,
        )
    }
}

impl CalibrationFlow {
    pub fn set_origin_change_policy(&mut self, policy: OriginChangePolicy) {
        self.origin_change_policy = policy;
        self.handled_origin = None;
        self.pending_origin_follow = None;
    }

    /// Live connection state gates judgments without hiding raw trial evidence.
    pub fn set_space_connection_state(&mut self, settled: bool) {
        if self.space_connection_settled && !settled {
            self.last_space_observation = None;
            self.pending_origin_follow = None;
            self.pending_space_change = None;
        }
        self.space_connection_settled = settled;
    }

    /// Applies one live read and emits at most one private-data-free diagnostic.
    pub fn observe_space_fingerprint_at(
        &mut self,
        fingerprint: Option<SpaceFingerprint>,
        cause: SpaceChangeCause,
        since_connection: Duration,
        settled: bool,
        now: Duration,
    ) -> Option<SpaceObservationDiagnostic> {
        self.set_space_connection_state(settled);
        let observation = (fingerprint, cause);
        let duplicate = self.last_space_observation == Some(observation);
        let difference = self
            .record
            .zip(fingerprint)
            .map(|(record, current)| record.fingerprint.difference(&current));
        let judged = if !settled || fingerprint.is_none() {
            "held"
        } else if self
            .record
            .zip(fingerprint)
            .is_some_and(|(record, current)| {
                record.fingerprint.compare(&current) == SpaceChange::Changed
            })
        {
            "changed"
        } else {
            "same"
        };
        let diagnostic = SpaceObservationDiagnostic {
            cause,
            since_connection,
            saved: self.record.is_some(),
            difference,
            play_area: self.record.zip(fingerprint).map(|(record, current)| {
                match (record.fingerprint.play_area_m, current.play_area_m) {
                    (_, None) => "unavailable",
                    (saved, current) if saved == current => "same",
                    _ => "changed",
                }
            }),
            origin_identity: fingerprint.map(|current| current.origin_is_identity()),
            judged,
        };
        self.set_fingerprint_with_cause_at(fingerprint, cause, now);
        self.last_space_observation = Some(observation);
        (!duplicate).then_some(diagnostic)
    }

    pub fn set_fingerprint_with_cause_at(
        &mut self,
        fingerprint: Option<SpaceFingerprint>,
        cause: SpaceChangeCause,
        now: Duration,
    ) {
        self.space_change_cause = cause;
        self.observe_fingerprint_at(fingerprint, now, self.space_connection_settled);
    }

    pub(super) fn handle_origin_change(
        &mut self,
        fingerprint: Option<SpaceFingerprint>,
        trial: TrialOutcome,
        previous_diagnostic: Option<SpaceChangeDiagnostic>,
        now: Duration,
    ) {
        let Some((record, current)) = self.record.zip(fingerprint) else {
            self.handled_origin = None;
            return;
        };
        if record.fingerprint.compare(&current) == SpaceChange::Same {
            self.handled_origin = None;
            return;
        }
        let previous_action = self.last_judged_space_change.map(|(_, action)| action);
        self.last_judged_space_change = Some((self.space_change_cause, OriginChangeAction::Notify));
        // Policies must never keep a trial or a retained save alive across a
        // changed space. The common observation path has already invalidated it.
        let use_policy = match self.origin_change_policy {
            OriginChangePolicy::Notify => false,
            // Only an origin that really moved during the trial needs a notice.
            // A surviving trial shows no movement, and the settled read replaces
            // evidence taken before SteamVR finished loading the room.
            OriginChangePolicy::Keep => {
                trial != TrialOutcome::Ended
                    || self.space_change_cause == SpaceChangeCause::ConnectionSettled
            }
            // A corrected transform must not be written over a trial's result.
            OriginChangePolicy::Follow => trial == TrialOutcome::NoTrial,
        };
        if !use_policy {
            return;
        }
        if record.fingerprint.universe_hash != current.universe_hash {
            return;
        }
        if self
            .handled_origin
            .is_some_and(|handled| handled.compare(&current) == SpaceChange::Same)
        {
            self.pending_space_change = previous_diagnostic;
            if self.origin_change_policy == OriginChangePolicy::Keep {
                self.needs_recalibration = false;
                self.last_judged_space_change =
                    Some((self.space_change_cause, OriginChangeAction::Kept));
            } else if let Some(action) = previous_action {
                self.last_judged_space_change = Some((self.space_change_cause, action));
            }
            return;
        }
        let diagnostic = SpaceChangeDiagnostic {
            difference: record.fingerprint.difference(&current),
            calibration_age: self
                .last_calibration_completed_at
                .map(|completed| now.saturating_sub(completed)),
            cause: self.space_change_cause,
            action: OriginChangeAction::Notify,
        };
        match self.origin_change_policy {
            OriginChangePolicy::Keep => {
                self.handled_origin = Some(current);
                self.needs_recalibration = false;
                self.last_judged_space_change =
                    Some((self.space_change_cause, OriginChangeAction::Kept));
                self.pending_space_change = Some(SpaceChangeDiagnostic {
                    action: OriginChangeAction::Kept,
                    ..diagnostic
                });
            }
            OriginChangePolicy::Follow => {
                if let Some(calibration) = OriginDelta::between(&record.fingerprint, &current)
                    .and_then(|delta| delta.follow(record.calibration))
                {
                    self.pending_origin_follow = Some(CalibrationRecord {
                        calibration,
                        fingerprint: current,
                        ..record
                    });
                    self.pending_space_change = Some(diagnostic);
                }
            }
            OriginChangePolicy::Notify => {}
        }
    }

    /// Commits T' and F_new together only after the injected atomic writer succeeds.
    /// A failed write falls back to notify and is not retried on every poll.
    pub fn poll_origin_follow(
        &mut self,
        mut write: impl FnMut(&CalibrationRecord) -> SaveWriteResult,
    ) -> Option<SaveWriteResult> {
        let candidate = self.pending_origin_follow.take()?;
        if matches!(self.state, State::Collecting(_) | State::Saving(_))
            || self.fingerprint.is_none_or(|current| {
                candidate.fingerprint.compare(&current) == SpaceChange::Changed
            })
        {
            return None;
        }
        let mut result = write(&candidate);
        result.finished_at = result.finished_at.max(self.last_observed_at);
        self.handled_origin = Some(candidate.fingerprint);
        let action = match result.result {
            Ok(()) => {
                self.record = Some(candidate);
                self.needs_recalibration = self.fingerprint.is_some_and(|current| {
                    candidate.fingerprint.compare(&current) == SpaceChange::Changed
                });
                OriginChangeAction::Followed
            }
            Err(kind) => {
                self.needs_recalibration = true;
                OriginChangeAction::FollowSaveFailed(kind)
            }
        };
        self.last_judged_space_change = Some((self.space_change_cause, action));
        if let Some(diagnostic) = &mut self.pending_space_change {
            diagnostic.action = action;
        }
        self.refresh_button_context(result.finished_at);
        Some(result)
    }

    pub fn take_calibration_comparison(&mut self) -> Option<CalibrationComparisonDiagnostic> {
        self.pending_calibration_comparison.take()
    }
}

#[cfg(test)]
mod tests {
    use openut_space::calib::ScaleMode;
    use openut_space::origin_change::ComparisonConclusion;

    use super::*;

    fn record() -> CalibrationRecord {
        CalibrationRecord {
            axis_map: AxisMap::IDENTITY,
            calibration: Calibration::new(0.3, Vec3::new(0.4, -0.1, 0.2), 1.07),
            position_rms_m: 0.01,
            sample_count: 45,
            offset_ms: 0,
            created_at_unix_s: 100,
            fingerprint: SpaceFingerprint::new(
                11,
                Pose {
                    position: Vec3::ZERO,
                    rotation: Quat::IDENTITY,
                },
                None,
            )
            .unwrap(),
        }
    }

    fn moved(saved: CalibrationRecord) -> SpaceFingerprint {
        SpaceFingerprint::new(
            11,
            Pose {
                position: Vec3::new(0.12, -0.01, 0.08),
                rotation: Quat::yaw(0.2),
            },
            None,
        )
        .unwrap_or(saved.fingerprint)
    }

    fn flow(policy: OriginChangePolicy, saved: CalibrationRecord) -> CalibrationFlow {
        let mut flow = CalibrationFlow::new(
            CalibrationFlowConfig::default(),
            AxisMap::IDENTITY,
            Some(saved),
        );
        flow.set_origin_change_policy(policy);
        flow.set_fingerprint_at(Some(saved.fingerprint), Duration::ZERO);
        flow
    }

    fn write_result(at: Duration, result: Result<(), ErrorKind>) -> SaveWriteResult {
        SaveWriteResult {
            finished_at: at,
            result,
        }
    }

    #[test]
    fn origin_policy_notify_matches_legacy_and_all_policies_notify_universe_changes() {
        let saved = record();
        assert_eq!(OriginChangePolicy::default(), OriginChangePolicy::Keep);
        let mut explicit = flow(OriginChangePolicy::Notify, saved);
        let mut default = CalibrationFlow::new(
            CalibrationFlowConfig::default(),
            AxisMap::IDENTITY,
            Some(saved),
        );
        default.set_origin_change_policy(OriginChangePolicy::Notify);
        for (seconds, observed) in [
            (0, Some(saved.fingerprint)),
            (1, Some(moved(saved))),
            (2, None),
            (3, Some(moved(saved))),
            (4, Some(saved.fingerprint)),
        ] {
            explicit.set_fingerprint_at(observed, Duration::from_secs(seconds));
            default.set_fingerprint_at(observed, Duration::from_secs(seconds));
            assert_eq!(explicit.view(), default.view());
            assert_eq!(explicit.active(), default.active());
            assert_eq!(explicit.take_space_change(), default.take_space_change());
        }
        for policy in [
            OriginChangePolicy::Notify,
            OriginChangePolicy::Keep,
            OriginChangePolicy::Follow,
        ] {
            let mut flow = flow(policy, saved);
            let mut current = moved(saved);
            current.universe_hash = current.universe_hash.wrapping_add(1);
            flow.set_fingerprint_at(Some(current), Duration::from_secs(1));
            assert!(flow.view().needs_recalibration);
            assert_eq!(flow.active(), (saved.axis_map, saved.calibration));
            assert!(
                flow.poll_origin_follow(|_| panic!("universe changes cannot be followed"))
                    .is_none()
            );
        }
    }

    #[test]
    fn origin_policy_keep_preserves_the_original_pair_and_logs_each_distinct_change_once() {
        let saved = record();
        let mut flow = flow(OriginChangePolicy::Keep, saved);
        let mut current = moved(saved);
        // keep applies to case A without imposing follow's tilt condition.
        current.standing_origin.rotation = Quat::new(0.9, 0.3, 0.0, 0.0).normalized().unwrap();
        for seconds in 1..=100 {
            flow.set_fingerprint_with_cause_at(
                Some(current),
                SpaceChangeCause::StandingZeroPoseReset,
                Duration::from_secs(seconds),
            );
            assert!(!flow.view().needs_recalibration);
            assert_eq!(flow.record, Some(saved));
            assert_eq!(
                flow.take_space_change().map(|diagnostic| diagnostic.action),
                (seconds == 1).then_some(OriginChangeAction::Kept)
            );
        }
        current.standing_origin.position.x += 0.1;
        flow.set_fingerprint_at(Some(current), Duration::from_secs(101));
        assert_eq!(
            flow.take_space_change().unwrap().action,
            OriginChangeAction::Kept
        );
        assert!(
            flow.poll_origin_follow(|_| panic!("keep must not write calibration"))
                .is_none()
        );
    }

    #[test]
    fn origin_policy_follow_commits_transform_and_fingerprint_only_after_a_successful_write() {
        let saved = record();
        let current = moved(saved);
        let mut flow = flow(OriginChangePolicy::Follow, saved);
        flow.set_fingerprint_with_cause_at(
            Some(current),
            SpaceChangeCause::ChaperoneUniverseHasChanged,
            Duration::from_secs(1),
        );
        assert_eq!(flow.record, Some(saved));
        assert!(flow.view().needs_recalibration);
        let mut written = None;
        let result = flow
            .poll_origin_follow(|candidate| {
                written = Some(*candidate);
                write_result(Duration::from_secs(1), Ok(()))
            })
            .unwrap();
        assert!(result.result.is_ok());
        let written = written.unwrap();
        assert_eq!(written.fingerprint, current);
        assert_eq!(
            written.calibration,
            OriginDelta::between(&saved.fingerprint, &current)
                .unwrap()
                .follow(saved.calibration)
                .unwrap()
        );
        assert_eq!(written.created_at_unix_s, saved.created_at_unix_s);
        assert_eq!(flow.record, Some(written));
        assert!(!flow.view().needs_recalibration);
        let diagnostic = flow.take_space_change().unwrap();
        assert_eq!(diagnostic.action, OriginChangeAction::Followed);
        assert_eq!(
            diagnostic.cause,
            SpaceChangeCause::ChaperoneUniverseHasChanged
        );
        assert!(
            flow.poll_origin_follow(|_| panic!("a committed change must not be saved twice"))
                .is_none()
        );
        flow.set_fingerprint_at(Some(current), Duration::from_secs(2));
        assert!(flow.take_space_change().is_none());
        assert!(
            flow.poll_origin_follow(|_| panic!("an unchanged origin must not be saved"))
                .is_none()
        );
    }

    #[test]
    fn origin_follow_round_trips_the_corrected_pair_through_the_existing_atomic_file()
    -> std::io::Result<()> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);
        struct Directory(std::path::PathBuf);
        impl Drop for Directory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let directory = Directory(std::env::temp_dir().join(format!(
            "openut-origin-follow-{}-{}",
            std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        )));
        std::fs::create_dir(&directory.0)?;
        let path = directory.0.join("calibration.json");
        let saved = record();
        crate::calib_file::write(&path, &saved)?;
        let current = moved(saved);
        let mut flow = flow(OriginChangePolicy::Follow, saved);
        flow.set_fingerprint_at(Some(current), Duration::from_secs(1));
        assert_eq!(
            crate::calib_file::read(&path)?.unwrap().created_at_unix_s,
            saved.created_at_unix_s
        );
        let result = flow
            .poll_origin_follow(|candidate| {
                write_result(
                    Duration::from_secs(1),
                    crate::calib_file::write(&path, candidate).map_err(|error| error.kind()),
                )
            })
            .unwrap();
        assert!(result.result.is_ok());
        let loaded = crate::calib_file::read(&path)?.unwrap();
        let expected = flow.record.unwrap();
        assert!((loaded.calibration.yaw_rad - expected.calibration.yaw_rad).abs() < 1e-12);
        assert!((loaded.calibration.translation - expected.calibration.translation).norm() < 1e-12);
        assert_eq!(loaded.calibration.scale, expected.calibration.scale);
        assert_eq!(loaded.fingerprint.compare(&current), SpaceChange::Same);
        assert!(
            (loaded.fingerprint.standing_origin.position - current.standing_origin.position).norm()
                < 1e-12
        );
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path)?).map_err(std::io::Error::other)?;
        assert_eq!(json["version"], 1);
        assert!(json.get("origin_change").is_none());
        Ok(())
    }

    #[test]
    fn origin_policy_follow_save_failure_keeps_the_old_pair_and_falls_back_to_notify_once() {
        let saved = record();
        let current = moved(saved);
        let mut flow = flow(OriginChangePolicy::Follow, saved);
        flow.set_fingerprint_at(Some(current), Duration::from_secs(1));
        assert!(
            flow.poll_origin_follow(|_| write_result(
                Duration::from_secs(1),
                Err(ErrorKind::PermissionDenied)
            ))
            .unwrap()
            .result
            .is_err()
        );
        assert_eq!(flow.record, Some(saved));
        assert_eq!(flow.active(), (saved.axis_map, saved.calibration));
        assert!(flow.view().needs_recalibration);
        assert_eq!(
            flow.take_space_change().unwrap().action,
            OriginChangeAction::FollowSaveFailed(ErrorKind::PermissionDenied)
        );
        for seconds in 2..=101 {
            flow.set_fingerprint_at(Some(current), Duration::from_secs(seconds));
            assert!(flow.view().needs_recalibration);
            assert!(flow.take_space_change().is_none());
            assert!(
                flow.poll_origin_follow(|_| panic!("failed follow must not retry each poll"))
                    .is_none()
            );
        }
        let mut next = current;
        next.standing_origin.position.x += 0.1;
        flow.set_fingerprint_at(Some(next), Duration::from_secs(102));
        assert!(
            flow.poll_origin_follow(|_| write_result(
                Duration::from_secs(102),
                Err(ErrorKind::PermissionDenied)
            ))
            .is_some()
        );
        assert_eq!(
            flow.take_space_change().unwrap().action,
            OriginChangeAction::FollowSaveFailed(ErrorKind::PermissionDenied)
        );
        assert!(
            flow.poll_origin_follow(|_| panic!(
                "the new observation must still be handled only once"
            ))
            .is_none()
        );
    }

    #[test]
    fn origin_policies_leave_trial_invalidation_and_follow_tilt_fallback_in_place() {
        let saved = record();
        for policy in [OriginChangePolicy::Keep, OriginChangePolicy::Follow] {
            let mut flow = flow(policy, saved);
            assert!(flow.start(Duration::ZERO));
            flow.set_fingerprint_at(Some(moved(saved)), Duration::from_secs(1));
            assert_eq!(
                flow.view().status,
                CalibrationStatus::Failed(CalibrationFailure::SpaceChanged)
            );
            assert!(
                flow.poll_origin_follow(|_| panic!("trial changes must not be followed"))
                    .is_none()
            );
            assert_eq!(flow.active(), (saved.axis_map, saved.calibration));
        }
        let mut flow = flow(OriginChangePolicy::Follow, saved);
        let mut current = moved(saved);
        let (sin, cos) = (0.500_001_f64.to_radians() * 0.5).sin_cos();
        current.standing_origin.rotation = Quat::new(cos, sin, 0.0, 0.0);
        flow.set_fingerprint_at(Some(current), Duration::from_secs(1));
        assert!(flow.view().needs_recalibration);
        assert!(
            flow.poll_origin_follow(|_| panic!("large tilt must not be followed"))
                .is_none()
        );
        assert_eq!(
            flow.take_space_change().unwrap().action,
            OriginChangeAction::Notify
        );
    }

    fn saving_from_samples(previous: Option<CalibrationRecord>) -> (CalibrationFlow, Duration) {
        let mut config = CalibrationFlowConfig::default();
        config.fit.max_offset_ms = 0;
        config.fit.count.min_turn_rad = 0.0;
        config.fit.count.min_turn_second_std_m = 0.0;
        config.fit.count.required_horizontal_std_m = 0.0;
        config.fit.count.required_second_std_m = 0.0;
        config.fit.count.required_duration = Duration::from_secs(1);
        let mut flow = CalibrationFlow::new(config, AxisMap::IDENTITY, previous);
        flow.set_fingerprint(Some(record().fingerprint));
        assert!(flow.start(Duration::ZERO));
        for ms in (0..=3_000).step_by(5) {
            let seconds = ms as f64 / 1_000.0;
            let now = Duration::from_millis(ms);
            let sample = TimedSample {
                at: now,
                pose: Pose {
                    position: Vec3::new(0.4 * seconds * seconds, 0.0, 0.0),
                    rotation: Quat::IDENTITY,
                },
            };
            flow.add_tracker(1, sample);
            flow.add_controller_with_hand(2, sample, Some(ControllerHand::Left));
            if flow
                .tick_with_fitter(now, 200, |_, _| {
                    (
                        Ok(FigureEightFit {
                            axis_map: AxisMap::IDENTITY,
                            calibration: Calibration::IDENTITY,
                            offset_ms: 0,
                            sample_count: 45,
                            position_rms_m: 0.0,
                            orientation_spread_rad: 0.0,
                            lever_arm_m: Vec3::ZERO,
                            lever_m: 0.0,
                            lever_se_m: 0.0,
                            axis_residual_ratio: None,
                            scale_mode: ScaleMode::FixedByConfig,
                            off_pivot_rms_m: 0.0,
                        }),
                        FigureEightDiagnostics::default(),
                    )
                })
                .is_some()
            {
                return (flow, now);
            }
        }
        panic!("synthetic trajectory must reach saving");
    }

    #[test]
    fn completion_comparison_is_frozen_before_commit_logs_once_and_survives_save_retry() {
        let mut old = record();
        old.calibration = Calibration::IDENTITY;
        old.fingerprint.standing_origin.position.x = -0.15;
        let (mut flow, now) = saving_from_samples(Some(old));
        assert!(flow.take_calibration_comparison().is_none());
        assert_eq!(flow.record, Some(old));
        flow.finish_save(false);
        assert!(flow.take_calibration_comparison().is_none());
        assert!(flow.retry_save(now));
        flow.poll_save(now, true, |_| write_result(now, Ok(())))
            .unwrap();
        let diagnostic = flow.take_calibration_comparison().unwrap();
        let CalibrationComparisonDiagnostic::Compared {
            previous_age_s,
            comparison,
            ..
        } = diagnostic
        else {
            panic!("comparison should be available")
        };
        assert_eq!(previous_age_s, 100);
        assert_eq!(comparison.conclusion(), ComparisonConclusion::Keep);
        assert!(comparison.keep.hand_m < 1e-12 && comparison.keep.below_hand_m < 1e-12);
        assert!((comparison.follow.hand_m - 0.15).abs() < 1e-12);
        let line = diagnostic.to_string();
        for field in [
            "universe_same=",
            "previous_age_s=100",
            "origin_horizontal_m=",
            "origin_vertical_m=",
            "origin_yaw_deg=",
            "origin_tilt_deg=",
            "prediction_separation_hand_mm=",
            "prediction_separation_below_hand_mm=",
            "keep_hand_mm=",
            "keep_below_hand_mm=",
            "follow_hand_mm=",
            "follow_below_hand_mm=",
            "inverse_reading_hand_mm=",
            "inverse_reading_below_hand_mm=",
            "keep_yaw_deg=",
            "follow_yaw_deg=",
            "conclusion=case_a",
            "policy=keep",
            "space_change=connection:keep",
        ] {
            assert!(line.contains(field));
        }
        assert!(flow.take_calibration_comparison().is_none());
        assert!(
            flow.poll_save(now + Duration::from_secs(1), true, |_| panic!(
                "committed fit must not be saved twice"
            ))
            .is_none()
        );
        assert!(flow.after_window().is_some());
        flow.set_origin_change_policy(OriginChangePolicy::Keep);
        let mut current = record().fingerprint;
        current.standing_origin.position.x += 0.1;
        flow.set_fingerprint_at(Some(current), now + Duration::from_secs(2));
        assert!(flow.after_window().is_none());
        assert_eq!(
            flow.take_attempts().pop().unwrap().trace.after.unwrap().end,
            AfterEnd::SpaceChanged
        );
    }

    #[test]
    fn completion_comparison_skip_reasons_and_public_diagnostics_do_not_expose_origins() {
        let saved = record();
        let (mut flow, now) = saving_from_samples(None);
        flow.poll_save(now, true, |_| write_result(now, Ok(())));
        assert_eq!(
            flow.take_calibration_comparison(),
            Some(CalibrationComparisonDiagnostic::Skipped("no_previous"))
        );
        let mut different_axis = saved;
        different_axis.axis_map = "+z+y-x".parse().unwrap();
        let (mut flow, now) = saving_from_samples(Some(different_axis));
        flow.poll_save(now, true, |_| write_result(now, Ok(())));
        assert_eq!(
            flow.take_calibration_comparison(),
            Some(CalibrationComparisonDiagnostic::Skipped("axis_map_changed"))
        );
        let mut private = saved;
        private.fingerprint.standing_origin.position = Vec3::new(1234.5678, 2345.6789, 3456.789);
        let mut current = private;
        current.fingerprint.standing_origin.position.x += 0.125;
        let diagnostic = CalibrationComparisonDiagnostic::between(
            Some(private),
            current,
            Some(Vec3::ZERO),
            OriginChangePolicy::Keep,
            None,
        );
        let public = format!("{diagnostic} {diagnostic:?}");
        for field in [
            "standing_origin",
            "universe_hash",
            "1234.5678",
            "2345.6789",
            "3456.789",
            "Quat",
        ] {
            assert!(
                !public.contains(field),
                "private field must not appear in diagnostics"
            );
        }
    }
}
