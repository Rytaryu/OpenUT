//! Convert setup updates into effects and carry playback commands to the mixer.

use std::time::Duration;

#[cfg(test)]
mod replay_tests;

#[cfg(any(windows, test))]
use openut_runtime::setup::{AreaOutcome, SetupView, Stage};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetupCue {
    Mark(u8),
    AreaDone,
    AreaStarted,
    TrackingLost,
    TrackingRestored,
}

/// A command on the setup audio channel. Speech points into an embedded clip;
/// the caller decides which language and line to send.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetupAudioCue {
    Effect(SetupCue),
    Say { wav: &'static [u8], wait: Duration },
    Hush,
}

#[cfg(any(windows, test))]
#[derive(Default)]
pub(super) struct SetupCues {
    lost_at_ms: Option<u64>,
    restored_at_ms: Option<u64>,
}

#[cfg(any(windows, test))]
impl SetupCues {
    pub(super) fn emit(
        &mut self,
        at_ms: u64,
        before: SetupView,
        after: SetupView,
        mut play: impl FnMut(SetupCue),
    ) {
        if after.failure.is_none()
            && !after.cancelled
            && matches!(
                after.stage,
                Stage::Center
                    | Stage::LowIntro
                    | Stage::LowScan
                    | Stage::HighIntro
                    | Stage::HighScan
            )
        {
            let change = match (before.lost.is_some(), after.lost.is_some()) {
                (false, true) => Some((SetupCue::TrackingLost, &mut self.lost_at_ms)),
                (true, false) if !after.next_area_started => {
                    Some((SetupCue::TrackingRestored, &mut self.restored_at_ms))
                }
                _ => None,
            };
            if let Some((cue, last)) = change
                && last.is_none_or(|last| at_ms.saturating_sub(last) >= 3_000)
            {
                play(cue);
                // Suppressed transitions leave the last emitted time unchanged.
                *last = Some(at_ms);
            }
        }
        emit_progress(before, after, play);
    }
}

#[cfg(any(windows, test))]
fn emit_progress(before: SetupView, after: SetupView, mut play: impl FnMut(SetupCue)) {
    if after.next_area_started {
        play(SetupCue::AreaStarted);
    }
    let Some(area) = after.area else { return };
    let count = |view: SetupView| view.marks.into_iter().map(u16::from).sum::<u16>();
    let previous = if before.area == Some(area) {
        count(before)
    } else {
        0
    };
    for mark in (previous + 1)..=count(after).min(7) {
        play(SetupCue::Mark(mark as u8));
    }

    let index = usize::from(area.index);
    if before.areas.get(index) == Some(&AreaOutcome::Todo)
        && after.areas.get(index) == Some(&AreaOutcome::Done)
    {
        play(SetupCue::AreaDone);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use openut_runtime::setup::scan::{
        ProgressMode, ScanConfig, ScanHeight, ScanSettings, Scanner,
    };
    use openut_runtime::setup::{Setup, SetupArea, SetupConfig, Stage};

    use super::*;

    fn tracking_view() -> SetupView {
        SetupView {
            stage: Stage::LowScan,
            ..Setup::new(SetupConfig::default()).view()
        }
    }

    fn lost(mut view: SetupView, present: bool) -> SetupView {
        view.lost = present.then_some(openut_runtime::setup::SetupLost {
            elapsed_s: 0,
            remaining_s: 20,
        });
        view
    }

    #[test]
    fn simultaneous_recovery_and_area_start_play_only_the_area_sound() {
        let mut cues = SetupCues::default();
        let ready = tracking_view();
        let missing = lost(ready, true);
        let started = SetupView {
            next_area_started: true,
            ..ready
        };
        let mut played = Vec::new();
        cues.emit(1_000, missing, started, |cue| played.push(cue));
        assert_eq!(played, [SetupCue::AreaStarted]);
        assert_eq!(cues.restored_at_ms, None);
    }

    #[test]
    fn recovery_before_a_separate_area_start_keeps_both_sounds() {
        let mut cues = SetupCues::default();
        let ready = tracking_view();
        let missing = lost(ready, true);
        let started = SetupView {
            next_area_started: true,
            ..ready
        };
        let mut played = Vec::new();
        cues.emit(1_000, missing, ready, |cue| played.push(cue));
        cues.emit(1_001, ready, started, |cue| played.push(cue));
        assert_eq!(played, [SetupCue::TrackingRestored, SetupCue::AreaStarted]);
    }

    #[test]
    fn recovery_omitted_for_an_area_start_preserves_the_last_audible_recovery_time() {
        let mut cues = SetupCues::default();
        let ready = tracking_view();
        let missing = lost(ready, true);
        let started = SetupView {
            next_area_started: true,
            ..ready
        };
        let mut played = Vec::new();
        for (at, before, after) in [
            (1_000, ready, missing),
            (1_100, missing, ready),
            (2_000, ready, missing),
            // Recovery would pass its rate limit, but the area cue replaces it.
            (4_100, missing, started),
            (4_101, started, missing),
            (4_102, missing, ready),
        ] {
            cues.emit(at, before, after, |cue| played.push((at, cue)));
        }
        assert_eq!(
            played,
            [
                (1_000, SetupCue::TrackingLost),
                (1_100, SetupCue::TrackingRestored),
                (4_100, SetupCue::AreaStarted),
                (4_101, SetupCue::TrackingLost),
                (4_102, SetupCue::TrackingRestored),
            ]
        );
    }

    #[test]
    fn tracking_cues_follow_every_runtime_snapshot_without_waiting_for_a_repaint() {
        let mut cues = SetupCues::default();
        let ready = tracking_view();
        let transient = SetupView {
            hint: Some(openut_runtime::setup::SetupHint::TrackingLost),
            ..ready
        };
        let missing = lost(transient, true);
        let later = SetupView {
            lost: Some(openut_runtime::setup::SetupLost {
                elapsed_s: 9,
                remaining_s: 11,
            }),
            ..missing
        };
        let recovered = SetupView {
            stage: Stage::HighIntro,
            ..ready
        };
        let mut played = Vec::new();
        // No UI consumes these intermediate updates. A brief hint alone is silent.
        for (at, before, after) in [
            (100, ready, transient),
            (500, transient, missing),
            (700, missing, missing),
            (9_500, missing, later),
            (9_600, later, recovered),
            (9_700, recovered, recovered),
        ] {
            cues.emit(at, before, after, |cue| played.push((at, cue)));
        }
        assert_eq!(
            played,
            [
                (500, SetupCue::TrackingLost),
                (9_600, SetupCue::TrackingRestored),
            ]
        );
    }

    #[test]
    fn each_tracking_sound_has_its_own_three_second_limit_and_suppression_keeps_the_clock() {
        let mut cues = SetupCues::default();
        let mut previous = tracking_view();
        let mut played = Vec::new();
        for (at, missing) in [
            (1_000, true),
            (1_100, false),
            (2_000, true),
            (2_100, false),
            (3_999, true),
            (4_000, false),
            (4_000, true),
            (4_099, false),
            (4_099, true),
            (4_100, false),
        ] {
            let after = lost(previous, missing);
            cues.emit(at, previous, after, |cue| played.push((at, cue)));
            previous = after;
        }
        assert_eq!(
            played,
            [
                (1_000, SetupCue::TrackingLost),
                (1_100, SetupCue::TrackingRestored),
                (4_000, SetupCue::TrackingLost),
                (4_100, SetupCue::TrackingRestored),
            ]
        );
        // The tracking limit does not rate-limit ordinary success cues.
        let mut area = SetupView {
            area: Some(SetupArea {
                index: 0,
                height: ScanHeight::Low,
                wall: 0,
            }),
            next_area_started: true,
            ..previous
        };
        played.clear();
        cues.emit(4_101, previous, area, |cue| played.push((4_101, cue)));
        let before = area;
        area.next_area_started = false;
        area.marks[0] = 1;
        cues.emit(4_102, before, area, |cue| played.push((4_102, cue)));
        assert_eq!(
            played,
            [(4_101, SetupCue::AreaStarted), (4_102, SetupCue::Mark(1)),]
        );
    }

    #[test]
    fn stopping_cancelling_and_leaving_the_tracking_stages_never_play_recovery() {
        use openut_runtime::setup::Failure;
        let stages = [
            Stage::Center,
            Stage::LowIntro,
            Stage::LowScan,
            Stage::HighIntro,
            Stage::HighScan,
        ];
        for stage in stages {
            let ready = SetupView {
                stage,
                ..tracking_view()
            };
            let missing = lost(ready, true);
            let mut cues = SetupCues::default();
            let mut played = Vec::new();
            cues.emit(0, ready, missing, |cue| played.push(cue));
            assert_eq!(played, [SetupCue::TrackingLost]);
            for stopped in [
                SetupView {
                    failure: Some(Failure::TrackingNotRecovered),
                    ..ready
                },
                SetupView {
                    cancelled: true,
                    ..ready
                },
            ] {
                played.clear();
                cues.emit(100, missing, stopped, |cue| played.push(cue));
                assert!(played.is_empty());
                cues.emit(200, ready, lost(stopped, true), |cue| played.push(cue));
                assert!(played.is_empty());
            }
            for stage in [
                Stage::Idle,
                Stage::Identify,
                Stage::Starting,
                Stage::Refining,
                Stage::Result,
                Stage::Saving,
                Stage::Done,
                Stage::SaveUnconfirmed,
            ] {
                played.clear();
                let outside = SetupView { stage, ..ready };
                cues.emit(100, missing, outside, |cue| played.push(cue));
                cues.emit(200, outside, lost(outside, true), |cue| played.push(cue));
                assert!(played.is_empty());
            }
        }
    }

    #[test]
    fn a_new_attempt_does_not_reset_the_tracking_sound_limit() {
        let mut cues = SetupCues::default();
        let ready = tracking_view();
        let missing = lost(ready, true);
        let stopped = SetupView {
            cancelled: true,
            ..ready
        };
        let mut played = Vec::new();
        for (at, before, after) in [
            (1_000, ready, missing),
            (1_100, missing, stopped),
            (2_000, ready, missing),
            (2_100, missing, stopped),
            (3_999, ready, missing),
            (3_999, missing, stopped),
            (4_000, ready, missing),
        ] {
            cues.emit(at, before, after, |cue| played.push((at, cue)));
        }
        assert_eq!(
            played,
            [
                (1_000, SetupCue::TrackingLost),
                (4_000, SetupCue::TrackingLost)
            ]
        );
    }

    #[test]
    fn scans_play_each_success_and_only_once_at_area_completion() {
        let idle = Setup::new(SetupConfig::default()).view();
        let start = SetupView {
            stage: Stage::LowScan,
            area: Some(SetupArea {
                index: 0,
                height: ScanHeight::Low,
                wall: 0,
            }),
            next_area_started: true,
            ..idle
        };
        let mut cues = Vec::new();
        emit_progress(idle, start, |cue| cues.push(cue));
        let mut view = SetupView {
            next_area_started: false,
            ..start
        };
        for mark in 0..8 {
            let previous = view;
            view.marks[mark / 2] += 1;
            if mark == 7 {
                view.areas[0] = AreaOutcome::Done;
                view.area_done = true;
            }
            emit_progress(previous, view, |cue| cues.push(cue));
            emit_progress(view, view, |cue| cues.push(cue));
        }
        let expected = [SetupCue::AreaStarted]
            .into_iter()
            .chain((1..=7).map(SetupCue::Mark))
            .chain([SetupCue::AreaDone])
            .collect::<Vec<_>>();
        assert_eq!(cues, expected);
    }

    #[test]
    fn timer_plays_all_marks_in_order_including_when_the_area_finishes() {
        let config = ScanConfig::try_from(ScanSettings {
            progress: ProgressMode::Timer,
            area_timer: Duration::from_secs(1),
            ..ScanSettings::default()
        })
        .unwrap();
        let mut scanner = Scanner::new(config, None).unwrap();
        assert!(scanner.start_height(ScanHeight::Low, Duration::ZERO));
        let idle = Setup::new(SetupConfig::default()).view();
        let snapshot = |scanner: &Scanner, next_area_started| {
            let view = scanner.view().unwrap();
            SetupView {
                stage: Stage::LowScan,
                area: Some(SetupArea {
                    index: view.area,
                    height: ScanHeight::Low,
                    wall: view.area,
                }),
                areas: scanner.outcomes(),
                marks: view.marks,
                area_done: view.area_done,
                next_area_started,
                ..idle
            }
        };

        let start = snapshot(&scanner, true);
        scanner.tick(Duration::from_millis(500));
        let halfway = snapshot(&scanner, false);
        assert_eq!(halfway.marks, [1; 4]);
        let mut cues = Vec::new();
        emit_progress(start, halfway, |cue| cues.push(cue));
        assert_eq!(cues, (1..=4).map(SetupCue::Mark).collect::<Vec<_>>());

        scanner.tick(Duration::from_secs(1));
        let finished = snapshot(&scanner, false);
        assert_eq!(finished.marks, [2; 4]);
        cues.clear();
        emit_progress(halfway, finished, |cue| cues.push(cue));
        assert_eq!(
            cues,
            [
                SetupCue::Mark(5),
                SetupCue::Mark(6),
                SetupCue::Mark(7),
                SetupCue::AreaDone,
            ],
        );

        let update = scanner.tick(Duration::from_millis(1_500));
        let next = snapshot(&scanner, update.next_area_started);
        cues.clear();
        emit_progress(finished, next, |cue| cues.push(cue));
        assert_eq!(
            cues,
            [
                SetupCue::AreaStarted,
                SetupCue::Mark(1),
                SetupCue::Mark(2),
                SetupCue::Mark(3),
                SetupCue::Mark(4),
            ],
        );
    }

    #[test]
    fn timeout_skips_success_and_the_next_area_still_plays() {
        let mut previous = Setup::new(SetupConfig::default()).view();
        previous.area = Some(SetupArea {
            index: 3,
            height: ScanHeight::Low,
            wall: 3,
        });
        previous.marks = [1, 0, 2, 0];
        let mut after = previous;
        after.areas[3] = AreaOutcome::TimedOut;
        after.area_done = true;
        let mut cues = Vec::new();
        emit_progress(previous, after, |cue| cues.push(cue));
        let next = SetupView {
            area: Some(SetupArea {
                index: 4,
                height: ScanHeight::High,
                wall: 0,
            }),
            marks: [0; 4],
            area_done: false,
            next_area_started: true,
            ..after
        };
        emit_progress(after, next, |cue| cues.push(cue));
        assert_eq!(cues, [SetupCue::AreaStarted]);
    }
}
