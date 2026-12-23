//! Synthetic staged-flow checks at the map/history persistence boundary.

use super::*;
use openut_space::calib::{ScaleEstimator, ScaleHistoryClear, ScaleHistoryMapReason};

fn source() -> AttemptTrace {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/calib-synthetic/scale-107-accel.json");
    let mut trace = crate::calib_attempt::read(&path).unwrap();
    trace.config.fit.scale_method = ScaleMethod::Staged;
    trace.config.fit.scale_estimator = ScaleEstimator::Accel;
    trace.config.fit.scale_prior_sd = 0.05;
    trace
}

fn history() -> ScaleHistory {
    ScaleHistory {
        entries: [1.06, 1.07, 1.08]
            .into_iter()
            .map(|scale| ScaleHistoryEntry {
                completed_at: "2026-12-15T00:00:00.000Z".into(),
                attempt: "attempt-synthetic.json".into(),
                scale,
                se: 0.02,
                deviation: 0,
            })
            .collect(),
        ..Default::default()
    }
}

fn fingerprint() -> SpaceFingerprint {
    SpaceFingerprint::new(
        1,
        Pose {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        },
        None,
    )
    .unwrap()
}

fn previous(trace: &AttemptTrace, moved: bool) -> CalibrationRecord {
    let baseline = replay_attempt(trace, trace.config.clone()).unwrap();
    let fit = baseline
        .trace
        .diagnostics
        .unwrap()
        .fit
        .unwrap()
        .stage1
        .unwrap()
        .fit;
    let mut calibration = fit.calibration;
    if moved {
        calibration.translation = calibration.translation + Vec3::new(0.5, 0.0, 0.0);
    }
    CalibrationRecord {
        axis_map: fit.axis_map,
        calibration,
        position_rms_m: fit.position_rms_m,
        sample_count: fit.sample_count,
        offset_ms: fit.offset_ms,
        created_at_unix_s: 1,
        fingerprint: fingerprint(),
    }
}

fn collect(
    trace: &AttemptTrace,
    previous: Option<CalibrationRecord>,
    history: ScaleHistory,
    enabled: bool,
) -> CalibrationFlow {
    collect_with_center_override(trace, previous, history, enabled, None)
}

fn collect_with_center_override(
    trace: &AttemptTrace,
    previous: Option<CalibrationRecord>,
    history: ScaleHistory,
    enabled: bool,
    center_override: Option<f64>,
) -> CalibrationFlow {
    let mut flow = CalibrationFlow::new(trace.config.clone(), AxisMap::IDENTITY, previous);
    flow.set_fingerprint(Some(fingerprint()));
    flow.set_scale_history(history, enabled);
    assert!(flow.start_at(Duration::ZERO, trace.started_at_unix_ms));
    if let Some(center) = center_override {
        flow.config.fit.scale_prior_center = center;
    }
    for event in &trace.events {
        match *event {
            AttemptEvent::Tracker { device, sample }
            | AttemptEvent::TrackerMotion { device, sample, .. } => {
                flow.add_tracker(device, sample)
            }
            AttemptEvent::Controller { device, sample } => {
                flow.add_controller(device, sample);
            }
            AttemptEvent::Tick { at } => {
                flow.tick(at, trace.started_at_unix_ms / 1_000);
            }
            _ => {}
        }
        if matches!(&flow.state, State::Collecting(attempt) if attempt.pending_fit.is_some())
            || !flow.is_collecting()
        {
            break;
        }
    }
    flow
}

fn finish(flow: &mut CalibrationFlow, trace: &AttemptTrace) {
    if flow.is_collecting() {
        assert!(
            flow.tick(
                trace.elapsed + Duration::from_millis(35),
                trace.started_at_unix_ms / 1_000
            )
            .is_some()
        );
    }
}

#[test]
fn map_change_replaces_only_the_history_prior_before_stage_two_and_replays_exactly() {
    let trace = source();
    let mut flow = collect(&trace, Some(previous(&trace, true)), history(), true);
    let check = flow.take_scale_history_map_check().unwrap();
    assert!(check.changed);
    assert_eq!(check.reason, Some(ScaleHistoryMapReason::Distance));
    assert!((check.hand_distance_m.unwrap() - 0.5).abs() < 1e-9);
    assert_eq!(flow.config.fit.scale_prior_center, 1.0);
    assert_eq!(flow.config.fit.scale_prior_sd, 0.05);
    assert_eq!(
        flow.scale_history_prior().unwrap().source,
        ScalePriorSource::MapChanged
    );
    assert_eq!(flow.scale_history().unwrap().entries.len(), 3);
    let State::Collecting(attempt) = &flow.state else {
        panic!("T1 remains pending");
    };
    let diagnostic = attempt.last_fit.as_ref().unwrap();
    let se = diagnostic.scale_se_used.unwrap();
    let expected_weight = 0.05_f64.powi(2) / (0.05_f64.powi(2) + se.powi(2));
    assert!((diagnostic.scale_weight.unwrap() - expected_weight).abs() < 1e-12);
    assert_eq!(diagnostic.scale_history_map_check, Some(check));
    finish(&mut flow, &trace);
    flow.finish_save(true);
    let update = flow
        .commit_scale_history("2026-12-23T00:00:00.000Z".into(), "attempt-new.json".into())
        .unwrap();
    assert!(update.added && update.cleared_map_change);
    assert_eq!(update.z, None);
    let stored = flow.scale_history().unwrap();
    assert_eq!(stored.entries.len(), 1);
    assert_eq!(stored.cleared_by, Some(ScaleHistoryClear::MapChange));
    assert!(!stored.suspended);
    let completed = flow.take_attempts().pop().unwrap();
    let diag = completed
        .trace
        .diagnostics
        .as_ref()
        .unwrap()
        .fit
        .as_ref()
        .unwrap();
    assert_eq!(diag.scale_history_map_check, Some(check));
    assert_eq!(diag.scale_prior_source, Some(ScalePriorSource::MapChanged));
    let replayed = replay_attempt(&completed.trace, completed.trace.config.clone()).unwrap();
    let result = replayed.trace.diagnostics.unwrap().fit.unwrap();
    assert_eq!(
        result.fit.unwrap().calibration.scale,
        diag.fit.unwrap().calibration.scale
    );
}

#[test]
fn default_sources_still_check_and_clear_without_changing_their_prior() {
    let trace = source();
    let baseline = replay_attempt(&trace, trace.config.clone())
        .unwrap()
        .trace
        .diagnostics
        .unwrap()
        .fit
        .unwrap()
        .fit
        .unwrap()
        .calibration;
    for (mut stored, enabled, expected) in [
        (ScaleHistory::default(), true, ScalePriorSource::TooFew),
        (history(), false, ScalePriorSource::Disabled),
        (history(), true, ScalePriorSource::Suspended),
    ] {
        stored.suspended = expected == ScalePriorSource::Suspended;
        let mut flow = collect(&trace, Some(previous(&trace, true)), stored, enabled);
        assert!(flow.take_scale_history_map_check().unwrap().changed);
        assert_eq!(flow.scale_history_prior().unwrap().source, expected);
        assert_eq!(
            (
                flow.config.fit.scale_prior_center,
                flow.config.fit.scale_prior_sd
            ),
            (1.0, 0.05)
        );
        finish(&mut flow, &trace);
        flow.finish_save(true);
        assert_eq!(flow.active().1, baseline);
        let update = flow
            .commit_scale_history("2026-12-23T00:00:00.000Z".into(), "attempt-new.json".into())
            .unwrap();
        assert!(update.cleared_map_change && update.added);
        assert_eq!(flow.scale_history().unwrap().entries.len(), 1);
    }
}

#[test]
fn unchanged_map_keeps_the_adaptive_prior_and_no_previous_joint_or_fixed_omit_check() {
    let trace = source();
    let expected = history().raw_prior().unwrap();
    let mut flow = collect(&trace, Some(previous(&trace, false)), history(), true);
    assert!(!flow.take_scale_history_map_check().unwrap().changed);
    assert_eq!(
        (
            flow.config.fit.scale_prior_center,
            flow.config.fit.scale_prior_sd
        ),
        expected
    );
    assert_eq!(
        flow.scale_history_prior().unwrap().source,
        ScalePriorSource::History
    );
    for (method, fixed, saved) in [
        (ScaleMethod::Staged, false, None),
        (ScaleMethod::Joint, false, Some(previous(&trace, true))),
        (ScaleMethod::Staged, true, Some(previous(&trace, true))),
    ] {
        let mut input = trace.clone();
        input.config.fit.scale_method = method;
        input.config.fit.fix_scale = fixed;
        let mut flow = collect(&input, saved, history(), true);
        assert_eq!(flow.take_scale_history_map_check(), None);
    }
}

#[test]
fn map_change_cancel_or_save_failure_keeps_history() {
    let trace = source();
    for cancel in [false, true] {
        let stored = history();
        let mut flow = collect(&trace, Some(previous(&trace, true)), stored.clone(), true);
        if cancel {
            flow.cancel_at(trace.elapsed);
        } else {
            finish(&mut flow, &trace);
            flow.finish_save(false);
        }
        assert!(flow.pending_history_attempt().is_none());
        assert_eq!(flow.scale_history(), Some(&stored));
        assert!(flow.take_attempts().iter().all(|attempt| {
            attempt
                .trace
                .diagnostics
                .as_ref()
                .unwrap()
                .fit
                .as_ref()
                .unwrap()
                .scale_history_update
                .is_none()
        }));
    }
}

#[test]
fn completed_unobservable_t1_still_clears_and_persists_even_when_candidate_is_skipped() {
    let mut trace = source();
    let saved = previous(&trace, true);
    trace.config.fit.scale_observability_min_m = 1_000.0;
    let mut flow = collect(&trace, Some(saved), history(), true);
    assert!(
        !flow.is_collecting(),
        "unobservable T1 completes without a pending T2"
    );
    assert!(flow.take_scale_history_map_check().unwrap().changed);
    flow.finish_save(true);
    let directory = crate::paths::TestDirectory::new().unwrap();
    let path = directory.0.join("calibration-history.json");
    crate::calib_history::write(&path, &history()).unwrap();
    let mut storage = crate::calib_history::AttemptStore::new(Some(directory.0.join("attempts")));
    let update = crate::calib_history::persist_completed(
        &mut flow,
        Some(&path),
        &mut storage,
        "2026-12-23T00:00:00.000Z".into(),
    )
    .unwrap()
    .unwrap();
    assert!(update.cleared_map_change);
    assert!(!update.added);
    let stored = crate::calib_history::read(&path).unwrap();
    assert!(stored.entries.is_empty());
    assert!(!stored.suspended);
    assert_eq!(stored.cleared_by, Some(ScaleHistoryClear::MapChange));
}

#[test]
fn failed_map_history_write_restores_the_previous_memory_snapshot_for_next_attempt() {
    let trace = source();
    let stored = history();
    let mut flow = collect(&trace, Some(previous(&trace, true)), stored.clone(), true);
    finish(&mut flow, &trace);
    flow.finish_save(true);
    let directory = crate::paths::TestDirectory::new().unwrap();
    let mut storage = crate::calib_history::AttemptStore::new(Some(directory.0.join("attempts")));
    assert!(
        crate::calib_history::persist_completed(
            &mut flow,
            Some(&directory.0),
            &mut storage,
            "2026-12-23T00:00:00.000Z".into()
        )
        .is_err()
    );
    assert_eq!(flow.scale_history(), Some(&stored));
    assert!(flow.start_at(trace.elapsed + Duration::from_secs(1), 500_000));
    let expected = stored.raw_prior().unwrap();
    assert_eq!(
        (
            flow.config.fit.scale_prior_center,
            flow.config.fit.scale_prior_sd
        ),
        expected
    );
}

#[test]
fn map_change_preserves_custom_and_zero_configured_default_widths_in_the_trace() {
    let mut trace = source();
    let saved = previous(&trace, true);
    for width in [0.08, 0.0] {
        trace.config.fit.scale_prior_sd = width;
        let mut flow = collect(&trace, Some(saved), history(), true);
        assert!(flow.take_scale_history_map_check().unwrap().changed);
        assert_eq!(
            (
                flow.config.fit.scale_prior_center,
                flow.config.fit.scale_prior_sd
            ),
            (1.0, width)
        );
        assert_eq!(
            flow.scale_history_prior().unwrap().source,
            ScalePriorSource::MapChanged
        );
        flow.cancel_at(trace.elapsed);
        let recorded = flow.take_attempts().pop().unwrap();
        assert_eq!(
            (
                recorded.trace.config.fit.scale_prior_center,
                recorded.trace.config.fit.scale_prior_sd
            ),
            (1.0, width)
        );
        let fit = recorded
            .trace
            .diagnostics
            .as_ref()
            .unwrap()
            .fit
            .as_ref()
            .unwrap();
        assert_eq!(fit.scale_prior_source, Some(ScalePriorSource::MapChanged));
        if width == 0.0 {
            assert_eq!(fit.scale_weight, None);
        }
    }
}

#[test]
fn recorded_map_cues_survive_both_replay_apis_without_changing_fits_or_observer_inputs() {
    let input = source();
    let baseline = replay_attempt(&input, input.config.clone()).unwrap();
    let expected = baseline.trace.diagnostics.as_ref().unwrap();
    let fit = expected.fit.as_ref().unwrap();
    assert!(fit.scale_prior_source.is_none());
    assert!(fit.scale_history_update.is_none());
    let (_, baseline_motion) =
        replay_attempt_with_motion(&baseline.trace, baseline.trace.config.clone()).unwrap();
    for check in [
        ScaleHistoryMapCheck {
            changed: true,
            reason: Some(ScaleHistoryMapReason::AxisMap),
            hand_distance_m: None,
        },
        ScaleHistoryMapCheck {
            changed: true,
            reason: Some(ScaleHistoryMapReason::Distance),
            hand_distance_m: Some(0.5),
        },
        ScaleHistoryMapCheck {
            changed: false,
            reason: None,
            hand_distance_m: Some(0.01),
        },
    ] {
        let mut trace = baseline.trace.clone();
        trace
            .diagnostics
            .as_mut()
            .unwrap()
            .fit
            .as_mut()
            .unwrap()
            .scale_history_map_check = Some(check);
        let direct = replay_attempt(&trace, trace.config.clone()).unwrap();
        let (with_motion, motion) =
            replay_attempt_with_motion(&trace, trace.config.clone()).unwrap();
        assert_eq!(direct.trace.diagnostics, trace.diagnostics);
        assert_eq!(with_motion.trace.diagnostics, trace.diagnostics);
        assert_eq!(motion, baseline_motion);
        assert_eq!(direct.trace.events, baseline.trace.events);
        assert_eq!(direct.trace.config, baseline.trace.config);
        let mut observed = 0;
        let result = replay_attempt_observed(&trace, trace.config.clone(), |_, _, diagnostic| {
            observed += 1;
            assert!(diagnostic.scale_history_map_check.is_none());
            assert!(diagnostic.scale_prior_source.is_none());
            assert!(diagnostic.scale_history_update.is_none());
        })
        .unwrap();
        assert!(observed > 0);
        assert_eq!(result.trace.diagnostics, trace.diagnostics);
    }
}

#[test]
fn replay_config_overrides_do_not_relabel_a_new_fit_with_the_recorded_map_cue() {
    let input = source();
    let mut trace = replay_attempt(&input, input.config.clone()).unwrap().trace;
    trace
        .diagnostics
        .as_mut()
        .unwrap()
        .fit
        .as_mut()
        .unwrap()
        .scale_history_map_check = Some(ScaleHistoryMapCheck {
        changed: true,
        reason: Some(ScaleHistoryMapReason::Distance),
        hand_distance_m: Some(0.5),
    });
    let mut config = trace.config.clone();
    config.fit.scale_prior_center = 1.02;
    for config in [config, {
        let mut config = trace.config.clone();
        config.fit.theta_orientation_weight += 0.01;
        config
    }] {
        let direct = replay_attempt(&trace, config.clone()).unwrap();
        let (with_motion, _) = replay_attempt_with_motion(&trace, config).unwrap();
        for result in [direct, with_motion] {
            let diagnostic = result.trace.diagnostics.unwrap().fit.unwrap();
            assert!(diagnostic.scale_history_map_check.is_none());
            assert!(diagnostic.scale_prior_source.is_none());
            assert!(diagnostic.scale_history_update.is_none());
        }
    }
}

#[test]
fn saved_endpoint_history_keeps_the_next_staged_accel_calibration_solvable() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/calib-synthetic/scale-107-accel.json");
    let mut trace = crate::calib_attempt::read(&fixture).unwrap();
    trace.config.fit.scale_method = ScaleMethod::Staged;
    trace.config.fit.scale_estimator = ScaleEstimator::Accel;
    // Use the live runtime's supported range, retaining the fixture's poses,
    // timestamps and every other setting, including the original prior width.
    trace.config.fit.min_scale = FigureEightConfig::default().min_scale;
    trace.config.fit.max_scale = FigureEightConfig::default().max_scale;
    assert_eq!(
        (trace.config.fit.min_scale, trace.config.fit.max_scale),
        (0.85, 1.15)
    );
    let directory = crate::paths::TestDirectory::new().unwrap();
    let path = directory.0.join("calibration-history.json");
    let mut failures = Vec::new();
    for (scale, se, count) in [(0.85, 0.03, 5), (1.15, 0.02, 6)] {
        let mut stored = ScaleHistory::default();
        for _ in 0..count {
            let update = stored.add(ScaleHistoryEntry {
                completed_at: "2026-12-23T00:00:00.000Z".into(),
                attempt: "attempt-boundary-synthetic.json".into(),
                scale,
                se,
                deviation: 0,
            });
            assert!(update.added);
        }
        crate::calib_history::write(&path, &stored).unwrap();
        let loaded = crate::calib_history::read(&path).unwrap();
        assert_eq!(loaded, stored);
        let prior = loaded.prior(true, &trace.config.fit);
        println!(
            "endpoint={scale:.17} se={se:.17} count={count} prior={:.17} range={:.2}..{:.2}",
            prior.center, trace.config.fit.min_scale, trace.config.fit.max_scale
        );
        assert_eq!(prior.source, ScalePriorSource::History);
        let mut control =
            collect_with_center_override(&trace, None, loaded.clone(), true, Some(scale));
        if control.is_collecting() {
            control.tick(
                trace.elapsed + Duration::from_millis(35),
                trace.started_at_unix_ms / 1_000,
            );
        }
        if matches!(control.state, State::Saving(_)) {
            control.finish_save(true);
        }
        let control_attempt = control
            .take_attempts()
            .pop()
            .expect("correcting only the centre must finish");
        println!(
            "endpoint={scale:.17} center_only_control={:?}",
            control_attempt.trace.end
        );
        assert_eq!(control_attempt.trace.end, AttemptEnd::Completed);
        let mut flow = collect(&trace, None, loaded, true);
        if flow.is_collecting() {
            flow.tick(
                trace.elapsed + Duration::from_millis(35),
                trace.started_at_unix_ms / 1_000,
            );
        }
        if matches!(flow.state, State::Saving(_)) {
            flow.finish_save(true);
        }
        if flow.is_collecting() {
            // Preserve the failed fit diagnostic without adding different poses
            // or changing the fixture's collection/solver configuration.
            flow.cancel_at(trace.elapsed + Duration::from_millis(35));
        }
        let attempt = flow
            .take_attempts()
            .pop()
            .expect("the accepted fixture must finish an attempt");
        let diagnostic = attempt.trace.diagnostics.as_ref().unwrap();
        println!(
            "endpoint={scale:.17} end={:?} fit_error={:?}",
            attempt.trace.end, diagnostic.fit_error
        );
        if prior.center != scale || attempt.trace.end != AttemptEnd::Completed {
            failures.push((scale, prior.center, attempt.trace.end, diagnostic.fit_error));
        } else {
            let replayed = replay_attempt(&attempt.trace, attempt.trace.config.clone()).unwrap();
            assert_eq!(replayed.trace.end, AttemptEnd::Completed);
            assert_eq!(
                replayed
                    .trace
                    .diagnostics
                    .as_ref()
                    .unwrap()
                    .fit
                    .as_ref()
                    .unwrap()
                    .fit
                    .unwrap()
                    .calibration,
                diagnostic.fit.as_ref().unwrap().fit.unwrap().calibration
            );
        }
    }
    assert!(
        failures.is_empty(),
        "endpoint histories must remain solvable: {failures:?}"
    );
}
