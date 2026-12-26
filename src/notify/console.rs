use std::io::{self, Write};

use openut_core::notice::Notice;
use openut_core::rules::R5Config;

use super::NoticeSink;
use super::message::{NoticeText, notice_text};

pub struct Console<W> {
    out: W,
    tracking_wait_s: u64,
}

impl<W: Write> Console<W> {
    pub fn new(out: W) -> Self {
        Self {
            out,
            tracking_wait_s: R5Config::default().wait_s,
        }
    }

    pub fn with_tracking_wait_s(mut self, seconds: u64) -> Self {
        self.tracking_wait_s = seconds;
        self
    }
}

impl<W: Write> NoticeSink for Console<W> {
    fn push(&mut self, notice: &Notice) -> io::Result<()> {
        if !notice.push {
            return Ok(());
        }
        let Some(line) = notice_line(notice, self.tracking_wait_s) else {
            return Ok(());
        };
        writeln!(self.out, "{line}")?;
        self.out.flush()
    }
}

pub(crate) fn notice_line(notice: &Notice, tracking_wait_s: u64) -> Option<String> {
    let NoticeText {
        mut headline,
        action,
    } = notice_text(crate::language::Language::Ja, notice, tracking_wait_s)?;
    if notice.repetitions > 1 {
        headline.push_str(&format!("（{}回）", notice.repetitions));
    }
    if notice.other_count > 0 {
        headline.push_str(&format!("（ほか{}件）", notice.other_count));
    }
    headline.push('。');
    if let Some(action) = action {
        headline.push_str(&action);
        headline.push('。');
    }
    Some(headline)
}

#[cfg(test)]
mod tests {
    use openut_core::notice::Channel;
    use openut_core::rules::RuleId;

    use super::*;
    use crate::notify::message::tests::notice;

    #[test]
    fn writes_one_japanese_line_with_the_grouped_frozen_label() {
        let mut output = Vec::new();
        let mut notice = notice(RuleId::B1);
        notice.other_count = 3;
        let mut console = Console::new(&mut output);
        console.push(&notice).unwrap();
        notice.push = false;
        console.push(&notice).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "トラッカー2（…0001）の電池が少なくなっています（残り19%）（ほか3件）。充電してください。\n"
        );
    }

    #[test]
    fn skips_display_only_notices() {
        let mut output = Vec::new();
        let mut console = Console::new(&mut output);
        for rule in [RuleId::R4, RuleId::R5] {
            let mut display_only = notice(rule);
            display_only.push = false;
            console.push(&display_only).unwrap();
        }
        assert!(output.is_empty());
    }

    #[test]
    fn writes_pushes_even_when_their_channel_is_vr() {
        let mut output = Vec::new();
        let mut notice = notice(RuleId::B1);
        notice.channel = Some(Channel::Vr);
        Console::new(&mut output).push(&notice).unwrap();
        assert!(!output.is_empty());
    }
}
