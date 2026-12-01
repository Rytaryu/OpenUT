//! Position-speed correlation, time alignment, and stable device selection.

use std::collections::BTreeMap;
use std::time::Duration;

use crate::Vec3;

use super::collect::{surrounding, tracker_time};
use super::{FigureEightConfig, TimedSample};

/// Timing and motion thresholds for figure-eight device selection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PairConfig {
    pub speed_window: Duration,
    pub correlation_window: Duration,
    pub reevaluate_interval: Duration,
    pub switch_after: Duration,
    pub refine_window_ms: i32,
}

impl Default for PairConfig {
    fn default() -> Self {
        Self {
            speed_window: Duration::from_millis(100),
            correlation_window: Duration::from_secs(5),
            reevaluate_interval: Duration::from_millis(250),
            switch_after: Duration::from_secs(1),
            refine_window_ms: 25,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MatchedPair {
    pub tracker: u32,
    pub controller: u32,
    /// The tracker is sampled at the controller timestamp minus this shift.
    pub offset_ms: i32,
    pub correlation: f64,
}

impl MatchedPair {
    fn devices(self) -> (u32, u32) {
        (self.tracker, self.controller)
    }

    fn better_than(self, other: Self) -> bool {
        self.correlation > other.correlation
            || (self.correlation == other.correlation && self.tie_break() < other.tie_break())
    }

    fn tie_break(self) -> (u32, i32, u32, u32) {
        (
            self.offset_ms.unsigned_abs(),
            self.offset_ms,
            self.tracker,
            self.controller,
        )
    }
}

#[derive(Clone, Copy)]
struct Challenger {
    devices: (u32, u32),
    since: Duration,
}

#[derive(Default)]
pub(super) struct PairFinder {
    current: Option<MatchedPair>,
    scores: Vec<MatchedPair>,
    last_evaluation: Option<Duration>,
    challenger: Option<Challenger>,
    locked: bool,
}

impl PairFinder {
    pub(super) fn current(&self) -> Option<MatchedPair> {
        self.current
    }

    pub(super) fn scores(&self) -> &[MatchedPair] {
        &self.scores
    }

    pub(super) fn lock(&mut self) {
        self.locked = true;
        self.challenger = None;
    }

    pub(super) fn update(
        &mut self,
        now: Duration,
        trackers: &BTreeMap<u32, Vec<TimedSample>>,
        controllers: &BTreeMap<u32, Vec<TimedSample>>,
        config: &FigureEightConfig,
    ) -> Option<MatchedPair> {
        if self.locked
            || self
                .last_evaluation
                .is_some_and(|last| now < last || now - last < config.pair.reevaluate_interval)
        {
            return self.current();
        }
        self.last_evaluation = Some(now);
        let scores = pair_matches(now, trackers, controllers, config);
        self.consider(now, &scores, config);
        self.scores = scores;
        self.current()
    }

    fn consider(&mut self, now: Duration, scores: &[MatchedPair], config: &FigureEightConfig) {
        let mut eligible = scores
            .iter()
            .copied()
            .filter(|pair| pair.correlation >= config.min_correlation);
        let best = eligible.clone().reduce(
            |left, right| {
                if right.better_than(left) { right } else { left }
            },
        );
        let Some(previous) = self.current else {
            self.current = best;
            return;
        };
        let fresh = eligible.find(|pair| pair.devices() == previous.devices());
        // Keep the last alignment through gaps in the score. Individual samples
        // still have to pass the pose and motion checks; a gap alone isn't a switch.
        self.current = fresh.or(Some(previous));
        let Some(best) = best.filter(|pair| {
            pair.devices() != previous.devices()
                && fresh.is_none_or(|current| pair.correlation > current.correlation)
        }) else {
            self.challenger = None;
            return;
        };

        let contender = self
            .challenger
            .filter(|candidate| candidate.devices == best.devices())
            .unwrap_or(Challenger {
                devices: best.devices(),
                since: now,
            });
        if now.saturating_sub(contender.since) >= config.pair.switch_after {
            self.current = Some(best);
            self.challenger = None;
        } else {
            self.challenger = Some(contender);
        }
    }
}

fn pair_matches(
    now: Duration,
    trackers: &BTreeMap<u32, Vec<TimedSample>>,
    controllers: &BTreeMap<u32, Vec<TimedSample>>,
    config: &FigureEightConfig,
) -> Vec<MatchedPair> {
    let since = now.saturating_sub(config.pair.correlation_window);
    // Keep a speed just before and after the possible lookup range so it can
    // be interpolated at the shifted sample's timestamp.
    let padding = Duration::from_millis(config.max_offset_ms.max(0) as u64)
        .saturating_add(config.max_sample_gap);
    let trackers = speeds(trackers, since.saturating_sub(padding), now, config);
    let mut controllers = speeds(controllers, since, now, config);
    for (_, controller) in &mut controllers {
        controller.retain(|sample| sample.value >= config.count.min_moving_speed_m_s);
    }
    trackers
        .iter()
        .flat_map(|(tracker_id, tracker)| {
            controllers
                .iter()
                .filter_map(move |(controller_id, controller)| {
                    score_pair(*tracker_id, *controller_id, tracker, controller, config)
                })
        })
        .collect()
}

#[derive(Clone, Copy)]
struct SpeedSample {
    at: Duration,
    value: f64,
}

fn speeds(
    streams: &BTreeMap<u32, Vec<TimedSample>>,
    since: Duration,
    now: Duration,
    config: &FigureEightConfig,
) -> Vec<(u32, Vec<SpeedSample>)> {
    streams
        .iter()
        .map(|(&id, poses)| {
            let poses = &poses[..poses.partition_point(|pose| pose.at <= now)];
            let first = poses.partition_point(|pose| pose.at < since);
            let speed = poses[first..]
                .iter()
                .filter_map(|sample| {
                    let value = velocity_at(
                        poses,
                        sample.at,
                        config.pair.speed_window,
                        config.max_sample_gap,
                    )?
                    .norm();
                    value.is_finite().then_some(SpeedSample {
                        at: sample.at,
                        value,
                    })
                })
                .collect();
            (id, speed)
        })
        .collect()
}

fn score_pair(
    tracker_id: u32,
    controller_id: u32,
    trackers: &[SpeedSample],
    controllers: &[SpeedSample],
    config: &FigureEightConfig,
) -> Option<MatchedPair> {
    // Pearson's coefficient has magnitude one for any two distinct samples.
    let min_count = config.sample_hz.max(3) as usize;
    if controllers.len() < min_count {
        return None;
    }
    let mut best = None;
    for offset_ms in offsets(trackers, controllers, config) {
        let Some(correlation) = correlation(
            trackers,
            controllers,
            offset_ms,
            config.max_sample_gap,
            min_count,
        ) else {
            continue;
        };
        let candidate = MatchedPair {
            tracker: tracker_id,
            controller: controller_id,
            offset_ms,
            correlation,
        };
        if best.is_none_or(|other| candidate.better_than(other)) {
            best = Some(candidate);
        }
    }
    best
}

fn offsets(
    tracker: &[SpeedSample],
    controller: &[SpeedSample],
    config: &FigureEightConfig,
) -> impl Iterator<Item = i32> {
    let span = i64::from(config.max_offset_ms.max(0));
    let step = i64::from(config.offset_step_ms.max(1));
    // Skip offsets whose source times never overlap, retaining the search grid.
    let times = tracker
        .first()
        .zip(tracker.last())
        .zip(controller.first().zip(controller.last()));
    let (lower, upper) = times.map_or((1, 0), |((tf, tl), (cf, cl))| {
        let difference = |controller: Duration, tracker: Duration| {
            controller.as_nanos() as i128 - tracker.as_nanos() as i128
        };
        let earliest = difference(cf.at, tl.at);
        let latest = difference(cl.at, tf.at);
        let lower = (-(-earliest).div_euclid(1_000_000)).max(i128::from(-span));
        let upper = latest.div_euclid(1_000_000).min(i128::from(span));
        (
            i64::try_from(lower).unwrap_or(i64::MAX),
            i64::try_from(upper).unwrap_or(i64::MIN),
        )
    });
    let first = lower.saturating_add((-span - lower.rem_euclid(step)).rem_euclid(step));
    (first..=upper)
        .step_by(step as usize)
        .map(|value| value as i32)
}

pub(super) fn refined_offsets(
    offset_ms: i32,
    config: &FigureEightConfig,
) -> impl Iterator<Item = i32> {
    let span = i64::from(config.pair.refine_window_ms.max(0));
    let step = i64::from(config.offset_step_ms.max(1));
    let center = i64::from(offset_ms);
    let start = center - (span / step) * step;
    let end = center + span;
    (start..=end)
        .step_by(step as usize)
        .filter_map(|value| i32::try_from(value).ok())
}

fn position_at(poses: &[TimedSample], at: Duration, max_gap: Duration) -> Option<Vec3> {
    let (earlier, later, fraction) = surrounding(poses, at, max_gap, |sample| sample.at)?;
    Some(earlier.pose.position * (1.0 - fraction) + later.pose.position * fraction)
}

pub(super) fn velocity_at(
    poses: &[TimedSample],
    at: Duration,
    window: Duration,
    max_gap: Duration,
) -> Option<Vec3> {
    if window.is_zero() {
        return None;
    }
    let before = window / 2;
    let start = position_at(poses, at.checked_sub(before)?, max_gap)?;
    let end = position_at(poses, at.checked_add(window - before)?, max_gap)?;
    Some((end - start) * window.as_secs_f64().recip())
}

fn correlation(
    tracker: &[SpeedSample],
    controller: &[SpeedSample],
    offset_ms: i32,
    max_gap: Duration,
    min_count: usize,
) -> Option<f64> {
    let mut count = 0;
    let (mut mean_x, mut mean_y, mut var_x, mut var_y, mut cov) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for sample in controller {
        let Some(at) = tracker_time(sample.at, offset_ms) else {
            continue;
        };
        let Some((earlier, later, fraction)) = surrounding(tracker, at, max_gap, |row| row.at)
        else {
            continue;
        };
        let x = earlier.value * (1.0 - fraction) + later.value * fraction;
        let y = sample.value;
        // Centered covariance keeps cancellation from favoring constant rates.
        count += 1;
        let delta_x = x - mean_x;
        let delta_y = y - mean_y;
        mean_x += delta_x / count as f64;
        mean_y += delta_y / count as f64;
        var_x += delta_x * (x - mean_x);
        var_y += delta_y * (y - mean_y);
        cov += delta_x * (y - mean_y);
    }
    if count < min_count || var_x <= f64::EPSILON || var_y <= f64::EPSILON {
        return None;
    }
    let result = cov / (var_x.sqrt() * var_y.sqrt());
    result.is_finite().then(|| result.clamp(-1.0, 1.0))
}

#[cfg(test)]
mod tests {
    use crate::{Pose, Quat};

    use super::super::collect::pose_at;
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    fn sample(at: u64, position: Vec3) -> TimedSample {
        TimedSample {
            at: ms(at),
            pose: Pose {
                position,
                rotation: Quat::IDENTITY,
            },
        }
    }

    #[test]
    fn five_second_window_selects_the_only_pair_with_correlated_positions() {
        let motion = |at: u64| {
            let t = at as f64 / 1000.0;
            Vec3::new(
                0.24 * (5.1 * t).sin(),
                0.16 * (6.4 * t).cos(),
                0.19 * (9.3 * t).sin(),
            )
        };
        let unrelated = |at: u64| {
            let t = at as f64 / 1000.0;
            Vec3::new(
                0.18 * (8.3 * t).sin(),
                0.32 * (3.7 * t).cos(),
                0.13 * (11.7 * t).sin(),
            )
        };
        let trackers = BTreeMap::from([
            (
                1,
                (0..7000)
                    .step_by(10)
                    .map(|at| sample(at, unrelated(at)))
                    .collect(),
            ),
            (
                2,
                (0..7000)
                    .step_by(8)
                    .map(|at| sample(at, Vec3::ZERO))
                    .collect(),
            ),
            (
                3,
                (0..7000)
                    .step_by(8)
                    .map(|at| sample(at + 40, motion(at)))
                    .collect(),
            ),
        ]);
        let controllers = BTreeMap::from([
            (
                4,
                (0..7000)
                    .step_by(33)
                    .map(|at| sample(at, motion(at)))
                    .collect(),
            ),
            (
                5,
                (0..7000)
                    .step_by(33)
                    .map(|at| sample(at, Vec3::ZERO))
                    .collect(),
            ),
        ]);
        let mut finder = PairFinder::default();
        let config = FigureEightConfig::default();
        assert!(
            finder
                .update(ms(990), &trackers, &controllers, &config)
                .is_none()
        );
        let pair = finder
            .update(ms(7000), &trackers, &controllers, &config)
            .unwrap();
        assert_eq!(pair.devices(), (3, 4));
        assert!((pair.offset_ms + 40).abs() <= 5, "{pair:?}");
        assert!(pair.correlation > 0.99, "{pair:?}");
        let eligible = pair_matches(ms(7000), &trackers, &controllers, &config);
        assert_eq!(
            eligible
                .iter()
                .filter(|score| score.correlation >= config.min_correlation)
                .copied()
                .collect::<Vec<_>>(),
            [pair]
        );

        let incumbent = MatchedPair {
            tracker: 1,
            controller: 5,
            offset_ms: 0,
            correlation: 0.9,
        };
        let mut locked = PairFinder::default();
        locked.consider(ms(5000), &[incumbent], &config);
        locked.lock();
        for now in (5000..=7000).step_by(250) {
            assert_eq!(
                locked.update(ms(now), &trackers, &controllers, &config),
                Some(incumbent)
            );
        }
    }

    #[test]
    fn a_challenger_must_stay_ahead_for_a_full_second() {
        fn score(controller: u32, correlation: f64) -> MatchedPair {
            MatchedPair {
                tracker: 1,
                controller,
                offset_ms: 0,
                correlation,
            }
        }
        let config = FigureEightConfig::default();
        let mut finder = PairFinder::default();
        let current = score(5, 0.9);
        let challenger = score(6, 0.95);
        finder.consider(ms(0), &[current], &config);
        finder.consider(ms(250), &[current, challenger], &config);
        finder.consider(ms(1000), &[current], &config);
        finder.consider(ms(1250), &[current, challenger], &config);
        finder.consider(ms(2000), &[current, challenger], &config);
        assert_eq!(finder.current().unwrap().controller, 5);
        finder.consider(ms(2250), &[current, challenger], &config);
        assert_eq!(finder.current().unwrap().controller, 6);
    }

    #[test]
    fn speed_and_pose_interpolation_reject_gaps_and_preserve_endpoints() {
        let poses = [
            sample(0, Vec3::ZERO),
            sample(50, Vec3::new(2.0, 0.0, 0.0)),
            sample(100, Vec3::new(4.0, 0.0, 0.0)),
            sample(151, Vec3::new(6.0, 0.0, 0.0)),
        ];
        assert_eq!(
            velocity_at(&poses, ms(50), ms(100), ms(50)),
            Some(Vec3::new(40.0, 0.0, 0.0))
        );
        assert!(velocity_at(&poses, ms(60), ms(100), ms(50)).is_none());
        assert_eq!(pose_at(&poses, ms(151), ms(50)), Some(poses[3].pose));
        assert!(pose_at(&poses, ms(120), ms(50)).is_none());
        assert!(tracker_time(ms(50), 51).is_none());
        assert_eq!(tracker_time(ms(50), -40), Some(ms(90)));
        assert_eq!(
            refined_offsets(-40, &FigureEightConfig::default()).collect::<Vec<_>>(),
            (-65..=-15).step_by(5).collect::<Vec<_>>()
        );
    }
}
