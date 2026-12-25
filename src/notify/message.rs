use openut_core::display::FaultRow;
use openut_core::notice::Notice;
use openut_core::rules::{RuleId, Step};
use openut_core::tracker::{HubNumber, TrackerLabel};

const UNKNOWN_HOST: &str = "★マークのトラッカー";

pub struct NoticeText {
    pub headline: String,
    pub action: Option<String>,
}

pub(super) fn notice_text(notice: &Notice, tracking_wait_s: u64) -> Option<NoticeText> {
    rule_text(
        notice.rule,
        notice.step,
        &notice.target,
        notice.host.as_ref(),
        notice.battery_percent,
        tracking_wait_s,
    )
}

/// Uses the labels currently shown by the watcher window.
pub fn fault_text(row: &FaultRow, tracking_wait_s: u64) -> Option<NoticeText> {
    rule_text(
        row.rule,
        row.step,
        &row.target,
        row.host.as_ref(),
        None,
        tracking_wait_s,
    )
}

fn rule_text(
    rule: RuleId,
    step: Step,
    target: &TrackerLabel,
    host: Option<&TrackerLabel>,
    battery_percent: Option<u8>,
    tracking_wait_s: u64,
) -> Option<NoticeText> {
    let target = tracker_label(target);
    let (headline, action) = match (rule, step) {
        (RuleId::R1, step @ (Step::Raised | Step::Escalated)) => (
            match step {
                Step::Raised => "トラッキングが始まりません",
                _ => "まだトラッキングが始まりません",
            }
            .into(),
            Some(format!("{target}の電源だけを入れ直してください")),
        ),
        (RuleId::R1, Step::Resolved) => ("トラッキングが始まりました".into(), None),
        (RuleId::R2, Step::Raised) => {
            let host = host.map_or_else(|| UNKNOWN_HOST.into(), tracker_label);
            (
                format!("{target}の準備に時間がかかっています"),
                Some(format!("{host}の近くに置いて、待ってください")),
            )
        }
        (RuleId::R3, Step::Raised) => (
            format!("{target}のトラッキングが始まりません"),
            Some("カメラを外向きにして、胸の前に持ってください".into()),
        ),
        (RuleId::R4, Step::Raised) => (
            format!("{target}の接続が切れました"),
            Some("電源が入っているか確かめてください".into()),
        ),
        (RuleId::R4, Step::Resolved) => (format!("{target}がつながりました"), None),
        (RuleId::R5, Step::Raised) => (
            format!(
                "{target}のトラッキングが{}以上止まっています",
                duration(tracking_wait_s)
            ),
            Some("カメラが隠れていないか、周りが暗くないかを確認してください".into()),
        ),
        (RuleId::B1, Step::Raised) => {
            let mut headline = format!("{target}の電池が少なくなっています");
            if let Some(percent) = battery_percent {
                headline.push_str(&format!("（残り{percent}%）"));
            }
            (headline, Some("充電してください".into()))
        }
        (RuleId::N2, Step::Raised) => (
            format!("{target}の接続が切れました"),
            Some("電源ボタンを押して、電源を入れてください".into()),
        ),
        _ => return None,
    };
    Some(NoticeText { headline, action })
}

fn tracker_label(label: &TrackerLabel) -> String {
    match (&label.serial_tail, label.hub_number) {
        (Some(tail), Some(HubNumber(number))) => format!("トラッカー{number}（…{tail}）"),
        (Some(tail), None) => format!("トラッカー（…{tail}）"),
        (None, _) if label.host => UNKNOWN_HOST.into(),
        (None, _) => "トラッカー".into(),
    }
}

fn duration(seconds: u64) -> String {
    let mut duration = String::new();
    for (count, unit) in [
        (seconds / 3600, "時間"),
        (seconds / 60 % 60, "分"),
        (seconds % 60, "秒"),
    ] {
        if count > 0 {
            duration.push_str(&count.to_string());
            duration.push_str(unit);
        }
    }
    if duration.is_empty() {
        duration.push_str("0秒");
    }
    duration
}

#[cfg(test)]
pub(super) mod tests {
    use openut_core::notice::route;
    use openut_core::time::LogTime;

    use super::*;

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
            let text = notice_text(&notice, 3690).unwrap();
            assert_eq!(text.headline, headline);
            assert_eq!(text.action.as_deref(), action);
            for word in forbidden {
                assert!(!text.headline.contains(word));
                assert!(!text.action.as_deref().unwrap_or_default().contains(word));
            }
        }
        let mut ended = notice(R1);
        ended.step = Ended;
        assert!(notice_text(&ended, 3690).is_none());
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
            assert_eq!(tracker_label(&label), expected);
        }
        let mut test_notice = notice(RuleId::R1);
        test_notice.target = TrackerLabel {
            host: true,
            ..TrackerLabel::default()
        };
        assert!(
            notice_text(&test_notice, 90)
                .unwrap()
                .action
                .unwrap()
                .starts_with("★マークのトラッカーの電源だけを")
        );
        let host = notice(RuleId::R1).target;
        let mut test_notice = notice(RuleId::R2);
        test_notice.host = Some(host);
        assert_eq!(
            notice_text(&test_notice, 90).unwrap().action.as_deref(),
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
            assert_eq!(duration(seconds), expected);
        }
    }
}
