use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use openut::calib_attempt::{self, AttemptEnd, AttemptEvent, AttemptTrace, ButtonStart};
use openut::calib_flow::{
    CalibrationFailure, CalibrationFlow, CalibrationFlowConfig, CalibrationHint, CalibrationPair,
    CalibrationStatus, replay_attempt,
};
use openut_space::calib::TimedSample;
use openut_space::fingerprint::SpaceFingerprint;
use openut_space::{AxisMap, Pose, Quat, Vec3};

const TRACKER: u32 = 8;
const OTHER_TRACKER: u32 = 1;
const CONTROLLER: u32 = 5;
const PRESSED_AT: Duration = Duration::from_millis(2_000);
const START: Duration = Duration::from_millis(2_100);
const UNIX_MS: u64 = 1_795_927_800_000;

fn flow(button: bool) -> CalibrationFlow {
    let mut flow = CalibrationFlow::new(CalibrationFlowConfig::default(), AxisMap::IDENTITY, None);
    flow.set_fingerprint(SpaceFingerprint::new(
        1,
        Pose {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        },
        Some([2.5, 3.0]),
    ));
    if button {
        flow.set_button_start_allowed(true, Duration::ZERO);
        flow.set_overlay_visible_at(true, Duration::ZERO, 1);
        flow.observe_button(TRACKER, Duration::from_secs(1), false);
        flow.observe_button(TRACKER, PRESSED_AT, true);
        flow.observe_button(TRACKER, START, false);
        assert!(flow.start_button_at(START, UNIX_MS));
        assert_eq!(
            flow.view().pair,
            Some(CalibrationPair {
                tracker: TRACKER,
                controller: None
            })
        );
    } else {
        assert!(flow.start_at(START, UNIX_MS));
    }
    flow
}

fn elapsed(frame: u64) -> Duration {
    Duration::from_nanos(frame * 1_000_000_000 / 30)
}

fn moving_sample(frame: u64) -> TimedSample {
    let elapsed = elapsed(frame);
    let seconds = elapsed.as_secs_f64();
    TimedSample {
        at: START + elapsed,
        // Speed stays above C2's threshold and varies for correlation; a line cannot complete a figure eight.
        pose: Pose {
            position: Vec3::new(0.2 * seconds + 0.02 * seconds * seconds, 0.0, 0.0),
            rotation: Quat::IDENTITY,
        },
    }
}

fn collecting(flow: &CalibrationFlow) -> Option<CalibrationHint> {
    let CalibrationStatus::Collecting { hint, .. } = flow.view().status else {
        panic!("the trial must still be collecting")
    };
    hint
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-synthetic-button-missing-{}-{}",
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

fn assert_saved_replay(trace: &AttemptTrace) {
    let scratch = Scratch::new();
    calib_attempt::write(&scratch.0, trace).unwrap();
    let path = std::fs::read_dir(&scratch.0)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let loaded = calib_attempt::read(&path).unwrap();
    assert_eq!(&loaded, trace);
    let replayed = replay_attempt(&loaded, loaded.config.clone()).unwrap();
    assert_eq!(&replayed.trace, trace);
}

#[test]
fn a_missing_or_stopped_pinned_tracker_shows_apart_without_pairing_with_another_tracker() {
    for one_initial_sample in [false, true] {
        let mut flow = flow(true);
        for frame in 0..=600 {
            let sample = moving_sample(frame);
            flow.add_tracker(OTHER_TRACKER, sample);
            if one_initial_sample && frame == 0 {
                flow.add_tracker(TRACKER, sample);
            }
            assert!(flow.add_controller(CONTROLLER, sample));
            assert!(flow.tick(sample.at, UNIX_MS / 1_000).is_none());
            if frame < 600 {
                assert_eq!(
                    flow.view().pair,
                    Some(CalibrationPair {
                        tracker: TRACKER,
                        controller: None
                    })
                );
                if elapsed(frame) >= Duration::from_secs(2) {
                    assert_eq!(
                        collecting(&flow),
                        Some(CalibrationHint::Apart),
                        "initial sample: {one_initial_sample}, frame {frame}"
                    );
                }
            }
        }
        assert_eq!(
            flow.view().status,
            CalibrationStatus::Failed(CalibrationFailure::Uncorrelated)
        );
        let trace = flow.take_attempts().pop().unwrap().trace;
        assert_eq!(
            trace.end,
            AttemptEnd::Failed(CalibrationFailure::Uncorrelated)
        );
        assert_eq!(
            trace.button_start,
            Some(ButtonStart {
                tracker: 0,
                pressed_at: PRESSED_AT,
                released_at: START
            })
        );
        assert!(trace.diagnostics.as_ref().unwrap().pair.is_none());
        let trackers: Vec<_> = trace
            .events
            .iter()
            .filter_map(|event| match event {
                AttemptEvent::Tracker { device, .. } => Some(*device),
                _ => None,
            })
            .collect();
        assert_eq!(
            trackers,
            if one_initial_sample {
                vec![0]
            } else {
                Vec::new()
            }
        );
        assert_saved_replay(&trace);
    }
}

#[test]
fn the_pinned_tracker_can_return_after_apart_and_pair_only_with_its_controller() {
    let mut flow = flow(true);
    let mut selected = false;
    for frame in 0..=300 {
        let sample = moving_sample(frame);
        flow.add_tracker(OTHER_TRACKER, sample);
        if elapsed(frame) >= Duration::from_secs(3) {
            flow.add_tracker(TRACKER, sample);
        }
        assert!(flow.add_controller(CONTROLLER, sample));
        assert!(flow.tick(sample.at, UNIX_MS / 1_000).is_none());
        let pair = flow.view().pair.unwrap();
        assert_eq!(pair.tracker, TRACKER);
        if let Some(controller) = pair.controller {
            assert_eq!(controller, CONTROLLER);
            selected = true;
        } else {
            assert!(!selected, "an established pinned pair must not switch away");
        }
        if elapsed(frame) >= Duration::from_secs(2) && elapsed(frame) < Duration::from_secs(3) {
            assert_eq!(collecting(&flow), Some(CalibrationHint::Apart));
        }
        if elapsed(frame) >= Duration::from_secs(8) {
            assert!(
                selected,
                "returning tracker must be correlated with the moving controller"
            );
            assert_ne!(collecting(&flow), Some(CalibrationHint::Apart));
        }
    }
    assert!(selected);
    flow.cancel_at(START + Duration::from_secs(10));
    let trace = flow.take_attempts().pop().unwrap().trace;
    let pair = trace.diagnostics.as_ref().unwrap().pair.unwrap();
    assert_eq!((pair.tracker, pair.controller), (0, 0));
    assert_eq!(
        trace.button_start,
        Some(ButtonStart {
            tracker: 0,
            pressed_at: PRESSED_AT,
            released_at: START
        })
    );
    assert_eq!(trace.end, AttemptEnd::Cancelled);
    assert_saved_replay(&trace);
}

#[test]
fn laser_trials_keep_the_recent_tracker_guard_for_apart() {
    for one_initial_sample in [false, true] {
        let mut flow = flow(false);
        for frame in 0..=600 {
            let sample = moving_sample(frame);
            if one_initial_sample && frame == 0 {
                flow.add_tracker(TRACKER, sample);
            }
            assert!(flow.add_controller(CONTROLLER, sample));
            assert!(flow.tick(sample.at, UNIX_MS / 1_000).is_none());
            if frame < 600 && elapsed(frame) >= Duration::from_secs(2) {
                assert_eq!(flow.view().pair, None);
                assert_eq!(collecting(&flow), None);
            }
        }
        assert_eq!(
            flow.view().status,
            CalibrationStatus::Failed(CalibrationFailure::Uncorrelated)
        );
        let trace = flow.take_attempts().pop().unwrap().trace;
        assert_eq!(trace.button_start, None);
    }

    let mut stationary = flow(true);
    for frame in 0..=600 {
        let mut sample = moving_sample(frame);
        sample.pose.position = Vec3::ZERO;
        assert!(stationary.add_controller(CONTROLLER, sample));
        assert!(stationary.tick(sample.at, UNIX_MS / 1_000).is_none());
        if frame < 600 {
            assert_eq!(
                collecting(&stationary),
                None,
                "a missing pin does not replace the controller-motion condition"
            );
            assert_eq!(
                stationary.view().pair,
                Some(CalibrationPair {
                    tracker: TRACKER,
                    controller: None
                })
            );
        }
    }
    assert_eq!(
        stationary.view().status,
        CalibrationStatus::Failed(CalibrationFailure::NoMotion)
    );
}
