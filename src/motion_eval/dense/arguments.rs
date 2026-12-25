//! The options that belong to `--dense`.

use std::ffi::{OsStr, OsString};

use super::super::replay::LENGTHS;
use super::super::{USAGE, long::micros};
use super::{DenseSettings, Range, Segment, Skip};

const RANGE_ERROR: &str = "--segment または --skip の名前、夜、範囲を確認できませんでした。openut motion eval --help で指定方法を確認してください。";
const OVERLAP_ERROR: &str =
    "--segment の範囲が重なっています。同じ夜の範囲を重ならないように分けてください。";
const FLAGS: [&str; 5] = [
    "--dense",
    "--lengths",
    "--together-feet",
    "--segment",
    "--skip",
];
const DEFAULT_LENGTHS: [u64; 2] = [10_000_000, 30_000_000];

/// Collects the options in any order; `finish` checks them together.
#[derive(Debug, Default)]
pub struct Arguments {
    step_us: Option<u64>,
    lengths_us: Option<Vec<u64>>,
    together_feet: bool,
    segments: Vec<Segment>,
    skips: Vec<Skip>,
    novel_lev: Option<f64>,
}

/// Plain decimal seconds. A sign or an exponent would hide inside a range.
fn seconds(text: &str) -> Option<f64> {
    text.bytes()
        .all(|c| c.is_ascii_digit() || c == b'.')
        .then(|| text.parse().ok())
        .flatten()
        .filter(|value: &f64| value.is_finite())
}

fn lengths(text: &str) -> Option<Vec<u64>> {
    let mut lengths = text
        .split(',')
        .map(|text| seconds(text).map(micros))
        .collect::<Option<Vec<_>>>()?;
    lengths.sort_unstable();
    (lengths.windows(2).all(|pair| pair[0] < pair[1])
        && lengths.iter().all(|length| LENGTHS.contains(length)))
    .then_some(lengths)
}

/// `<night>:<from>-<to>`; nights count from one.
fn range(text: &str) -> Option<Range> {
    let (night, range) = text.split_once(':')?;
    let (from, to) = range.split_once('-')?;
    let range = Range {
        night: night.parse().ok().filter(|night| *night > 0)?,
        from_us: micros(seconds(from)?),
        to_us: micros(seconds(to)?),
    };
    (range.from_us < range.to_us).then_some(range)
}

fn segment(text: &str) -> Option<Segment> {
    let (name, text) = text.split_once('=')?;
    let named = !name.is_empty() && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
    named.then_some(())?;
    Some(Segment {
        name: name.to_owned(),
        range: range(text)?,
    })
}

fn skip(text: &str) -> Option<Skip> {
    // The slot follows a second colon, when there is one.
    let (text, slot) = match text.rsplit_once(':') {
        Some((head, slot)) if head.contains(':') => (head, Some(slot)),
        _ => (text, None),
    };
    let slot = match slot {
        None => None,
        Some(slot) => {
            let mut letters = slot.chars();
            let letter = letters.next().filter(char::is_ascii_alphanumeric)?;
            letters.next().is_none().then_some(Some(letter))?
        }
    };
    Some(Skip {
        range: range(text)?,
        slot,
    })
}

impl Arguments {
    pub fn has(arg: &OsStr) -> bool {
        FLAGS.iter().any(|flag| arg == *flag)
    }

    /// `flag` is one for which `has` holds; `rest` starts with its value.
    pub fn take(
        &mut self,
        flag: &OsStr,
        rest: &mut impl Iterator<Item = OsString>,
    ) -> Result<(), String> {
        let usage = || USAGE.to_owned();
        if flag == "--together-feet" {
            if std::mem::replace(&mut self.together_feet, true) {
                return Err(usage());
            }
            return Ok(());
        }
        let value = rest.next().ok_or_else(usage)?;
        let value = value.to_str().ok_or_else(usage)?;
        match flag.to_str() {
            Some("--dense") if self.step_us.is_none() => {
                let step = seconds(value).filter(|step| (1.0..=30.0).contains(step));
                self.step_us = Some(micros(step.ok_or_else(usage)?));
            }
            Some("--lengths") if self.lengths_us.is_none() => {
                self.lengths_us = Some(lengths(value).ok_or_else(usage)?);
            }
            Some("--segment") => self.segments.push(segment(value).ok_or(RANGE_ERROR)?),
            Some("--skip") => self.skips.push(skip(value).ok_or(RANGE_ERROR)?),
            _ => return Err(usage()),
        }
        Ok(())
    }

    /// The value of `--set novel_lev=`.
    pub fn set_novel_lev(&mut self, value: &str) -> Option<()> {
        let value: f64 = value.parse().ok()?;
        self.novel_lev = Some((value.is_finite() && value > 0.0).then_some(value)?);
        Some(())
    }

    /// `None` without `--dense`. Its other options mean nothing alone, so they
    /// are errors there.
    pub fn finish(self, nights: usize) -> Result<Option<DenseSettings>, String> {
        let Some(step_us) = self.step_us else {
            let alone = self.lengths_us.is_none()
                && !self.together_feet
                && self.segments.is_empty()
                && self.skips.is_empty();
            return if alone {
                Ok(None)
            } else {
                Err(USAGE.to_owned())
            };
        };
        let ranges = self.segments.iter().map(|segment| &segment.range);
        if ranges
            .chain(self.skips.iter().map(|skip| &skip.range))
            .any(|range| range.night > nights)
        {
            return Err(RANGE_ERROR.to_owned());
        }
        for (index, a) in self.segments.iter().enumerate() {
            if self.segments[..index]
                .iter()
                .any(|b| a.range.overlap(&b.range) > 0)
            {
                return Err(OVERLAP_ERROR.to_owned());
            }
        }
        Ok(Some(DenseSettings {
            step_us,
            lengths_us: self.lengths_us.unwrap_or_else(|| DEFAULT_LENGTHS.to_vec()),
            together_feet: self.together_feet,
            segments: self.segments,
            skips: self.skips,
            novel_lev: self.novel_lev.unwrap_or(8.0),
        }))
    }
}
