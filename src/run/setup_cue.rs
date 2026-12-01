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
    let completed = before
        .areas
        .iter()
        .zip(after.areas)
        .any(|(old, new)| *old == AreaOutcome::Todo && new == AreaOutcome::Done);
    if completed {
        play(SetupCue::AreaDone);
    } else if after.area.is_some() && before.area == after.area && !after.area_done {
        let count = |view: SetupView| view.marks.into_iter().map(u16::from).sum::<u16>();
        if let next @ 1..=7 = count(after)
            && next > count(before)
        {
            play(SetupCue::Mark(next as u8));
        }
    }
    if after.next_area_started {
        play(SetupCue::AreaStarted);
    }
}

#[cfg(test)]
mod tests {
    use openut_runtime::setup::scan::ScanHeight;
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
