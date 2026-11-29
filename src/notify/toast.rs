//! Format desktop notices and deliver them through the Windows notification center.

use openut_core::notice::{Channel, Notice};
use openut_core::rules::{RuleId, Step};

use super::message::notice_text;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::DesktopToast;

struct ToastText {
    title: String,
    body: Option<String>,
    attribution: Option<&'static str>,
}

fn toast_text(notice: &Notice, tracking_wait_s: u64, use_powershell_id: bool) -> Option<ToastText> {
    if !notice.push
        || notice.channel != Channel::Desktop
        || (notice.rule == RuleId::R4 && notice.step == Step::Resolved)
    {
        return None;
    }
    let message = notice_text(notice, tracking_wait_s)?;
    let mut title = message.headline;
    if notice.other_count > 0 {
        let grouped = format!("（ほか{}件）", notice.other_count);
        for (index, character) in grouped.chars().enumerate() {
            if index != 0 {
                title.push('\u{2060}');
            }
            title.push(character);
        }
    }
    Some(ToastText {
        title,
        body: message
            .action
            .map(|action| format!("{}。\n", action.replace('。', "。\n"))),
        attribution: use_powershell_id.then_some("OpenUT"),
    })
}

#[cfg(test)]
mod tests {
    use super::super::message::tests::notice;
    use super::*;

    #[test]
    fn formats_the_title_action_and_optional_powershell_attribution() {
        let mut notice = notice(RuleId::R1);
        let toast = toast_text(&notice, 30, false).unwrap();
        assert_eq!(toast.title, "トラッキングが始まりません");
        assert_eq!(
            toast.body.as_deref(),
            Some(
                "トラッカー2（…0001）の電源だけを入れ直してください。\nほかのトラッカーとドングルは、そのままにしてください。\n"
            )
        );
        assert_eq!(toast.attribution, None);

        notice.step = Step::Resolved;
        let toast = toast_text(&notice, 30, true).unwrap();
        assert_eq!(toast.title, "トラッキングが始まらない問題が直りました");
        assert_eq!(toast.body, None);
        assert_eq!(toast.attribution, Some("OpenUT"));
    }

    #[test]
    fn keeps_the_grouped_count_together_and_filters_other_notices() {
        let mut notice = notice(RuleId::R4);
        notice.other_count = 12;
        let toast = toast_text(&notice, 30, true).unwrap();
        assert_eq!(
            toast.title,
            "トラッカー2（…0001）の接続が切れました（\u{2060}ほ\u{2060}か\u{2060}1\u{2060}2\u{2060}件\u{2060}）"
        );
        assert_eq!(
            toast.body.as_deref(),
            Some("電源が入っているか確かめてください。\n")
        );
        assert_eq!(toast.attribution, Some("OpenUT"));

        notice.channel = Channel::Vr;
        assert!(toast_text(&notice, 30, false).is_none());
        notice.channel = Channel::Desktop;
        notice.push = false;
        assert!(toast_text(&notice, 30, false).is_none());
        notice.push = true;
        notice.step = Step::Resolved;
        assert!(toast_text(&notice, 30, false).is_none());
    }
}
