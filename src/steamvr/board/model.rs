//! Calibration dashboard content and card emphasis without rendering or I/O.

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
    pub(super) step_labels: &'static [&'static str],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Card {
    pub(super) device: CalibrationDevice,
    pub(super) outlined: bool,
    pub(super) dimmed: bool,
}

const START: &str = "キャリブレーションを始める";
const MOVE: &str = "ゆっくり八の字を描いてください";
const APART: &str = "トラッカーとコントローラーを重ねたまま動かしてください";
const SMALL: &str = "もっと大きく八の字を描いてください";
const RETRY: &str = "もう一度、ゆっくり八の字を描いてください";
const CHECK_POSITION: &str = "ダッシュボードを閉じて、トラッカーの位置を確かめてください";
const HOLD_STEP: &str = "片手で重ねて持つ";
const FIGURE_STEP: &str = "八の字を描く";

#[cfg(test)]
pub(super) fn screen(view: CalibrationView) -> Screen {
    screen_for(view, false)
}

pub(super) fn screen_for(view: CalibrationView, pre_retry: bool) -> Screen {
    let mut screen = Screen {
        mark: Mark::Waiting,
        headline: "キャリブレーション中です",
        action: MOVE,
        center: Center::None,
        button: None,
        side: None,
        highlighted_step: None,
        step_labels: step_labels(),
    };
    match view.status {
        CalibrationStatus::Needed | CalibrationStatus::NeedsRecalibration => {
            screen.headline = if matches!(view.status, CalibrationStatus::Needed) {
                "キャリブレーションが必要です"
            } else {
                "キャリブレーションのやり直しが必要です"
            };
            screen.action = "トラッカー1台とコントローラーを、片手で重ねて持ってください";
            screen.center = Center::Steps;
            screen.button = Some(start_button());
        }
        CalibrationStatus::Collecting { hint, .. } => {
            screen.action = hint_line(hint_name(hint));
            screen.center = Center::Figure;
            screen.side = Some(Button {
                label: "やめる",
                filled: false,
                action: ButtonAction::Cancel,
            });
        }
        CalibrationStatus::Saving => {
            screen.action = "そのまま待ってください";
            screen.center = Center::Progress;
        }
        CalibrationStatus::Completed { .. } => {
            screen.headline = "キャリブレーションが完了しました";
            screen.action = CHECK_POSITION;
            match completion(view) {
                Completion::Ready => {
                    screen.mark = Mark::Ok;
                    screen.headline = "準備ができました";
                }
                Completion::Waiting => {
                    screen.action =
                        "線で囲んだトラッカーを、カメラを外向きにして、胸の前に持ってください";
                }
                Completion::Fault => {
                    screen.action =
                        "線で囲んだトラッカーの案内を、メインウィンドウで確かめてください";
                }
                Completion::Unknown => {}
            }
            screen.side = Some(Button {
                label: "完了",
                filled: true,
                action: ButtonAction::Finish,
            });
        }
        CalibrationStatus::Calibrated => {
            screen.headline = "キャリブレーション済みです";
            screen.action = "位置がずれたら、やり直してください";
            match completion(view) {
                Completion::Ready => screen.mark = Mark::Ok,
                Completion::Waiting => {
                    screen.action =
                        "線で囲んだトラッカーを、カメラを外向きにして、胸の前に持ってください"
                }
                Completion::Fault => {
                    screen.action =
                        "線で囲んだトラッカーの案内を、メインウィンドウで確かめてください"
                }
                Completion::Unknown => {}
            }
            screen.side = Some(restart_button());
            if pre_retry {
                screen.mark = Mark::Waiting;
                screen.headline = "キャリブレーションをやり直します";
                screen.action = "トラッカー1台とコントローラーを、片手で重ねて持ってください";
                screen.center = Center::Steps;
                screen.button = Some(start_button());
                screen.side = Some(Button {
                    label: "戻る",
                    filled: false,
                    action: ButtonAction::Back,
                });
            }
        }
        CalibrationStatus::Failed(reason) => {
            return failure(failure_name(reason), view.has_calibration);
        }
    }
    screen
}

fn start_button() -> Button {
    Button {
        label: START,
        filled: true,
        action: ButtonAction::Start,
    }
}

fn restart_button() -> Button {
    Button {
        label: "やり直す",
        filled: false,
        action: ButtonAction::Retry,
    }
}

fn step_labels() -> &'static [&'static str] {
    &[HOLD_STEP, FIGURE_STEP]
}

/// Unrecognised or absent names deliberately use the approved retry guidance.
pub(super) fn failure(reason: Option<&str>, has_calibration: bool) -> Screen {
    let mut screen = Screen {
        mark: Mark::Fault,
        headline: "キャリブレーションできませんでした",
        action: RETRY,
        center: Center::Steps,
        button: Some(start_button()),
        side: None,
        highlighted_step: None,
        step_labels: step_labels(),
    };
    match reason {
        Some("NoMotion") => {
            screen.action = MOVE;
        }
        Some("Small") => {
            screen.action = SMALL;
        }
        Some("Uncorrelated" | "ScaleOutOfRange") => {
            screen.action = APART;
        }
        Some("GripSlipped") => {
            screen.action = "トラッカーとコントローラーがずれないように持ってください";
        }
        Some("AxisMismatch") => screen.action = "もう一度やり直してください",
        Some("AxisConflict") => {
            screen.action = "もう一度やり直して、また失敗したら、問題を報告してください";
        }
        Some("SpaceChanged") => {
            screen.action = "プレイエリアを変えずに、もう一度やり直してください";
        }
        Some("SpaceUnavailable") => {
            screen.action = "SteamVRを再起動してください";
            screen.center = Center::None;
        }
        Some("SaveFailed") => {
            screen.headline = "結果を保存できませんでした";
            screen.action = if has_calibration {
                "前の結果を使っています。空き容量を確かめて、もう一度保存してください"
            } else {
                "空き容量を確かめて、もう一度保存してください"
            };
            screen.center = Center::None;
            screen.button = None;
            screen.side = Some(Button {
                label: "もう一度保存する",
                filled: true,
                action: ButtonAction::RetrySave,
            });
        }
        _ => {}
    }
    let highlighted_label = match reason {
        Some("NoMotion" | "Small") => Some(FIGURE_STEP),
        Some("Uncorrelated" | "ScaleOutOfRange" | "GripSlipped") => Some(HOLD_STEP),
        _ => None,
    };
    screen.highlighted_step = highlighted_label
        .and_then(|label| screen.step_labels.iter().position(|step| *step == label));
    screen
}

pub(super) fn hint_line(hint: Option<&str>) -> &'static str {
    match hint {
        Some("Small") => SMALL,
        Some("Apart") => APART,
        _ => MOVE,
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
    if view.start.is_none() && view.devices == Default::default() {
        return Vec::new();
    }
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
