use std::collections::BTreeMap;
use std::time::Duration;

use super::{Collector, SamplePair, TimedSample, pose_at, through, tracker_time};
use crate::calib::axis_search;
use crate::calib::count::{CountSample, CountState, MotionWindow};
use crate::calib::pair::{PairFinder, refined_offsets, velocity_at};
use crate::calib::{
    CountProgress, FigureEightConfig, FigureEightDiagnostics, FigureEightFit, FitError,
    MatchedPair, SampleConditions,
};

#[derive(Default)]
struct ControllerMotion {
    last: Option<Duration>,
    window: MotionWindow,
}

/// Collects trajectory evidence, selects one device pair, and fits it once locked.
/// The caller supplies all timestamps from one monotonic clock.
pub struct FigureEightCollector {
    samples: Collector,
    finder: PairFinder,
    controllers: BTreeMap<u32, ControllerMotion>,
    count: CountState,
    fit_samples: Vec<TimedSample>,
    sample_limit: Duration,
    last_sample: Option<(Duration, SampleConditions)>,
    ready: bool,
    locked: bool,
}

impl FigureEightCollector {
    pub fn new(started_at: Duration) -> Self {
        Self {
            samples: Collector::new(started_at),
            finder: PairFinder::default(),
            controllers: BTreeMap::new(),
            count: CountState::default(),
            fit_samples: Vec::new(),
            sample_limit: started_at,
            last_sample: None,
            ready: false,
            locked: false,
        }
    }

    pub fn add_tracker(&mut self, id: u32, sample: TimedSample) -> bool {
        self.samples.add_tracker(id, sample)
    }

    pub fn add_controller(&mut self, id: u32, sample: TimedSample) -> bool {
        self.samples.add_controller(id, sample)
    }

    pub fn pair(&self) -> Option<MatchedPair> {
        self.finder.current()
    }

    /// Conditions for the latest controller observation of the selected pair.
    pub fn last_sample(&self) -> Option<(Duration, SampleConditions)> {
        self.last_sample
    }

    /// Advances counting at most once per controller sample, including when a tick
    /// arrives without a new pose. The caller may then lock a ready pair for fitting.
    pub fn update(&mut self, now: Duration, config: &FigureEightConfig) -> CountProgress {
        let until = now.min(self.samples.started_at.saturating_add(config.timeout));
        if until >= self.sample_limit {
            self.sample_limit = until;
            let selected = self.pair();
            let next = self.finder.update(
                until,
                &self.samples.trackers,
                &self.samples.controllers,
                config,
            );
            let identity = |pair: MatchedPair| (pair.tracker, pair.controller);
            let changed = selected.is_some() && selected.map(identity) != next.map(identity);
            if changed {
                self.count.reset_pair();
                self.fit_samples.clear();
                self.last_sample = None;
            }
            self.observe(until, next.filter(|_| !changed), config);
        }
        let progress = self.count.progress(now, &config.count);
        self.ready = progress.ready;
        progress
    }

    /// Freezes the matched devices and display count. Eligible samples can still
    /// be added for later fit retries.
    pub fn lock_pair(&mut self) -> bool {
        if self.locked {
            return true;
        }
        if !self.ready || self.pair().is_none() {
            return false;
        }
        self.finder.lock();
        self.count.lock();
        self.locked = true;
        true
    }

    pub fn fit(
        &self,
        config: &FigureEightConfig,
    ) -> (Result<FigureEightFit, FitError>, FigureEightDiagnostics) {
        let tracked_pair = self.pair().filter(|_| self.locked).and_then(|pair| {
            self.samples
                .trackers
                .get(&pair.tracker)
                .map(|poses| (pair, poses))
        });
        let Some((pair, poses)) = tracked_pair else {
            return axis_search::figure_eight(&[], std::iter::empty(), config);
        };
        let tracker_poses = through(poses, self.sample_limit);
        let aligned = |offset_ms| {
            self.fit_samples
                .iter()
                .filter_map(|sample| {
                    let at = tracker_time(sample.at, offset_ms)?;
                    Some(SamplePair {
                        tracker: pose_at(tracker_poses, at, config.max_sample_gap)?,
                        controller: sample.pose,
                    })
                })
                .collect::<Vec<_>>()
        };
        let center = aligned(pair.offset_ms);
        let offsets =
            refined_offsets(pair.offset_ms, config).map(|offset| (offset, aligned(offset)));
        axis_search::figure_eight(&center, offsets, config)
    }

    fn observe(
        &mut self,
        until: Duration,
        selected: Option<MatchedPair>,
        config: &FigureEightConfig,
    ) {
        // The central velocity estimate needs a later pose. Leave enough time
        // for that pose even when the tracker's samples carry later timestamps.
        let future = Duration::from_millis(u64::try_from(config.max_offset_ms).unwrap_or(0));
        let wait = (config.pair.speed_window / 2).saturating_add(future);
        let Some(mature_at) = until.checked_sub(wait) else {
            return;
        };
        let tracker = selected
            .and_then(|pair| self.samples.trackers.get(&pair.tracker))
            .map(|frames| through(frames, until));
        let velocity =
            |poses, at| velocity_at(poses, at, config.pair.speed_window, config.max_sample_gap);

        for (&device, stream) in &self.samples.controllers {
            let poses = through(stream, until);
            let motion = self.controllers.entry(device).or_default();
            let first = motion
                .last
                .map_or(0, |last| poses.partition_point(|sample| sample.at <= last));
            for &sample in through(poses, mature_at).get(first..).unwrap_or_default() {
                let interval = motion.last.map_or(Duration::ZERO, |last| sample.at - last);
                motion.last = Some(sample.at);
                let speed = velocity(poses, sample.at);
                let c4 =
                    motion
                        .window
                        .observe(sample.at, sample.pose.position, speed, &config.count);
                let Some((pair, poses)) = selected
                    .filter(|pair| pair.controller == device)
                    .zip(tracker)
                else {
                    continue;
                };
                let tracker_at = tracker_time(sample.at, pair.offset_ms);
                let paired = tracker_at
                    .is_some_and(|at| pose_at(poses, at, config.max_sample_gap).is_some());
                let conditions = self.count.observe(
                    CountSample {
                        at: sample.at,
                        interval,
                        position: sample.pose.position,
                        controller_speed: speed.map(|value| value.norm()),
                        tracker_speed: tracker_at
                            .and_then(|at| velocity(poses, at))
                            .map(|value| value.norm()),
                        paired,
                        c4,
                    },
                    &config.count,
                );
                self.last_sample = Some((sample.at, conditions));
                if conditions.figure_eight() {
                    self.fit_samples.push(sample);
                }
            }
        }
    }
}
