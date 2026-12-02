use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use openut::calib_attempt::{self, AttemptEnd, AttemptEvent, ButtonStart};
use openut::calib_flow::{
    CalibrationFailure, CalibrationFlow, CalibrationFlowConfig, CalibrationPair, CalibrationRecord,
    CalibrationStart, CalibrationStatus, replay_attempt,
};
use openut_space::calib::TimedSample;
use openut_space::fingerprint::SpaceFingerprint;
use openut_space::{AxisMap, Calibration, Pose, Quat, Vec3};

const TRACKER: u32 = 17;
const UNIX_MS: u64 = 1_795_927_800_000;

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

fn fingerprint(universe: u64) -> SpaceFingerprint {
    SpaceFingerprint::new(
        universe,
        Pose {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        },
        Some([2.5, 3.0]),
    )
    .unwrap()
}

fn ready(saved: bool) -> CalibrationFlow {
    let record = saved.then(|| CalibrationRecord {
        axis_map: AxisMap::IDENTITY,
        calibration: Calibration::IDENTITY,
        position_rms_m: 0.003,
        sample_count: 100,
        offset_ms: 0,
        created_at_unix_s: UNIX_MS / 1_000,
        fingerprint: fingerprint(1),
    });
    let mut flow =
        CalibrationFlow::new(CalibrationFlowConfig::default(), AxisMap::IDENTITY, record);
    flow.set_fingerprint_at(Some(fingerprint(1)), Duration::ZERO);
    flow.set_button_start_allowed(true, Duration::ZERO);
    flow.set_overlay_visible_at(true, Duration::ZERO, 1);
    flow
}

fn failed(saved: bool) -> CalibrationFlow {
    let mut flow = ready(saved);
    assert!(flow.start(Duration::ZERO));
    assert!(flow.tick(ms(20_000), UNIX_MS / 1_000).is_none());
    assert_eq!(
        flow.view().status,
        CalibrationStatus::Failed(CalibrationFailure::NoMotion)
    );
    flow.take_attempts();
    flow
}

fn press(flow: &mut CalibrationFlow, tracker: u32, start_ms: u64) {
    flow.observe_button(tracker, ms(start_ms - 1), false);
    flow.observe_button(tracker, ms(start_ms), true);
}

fn selected(flow: &CalibrationFlow, tracker: u32, release: Duration) {
    assert_eq!(
        flow.view().pair,
        Some(CalibrationPair {
            tracker,
            controller: None
        })
    );
    assert_eq!(*flow.collection_window().unwrap().start(), release);
    assert!(flow.is_collecting());
}

#[derive(Clone, Copy, Debug)]
enum Barrier {
    FailureDuringPress,
    ShowDuringPress,
    PressAtShow,
    PressAtFailure,
    HideAndShowDuringPress,
    DroppedHideAndShowDuringPress,
    SpaceChangedDuringPress,
    HiddenAtRelease,
    ValidAfterFailure,
}

#[test]
fn presses_must_start_strictly_after_the_current_screen_and_visibility_boundaries() {
    for case in [
        Barrier::FailureDuringPress,
        Barrier::ShowDuringPress,
        Barrier::PressAtShow,
        Barrier::PressAtFailure,
        Barrier::HideAndShowDuringPress,
        Barrier::DroppedHideAndShowDuringPress,
        Barrier::SpaceChangedDuringPress,
        Barrier::HiddenAtRelease,
        Barrier::ValidAfterFailure,
    ] {
        let mut flow = if matches!(case, Barrier::FailureDuringPress) {
            let mut flow = ready(false);
            assert!(flow.start(Duration::ZERO));
            flow
        } else {
            failed(matches!(case, Barrier::SpaceChangedDuringPress))
        };
        let release_ms = match case {
            Barrier::FailureDuringPress => {
                press(&mut flow, TRACKER, 19_900);
                flow.tick(ms(20_000), UNIX_MS / 1_000);
                20_200
            }
            Barrier::ShowDuringPress => {
                flow.set_overlay_visible_at(false, ms(20_100), 2);
                press(&mut flow, TRACKER, 20_200);
                flow.set_overlay_visible_at(true, ms(20_400), 3);
                20_700
            }
            Barrier::PressAtShow => {
                flow.set_overlay_visible_at(true, ms(21_000), 3);
                press(&mut flow, TRACKER, 21_000);
                21_500
            }
            Barrier::PressAtFailure => {
                flow.observe_button(TRACKER, ms(20_000), false);
                flow.observe_button(TRACKER, ms(20_000), true);
                20_500
            }
            _ => {
                press(&mut flow, TRACKER, 21_000);
                match case {
                    Barrier::HideAndShowDuringPress => {
                        flow.set_overlay_visible_at(false, ms(21_100), 2);
                        flow.set_overlay_visible_at(true, ms(21_200), 3);
                    }
                    Barrier::DroppedHideAndShowDuringPress => {
                        // Only the retained post-queue-overflow snapshot reaches the flow.
                        flow.set_overlay_visible_at(true, ms(21_200), 3);
                    }
                    Barrier::SpaceChangedDuringPress => {
                        flow.set_fingerprint_at(Some(fingerprint(2)), ms(21_200));
                        assert!(flow.view().needs_recalibration);
                    }
                    Barrier::HiddenAtRelease => flow.set_overlay_visible_at(false, ms(21_200), 2),
                    Barrier::ValidAfterFailure => {}
                    _ => unreachable!(),
                }
                21_500
            }
        };
        let ignored = flow.ignored_button_releases();
        flow.observe_button(TRACKER, ms(release_ms), false);
        let expected = matches!(case, Barrier::ValidAfterFailure);
        assert_eq!(
            flow.start_button_at(ms(release_ms), UNIX_MS),
            expected,
            "{case:?}"
        );
        assert_eq!(
            flow.ignored_button_releases(),
            ignored + u64::from(!expected),
            "{case:?}"
        );
        if expected {
            selected(&flow, TRACKER, ms(release_ms));
        } else {
            assert!(!flow.is_collecting(), "{case:?}");
        }
    }

    for (name, release_ms, visibility, latest, expected, fresh_after_fallback) in [
        (
            "release before hide",
            3,
            vec![(false, ms(4))],
            (false, ms(4), 2),
            true,
            false,
        ),
        (
            "release and hide at the same instant",
            3,
            vec![(false, ms(3))],
            (false, ms(3), 2),
            false,
            false,
        ),
        (
            "held across hide and show",
            5,
            vec![(false, ms(3)), (true, ms(4))],
            (true, ms(4), 3),
            false,
            false,
        ),
        (
            "missing visibility transitions",
            3,
            Vec::new(),
            (true, ms(4), 3),
            false,
            true,
        ),
    ] {
        let mut flow = ready(false);
        flow.apply_button_updates(
            vec![
                (TRACKER, ms(1), false),
                (TRACKER, ms(2), true),
                (TRACKER, ms(release_ms), false),
            ],
            visibility,
            latest,
        );
        assert_eq!(flow.start_button_at(ms(5), UNIX_MS), expected, "{name}");
        if expected {
            selected(&flow, TRACKER, ms(3));
        }
        if fresh_after_fallback {
            flow.apply_button_updates(
                vec![(TRACKER, ms(5), true), (TRACKER, ms(6), false)],
                Vec::new(),
                latest,
            );
            assert!(flow.start_button_at(ms(7), UNIX_MS));
            selected(&flow, TRACKER, ms(6));
        }
    }
}

#[test]
fn observed_edges_and_short_press_length_use_the_first_pressed_value() {
    type PressCase<'a> = (&'a str, &'a [(u64, bool)], bool);
    let cases: &[PressCase<'_>] = &[
        ("release without press", &[(2_500, false)], false),
        (
            "initial held button",
            &[(2_000, true), (2_500, false)],
            false,
        ),
        (
            "repeated initial held button",
            &[(2_000, true), (2_200, true), (2_500, false)],
            false,
        ),
        (
            "0.99 seconds",
            &[(1_000, false), (2_000, true), (2_990, false)],
            true,
        ),
        (
            "one second",
            &[(1_000, false), (2_000, true), (3_000, false)],
            false,
        ),
        (
            "repeated true stays short",
            &[(1_000, false), (2_000, true), (2_700, true), (2_990, false)],
            true,
        ),
        (
            "repeated true cannot shorten a long press",
            &[(1_000, false), (2_000, true), (2_800, true), (3_100, false)],
            false,
        ),
    ];
    for &(name, observations, expected) in cases {
        let mut flow = ready(false);
        let (&(release_ms, released), earlier) = observations.split_last().unwrap();
        assert!(!released);
        for &(at, pressed) in earlier {
            flow.observe_button(TRACKER, ms(at), pressed);
        }
        let ignored = flow.ignored_button_releases();
        flow.observe_button(TRACKER, ms(release_ms), false);
        assert_eq!(
            flow.start_button_at(ms(release_ms), UNIX_MS),
            expected,
            "{name}"
        );
        assert_eq!(
            flow.ignored_button_releases(),
            ignored + u64::from(!expected),
            "{name}"
        );
        if expected {
            selected(&flow, TRACKER, ms(release_ms));
            flow.cancel_at(ms(release_ms + 1));
            let trace = flow.take_attempts().pop().unwrap().trace;
            assert_eq!(
                trace.button_start,
                Some(ButtonStart {
                    tracker: 0,
                    pressed_at: ms(2_000),
                    released_at: ms(release_ms),
                }),
                "{name}"
            );
        }
    }
}

#[test]
fn permission_changes_block_held_presses_and_one_tick_selects_the_earliest_release_then_device() {
    for enabled_again in [false, true] {
        let mut flow = ready(false);
        press(&mut flow, TRACKER, 2_000);
        flow.set_button_start_allowed(false, ms(2_100));
        assert_eq!(flow.view().start, Some(CalibrationStart::LaserOnly));
        if enabled_again {
            flow.set_button_start_allowed(true, ms(2_200));
        }
        flow.observe_button(TRACKER, ms(2_500), false);
        assert!(!flow.start_button_at(ms(2_500), UNIX_MS));
    }
    let mut blocked = ready(false);
    blocked.set_button_start_allowed(false, ms(1_000));
    press(&mut blocked, TRACKER, 2_000);
    blocked.observe_button(TRACKER, ms(2_500), false);
    assert!(!blocked.start_button_at(ms(2_500), UNIX_MS));

    let mut queued_while_blocked = ready(false);
    queued_while_blocked.observe_button(TRACKER, ms(1_000), false);
    queued_while_blocked.set_button_start_allowed(false, ms(1_500));
    queued_while_blocked.observe_button(TRACKER, ms(2_000), true);
    queued_while_blocked.set_button_start_allowed(true, ms(2_100));
    queued_while_blocked.observe_button(TRACKER, ms(2_200), true);
    queued_while_blocked.observe_button(TRACKER, ms(2_500), false);
    assert!(!queued_while_blocked.start_button_at(ms(2_500), UNIX_MS));
    queued_while_blocked.observe_button(TRACKER, ms(2_600), true);
    queued_while_blocked.observe_button(TRACKER, ms(2_990), false);
    assert!(queued_while_blocked.start_button_at(ms(2_990), UNIX_MS));
    selected(&queued_while_blocked, TRACKER, ms(2_990));

    let mut flow = ready(false);
    for tracker in [9, 4, 2] {
        press(&mut flow, tracker, 2_000);
    }
    let ignored = flow.ignored_button_releases();
    for (tracker, release_ms) in [(9, 2_500), (4, 2_400), (2, 2_400)] {
        flow.observe_button(tracker, ms(release_ms), false);
    }
    assert!(flow.start_button_at(ms(3_000), UNIX_MS));
    selected(&flow, 2, ms(2_400));
    assert_eq!(flow.ignored_button_releases(), ignored + 2);
    assert!(!flow.start_button_at(ms(3_000), UNIX_MS));
    press(&mut flow, 9, 3_100);
    flow.observe_button(9, ms(3_500), false);
    assert!(!flow.start_button_at(ms(3_500), UNIX_MS));
    selected(&flow, 2, ms(2_400));
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-synthetic-calib-button-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sample(at: Duration, x: f64) -> TimedSample {
    TimedSample {
        at,
        pose: Pose {
            position: Vec3::new(x, 0.0, 0.0),
            rotation: Quat::IDENTITY,
        },
    }
}

#[test]
fn a_button_trial_pins_its_tracker_through_recording_and_replay_and_a_laser_trial_does_not() {
    let mut flow = ready(false);
    press(&mut flow, TRACKER, 2_000);
    flow.observe_button(TRACKER, ms(2_500), false);
    assert!(flow.start_button_at(ms(2_500), UNIX_MS));
    selected(&flow, TRACKER, ms(2_500));
    flow.add_tracker(5, sample(ms(2_600), 91.0));
    flow.add_tracker(TRACKER, sample(ms(2_600), 0.2));
    assert!(flow.add_controller(41, sample(ms(2_600), 0.2)));
    flow.tick(ms(2_700), UNIX_MS / 1_000);
    flow.cancel_at(ms(3_000));
    let trace = flow.take_attempts().pop().unwrap().trace;
    assert_eq!(trace.end, AttemptEnd::Cancelled);
    assert_eq!(
        trace.button_start,
        Some(ButtonStart {
            tracker: 0,
            pressed_at: ms(2_000),
            released_at: ms(2_500)
        })
    );
    let trackers: Vec<_> = trace
        .events
        .iter()
        .filter_map(|event| match event {
            AttemptEvent::Tracker { device, sample } => Some((*device, *sample)),
            _ => None,
        })
        .collect();
    assert_eq!(trackers, [(0, sample(ms(100), 0.2))]);

    let scratch = Scratch::new();
    calib_attempt::write(&scratch.0, &trace).unwrap();
    let path = std::fs::read_dir(&scratch.0)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let loaded = calib_attempt::read(&path).unwrap();
    assert_eq!(loaded, trace);
    let replayed = replay_attempt(&loaded, loaded.config.clone()).unwrap();
    assert_eq!(replayed.trace, trace);

    flow.set_button_start_allowed(false, ms(3_500));
    assert!(flow.start_at(ms(4_000), UNIX_MS + 4_000));
    assert_eq!(flow.view().pair, None);
    flow.add_tracker(5, sample(ms(4_100), 0.1));
    flow.add_tracker(TRACKER, sample(ms(4_100), 0.2));
    flow.cancel_at(ms(4_500));
    let laser = flow.take_attempts().pop().unwrap().trace;
    assert_eq!(laser.button_start, None);
    assert_eq!(
        laser
            .events
            .iter()
            .filter(|event| matches!(event, AttemptEvent::Tracker { .. }))
            .count(),
        2
    );
}
