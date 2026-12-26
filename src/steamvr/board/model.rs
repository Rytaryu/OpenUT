//! Calibration dashboard content and card emphasis without rendering or I/O.

use crate::language::Language;
use crate::text::{calibration, common};

use crate::calib_flow::devices::{
    CalibrationDevice, CalibrationDeviceKind, CalibrationDeviceState,
};
use crate::calib_flow::{
    CalibrationFailure, CalibrationHint, CalibrationPair, CalibrationStatus, CalibrationView,
};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Mark {
    Ok,
    Waiting,
    Fault,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Center {
    None,
    Steps,
    Figure,
    Progress,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ButtonAction {
    Start,
    Cancel,
    RetrySave,
    Finish,
    Retry,
    Back,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Button {
    pub(super) label: &'static str,
    pub(super) filled: bool,
    pub(super) action: ButtonAction,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Screen {
    pub(super) mark: Mark,
    pub(super) headline: &'static str,
    pub(super) action: &'static str,
    pub(super) center: Center,
    pub(super) button: Option<Button>,
    pub(super) side: Option<Button>,
    pub(super) highlighted_step: Option<usize>,
    pub(super) step_labels: [&'static str; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Card {
    pub(super) device: CalibrationDevice,
    pub(super) outlined: bool,
    pub(super) dimmed: bool,
}

#[cfg(test)]
const START: &str = calibration::start(Language::Ja);
#[cfg(test)]
const MOVE: &str = calibration::move_figure_eight(Language::Ja);
#[cfg(test)]
const APART: &str = calibration::keep_together(Language::Ja);
#[cfg(test)]
const SMALL: &str = calibration::move_larger(Language::Ja);
#[cfg(test)]
const CHECK_POSITION: &str = calibration::check_position(Language::Ja);

#[cfg(test)]
pub(super) fn screen(language: Language, view: CalibrationView) -> Screen {
    screen_for(language, view, false)
}

pub(super) fn screen_for(language: Language, view: CalibrationView, pre_retry: bool) -> Screen {
    let mut screen = Screen {
        mark: Mark::Waiting,
        headline: calibration::running(language),
        action: calibration::move_figure_eight(language),
        center: Center::None,
        button: None,
        side: None,
        highlighted_step: None,
        step_labels: step_labels(language),
    };
    match view.status {
        CalibrationStatus::Needed | CalibrationStatus::NeedsRecalibration => {
            screen.headline = if matches!(view.status, CalibrationStatus::Needed) {
                calibration::needed(language)
            } else {
                calibration::recalibration_needed(language)
            };
            screen.action = calibration::hold_together(language);
            screen.center = Center::Steps;
            screen.button = Some(start_button(language));
        }
        CalibrationStatus::Collecting { hint, .. } => {
            screen.action = hint_line(language, hint_name(hint));
            screen.center = Center::Figure;
            screen.side = Some(Button {
                label: common::stop(language),
                filled: false,
                action: ButtonAction::Cancel,
            });
        }
        CalibrationStatus::Saving => {
            screen.action = calibration::wait(language);
            screen.center = Center::Progress;
        }
        CalibrationStatus::Completed { .. } => {
            screen.headline = calibration::completed(language);
            screen.action = calibration::check_position(language);
            match completion(view) {
                Completion::Ready => {
                    screen.mark = Mark::Ok;
                    screen.headline = calibration::ready(language);
                }
                Completion::Waiting => {
                    screen.action = calibration::show_outlined_cameras(language);
                }
                Completion::Fault => {
                    screen.action = calibration::check_outlined_tracker(language);
                }
                Completion::Unknown => {}
            }
            screen.side = Some(Button {
                label: common::done(language),
                filled: true,
                action: ButtonAction::Finish,
            });
        }
        CalibrationStatus::Calibrated => {
            screen.headline = calibration::calibrated(language);
            screen.action = calibration::retry_if_offset(language);
            match completion(view) {
                Completion::Ready => screen.mark = Mark::Ok,
                Completion::Waiting => screen.action = calibration::show_outlined_cameras(language),
                Completion::Fault => screen.action = calibration::check_outlined_tracker(language),
                Completion::Unknown => {}
            }
            screen.side = Some(restart_button(language));
            if pre_retry {
                screen.mark = Mark::Waiting;
                screen.headline = calibration::retrying(language);
                screen.action = calibration::hold_together(language);
                screen.center = Center::Steps;
                screen.button = Some(start_button(language));
                screen.side = Some(Button {
                    label: common::back(language),
                    filled: false,
                    action: ButtonAction::Back,
                });
            }
        }
        CalibrationStatus::Failed(reason) => {
            return failure(language, failure_name(reason), view.has_calibration);
        }
    }
    screen
}

fn start_button(language: Language) -> Button {
    Button {
        label: calibration::start(language),
        filled: true,
        action: ButtonAction::Start,
    }
}

fn restart_button(language: Language) -> Button {
    Button {
        label: common::retry(language),
        filled: false,
        action: ButtonAction::Retry,
    }
}

fn step_labels(language: Language) -> [&'static str; 2] {
    [
        calibration::hold_step(language),
        calibration::figure_step(language),
    ]
}

/// Unrecognised or absent names deliberately use the approved retry guidance.
pub(super) fn failure(language: Language, reason: Option<&str>, has_calibration: bool) -> Screen {
    let mut screen = Screen {
        mark: Mark::Fault,
        headline: calibration::failed(language),
        action: calibration::retry_slowly(language),
        center: Center::Steps,
        button: Some(start_button(language)),
        side: None,
        highlighted_step: None,
        step_labels: step_labels(language),
    };
    match reason {
        Some("NoMotion") => {
            screen.action = calibration::move_figure_eight(language);
        }
        Some("Small") => {
            screen.action = calibration::move_larger(language);
        }
        Some("Uncorrelated" | "ScaleOutOfRange") => {
            screen.action = calibration::keep_together(language);
        }
        Some("GripSlipped") => {
            screen.action = calibration::grip_slipped(language);
        }
        Some("AxisMismatch") => screen.action = calibration::retry_again(language),
        Some("AxisConflict") => {
            screen.action = calibration::retry_and_report(language);
        }
        Some("SpaceChanged") => {
            screen.action = calibration::keep_play_area(language);
        }
        Some("SpaceUnavailable") => {
            screen.action = calibration::restart_steamvr(language);
            screen.center = Center::None;
        }
        Some("SaveFailed") => {
            screen.headline = calibration::save_failed(language);
            screen.action = if has_calibration {
                calibration::save_again_using_previous(language)
            } else {
                calibration::save_again(language)
            };
            screen.center = Center::None;
            screen.button = None;
            screen.side = Some(Button {
                label: calibration::retry_save(language),
                filled: true,
                action: ButtonAction::RetrySave,
            });
        }
        _ => {}
    }
    screen.highlighted_step = match reason {
        Some("NoMotion" | "Small") => Some(1),
        Some("Uncorrelated" | "ScaleOutOfRange" | "GripSlipped") => Some(0),
        _ => None,
    };
    screen
}

pub(super) fn hint_line(language: Language, hint: Option<&str>) -> &'static str {
    match hint {
        Some("Small") => calibration::move_larger(language),
        Some("Apart") => calibration::keep_together(language),
        _ => calibration::move_figure_eight(language),
    }
}

fn hint_name(hint: Option<CalibrationHint>) -> Option<&'static str> {
    #[allow(unreachable_patterns)]
    // New flow hints keep the ordinary line until their UI is specified.
    match hint {
        Some(CalibrationHint::Small) => Some("Small"),
        Some(CalibrationHint::Apart) => Some("Apart"),
        _ => None,
    }
}

fn failure_name(reason: CalibrationFailure) -> Option<&'static str> {
    #[allow(unreachable_patterns)]
    // Future flow reasons must render a retry, never block the dashboard.
    match reason {
        CalibrationFailure::NoMotion => Some("NoMotion"),
        CalibrationFailure::Small => Some("Small"),
        CalibrationFailure::Uncorrelated => Some("Uncorrelated"),
        CalibrationFailure::GripSlipped => Some("GripSlipped"),
        CalibrationFailure::AxisMismatch => Some("AxisMismatch"),
        CalibrationFailure::AxisConflict => Some("AxisConflict"),
        CalibrationFailure::ScaleOutOfRange => Some("ScaleOutOfRange"),
        CalibrationFailure::SpaceUnavailable => Some("SpaceUnavailable"),
        CalibrationFailure::SpaceChanged => Some("SpaceChanged"),
        CalibrationFailure::SaveFailed => Some("SaveFailed"),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Completion {
    Ready,
    Waiting,
    Fault,
    Unknown,
}

fn completion(view: CalibrationView) -> Completion {
    let connected: Vec<_> = view
        .devices
        .trackers
        .iter()
        .flatten()
        .filter(|card| card.state != CalibrationDeviceState::Disconnected)
        .collect();
    if connected.is_empty() {
        Completion::Unknown
    } else if connected
        .iter()
        .any(|card| card.state == CalibrationDeviceState::Waiting)
    {
        Completion::Waiting
    } else if connected
        .iter()
        .any(|card| card.state == CalibrationDeviceState::Fault)
    {
        Completion::Fault
    } else if connected
        .iter()
        .all(|card| card.state == CalibrationDeviceState::Tracking)
    {
        Completion::Ready
    } else {
        Completion::Unknown
    }
}

#[cfg(test)]
pub(super) fn cards(view: CalibrationView) -> Vec<Card> {
    cards_for(view, false)
}

pub(super) fn cards_for(view: CalibrationView, pre_retry: bool) -> Vec<Card> {
    let pre_retry = pre_retry && matches!(view.status, CalibrationStatus::Calibrated);
    let mut cards: Vec<_> = view
        .devices
        .controllers
        .iter()
        .chain(view.devices.trackers.iter().flatten())
        .map(|&device| Card {
            device,
            outlined: false,
            dimmed: false,
        })
        .collect();
    match view.status {
        CalibrationStatus::Collecting { pair, .. } => {
            outline_pair(&mut cards, view.pair.or(pair));
        }
        CalibrationStatus::Saving => outline_pair(&mut cards, view.pair),
        CalibrationStatus::Completed { .. } | CalibrationStatus::Calibrated if !pre_retry => {
            let target = match completion(view) {
                Completion::Waiting => Some(CalibrationDeviceState::Waiting),
                Completion::Fault => Some(CalibrationDeviceState::Fault),
                _ => None,
            };
            if let Some(target) = target {
                for card in &mut cards {
                    card.outlined = card.device.kind == CalibrationDeviceKind::Tracker
                        && card.device.state == target;
                    card.dimmed = !card.outlined;
                }
            }
        }
        _ => {}
    }
    cards
}

fn outline_pair(cards: &mut [Card], pair: Option<CalibrationPair>) {
    let Some(pair) = pair else { return };
    if !cards.iter().any(|card| {
        card.device.kind == CalibrationDeviceKind::Tracker && card.device.id == Some(pair.tracker)
    }) {
        return;
    }
    let controller_present = pair.controller.is_some_and(|controller| {
        cards.iter().any(|card| {
            card.device.kind != CalibrationDeviceKind::Tracker && card.device.id == Some(controller)
        })
    });
    for card in cards {
        if card.device.kind == CalibrationDeviceKind::Tracker {
            card.outlined = card.device.id == Some(pair.tracker);
            card.dimmed = !card.outlined;
        } else if controller_present {
            card.outlined = card.device.id == pair.controller;
            card.dimmed = !card.outlined;
        }
    }
}
