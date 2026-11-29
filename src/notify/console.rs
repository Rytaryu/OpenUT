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
        let Some(NoticeText {
            mut headline,
            action,
        }) = notice_text(notice, self.tracking_wait_s)
        else {
            return Ok(());
        };
        if notice.repetitions > 1 {
            headline.push_str(&format!("（{}回）", notice.repetitions));
        }
        if notice.other_count > 0 {
            headline.push_str(&format!("（ほか{}件）", notice.other_count));
        }
        if let Some(action) = action {
            writeln!(self.out, "{headline}。{action}。")?;
        } else {
            writeln!(self.out, "{headline}。")?;
        }
        self.out.flush()
    }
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
        let mut notice = notice(RuleId::R4);
        notice.repetitions = 2;
        notice.other_count = 3;
        let mut console = Console::new(&mut output);
        console.push(&notice).unwrap();
        notice.push = false;
        console.push(&notice).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "トラッカー2（…0001）の接続が切れました（2回）（ほか3件）。電源が入っているか確かめてください。\n"
        );
    }

    #[test]
    fn describes_the_configured_tracking_wait() {
        let mut output = Vec::new();
        Console::new(&mut output)
            .with_tracking_wait_s(45)
            .push(&notice(RuleId::R5))
            .unwrap();
        assert!(String::from_utf8(output).unwrap().contains("45秒以上"));
    }

    #[test]
    fn writes_pushes_even_when_their_channel_is_vr() {
        let mut output = Vec::new();
        let mut notice = notice(RuleId::R4);
        notice.channel = Channel::Vr;
        Console::new(&mut output).push(&notice).unwrap();
        assert!(!output.is_empty());
    }
}
