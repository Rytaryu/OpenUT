//! Format desktop notices and deliver them through the Windows notification center.

use openut_core::notice::{Channel, Notice};
use openut_core::rules::{RuleId, Step};

use super::message::grouped_text;
use crate::language::Language;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::DesktopToast;

struct ToastText {
    app_id: &'static str,
    title: String,
    body: Option<String>,
    attribution: Option<&'static str>,
    logo: Logo,
}

#[derive(Clone, Copy)]
struct ToastIdentity {
    app_id: &'static str,
    attribution: Option<&'static str>,
}

fn toast_identity(installed: bool, powershell_id: &'static str) -> ToastIdentity {
    ToastIdentity {
        app_id: if installed {
            crate::installer::APP_USER_MODEL_ID
        } else {
            powershell_id
        },
        attribution: (!installed).then_some("OpenUT"),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Logo {
    Ok,
    Fault,
    Battery,
}

impl Logo {
    fn asset(self) -> (&'static str, &'static [u8]) {
        match self {
            Self::Ok => (
                "toast-ok-96.png",
                include_bytes!("../../docs/design/ui/icons/toast-ok-96.png"),
            ),
            Self::Fault => (
                "toast-fault-96.png",
                include_bytes!("../../docs/design/ui/icons/toast-fault-96.png"),
            ),
            Self::Battery => (
                "toast-battery-96.png",
                include_bytes!("../../docs/design/ui/icons/toast-battery-96.png"),
            ),
        }
    }
}

fn toast_text(
    language: Language,
    notice: &Notice,
    tracking_wait_s: u64,
    identity: ToastIdentity,
) -> Option<ToastText> {
    if !notice.push || notice.channel != Some(Channel::Desktop) {
        return None;
    }
    let message = grouped_text(language, notice, tracking_wait_s, true)?;
    let mut phrases: Vec<_> = message.headline.split('|').map(str::to_owned).collect();
    // Japanese keeps the count phrase together, including each digit. This is
    // a wrapping hint applied to the complete translated headline.
    if language == Language::Ja
        && notice.other_count > 0
        && let Some(grouped) = phrases.last_mut()
    {
        *grouped = grouped
            .chars()
            .map(|c| c.to_string())
            .collect::<Vec<_>>()
            .join("\u{2060}");
    }
    let title = phrases.concat();
    Some(ToastText {
        app_id: identity.app_id,
        title,
        body: message.action.map(|mut action| {
            action.push('\n');
            action
        }),
        attribution: identity.attribution,
        logo: if notice.rule == RuleId::B1 {
            Logo::Battery
        } else if notice.rule == RuleId::R1 && notice.step == Step::Resolved {
            Logo::Ok
        } else {
            Logo::Fault
        },
    })
}

#[cfg(test)]
mod tests {
    use openut_core::rules::{RuleId, Step};

    use super::super::message::tests::notice;
    use super::*;

    // The platform adapter supplies Toast::POWERSHELL_APP_ID unchanged.
    const POWERSHELL_ID: &str = "WindowsPowerShell";

    #[test]
    fn installed_identity_changes_only_the_id_and_attribution() {
        for step in [Step::Raised, Step::Resolved] {
            let mut notice = notice(RuleId::R1);
            notice.step = step;
            let installed = toast_text(
                Language::Ja,
                &notice,
                30,
                toast_identity(true, POWERSHELL_ID),
            )
            .unwrap();
            let portable = toast_text(
                Language::Ja,
                &notice,
                30,
                toast_identity(false, POWERSHELL_ID),
            )
            .unwrap();
            assert_eq!(installed.app_id, "Rytaryu.OpenUT");
            assert_eq!(installed.attribution, None);
            assert_eq!(portable.app_id, POWERSHELL_ID);
            assert_eq!(portable.attribution, Some("OpenUT"));
            assert_eq!(installed.title, portable.title);
            assert_eq!(installed.body, portable.body);
            assert_eq!(installed.logo, portable.logo);
        }
    }

    #[test]
    fn formats_the_title_action_and_optional_powershell_attribution() {
        let mut notice = notice(RuleId::R1);
        let toast = toast_text(
            Language::Ja,
            &notice,
            30,
            toast_identity(true, POWERSHELL_ID),
        )
        .unwrap();
        assert_eq!(toast.app_id, "Rytaryu.OpenUT");
        assert_eq!(toast.title, "トラッキングが始まりません");
        assert_eq!(
            toast.body.as_deref(),
            Some("トラッカー2（…0001）の電源だけを入れ直してください。\n")
        );
        assert_eq!(toast.attribution, None);

        notice.step = Step::Resolved;
        let toast = toast_text(
            Language::Ja,
            &notice,
            30,
            toast_identity(false, POWERSHELL_ID),
        )
        .unwrap();
        assert_eq!(toast.app_id, POWERSHELL_ID);
        assert_eq!(toast.title, "トラッキングが始まりました");
        assert_eq!(toast.body, None);
        assert_eq!(toast.attribution, Some("OpenUT"));
    }

    #[test]
    fn keeps_the_grouped_count_together_and_filters_other_notices() {
        let mut notice = notice(RuleId::B1);
        notice.other_count = 12;
        let toast = toast_text(
            Language::Ja,
            &notice,
            30,
            toast_identity(false, POWERSHELL_ID),
        )
        .unwrap();
        assert_eq!(
            toast.title,
            "トラッカー2（…0001）の電池が少なくなっています（残り19%）（\u{2060}ほ\u{2060}か\u{2060}1\u{2060}2\u{2060}件\u{2060}）"
        );
        assert_eq!(toast.body.as_deref(), Some("充電してください。\n"));
        assert_eq!(toast.attribution, Some("OpenUT"));
        assert_eq!(toast.logo, Logo::Battery);

        notice.channel = Some(Channel::Vr);
        assert!(
            toast_text(
                Language::Ja,
                &notice,
                30,
                toast_identity(true, POWERSHELL_ID)
            )
            .is_none()
        );
        notice.channel = Some(Channel::Desktop);
        notice.push = false;
        assert!(
            toast_text(
                Language::Ja,
                &notice,
                30,
                toast_identity(true, POWERSHELL_ID)
            )
            .is_none()
        );
        notice.push = true;
        notice.channel = None;
        assert!(
            toast_text(
                Language::Ja,
                &notice,
                30,
                toast_identity(true, POWERSHELL_ID)
            )
            .is_none()
        );
    }

    #[test]
    fn a_single_grouped_battery_notice_without_a_percentage_keeps_the_old_joiners() {
        let mut notice = notice(RuleId::B1);
        notice.other_count = 1;
        notice.battery_percent = None;
        let toast = toast_text(
            Language::Ja,
            &notice,
            30,
            toast_identity(true, POWERSHELL_ID),
        )
        .unwrap();
        assert_eq!(
            toast.title,
            "トラッカー2（…0001）の電池が少なくなっています（\u{2060}ほ\u{2060}か\u{2060}1\u{2060}件\u{2060}）"
        );
        assert_eq!(toast.body.as_deref(), Some("充電してください。\n"));
    }

    #[test]
    fn desktop_notices_select_the_approved_battery_fault_and_resolved_assets() {
        for (rule, step, expected, bytes) in [
            (
                RuleId::B1,
                Step::Raised,
                "toast-battery-96.png",
                include_bytes!("../../docs/design/ui/icons/toast-battery-96.png").as_slice(),
            ),
            (
                RuleId::R1,
                Step::Raised,
                "toast-fault-96.png",
                include_bytes!("../../docs/design/ui/icons/toast-fault-96.png").as_slice(),
            ),
            (
                RuleId::R1,
                Step::Resolved,
                "toast-ok-96.png",
                include_bytes!("../../docs/design/ui/icons/toast-ok-96.png").as_slice(),
            ),
        ] {
            let mut notice = notice(rule);
            notice.step = step;
            let text = toast_text(
                Language::Ja,
                &notice,
                30,
                toast_identity(false, POWERSHELL_ID),
            )
            .unwrap();
            assert_eq!(text.logo.asset(), (expected, bytes));
        }
    }
}
