//! Convert every state-machine update into the three setup audio cues.

#[cfg(any(windows, test))]
use openut_runtime::setup::{AreaOutcome, SetupView};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetupCue {
    Mark(u8),
    AreaDone,
    AreaStarted,
}

#[cfg(any(windows, test))]
pub(super) fn emit(before: SetupView, after: SetupView, mut play: impl FnMut(SetupCue)) {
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
        emit(idle, start, |cue| cues.push(cue));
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
            emit(previous, view, |cue| cues.push(cue));
            emit(view, view, |cue| cues.push(cue));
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
        emit(start, halfway, |cue| cues.push(cue));
        assert_eq!(cues, (1..=4).map(SetupCue::Mark).collect::<Vec<_>>());

        scanner.tick(Duration::from_secs(1));
        let finished = snapshot(&scanner, false);
        assert_eq!(finished.marks, [2; 4]);
        cues.clear();
        emit(halfway, finished, |cue| cues.push(cue));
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
        emit(finished, next, |cue| cues.push(cue));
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
        emit(previous, after, |cue| cues.push(cue));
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
        emit(after, next, |cue| cues.push(cue));
        assert_eq!(cues, [SetupCue::AreaStarted]);
    }
}
