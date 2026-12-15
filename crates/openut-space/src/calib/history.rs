//! Bounded scale evidence and prior selection, independent of persistence.

use super::{FigureEightConfig, FigureEightDiagnostics, ScaleEstimator, ScaleMethod, ScaleMode};

pub const SCALE_HISTORY_LIMIT: usize = 8;
pub const SCALE_HISTORY_PRIOR_SD: f64 = 0.03;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScalePriorSource {
    History,
    TooFew,
    Suspended,
    Disabled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScaleHistorySkip {
    NotStaged,
    Fixed,
    StaticFallback,
    OutOfRange,
    Imprecise,
}

impl ScaleHistorySkip {
    pub fn name(self) -> &'static str {
        match self {
            Self::NotStaged => "not_staged",
            Self::Fixed => "fixed",
            Self::StaticFallback => "static_fallback",
            Self::OutOfRange => "out_of_range",
            Self::Imprecise => "imprecise",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScaleHistoryUpdate {
    pub added: bool,
    pub reason: Option<ScaleHistorySkip>,
    pub z: Option<f64>,
    pub deviation: i8,
    pub reset: bool,
}

impl ScaleHistoryUpdate {
    pub fn skipped(reason: ScaleHistorySkip) -> Self {
        Self {
            added: false,
            reason: Some(reason),
            z: None,
            deviation: 0,
            reset: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScaleHistoryEntry {
    pub completed_at: String,
    pub attempt: String,
    pub scale: f64,
    pub se: f64,
    pub deviation: i8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScaleHistoryClear {
    Setup,
    Reset,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScaleHistory {
    pub entries: Vec<ScaleHistoryEntry>,
    pub suspended: bool,
    pub cleared_at: Option<String>,
    pub cleared_by: Option<ScaleHistoryClear>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScalePrior {
    pub center: f64,
    pub sd: f64,
    pub source: ScalePriorSource,
    pub count: usize,
}

/// Extracts the unshrunk acceleration estimate, never a fitted posterior or after trace.
pub fn scale_history_candidate(
    config: &FigureEightConfig,
    diagnostics: &FigureEightDiagnostics,
) -> Result<(f64, f64), ScaleHistorySkip> {
    if config.scale_method != ScaleMethod::Staged {
        return Err(ScaleHistorySkip::NotStaged);
    }
    if config.fix_scale || diagnostics.scale_mode != Some(ScaleMode::Shrunk) {
        return Err(ScaleHistorySkip::Fixed);
    }
    if diagnostics.scale_estimator_used != Some(ScaleEstimator::Accel) {
        return Err(ScaleHistorySkip::StaticFallback);
    }
    let Some(scale) = diagnostics
        .accel_scale
        .filter(|s| s.is_finite() && (0.85..=1.15).contains(s))
    else {
        return Err(ScaleHistorySkip::OutOfRange);
    };
    let Some(se) = diagnostics
        .scale_se_used
        .filter(|se| se.is_finite() && (0.0..=0.08).contains(se))
    else {
        return Err(ScaleHistorySkip::Imprecise);
    };
    Ok((scale, se))
}

impl ScaleHistory {
    pub fn prior(&self, enabled: bool, config: &FigureEightConfig) -> ScalePrior {
        let count = self.entries.len().min(SCALE_HISTORY_LIMIT);
        let source = if !enabled || config.scale_method != ScaleMethod::Staged || config.fix_scale {
            ScalePriorSource::Disabled
        } else if self.suspended {
            ScalePriorSource::Suspended
        } else if count < 3 {
            ScalePriorSource::TooFew
        } else {
            ScalePriorSource::History
        };
        ScalePrior {
            center: if source == ScalePriorSource::History {
                self.median().unwrap_or(1.0)
            } else {
                1.0
            },
            sd: if source == ScalePriorSource::History {
                SCALE_HISTORY_PRIOR_SD
            } else {
                config.scale_prior_sd
            },
            source,
            count,
        }
    }

    pub fn median(&self) -> Option<f64> {
        let mut values: Vec<_> = self
            .entries
            .iter()
            .rev()
            .take(SCALE_HISTORY_LIMIT)
            .map(|entry| entry.scale)
            .collect();
        values.sort_by(f64::total_cmp);
        let middle = values.len() / 2;
        values.get(middle).map(|&right| {
            if values.len() % 2 == 0 {
                (values[middle - 1] + right) / 2.0
            } else {
                right
            }
        })
    }

    /// Call only after the calibration itself has been successfully persisted.
    pub fn add(&mut self, mut entry: ScaleHistoryEntry) -> ScaleHistoryUpdate {
        let z = (self.entries.len() >= 3).then(|| {
            (entry.scale - self.median().unwrap_or(1.0)) / entry.se.hypot(SCALE_HISTORY_PRIOR_SD)
        });
        entry.deviation = match z {
            Some(z) if z - 2.0 > 8.0 * f64::EPSILON => 1,
            Some(z) if -z - 2.0 > 8.0 * f64::EPSILON => -1,
            _ => 0,
        };
        let reset = entry.deviation != 0
            && self
                .entries
                .last()
                .is_some_and(|last| last.deviation == entry.deviation);
        if reset {
            let previous = self.entries.pop();
            self.entries.clear();
            self.entries.extend(previous);
            self.cleared_at = Some(entry.completed_at.clone());
            self.cleared_by = Some(ScaleHistoryClear::Reset);
        }
        self.suspended = entry.deviation != 0 && !reset;
        let update = ScaleHistoryUpdate {
            added: true,
            reason: None,
            z,
            deviation: entry.deviation,
            reset,
        };
        self.entries.push(entry);
        if self.entries.len() > SCALE_HISTORY_LIMIT {
            self.entries
                .drain(..self.entries.len() - SCALE_HISTORY_LIMIT);
        }
        update
    }

    pub fn clear_for_setup(&mut self, completed_at: String) {
        self.entries.clear();
        self.suspended = false;
        self.cleared_at = Some(completed_at);
        self.cleared_by = Some(ScaleHistoryClear::Setup);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(scale: f64, se: f64) -> ScaleHistoryEntry {
        ScaleHistoryEntry {
            completed_at: "2026-12-15T00:00:00Z".into(),
            attempt: "attempt-synthetic.json".into(),
            scale,
            se,
            deviation: 0,
        }
    }

    fn history(values: &[f64]) -> ScaleHistory {
        ScaleHistory {
            entries: values.iter().map(|&s| entry(s, 0.04)).collect(),
            ..ScaleHistory::default()
        }
    }

    #[test]
    fn eligibility_uses_unshrunk_acceleration_and_inclusive_bounds() {
        let config = FigureEightConfig::default();
        let mut d = FigureEightDiagnostics {
            scale_mode: Some(ScaleMode::Shrunk),
            scale_estimator_used: Some(ScaleEstimator::Accel),
            scale_se_used: Some(0.08),
            ..FigureEightDiagnostics::default()
        };
        for s in [0.85, 1.15] {
            d.accel_scale = Some(s);
            assert_eq!(scale_history_candidate(&config, &d), Ok((s, 0.08)));
        }
        for s in [0.849, 1.151, f64::NAN] {
            d.accel_scale = Some(s);
            assert_eq!(
                scale_history_candidate(&config, &d),
                Err(ScaleHistorySkip::OutOfRange)
            );
        }
        d.accel_scale = Some(1.06);
        d.scale_se_used = Some(0.080_001);
        assert_eq!(
            scale_history_candidate(&config, &d),
            Err(ScaleHistorySkip::Imprecise)
        );
        d.scale_se_used = Some(0.04);
        d.scale_estimator_used = Some(ScaleEstimator::Static);
        assert_eq!(
            scale_history_candidate(&config, &d),
            Err(ScaleHistorySkip::StaticFallback)
        );
        for mode in [
            ScaleMode::FixedByConfig,
            ScaleMode::FixedImprecise,
            ScaleMode::FixedUnobservable,
        ] {
            d.scale_mode = Some(mode);
            assert_eq!(
                scale_history_candidate(&config, &d),
                Err(ScaleHistorySkip::Fixed)
            );
        }
        assert_eq!(
            scale_history_candidate(
                &FigureEightConfig {
                    scale_method: ScaleMethod::Joint,
                    ..config
                },
                &d
            ),
            Err(ScaleHistorySkip::NotStaged)
        );
    }

    #[test]
    fn median_prior_uses_last_eight_without_precision_weights() {
        let config = FigureEightConfig::default();
        for count in 0..3 {
            assert_eq!(
                history(&vec![1.05; count]).prior(true, &config).source,
                ScalePriorSource::TooFew
            );
        }
        let mut h = history(&[0.85, 0.85, 1.01, 1.02, 1.03, 1.04, 1.05, 1.06, 1.07, 1.08]);
        assert_eq!(
            h.prior(true, &config),
            ScalePrior {
                center: 1.045,
                sd: 0.03,
                source: ScalePriorSource::History,
                count: 8
            }
        );
        for (i, e) in h.entries.iter_mut().enumerate() {
            e.se = (i as f64 + 1.0) * 0.001;
        }
        assert_eq!(h.prior(true, &config).center, 1.045);
        h.suspended = true;
        assert_eq!(h.prior(true, &config).source, ScalePriorSource::Suspended);
        assert_eq!(h.prior(false, &config).source, ScalePriorSource::Disabled);
        assert_eq!(
            h.prior(
                true,
                &FigureEightConfig {
                    fix_scale: true,
                    ..config
                }
            )
            .source,
            ScalePriorSource::Disabled
        );
    }

    #[test]
    fn deviation_suspends_once_and_restarts_only_for_same_direction() {
        for sign in [-1.0, 1.0] {
            let mut h = history(&[1.0, 1.0, 1.0]);
            let boundary = 1.0 + sign * 2.0 * 0.03;
            assert_eq!(h.add(entry(boundary, 0.0)).deviation, 0);
            let mut h = history(&[1.0, 1.0, 1.0]);
            let first = h.add(entry(1.0 + sign * 0.10, 0.01));
            assert_eq!(first.deviation, sign as i8);
            assert!(h.suspended);
            assert!(!h.add(entry(1.0 - sign * 0.10, 0.01)).reset);
            let reset = h.add(entry(1.0 - sign * 0.10, 0.01));
            assert!(reset.reset);
            assert_eq!(h.entries.len(), 2);
            assert!(!h.suspended);
            assert_eq!(
                h.prior(true, &FigureEightConfig::default()).source,
                ScalePriorSource::TooFew
            );
            h.add(entry(1.0 - sign * 0.10, 0.01));
            assert_eq!(
                h.prior(true, &FigureEightConfig::default()).source,
                ScalePriorSource::History
            );
        }
    }

    #[test]
    fn successful_inliers_clear_suspension_and_bound_storage_then_setup_clears() {
        let mut h = history(&[1.0, 1.0, 1.0]);
        h.add(entry(1.10, 0.01));
        assert!(h.suspended);
        h.add(entry(1.0, 0.04));
        assert!(!h.suspended);
        for _ in 0..8 {
            h.add(entry(1.02, 0.04));
        }
        assert_eq!(h.entries.len(), 8);
        assert!(h.entries.iter().all(|e| e.scale == 1.02));
        h.clear_for_setup("2026-12-15T01:00:00Z".into());
        assert!(h.entries.is_empty());
        assert_eq!(h.cleared_by, Some(ScaleHistoryClear::Setup));
    }
}
