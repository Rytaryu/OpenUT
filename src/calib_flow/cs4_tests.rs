//! Space judgments that overlap a calibration trial (space-change.md, 3.8).

use openut_space::calib::ScaleMode;

use super::*;

// Late enough that a save begun before SETTLED is still being retried at EVENT.
const TRIAL_START: Duration = Duration::from_millis(8_200);
const SETTLED: Duration = Duration::from_secs(10);
const EVENT: Duration = Duration::from_millis(10_200);

const EVENT_CAUSES: [SpaceChangeCause; 5] = [
    SpaceChangeCause::Connection,
    SpaceChangeCause::ChaperoneUniverseHasChanged,
    SpaceChangeCause::ChaperoneRoomSetupCommitted,
    SpaceChangeCause::StandingZeroPoseReset,
    SpaceChangeCause::UnknownEvent,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Collecting,
    Saving,
}

const PHASES: [Phase; 2] = [Phase::Collecting, Phase::Saving];

fn fingerprint(id: u64, x_m: f64, yaw_deg: f64) -> SpaceFingerprint {
    SpaceFingerprint::new(
        id,
        Pose {
            position: Vec3::new(x_m, 0.0, 0.0),
            rotation: Quat::yaw(yaw_deg.to_radians()),
        },
        Some([2.5, 3.0]),
    )
    .unwrap()
}

/// `T_old` with `F_old`.
fn saved() -> CalibrationRecord {
    CalibrationRecord {
        axis_map: AxisMap::IDENTITY,
        calibration: Calibration::new(0.3, Vec3::new(0.4, -0.1, 0.2), 1.07),
        position_rms_m: 0.01,
        sample_count: 45,
        offset_ms: 0,
        created_at_unix_s: 100,
        fingerprint: fingerprint(71, 0.0, 0.0),
    }
}

/// `F_t`, read before SteamVR has finished loading the room.
fn transient() -> SpaceFingerprint {
    let mut result = fingerprint(72, 0.3, 180.0);
    result.play_area_m = None;
    result
}

/// `F_s`, read once the room is loaded.
fn stable() -> SpaceFingerprint {
    fingerprint(71, 0.1, 3.6)
}

/// `F_s` after the origin really moved by 0.2 m.
fn moved() -> SpaceFingerprint {
    fingerprint(71, 0.3, 3.6)
}

fn observe(
    flow: &mut CalibrationFlow,
    fingerprint: SpaceFingerprint,
    cause: SpaceChangeCause,
    at: Duration,
    settled: bool,
) {
    flow.observe_space_fingerprint_at(Some(fingerprint), cause, at, settled, at);
}

fn settle(flow: &mut CalibrationFlow, fingerprint: SpaceFingerprint) {
    observe(
        flow,
        fingerprint,
        SpaceChangeCause::ConnectionSettled,
        SETTLED,
        true,
    );
}

/// Loads the saved result and connects, still waiting for the settled read.
fn connected(policy: OriginChangePolicy, first: SpaceFingerprint) -> CalibrationFlow {
    let mut config = CalibrationFlowConfig::default();
    config.fit.max_offset_ms = 0;
    config.fit.count.min_turn_rad = 0.0;
    config.fit.count.min_turn_second_std_m = 0.0;
    config.fit.count.required_horizontal_std_m = 0.0;
    config.fit.count.required_second_std_m = 0.0;
    config.fit.count.required_duration = Duration::from_secs(1);
    let mut flow = CalibrationFlow::new(config, AxisMap::IDENTITY, Some(saved()));
    flow.set_origin_change_policy(policy);
    observe(
        &mut flow,
        first,
        SpaceChangeCause::Connection,
        Duration::ZERO,
        false,
    );
    assert!(!flow.view().needs_recalibration);
    flow
}

/// Feeds synthetic motion until the active trial begins saving its result.
fn collect_until_saving(flow: &mut CalibrationFlow, from: Duration) -> Duration {
    for ms in (0..=3_000_u32).step_by(5) {
        let seconds = f64::from(ms) / 1_000.0;
        let now = from + Duration::from_millis(ms.into());
        let sample = TimedSample {
            at: now,
            pose: Pose {
                position: Vec3::new(0.4 * seconds * seconds, 0.0, 0.0),
                rotation: Quat::IDENTITY,
            },
        };
        flow.add_tracker(1, sample);
        flow.add_controller_with_hand(2, sample, Some(ControllerHand::Left));
        let fitted = flow.tick_with_fitter(now, 200, |_, _| {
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
        });
        if fitted.is_some() {
            return now;
        }
    }
    panic!("synthetic motion must reach saving");
}

fn start_trial(flow: &mut CalibrationFlow, phase: Phase, at: Duration) {
    assert!(flow.start(at));
    if phase == Phase::Saving {
        let saving_at = collect_until_saving(flow, at);
        assert!(saving_at < at + (SETTLED - TRIAL_START));
        // A staged fit is already applied while its result is being saved, which
        // is what keeps the cancel button working in this phase.
        flow.provisional = Some((AxisMap::IDENTITY, Calibration::IDENTITY));
    }
    assert_running(flow, phase);
}

fn assert_running(flow: &CalibrationFlow, phase: Phase) {
    let status = flow.view().status;
    match phase {
        Phase::Collecting => assert!(matches!(status, CalibrationStatus::Collecting { .. })),
        Phase::Saving => assert_eq!(status, CalibrationStatus::Saving),
    }
}

fn assert_space_changed(flow: &CalibrationFlow) {
    assert_eq!(
        flow.view().status,
        CalibrationStatus::Failed(CalibrationFailure::SpaceChanged)
    );
}

fn assert_judged_once(
    flow: &mut CalibrationFlow,
    cause: SpaceChangeCause,
    action: OriginChangeAction,
) {
    let diagnostic = flow
        .take_space_change()
        .expect("one judged change is logged");
    assert_eq!((diagnostic.cause, diagnostic.action), (cause, action));
    assert_eq!(flow.last_judged_space_change, Some((cause, action)));
    assert!(flow.take_space_change().is_none());
}

/// The result from before the trial is still applied, and nothing is written.
fn assert_saved_result_untouched(flow: &mut CalibrationFlow, now: Duration) {
    assert!(
        flow.poll_origin_follow(|_| panic!("a trial must not trigger a corrected save"))
            .is_none()
    );
    assert!(
        flow.poll_save(now, true, |_| panic!("an ended trial must not be saved"))
            .is_none()
    );
    assert_eq!(flow.record, Some(saved()));
    assert_eq!(flow.active(), (saved().axis_map, saved().calibration));
}

fn complete(flow: &mut CalibrationFlow, phase: Phase) -> String {
    let now = match phase {
        Phase::Collecting => collect_until_saving(flow, EVENT),
        Phase::Saving => EVENT,
    };
    flow.poll_save(now, true, |_| SaveWriteResult {
        finished_at: now,
        result: Ok(()),
    })
    .unwrap();
    assert!(matches!(
        flow.view().status,
        CalibrationStatus::Completed { .. }
    ));
    assert!(!flow.view().needs_recalibration);
    assert!(flow.usable_in_current_space());
    flow.take_calibration_comparison().unwrap().to_string()
}

fn time_out(flow: &mut CalibrationFlow, phase: Phase) -> Duration {
    let now = Duration::from_secs(600);
    match phase {
        Phase::Collecting => assert!(flow.tick(now, 200).is_none()),
        Phase::Saving => assert!(
            flow.poll_save(now, true, |_| panic!("an expired save must not be written"))
                .is_none()
        ),
    }
    assert!(matches!(flow.view().status, CalibrationStatus::Failed(_)));
    now
}

// 3.4, item 11 (a)
#[test]
fn keep_judges_the_settled_read_of_a_surviving_trial_as_if_no_trial_were_active() {
    for phase in PHASES {
        let mut flow = connected(OriginChangePolicy::Keep, stable());
        start_trial(&mut flow, phase, TRIAL_START);
        settle(&mut flow, stable());
        assert_running(&flow, phase);
        assert!(!flow.view().needs_recalibration, "{phase:?}");
        assert!(flow.usable_in_current_space());
        assert_judged_once(
            &mut flow,
            SpaceChangeCause::ConnectionSettled,
            OriginChangeAction::Kept,
        );
        let comparison = complete(&mut flow, phase);
        // The comparison is frozen when saving begins.
        let expected = match phase {
            Phase::Collecting => "space_change=connection_settled:keep",
            Phase::Saving => "space_change=none",
        };
        assert!(comparison.ends_with(expected), "{comparison}");
    }
}

// 3.4, item 11 (b)
#[test]
fn keep_returns_to_the_saved_result_after_the_surviving_trial_is_cancelled_or_fails() {
    for phase in PHASES {
        for cancel in [true, false] {
            let mut flow = connected(OriginChangePolicy::Keep, stable());
            start_trial(&mut flow, phase, TRIAL_START);
            settle(&mut flow, stable());
            let now = if cancel {
                flow.cancel_at(EVENT);
                assert_eq!(flow.view().status, CalibrationStatus::Calibrated);
                EVENT
            } else {
                time_out(&mut flow, phase)
            };
            assert!(!flow.view().needs_recalibration, "{phase:?} {cancel}");
            assert!(flow.usable_in_current_space());
            assert_saved_result_untouched(&mut flow, now);
        }
    }
}

// 3.4, item 11 (c)
#[test]
fn keep_does_not_repeat_a_handled_change_when_an_event_rereads_it_during_a_trial() {
    for phase in PHASES {
        for cause in EVENT_CAUSES {
            let mut flow = connected(OriginChangePolicy::Keep, stable());
            settle(&mut flow, stable());
            assert_judged_once(
                &mut flow,
                SpaceChangeCause::ConnectionSettled,
                OriginChangeAction::Kept,
            );
            start_trial(&mut flow, phase, SETTLED);
            let reread = SETTLED + Duration::from_secs(2);
            observe(&mut flow, stable(), cause, reread, true);
            assert_running(&flow, phase);
            assert!(!flow.view().needs_recalibration, "{phase:?} {cause}");
            assert!(flow.usable_in_current_space());
            assert!(flow.take_space_change().is_none());
            flow.cancel_at(reread);
            assert!(flow.usable_in_current_space());
            assert_saved_result_untouched(&mut flow, reread);
        }
    }
}

// 3.4, item 11 (d)
#[test]
fn keep_fails_a_trial_started_on_transient_evidence_without_a_notice() {
    for phase in PHASES {
        let mut flow = connected(OriginChangePolicy::Keep, transient());
        start_trial(&mut flow, phase, TRIAL_START);
        settle(&mut flow, stable());
        assert_space_changed(&flow);
        assert!(!flow.view().needs_recalibration, "{phase:?}");
        assert!(flow.usable_in_current_space());
        assert_judged_once(
            &mut flow,
            SpaceChangeCause::ConnectionSettled,
            OriginChangeAction::Kept,
        );
        assert_saved_result_untouched(&mut flow, EVENT);
    }
}

// 3.4, item 11 (e)
#[test]
fn keep_still_notifies_when_the_origin_moves_during_a_trial() {
    for phase in PHASES {
        for cause in EVENT_CAUSES {
            for started_after_settling in [false, true] {
                let mut flow = connected(OriginChangePolicy::Keep, stable());
                let event_at = if started_after_settling {
                    settle(&mut flow, stable());
                    start_trial(&mut flow, phase, SETTLED);
                    SETTLED + Duration::from_secs(2)
                } else {
                    start_trial(&mut flow, phase, TRIAL_START);
                    settle(&mut flow, stable());
                    EVENT
                };
                flow.take_space_change();
                observe(&mut flow, moved(), cause, event_at, true);
                assert_space_changed(&flow);
                assert!(flow.view().needs_recalibration, "{phase:?} {cause}");
                assert!(!flow.usable_in_current_space());
                assert_judged_once(&mut flow, cause, OriginChangeAction::Notify);
                assert_saved_result_untouched(&mut flow, event_at);
            }
        }
    }
}

// 3.4, item 11 (f), for every policy
#[test]
fn a_different_universe_still_notifies_until_the_trial_completes() {
    for policy in [
        OriginChangePolicy::Keep,
        OriginChangePolicy::Notify,
        OriginChangePolicy::Follow,
    ] {
        for phase in PHASES {
            let mut flow = connected(policy, transient());
            start_trial(&mut flow, phase, TRIAL_START);
            settle(&mut flow, transient());
            assert_running(&flow, phase);
            assert!(flow.view().needs_recalibration);
            assert!(!flow.usable_in_current_space());
            assert_judged_once(
                &mut flow,
                SpaceChangeCause::ConnectionSettled,
                OriginChangeAction::Notify,
            );
            complete(&mut flow, phase);
        }
    }
}

// 3.4, item 11 (g): (a), (b), (d) and (e)
#[test]
fn notify_and_follow_still_notify_for_every_change_judged_during_a_trial() {
    for policy in [OriginChangePolicy::Notify, OriginChangePolicy::Follow] {
        for phase in PHASES {
            let surviving = || {
                let mut flow = connected(policy, stable());
                start_trial(&mut flow, phase, TRIAL_START);
                settle(&mut flow, stable());
                assert_running(&flow, phase);
                assert!(flow.view().needs_recalibration);
                assert_judged_once(
                    &mut flow,
                    SpaceChangeCause::ConnectionSettled,
                    OriginChangeAction::Notify,
                );
                flow
            };
            complete(&mut surviving(), phase);

            let mut cancelled = surviving();
            cancelled.cancel_at(EVENT);
            assert_eq!(
                cancelled.view().status,
                CalibrationStatus::NeedsRecalibration
            );
            assert_saved_result_untouched(&mut cancelled, EVENT);

            let mut expired = surviving();
            let now = time_out(&mut expired, phase);
            assert!(expired.view().needs_recalibration);
            assert_saved_result_untouched(&mut expired, now);

            let mut flow = surviving();
            observe(
                &mut flow,
                moved(),
                SpaceChangeCause::StandingZeroPoseReset,
                EVENT,
                true,
            );
            assert_space_changed(&flow);
            assert!(flow.view().needs_recalibration);
            // The recalibration episode has already been logged.
            assert!(flow.take_space_change().is_none());
            assert_saved_result_untouched(&mut flow, EVENT);

            let mut flow = connected(policy, transient());
            start_trial(&mut flow, phase, TRIAL_START);
            settle(&mut flow, stable());
            assert_space_changed(&flow);
            assert!(flow.view().needs_recalibration);
            assert_judged_once(
                &mut flow,
                SpaceChangeCause::ConnectionSettled,
                OriginChangeAction::Notify,
            );
            assert_saved_result_untouched(&mut flow, EVENT);
        }
    }
}

// 3.4, item 11 (g): (c)
#[test]
fn notify_and_follow_treat_a_reread_during_a_trial_as_before() {
    for policy in [OriginChangePolicy::Notify, OriginChangePolicy::Follow] {
        for phase in PHASES {
            let mut flow = connected(policy, stable());
            settle(&mut flow, stable());
            let followed = flow.poll_origin_follow(|_| SaveWriteResult {
                finished_at: SETTLED,
                result: Ok(()),
            });
            let follow = policy == OriginChangePolicy::Follow;
            assert_eq!(followed.is_some(), follow);
            flow.take_space_change().unwrap();
            start_trial(&mut flow, phase, SETTLED);
            observe(
                &mut flow,
                stable(),
                SpaceChangeCause::ChaperoneUniverseHasChanged,
                SETTLED + Duration::from_secs(2),
                true,
            );
            assert_running(&flow, phase);
            assert_eq!(flow.view().needs_recalibration, !follow);
            assert_eq!(flow.usable_in_current_space(), follow);
            assert!(flow.take_space_change().is_none());
            assert!(
                flow.poll_origin_follow(|_| panic!("a reread must not be saved again"))
                    .is_none()
            );
        }
    }
}
