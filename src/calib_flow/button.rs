//! Short-press selection on the same clock as calibration and overlay events.

use std::collections::BTreeMap;
use std::time::Duration;

use crate::calib_attempt::ButtonStart;

use super::{CalibrationFailure, CalibrationStatus};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Screen {
    Needed,
    NeedsRecalibration,
    Failed(CalibrationFailure),
    Other,
}

fn screen(status: CalibrationStatus) -> Screen {
    match status {
        CalibrationStatus::Needed => Screen::Needed,
        CalibrationStatus::NeedsRecalibration => Screen::NeedsRecalibration,
        CalibrationStatus::Failed(reason)
            if !matches!(
                reason,
                CalibrationFailure::SpaceUnavailable | CalibrationFailure::SaveFailed
            ) =>
        {
            Screen::Failed(reason)
        }
        _ => Screen::Other,
    }
}

#[derive(Default)]
struct Button {
    value: Option<bool>,
    pressed_at: Option<Duration>,
}

pub(super) struct ButtonStarts {
    screen: Screen,
    state_since: Duration,
    visible_since: Option<Duration>,
    visibility_generation: u64,
    allowed: bool,
    now: Duration,
    buttons: BTreeMap<u32, Button>,
    pending: Option<ButtonStart>,
    ignored: u64,
}

impl Default for ButtonStarts {
    fn default() -> Self {
        Self {
            screen: Screen::Needed,
            state_since: Duration::ZERO,
            visible_since: None,
            visibility_generation: 0,
            allowed: false,
            now: Duration::ZERO,
            buttons: BTreeMap::new(),
            pending: None,
            ignored: 0,
        }
    }
}

impl ButtonStarts {
    pub fn now(&self) -> Duration {
        self.now
    }
    pub fn allowed(&self) -> bool {
        self.allowed
    }
    pub fn generation(&self) -> u64 {
        self.visibility_generation
    }
    pub fn ignored(&self) -> u64 {
        self.ignored
    }
    pub fn available(&self, status: CalibrationStatus) -> bool {
        self.allowed && screen(status) != Screen::Other
    }

    pub fn invalidate(&mut self) {
        for button in self.buttons.values_mut() {
            button.pressed_at = None;
        }
        self.ignored = self
            .ignored
            .saturating_add(u64::from(self.pending.take().is_some()));
    }

    pub fn set_allowed(&mut self, allowed: bool) {
        if self.allowed != allowed {
            self.invalidate();
            self.allowed = allowed;
        }
    }

    pub fn context(&mut self, at: Duration, status: CalibrationStatus) {
        self.now = self.now.max(at);
        let next = screen(status);
        if self.screen != next {
            self.invalidate();
            self.screen = next;
            self.state_since = self.now;
        }
    }

    pub fn visibility(&mut self, visible: bool, at: Duration, generation: u64) {
        if self.visibility_generation != generation || self.visible_since.is_some() != visible {
            let completed = self.pending.take();
            self.invalidate();
            if let Some(start) = completed {
                if start.released_at < at {
                    self.pending = Some(start);
                } else {
                    self.ignored = self.ignored.saturating_add(1);
                }
            }
            self.visibility_generation = generation;
            self.visible_since = visible.then_some(at);
        }
    }

    pub fn observe(&mut self, tracker: u32, at: Duration, pressed: bool) {
        let eligible = self.allowed && self.screen != Screen::Other;
        let button = self.buttons.entry(tracker).or_default();
        let previous = button.value.replace(pressed);
        if previous == Some(pressed) {
            return;
        }
        if pressed {
            button.pressed_at = (previous == Some(false)
                && eligible
                && at > self.state_since
                && self.visible_since.is_some_and(|since| at > since))
            .then_some(at);
            return;
        }
        let start = button.pressed_at.take().filter(|&start| {
            eligible
                && at >= start
                && at - start < Duration::from_secs(1)
                && self.visible_since.is_some_and(|since| start > since)
                && start > self.state_since
        });
        let Some(pressed_at) = start else {
            self.ignored = self.ignored.saturating_add(1);
            return;
        };
        let candidate = ButtonStart {
            tracker,
            pressed_at,
            released_at: at,
        };
        if self
            .pending
            .is_none_or(|old| (at, tracker) < (old.released_at, old.tracker))
        {
            self.ignored = self
                .ignored
                .saturating_add(u64::from(self.pending.is_some()));
            self.pending = Some(candidate);
        } else {
            self.ignored = self.ignored.saturating_add(1);
        }
    }

    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn take(&mut self) -> Option<ButtonStart> {
        self.pending.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_retryable_screens_accept_a_new_short_press() {
        for (status, accepts) in [
            (CalibrationStatus::Needed, true),
            (CalibrationStatus::NeedsRecalibration, true),
            (
                CalibrationStatus::Failed(CalibrationFailure::NoMotion),
                true,
            ),
            (
                CalibrationStatus::Failed(CalibrationFailure::AxisConflict),
                true,
            ),
            (
                CalibrationStatus::Failed(CalibrationFailure::SpaceUnavailable),
                false,
            ),
            (
                CalibrationStatus::Failed(CalibrationFailure::SaveFailed),
                false,
            ),
            (CalibrationStatus::Saving, false),
            (CalibrationStatus::Calibrated, false),
            (
                CalibrationStatus::Completed {
                    position_rms_m: 0.0,
                    sample_count: 10,
                },
                false,
            ),
            (
                CalibrationStatus::Collecting {
                    progress: 0,
                    counting: false,
                    counted_ms: 0,
                    hint: None,
                    remaining_s: 20,
                    pair: None,
                },
                false,
            ),
        ] {
            let mut buttons = ButtonStarts::default();
            buttons.set_allowed(true);
            buttons.context(Duration::from_secs(1), status);
            buttons.visibility(true, Duration::from_secs(1), 1);
            buttons.observe(4, Duration::from_secs(2), false);
            buttons.observe(4, Duration::from_secs(3), true);
            buttons.observe(4, Duration::from_millis(3_500), false);
            assert_eq!(buttons.take().is_some(), accepts, "{status:?}");
        }
    }
}
