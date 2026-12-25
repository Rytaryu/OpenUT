//! Which tracked poses may train the models: the distance between the HMD and
//! the torso, the lowest learned height, and positions which do not fit the
//! ones before a loss (unlearned-posture §3).
//!
//! Every rule is inert unless its parameter is 1. Nothing here does any IO.

use std::collections::BTreeMap;

use super::{Params, Reference, ReferenceId, TrackerSample, base_status, seconds};
use crate::{Quat, Vec3};

/// One minute of samples: fewer say too little about a distance or a height.
const ENOUGH: u64 = 600;
/// Poses further apart than this do not belong to one observation.
const GAP_US: u64 = 1_000_000;

const BIN_M: f64 = 0.01;
const BINS: usize = 250;
const FAR_S: f64 = 30.0;
const HMD_MOVED_M: f64 = 0.05;

const LOSS_MAX_US: u64 = 60_000_000;
const RESUME_TURN_DEG: f64 = 10.0;
const RESUME_STILL_M: f64 = 0.10;
const AGREED_SAMPLES: u64 = 100;
const AGREED_M: f64 = 0.10;
const AGREED_SIGMA: f64 = 2.0;
const NO_MODEL_S: f64 = 60.0;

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

/// A tracker resumed at a position which does not fit the one before its loss.
/// For the app log only; it holds no coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WrongResume {
    pub at_us: u64,
    pub dev: u32,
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

/// The tracked position before a loss, with what else was tracked then.
#[derive(Clone, Debug)]
struct Before {
    position: Vec3,
    rotation: Quat,
    others: Vec<(ReferenceId, Vec3)>,
}

#[derive(Clone, Copy, Debug)]
struct Wrong {
    since_us: u64,
    bucket: Option<u64>,
    agreed: u64,
    /// The position jumped, so the tracker found another place by itself.
    ends_us: Option<u64>,
}

/// What the models of the tracker say about the pose which is being judged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ModelCheck {
    /// The tracker has no usable model.
    NoModel,
    /// It has one, but its references are missing at this moment.
    Unknown,
    Error {
        distance: f64,
        sigma: f64,
    },
}

/// Watches one tracker for a return to a wrong position. It outlives the
/// reconnects of the tracker, unlike its models.
#[derive(Clone, Debug, Default)]
pub(super) struct ResumeWatch {
    /// The last settled tracked pose. It stays while `wrong` is set.
    before: Option<Before>,
    /// A pose of the loss had turned away from `before`.
    turned: bool,
    tracked_since: Option<u64>,
    tracked_at: Option<u64>,
    /// The last settled pose, wherever it was.
    settled_at: Option<u64>,
    settled: bool,
    wrong: Option<Wrong>,
}

impl ResumeWatch {
    /// Whether this tracker is neither learned nor used as a reference.
    pub(super) fn excludes(&self) -> bool {
        self.wrong.is_some()
    }

    /// Whether tracking has not lasted `settle_s` since a loss or a gap.
    pub(super) fn settling(&self) -> bool {
        !self.settled
    }

    /// The connection ended. `before` is kept for the comparison.
    pub(super) fn interrupt(&mut self) {
        self.tracked_since = None;
        self.settled = false;
    }

    /// Observes every pose. `usable` is one which the models could learn.
    /// Returns whether it is the first of these after a loss, at a position
    /// which does not fit.
    pub(super) fn observe(
        &mut self,
        sample: &TrackerSample,
        usable: bool,
        refs: &BTreeMap<ReferenceId, Reference>,
        params: &Params,
    ) -> bool {
        let at_us = sample.at_us;
        let Some(rotation) = sample.rotation.normalized() else {
            return false;
        };
        match base_status(sample.status) {
            2 => {}
            4 => {
                self.turned |= self
                    .before
                    .as_ref()
                    .is_some_and(|before| turned(before.rotation, rotation));
                self.interrupt();
                return false;
            }
            _ => {
                self.interrupt();
                return false;
            }
        }
        if self
            .tracked_at
            .is_some_and(|last| at_us.saturating_sub(last) >= GAP_US)
        {
            self.interrupt();
        }
        self.tracked_at = Some(at_us);
        let since_us = *self.tracked_since.get_or_insert(at_us);
        if !usable || seconds(at_us.saturating_sub(since_us)) < params.settle_s {
            return false;
        }
        let others: Vec<_> = refs
            .values()
            .filter(|r| matches!(r.id, ReferenceId::Hmd | ReferenceId::Tracker(_)))
            .map(|r| (r.id, r.position))
            .collect();
        let returned = !std::mem::replace(&mut self.settled, true);
        let lost_us = self
            .settled_at
            .replace(at_us)
            .map(|last| since_us.saturating_sub(last));
        if returned {
            let misplaced = lost_us.is_some_and(|lost_us| lost_us <= LOSS_MAX_US)
                && self.misplaced(sample.position, rotation, &others, params);
            self.wrong = misplaced.then_some(Wrong {
                since_us: at_us,
                bucket: None,
                agreed: 0,
                ends_us: None,
            });
        }
        if self.wrong.is_none() {
            self.before = Some(Before {
                position: sample.position,
                rotation,
                others,
            });
            self.turned = false;
        }
        returned && self.wrong.is_some()
    }

    /// The tracker moved without turning, while everything else stayed still.
    fn misplaced(
        &self,
        position: Vec3,
        rotation: Quat,
        others: &[(ReferenceId, Vec3)],
        params: &Params,
    ) -> bool {
        let Some(before) = &self.before else {
            return false;
        };
        let mut moves = others.iter().filter_map(|(id, now)| {
            let (_, then) = before.others.iter().find(|(other, _)| other == id)?;
            Some((*now - *then).norm())
        });
        (position - before.position).norm() > params.resume_jump_m
            && !self.turned
            && !turned(before.rotation, rotation)
            && moves
                .next()
                .is_some_and(|first| first < RESUME_STILL_M && moves.all(|m| m < RESUME_STILL_M))
    }

    /// Whether the models should judge this pose: once per 10 Hz bucket of a
    /// settled tracker at a wrong position.
    pub(super) fn needs_check(&mut self, at_us: u64, params: &Params) -> bool {
        let bucket = (seconds(at_us) * params.sample_hz).floor() as u64;
        let Some(wrong) = self.wrong.as_mut().filter(|_| self.settled) else {
            return false;
        };
        if wrong.bucket.is_some_and(|old| bucket <= old) {
            return false;
        }
        wrong.bucket = Some(bucket);
        true
    }

    /// Looks for a reason to trust the position again. Call it before `observe`
    /// sees the same pose.
    pub(super) fn recover(
        &mut self,
        at_us: u64,
        jumped: bool,
        check: Option<ModelCheck>,
        params: &Params,
    ) {
        let Some(wrong) = self.wrong.as_mut().filter(|_| self.settled) else {
            return;
        };
        if jumped {
            wrong.ends_us = Some(at_us.saturating_add((params.ref_guard_s * 1_000_000.0) as u64));
        }
        let ended = match check {
            Some(ModelCheck::NoModel) => {
                seconds(at_us.saturating_sub(wrong.since_us)) >= NO_MODEL_S
            }
            Some(ModelCheck::Error { distance, sigma }) => {
                if distance <= AGREED_M.max(AGREED_SIGMA * sigma) {
                    wrong.agreed += 1;
                } else {
                    wrong.agreed = 0;
                }
                wrong.agreed >= AGREED_SAMPLES
            }
            Some(ModelCheck::Unknown) | None => false,
        };
        if ended || wrong.ends_us.is_some_and(|ends_us| at_us >= ends_us) {
            self.wrong = None;
        }
    }
}

/// Whether two orientations differ by ten degrees or more.
fn turned(a: Quat, b: Quat) -> bool {
    let dot = (a.w * b.w + a.x * b.x + a.y * b.y + a.z * b.z).abs();
    // Cover the rounding of an exact boundary, like the turn of a loss.
    dot <= (RESUME_TURN_DEG.to_radians() * 0.5).cos() + 4.0 * f64::EPSILON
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
