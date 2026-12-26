//! Presents only the data in the supplied display model.

use openut::language::Language;
use openut::notify::{NoticeText, fault_text};
use openut::text::{self, common, main_window};
use openut_core::display::{
    CalibrationView, DeviceRow, DisplayModel, FaultRow, Line, MapView, Overall, UserState,
    WatchHealth,
};
use openut_core::event::Battery;
use openut_core::rules::{RuleId, Step};
use openut_core::state::{Connection, DongleState};
use openut_core::tracker::{HubNumber, Serial};

#[cfg(test)]
mod tests;

pub(super) mod settings;

pub(super) struct WindowView<'a> {
    /// The language of every text in this view and around it.
    pub(super) language: Language,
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
    pub(super) number: Option<HubNumber>,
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

#[cfg(windows)]
pub(super) fn overall_name(language: Language, overall: Overall) -> &'static str {
    match overall {
        Overall::Ok => main_window::overall_ok(language),
        Overall::Waiting => main_window::overall_waiting(language),
        Overall::Fault => main_window::overall_fault(language),
    }
}

pub(super) fn window(
    language: Language,
    display: &DisplayModel,
    tracking_wait_s: u64,
) -> WindowView<'_> {
    window_with_devices(language, display, tracking_wait_s, false, |row| {
        device(language, row)
    })
}

#[cfg(test)]
pub(super) fn trial_window(
    language: Language,
    display: &DisplayModel,
    tracking_wait_s: u64,
) -> WindowView<'_> {
    trial_window_with_tail_length(
        language,
        display,
        tracking_wait_s,
        trial_serial_tail_length(display, None),
    )
}

#[cfg(any(test, windows))]
pub(super) fn trial_window_with_tail_length(
    language: Language,
    display: &DisplayModel,
    tracking_wait_s: u64,
    tail_length: usize,
) -> WindowView<'_> {
    window_with_devices(language, display, tracking_wait_s, true, |row| {
        trial_device(language, row, tail_length)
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
    language: Language,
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
        format_fault(language, row, tracking_wait_s)
    } else {
        status_action(language, display.line.as_ref()).map(|headline| ActionText {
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
        .filter_map(|(_, row)| format_fault(language, row, tracking_wait_s))
        .collect();
    for target in &display.client_wifi_failures {
        let (headline, action) = text::tracker_not_linked(
            language,
            safe_notice_tail(target.serial_tail.as_deref(), display),
        );
        let failure = ActionText {
            headline,
            action: Some(action.to_owned()),
            tone: Some(Overall::Fault),
        };
        if line.is_none() {
            line = Some(failure);
        } else {
            notices.push(failure);
        }
    }
    if let Some(advice) = display.connection_advice {
        let (headline, action) = text::connection_advice(language, advice);
        let advice = ActionText {
            headline: headline.to_owned(),
            action: Some(action.to_owned()),
            tone: Some(Overall::Waiting),
        };
        if line.is_none() {
            line = Some(advice);
        } else {
            notices.push(advice);
        }
    }

    WindowView {
        language,
        integrated,
        overall: visible_overall(display),
        line,
        notices,
        dongle: match display.dongle {
            DongleState::Connected => {
                StatusValue::known(main_window::dongle_connected(language), DeviceTone::Ok)
            }
            DongleState::Disconnected => StatusValue::known(
                main_window::dongle_disconnected(language),
                DeviceTone::Disconnected,
            ),
            DongleState::Unknown => StatusValue::UNKNOWN,
        },
        map: match display.map {
            MapView::Ready => StatusValue::known(main_window::map_ready(language), DeviceTone::Ok),
            MapView::Needed => {
                StatusValue::known(main_window::map_needed(language), DeviceTone::Fault)
            }
            MapView::Creating => {
                StatusValue::known(main_window::map_creating(language), DeviceTone::Waiting)
            }
            MapView::Unconfirmed => {
                StatusValue::known(common::checking(language), DeviceTone::Waiting)
            }
            MapView::Unknown => StatusValue::UNKNOWN,
        },
        calibration: match display.calibration {
            CalibrationView::Done => {
                StatusValue::known(main_window::calibration_done(language), DeviceTone::Ok)
            }
            CalibrationView::Calibrating => StatusValue::known(
                main_window::calibration_running(language),
                DeviceTone::Waiting,
            ),
            CalibrationView::Needed | CalibrationView::NeedsMap => {
                StatusValue::known(main_window::calibration_needed(language), DeviceTone::Fault)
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
            main_window::tracking_count(language, tracking_count(display), display.devices.len())
        }),
        greyed: display.greyed,
        pick_folder: display.pick_folder,
    }
}

fn status_action(language: Language, line: Option<&Line>) -> Option<&'static str> {
    match line? {
        Line::HubStopped | Line::Health(WatchHealth::NotFound) => {
            Some(main_window::start_hub(language))
        }
        Line::Health(WatchHealth::Unreadable) => Some(common::restart_openut(language)),
        Line::Health(WatchHealth::Stalled) => Some(main_window::restart_hub(language)),
        Line::Health(WatchHealth::FormatMismatch) => Some(main_window::update_openut(language)),
        Line::Health(WatchHealth::Ok) | Line::Fault(_) => None,
    }
}

fn active_fault(row: &FaultRow) -> bool {
    row.rule != RuleId::B1 && matches!(row.step, Step::Raised | Step::Escalated)
}

fn format_fault(language: Language, row: &FaultRow, tracking_wait_s: u64) -> Option<ActionText> {
    let NoticeText { headline, action } = fault_text(language, row, tracking_wait_s)?;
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

pub(super) fn visible_overall(display: &DisplayModel) -> Overall {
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

fn device(language: Language, row: &DeviceRow) -> DeviceView<'_> {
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
    device_with_serial(language, row, serial)
}

#[cfg(any(test, windows))]
pub(super) fn trial_device(
    language: Language,
    row: &DeviceRow,
    tail_length: usize,
) -> DeviceView<'_> {
    let serial = row
        .serial
        .as_ref()
        .map(|serial| serial_parts(serial, tail_length));
    device_with_serial(language, row, serial)
}

fn device_with_serial<'a>(
    language: Language,
    row: &'a DeviceRow,
    serial: Option<(&'a str, &'a str)>,
) -> DeviceView<'a> {
    let name = match row.label.hub_number {
        Some(HubNumber(number)) => main_window::tracker_name(language, number),
        None => main_window::tracker_name_only(language).to_owned(),
    };
    let preparing = row.identify_stalled && row.connection != Connection::Disconnected;
    let (status, tone) = if row.standby {
        (main_window::state_off(language), DeviceTone::Standby)
    } else if preparing {
        (main_window::state_preparing(language), DeviceTone::Waiting)
    } else if row.position_estimated
        && row.connection != Connection::Disconnected
        && row.state == Some(UserState::Waiting)
    {
        (main_window::state_estimating(language), DeviceTone::Waiting)
    } else {
        device_status(language, row.connection, row.state)
    };
    DeviceView {
        name,
        number: row.label.hub_number,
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
                action: Some(main_window::turn_on_tracker(language).to_owned()),
                tone: None,
            })
        } else if preparing {
            Some(ActionText {
                headline: String::new(),
                action: Some(main_window::still_preparing(language).to_owned()),
                tone: None,
            })
        } else if row.connection != Connection::Disconnected {
            row.tracking_loss_ms
                .filter(|elapsed| *elapsed >= 60_000)
                .map(|elapsed| ActionText {
                    headline: main_window::tracking_stopped(
                        language,
                        loss_duration(language, elapsed),
                    ),
                    action: Some(common::check_camera(language).to_owned()),
                    tone: None,
                })
        } else {
            None
        },
    }
}

fn loss_duration(language: Language, elapsed_ms: u64) -> String {
    let minutes = elapsed_ms / 60_000;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => common::duration_minutes(language, minutes),
        (hours, 0) => common::duration_hours(language, hours),
        (hours, minutes) => common::duration_hours_minutes(language, hours, minutes),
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

fn device_status(
    language: Language,
    connection: Connection,
    state: Option<UserState>,
) -> (&'static str, DeviceTone) {
    match (connection, state) {
        (Connection::Disconnected, Some(UserState::Fault)) => {
            (main_window::state_disconnected(language), DeviceTone::Fault)
        }
        (Connection::Disconnected, _) => (
            main_window::state_disconnected(language),
            DeviceTone::Disconnected,
        ),
        (_, Some(UserState::Fault)) => (main_window::state_fault(language), DeviceTone::Fault),
        (Connection::Dongle, Some(UserState::Ok)) => {
            (main_window::state_connected(language), DeviceTone::Ok)
        }
        (Connection::Usb, Some(UserState::Ok)) => {
            (main_window::state_usb(language), DeviceTone::Ok)
        }
        (_, _) => (main_window::state_syncing(language), DeviceTone::Waiting),
    }
}
