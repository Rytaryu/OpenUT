//! Presents only the data in the supplied display model.

use openut::notify::{NoticeText, fault_text};
use openut_core::display::{
    CalibrationView, ConnectionAdvice, DeviceRow, DisplayModel, FaultRow, Line, MapView, Overall,
    UserState, WatchHealth,
};
use openut_core::event::Battery;
use openut_core::rules::{RuleId, Step};
use openut_core::state::{Connection, DongleState};
use openut_core::tracker::{HubNumber, Serial};

#[cfg(test)]
mod tests;

pub(super) mod settings;

pub(super) struct TrayView {
    pub(super) overall: Overall,
    pub(super) tooltip: String,
}

pub(super) struct WindowView<'a> {
    pub(super) integrated: bool,
    pub(super) overall: Overall,
    pub(super) line: Option<ActionText>,
    pub(super) notices: Vec<ActionText>,
    pub(super) dongle: StatusValue,
    pub(super) map: StatusValue,
    pub(super) calibration: StatusValue,
    pub(super) devices: Vec<DeviceView<'a>>,
    pub(super) count: Option<String>,
    pub(super) greyed: bool,
    pub(super) pick_folder: bool,
}

pub(super) struct ActionText {
    pub(super) headline: String,
    pub(super) action: Option<String>,
    pub(super) tone: Option<Overall>,
}

pub(super) struct DeviceView<'a> {
    pub(super) name: String,
    pub(super) host: bool,
    pub(super) serial: Option<(&'a str, &'a str)>,
    pub(super) notice_tail: Option<&'a str>,
    pub(super) status: &'static str,
    pub(super) tone: DeviceTone,
    pub(super) connection: Connection,
    pub(super) battery: Option<Battery>,
    pub(super) firmware: Option<&'a str>,
    pub(super) row_advice: Option<ActionText>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum DeviceTone {
    Ok,
    Waiting,
    Fault,
    Standby,
    Disconnected,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct StatusValue {
    pub(super) text: &'static str,
    pub(super) tone: Option<DeviceTone>,
}

impl StatusValue {
    const UNKNOWN: Self = Self {
        text: "—",
        tone: None,
    };

    const fn known(text: &'static str, tone: DeviceTone) -> Self {
        Self {
            text,
            tone: Some(tone),
        }
    }
}

pub(super) fn waiting() -> DisplayModel {
    DisplayModel {
        overall: Overall::Waiting,
        line: None,
        faults: Vec::new(),
        dongle: DongleState::Unknown,
        devices: Vec::new(),
        greyed: false,
        pick_folder: false,
        map: MapView::Unknown,
        calibration: CalibrationView::Unknown,
        connection_advice: None,
        client_wifi_failures: Vec::new(),
    }
}

pub(super) fn overall_name(overall: Overall) -> &'static str {
    match overall {
        Overall::Ok => "正常",
        Overall::Waiting => "待機中",
        Overall::Fault => "異常",
    }
}

pub(super) fn tray(display: &DisplayModel, tracking_wait_s: u64) -> TrayView {
    let overall = visible_overall(display);
    let name = overall_name(overall);
    let description = match display.line.as_ref() {
        Some(Line::Fault(row)) if overall == Overall::Fault && active_fault(row) => {
            fault_text(row, tracking_wait_s).map(|text| text.headline)
        }
        _ => status_action(display.line.as_ref())
            .map(str::to_owned)
            .or_else(|| {
                display
                    .client_wifi_failures
                    .first()
                    .map(|target| client_wifi_text(target, display).headline.replace('|', ""))
            }),
    };
    let tooltip = if let Some(description) = description {
        format!("{name}：{description}")
    } else if let Some(advice) = display
        .connection_advice
        .filter(|_| !panel_occupied(display))
    {
        format!("待機中：{}", advice.headline())
    } else {
        let connected = display
            .devices
            .iter()
            .filter(|row| row.connection != Connection::Disconnected && !row.standby)
            .count();
        if counts_available(display) && connected != 0 && overall != Overall::Fault {
            format!("{name} {}/{connected}", tracking_count(display))
        } else {
            name.to_owned()
        }
    };
    TrayView {
        overall,
        tooltip: limit_tooltip(tooltip),
    }
}

pub(super) fn window(display: &DisplayModel, tracking_wait_s: u64) -> WindowView<'_> {
    window_with_devices(display, tracking_wait_s, false, device)
}

#[cfg(test)]
pub(super) fn trial_window(display: &DisplayModel, tracking_wait_s: u64) -> WindowView<'_> {
    trial_window_with_tail_length(
        display,
        tracking_wait_s,
        trial_serial_tail_length(display, None),
    )
}

#[cfg(any(test, windows))]
pub(super) fn trial_window_with_tail_length(
    display: &DisplayModel,
    tracking_wait_s: u64,
    tail_length: usize,
) -> WindowView<'_> {
    window_with_devices(display, tracking_wait_s, true, |row| {
        trial_device(row, tail_length)
    })
}

#[cfg(any(test, windows))]
pub(super) fn trial_serial_tail_length(
    display: &DisplayModel,
    pairing: Option<&openut_runtime::pairing::PairingView>,
) -> usize {
    openut_core::tracker::serial_tail_length_for_serials(
        display
            .devices
            .iter()
            .filter_map(|row| row.serial.as_ref())
            .chain(pairing.into_iter().flat_map(|view| {
                view.trackers
                    .iter()
                    .filter_map(|tracker| tracker.serial.as_ref())
                    .chain(
                        view.offline
                            .iter()
                            .filter_map(|entry| entry.serial.as_ref()),
                    )
            })),
    )
}

pub(super) fn serial_parts(serial: &Serial, tail_length: usize) -> (&str, &str) {
    let value = serial.0.as_str();
    let split = value
        .char_indices()
        .rev()
        .nth(tail_length.saturating_sub(1))
        .map_or(0, |(index, _)| index);
    value.split_at(split)
}

fn window_with_devices<'a>(
    display: &'a DisplayModel,
    tracking_wait_s: u64,
    integrated: bool,
    device: impl Fn(&'a DeviceRow) -> DeviceView<'a>,
) -> WindowView<'a> {
    let selected = display.line.as_ref().and_then(|line| match line {
        Line::Fault(row) if active_fault(row) => Some(row),
        _ => None,
    });
    let mut line = if let Some(row) = selected {
        format_fault(row, tracking_wait_s)
    } else {
        status_action(display.line.as_ref()).map(|headline| ActionText {
            headline: headline.to_owned(),
            action: None,
            tone: None,
        })
    };
    let shown = selected.and_then(|row| display.faults.iter().position(|fault| fault == row));
    let mut notices: Vec<_> = display
        .faults
        .iter()
        .enumerate()
        .filter(|(index, row)| {
            Some(*index) != shown
                && (active_fault(row) || (row.rule, row.step) == (RuleId::R4, Step::Resolved))
        })
        .filter_map(|(_, row)| format_fault(row, tracking_wait_s))
        .collect();
    for target in &display.client_wifi_failures {
        let failure = client_wifi_text(target, display);
        if line.is_none() {
            line = Some(failure);
        } else {
            notices.push(failure);
        }
    }
    if let Some(advice) = display.connection_advice {
        let advice = format_advice(advice);
        if line.is_none() {
            line = Some(advice);
        } else {
            notices.push(advice);
        }
    }

    WindowView {
        integrated,
        overall: visible_overall(display),
        line,
        notices,
        dongle: match display.dongle {
            DongleState::Connected => StatusValue::known("接続済み", DeviceTone::Ok),
            DongleState::Disconnected => StatusValue::known("未接続", DeviceTone::Disconnected),
            DongleState::Unknown => StatusValue::UNKNOWN,
        },
        map: match display.map {
            MapView::Ready => StatusValue::known("準備完了", DeviceTone::Ok),
            MapView::Needed => StatusValue::known("未作成", DeviceTone::Fault),
            MapView::Creating => StatusValue::known("作成中", DeviceTone::Waiting),
            MapView::Unconfirmed => StatusValue::known("確認中", DeviceTone::Waiting),
            MapView::Unknown => StatusValue::UNKNOWN,
        },
        calibration: match display.calibration {
            CalibrationView::Done => StatusValue::known("校正完了", DeviceTone::Ok),
            CalibrationView::Needed | CalibrationView::NeedsMap => {
                StatusValue::known("必要", DeviceTone::Fault)
            }
            CalibrationView::Unknown => StatusValue::UNKNOWN,
        },
        devices: display
            .devices
            .iter()
            .map(|row| {
                let mut device = device(row);
                device.notice_tail = safe_notice_tail(device.notice_tail, display);
                device
            })
            .collect(),
        count: (counts_available(display) && !display.devices.is_empty()).then(|| {
            format!(
                "現在トラッキング中：{} / {}",
                tracking_count(display),
                display.devices.len()
            )
        }),
        greyed: display.greyed,
        pick_folder: display.pick_folder,
    }
}

fn client_wifi_name(target: &openut_core::tracker::TrackerLabel, display: &DisplayModel) -> String {
    safe_notice_tail(target.serial_tail.as_deref(), display).map_or_else(
        || "トラッカー".to_owned(),
        |tail| format!("トラッカー（…{tail}）"),
    )
}

fn client_wifi_text(
    target: &openut_core::tracker::TrackerLabel,
    display: &DisplayModel,
) -> ActionText {
    ActionText {
        headline: format!(
            "{}が|ほかの|トラッカーと|つながりません",
            client_wifi_name(target, display)
        ),
        action: Some("電源を|入れ直してください".to_owned()),
        tone: Some(Overall::Fault),
    }
}

fn panel_occupied(display: &DisplayModel) -> bool {
    display.line.as_ref().is_some_and(|line| match line {
        Line::Fault(row) => active_fault(row),
        _ => status_action(Some(line)).is_some(),
    })
}

fn format_advice(advice: ConnectionAdvice) -> ActionText {
    ActionText {
        headline: advice.headline().to_owned(),
        action: Some(advice.action().to_owned()),
        tone: Some(Overall::Waiting),
    }
}

fn status_action(line: Option<&Line>) -> Option<&'static str> {
    match line? {
        Line::HubStopped | Line::Health(WatchHealth::NotFound) => {
            Some("VIVE Hubを起動してください")
        }
        Line::Health(WatchHealth::Unreadable) => Some("OpenUTを起動し直してください"),
        Line::Health(WatchHealth::Stalled) => Some("VIVE Hubを起動し直してください"),
        Line::Health(WatchHealth::FormatMismatch) => Some("OpenUTを新しいバージョンにしてください"),
        Line::Health(WatchHealth::Ok) | Line::Fault(_) => None,
    }
}

fn active_fault(row: &FaultRow) -> bool {
    row.rule != RuleId::B1 && matches!(row.step, Step::Raised | Step::Escalated)
}

fn format_fault(row: &FaultRow, tracking_wait_s: u64) -> Option<ActionText> {
    let NoticeText { headline, action } = fault_text(row, tracking_wait_s)?;
    Some(ActionText {
        headline,
        action,
        tone: Some(if row.step == Step::Resolved {
            Overall::Ok
        } else {
            Overall::Fault
        }),
    })
}

fn visible_overall(display: &DisplayModel) -> Overall {
    if !display.client_wifi_failures.is_empty() {
        Overall::Fault
    } else if display.greyed || matches!(display.line, Some(Line::HubStopped | Line::Health(_))) {
        Overall::Waiting
    } else {
        display.overall
    }
}

fn counts_available(display: &DisplayModel) -> bool {
    !display.greyed && !matches!(display.line, Some(Line::HubStopped | Line::Health(_)))
}

fn tracking_count(display: &DisplayModel) -> usize {
    display
        .devices
        .iter()
        .filter(|row| row.state == Some(UserState::Ok) && !row.standby)
        .count()
}

fn device(row: &DeviceRow) -> DeviceView<'_> {
    let serial = row.serial.as_ref().map(|serial| {
        let value = serial.0.as_str();
        row.label
            .serial_tail
            .as_deref()
            .filter(|tail| !tail.is_empty())
            .and_then(|tail| {
                value
                    .strip_suffix(tail)
                    .map(|_| serial_parts(serial, tail.chars().count()))
            })
            .unwrap_or((value, ""))
    });
    device_with_serial(row, serial)
}

#[cfg(any(test, windows))]
pub(super) fn trial_device(row: &DeviceRow, tail_length: usize) -> DeviceView<'_> {
    let serial = row
        .serial
        .as_ref()
        .map(|serial| serial_parts(serial, tail_length));
    device_with_serial(row, serial)
}

fn device_with_serial<'a>(
    row: &'a DeviceRow,
    serial: Option<(&'a str, &'a str)>,
) -> DeviceView<'a> {
    let name = match row.label.hub_number {
        Some(HubNumber(number)) => format!("VIVE Ultimate Tracker {number}"),
        None => "VIVE Ultimate Tracker".into(),
    };
    let preparing = row.identify_stalled && row.connection != Connection::Disconnected;
    let (status, tone) = if row.standby {
        ("スタンバイ", DeviceTone::Standby)
    } else if preparing {
        ("準備中", DeviceTone::Waiting)
    } else {
        device_status(row.connection, row.state)
    };
    DeviceView {
        name,
        host: row.host,
        serial,
        notice_tail: serial
            .and_then(|(prefix, tail)| (!prefix.is_empty() && !tail.is_empty()).then_some(tail)),
        status,
        tone,
        connection: row.connection,
        battery: row
            .battery
            .filter(|_| row.connection != Connection::Disconnected),
        firmware: row.firmware.as_deref(),
        row_advice: if row.standby {
            Some(ActionText {
                headline: String::new(),
                action: Some("トラッカーの|電源ボタンで|入れ直してください".into()),
                tone: None,
            })
        } else if preparing {
            Some(ActionText {
                headline: String::new(),
                action: Some("しばらく|待っても|準備中の|ままなら、|トラッカーの|電源ボタンで|入れ直してください".into()),
                tone: None,
            })
        } else if row.connection != Connection::Disconnected {
            row.tracking_loss_ms
                .filter(|elapsed| *elapsed >= 60_000)
                .map(|elapsed| ActionText {
                    headline: format!("トラッキングが|{}|止まっています", loss_duration(elapsed)),
                    action: Some(
                        "スタンバイに|入る前に、|トラッカーを|部屋が|見える方へ|向けてください"
                            .into(),
                    ),
                    tone: None,
                })
        } else {
            None
        },
    }
}

fn loss_duration(elapsed_ms: u64) -> String {
    let minutes = elapsed_ms / 60_000;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes}分"),
        (hours, 0) => format!("{hours}時間"),
        (hours, minutes) => format!("{hours}時間{minutes}分"),
    }
}

pub(super) fn safe_notice_tail<'a>(
    tail: Option<&'a str>,
    display: &DisplayModel,
) -> Option<&'a str> {
    tail.filter(|tail| {
        !tail.is_empty()
            && !tail.chars().any(char::is_control)
            && !display
                .devices
                .iter()
                .filter_map(|row| row.serial.as_ref())
                .any(|serial| !serial.0.is_empty() && tail.contains(&serial.0))
    })
}

#[cfg(any(test, windows))]
pub(super) fn trial_notice_tail<'a>(
    tail: Option<&'a str>,
    display: &DisplayModel,
    pairing: Option<&openut_runtime::pairing::PairingView>,
) -> Option<&'a str> {
    safe_notice_tail(tail, display).filter(|tail| {
        !pairing
            .into_iter()
            .flat_map(|view| {
                view.trackers
                    .iter()
                    .filter_map(|tracker| tracker.serial.as_ref())
                    .chain(
                        view.offline
                            .iter()
                            .filter_map(|entry| entry.serial.as_ref()),
                    )
            })
            .any(|serial| !serial.0.is_empty() && tail.contains(&serial.0))
    })
}

fn device_status(connection: Connection, state: Option<UserState>) -> (&'static str, DeviceTone) {
    match (connection, state) {
        (Connection::Disconnected, Some(UserState::Fault)) => ("未接続", DeviceTone::Fault),
        (Connection::Disconnected, _) => ("未接続", DeviceTone::Disconnected),
        (_, Some(UserState::Fault)) => ("異常", DeviceTone::Fault),
        (Connection::Dongle, Some(UserState::Ok)) => ("接続済み", DeviceTone::Ok),
        (Connection::Usb, Some(UserState::Ok)) => ("USB接続", DeviceTone::Ok),
        (_, _) => ("同期中", DeviceTone::Waiting),
    }
}

fn limit_tooltip(mut text: String) -> String {
    text.retain(|character| !matches!(character, '|' | '\n' | '\r'));
    // Windows stores the tooltip in 128 UTF-16 units including the terminator.
    if text.encode_utf16().count() > 127 {
        let mut length = 0;
        for (index, character) in text.char_indices() {
            length += character.len_utf16();
            if length > 126 {
                text.truncate(index);
                text.push('…');
                break;
            }
        }
    }
    text
}
