//! Synthetic connection-settling and public diagnostic regressions.

use openut_space::origin_change::{ComparisonConclusion, OriginDelta};

use super::*;

fn fingerprint(id: u64, position: Vec3, yaw_deg: f64) -> SpaceFingerprint {
    SpaceFingerprint::new(
        id,
        Pose {
            position,
            rotation: Quat::yaw(yaw_deg.to_radians()),
        },
        Some([2.5, 3.0]),
    )
    .unwrap()
}

fn record() -> CalibrationRecord {
    CalibrationRecord {
        axis_map: AxisMap::IDENTITY,
        calibration: Calibration::new(0.3, Vec3::new(0.4, -0.1, 0.2), 1.07),
        position_rms_m: 0.01,
        sample_count: 45,
        offset_ms: 0,
        created_at_unix_s: 100,
        fingerprint: fingerprint(71, Vec3::ZERO, 0.0),
    }
}

fn new_flow(policy: OriginChangePolicy) -> CalibrationFlow {
    let saved = record();
    let mut flow = CalibrationFlow::new(
        CalibrationFlowConfig::default(),
        AxisMap::IDENTITY,
        Some(saved),
    );
    flow.set_origin_change_policy(policy);
    flow
}

fn transient() -> SpaceFingerprint {
    let mut result = fingerprint(72, Vec3::new(0.3, 0.0, 0.0), 180.0);
    result.play_area_m = None;
    result
}

fn stable() -> SpaceFingerprint {
    fingerprint(71, Vec3::new(0.1, 0.0, 0.0), 3.6)
}

fn observe(
    flow: &mut CalibrationFlow,
    fingerprint: SpaceFingerprint,
    cause: SpaceChangeCause,
    seconds: u64,
    settled: bool,
) -> String {
    flow.observe_space_fingerprint_at(
        Some(fingerprint),
        cause,
        Duration::from_secs(seconds),
        settled,
        Duration::from_secs(seconds),
    )
    .expect("distinct synthetic reads produce diagnostics")
    .to_string()
}

fn assert_held(flow: &mut CalibrationFlow, line: &str, saved: CalibrationRecord) {
    assert!(line.contains("judged=held"));
    assert!(!flow.view().needs_recalibration);
    assert!(flow.usable_in_current_space());
    assert_eq!(flow.active(), (saved.axis_map, saved.calibration));
    assert_eq!(flow.record, Some(saved));
    assert!(flow.last_judged_space_change.is_none());
    assert!(flow.take_space_change().is_none());
    assert!(
        flow.poll_origin_follow(|_| panic!("held evidence must not write calibration"))
            .is_none()
    );
}

#[test]
fn startup_transients_are_held_and_only_the_settled_read_is_judged_for_each_policy() {
    let saved = record();
    assert_eq!(OriginChangePolicy::default(), OriginChangePolicy::Keep);
    let default_flow = CalibrationFlow::new(
        CalibrationFlowConfig::default(),
        AxisMap::IDENTITY,
        Some(saved),
    );
    assert_eq!(default_flow.origin_change_policy, OriginChangePolicy::Keep);
    for policy in [
        OriginChangePolicy::default(),
        OriginChangePolicy::Notify,
        OriginChangePolicy::Follow,
    ] {
        let mut flow = new_flow(policy);
        let first = observe(
            &mut flow,
            transient(),
            SpaceChangeCause::Connection,
            0,
            false,
        );
        assert!(first.contains("trigger=connection since_connection_s=0.000 saved=yes"));
        assert!(first.contains("universe_same=false"));
        assert!(first.contains("play_area=unavailable"));
        assert_held(&mut flow, &first, saved);
        let event = observe(
            &mut flow,
            stable(),
            SpaceChangeCause::ChaperoneUniverseHasChanged,
            2,
            false,
        );
        assert_held(&mut flow, &event, saved);
        let settled = observe(
            &mut flow,
            stable(),
            SpaceChangeCause::ConnectionSettled,
            10,
            true,
        );
        assert!(settled.contains("trigger=connection_settled"));
        assert!(settled.contains("since_connection_s=10.000"));
        assert!(settled.contains("judged=changed"));
        let mut writes = 0;
        flow.poll_origin_follow(|candidate| {
            writes += 1;
            assert_eq!(candidate.fingerprint, stable());
            assert_eq!(
                candidate.calibration,
                OriginDelta::between(&saved.fingerprint, &stable())
                    .unwrap()
                    .follow(saved.calibration)
                    .unwrap()
            );
            SaveWriteResult {
                finished_at: Duration::from_secs(10),
                result: Ok(()),
            }
        });
        let diagnostic = flow.take_space_change().unwrap();
        assert_eq!(diagnostic.cause, SpaceChangeCause::ConnectionSettled);
        let (action, needs_recalibration, expected_writes) = match policy {
            OriginChangePolicy::Keep => (OriginChangeAction::Kept, false, 0),
            OriginChangePolicy::Notify => (OriginChangeAction::Notify, true, 0),
            OriginChangePolicy::Follow => (OriginChangeAction::Followed, false, 1),
        };
        assert_eq!(diagnostic.action, action);
        assert_eq!(flow.view().needs_recalibration, needs_recalibration);
        assert_eq!(writes, expected_writes);
        if policy != OriginChangePolicy::Follow {
            assert_eq!(flow.record, Some(saved));
        }
        assert!(flow.take_space_change().is_none());
        assert!(
            flow.poll_origin_follow(|_| panic!("settled evidence is saved only once"))
                .is_none()
        );
    }
}

#[test]
fn matching_settled_evidence_has_no_change_notice_and_later_events_are_immediate() {
    let saved = record();
    let mut flow = new_flow(OriginChangePolicy::Notify);
    observe(
        &mut flow,
        transient(),
        SpaceChangeCause::Connection,
        0,
        false,
    );
    let settled = observe(
        &mut flow,
        saved.fingerprint,
        SpaceChangeCause::ConnectionSettled,
        10,
        true,
    );
    assert!(settled.contains("judged=same"));
    assert!(!flow.view().needs_recalibration);
    assert!(flow.take_space_change().is_none());
    observe(
        &mut flow,
        stable(),
        SpaceChangeCause::StandingZeroPoseReset,
        11,
        true,
    );
    assert!(flow.view().needs_recalibration);
    assert_eq!(
        flow.take_space_change().unwrap().cause,
        SpaceChangeCause::StandingZeroPoseReset
    );
}

#[test]
fn a_settled_universe_change_always_notifies_without_writing() {
    for policy in [
        OriginChangePolicy::Keep,
        OriginChangePolicy::Notify,
        OriginChangePolicy::Follow,
    ] {
        let mut flow = new_flow(policy);
        observe(
            &mut flow,
            transient(),
            SpaceChangeCause::Connection,
            0,
            false,
        );
        observe(
            &mut flow,
            transient(),
            SpaceChangeCause::ConnectionSettled,
            10,
            true,
        );
        assert!(flow.view().needs_recalibration);
        let diagnostic = flow.take_space_change().unwrap();
        assert_eq!(diagnostic.action, OriginChangeAction::Notify);
        assert_eq!(diagnostic.cause, SpaceChangeCause::ConnectionSettled);
        assert!(
            flow.poll_origin_follow(|_| panic!("universe changes must not write"))
                .is_none()
        );
        assert_eq!(flow.record, Some(record()));
    }
}

#[test]
fn cause_free_observations_remain_immediate_even_when_live_judgment_is_held() {
    let mut flow = new_flow(OriginChangePolicy::Notify);
    flow.set_space_connection_state(false);
    flow.set_fingerprint_with_cause_at(
        Some(stable()),
        SpaceChangeCause::Connection,
        Duration::ZERO,
    );
    assert!(!flow.view().needs_recalibration);
    assert!(flow.take_space_change().is_none());
    flow.set_fingerprint_at(Some(stable()), Duration::from_secs(1));
    assert!(flow.view().needs_recalibration);
    assert_eq!(
        flow.take_space_change().unwrap().action,
        OriginChangeAction::Notify
    );
}

#[test]
fn held_reads_preserve_the_previous_notice_state_and_restart_after_disconnect() {
    let mut flow = new_flow(OriginChangePolicy::Notify);
    flow.set_fingerprint_at(Some(stable()), Duration::ZERO);
    assert!(flow.view().needs_recalibration);
    flow.take_space_change();
    flow.set_fingerprint_with_cause_at(None, SpaceChangeCause::Connection, Duration::from_secs(1));
    let line = observe(
        &mut flow,
        record().fingerprint,
        SpaceChangeCause::Connection,
        2,
        false,
    );
    assert!(line.contains("judged=held"));
    assert!(flow.view().needs_recalibration);
    assert!(flow.take_space_change().is_none());
    observe(
        &mut flow,
        record().fingerprint,
        SpaceChangeCause::ConnectionSettled,
        12,
        true,
    );
    assert!(!flow.view().needs_recalibration);
}

#[test]
fn held_fingerprint_changes_still_fail_trials_and_discard_retained_saves() {
    for policy in [
        OriginChangePolicy::Keep,
        OriginChangePolicy::Notify,
        OriginChangePolicy::Follow,
    ] {
        let mut flow = new_flow(policy);
        observe(
            &mut flow,
            record().fingerprint,
            SpaceChangeCause::Connection,
            0,
            false,
        );
        assert!(flow.start(Duration::ZERO));
        observe(
            &mut flow,
            stable(),
            SpaceChangeCause::ChaperoneRoomSetupCommitted,
            2,
            false,
        );
        assert_eq!(
            flow.view().status,
            CalibrationStatus::Failed(CalibrationFailure::SpaceChanged)
        );
        assert!(!flow.view().needs_recalibration);
        assert_eq!(
            flow.take_attempts()[0].trace.end,
            AttemptEnd::Failed(CalibrationFailure::SpaceChanged)
        );
        assert!(flow.take_space_change().is_none());

        let mut saving = new_flow(policy);
        saving.state = State::Saving(Box::new(SaveSession::new(record(), None, Duration::ZERO)));
        observe(
            &mut saving,
            stable(),
            SpaceChangeCause::Connection,
            0,
            false,
        );
        assert_eq!(
            saving.view().status,
            CalibrationStatus::Failed(CalibrationFailure::SpaceChanged)
        );
        assert!(!saving.view().needs_recalibration);
        assert!(saving.retained_save.is_none());

        let mut retained = new_flow(policy);
        retained.retained_save = Some(SaveSession::new(record(), None, Duration::ZERO));
        retained.state = State::Failed(CalibrationFailure::SaveFailed);
        observe(
            &mut retained,
            stable(),
            SpaceChangeCause::Connection,
            0,
            false,
        );
        assert!(retained.retained_save.is_none());
        assert!(!retained.retry_save(Duration::from_secs(1)));
        assert_eq!(retained.record, Some(record()));
    }
}

#[test]
fn held_fingerprint_changes_still_end_after_capture() {
    let saved = record();
    let mut flow = new_flow(OriginChangePolicy::Keep);
    flow.set_fingerprint_at(Some(saved.fingerprint), Duration::ZERO);
    assert!(flow.start(Duration::ZERO));
    flow.cancel_at(Duration::from_secs(1));
    let mut attempt = flow.take_attempts().pop().unwrap();
    attempt.trace.end = AttemptEnd::Completed;
    attempt.trace.after = Some(AfterTrace {
        tracker: 0,
        controller: 0,
        end: AfterEnd::Elapsed,
        events: Vec::new(),
    });
    flow.after = Some(AfterCollection {
        attempt,
        pair: CalibrationPair {
            tracker: 1,
            controller: Some(2),
        },
        fingerprint: saved.fingerprint,
        origin: Duration::ZERO,
        completed_at: Duration::from_secs(1),
        deadline: Duration::from_secs(61),
    });
    flow.state = State::Completed;
    observe(&mut flow, stable(), SpaceChangeCause::Connection, 2, false);
    assert!(flow.after_window().is_none());
    assert_eq!(
        flow.take_attempts().pop().unwrap().trace.after.unwrap().end,
        AfterEnd::SpaceChanged
    );
    assert!(!flow.view().needs_recalibration);
    assert!(flow.take_space_change().is_none());
}

#[test]
fn observation_dedup_uses_the_full_fingerprint_and_cause_and_resets_on_disconnect() {
    let mut flow = new_flow(OriginChangePolicy::Keep);
    observe(&mut flow, stable(), SpaceChangeCause::Connection, 0, false);
    assert!(
        flow.observe_space_fingerprint_at(
            Some(stable()),
            SpaceChangeCause::Connection,
            Duration::from_secs(1),
            false,
            Duration::from_secs(1),
        )
        .is_none()
    );
    observe(
        &mut flow,
        stable(),
        SpaceChangeCause::ChaperoneUniverseHasChanged,
        2,
        false,
    );
    let mut slight = stable();
    slight.standing_origin.position.x += 0.001;
    observe(
        &mut flow,
        slight,
        SpaceChangeCause::ChaperoneUniverseHasChanged,
        3,
        false,
    );
    flow.set_fingerprint_with_cause_at(None, SpaceChangeCause::Connection, Duration::from_secs(4));
    observe(
        &mut flow,
        slight,
        SpaceChangeCause::ChaperoneUniverseHasChanged,
        5,
        false,
    );
    flow.set_fingerprint_at(None, Duration::from_secs(6));
    observe(
        &mut flow,
        slight,
        SpaceChangeCause::ChaperoneUniverseHasChanged,
        7,
        false,
    );
}

#[test]
fn observation_diagnostics_expose_only_magnitudes_and_allow_missing_saved_evidence() {
    let mut saved = record();
    saved.fingerprint = fingerprint(
        0x1234_5678_9abc_def0,
        Vec3::new(1234.5678, 2345.6789, 3456.789),
        0.0,
    );
    let mut current = saved.fingerprint;
    current.standing_origin.position.x += 0.125;
    current.play_area_m = None;
    let mut flow = CalibrationFlow::new(
        CalibrationFlowConfig::default(),
        AxisMap::IDENTITY,
        Some(saved),
    );
    let diagnostic = flow
        .observe_space_fingerprint_at(
            Some(current),
            SpaceChangeCause::Connection,
            Duration::ZERO,
            false,
            Duration::ZERO,
        )
        .unwrap();
    let public = format!("{diagnostic} {diagnostic:?}");
    for private in [
        "standing_origin".to_owned(),
        "universe_hash".to_owned(),
        "1234.5678".to_owned(),
        "2345.6789".to_owned(),
        "3456.789".to_owned(),
        "Quat".to_owned(),
        saved.fingerprint.universe_hash.to_string(),
        0x1234_5678_9abc_def0_u64.to_string(),
    ] {
        assert!(
            !public.contains(&private),
            "unexpected private field: {private}"
        );
    }
    let mut empty = CalibrationFlow::new(CalibrationFlowConfig::default(), AxisMap::IDENTITY, None);
    let line = observe(
        &mut empty,
        record().fingerprint,
        SpaceChangeCause::Connection,
        0,
        false,
    );
    assert!(line.contains("saved=no"));
    assert!(line.contains("origin_identity=true"));
    for absent in [
        "universe_same=",
        "origin_translation_m=",
        "origin_rotation_deg=",
        "play_area=",
    ] {
        assert!(!line.contains(absent));
    }
    for changed in [
        fingerprint(71, Vec3::new(0.002, 0.0, 0.0), 0.0),
        fingerprint(71, Vec3::ZERO, 1.0),
    ] {
        let line = observe(&mut empty, changed, SpaceChangeCause::Connection, 1, false);
        assert!(line.contains("origin_identity=false"));
    }
    let mut flow = new_flow(OriginChangePolicy::Keep);
    let line = observe(
        &mut flow,
        record().fingerprint,
        SpaceChangeCause::Connection,
        0,
        false,
    );
    assert!(line.contains("play_area=same"));
    let mut resized = record().fingerprint;
    resized.play_area_m = Some([4.0, 3.0]);
    let line = observe(&mut flow, resized, SpaceChangeCause::Connection, 1, false);
    assert!(line.contains("play_area=changed"));
}

#[test]
fn comparison_lines_map_each_synthetic_conclusion_and_include_current_context() {
    let previous = record();
    let mut current = previous;
    current.created_at_unix_s += 20;
    current.fingerprint = fingerprint(71, Vec3::new(0.2, -0.01, 0.1), 20.0);
    let followed = OriginDelta::between(&previous.fingerprint, &current.fingerprint)
        .unwrap()
        .follow(previous.calibration)
        .unwrap();
    let inverse = OriginDelta::between(&current.fingerprint, &previous.fingerprint)
        .unwrap()
        .follow(previous.calibration)
        .unwrap();
    for (calibration, fingerprint, conclusion, label) in [
        (
            previous.calibration,
            current.fingerprint,
            ComparisonConclusion::Keep,
            "case_a",
        ),
        (
            followed,
            current.fingerprint,
            ComparisonConclusion::Follow,
            "case_b",
        ),
        (
            inverse,
            current.fingerprint,
            ComparisonConclusion::InverseReading,
            "case_b_inverse",
        ),
        (
            Calibration::new(-0.8, Vec3::new(-0.7, 0.4, 0.8), 1.07),
            current.fingerprint,
            ComparisonConclusion::Neither,
            "neither",
        ),
        (
            previous.calibration,
            fingerprint(71, Vec3::new(0.001, 0.0, 0.0), 0.001),
            ComparisonConclusion::Indistinguishable,
            "indistinguishable",
        ),
    ] {
        current.calibration = calibration;
        current.fingerprint = fingerprint;
        let diagnostic = CalibrationComparisonDiagnostic::between(
            Some(previous),
            current,
            Some(Vec3::new(0.4, 1.2, -0.2)),
            OriginChangePolicy::Follow,
            Some((
                SpaceChangeCause::StandingZeroPoseReset,
                OriginChangeAction::Kept,
            )),
        );
        let CalibrationComparisonDiagnostic::Compared { comparison, .. } = diagnostic else {
            panic!("valid synthetic comparisons must be available");
        };
        assert_eq!(comparison.conclusion(), conclusion);
        let line = diagnostic.to_string();
        assert!(line.contains(&format!("conclusion={label}")), "{line}");
        assert!(line.contains("policy=follow"));
        assert!(line.contains("space_change=StandingZeroPoseReset:keep"));
    }
    let line = CalibrationComparisonDiagnostic::between(
        Some(previous),
        current,
        Some(Vec3::ZERO),
        OriginChangePolicy::Notify,
        None,
    )
    .to_string();
    assert!(line.contains("policy=notify space_change=none"));
}

#[test]
fn comparison_context_tracks_the_latest_judgment_and_resets_only_after_a_saved_result() {
    let previous = record();
    for live_writer in [false, true] {
        let mut flow = new_flow(OriginChangePolicy::Keep);
        assert!(flow.last_judged_space_change.is_none());
        observe(
            &mut flow,
            stable(),
            SpaceChangeCause::ConnectionSettled,
            10,
            true,
        );
        assert_eq!(
            flow.last_judged_space_change,
            Some((
                SpaceChangeCause::ConnectionSettled,
                OriginChangeAction::Kept
            ))
        );
        flow.take_space_change();
        let mut newest = stable();
        newest.standing_origin.position.x += 0.1;
        observe(
            &mut flow,
            newest,
            SpaceChangeCause::StandingZeroPoseReset,
            11,
            true,
        );
        let context = Some((
            SpaceChangeCause::StandingZeroPoseReset,
            OriginChangeAction::Kept,
        ));
        assert_eq!(flow.last_judged_space_change, context);
        flow.set_origin_change_policy(OriginChangePolicy::Notify);
        let candidate = CalibrationRecord {
            fingerprint: newest,
            created_at_unix_s: 120,
            ..previous
        };
        let mut save = SaveSession::new(candidate, None, Duration::from_secs(11));
        save.comparison = Some(CalibrationComparisonDiagnostic::between(
            Some(previous),
            candidate,
            Some(Vec3::ZERO),
            flow.origin_change_policy,
            flow.last_judged_space_change,
        ));
        flow.state = State::Saving(Box::new(save));
        flow.finish_save(false);
        assert_eq!(flow.last_judged_space_change, context);
        assert!(flow.retry_save(Duration::from_secs(12)));
        if live_writer {
            flow.poll_save(Duration::from_secs(12), true, |_| SaveWriteResult {
                finished_at: Duration::from_secs(12),
                result: Ok(()),
            })
            .unwrap();
        } else {
            flow.finish_save(true);
        }
        assert!(flow.last_judged_space_change.is_none());
        let line = flow.take_calibration_comparison().unwrap().to_string();
        assert!(line.contains("policy=notify"));
        assert!(line.contains("space_change=StandingZeroPoseReset:keep"));
        let loaded = CalibrationFlow::new(
            CalibrationFlowConfig::default(),
            AxisMap::IDENTITY,
            flow.record,
        );
        assert!(loaded.last_judged_space_change.is_none());
    }
}

#[test]
fn judged_context_keeps_the_latest_cause_when_change_lines_are_already_drained() {
    let mut notify = new_flow(OriginChangePolicy::Notify);
    observe(
        &mut notify,
        stable(),
        SpaceChangeCause::ConnectionSettled,
        10,
        true,
    );
    assert!(notify.take_space_change().is_some());
    let mut newest = stable();
    newest.standing_origin.position.x += 0.1;
    observe(
        &mut notify,
        newest,
        SpaceChangeCause::StandingZeroPoseReset,
        11,
        true,
    );
    assert!(notify.view().needs_recalibration);
    assert!(notify.take_space_change().is_none());
    assert_eq!(
        notify.last_judged_space_change,
        Some((
            SpaceChangeCause::StandingZeroPoseReset,
            OriginChangeAction::Notify
        ))
    );

    let mut keep = new_flow(OriginChangePolicy::Keep);
    observe(
        &mut keep,
        stable(),
        SpaceChangeCause::StandingZeroPoseReset,
        11,
        true,
    );
    assert!(keep.take_space_change().is_some());
    keep.set_fingerprint_with_cause_at(
        Some(stable()),
        SpaceChangeCause::StandingZeroPoseReset,
        Duration::from_secs(12),
    );
    assert!(!keep.view().needs_recalibration);
    assert!(keep.take_space_change().is_none());
    assert_eq!(
        keep.last_judged_space_change,
        Some((
            SpaceChangeCause::StandingZeroPoseReset,
            OriginChangeAction::Kept
        ))
    );
}

#[test]
fn follow_outcome_updates_comparison_context_even_after_its_change_line_was_drained() {
    for result in [Ok(()), Err(std::io::ErrorKind::PermissionDenied)] {
        let mut flow = new_flow(OriginChangePolicy::Follow);
        observe(
            &mut flow,
            stable(),
            SpaceChangeCause::StandingZeroPoseReset,
            11,
            true,
        );
        assert_eq!(
            flow.take_space_change().unwrap().action,
            OriginChangeAction::Notify
        );
        flow.poll_origin_follow(|_| SaveWriteResult {
            finished_at: Duration::from_secs(11),
            result,
        })
        .unwrap();
        let expected = match result {
            Ok(()) => OriginChangeAction::Followed,
            Err(kind) => OriginChangeAction::FollowSaveFailed(kind),
        };
        assert_eq!(
            flow.last_judged_space_change,
            Some((SpaceChangeCause::StandingZeroPoseReset, expected))
        );
        assert!(flow.take_space_change().is_none());
    }
}
