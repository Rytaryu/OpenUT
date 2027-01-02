//! Bounded scale evidence and prior selection, independent of persistence.

use super::{FigureEightConfig, FigureEightDiagnostics, ScaleEstimator, ScaleMethod, ScaleMode};

pub const SCALE_HISTORY_LIMIT: usize = 16;
pub const SCALE_HISTORY_NIGHT_SD: f64 = 0.005;
pub const SCALE_HISTORY_MIN_SD: f64 = 0.01;
pub const SCALE_HISTORY_HUBER_K: f64 = 1.5;
const SCALE_HISTORY_MIN_ENTRIES: usize = 3;
const SCALE_HISTORY_MAP_SD: f64 = 0.03;
const LEGACY_LIMIT: usize = 8;
/// The width retained only by the hist-2/hist-3/hist-5 evaluation methods.
pub const SCALE_HISTORY_PRIOR_SD: f64 = 0.03;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScalePriorSource {
    History,
    TooFew,
    Suspended,
    Disabled,
    MapChanged,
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
    pub cleared_map_change: bool,
}

impl ScaleHistoryUpdate {
    pub fn skipped(reason: ScaleHistorySkip) -> Self {
        Self {
            added: false,
            reason: Some(reason),
            z: None,
            deviation: 0,
            reset: false,
            cleared_map_change: false,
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
    MapChange,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScaleHistoryMapReason {
    AxisMap,
    Distance,
}
impl ScaleHistoryMapReason {
    pub const fn name(self) -> &'static str {
        match self {
            Self::AxisMap => "axis_map",
            Self::Distance => "distance",
        }
    }
}

/// Coordinate-free first-stage evidence; raw transforms and origins stay private.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScaleHistoryMapCheck {
    pub changed: bool,
    pub reason: Option<ScaleHistoryMapReason>,
    pub hand_distance_m: Option<f64>,
    /// None for unchanged and older attempts without return evidence.
    pub returned: Option<bool>,
    pub returned_distance_m: Option<f64>,
    /// Index in the archive immediately before this attempt, newest first.
    pub returned_history_slot: Option<usize>,
}

pub const SCALE_HISTORY_MAP_LIMIT: usize = 3;

/// Newest-first histories for inactive maps. The key is private map evidence,
/// or unit when replay follows the coordinate-free recorded archive slot.
#[derive(Clone, Debug, PartialEq)]
pub struct ScaleHistoryMaps<K, H = ScaleHistory> {
    maps: Vec<(K, H)>,
}

impl<K, H> Default for ScaleHistoryMaps<K, H> {
    fn default() -> Self {
        Self { maps: Vec::new() }
    }
}

impl<K, H> ScaleHistoryMaps<K, H> {
    pub fn from_newest_first(maps: Vec<(K, H)>) -> Option<Self> {
        (maps.len() <= SCALE_HISTORY_MAP_LIMIT).then_some(Self { maps })
    }

    pub fn entries(&self) -> &[(K, H)] {
        &self.maps
    }

    pub fn get(&self, slot: usize) -> Option<&H> {
        self.maps.get(slot).map(|(_, history)| history)
    }

    pub fn clear(&mut self) {
        self.maps.clear();
    }

    pub fn nearest(&self, mut distance: impl FnMut(&K) -> Option<f64>) -> Option<(usize, f64)> {
        self.maps
            .iter()
            .enumerate()
            .filter_map(|(slot, (key, _))| distance(key).map(|distance| (slot, distance)))
            .filter(|(_, distance)| distance.is_finite() && *distance >= 0.0)
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// Removes the selected archive before adding the old active map, so
    /// returning to the oldest retained map never evicts it before restoration.
    pub fn switch(&mut self, active_key: K, active: H, returned_slot: Option<usize>) -> Option<H> {
        let returned = returned_slot
            .filter(|&slot| slot < self.maps.len())
            .map(|slot| self.maps.remove(slot).1);
        self.maps.insert(0, (active_key, active));
        self.maps.truncate(SCALE_HISTORY_MAP_LIMIT);
        returned
    }
}

#[cfg(test)]
#[test]
fn map_archive_keeps_the_three_newest_and_restores_the_nearest_first() {
    let mut maps = ScaleHistoryMaps::<f64, char>::default();
    for (key, history) in [(0.3, 'a'), (0.1, 'b'), (0.05, 'c'), (0.02, 'd')] {
        assert_eq!(maps.switch(key, history, None), None);
    }
    assert_eq!(maps.entries(), [(0.02, 'd'), (0.05, 'c'), (0.1, 'b')]);
    let (slot, _) = maps.nearest(|key| Some((key - 0.079).abs())).unwrap();
    assert_eq!(slot, 2);
    assert_eq!(maps.switch(0.5, 'e', Some(slot)), Some('b'));
    assert_eq!(maps.entries(), [(0.5, 'e'), (0.02, 'd'), (0.05, 'c')]);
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

/// Extra evidence from the previous map, used only by the offline comparison.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScaleHistoryCarry {
    pub center: f64,
    pub se: f64,
}

/// An adaptive history with one optional observation outside the retention limit.
#[derive(Clone, Debug, Default)]
pub struct CarryScaleHistory {
    history: ScaleHistory,
    carry: Option<ScaleHistoryCarry>,
}

impl CarryScaleHistory {
    pub fn carried(&self) -> Option<ScaleHistoryCarry> {
        self.carry
    }

    pub fn clear(&mut self) {
        // With no new evidence a second map clear must not inflate the width.
        if !self.history.entries.is_empty() {
            self.carry =
                self.history
                    .estimate(self.carry)
                    .map(|(center, variance)| ScaleHistoryCarry {
                        center,
                        se: (SCALE_HISTORY_MAP_SD.powi(2) + variance).sqrt(),
                    });
        }
        self.history = ScaleHistory::default();
    }

    pub fn prior(&self, enabled: bool, config: &FigureEightConfig) -> ScalePrior {
        self.history.select_prior(
            enabled,
            config,
            self.history.raw_prior_with_carry(self.carry),
            SCALE_HISTORY_LIMIT,
        )
    }

    pub fn add(&mut self, entry: ScaleHistoryEntry) -> ScaleHistoryUpdate {
        let prior = self.history.raw_prior_with_carry(self.carry);
        let update = self.history.add_using(entry, prior, SCALE_HISTORY_LIMIT);
        if update.reset {
            self.carry = None;
        }
        update
    }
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
        self.select_prior(enabled, config, self.raw_prior(), SCALE_HISTORY_LIMIT)
    }

    /// The unsuspended evidence is also used to test a new observation for deviation.
    pub fn raw_prior(&self) -> Option<(f64, f64)> {
        self.raw_prior_with_carry(None)
    }

    fn raw_prior_with_carry(&self, carry: Option<ScaleHistoryCarry>) -> Option<(f64, f64)> {
        let (center, center_variance) = self.estimate(carry)?;
        let sd = (SCALE_HISTORY_NIGHT_SD.powi(2) + center_variance)
            .sqrt()
            .max(SCALE_HISTORY_MIN_SD);
        Some((center, sd))
    }

    /// Huber centre and its nominal variance, before the night-to-night spread.
    fn estimate(&self, carry: Option<ScaleHistoryCarry>) -> Option<(f64, f64)> {
        if carry.is_none() && self.entries.len() < SCALE_HISTORY_MIN_ENTRIES {
            return None;
        }
        let recent: Vec<_> = self
            .entries
            .iter()
            .rev()
            .take(SCALE_HISTORY_LIMIT)
            .map(|entry| (entry.scale, entry.se))
            // Newest first, so the carried observation is the oldest one.
            .chain(carry.map(|carry| (carry.center, carry.se)))
            .collect();
        if recent
            .iter()
            .any(|&(scale, se)| !scale.is_finite() || !se.is_finite() || se < 0.0)
        {
            return None;
        }
        let variance: Vec<_> = recent
            .iter()
            .map(|&(_, se)| se * se + SCALE_HISTORY_NIGHT_SD.powi(2))
            .collect();
        let precision: f64 = variance.iter().map(|v| v.recip()).sum();
        if !precision.is_finite() || precision <= 0.0 {
            return None;
        }
        let (min, max) = recent.iter().fold(
            (f64::INFINITY, f64::NEG_INFINITY),
            |(min, max), &(scale, _)| (min.min(scale), max.max(scale)),
        );
        let mut center = median(recent.iter().map(|&(scale, _)| scale).collect())?;
        for _ in 0..100 {
            let (weighted, weight) = recent.iter().zip(&variance).fold(
                (0.0, 0.0),
                |(sum, weights), (&(scale, _), variance)| {
                    let residual = (scale - center).abs() / variance.sqrt();
                    let huber = if residual <= SCALE_HISTORY_HUBER_K {
                        1.0
                    } else {
                        SCALE_HISTORY_HUBER_K / residual
                    };
                    let weight = huber / variance;
                    (sum + weight * scale, weights + weight)
                },
            );
            let next = weighted / weight;
            if !next.is_finite() {
                return None;
            }
            // Positive weights keep the exact mean inside the input bounds.
            // Correct only floating-point overshoot, preserving the iteration.
            let next = next.clamp(min, max);
            let done = (next - center).abs() <= 1e-12;
            center = next;
            if done {
                break;
            }
        }
        // Huber weights affect the centre, not its nominal precision.
        Some((center, precision.recip()))
    }

    /// Frozen 12/15 rule for existing offline comparisons, not the live runtime.
    pub fn legacy_prior(&self, enabled: bool, config: &FigureEightConfig) -> ScalePrior {
        let prior = (self.entries.len() >= SCALE_HISTORY_MIN_ENTRIES).then(|| {
            (
                self.median_recent(LEGACY_LIMIT).unwrap_or(1.0),
                SCALE_HISTORY_PRIOR_SD,
            )
        });
        self.select_prior(enabled, config, prior, LEGACY_LIMIT)
    }

    fn select_prior(
        &self,
        enabled: bool,
        config: &FigureEightConfig,
        raw: Option<(f64, f64)>,
        limit: usize,
    ) -> ScalePrior {
        let count = self.entries.len().min(limit);
        let source = if !enabled || config.scale_method != ScaleMethod::Staged || config.fix_scale {
            ScalePriorSource::Disabled
        } else if self.suspended {
            ScalePriorSource::Suspended
        } else if raw.is_none() {
            ScalePriorSource::TooFew
        } else {
            ScalePriorSource::History
        };
        let (center, sd) = if source == ScalePriorSource::History {
            raw.unwrap_or((1.0, config.scale_prior_sd))
        } else {
            (1.0, config.scale_prior_sd)
        };
        ScalePrior {
            center,
            sd,
            source,
            count,
        }
    }

    pub fn median(&self) -> Option<f64> {
        self.median_recent(SCALE_HISTORY_LIMIT)
    }

    fn median_recent(&self, limit: usize) -> Option<f64> {
        median(
            self.entries
                .iter()
                .rev()
                .take(limit)
                .map(|entry| entry.scale)
                .collect(),
        )
    }

    /// Call only after the calibration itself has been successfully persisted.
    pub fn add(&mut self, entry: ScaleHistoryEntry) -> ScaleHistoryUpdate {
        self.add_using(entry, self.raw_prior(), SCALE_HISTORY_LIMIT)
    }

    pub fn add_legacy(&mut self, entry: ScaleHistoryEntry) -> ScaleHistoryUpdate {
        let prior = (self.entries.len() >= SCALE_HISTORY_MIN_ENTRIES).then(|| {
            (
                self.median_recent(LEGACY_LIMIT).unwrap_or(1.0),
                SCALE_HISTORY_PRIOR_SD,
            )
        });
        self.add_using(entry, prior, LEGACY_LIMIT)
    }

    fn add_using(
        &mut self,
        mut entry: ScaleHistoryEntry,
        prior: Option<(f64, f64)>,
        limit: usize,
    ) -> ScaleHistoryUpdate {
        let z = prior.map(|(center, sd)| (entry.scale - center) / entry.se.hypot(sd));
        entry.deviation = if limit == LEGACY_LIMIT {
            // Preserve the 12/15 evaluation boundary exactly.
            match z {
                Some(z) if z - 2.0 > 8.0 * f64::EPSILON => 1,
                Some(z) if -z - 2.0 > 8.0 * f64::EPSILON => -1,
                _ => 0,
            }
        } else {
            prior.map_or(0, |(center, sd)| {
                // Compare the observation to the representable +/-2 boundary.
                // Dividing a rounded subtraction can otherwise put an exactly
                // constructed boundary a few ulps beyond two.
                let distance = 2.0 * entry.se.hypot(sd);
                if entry.scale > center + distance {
                    1
                } else if entry.scale < center - distance {
                    -1
                } else {
                    0
                }
            })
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
            cleared_map_change: false,
        };
        self.entries.push(entry);
        if self.entries.len() > limit {
            self.entries.drain(..self.entries.len() - limit);
        }
        update
    }

    pub fn clear_for_setup(&mut self, completed_at: String) {
        self.clear(completed_at, ScaleHistoryClear::Setup);
    }
    pub fn clear_for_map_change(&mut self, completed_at: String) {
        self.clear(completed_at, ScaleHistoryClear::MapChange);
    }
    fn clear(&mut self, completed_at: String, reason: ScaleHistoryClear) {
        self.entries.clear();
        self.suspended = false;
        self.cleared_at = Some(completed_at);
        self.cleared_by = Some(reason);
    }
}

fn median(mut values: Vec<f64>) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    values.get(middle).map(|&right| {
        if values.len().is_multiple_of(2) {
            (values[middle - 1] + right) / 2.0
        } else {
            right
        }
    })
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
    fn legacy_median_prior_uses_last_eight_without_precision_weights() {
        let config = FigureEightConfig::default();
        for count in 0..3 {
            assert_eq!(
                history(&vec![1.05; count])
                    .legacy_prior(true, &config)
                    .source,
                ScalePriorSource::TooFew
            );
        }
        let mut h = history(&[0.85, 0.85, 1.01, 1.02, 1.03, 1.04, 1.05, 1.06, 1.07, 1.08]);
        assert_eq!(
            h.legacy_prior(true, &config),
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
        assert_eq!(h.legacy_prior(true, &config).center, 1.045);
        h.suspended = true;
        assert_eq!(
            h.legacy_prior(true, &config).source,
            ScalePriorSource::Suspended
        );
        assert_eq!(
            h.legacy_prior(false, &config).source,
            ScalePriorSource::Disabled
        );
        assert_eq!(
            h.legacy_prior(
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
            let boundary = 1.0 + sign * 2.0 * h.raw_prior().unwrap().1;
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
        h.add(entry(h.raw_prior().unwrap().0, 0.04));
        assert!(!h.suspended);
        for _ in 0..16 {
            h.add(entry(1.02, 0.04));
        }
        assert_eq!(h.entries.len(), 16);
        assert!(h.entries.iter().all(|e| e.scale == 1.02));
        h.clear_for_setup("2026-12-15T01:00:00Z".into());
        assert!(h.entries.is_empty());
        assert_eq!(h.cleared_by, Some(ScaleHistoryClear::Setup));
    }
}

#[cfg(test)]
mod adaptive_tests {
    use super::*;

    fn entry(scale: f64, se: f64) -> ScaleHistoryEntry {
        ScaleHistoryEntry {
            completed_at: "2026-12-23T00:00:00.000Z".into(),
            attempt: "attempt-synthetic.json".into(),
            scale,
            se,
            deviation: 0,
        }
    }
    fn history(pairs: &[(f64, f64)]) -> ScaleHistory {
        ScaleHistory {
            entries: pairs.iter().map(|&(s, se)| entry(s, se)).collect(),
            ..ScaleHistory::default()
        }
    }
    fn close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() <= 1e-12,
            "{actual:.16} != {expected:.16}"
        );
    }

    #[test]
    fn clear_keeps_the_python_reference_carry_and_reuses_it_without_new_data() {
        let mut h = CarryScaleHistory::default();
        let config = FigureEightConfig::default();
        let first_map = [(1.02, 0.02), (1.04, 0.03), (1.03, 0.04)];
        for (scale, se) in first_map {
            h.add(entry(scale, se));
        }
        // Clearing still uses the unsuspended evidence; this does not change the
        // decision to fall back to the default prior before the clear.
        h.history.suspended = true;
        assert_eq!(h.prior(true, &config).source, ScalePriorSource::Suspended);
        h.clear();
        let carry = h.carried().unwrap();
        close(carry.center, 1.026859144720947);
        close(carry.se, 0.03386664651711969);
        let prior = h.prior(true, &config);
        assert_eq!(prior.count, 0);
        assert_eq!(prior.source, ScalePriorSource::History);
        close(prior.center, carry.center);
        close(prior.sd, 0.03459696151854286);
        h.add(entry(1.05, 0.02));
        let prior = h.prior(true, &config);
        close(prior.center, 1.0438414696415534);
        close(prior.sd, 0.018354665572391564);
        h.clear();
        let carry = h.carried().unwrap();
        close(carry.center, 1.0438414696415534);
        close(carry.se, 0.034812264337074315);
        h.clear();
        assert_eq!(h.carried(), Some(carry));

        let mut too_few = CarryScaleHistory::default();
        for (scale, se) in &first_map[..2] {
            too_few.add(entry(*scale, *se));
        }
        too_few.clear();
        assert_eq!(too_few.carried(), None);
        let prior = too_few.prior(true, &config);
        assert_eq!((prior.center, prior.sd), (1.0, 0.05));
        assert_eq!(prior.source, ScalePriorSource::TooFew);
    }

    #[test]
    fn replays_the_anonymous_two_calibrations_after_the_december_28_clear() {
        let mut h = CarryScaleHistory {
            carry: Some(ScaleHistoryCarry {
                center: 1.031552,
                se: 0.031490,
            }),
            ..Default::default()
        };
        let config = FigureEightConfig::default();
        // These are the scalar pairs in design 3.9, without device identifiers.
        for (scale, se, expected) in [
            (1.052574, 0.0188, 1.0472480533400674),
            (1.031381, 0.0311, 1.0431968683830994),
        ] {
            let prior = h.prior(true, &config);
            let weight = prior.sd.powi(2) / (prior.sd.powi(2) + se * se);
            close(prior.center + weight * (scale - prior.center), expected);
            h.add(entry(scale, se));
        }
    }

    #[test]
    fn carry_alone_detects_deviation_and_two_deviations_discard_it() {
        let mut h = CarryScaleHistory {
            carry: Some(ScaleHistoryCarry {
                center: 1.03,
                se: 0.03,
            }),
            ..Default::default()
        };
        let config = FigureEightConfig::default();
        let first = h.add(entry(1.13, 0.02));
        close(first.z.unwrap(), 2.721655269759089);
        assert_eq!((first.deviation, first.reset), (1, false));
        let next = h.prior(true, &config);
        assert_eq!(
            (next.source, next.center, next.sd),
            (ScalePriorSource::Suspended, 1.0, 0.05)
        );
        let second = h.add(entry(1.15, 0.01));
        assert_eq!((second.deviation, second.reset), (1, true));
        assert_eq!(h.carried(), None);
        assert_eq!(
            h.history
                .entries
                .iter()
                .map(|entry| entry.scale)
                .collect::<Vec<_>>(),
            [1.13, 1.15]
        );
        assert_eq!(h.prior(true, &config).source, ScalePriorSource::TooFew);
    }

    #[test]
    fn carry_does_not_consume_one_of_the_sixteen_observation_slots() {
        let mut h = CarryScaleHistory {
            carry: Some(ScaleHistoryCarry {
                center: 1.03,
                se: 0.03,
            }),
            ..Default::default()
        };
        let config = FigureEightConfig::default();
        for _ in 0..17 {
            h.add(entry(1.05, 0.08));
        }
        let evidence = h.carried().unwrap();
        let prior = h.prior(true, &config);
        assert_eq!(prior.count, 16);
        let carry_variance = evidence.se.powi(2) + SCALE_HISTORY_NIGHT_SD.powi(2);
        let entry_variance = 0.08_f64.powi(2) + SCALE_HISTORY_NIGHT_SD.powi(2);
        let precision = carry_variance.recip() + 16.0 / entry_variance;
        close(
            prior.center,
            (evidence.center / carry_variance + 16.0 * 1.05 / entry_variance) / precision,
        );
        close(
            prior.sd,
            (SCALE_HISTORY_NIGHT_SD.powi(2) + precision.recip()).sqrt(),
        );
    }

    #[test]
    fn positive_weighted_centers_stay_within_the_recent_input_bounds() {
        for scale in [0.85, 0.97, 1.0, 1.03, 1.15] {
            for se in [0.0, 0.01, 0.02, 0.03, 0.08] {
                for count in 3..=SCALE_HISTORY_LIMIT {
                    let (center, sd) = history(&vec![(scale, se); count]).raw_prior().unwrap();
                    assert_eq!(center, scale, "scale={scale} se={se} count={count}");
                    assert!(sd.is_finite() && sd >= SCALE_HISTORY_MIN_SD);
                }
            }
        }
        for min in [0.85_f64, 1.03, f64::from_bits(1.15_f64.to_bits() - 1)] {
            let max = f64::from_bits(min.to_bits() + 1);
            let pairs: Vec<_> = (0..16)
                .map(|index| {
                    let errors = [0.0, 0.01, 0.02, 0.03, 0.08];
                    (
                        if index % 2 == 0 { min } else { max },
                        errors[index % errors.len()],
                    )
                })
                .collect();
            let (center, sd) = history(&pairs).raw_prior().unwrap();
            assert!((min..=max).contains(&center));
            assert!(sd.is_finite() && sd >= SCALE_HISTORY_MIN_SD);
        }
        for shift in 0..16 {
            let pairs: Vec<_> = (0..16)
                .map(|index| {
                    let scales = [
                        0.85,
                        f64::from_bits(0.85_f64.to_bits() + 1),
                        1.0,
                        f64::from_bits(1.15_f64.to_bits() - 1),
                        1.15,
                    ];
                    let errors = [0.0, 0.01, 0.02, 0.03, 0.08];
                    (
                        scales[(index + shift) % scales.len()],
                        errors[(index * 3 + shift) % errors.len()],
                    )
                })
                .collect();
            let (center, sd) = history(&pairs).raw_prior().unwrap();
            let min = pairs
                .iter()
                .map(|&(value, _)| value)
                .fold(f64::INFINITY, f64::min);
            let max = pairs
                .iter()
                .map(|&(value, _)| value)
                .fold(f64::NEG_INFINITY, f64::max);
            assert!(center.is_finite() && (min..=max).contains(&center));
            assert!(sd.is_finite() && sd >= SCALE_HISTORY_MIN_SD);
        }
    }

    #[test]
    fn huber_matches_precision_weighting_and_limits_an_outlier_in_any_order() {
        let pairs = [(1.02, 0.02), (1.04, 0.03), (1.03, 0.04)];
        let variance: Vec<_> = pairs
            .iter()
            .map(|&(_, se)| se * se + 0.005_f64.powi(2))
            .collect();
        let expected = pairs
            .iter()
            .zip(&variance)
            .map(|(&(s, _), v)| s / v)
            .sum::<f64>()
            / variance.iter().map(|v| 1.0 / v).sum::<f64>();
        close(history(&pairs).raw_prior().unwrap().0, expected);
        close(expected, 1.026859144720947);
        for values in [
            vec![(1.03, 0.02), (1.03, 0.02), (1.03, 0.02), (1.15, 0.02)],
            vec![(1.15, 0.02), (1.03, 0.02), (1.03, 0.02), (1.03, 0.02)],
        ] {
            let center = history(&values).raw_prior().unwrap().0;
            close(center, 1.0403077640640264);
            assert!(center < 1.06);
        }
        for order in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            close(
                history(&order.map(|i| pairs[i])).raw_prior().unwrap().0,
                expected,
            );
        }
    }

    #[test]
    fn width_uses_nominal_precision_night_spread_and_a_one_percent_floor() {
        for (n, se, expected) in [
            (3, 0.025, 0.015545631755148026),
            (16, 0.025, 0.01),
            (3, 0.08, 0.04654746681256314),
        ] {
            let h = history(&vec![(1.03, se); n]);
            close(h.raw_prior().unwrap().1, expected);
        }
        let mut h = history(&[(1.02, 0.02), (1.03, 0.02), (1.15, 0.02)]);
        let raw = h.raw_prior();
        h.suspended = true;
        assert_eq!(
            h.raw_prior(),
            raw,
            "suspension never changes the evidence used for z"
        );
        assert_eq!(
            h.prior(true, &FigureEightConfig::default()).source,
            ScalePriorSource::Suspended
        );
    }

    #[test]
    fn retention_is_sixteen_and_the_next_representable_boundary_is_a_deviation() {
        let mut h = ScaleHistory::default();
        for i in 0..17 {
            h.add(entry(1.0 + i as f64 * 0.0001, 0.025));
        }
        assert_eq!(h.entries.len(), 16);
        close(h.entries[0].scale, 1.0001);
        close(
            h.raw_prior().unwrap().0,
            history(
                &(1..17)
                    .map(|i| (1.0 + i as f64 * 0.0001, 0.025))
                    .collect::<Vec<_>>(),
            )
            .raw_prior()
            .unwrap()
            .0,
        );
        for sign in [-1.0, 1.0] {
            let base = history(&[(1.0, 0.025); 3]);
            let (center, sd) = base.raw_prior().unwrap();
            let boundary = center + sign * 2.0 * 0.01_f64.hypot(sd);
            assert_eq!(base.clone().add(entry(boundary, 0.01)).deviation, 0);
            let beyond = f64::from_bits(if sign > 0.0 {
                boundary.to_bits() + 1
            } else {
                boundary.to_bits() - 1
            });
            assert_eq!(base.clone().add(entry(beyond, 0.01)).deviation, sign as i8);
        }
        h.suspended = true;
        h.clear_for_map_change("2026-12-23T01:00:00.000Z".into());
        assert!(h.entries.is_empty() && !h.suspended);
        assert_eq!(h.cleared_by, Some(ScaleHistoryClear::MapChange));
        let update = h.add(entry(1.03, 0.02));
        assert_eq!(update.z, None);
        assert!(!update.cleared_map_change);
    }

    #[test]
    fn owner_sequence_matches_the_python_design_reference_not_a_held_out_evaluation() {
        // Raw values are the design's ten anonymous scale/standard-error pairs.
        // Expected rows were executed from adaptive.py + owner_sequence.py at e1435f7.
        let pairs = [
            (1.0469, 0.057),
            (1.0159, 0.024),
            (1.0670, 0.038),
            (1.0163, 0.063),
            (1.0310, 0.026),
            (1.0567, 0.038),
            (1.0725, 0.022),
            (1.0168, 0.025),
            (1.0048, 0.017),
            (1.0329, 0.028),
        ];
        let expected = [
            (1.0, 0.05, 0.4348582362149939, 1.0203948512784833, None),
            (1.0, 0.05, 0.812743823146944, 1.0129226267880365, None),
            (1.0, 0.05, 0.6338742393509128, 1.042469574036511, None),
            (
                1.0325992509316846,
                0.02005864318854552,
                0.09204233092217469,
                1.0310990298836469,
                Some(-0.24652439239172044),
            ),
            (
                1.0311922462472376,
                0.019229538515599214,
                0.3535895368946444,
                1.031124269985707,
                Some(-0.005944820031077557),
            ),
            (
                1.0311288657692022,
                0.016003385922225586,
                0.15064237483586526,
                1.0349809621569763,
                Some(0.620171337267118),
            ),
            (
                1.0346049400336552,
                0.014989732632002898,
                0.31705177654953365,
                1.046619636118436,
                Some(1.4234879909640226),
            ),
            (
                1.0452828404633965,
                0.01297781732022642,
                0.21227464392269213,
                1.039236655646122,
                Some(-1.011185192376284),
            ),
            (
                1.0401341218719669,
                0.01193723834443042,
                0.3302397040244332,
                1.0284653919230053,
                Some(-1.7010030038840622),
            ),
            (
                1.028867941043749,
                0.010512031969016403,
                0.12353545916963583,
                1.0293660432983085,
                Some(0.13481431755162912),
            ),
        ];
        let mut h = ScaleHistory::default();
        for (index, (&(scale, se), &(center, sd, weight, post, z))) in
            pairs.iter().zip(&expected).enumerate()
        {
            let p = h.prior(true, &FigureEightConfig::default());
            assert_eq!(p.count, index);
            close(p.center, center);
            close(p.sd, sd);
            let actual_weight = p.sd.powi(2) / (p.sd.powi(2) + se * se);
            close(actual_weight, weight);
            close(p.center + actual_weight * (scale - p.center), post);
            let update = h.add(entry(scale, se));
            match (update.z, z) {
                (Some(a), Some(b)) => close(a, b),
                (None, None) => {}
                other => panic!("{other:?}"),
            }
            assert_eq!(update.deviation, 0);
            assert!(!update.reset);
        }
        assert_eq!(h.entries.len(), 10);
    }
}
