use openut_core::display::FaultRow;
use openut_core::notice::Notice;
use openut_core::rules::{RuleId, Step};
use openut_core::tracker::TrackerLabel;

use crate::language::Language;
use crate::text::{common, notice};

pub struct NoticeText {
    pub headline: String,
    pub action: Option<String>,
}

pub(super) fn notice_text(
    language: Language,
    notice: &Notice,
    tracking_wait_s: u64,
) -> Option<NoticeText> {
    rule_text(language, notice, tracking_wait_s, false, false).map(plain)
}

/// Grouping belongs to the complete headline, not to an appended sentence part.
#[cfg(any(windows, test))]
pub(super) fn grouped_text(
    language: Language,
    notice: &Notice,
    tracking_wait_s: u64,
    toast: bool,
) -> Option<NoticeText> {
    rule_text(language, notice, tracking_wait_s, true, toast)
}

/// Uses the labels currently shown by the watcher window.
pub fn fault_text(language: Language, row: &FaultRow, tracking_wait_s: u64) -> Option<NoticeText> {
    headline_and_action(
        language,
        row.rule,
        row.step,
        &row.target,
        row.host.as_ref(),
        None,
        tracking_wait_s,
        0,
        false,
    )
    .map(plain)
}

fn plain(mut text: NoticeText) -> NoticeText {
    text.headline = text.headline.replace('|', "");
    text.action = text.action.map(|action| action.replace('|', ""));
    text
}

fn rule_text(
    language: Language,
    value: &Notice,
    tracking_wait_s: u64,
    grouped: bool,
    toast: bool,
) -> Option<NoticeText> {
    headline_and_action(
        language,
        value.rule,
        value.step,
        &value.target,
        value.host.as_ref(),
        value.battery_percent,
        tracking_wait_s,
        if grouped { value.other_count } else { 0 },
        toast,
    )
}

#[allow(clippy::too_many_arguments)]
fn headline_and_action(
    language: Language,
    rule: RuleId,
    step: Step,
    target: &TrackerLabel,
    host: Option<&TrackerLabel>,
    battery_percent: Option<u8>,
    tracking_wait_s: u64,
    count: usize,
    toast: bool,
) -> Option<NoticeText> {
    let target = tracker_label(language, target);
    // Each branch selects a complete sentence, including its optional count.
    let headline = match (rule, step) {
        (RuleId::R1, Step::Raised) => match count {
            0 => notice::tracking_not_started(language).into(),
            1 => notice::tracking_not_started_one(language, count),
            _ => notice::tracking_not_started_many(language, count),
        },
        (RuleId::R1, Step::Escalated) => match count {
            0 => notice::tracking_still_not_started(language).into(),
            1 => notice::tracking_still_not_started_one(language, count),
            _ => notice::tracking_still_not_started_many(language, count),
        },
        (RuleId::R1, Step::Resolved) => match count {
            0 => notice::tracking_started(language).into(),
            1 => notice::tracking_started_one(language, count),
            _ => notice::tracking_started_many(language, count),
        },
        (RuleId::R2, Step::Raised) => match count {
            0 => notice::preparing_slowly(language, &target),
            1 => notice::preparing_slowly_one(language, &target, count),
            _ => notice::preparing_slowly_many(language, &target, count),
        },
        (RuleId::R3, Step::Raised) => match count {
            0 => notice::tracker_not_started(language, &target),
            1 => notice::tracker_not_started_one(language, &target, count),
            _ => notice::tracker_not_started_many(language, &target, count),
        },
        (RuleId::R4 | RuleId::N2, Step::Raised) => match count {
            0 => common::connection_lost(language, &target),
            1 => notice::connection_lost_one(language, &target, count),
            _ => notice::connection_lost_many(language, &target, count),
        },
        (RuleId::R4, Step::Resolved) => match count {
            0 => notice::connected(language, &target),
            1 => notice::connected_one(language, &target, count),
            _ => notice::connected_many(language, &target, count),
        },
        (RuleId::R5, Step::Raised) => match count {
            0 => notice::tracking_stopped(language, &target, duration(language, tracking_wait_s)),
            1 => notice::tracking_stopped_one(
                language,
                &target,
                duration(language, tracking_wait_s),
                count,
            ),
            _ => notice::tracking_stopped_many(
                language,
                &target,
                duration(language, tracking_wait_s),
                count,
            ),
        },
        (RuleId::B1, Step::Raised) => match battery_percent {
            Some(percent) => match count {
                0 => notice::battery_low_percent(language, &target, percent),
                1 => notice::battery_low_percent_one(language, &target, percent, count),
                _ => notice::battery_low_percent_many(language, &target, percent, count),
            },
            None => match count {
                0 => notice::battery_low(language, &target),
                1 => notice::battery_low_one(language, &target, count),
                _ => notice::battery_low_many(language, &target, count),
            },
        },
        _ => return None,
    };
    let action = if step == Step::Resolved {
        None
    } else {
        Some(match (rule, toast) {
            (RuleId::R1, false) => notice::restart_tracker(language, &target),
            (RuleId::R1, true) => notice::restart_tracker_toast(language, &target),
            (RuleId::R2, _) => {
                let host = host.map_or_else(
                    || common::tracker_host(language).to_owned(),
                    |host| tracker_label(language, host),
                );
                if toast {
                    notice::wait_near_host_toast(language, host)
                } else {
                    notice::wait_near_host(language, host)
                }
            }
            (RuleId::R3, false) => notice::show_cameras(language).into(),
            (RuleId::R3, true) => notice::show_cameras_toast(language).into(),
            (RuleId::R4, false) => notice::check_power(language).into(),
            (RuleId::R4, true) => notice::check_power_toast(language).into(),
            (RuleId::R5, false) => common::check_camera(language).replace('|', ""),
            (RuleId::R5, true) => notice::check_camera_toast(language).into(),
            (RuleId::B1, false) => notice::charge(language).into(),
            (RuleId::B1, true) => notice::charge_toast(language).into(),
            (RuleId::N2, false) => common::press_power_button(language).into(),
            (RuleId::N2, true) => notice::press_power_button_toast(language).into(),
        })
    };
    Some(NoticeText { headline, action })
}

fn tracker_label(language: Language, label: &TrackerLabel) -> String {
    match (&label.serial_tail, label.hub_number) {
        (Some(tail), Some(number)) => common::tracker_number_tail(language, number.0, tail),
        (Some(tail), None) => common::tracker_tail(language, tail),
        (None, _) if label.host => common::tracker_host(language).into(),
        (None, _) => common::tracker(language).into(),
    }
}

fn duration(language: Language, seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match (hours > 0, minutes > 0, seconds > 0) {
        (true, true, true) => {
            common::duration_hours_minutes_seconds(language, hours, minutes, seconds)
        }
        (true, true, false) => common::duration_hours_minutes(language, hours, minutes),
        (true, false, true) => common::duration_hours_seconds(language, hours, seconds),
        (true, false, false) => common::duration_hours(language, hours),
        (false, true, true) => common::duration_minutes_seconds(language, minutes, seconds),
        (false, true, false) => common::duration_minutes(language, minutes),
        (false, false, _) => common::duration_seconds(language, seconds),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use openut_core::notice::route;
    use openut_core::time::LogTime;

    use super::*;
    use openut_core::tracker::HubNumber;
    const JA: Language = Language::Ja;

    pub(in crate::notify) fn notice(rule: RuleId) -> Notice {
        Notice {
            rule,
            tracker: None,
            episode: 1,
            serial: None,
            conn: None,
            step: Step::Raised,
            at: LogTime(0),
            target: TrackerLabel {
                hub_number: Some(HubNumber(2)),
                serial_tail: Some("0001".into()),
                host: false,
            },
            host: None,
            repetitions: 1,
            other_count: 0,
            push: true,
            priority: 1,
            channel: route(rule, false),
            battery_percent: (rule == RuleId::B1).then_some(19),
        }
    }

    #[test]
    fn matches_the_notice_copy_for_each_supported_step() {
        use RuleId::*;
        use Step::*;

        let reset = Some("トラッカー2（…0001）の電源だけを入れ直してください");
        let cases = [
            (R1, Raised, "トラッキングが始まりません", reset),
            (R1, Escalated, "まだトラッキングが始まりません", reset),
            (R1, Resolved, "トラッキングが始まりました", None),
            (
                R2,
                Raised,
                "トラッカー2（…0001）の準備に時間がかかっています",
                Some("★マークのトラッカーの近くに置いて、待ってください"),
            ),
            (
                R3,
                Raised,
                "トラッカー2（…0001）のトラッキングが始まりません",
                Some("カメラを外向きにして、胸の前に持ってください"),
            ),
            (
                R4,
                Raised,
                "トラッカー2（…0001）の接続が切れました",
                Some("電源が入っているか確かめてください"),
            ),
            (R4, Resolved, "トラッカー2（…0001）がつながりました", None),
            (
                R5,
                Raised,
                "トラッカー2（…0001）のトラッキングが1時間1分30秒以上止まっています",
                Some("カメラが隠れていないか、周りが暗くないかを確認してください"),
            ),
            (
                B1,
                Raised,
                "トラッカー2（…0001）の電池が少なくなっています（残り19%）",
                Some("充電してください"),
            ),
            (
                N2,
                Raised,
                "トラッカー2（…0001）の接続が切れました",
                Some("電源ボタンを押して、電源を入れてください"),
            ),
        ];
        let forbidden = [
            "地図",
            "Wi-Fi",
            "位置合わせ",
            "位置取り直し",
            "見張り",
            "監視",
            "ログ",
            "スロット",
            "エピソード",
            "ホスト",
            "追跡",
            "同期",
            "R1",
            "R2",
            "R3",
            "R4",
            "R5",
            "B1",
            "N2",
            "スタンバイ",
        ];
        for (rule, step, headline, action) in cases {
            let mut notice = notice(rule);
            notice.step = step;
            let text = notice_text(JA, &notice, 3690).unwrap();
            assert_eq!(text.headline, headline);
            assert_eq!(text.action.as_deref(), action);
            for word in forbidden {
                assert!(!text.headline.contains(word));
                assert!(!text.action.as_deref().unwrap_or_default().contains(word));
            }
        }
        let mut ended = notice(R1);
        ended.step = Ended;
        assert!(notice_text(JA, &ended, 3690).is_none());
    }

    #[test]
    fn formats_known_and_unknown_tracker_names() {
        let cases = [
            (
                Some(HubNumber(4)),
                Some("0012"),
                true,
                "トラッカー4（…0012）",
            ),
            (None, Some("0012"), false, "トラッカー（…0012）"),
            (None, None, true, "★マークのトラッカー"),
            (None, None, false, "トラッカー"),
        ];
        for (hub_number, tail, host, expected) in cases {
            let label = TrackerLabel {
                hub_number,
                serial_tail: tail.map(str::to_owned),
                host,
            };
            assert_eq!(tracker_label(JA, &label), expected);
        }
        let mut test_notice = notice(RuleId::R1);
        test_notice.target = TrackerLabel {
            host: true,
            ..TrackerLabel::default()
        };
        assert!(
            notice_text(JA, &test_notice, 90)
                .unwrap()
                .action
                .unwrap()
                .starts_with("★マークのトラッカーの電源だけを")
        );
        let host = notice(RuleId::R1).target;
        let mut test_notice = notice(RuleId::R2);
        test_notice.host = Some(host);
        assert_eq!(
            notice_text(JA, &test_notice, 90).unwrap().action.as_deref(),
            Some("トラッカー2（…0001）の近くに置いて、待ってください")
        );
    }

    #[test]
    fn formats_duration_without_rounding_or_zero_units() {
        for (seconds, expected) in [
            (0, "0秒"),
            (45, "45秒"),
            (60, "1分"),
            (90, "1分30秒"),
            (3600, "1時間"),
            (3690, "1時間1分30秒"),
        ] {
            assert_eq!(duration(JA, seconds), expected);
        }
    }

    #[test]
    fn duration_uses_complete_items_when_only_minutes_or_seconds_are_zero() {
        assert_eq!(duration(JA, 3601), "1時間1秒");
        assert_eq!(duration(JA, 3660), "1時間1分");
    }
}
