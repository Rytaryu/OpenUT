//! Portable sufficient statistics for a previous session. No file or clock I/O.

use std::collections::BTreeSet;
use std::fmt;

/// Anatomical names survive changes in session-local tracker and slot IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    Torso,
    Left,
    Right,
}

impl Part {
    pub fn name(self) -> &'static str {
        match self {
            Self::Torso => "torso",
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

/// A startup input or a newly copied session snapshot. Timestamps and file
/// versions belong to the runtime adapter, never to the estimator.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PriorSnapshot {
    pub parts: Vec<PartPrior>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PartPrior {
    pub part: Part,
    pub samples: u64,
    pub subsets: Vec<SubsetPrior>,
}

/// Reference blocks are in ascending `Part` order. The Gram lower triangle and
/// right-hand sides are divided by `samples`; ranges are not normalized.
#[derive(Clone, Debug, PartialEq)]
pub struct SubsetPrior {
    pub fit: Option<super::FitSignature>,
    pub references: Vec<Part>,
    pub hip: bool,
    pub samples: u64,
    pub gram: Vec<f64>,
    pub rhs: Vec<[f64; 3]>,
    pub min: Vec<f64>,
    pub max: Vec<f64>,
}

impl SubsetPrior {
    pub fn dimension(&self) -> usize {
        20_usize
            .saturating_add(12_usize.saturating_mul(self.references.len()))
            .saturating_add(21 * usize::from(self.hip))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PriorError;

impl fmt::Display for PriorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid estimation prior")
    }
}

impl std::error::Error for PriorError {}

impl PriorSnapshot {
    /// Reject malformed input before any model can use it. A valid snapshot
    /// can still fail the numerical solve or this session's prediction check.
    pub fn validate(&self) -> Result<(), PriorError> {
        let mut parts = BTreeSet::new();
        for part in &self.parts {
            if !parts.insert(part.part) || part.samples == 0 || part.subsets.is_empty() {
                return Err(PriorError);
            }
            let mut combinations = BTreeSet::new();
            for subset in &part.subsets {
                if subset.references.len() > 2
                    || subset.references.contains(&part.part)
                    || !subset.references.windows(2).all(|pair| pair[0] < pair[1])
                    || (subset.hip
                        && (part.part == Part::Torso || !subset.references.contains(&Part::Torso)))
                    || !combinations.insert((subset.references.clone(), subset.hip))
                    || subset.samples == 0
                    || subset.samples > part.samples
                {
                    return Err(PriorError);
                }
                if let Some(fit) = &subset.fit
                    && (!fit.target.valid()
                        || fit.references.iter().map(|(p, _)| *p).collect::<Vec<_>>()
                            != subset.references
                        || fit.references.iter().any(|(_, b)| !b.valid())
                        || fit
                            .context
                            .iter()
                            .find(|(p, _)| *p == part.part)
                            .map(|(_, b)| b)
                            != Some(&fit.target)
                        || fit.references.iter().any(|(p, b)| {
                            fit.context.iter().find(|(q, _)| q == p).map(|(_, v)| v) != Some(b)
                        })
                        || fit.context.len() > 3
                        || !fit.context.windows(2).all(|pair| pair[0].0 < pair[1].0)
                        || fit.context.iter().any(|(_, b)| !b.valid()))
                {
                    return Err(PriorError);
                }
                let d = subset.dimension();
                if subset.gram.len() != d * (d + 1) / 2
                    || subset.rhs.len() != d
                    || subset.min.len() != d
                    || subset.max.len() != d
                    || !subset.gram.iter().all(|v| v.is_finite())
                    || !subset.rhs.iter().flatten().all(|v| v.is_finite())
                    || !subset
                        .min
                        .iter()
                        .zip(&subset.max)
                        .all(|(min, max)| min.is_finite() && max.is_finite() && min <= max)
                {
                    return Err(PriorError);
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PriorState {
    #[default]
    Absent,
    Checking,
    Accepted,
    Rejected,
}

/// Coordinate-free state suitable for logs and evaluation summaries.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PriorStatus {
    pub part: Option<Part>,
    pub state: PriorState,
    pub samples: u64,
    /// The error of the prior alone: root mean square, or the median with
    /// `prior_early`, once it is decided.
    pub error_m: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PriorEvent {
    pub at_us: u64,
    pub dev: u32,
    pub part: Part,
    pub accepted: bool,
    /// The deciding error, as in `PriorStatus`.
    pub error_m: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid() -> PriorSnapshot {
        let d = 65;
        PriorSnapshot {
            parts: vec![PartPrior {
                part: Part::Left,
                samples: 18_000,
                subsets: vec![SubsetPrior {
                    fit: None,
                    references: vec![Part::Torso, Part::Right],
                    hip: true,
                    samples: 600,
                    gram: vec![0.0; d * (d + 1) / 2],
                    rhs: vec![[0.0; 3]; d],
                    min: vec![-1.0; d],
                    max: vec![1.0; d],
                }],
            }],
        }
    }

    #[test]
    fn canonical_part_statistics_validate_without_identifiers_or_io() {
        let snapshot = valid();
        assert!(snapshot.validate().is_ok());
        assert_eq!(snapshot.parts[0].subsets[0].dimension(), 65);
        assert!(PriorSnapshot::default().validate().is_ok());
        assert_eq!(Part::Torso.name(), "torso");
        assert_eq!(Part::Left.name(), "left");
        assert_eq!(Part::Right.name(), "right");
    }

    #[test]
    fn invalid_statistics_are_rejected_before_indexing() {
        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut snapshot = valid();
            snapshot.parts[0].subsets[0].gram[1] = invalid;
            assert_eq!(snapshot.validate(), Err(PriorError));
            let mut snapshot = valid();
            snapshot.parts[0].subsets[0].rhs[1][2] = invalid;
            assert_eq!(snapshot.validate(), Err(PriorError));
            let mut snapshot = valid();
            snapshot.parts[0].subsets[0].min[1] = invalid;
            assert_eq!(snapshot.validate(), Err(PriorError));
        }
        for mutation in 0..10 {
            let mut snapshot = valid();
            let part = &mut snapshot.parts[0];
            match mutation {
                0 => part.samples = 0,
                1 => part.subsets[0].samples = 0,
                2 => part.subsets[0].samples = part.samples + 1,
                3 => {
                    part.subsets[0].gram.pop();
                }
                4 => part.subsets[0].rhs.clear(),
                5 => part.subsets[0].max.clear(),
                6 => part.subsets[0].min[1] = 2.0,
                7 => part.subsets[0].references.reverse(),
                8 => part.subsets[0].references[1] = Part::Left,
                _ => part.subsets[0].references[0] = Part::Right,
            }
            assert_eq!(snapshot.validate(), Err(PriorError), "case {mutation}");
        }
        let mut snapshot = valid();
        snapshot.parts.push(snapshot.parts[0].clone());
        assert_eq!(snapshot.validate(), Err(PriorError));
        let mut snapshot = valid();
        let duplicate = snapshot.parts[0].subsets[0].clone();
        snapshot.parts[0].subsets.push(duplicate);
        assert_eq!(snapshot.validate(), Err(PriorError));
    }
}
