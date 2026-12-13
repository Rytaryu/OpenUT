//! Bounded, I/O-free parsing and unique assignment of relocalization candidates.

use std::collections::{BTreeMap, BTreeSet};

use crate::{MAX_LINE_BYTES, TimeBase, TimeConfig, TimeParser};

const MARKER: &[u8] = b"[RelocByFeature]";

/// Exact loss bounds, including losses excluded by the output range.
#[derive(Clone, Copy, Debug)]
pub struct RelocWindow {
    pub id: u64,
    pub session: u64,
    pub start: i64,
    pub end: i64,
    pub unfinished: bool,
    pub selected: bool,
}

/// Startup alignment is not a loss and takes precedence over a pre-loss window.
#[derive(Clone, Copy, Debug)]
pub struct RelocStartup {
    pub start: i64,
    pub end: i64,
    pub unfinished: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RelocSummary {
    pub lines: u64,
    pub inlier_max: Option<u64>,
    pub inlier_median: Option<f64>,
    pub keyframes: usize,
    pub by_type: Vec<RelocType>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelocType {
    pub kind: u64,
    pub lines: u64,
}

/// These counters contain no original paths, identifiers, or log text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RelocStats {
    pub lines: u64,
    pub unparsed: u64,
    pub assigned: u64,
    pub outside: u64,
}

#[derive(Default)]
struct Aggregate {
    inliers: Vec<u64>,
    keyframes: BTreeSet<String>,
    by_type: BTreeMap<u64, u64>,
}

impl Aggregate {
    fn finish(mut self) -> RelocSummary {
        self.inliers.sort_unstable();
        let count = self.inliers.len();
        let median = (count > 0).then(|| {
            if count.is_multiple_of(2) {
                self.inliers[count / 2 - 1] as f64 / 2.0 + self.inliers[count / 2] as f64 / 2.0
            } else {
                self.inliers[count / 2] as f64
            }
        });
        RelocSummary {
            lines: count as u64,
            inlier_max: self.inliers.last().copied(),
            inlier_median: median,
            keyframes: self.keyframes.len(),
            by_type: self
                .by_type
                .into_iter()
                .map(|(kind, lines)| RelocType { kind, lines })
                .collect(),
        }
    }
}

/// Retains only one bounded line and aggregates for selected losses. Arbitrary
/// chunking, file order, and candidate order produce the same numeric result.
pub struct RelocAnalyzer {
    time: TimeParser,
    clock_offset_us: i64,
    pre_us: i64,
    losses: Vec<RelocWindow>,
    startup: Vec<RelocStartup>,
    values: BTreeMap<u64, Aggregate>,
    stats: RelocStats,
    line: Vec<u8>,
    overflow: bool,
    marker_prefix: usize,
    candidate: bool,
}

impl RelocAnalyzer {
    /// The caller supplies validated nonnegative pre-loss microseconds.
    pub fn new(
        time: TimeConfig,
        clock_offset_us: i64,
        pre_us: i64,
        mut losses: Vec<RelocWindow>,
        startup: Vec<RelocStartup>,
    ) -> Self {
        losses.sort_by_key(|loss| (loss.start, loss.session, loss.id));
        let values = losses
            .iter()
            .filter(|loss| loss.selected)
            .map(|loss| (loss.id, Aggregate::default()))
            .collect();
        Self {
            time: TimeParser::new(time),
            clock_offset_us,
            pre_us: pre_us.max(0),
            losses,
            startup,
            values,
            stats: RelocStats::default(),
            line: Vec::new(),
            overflow: false,
            marker_prefix: 0,
            candidate: false,
        }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            if byte == b'\n' {
                self.end_line();
                continue;
            }
            if byte == MARKER[self.marker_prefix] {
                self.marker_prefix += 1;
                if self.marker_prefix == MARKER.len() {
                    self.candidate = true;
                    self.marker_prefix = 0;
                }
            } else {
                self.marker_prefix = usize::from(byte == MARKER[0]);
            }
            if self.line.len() < MAX_LINE_BYTES {
                self.line.push(byte);
            } else {
                self.overflow = true;
            }
        }
    }

    /// File boundaries are never allowed to concatenate partial log lines.
    pub fn finish_file(&mut self) {
        if !self.line.is_empty() || self.overflow {
            self.end_line();
        }
    }

    pub fn finish(mut self) -> (RelocStats, BTreeMap<u64, RelocSummary>) {
        self.finish_file();
        (
            self.stats,
            self.values
                .into_iter()
                .map(|(id, values)| (id, values.finish()))
                .collect(),
        )
    }

    fn end_line(&mut self) {
        if self.candidate {
            self.stats.lines += 1;
            let parsed = (!self.overflow)
                .then(|| std::str::from_utf8(&self.line).ok())
                .flatten()
                .and_then(|line| parse(line, &mut self.time, self.clock_offset_us));
            match parsed {
                Some((at, kind, keyframe, inliers)) => {
                    let in_loss = self
                        .losses
                        .iter()
                        .find(|loss| within(at, loss.start, loss.end, loss.unfinished));
                    let selected = in_loss.or_else(|| {
                        if self.startup.iter().any(|startup| {
                            within(at, startup.start, startup.end, startup.unfinished)
                        }) {
                            return None;
                        }
                        self.losses.iter().find(|loss| {
                            at >= loss.start.saturating_sub(self.pre_us) && at < loss.start
                        })
                    });
                    if let Some(values) = selected
                        .filter(|loss| loss.selected)
                        .and_then(|loss| self.values.get_mut(&loss.id))
                    {
                        values.inliers.push(inliers);
                        values.keyframes.insert(keyframe.to_owned());
                        *values.by_type.entry(kind).or_default() += 1;
                        self.stats.assigned += 1;
                    } else {
                        self.stats.outside += 1;
                    }
                }
                None => self.stats.unparsed += 1,
            }
        }
        self.line.clear();
        self.overflow = false;
        self.marker_prefix = 0;
        self.candidate = false;
    }
}

fn within(at: i64, start: i64, end: i64, unfinished: bool) -> bool {
    start <= at && (at < end || (unfinished && at == end))
}

fn unsigned(value: &str) -> Option<u64> {
    (!value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| value.parse().ok())
        .flatten()
}

fn parse<'a>(
    line: &'a str,
    time: &mut TimeParser,
    offset_us: i64,
) -> Option<(i64, u64, &'a str, u64)> {
    let prefix = line.get(..18)?;
    // sys_log has one documented wall-clock prefix. The general TimeParser
    // also accepts numeric epochs, which must not choose this stream's format.
    if !prefix.bytes().enumerate().all(|(index, byte)| match index {
        2 => byte == b'-',
        5 => byte == b' ',
        8 | 11 => byte == b':',
        14 => byte == b'.',
        _ => byte.is_ascii_digit(),
    }) {
        return None;
    }
    let at = time.parse(prefix).ok()?;
    if at.base != TimeBase::Absolute {
        return None;
    }
    let at = at.micros.checked_add(offset_us)?;
    let (_, body) = line.split_once(std::str::from_utf8(MARKER).ok()?)?;
    let (mut kind, mut keyframe, mut inliers) = (None, None, None);
    for field in body.split(',') {
        let Some((name, value)) = field.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.trim() {
            "type" if kind.is_none() => kind = Some(unsigned(value)?),
            "KF ID" if keyframe.is_none() && !value.is_empty() => keyframe = Some(value),
            "inliers" if inliers.is_none() => inliers = Some(unsigned(value)?),
            "type" | "KF ID" | "inliers" => return None,
            _ => {}
        }
    }
    Some((at, kind?, keyframe?, inliers?))
}
