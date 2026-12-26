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

pub(in crate::ui) const TITLE: &str = "トラッカーのセットアップ";
pub(in crate::ui) const STEPS: [&str; 6] = [
    "トラッカーを選ぶ",
    "静止させる",
    "中心を決める",
    "低い位置",
    "高い位置",
    "結果と保存",
];

const WAIT: &str = "このまま|待ってください";
const RETRY: &str = "もう一度|セットアップしてください";
const TRACKER_RETRY: &str = "トラッカーの電源を入れてから、やり直してください";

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
    pub(in crate::ui) fn label(self) -> &'static str {
        match self {
            Self::Cancel => "取り消す",
            Self::Close => "閉じる",
            Self::Retry => "やり直す",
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
    pub(in crate::ui) detail: Option<&'static str>,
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

    fn status(mut self, mark: Mark, detail: &'static str, buttons: &'static [Button]) -> Self {
        self.mark = mark;
        self.detail = Some(detail);
        self.buttons = buttons;
        self
    }
}

pub(in crate::ui) fn present(view: &SetupView, host_name: Option<&str>) -> Option<Screen> {
    if view.stage == Stage::Idle {
        return None;
    }
    let (mut screen, step) = if let Some(reason) = view.failure {
        (failed(reason, host_name), StepState::Stopped)
    } else if view.cancelled {
        (cancelled(view.start_sent), StepState::Stopped)
    } else {
        let screen = running(view);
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

fn running(view: &SetupView) -> Screen {
    let mut screen = match view.stage {
        Stage::Identify => {
            let mut screen = Screen::new(
                "緑に|点滅している|トラッカーを|1つ|持って、|電源ボタンを|押してください",
                Picture::Identify,
            );
            screen.detail = Some("ボタンを|押すと、|いまの|トラッカーマップは|消えます");
            screen
        }
        Stage::Starting => Screen::new(
            "トラッカーを|コンピューターに|向けて、|動かさずに|持ってください",
            Picture::HoldStill,
        ),
        Stage::Center => {
            let mut screen =
                Screen::new("部屋の中心で、|電源ボタンを押してください", Picture::Center);
            screen.detail = Some("胸の高さで、|トラッカーを|コンピューターに|向けてください");
            screen
        }
        Stage::LowIntro => intro(
            "しゃがんで、|トラッカーを|コンピューターに|向けてください",
            Picture::Lower,
            0,
        ),
        Stage::HighIntro => intro(
            "立ち上がって、|トラッカーを|コンピューターに|向けてください",
            Picture::Raise,
            4,
        ),
        Stage::LowScan | Stage::HighScan => scan(view),
        Stage::Refining => Screen::new("スキャンが|終わりました", Picture::Room),
        Stage::Result => Screen::new("スキャンが|終わりました", Picture::Result),
        Stage::Saving => {
            let mut screen = Screen::new("トラッカーマップを|保存しています", Picture::Result);
            screen.mark = Mark::Busy;
            screen
        }
        Stage::Done => Screen::new("トラッカーマップを|保存しました", Picture::Result).status(
            Mark::Ok,
            "SteamVRの|ダッシュボードで、|OpenUTを|開いて、|キャリブレーションしてください",
            CLOSE,
        ),
        Stage::SaveUnconfirmed if view.saving == Some(Saving::Unknown) => {
            Screen::new("保存できたかを|確かめられませんでした", Picture::Result).status(
                Mark::Fault,
                "トラッキングが|始まらなければ、|もう一度|セットアップしてください",
                RESTART,
            )
        }
        Stage::SaveUnconfirmed => Screen::new("保存できたかを|確かめています", Picture::Result)
            .status(Mark::Wait, WAIT, WAIT_CLOSE),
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
        (Stage::Center, SetupHint::HoldLevel) => Some("まっすぐ|持ってください"),
        (
            Stage::Center | Stage::LowIntro | Stage::LowScan | Stage::HighIntro | Stage::HighScan,
            SetupHint::TrackingLost,
        ) => Some("トラッカーのカメラを|部屋に向けてください"),
        (Stage::LowScan | Stage::HighScan, SetupHint::MoveSlowly) => {
            Some("ゆっくり|動かしてください")
        }
        _ => None,
    });
    screen.lost = tracking_lost(view);
    if screen.lost {
        screen.heading = "トラッカーが|位置を|見失いました".into();
        screen.detail =
            Some("胸の高さで、|トラッカーを|コンピューターに|向けて、|動かさずに持ってください");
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

fn scan(view: &SetupView) -> Screen {
    let area = view.area.map(|area| area.index).filter(|index| *index < 8);
    let done = view.area_done && !view.next_area_started;
    let next = area.filter(|area| area % 4 != 3).map(|area| area + 1);
    let (cue, heading) = match (done, next.is_some()) {
        (true, true) => (ScanCue::TurnRight, "右へ|90度|向きを|変えてください"),
        (true, false) => (ScanCue::AreaFinished, "スキャンが|終わりました"),
        (false, _) => (
            ScanCue::Swing,
            "トラッカーを|上、|下、|左、|右に|振ってください",
        ),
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

fn cancelled(start_sent: StartSent) -> Screen {
    match start_sent {
        StartSent::Maybe => Screen::new("トラッカーマップが|ありません", Picture::Fault).status(
            Mark::Fault,
            RETRY,
            RESTART,
        ),
        StartSent::Pending => Screen::new(
            "トラッカーマップが|残っているかを|確かめています",
            Picture::Wait,
        )
        .status(Mark::Wait, WAIT, WAIT_CANCELLED),
        StartSent::NotYet | StartSent::No => {
            let mut screen = Screen::new("トラッカーマップは、|始める前のままです", Picture::None);
            screen.buttons = CANCELLED_KEPT;
            screen
        }
    }
}

fn failed(reason: Failure, host_name: Option<&str>) -> Screen {
    // The other texts of this screen are still Japanese in every language.
    let language = Language::Ja;
    let (heading, detail) = match reason {
        Failure::HostDisconnected => (
            host_name.map_or_else(
                || Cow::Borrowed("トラッカーの|接続が|切れました"),
                |name| {
                    Cow::Owned(format!(
                        "{}の|接続が|切れました",
                        name.replacen('（', "|（", 1)
                    ))
                },
            ),
            RETRY,
        ),
        Failure::HubRunning | Failure::HubAppeared => (
            "VIVE Hubが|起動したので、|セットアップを|止めました".into(),
            "VIVE Hubを終了してから、|OpenUTを再起動してください",
        ),
        Failure::CaptureOverflow => (
            "ドングルとの|通信に|問題が起きたので、|セットアップを|止めました".into(),
            blocked(language, Failure::CaptureOverflow).detail,
        ),
        Failure::Conflict(_) | Failure::AttachedTrackers => {
            let notice = blocked(language, reason);
            (notice.heading.into(), notice.detail)
        }
        Failure::DongleRemoved | Failure::DongleStopped => (
            "ドングルが|外れたので、|セットアップを|止めました".into(),
            "ドングルをPCに接続し、|OpenUTを再起動してください",
        ),
        Failure::NotTracking => (
            "トラッカーが|位置を|出せませんでした".into(),
            "トラッカーの|カメラを|部屋に|向けて、|もう一度やり直してください",
        ),
        Failure::TrackingNotRecovered => ("トラッカーが|位置を|取り戻せませんでした".into(), RETRY),
        Failure::TimedOut => ("セットアップが|時間内に|終わりませんでした".into(), RETRY),
        Failure::SaveFailed => ("トラッカーマップを|保存できませんでした".into(), RETRY),
        Failure::MapQualityLow => (
            "スキャンが|足りないので、|トラッカーマップを|保存しませんでした".into(),
            RETRY,
        ),
        Failure::MapQualityMissing => (
            "トラッカーマップの|品質を|確認できなかったので、|保存しませんでした".into(),
            RETRY,
        ),
        Failure::SendingDisabled | Failure::NoTrackers => (
            "セットアップを|完了できませんでした".into(),
            if reason == Failure::NoTrackers {
                TRACKER_RETRY
            } else {
                RETRY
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

/// Why the setup does not start, worded for the frame that draws the dialog.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::ui) struct Blocked {
    pub(in crate::ui) heading: &'static str,
    pub(in crate::ui) detail: &'static str,
}

pub(in crate::ui) fn blocked(language: Language, reason: Failure) -> Blocked {
    let (heading, detail) = match reason {
        Failure::Conflict(running) => text::operation_running(language, running),
        Failure::DongleStopped => text::dongle_stopped(language),
        Failure::AttachedTrackers => (
            "OpenUTの起動前につながったトラッカーがあります",
            "トラッカーの電源を入れ直してから、やり直してください",
        ),
        Failure::HubRunning => text::hub_running(language),
        Failure::HubAppeared => text::hub_started(language),
        Failure::CaptureOverflow => text::dongle_fault(language),
        Failure::DongleRemoved => text::dongle_missing(language),
        Failure::NoTrackers => ("トラッカーが接続されていません", TRACKER_RETRY),
        _ => ("セットアップを開始できませんでした", RETRY),
    };
    Blocked { heading, detail }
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
    view: &SetupView,
    failed_tracker: Option<&str>,
    restart: Option<Failure>,
) -> Option<Screen> {
    // These screens describe the map outcome; a later send stop must not erase it.
    if view.cancelled
        || matches!(view.stage, Stage::Done | Stage::SaveUnconfirmed)
        || view.failure == Some(Failure::SaveFailed)
    {
        return present(view, failed_tracker);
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
        return present(&stopped, failed_tracker);
    }
    let mut screen = present(view, failed_tracker)?;
    if let Some(reason) = restart.filter(|_| view.failure.is_some()) {
        screen.detail = Some(blocked(Language::Ja, restart_required(reason)).detail);
    }
    Some(screen)
}

pub(in crate::ui) fn quality_label(quality: AreaQuality) -> &'static str {
    match quality {
        AreaQuality::Good => "良好",
        AreaQuality::Fair => "普通",
        AreaQuality::Poor => "悪い",
        AreaQuality::Unknown => "分からない",
    }
}
