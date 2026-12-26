use super::*;
use openut_core::display::ConnectionAdvice;
use openut_core::tracker::{Serial, TrackerLabel};

fn row(connection: Connection, state: Option<UserState>) -> DeviceRow {
    DeviceRow {
        identify_stalled: false,
        position_estimated: false,
        standby: false,
        tracking_loss_ms: None,
        label: TrackerLabel::default(),
        serial: None,
        connection,
        battery: None,
        state,
        firmware: None,
        host: false,
    }
}

fn advice_text(advice: ConnectionAdvice) -> (&'static str, &'static str) {
    text::connection_advice(Language::Ja, advice)
}

#[test]
fn a_view_carries_the_language_that_the_labels_around_it_must_use() {
    let display = waiting();
    for language in Language::ALL {
        assert_eq!(window(language, &display, 60).language, language);
        assert_eq!(trial_window(language, &display, 60).language, language);
    }
}

#[test]
fn window_mode_distinguishes_integrated_and_log_watch_without_inferring_available_actions() {
    for pick_folder in [false, true] {
        for has_tracker in [false, true] {
            let mut display = waiting();
            display.pick_folder = pick_folder;
            if has_tracker {
                display
                    .devices
                    .push(row(Connection::Dongle, Some(UserState::Waiting)));
            }
            assert!(!window(Language::Ja, &display, 60).integrated);
            assert!(trial_window(Language::Ja, &display, 60).integrated);
            assert!(trial_window_with_tail_length(Language::Ja, &display, 60, 4).integrated);
        }
    }
}

#[test]
fn estimated_position_changes_only_the_waiting_label_and_keeps_counts_and_advice() {
    for elapsed in [None, Some(59_999), Some(60_000), Some(760_000)] {
        let mut display = waiting();
        let mut lost = row(Connection::Dongle, Some(UserState::Waiting));
        lost.tracking_loss_ms = elapsed;
        display.devices = vec![lost, row(Connection::Dongle, Some(UserState::Ok))];
        let before = trial_window(Language::Ja, &display, 60);
        assert_eq!(before.devices[0].status, "同期中");
        let before_advice = before.devices[0]
            .row_advice
            .as_ref()
            .map(|advice| (advice.headline.clone(), advice.action.clone(), advice.tone));
        display.devices[0].position_estimated = true;
        let estimated = trial_window(Language::Ja, &display, 60);
        assert_eq!(estimated.devices[0].status, "位置を推定中");
        assert_eq!(estimated.devices[0].tone, DeviceTone::Waiting);
        assert_eq!(estimated.devices[1].status, "接続済み");
        assert_eq!(
            estimated.count.as_deref(),
            Some("現在トラッキング中：1 / 2")
        );
        assert_eq!(estimated.overall, Overall::Waiting);
        assert!(estimated.line.is_none());
        assert!(estimated.notices.is_empty());
        assert_eq!(
            estimated.devices[0]
                .row_advice
                .as_ref()
                .map(|advice| { (advice.headline.clone(), advice.action.clone(), advice.tone) }),
            before_advice
        );
        assert_eq!(display.devices[0].state, Some(UserState::Waiting));

        display.devices[0].position_estimated = false;
        assert_eq!(
            trial_window(Language::Ja, &display, 60).devices[0].status,
            "同期中"
        );
    }
}

#[test]
fn estimated_position_never_overrides_standby_preparing_fault_or_connection_status() {
    for connection in [
        Connection::Dongle,
        Connection::Usb,
        Connection::Disconnected,
    ] {
        for state in [
            None,
            Some(UserState::Ok),
            Some(UserState::Waiting),
            Some(UserState::Fault),
        ] {
            for (standby, preparing) in [(false, false), (true, false), (false, true), (true, true)]
            {
                let mut tracker = row(connection, state);
                tracker.standby = standby;
                tracker.identify_stalled = preparing;
                let expected = {
                    let before = trial_device(Language::Ja, &tracker, 4);
                    (before.status, before.tone)
                };
                tracker.position_estimated = true;
                let after = trial_device(Language::Ja, &tracker, 4);
                if connection != Connection::Disconnected
                    && state == Some(UserState::Waiting)
                    && !standby
                    && !preparing
                {
                    assert_eq!(
                        (after.status, after.tone),
                        ("位置を推定中", DeviceTone::Waiting)
                    );
                } else {
                    assert_eq!((after.status, after.tone), expected);
                }
            }
        }
    }
}

#[test]
fn delayed_identity_guidance_is_on_only_the_connected_tracker_row() {
    let mut display = waiting();
    let mut preparing = row(Connection::Dongle, Some(UserState::Waiting));
    preparing.identify_stalled = true;
    let mut disconnected = row(Connection::Disconnected, None);
    disconnected.identify_stalled = true;
    display.devices = vec![
        preparing,
        row(Connection::Dongle, Some(UserState::Ok)),
        disconnected,
    ];
    let model = window(Language::Ja, &display, 60);
    assert!(model.line.is_none());
    assert!(model.notices.is_empty());
    assert_eq!(model.devices[0].status, "準備中");
    assert_eq!(model.devices[0].tone, DeviceTone::Waiting);
    assert_eq!(
        model.devices[0]
            .row_advice
            .as_ref()
            .unwrap()
            .action
            .as_deref(),
        Some("しばらく|待っても|準備中の|ままなら、|トラッカーの|電源ボタンで|入れ直してください")
    );
    assert!(
        model.devices[0]
            .row_advice
            .as_ref()
            .unwrap()
            .headline
            .is_empty()
    );
    assert!(model.devices[1].row_advice.is_none());
    assert!(model.devices[2].row_advice.is_none());

    display.devices[0].identify_stalled = false;
    let model = window(Language::Ja, &display, 60);
    assert_ne!(model.devices[0].status, "準備中");
    assert!(model.devices[0].row_advice.is_none());
}

#[test]
fn standby_advice_has_priority_and_never_occupies_the_notice_panel() {
    for connection in [Connection::Dongle, Connection::Disconnected] {
        let mut display = waiting();
        let mut standby = row(connection, Some(UserState::Ok));
        standby.standby = true;
        standby.identify_stalled = true;
        standby.tracking_loss_ms = Some(180_000);
        display.devices = vec![standby, row(Connection::Dongle, Some(UserState::Ok))];
        display.overall = Overall::Ok;
        let model = trial_window(Language::Ja, &display, 60);
        assert!(model.line.is_none());
        assert!(model.notices.is_empty());
        assert_eq!(model.overall, Overall::Ok);
        assert_eq!(model.count.as_deref(), Some("現在トラッキング中：1 / 2"));
        let standby = &model.devices[0];
        assert_eq!(standby.status, "電源オフ");
        assert_eq!(standby.tone, DeviceTone::Standby);
        assert_eq!(
            crate::ui::style::indicator(standby.tone),
            crate::ui::style::INK_2
        );
        let advice = standby.row_advice.as_ref().unwrap();
        assert!(advice.headline.is_empty());
        assert_eq!(
            advice.action.as_deref(),
            Some("トラッカーの|電源ボタンを押して、|電源を入れてください")
        );
        assert_eq!(advice.tone, None);
    }
}

#[test]
fn loss_advice_truncates_minutes_and_never_overrides_preparation() {
    for (elapsed, duration) in [
        (60_000, "1分"),
        (119_999, "1分"),
        (760_000, "12分"),
        (3_600_000, "1時間"),
        (3_725_000, "1時間2分"),
    ] {
        let mut tracker = row(Connection::Dongle, Some(UserState::Waiting));
        tracker.tracking_loss_ms = Some(elapsed);
        let view = trial_device(Language::Ja, &tracker, 4);
        let advice = view.row_advice.unwrap();
        assert_eq!(
            advice.headline,
            format!("トラッキングが|{duration}|止まっています")
        );
        assert_eq!(
            advice.action.as_deref(),
            Some("カメラが|隠れていないか、|周りが|暗くないかを|確認してください")
        );
        assert_eq!(advice.tone, None);
        assert_eq!(view.status, "同期中");

        tracker.identify_stalled = true;
        let preparing = trial_device(Language::Ja, &tracker, 4).row_advice.unwrap();
        assert!(preparing.headline.is_empty());
        assert!(preparing.action.as_deref().unwrap().contains("準備中"));
    }
    for connection in [Connection::Dongle, Connection::Disconnected] {
        let mut tracker = row(connection, Some(UserState::Waiting));
        tracker.tracking_loss_ms = Some(59_999);
        assert!(trial_device(Language::Ja, &tracker, 4).row_advice.is_none());
    }
    let mut disconnected = row(Connection::Disconnected, None);
    disconnected.tracking_loss_ms = Some(760_000);
    assert!(
        trial_device(Language::Ja, &disconnected, 4)
            .row_advice
            .is_none()
    );
}

fn fault(rule: RuleId, step: Step) -> FaultRow {
    FaultRow {
        rule,
        step,
        target: TrackerLabel {
            hub_number: Some(HubNumber(2)),
            serial_tail: Some("A001".into()),
            host: false,
        },
        host: None,
        repetitions: 1,
    }
}

#[test]
fn runtime_client_wifi_failures_have_one_action_per_tracker_outside_m1_faults() {
    let mut display = waiting();
    display.client_wifi_failures = ["A001", "A002"]
        .into_iter()
        .map(|tail| TrackerLabel {
            hub_number: Some(HubNumber(8)),
            serial_tail: Some(tail.to_owned()),
            host: false,
        })
        .collect();
    let view = window(Language::Ja, &display, 60);
    assert!(display.faults.is_empty());
    assert_eq!(view.overall, Overall::Fault);
    assert_eq!(view.notices.len(), 1);
    for (notice, tail) in std::iter::once(view.line.as_ref().unwrap())
        .chain(view.notices.iter())
        .zip(["A001", "A002"])
    {
        assert_eq!(
            notice.headline.replace('|', ""),
            format!("トラッカー（…{tail}）がほかのトラッカーとつながりません")
        );
        assert_eq!(
            notice.action.as_ref().unwrap().replace('|', ""),
            "電源を入れ直してください"
        );
        assert_eq!(notice.tone, Some(Overall::Fault));
        assert!(!notice.headline.contains('8'));
    }
    display.client_wifi_failures.clear();
    assert!(window(Language::Ja, &display, 60).notices.is_empty());
}

#[test]
fn client_wifi_action_uses_the_same_notice_privacy_filter_as_other_actions() {
    for tail in ["ABCD", "0002\n", ""] {
        let mut display = waiting();
        let mut device = row(Connection::Dongle, Some(UserState::Waiting));
        device.serial = Some(Serial("ABCD".to_owned()));
        display.devices.push(device);
        display.client_wifi_failures.push(TrackerLabel {
            serial_tail: Some(tail.to_owned()),
            ..TrackerLabel::default()
        });
        let view = window(Language::Ja, &display, 60);
        assert_eq!(
            view.line.as_ref().unwrap().headline.replace('|', ""),
            "トラッカーがほかのトラッカーとつながりません"
        );
        assert_eq!(
            view.line
                .as_ref()
                .unwrap()
                .action
                .as_ref()
                .unwrap()
                .replace('|', ""),
            "電源を入れ直してください"
        );
    }
}

#[test]
fn typed_connection_advice_preserves_the_requested_action_without_device_details() {
    let mut display = waiting();
    assert!(display.connection_advice.is_none());
    assert!(window(Language::Ja, &display, 60).line.is_none());
    assert!(window(Language::Ja, &display, 60).notices.is_empty());
    let mut retained = row(Connection::Disconnected, None);
    retained.serial = Some(Serial("SYNTHETIC-PRIVATE-SERIAL".into()));
    retained.label.serial_tail = Some("PRIVATE-SERIAL".into());
    retained.firmware = Some("SYNTHETIC-PRIVATE-FIRMWARE".into());
    display.devices.push(retained);

    for (advice, headline, action) in [
        (
            ConnectionAdvice::PowerOn,
            "ペアリング済みの|トラッカーを|待っています",
            "使う|トラッカーの|電源を|入れてください",
        ),
        (
            ConnectionAdvice::Retry,
            "トラッカーが|つながっていません",
            "電源を|入れ直してください。\nそれでも|つながらないときは、|新規ペアリングを|開いてください",
        ),
        (
            ConnectionAdvice::FirstPair,
            "ペアリング済みの|トラッカーが|ありません",
            "新規ペアリングを|開いてから、|トラッカーの|電源ボタンを2秒長押ししてください",
        ),
        (
            ConnectionAdvice::FirstPairHub,
            "ペアリング済みの|トラッカーが|ありません",
            "VIVE Hubで|ペアリングしてから、|OpenUTを|起動し直してください",
        ),
        (
            ConnectionAdvice::Reconnect,
            "トラッカーが|つながっていません",
            "トラッカーの|電源を|入れ直してください",
        ),
        (
            ConnectionAdvice::Pair,
            "トラッカーが|つながっていません",
            "新規ペアリングを|開いてから、|トラッカーの|電源ボタンを2秒長押ししてください",
        ),
        (
            ConnectionAdvice::UnknownHost,
            "OpenUTの|起動前に|つながった|トラッカーが|あります",
            "すべての|トラッカーの|電源を|入れ直してください",
        ),
    ] {
        display.connection_advice = Some(advice);
        let view = window(Language::Ja, &display, 60);
        assert!(view.notices.is_empty());
        let line = view.line.unwrap();
        assert_eq!(advice_text(advice), (headline, action));
        let mock = include_str!("../../../docs/design/ui/mock/text.js");
        assert!(mock.contains(&format!("headline: \"{headline}\"")));
        assert!(mock.contains(&format!("action: \"{}\"", action.replace('\n', "\\n"))));
        assert_eq!(line.headline, headline);
        assert_eq!(line.action.as_deref(), Some(action));
        assert_eq!(line.tone, Some(Overall::Waiting));
        assert_eq!(
            crate::ui::style::notice(line.tone, false),
            (
                DeviceTone::Waiting,
                crate::ui::style::indicator(DeviceTone::Waiting),
                crate::ui::style::INK
            )
        );
        for text in [&line.headline, line.action.as_ref().unwrap()] {
            assert!(!text.contains("PRIVATE"));
            assert!(!text.contains("SYNTHETIC"));
        }
        let plain_headline = headline.replace('|', "");
        let plain_action = action.replace(['|', '\n'], "");
        match advice {
            ConnectionAdvice::Reconnect => {
                assert!(!plain_action.contains("ペアリング"));
                assert!(!plain_action.contains("2秒"));
            }
            ConnectionAdvice::Pair => {
                let open = plain_action.find("新規ペアリングを開いてから").unwrap();
                let press = plain_action
                    .find("電源ボタンを2秒長押ししてください")
                    .unwrap();
                assert!(open < press);
            }
            ConnectionAdvice::PowerOn
            | ConnectionAdvice::Retry
            | ConnectionAdvice::FirstPair
            | ConnectionAdvice::FirstPairHub => {}
            ConnectionAdvice::UnknownHost => {
                assert!(plain_headline.contains("OpenUTの起動前につながった"));
                assert!(plain_action.contains("すべてのトラッカーの電源を入れ直してください"));
                assert!(!plain_action.contains("ペアリング"));
            }
        }
    }
    display.connection_advice = None;
    assert!(window(Language::Ja, &display, 60).line.is_none());
    assert!(window(Language::Ja, &display, 60).notices.is_empty());
}

#[test]
fn client_failure_priority_is_between_existing_notices_and_connection_advice() {
    let mut display = waiting();
    display.client_wifi_failures = ["A001", "A002"]
        .into_iter()
        .map(|tail| TrackerLabel {
            serial_tail: Some(tail.to_owned()),
            ..Default::default()
        })
        .collect();
    display.connection_advice = Some(ConnectionAdvice::UnknownHost);
    let shown = window(Language::Ja, &display, 60);
    assert!(shown.line.unwrap().headline.contains("A001"));
    assert!(shown.notices[0].headline.contains("A002"));
    assert_eq!(
        shown.notices[1].headline,
        advice_text(ConnectionAdvice::UnknownHost).0
    );

    let selected = fault(RuleId::R4, Step::Raised);
    let second = fault(RuleId::R5, Step::Raised);
    display.line = Some(Line::Fault(selected.clone()));
    display.faults = vec![selected, second];
    let shown = window(Language::Ja, &display, 60);
    assert!(!shown.line.unwrap().headline.contains("ほかの"));
    assert!(!shown.notices[0].headline.contains("ほかの"));
    assert!(shown.notices[1].headline.contains("A001"));
    assert!(shown.notices[2].headline.contains("A002"));
    assert_eq!(
        shown.notices[3].headline,
        advice_text(ConnectionAdvice::UnknownHost).0
    );
}

#[test]
fn connection_advice_follows_existing_faults_without_replacing_or_duplicating_them() {
    let mut display = waiting();
    display.overall = Overall::Fault;
    let selected = FaultRow {
        target: TrackerLabel::default(),
        ..fault(RuleId::R4, Step::Raised)
    };
    display.line = Some(Line::Fault(selected.clone()));
    display.faults = vec![selected];
    let before = window(Language::Ja, &display, 60);
    let headline = before.line.unwrap().headline;
    assert!(before.notices.is_empty());

    display.connection_advice = Some(ConnectionAdvice::UnknownHost);
    let view = window(Language::Ja, &display, 60);
    assert_eq!(view.overall, Overall::Fault);
    assert_eq!(view.line.unwrap().headline, headline);
    assert_eq!(view.notices.len(), 1);
    assert_eq!(
        view.notices[0].headline,
        advice_text(ConnectionAdvice::UnknownHost).0
    );
    assert_eq!(
        view.notices[0].action.as_deref(),
        Some(advice_text(ConnectionAdvice::UnknownHost).1)
    );
    assert_eq!(view.notices[0].tone, Some(Overall::Waiting));
    assert_eq!(
        crate::ui::style::notice(view.notices[0].tone, false).0,
        DeviceTone::Waiting
    );
    assert_eq!(window(Language::Ja, &display, 60).notices.len(), 1);

    display.connection_advice = None;
    let restored = window(Language::Ja, &display, 60);
    assert_eq!(restored.line.unwrap().headline, headline);
    assert!(restored.notices.is_empty());
}

#[test]
fn connection_advice_keeps_health_and_hub_guidance_in_the_panel() {
    for line in [
        Line::HubStopped,
        Line::Health(WatchHealth::NotFound),
        Line::Health(WatchHealth::Unreadable),
        Line::Health(WatchHealth::Stalled),
        Line::Health(WatchHealth::FormatMismatch),
    ] {
        let mut display = waiting();
        display.line = Some(line);
        let before = window(Language::Ja, &display, 60).line.unwrap().headline;
        display.connection_advice = Some(ConnectionAdvice::Pair);
        let view = window(Language::Ja, &display, 60);
        assert_eq!(view.line.unwrap().headline, before);
        assert_eq!(view.notices.len(), 1);
        assert_eq!(
            view.notices[0].headline,
            advice_text(ConnectionAdvice::Pair).0
        );
        assert_eq!(
            view.notices[0].action.as_deref(),
            Some(advice_text(ConnectionAdvice::Pair).1)
        );
        assert_eq!(view.notices[0].tone, Some(Overall::Waiting));
    }

    let mut display = waiting();
    display.line = Some(Line::Health(WatchHealth::Ok));
    display.connection_advice = Some(ConnectionAdvice::Pair);
    let view = window(Language::Ja, &display, 60);
    assert_eq!(
        view.line.unwrap().headline,
        advice_text(ConnectionAdvice::Pair).0
    );
    assert!(view.notices.is_empty());
}

#[test]
fn window_distinguishes_ok_waiting_fault_and_unavailable_data() {
    use Connection::{Disconnected, Dongle};
    use UserState::{Ok, Waiting};

    let mut display = waiting();
    assert_eq!(window(Language::Ja, &display, 60).overall, Overall::Waiting);
    assert!(window(Language::Ja, &display, 60).count.is_none());

    display.overall = Overall::Ok;
    display.devices = vec![row(Dongle, Some(Ok)); 3];
    display.devices.push(row(Disconnected, None));
    let healthy = window(Language::Ja, &display, 60);
    assert_eq!(healthy.overall, Overall::Ok);
    assert_eq!(healthy.count.as_deref(), Some("現在トラッキング中：3 / 4"));

    display.overall = Overall::Waiting;
    display.devices[0].state = Some(Waiting);
    let waiting = window(Language::Ja, &display, 60);
    assert_eq!(waiting.overall, Overall::Waiting);
    assert_eq!(waiting.count.as_deref(), Some("現在トラッキング中：2 / 4"));

    display.overall = Overall::Fault;
    display.line = Some(Line::Fault(fault(RuleId::R1, Step::Raised)));
    let abnormal = window(Language::Ja, &display, 60);
    assert_eq!(abnormal.overall, Overall::Fault);
    assert_eq!(
        abnormal.line.unwrap().headline,
        "トラッキングが始まりません"
    );

    display.greyed = true;
    display.line = Some(Line::Health(WatchHealth::Stalled));
    let stale = window(Language::Ja, &display, 60);
    assert_eq!(stale.overall, Overall::Waiting);
    assert!(stale.count.is_none());
    assert!(stale.line.is_some());

    display.greyed = false;
    display.line = Some(Line::HubStopped);
    assert_eq!(window(Language::Ja, &display, 60).overall, Overall::Waiting);
}

#[test]
fn window_only_shows_display_lines_and_prescribed_user_actions() {
    let mut display = waiting();
    assert!(window(Language::Ja, &display, 60).line.is_none());
    for (line, copy) in [
        (Line::HubStopped, "VIVE Hubを起動してください"),
        (
            Line::Health(WatchHealth::NotFound),
            "VIVE Hubを起動してください",
        ),
        (
            Line::Health(WatchHealth::Unreadable),
            "OpenUTを再起動してください",
        ),
        (
            Line::Health(WatchHealth::Stalled),
            "VIVE Hubを再起動してください",
        ),
        (
            Line::Health(WatchHealth::FormatMismatch),
            "OpenUTを新しいバージョンにしてください",
        ),
    ] {
        display.line = Some(line);
        let view = window(Language::Ja, &display, 60);
        let action = view.line.unwrap();
        assert_eq!(action.headline, copy);
        assert!(action.action.is_none());
        assert!(action.tone.is_none());
        assert_eq!(view.overall, Overall::Waiting);
    }
}

#[test]
fn window_uses_current_fault_labels_and_excludes_the_panel_notice_from_the_list() {
    let mut display = waiting();
    display.overall = Overall::Fault;
    let top = fault(RuleId::R1, Step::Raised);
    display.line = Some(Line::Fault(top.clone()));
    display.faults = vec![fault(RuleId::R2, Step::Raised), top.clone()];
    let view = window(Language::Ja, &display, 60);
    let line = view.line.unwrap();
    assert_eq!(line.headline, "トラッキングが始まりません");
    assert_eq!(line.tone, Some(Overall::Fault));
    assert!(
        line.action
            .unwrap()
            .starts_with("トラッカー2（…A001）の電源だけを")
    );
    assert_eq!(view.notices.len(), 1);
    assert_eq!(
        view.notices[0].headline,
        "トラッカー2（…A001）の準備に時間がかかっています"
    );
    assert_eq!(
        view.notices[0].action.as_deref(),
        Some("★マークのトラッカーの近くに置いて、待ってください")
    );

    display.faults = vec![top];
    assert!(window(Language::Ja, &display, 60).notices.is_empty());

    display.faults.push(fault(RuleId::R5, Step::Raised));
    let view = window(Language::Ja, &display, 90);
    assert!(view.notices[0].headline.contains("1分30秒以上"));
}

#[test]
fn r4_recovery_is_only_in_the_notice_list_and_battery_notices_are_absent() {
    let mut display = waiting();
    display.faults = vec![
        fault(RuleId::R4, Step::Resolved),
        fault(RuleId::B1, Step::Raised),
    ];
    let view = window(Language::Ja, &display, 60);
    assert!(view.line.is_none());
    assert_eq!(view.notices.len(), 1);
    assert_eq!(
        view.notices[0].headline,
        "トラッカー2（…A001）がつながりました"
    );
    assert_eq!(view.notices[0].tone, Some(Overall::Ok));
    assert!(view.notices[0].action.is_none());
}

#[test]
fn unreadable_data_dims_retained_disconnect_notice_and_keeps_overall_wait_color() {
    use crate::ui::style;

    let display = DisplayModel {
        overall: Overall::Fault,
        greyed: true,
        line: Some(Line::Health(WatchHealth::Unreadable)),
        faults: vec![fault(RuleId::R4, Step::Raised)],
        ..waiting()
    };
    let view = window(Language::Ja, &display, 60);
    assert_eq!(view.overall, Overall::Waiting);
    assert_eq!(
        style::overall(view.overall),
        (DeviceTone::Waiting, [0x4b, 0xa3, 0xff])
    );
    assert_eq!(view.notices.len(), 1);
    let notice = &view.notices[0];
    assert_eq!(notice.headline, "トラッカー2（…A001）の接続が切れました");
    assert_eq!(
        style::notice(notice.tone, view.greyed),
        (DeviceTone::Fault, [0x8b, 0x94, 0xa4], [0xa2, 0xab, 0xba])
    );
    assert_eq!(
        style::notice(notice.tone, false),
        (DeviceTone::Fault, [0xff, 0x72, 0x66], [0xec, 0xef, 0xf4])
    );
}

#[test]
fn tracker_status_words_and_tones_cover_all_connections() {
    use Connection::{Disconnected, Dongle, Usb};
    use DeviceTone as Tone;
    use UserState::{Fault, Ok, Waiting};

    for (connection, state, word, tone) in [
        (Disconnected, None, "未接続", Tone::Disconnected),
        (Disconnected, Some(Fault), "未接続", Tone::Fault),
        (Dongle, Some(Fault), "異常", Tone::Fault),
        (Usb, Some(Fault), "異常", Tone::Fault),
        (Dongle, Some(Waiting), "同期中", Tone::Waiting),
        (Usb, Some(Waiting), "同期中", Tone::Waiting),
        (Dongle, Some(Ok), "接続済み", Tone::Ok),
        (Usb, Some(Ok), "USB接続", Tone::Ok),
    ] {
        let row = row(connection, state);
        let device = device(Language::Ja, &row);
        assert_eq!(device.status, word);
        assert_eq!(device.tone, tone);
        assert_eq!(device.connection, connection);
    }
}

#[test]
fn tracker_names_use_hub_numbers_and_hosts_use_a_separate_marker() {
    let mut numbered = row(Connection::Usb, Some(UserState::Ok));
    numbered.label = TrackerLabel {
        hub_number: Some(HubNumber(7)),
        serial_tail: Some("A001".into()),
        host: true,
    };
    numbered.serial = Some(Serial("EXAMPLE-A001".into()));
    numbered.firmware = Some("0.0.7".into());
    numbered.battery = Some(Battery {
        percent: 80,
        charging: Some(true),
    });
    numbered.host = true;
    let mut display = waiting();
    display.devices = vec![numbered, row(Connection::Disconnected, None)];
    let view = window(Language::Ja, &display, 60);
    let devices = &view.devices;
    assert_eq!(devices[0].name, "VIVE Ultimate Tracker 7");
    assert_eq!(devices[0].serial, Some(("EXAMPLE-", "A001")));
    assert_eq!(devices[0].firmware, Some("0.0.7"));
    assert_eq!(devices[0].battery.unwrap().percent, 80);
    assert!(devices[0].host);
    assert_eq!(devices[1].name, "VIVE Ultimate Tracker");
    assert!(!devices[1].host);
    assert!(devices[1].serial.is_none());
    assert!(devices.iter().all(|device| !device.name.contains("ホスト")));
}

#[test]
fn trial_window_and_setup_show_full_serials_with_the_shared_bold_suffix() {
    let mut display = waiting();
    for serial in ["SYNTHAAAA0001", "SYNTHBBBB0001", "SYNTHCCCC0003"] {
        let mut tracker = row(Connection::Dongle, Some(UserState::Ok));
        tracker.serial = Some(Serial(serial.into()));
        display.devices.push(tracker);
    }
    assert_eq!(trial_serial_tail_length(&display, None), 5);
    let trial = trial_window(Language::Ja, &display, 60);
    assert!(trial.devices[0].serial == Some(("SYNTHAAA", "A0001")));
    assert!(trial.devices[1].serial == Some(("SYNTHBBB", "B0001")));
    assert!(trial.devices[2].serial == Some(("SYNTHCCC", "C0003")));
    assert!(trial_device(Language::Ja, &display.devices[0], 5).serial == trial.devices[0].serial);

    display.devices[0].serial = None;
    assert!(
        trial_window(Language::Ja, &display, 60).devices[0]
            .serial
            .is_none()
    );
    assert!(
        trial_device(Language::Ja, &display.devices[0], 5)
            .serial
            .is_none()
    );
    display.devices[0].serial = Some(Serial("SYNTHAAAA0001".into()));
    assert!(
        trial_window(Language::Ja, &display, 60).devices[0]
            .serial
            .is_some()
    );
}

#[test]
fn pairing_serials_outside_the_display_roster_share_the_same_suffix_width() {
    use openut_runtime::pairing::{Pairing, PairingConfig, PairingInput};
    let mut display = waiting();
    let mut tracker = row(Connection::Dongle, Some(UserState::Ok));
    tracker.serial = Some(Serial("SYNTHAAAA0001".into()));
    display.devices.push(tracker);
    assert_eq!(trial_serial_tail_length(&display, None), 4);
    let mut flow = Pairing::new(PairingConfig::default());
    let slot = openut_runtime::Slot::new(0).unwrap();
    let conn = openut_runtime::ConnId(1);
    flow.apply(0, PairingInput::Connected { slot, conn }, Ok(()));
    flow.apply(
        1,
        PairingInput::Serial {
            slot,
            conn,
            serial: Serial("SYNTHBBBB0001".into()),
        },
        Ok(()),
    );
    let pairing = flow.view();
    let width = trial_serial_tail_length(&display, Some(&pairing));
    assert_eq!(width, 5);
    assert_eq!(
        trial_notice_tail(Some("A0001"), &display, Some(&pairing)),
        Some("A0001")
    );
    assert!(
        trial_window_with_tail_length(Language::Ja, &display, 60, width).devices[0].serial
            == Some(("SYNTHAAA", "A0001"))
    );
    assert!(
        serial_parts(pairing.trackers[0].serial.as_ref().unwrap(), width) == ("SYNTHBBB", "B0001")
    );
}

#[test]
fn short_or_fully_distinguishing_serials_are_all_bold_on_the_three_surfaces() {
    for serial in ["AB12", "A", "SYNTH0001"] {
        let serial = Serial(serial.into());
        assert!(serial_parts(&serial, serial.0.len()) == ("", serial.0.as_str()));
        let mut tracker = row(Connection::Dongle, Some(UserState::Ok));
        tracker.serial = Some(serial.clone());
        let mut display = waiting();
        display.devices.push(tracker);
        assert!(
            trial_window_with_tail_length(Language::Ja, &display, 60, serial.0.len()).devices[0]
                .serial
                == Some(("", serial.0.as_str()))
        );
        assert!(
            trial_device(Language::Ja, &display.devices[0], serial.0.len()).serial
                == Some(("", serial.0.as_str()))
        );
    }
}

#[test]
fn window_count_uses_all_rows_and_hides_unconfirmed_counts() {
    let mut display = waiting();
    assert!(window(Language::Ja, &display, 60).count.is_none());
    display.devices = vec![
        row(Connection::Dongle, Some(UserState::Ok)),
        row(Connection::Usb, Some(UserState::Waiting)),
        row(Connection::Disconnected, None),
    ];
    assert_eq!(
        window(Language::Ja, &display, 60).count.as_deref(),
        Some("現在トラッキング中：1 / 3")
    );
    display.greyed = true;
    let view = window(Language::Ja, &display, 60);
    assert!(view.greyed);
    assert!(view.count.is_none());
    display.greyed = false;
    display.line = Some(Line::HubStopped);
    assert!(window(Language::Ja, &display, 60).count.is_none());
}

#[test]
fn folder_button_follows_the_model_flag_even_when_hub_is_stopped() {
    let mut display = waiting();
    display.line = Some(Line::HubStopped);
    assert!(!window(Language::Ja, &display, 60).pick_folder);
    display.pick_folder = true;
    assert!(window(Language::Ja, &display, 60).pick_folder);
    display.line = Some(Line::Health(WatchHealth::NotFound));
    assert!(window(Language::Ja, &display, 60).pick_folder);
}

#[test]
fn dongle_words_show_connected_disconnected_or_unknown() {
    let mut display = waiting();
    assert_eq!(window(Language::Ja, &display, 60).dongle.text, "—");
    display.dongle = DongleState::Disconnected;
    assert_eq!(window(Language::Ja, &display, 60).dongle.text, "未接続");
    display.dongle = DongleState::Connected;
    assert_eq!(window(Language::Ja, &display, 60).dongle.text, "接続済み");
}

#[test]
fn calibrating_uses_the_waiting_indicator_without_global_guidance() {
    let mut display = waiting();
    display.map = MapView::Ready;
    display.calibration = CalibrationView::Done;
    let before_display = display.clone();
    let before = trial_window(Language::Ja, &before_display, 60);
    display.calibration = CalibrationView::Calibrating;
    let during = trial_window(Language::Ja, &display, 60);
    assert_eq!(
        during.calibration,
        StatusValue::known("校正中", DeviceTone::Waiting)
    );
    assert_eq!(during.overall, before.overall);
    assert_eq!(during.map, before.map);
    assert_eq!(during.greyed, before.greyed);
    assert_eq!(during.notices.len(), before.notices.len());
    assert_eq!(
        during
            .line
            .as_ref()
            .map(|line| (&line.headline, &line.action)),
        before
            .line
            .as_ref()
            .map(|line| (&line.headline, &line.action))
    );
}

#[test]
fn watcher_status_rows_keep_the_last_text_with_muted_indicators() {
    use crate::ui::style;

    let mut display = waiting();
    let startup = window(Language::Ja, &display, 60);
    assert_eq!(startup.map, StatusValue::UNKNOWN);
    assert_eq!(startup.calibration, StatusValue::UNKNOWN);

    display.map = MapView::Ready;
    display.calibration = CalibrationView::Needed;
    let ready = StatusValue::known("準備完了", DeviceTone::Ok);
    let needs_calibration = StatusValue::known("必要", DeviceTone::Fault);
    let current = window(Language::Ja, &display, 60);
    assert_eq!(
        (current.map, current.calibration),
        (ready, needs_calibration)
    );
    assert_eq!(
        style::status_value(current.map.tone, current.greyed),
        (
            Some((DeviceTone::Ok, style::indicator(DeviceTone::Ok))),
            style::INK
        )
    );

    display.greyed = true;
    display.line = Some(Line::Health(WatchHealth::Unreadable));
    let stale = window(Language::Ja, &display, 60);
    assert_eq!((stale.map, stale.calibration), (ready, needs_calibration));
    for row in [stale.map, stale.calibration] {
        assert_eq!(
            style::status_value(row.tone, stale.greyed),
            (row.tone.map(|tone| (tone, style::MUTED)), style::INK_2)
        );
    }
}

#[test]
fn full_display_serials_never_become_power_or_setup_guidance_tails() {
    use openut_runtime::power::{PowerAction, PowerState, PowerView};
    use openut_runtime::{ConnId, Slot};
    let mut display = waiting();
    for (index, serial) in ["AB12", "SYNTHAB12", "SYNTH-GOOD-0003"]
        .into_iter()
        .enumerate()
    {
        let mut tracker = row(
            if index == 0 {
                Connection::Disconnected
            } else {
                Connection::Dongle
            },
            Some(UserState::Ok),
        );
        tracker.label.hub_number = Some(HubNumber(index as u16 + 1));
        tracker.serial = Some(Serial(serial.into()));
        display.devices.push(tracker);
    }
    let shown = trial_window(Language::Ja, &display, 60);
    assert_eq!(shown.devices[0].serial, Some(("", "AB12")));
    assert_eq!(shown.devices[0].notice_tail, None);
    assert_eq!(shown.devices[1].serial, Some(("SYNT", "HAB12")));
    assert_eq!(shown.devices[1].notice_tail, None);
    assert_eq!(shown.devices[2].notice_tail, Some("-0003"));
    let power = PowerView {
        identifying: [false; 5],
        slots: [PowerState::Idle; Slot::COUNT],
        all_off_enabled: true,
        failures: [true; Slot::COUNT],
        blocked: None,
    };
    let notice = crate::ui::power::failure_notice(
        Language::Ja,
        &shown.devices[1],
        Some(PowerAction::Off {
            slot: Slot::new(1).unwrap(),
            conn: ConnId(1),
        }),
        &power,
    )
    .unwrap();
    assert!(!notice.headline.contains("AB12"));
    assert!(!notice.headline.contains("SYNTHAB12"));
    assert_eq!(safe_notice_tail(Some(""), &display), None);
    assert_eq!(safe_notice_tail(Some("BAD\nTAIL"), &display), None);
    let mut flow =
        openut_runtime::pairing::Pairing::new(openut_runtime::pairing::PairingConfig::default());
    let slot = Slot::new(0).unwrap();
    let conn = ConnId(1);
    flow.apply(
        0,
        openut_runtime::pairing::PairingInput::Connected { slot, conn },
        Ok(()),
    );
    flow.apply(
        1,
        openut_runtime::pairing::PairingInput::Serial {
            slot,
            conn,
            serial: Serial("0003".into()),
        },
        Ok(()),
    );
    let pairing = flow.view();
    assert_eq!(
        trial_notice_tail(Some("-0003"), &display, Some(&pairing)),
        None
    );
}
