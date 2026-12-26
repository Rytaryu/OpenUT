//! Projects the setup runtime snapshot into the instructions and controls on screen.

use std::borrow::Cow;

use openut::language::Language;
use openut::text;
use openut_runtime::setup::scan::{Aim, AreaQuality};
use openut_runtime::setup::{Failure, Saving, SetupHint, SetupView, Stage, StartSent};
use openut_space::Quat;

#[cfg(test)]
mod replay_tests;
#[cfg(test)]
mod tests;

/// The runtime has already expressed this rotation in the current area's axes.
pub(super) fn scan_model_orientation(aim: Option<Aim>, orientation: Option<Quat>) -> Quat {
    aim.and(orientation).unwrap_or(Quat::IDENTITY)
}

pub(in crate::ui) fn title(language: Language) -> &'static str {
    text::common::setup(language)
}
pub(in crate::ui) fn step_labels(language: Language) -> [&'static str; 6] {
    [
        text::setup::step_tracker(language),
        text::setup::step_still(language),
        text::setup::step_center(language),
        text::setup::step_low(language),
        text::setup::step_high(language),
        text::setup::step_result(language),
    ]
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::ui) enum StepState {
    Upcoming,
    Current,
    Done,
    Stopped,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::ui) enum Mark {
    None,
    Wait,
    Busy,
    Ok,
    Fault,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::ui) enum Picture {
    None,
    Identify,
    HoldStill,
    Center,
    Lower,
    Raise,
    Scan(ScanCue),
    Room,
    Result,
    Fault,
    Wait,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::ui) enum ScanCue {
    Swing,
    TurnRight,
    AreaFinished,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::ui) struct Room {
    pub(in crate::ui) current: Option<u8>,
    pub(in crate::ui) next: Option<u8>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::ui) enum Action {
    Cancel,
    Close,
    Retry,
}

impl Action {
    pub(in crate::ui) fn label(self, language: Language) -> &'static str {
        match self {
            Self::Cancel => text::setup::cancel(language),
            Self::Close => text::common::close(language),
            Self::Retry => text::common::retry(language),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::ui) struct Button {
    pub(in crate::ui) action: Action,
    pub(in crate::ui) filled: bool,
}

impl Button {
    const fn outline(action: Action) -> Self {
        Self {
            action,
            filled: false,
        }
    }

    const fn filled(action: Action) -> Self {
        Self {
            action,
            filled: true,
        }
    }
}

const CANCEL: &[Button] = &[Button::outline(Action::Cancel)];
const CLOSE: &[Button] = &[Button::filled(Action::Close)];
const WAIT_CLOSE: &[Button] = &[Button::outline(Action::Close)];
const WAIT_CANCELLED: &[Button] = &[
    Button::outline(Action::Close),
    Button::outline(Action::Retry),
];
const CANCELLED_KEPT: &[Button] = &[
    Button::filled(Action::Close),
    Button::outline(Action::Retry),
];
const RESTART: &[Button] = &[
    Button::outline(Action::Close),
    Button::filled(Action::Retry),
];

#[derive(Debug, PartialEq)]
pub(in crate::ui) struct Screen {
    pub(in crate::ui) steps: [StepState; 6],
    pub(in crate::ui) heading: Cow<'static, str>,
    pub(in crate::ui) detail: Option<Cow<'static, str>>,
    pub(in crate::ui) hint: Option<&'static str>,
    pub(in crate::ui) mark: Mark,
    pub(in crate::ui) picture: Picture,
    pub(in crate::ui) room: Option<Room>,
    pub(in crate::ui) lost: bool,
    pub(in crate::ui) buttons: &'static [Button],
    pub(in crate::ui) escape: Option<Action>,
    pub(in crate::ui) focus: Option<Action>,
}

impl Screen {
    fn new(heading: impl Into<Cow<'static, str>>, picture: Picture) -> Self {
        Self {
            steps: [StepState::Upcoming; 6],
            heading: heading.into(),
            detail: None,
            hint: None,
            mark: Mark::None,
            picture,
            room: None,
            lost: false,
            buttons: &[],
            escape: None,
            focus: None,
        }
    }

    fn status(
        mut self,
        mark: Mark,
        detail: impl Into<Cow<'static, str>>,
        buttons: &'static [Button],
    ) -> Self {
        self.mark = mark;
        self.detail = Some(detail.into());
        self.buttons = buttons;
        self
    }
}

pub(in crate::ui) fn present(
    language: Language,
    view: &SetupView,
    host_name: Option<&str>,
) -> Option<Screen> {
    if view.stage == Stage::Idle {
        return None;
    }
    let (mut screen, step) = if let Some(reason) = view.failure {
        (failed(language, reason, host_name), StepState::Stopped)
    } else if view.cancelled {
        (cancelled(language, view.start_sent), StepState::Stopped)
    } else {
        let screen = running(language, view);
        let step = match (view.stage, view.saving) {
            (Stage::Done, _) => StepState::Done,
            (Stage::SaveUnconfirmed, Some(Saving::Unknown)) => StepState::Stopped,
            _ => StepState::Current,
        };
        (screen, step)
    };
    screen.steps = std::array::from_fn(|index| match (index + 1).cmp(&usize::from(view.step)) {
        std::cmp::Ordering::Less => StepState::Done,
        std::cmp::Ordering::Equal => step,
        std::cmp::Ordering::Greater => StepState::Upcoming,
    });
    screen.focus = screen
        .buttons
        .iter()
        .find(|button| button.filled)
        .map(|button| button.action);
    screen.escape = screen
        .buttons
        .iter()
        .find(|button| {
            button.action == Action::Close
                || (view.stage == Stage::Identify && button.action == Action::Cancel)
        })
        .map(|button| button.action);
    Some(screen)
}

pub(in crate::ui) fn tracking_lost(view: &SetupView) -> bool {
    view.lost.is_some()
        && view.failure.is_none()
        && !view.cancelled
        && matches!(
            view.stage,
            Stage::Center | Stage::LowIntro | Stage::LowScan | Stage::HighIntro | Stage::HighScan
        )
}

fn running(language: Language, view: &SetupView) -> Screen {
    let mut screen = match view.stage {
        Stage::Identify => {
            let mut screen =
                Screen::new(text::setup::identify_tracker(language), Picture::Identify);
            screen.detail = Some(text::setup::replace_existing_map(language).into());
            screen
        }
        Stage::Starting => Screen::new(
            text::setup::hold_tracker_still(language),
            Picture::HoldStill,
        ),
        Stage::Center => {
            let mut screen =
                Screen::new(text::setup::select_room_center(language), Picture::Center);
            screen.detail = Some(text::setup::hold_at_chest(language).into());
            screen
        }
        Stage::LowIntro => intro(text::setup::crouch(language), Picture::Lower, 0),
        Stage::HighIntro => intro(text::setup::stand_up(language), Picture::Raise, 4),
        Stage::LowScan | Stage::HighScan => scan(language, view),
        Stage::Refining => Screen::new(text::setup::scan_finished(language), Picture::Room),
        Stage::Result => Screen::new(text::setup::scan_finished(language), Picture::Result),
        Stage::Saving => {
            let mut screen = Screen::new(text::setup::saving_map(language), Picture::Result);
            screen.mark = Mark::Busy;
            screen
        }
        Stage::Done => Screen::new(text::setup::map_saved(language), Picture::Result).status(
            Mark::Ok,
            text::setup::calibrate_in_dashboard(language),
            CLOSE,
        ),
        Stage::SaveUnconfirmed if view.saving == Some(Saving::Unknown) => Screen::new(
            text::setup::save_could_not_be_confirmed(language),
            Picture::Result,
        )
        .status(
            Mark::Fault,
            text::setup::retry_if_tracking_does_not_start(language),
            RESTART,
        ),
        Stage::SaveUnconfirmed => Screen::new(
            text::setup::confirming_save(language),
            Picture::Result,
        )
        .status(Mark::Wait, text::setup::wait(language), WAIT_CLOSE),
        Stage::Idle => Screen::new("", Picture::None),
    };
    if view.can_cancel
        && !matches!(
            view.stage,
            Stage::Idle | Stage::Saving | Stage::Done | Stage::SaveUnconfirmed
        )
    {
        screen.buttons = CANCEL;
    }
    screen.hint = view.hint.and_then(|hint| match (view.stage, hint) {
        (Stage::Center, SetupHint::HoldLevel) => Some(text::setup::hold_level(language)),
        (
            Stage::Center | Stage::LowIntro | Stage::LowScan | Stage::HighIntro | Stage::HighScan,
            SetupHint::TrackingLost,
        ) => Some(text::setup::point_camera_into_room(language)),
        (Stage::LowScan | Stage::HighScan, SetupHint::MoveSlowly) => {
            Some(text::setup::move_slowly(language))
        }
        _ => None,
    });
    screen.lost = tracking_lost(view);
    if screen.lost {
        screen.heading = text::setup::tracking_lost(language).into();
        screen.detail = Some(text::setup::hold_still_to_recover(language).into());
        screen.mark = Mark::Fault;
        screen.hint = None;
    }
    screen
}

fn intro(heading: &'static str, picture: Picture, next: u8) -> Screen {
    let mut screen = Screen::new(heading, picture);
    screen.room = Some(Room {
        current: None,
        next: Some(next),
    });
    screen
}

fn scan(language: Language, view: &SetupView) -> Screen {
    let area = view.area.map(|area| area.index).filter(|index| *index < 8);
    let done = view.area_done && !view.next_area_started;
    let next = area.filter(|area| area % 4 != 3).map(|area| area + 1);
    let (cue, heading) = match (done, next.is_some()) {
        (true, true) => (ScanCue::TurnRight, text::setup::turn_right(language)),
        (true, false) => (ScanCue::AreaFinished, text::setup::scan_finished(language)),
        (false, _) => (ScanCue::Swing, text::setup::swing_tracker(language)),
    };
    let mut screen = Screen::new(heading, Picture::Scan(cue));
    screen.room = Some(if done {
        Room {
            current: None,
            next,
        }
    } else {
        Room {
            current: area,
            next: None,
        }
    });
    screen
}

fn cancelled(language: Language, start_sent: StartSent) -> Screen {
    match start_sent {
        StartSent::Maybe => Screen::new(text::setup::map_absent(language), Picture::Fault).status(
            Mark::Fault,
            text::setup::retry_setup(language),
            RESTART,
        ),
        StartSent::Pending => Screen::new(
            text::setup::checking_previous_map(language),
            Picture::Wait,
        )
        .status(Mark::Wait, text::setup::wait(language), WAIT_CANCELLED),
        StartSent::NotYet | StartSent::No => {
            let mut screen = Screen::new(text::setup::map_unchanged(language), Picture::None);
            screen.buttons = CANCELLED_KEPT;
            screen
        }
    }
}

fn failed(language: Language, reason: Failure, host_name: Option<&str>) -> Screen {
    let (heading, detail): (Cow<'static, str>, Cow<'static, str>) = match reason {
        Failure::HostDisconnected => (
            host_name.map_or_else(
                || text::setup::tracker_disconnected(language).into(),
                |name| {
                    let tracker = if language == Language::Ja {
                        name.replacen('（', "|（", 1)
                    } else {
                        name.to_owned()
                    };
                    disconnected_heading(language, &tracker).into()
                },
            ),
            text::setup::retry_setup(language).into(),
        ),
        Failure::HubRunning | Failure::HubAppeared => (
            text::setup::hub_stopped_setup(language).into(),
            comma_break(language, text::common::quit_hub_and_restart(language)),
        ),
        Failure::CaptureOverflow => (
            text::setup::dongle_fault_stopped_setup(language).into(),
            blocked(language, Failure::CaptureOverflow).detail,
        ),
        Failure::Conflict(_) | Failure::AttachedTrackers => {
            let notice = blocked(language, reason);
            (notice.heading, notice.detail)
        }
        Failure::DongleRemoved | Failure::DongleStopped => (
            text::setup::dongle_removed_stopped_setup(language).into(),
            comma_break(language, text::common::connect_dongle_and_restart(language)),
        ),
        Failure::NotTracking => (
            text::setup::tracker_did_not_track(language).into(),
            text::setup::point_camera_and_retry(language).into(),
        ),
        Failure::TrackingNotRecovered => (
            text::setup::tracking_did_not_recover(language).into(),
            text::setup::retry_setup(language).into(),
        ),
        Failure::TimedOut => (
            text::setup::setup_timed_out(language).into(),
            text::setup::retry_setup(language).into(),
        ),
        Failure::SaveFailed => (
            text::setup::map_save_failed(language).into(),
            text::setup::retry_setup(language).into(),
        ),
        Failure::MapQualityLow => (
            text::setup::not_enough_scan(language).into(),
            text::setup::retry_setup(language).into(),
        ),
        Failure::MapQualityMissing => (
            text::setup::quality_not_confirmed(language).into(),
            text::setup::retry_setup(language).into(),
        ),
        Failure::SendingDisabled | Failure::NoTrackers => (
            text::setup::setup_not_completed(language).into(),
            if reason == Failure::NoTrackers {
                text::setup::retry_after_tracker_power(language).into()
            } else {
                text::setup::retry_setup(language).into()
            },
        ),
    };
    let picture = if reason == Failure::SaveFailed {
        Picture::Result
    } else {
        Picture::Fault
    };
    let buttons = if matches!(
        reason,
        Failure::HubRunning
            | Failure::HubAppeared
            | Failure::CaptureOverflow
            | Failure::DongleRemoved
            | Failure::DongleStopped
            | Failure::Conflict(_)
            | Failure::AttachedTrackers
    ) {
        CLOSE
    } else {
        RESTART
    };
    Screen::new(heading, picture).status(Mark::Fault, detail, buttons)
}

// Setup keeps its approved soft break after the particle, while the notice
// catalog places it before the particle. The sentence itself is shared.
fn disconnected_heading(language: Language, tracker: &str) -> String {
    let text = text::common::connection_lost(language, tracker);
    if let Some(rest) = text.strip_prefix(&format!("{tracker}|"))
        && let Some(first) = rest.chars().next()
    {
        let boundary = first.len_utf8();
        return format!("{tracker}{}|{}", &rest[..boundary], &rest[boundary..]);
    }
    text
}

// Break markers are layout metadata; shared wording remains one catalog item.
fn comma_break(language: Language, text: &'static str) -> Cow<'static, str> {
    if language == Language::Ja {
        text.replace('、', "、|").into()
    } else {
        text.into()
    }
}
fn flat(text: &'static str) -> Cow<'static, str> {
    if text.contains('|') {
        text.replace('|', "").into()
    } else {
        text.into()
    }
}

/// Why the setup does not start, worded for the frame that draws the dialog.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::ui) struct Blocked {
    pub(in crate::ui) heading: Cow<'static, str>,
    pub(in crate::ui) detail: Cow<'static, str>,
}

pub(in crate::ui) fn blocked(language: Language, reason: Failure) -> Blocked {
    let (heading, detail) = match reason {
        Failure::Conflict(running) => text::operation_running(language, running),
        Failure::DongleStopped => text::dongle_stopped(language),
        Failure::AttachedTrackers => (
            text::common::connected_before_start(language),
            text::setup::restart_tracker_and_retry(language),
        ),
        Failure::HubRunning => text::hub_running(language),
        Failure::HubAppeared => text::hub_started(language),
        Failure::CaptureOverflow => text::dongle_fault(language),
        Failure::DongleRemoved => text::dongle_missing(language),
        Failure::NoTrackers => (
            text::setup::no_tracker_connected(language),
            text::setup::retry_after_tracker_power(language),
        ),
        _ => (
            text::setup::setup_could_not_start(language),
            text::setup::retry_setup(language),
        ),
    };
    Blocked {
        heading: flat(heading),
        detail: detail.into(),
    }
}

/// The reason to show when OpenUT has to restart before a setup can start.
pub(in crate::ui) const fn restart_required(reason: Failure) -> Failure {
    match reason {
        Failure::HubRunning => Failure::HubAppeared,
        Failure::DongleRemoved => Failure::DongleStopped,
        _ => reason,
    }
}

pub(in crate::ui) fn present_with_restart(
    language: Language,
    view: &SetupView,
    failed_tracker: Option<&str>,
    restart: Option<Failure>,
) -> Option<Screen> {
    // These screens describe the map outcome; a later send stop must not erase it.
    if view.cancelled
        || matches!(view.stage, Stage::Done | Stage::SaveUnconfirmed)
        || view.failure == Some(Failure::SaveFailed)
    {
        return present(language, view, failed_tracker);
    }
    if let Some(reason) = restart.filter(|reason| {
        view.failure.is_some()
            && matches!(
                reason,
                Failure::HubRunning
                    | Failure::HubAppeared
                    | Failure::CaptureOverflow
                    | Failure::DongleRemoved
                    | Failure::DongleStopped
            )
    }) {
        let mut stopped = *view;
        stopped.failure = Some(reason);
        return present(language, &stopped, failed_tracker);
    }
    let mut screen = present(language, view, failed_tracker)?;
    if let Some(reason) = restart.filter(|_| view.failure.is_some()) {
        screen.detail = Some(blocked(language, restart_required(reason)).detail);
    }
    Some(screen)
}

pub(in crate::ui) fn quality_label(language: Language, quality: AreaQuality) -> &'static str {
    match quality {
        AreaQuality::Good => text::setup::quality_good(language),
        AreaQuality::Fair => text::setup::quality_fair(language),
        AreaQuality::Poor => text::setup::quality_poor(language),
        AreaQuality::Unknown => text::setup::quality_unknown(language),
    }
}
