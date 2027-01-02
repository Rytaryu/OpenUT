//! Which tracked poses may train the models: the distance between the HMD and
//! the torso, the lowest learned height, and positions which do not fit the
//! ones before a loss (unlearned-posture §3).
//!
//! Every rule is inert unless its parameter is 1. Nothing here does any IO.

use super::{Params, seconds};
use crate::Vec3;

/// One minute of samples: fewer say too little about a distance or a height.
const ENOUGH: u64 = 600;
/// Poses further apart than this do not belong to one observation.
const GAP_US: u64 = 1_000_000;

const BIN_M: f64 = 0.01;
const BINS: usize = 250;
const FAR_S: f64 = 30.0;
const HMD_MOVED_M: f64 = 0.05;

/// Coordinate-free counters of one tracker. Resets of its models keep them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LearningRuleStatistics {
    /// Runs of outliers which lasted `outlier_reset_s`, counted per model.
    pub long_outliers: u64,
    /// Priors removed after `prior_early` had already used them.
    pub removed_priors: u64,
    /// Time which the HMD spent too far from this torso.
    pub torso_far_us: u64,
    /// Returns to a position which does not fit the one before the loss.
    pub wrong_resumes: u64,
}

impl LearningRuleStatistics {
    /// Sums two trackers.
    pub fn plus(self, other: Self) -> Self {
        Self {
            long_outliers: self.long_outliers.saturating_add(other.long_outliers),
            removed_priors: self.removed_priors.saturating_add(other.removed_priors),
            torso_far_us: self.torso_far_us.saturating_add(other.torso_far_us),
            wrong_resumes: self.wrong_resumes.saturating_add(other.wrong_resumes),
        }
    }

    /// What happened since an earlier reading of the same tracker.
    pub fn since(self, before: Self) -> Self {
        Self {
            long_outliers: self.long_outliers.saturating_sub(before.long_outliers),
            removed_priors: self.removed_priors.saturating_sub(before.removed_priors),
            torso_far_us: self.torso_far_us.saturating_sub(before.torso_far_us),
            wrong_resumes: self.wrong_resumes.saturating_sub(before.wrong_resumes),
        }
    }
}

/// The lowest height among the samples which one ridge model has learned.
#[derive(Clone, Copy, Debug)]
pub(super) struct LearnedHeight {
    lowest: f64,
    samples: u64,
}

impl Default for LearnedHeight {
    fn default() -> Self {
        Self {
            lowest: f64::INFINITY,
            samples: 0,
        }
    }
}

impl LearnedHeight {
    pub(super) fn learn(&mut self, height: f64) {
        self.lowest = self.lowest.min(height);
        self.samples = self.samples.saturating_add(1);
    }

    pub(super) fn lowest(self) -> Option<f64> {
        (self.samples >= ENOUGH).then_some(self.lowest)
    }
}

/// How far the HMD usually is from the torso. An HMD which was taken off and
/// put down can still report that it is worn.
#[derive(Clone, Debug, Default)]
pub(super) struct TorsoDistance {
    /// One counter per centimetre; empty until the first sample.
    bins: Vec<u64>,
    samples: u64,
    far: Option<Far>,
    /// Time spent too far away which has not been taken yet.
    far_us: u64,
    excluded_until: u64,
}

#[derive(Clone, Copy, Debug)]
struct Far {
    since_us: u64,
    last_us: u64,
    hmd: Vec3,
    hmd_moved: bool,
}

impl TorsoDistance {
    pub(super) fn excludes(&self, at_us: u64) -> bool {
        at_us < self.excluded_until
    }

    /// Counts one learned sample of the torso.
    pub(super) fn learn(&mut self, distance: f64) {
        if !distance.is_finite() {
            return;
        }
        self.bins.resize(BINS, 0);
        let bin = ((distance / BIN_M) as usize).min(BINS - 1);
        self.bins[bin] = self.bins[bin].saturating_add(1);
        self.samples = self.samples.saturating_add(1);
    }

    /// The 95th percentile plus `torso_far_m`.
    fn limit(&self, params: &Params) -> Option<f64> {
        if self.samples < ENOUGH {
            return None;
        }
        let mut below = 0_u64;
        let bin = self.bins.iter().position(|&count| {
            below = below.saturating_add(count);
            below as f64 >= self.samples as f64 * 0.95
        })?;
        Some((bin + 1) as f64 * BIN_M + params.torso_far_m)
    }

    pub(super) fn take_far_us(&mut self) -> u64 {
        std::mem::take(&mut self.far_us)
    }

    /// Judges the distance at one pose of any tracker.
    pub(super) fn observe(&mut self, at_us: u64, torso: Vec3, hmd: Vec3, params: &Params) {
        let distance = (hmd - torso).norm();
        if self.limit(params).is_none_or(|limit| distance <= limit) {
            self.far = None;
            return;
        }
        self.excluded_until = at_us.saturating_add((params.ref_guard_s * 1_000_000.0) as u64);
        let started = Far {
            since_us: at_us,
            last_us: at_us,
            hmd,
            hmd_moved: false,
        };
        let far = self.far.get_or_insert(started);
        let elapsed = at_us.saturating_sub(far.last_us);
        if elapsed > GAP_US {
            *far = started;
            return;
        }
        self.far_us = self.far_us.saturating_add(elapsed);
        far.last_us = far.last_us.max(at_us);
        far.hmd_moved |= (hmd - far.hmd).norm() > HMD_MOVED_M;
        if seconds(at_us.saturating_sub(far.since_us)) >= FAR_S {
            if far.hmd_moved {
                // Someone wears the HMD, so the torso tracker was moved.
                *self = Self {
                    far_us: self.far_us,
                    ..Self::default()
                };
            } else {
                // It still lies there: watch for another thirty seconds.
                *far = started;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: u64 = 100_000;

    fn far_params() -> Params {
        Params {
            torso_far: 1.0,
            ..Params::default()
        }
    }

    fn hmd(distance: f64) -> Vec3 {
        Vec3::new(0.0, distance, 0.0)
    }

    #[test]
    fn the_limit_is_the_95th_percentile_plus_a_margin_after_600_samples() {
        let params = far_params();
        let mut torso = TorsoDistance::default();
        // 570 of 600 samples are 95 %; the upper edge of their centimetre is
        // 0.71 m. The other thirty do not count.
        for i in 0..600 {
            assert_eq!(torso.limit(&params), None, "{i}");
            torso.learn(if i % 20 == 0 { 2.4 } else { 0.705 });
        }
        assert!((torso.limit(&params).unwrap() - 0.86).abs() < 1e-9);
        torso.learn(2.4);
        assert!(torso.limit(&params).unwrap() > 2.4);

        // Neither end of the histogram panics.
        for distance in [0.0, 2.5, 1e9, f64::NAN, f64::INFINITY] {
            torso.learn(distance);
        }
    }

    #[test]
    fn the_far_time_stops_at_the_limit_and_ignores_gaps() {
        let params = far_params();
        let mut torso = TorsoDistance::default();
        (0..600).for_each(|_| torso.learn(0.705));
        let mut at_us = 0;
        let mut observe = |torso: &mut TorsoDistance, distance, elapsed_us| {
            at_us += elapsed_us;
            torso.observe(at_us, Vec3::ZERO, hmd(distance), &params);
            at_us
        };
        observe(&mut torso, 0.85, TICK);
        assert!(!torso.excludes(TICK));
        let start = observe(&mut torso, 0.87, TICK);
        assert!(torso.excludes(start) && torso.excludes(start + 4_999_999));
        assert!(!torso.excludes(start + 5_000_000));
        for _ in 0..10 {
            observe(&mut torso, 0.87, TICK);
        }
        assert_eq!(torso.take_far_us(), 1_000_000);
        observe(&mut torso, 0.87, 1_000_001);
        observe(&mut torso, 0.87, TICK);
        assert_eq!(torso.take_far_us(), TICK);
        observe(&mut torso, 0.80, TICK);
        assert_eq!(torso.take_far_us(), 0);
        assert!(torso.far.is_none());
    }

    #[test]
    fn only_a_moving_hmd_empties_the_distances_after_thirty_seconds() {
        let params = far_params();
        for (sway, kept) in [(0.0, true), (0.049, true), (0.051, false)] {
            let mut torso = TorsoDistance::default();
            (0..600).for_each(|_| torso.learn(0.705));
            for tick in 0..=300 {
                assert_eq!(torso.samples, 600);
                let sway = if tick == 100 { sway } else { 0.0 };
                torso.observe(tick * TICK, Vec3::ZERO, hmd(1.0 + sway), &params);
            }
            assert_eq!(torso.samples == 600, kept, "{sway}");
            assert_eq!(torso.excludes(300 * TICK), kept);
            // The time so far is not lost with the distances.
            assert_eq!(torso.take_far_us(), 30_000_000);
        }
    }

    #[test]
    fn the_learned_height_needs_600_samples() {
        let mut height = LearnedHeight::default();
        for i in 0..600 {
            assert_eq!(height.lowest(), None);
            height.learn(if i == 7 { -0.2 } else { 0.5 });
        }
        assert_eq!(height.lowest(), Some(-0.2));
    }

    #[test]
    fn counters_add_and_subtract_by_field() {
        let one = LearningRuleStatistics {
            long_outliers: 1,
            removed_priors: 2,
            torso_far_us: 3,
            wrong_resumes: 4,
        };
        let two = one.plus(one);
        assert_eq!(two.torso_far_us, 6);
        assert_eq!(two.since(one), one);
    }
}
