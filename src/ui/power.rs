//! Presents power-operation results without changing the tracker or overall state.

use openut::language::Language;
use openut::text::{self, common, main_window};
use openut_core::display::Overall;
use openut_core::state::Connection;
use openut_runtime::power::{PowerAction, PowerBlock, PowerState, PowerView};

use super::view::{ActionText, DeviceView};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RowControl {
    Enabled,
    Busy,
    Disabled,
}

pub(super) fn row_control(
    connection: Connection,
    action: Option<PowerAction>,
    view: &PowerView,
) -> RowControl {
    if connection != Connection::Dongle {
        return RowControl::Disabled;
    }
    match action {
        Some(PowerAction::Off { slot, .. }) if view.identifying[slot.index()] => {
            RowControl::Disabled
        }
        Some(PowerAction::Off { slot, .. }) if view.slots[slot.index()] == PowerState::Busy => {
            RowControl::Busy
        }
        Some(PowerAction::Off { .. }) => RowControl::Enabled,
        Some(PowerAction::AllOff) | None => RowControl::Disabled,
    }
}

pub(super) fn failure_notice(
    language: Language,
    device: &DeviceView<'_>,
    action: Option<PowerAction>,
    view: &PowerView,
) -> Option<ActionText> {
    let PowerAction::Off { slot, .. } = action? else {
        return None;
    };
    if device.connection != Connection::Dongle || !view.failures[slot.index()] {
        return None;
    }
    let tail = device.notice_tail.filter(|tail| !tail.is_empty());
    let name = text::tracker_name(language, device.number, tail);
    Some(ActionText {
        headline: main_window::power_off_failed(language, name),
        action: Some(common::use_power_button(language).to_owned()),
        tone: Some(Overall::Fault),
    })
}

pub(super) const fn reason(
    language: Language,
    block: PowerBlock,
) -> Option<(&'static str, &'static str)> {
    Some(match block {
        PowerBlock::Conflict(running) => text::operation_running(language, running),
        PowerBlock::DongleStopped => text::dongle_stopped(language),
        PowerBlock::HubRunning => text::hub_running(language),
        PowerBlock::HubAppeared => text::hub_started(language),
        PowerBlock::CaptureOverflow => text::dongle_fault(language),
        PowerBlock::DongleMissing => text::dongle_missing(language),
        PowerBlock::FeatureUnavailable => return None,
    })
}

#[cfg(test)]
mod tests {
    use openut_core::tracker::HubNumber;
    use openut_runtime::{ConnId, Slot};

    use super::*;
    use crate::ui::view::DeviceTone;

    const JA: Language = Language::Ja;

    fn action() -> PowerAction {
        PowerAction::Off {
            slot: Slot::new(2).unwrap(),
            conn: ConnId(41),
        }
    }

    fn view() -> PowerView {
        PowerView {
            identifying: [false; 5],
            slots: [PowerState::Idle; Slot::COUNT],
            all_off_enabled: true,
            failures: [false; Slot::COUNT],
            blocked: None,
        }
    }

    fn device() -> DeviceView<'static> {
        DeviceView {
            row_advice: None,
            name: "VIVE Ultimate Tracker 3".to_owned(),
            number: Some(HubNumber(3)),
            serial: Some(("SYNTHETIC-", "0003")),
            notice_tail: Some("0003"),
            host: false,
            status: "接続済み",
            tone: DeviceTone::Ok,
            connection: Connection::Dongle,
            battery: None,
            firmware: None,
        }
    }

    #[test]
    fn only_connected_action_is_enabled_and_busy_uses_the_action_slot() {
        let mut view = view();
        view.slots[0] = PowerState::Busy;
        assert_eq!(
            row_control(Connection::Dongle, Some(action()), &view),
            RowControl::Enabled
        );
        view.slots[2] = PowerState::Busy;
        assert_eq!(
            row_control(Connection::Dongle, Some(action()), &view),
            RowControl::Busy
        );
        view.slots[2] = PowerState::Failed;
        assert_eq!(
            row_control(Connection::Dongle, Some(action()), &view),
            RowControl::Enabled
        );
        view.identifying[2] = true;
        assert_eq!(
            row_control(Connection::Dongle, Some(action()), &view),
            RowControl::Disabled
        );
        assert!(!view.failures[2]);
        view.identifying[2] = false;
        for connection in [Connection::Usb, Connection::Disconnected] {
            assert_eq!(
                row_control(connection, Some(action()), &view),
                RowControl::Disabled
            );
        }
        for action in [None, Some(PowerAction::AllOff)] {
            assert_eq!(
                row_control(Connection::Dongle, action, &view),
                RowControl::Disabled
            );
        }
    }

    #[test]
    fn failure_guidance_uses_current_short_name_and_never_the_serial_prefix() {
        let mut view = view();
        let mut device = device();
        assert!(failure_notice(JA, &device, Some(action()), &view).is_none());
        view.failures[2] = true;
        let notice = failure_notice(JA, &device, Some(action()), &view).unwrap();
        assert_eq!(
            notice.headline,
            "トラッカー3（…0003）の電源を切れませんでした"
        );
        assert_eq!(
            notice.action.as_deref(),
            Some("トラッカーの電源ボタンで切ってください")
        );
        assert_eq!(notice.tone, Some(Overall::Fault));
        assert!(!notice.headline.contains("SYNTHETIC"));
        device.name = "VIVE Ultimate Tracker 4".to_owned();
        device.number = Some(HubNumber(4));
        device.serial = Some(("SYNTHETIC-", "0004"));
        device.notice_tail = Some("0004");
        assert_eq!(
            failure_notice(JA, &device, Some(action()), &view)
                .unwrap()
                .headline,
            "トラッカー4（…0004）の電源を切れませんでした"
        );
        device.name = "VIVE Ultimate Tracker".to_owned();
        device.number = None;
        device.serial = None;
        device.notice_tail = None;
        assert_eq!(
            failure_notice(JA, &device, Some(action()), &view)
                .unwrap()
                .headline,
            "トラッカーの電源を切れませんでした"
        );
        device.connection = Connection::Disconnected;
        assert!(failure_notice(JA, &device, Some(action()), &view).is_none());
        device.connection = Connection::Usb;
        assert!(failure_notice(JA, &device, Some(action()), &view).is_none());
        assert!(failure_notice(JA, &device, Some(PowerAction::AllOff), &view).is_none());
        assert!(failure_notice(JA, &device, None, &view).is_none());
    }

    #[test]
    fn unavailable_features_have_no_reason_dialog() {
        assert_eq!(
            reason(JA, PowerBlock::HubRunning),
            Some((
                "VIVE Hubが起動しています",
                "VIVE Hubを終了してから、やり直してください"
            ))
        );
        assert_eq!(
            reason(JA, PowerBlock::DongleMissing),
            Some((
                "ドングルが接続されていません",
                "ドングルをPCに接続してから、やり直してください"
            ))
        );
        assert_eq!(reason(JA, PowerBlock::FeatureUnavailable), None);
    }

    #[test]
    fn shared_operation_reasons_do_not_recommend_enabling_a_trial() {
        use openut_runtime::operations::Conflict;
        for conflict in [
            Conflict::Pairing,
            Conflict::Setup,
            Conflict::Power,
            Conflict::Unpair,
        ] {
            assert_eq!(
                reason(JA, PowerBlock::Conflict(conflict)),
                Some(text::operation_running(JA, conflict))
            );
        }
        assert_eq!(
            reason(JA, PowerBlock::DongleStopped),
            Some(text::dongle_stopped(JA))
        );
    }

    #[test]
    fn latched_stop_reasons_keep_the_approved_distinct_restart_guidance() {
        assert_eq!(
            reason(JA, PowerBlock::HubAppeared),
            Some((
                "VIVE Hubが起動したので、操作を止めています",
                "VIVE Hubを終了してから、OpenUTを再起動してください"
            ))
        );
        assert_eq!(
            reason(JA, PowerBlock::CaptureOverflow),
            Some((
                "ドングルとの通信に問題が起きたので、操作を止めています",
                "OpenUTを再起動してください"
            ))
        );
        assert_ne!(
            reason(JA, PowerBlock::HubAppeared),
            reason(JA, PowerBlock::HubRunning)
        );
    }
}
