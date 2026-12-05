use crate::tombstone::{CrashRecord, Precision, Source};
use crate::{Column, Timestamp};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Crash,
    FrameGap,
    Runaway,
    VisualDark,
    VisualFeatures,
    VisualBlocked,
    VisualUnmapped,
    Unknown,
}
impl Kind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Crash => "crash",
            Self::FrameGap => "frame_gap",
            Self::Runaway => "runaway",
            Self::VisualDark => "visual_dark",
            Self::VisualFeatures => "visual_features",
            Self::VisualBlocked => "visual_blocked",
            Self::VisualUnmapped => "visual_unmapped",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowValues {
    pub rows: usize,
    pub values: BTreeMap<Column, f64>,
}
impl WindowValues {
    pub fn get(&self, column: Column) -> Option<f64> {
        self.values.get(&column).copied()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LossValues {
    pub base: Option<WindowValues>,
    pub pre: Option<WindowValues>,
    pub loss: Option<WindowValues>,
    pub post: Option<WindowValues>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reason {
    pub base_inlier: Option<f64>,
    pub pre_inlier: Option<f64>,
    pub base_luma: [Option<f64>; 2],
    pub pre_luma: [Option<f64>; 2],
    pub gap_s: Option<f64>,
    pub rotation: Option<bool>,
    pub dark_checked: bool,
    pub reloc_success: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Runaway {
    pub start: Timestamp,
    pub end: Timestamp,
    pub path_m: f64,
    pub net_m: f64,
    pub first_bin_m: f64,
    pub last_bin_m: f64,
    pub turn_deg: Option<f64>,
    pub inlier_first: f64,
    pub others_checked: bool,
    pub others_max_m: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RunawayCandidate {
    pub session: u64,
    pub lost: bool,
    pub runaway: Runaway,
}

/// The longest recent, directionally consistent run when K-3 did not match.
/// Only distances, angles, counts and aggregate values leave the analyzer.
#[derive(Clone, Debug, PartialEq)]
pub struct RunawayNearest {
    pub start: Timestamp,
    pub end: Timestamp,
    pub path_m: f64,
    pub net_m: Option<f64>,
    pub first_bin_m: f64,
    pub last_bin_m: f64,
    pub turn_deg: Option<f64>,
    pub inlier_first: Option<f64>,
    pub others_checked: bool,
    pub others_max_m: Option<f64>,
    pub bins: usize,
    pub min_cos: Option<f64>,
    pub failed: Vec<&'static str>,
    pub unchecked: Vec<&'static str>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CrashEvidence {
    pub at: Timestamp,
    pub precision: Precision,
    pub source: Source,
    pub thread: String,
    pub signal: Option<String>,
    pub distance_s: f64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TombstoneSummary {
    pub found: bool,
    pub records: usize,
    pub used: usize,
    pub other_process: usize,
    pub unreadable: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Loss {
    pub id: u64,
    pub session: u64,
    pub start: Timestamp,
    pub end: Timestamp,
    pub duration_s: f64,
    pub frames: u64,
    pub unfinished: bool,
    pub kind: Kind,
    pub chain: u64,
    pub in_chain: bool,
    pub checks: BTreeMap<&'static str, Option<bool>>,
    pub unchecked: BTreeMap<&'static str, &'static str>,
    pub reason: Reason,
    pub drift_m: Option<f64>,
    pub drift: Option<bool>,
    pub drift_max_at: Option<Timestamp>,
    pub drift_end_m: Option<f64>,
    pub weak_recovery: Option<bool>,
    pub post_inlier: Option<f64>,
    pub jump_m: Option<f64>,
    pub values: LossValues,
    pub runaway: Option<Runaway>,
    pub runaway_nearest: Option<RunawayNearest>,
    pub crash: Option<CrashEvidence>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Startup {
    pub session: u64,
    pub start: Timestamp,
    pub end: Timestamp,
    pub duration_s: f64,
    pub unfinished: bool,
    pub reloc_time_max: Option<f64>,
    pub reloc_rejected_max: Option<f64>,
    pub inlier: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chain {
    pub id: u64,
    pub session: u64,
    pub start: Timestamp,
    pub end: Timestamp,
    pub losses: u64,
    pub lost_s: f64,
    pub kind: Kind,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Totals {
    pub tracking_s: f64,
    pub lost_s: f64,
    pub losses: u64,
    pub by_kind: BTreeMap<&'static str, u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LossReport {
    pub startup: Vec<Startup>,
    pub losses: Vec<Loss>,
    pub chains: Vec<Chain>,
    pub runaway_candidates: Vec<RunawayCandidate>,
    pub totals: Totals,
    pub crashes: Vec<CrashRecord>,
    pub tombstones: TombstoneSummary,
}
