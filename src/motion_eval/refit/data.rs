//! Reporting types intentionally have no position, orientation, or path fields.

use serde::Serialize;

use crate::motion_eval::comparison::{Cm, decimal, optional_decimal};
use crate::motion_eval::report::Distribution;

#[derive(Clone, Debug, Default, Serialize)]
pub struct Report {
    pub nights: Vec<Night>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Night {
    pub night: usize,
    pub variant: String,
    pub parts: Vec<PartCounts>,
    pub refits: Vec<Refit>,
    pub skipped_intervals: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct PartCounts {
    pub part: String,
    pub created: u64,
    pub rebuilt: u64,
    pub detected: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Refit {
    pub id: usize,
    pub part: String,
    pub tracker: String,
    #[serde(serialize_with = "decimal")]
    pub at_s: f64,
    #[serde(serialize_with = "optional_decimal")]
    pub detected_s: Option<f64>,
    #[serde(serialize_with = "optional_decimal")]
    pub delay_s: Option<f64>,
    pub windows: Vec<Window>,
    pub candidates: Vec<Candidate>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Window {
    pub set: String,
    /// before, after_5m, or after_20m. The after windows are cumulative.
    pub period: String,
    pub tracker: String,
    #[serde(serialize_with = "decimal")]
    pub from_s: f64,
    #[serde(serialize_with = "decimal")]
    pub to_s: f64,
    #[serde(serialize_with = "decimal")]
    pub length_s: f64,
    pub intervals: u64,
    pub estimate_mean_cm: Distances,
    pub estimate_end_cm: Distances,
    pub estimate_max_cm: Distances,
    pub hold_mean_cm: Distances,
    pub hold_end_cm: Distances,
    pub hold_max_cm: Distances,
}

/// Cm serializes metres to the same 0.1 cm precision used by text tables.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Distances {
    pub count: u64,
    pub median: Cm,
    pub p95: Cm,
    pub min: Cm,
    pub max: Cm,
}

impl From<Distribution> for Distances {
    fn from(d: Distribution) -> Self {
        Self {
            count: d.count,
            median: Cm(d.median),
            p95: Cm(d.p95),
            min: Cm(d.min),
            max: Cm(d.max),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Candidate {
    pub target: String,
    pub tracker: String,
    pub references: Vec<String>,
    pub hip: bool,
    /// current, reference_closed, or target_closed.
    pub source: String,
    pub samples: u64,
    pub before: u64,
    pub after: u64,
    /// Any observation whose provenance could not be reconciled is explicit;
    /// never silently attribute it to either side.
    pub unknown: u64,
}
