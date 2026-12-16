use std::collections::BTreeMap;
use std::time::Duration;

use super::{Collector, SamplePair, TimedSample, pose_at, through, tracker_time};
use crate::calib::axis_search;
use crate::calib::count::{CountSample, CountState, MotionWindow};
use crate::calib::pair::{PairFinder, refined_offsets, velocity_at};
use crate::calib::{
    CountProgress, FigureEightConfig, FigureEightDiagnostics, FigureEightFit, FigureEightFitStep,
    FitError, MatchedPair, SampleConditions,
};

#[derive(Default)]
struct ControllerMotion {
    last: Option<Duration>,
    window: MotionWindow,
}

/// Conditions evaluated for a mature controller sample on the collector's clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControllerObservation {
    pub controller: u32,
    pub at: Duration,
    pub interval: Duration,
    pub pair: Option<MatchedPair>,
    pub conditions: SampleConditions,
    pub matching_tracker: bool,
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
    observations: Vec<ControllerObservation>,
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
            observations: Vec::new(),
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

    pub fn observations(&self) -> &[ControllerObservation] {
        &self.observations
    }

    /// Whether a tracker has supplied a usable pose in the given interval.
    pub fn tracker_observed_since(&self, since: Duration, until: Duration) -> bool {
        self.samples.trackers.values().any(|samples| {
            through(samples, until)
                .last()
                .is_some_and(|sample| sample.at >= since)
        })
    }

    /// Advances counting at most once per controller sample, including when a tick
    /// arrives without a new pose. The caller may then lock a ready pair for fitting.
    pub fn update(&mut self, now: Duration, config: &FigureEightConfig) -> CountProgress {
        let deadline = self.samples.started_at.saturating_add(config.timeout);
        let until = now.min(deadline);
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
            self.observe(until, next.filter(|_| !changed), until == deadline, config);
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

    /// Before the last fit, use the locked alignment and the poses already
    /// available at the last update to admit all mature samples.
    pub fn flush_mature_fit_samples(&mut self, config: &FigureEightConfig) {
        if self.locked {
            self.observe(self.sample_limit, self.pair(), true, config);
        }
    }

    pub fn fit(
        &self,
        config: &FigureEightConfig,
    ) -> (Result<FigureEightFit, FitError>, FigureEightDiagnostics) {
        let Some(input) = self.fit_input() else {
            return axis_search::figure_eight(&[], std::iter::empty(), config);
        };
        let aligned = |offset| input.aligned(offset, config);
        let center = aligned(input.offset_ms);
        let offsets =
            refined_offsets(input.offset_ms, config).map(|offset| (offset, aligned(offset)));
        let acceleration =
            |at, axis| super::super::accel::at(input.tracker, self.sample_limit, axis, at, config);
        axis_search::figure_eight_refined_with_accel(
            &center,
            offsets,
            aligned,
            acceleration,
            config,
        )
    }

    /// Fits T1 and freezes a possible second stage without applying or saving it.
    /// A pending solve owns its selected samples and a copy of these settings;
    /// later observations, collector updates, and settings cannot alter T2.
    pub fn fit_stage_one(
        &self,
        config: &FigureEightConfig,
    ) -> (Result<FigureEightFitStep, FitError>, FigureEightDiagnostics) {
        let Some(input) = self.fit_input() else {
            let (outcome, diagnostics) = axis_search::figure_eight(&[], std::iter::empty(), config);
            return (outcome.map(FigureEightFitStep::Complete), diagnostics);
        };
        let aligned = |offset| input.aligned(offset, config);
        let center = aligned(input.offset_ms);
        let offsets =
            refined_offsets(input.offset_ms, config).map(|offset| (offset, aligned(offset)));
        let acceleration =
            |at, axis| super::super::accel::at(input.tracker, self.sample_limit, axis, at, config);
        axis_search::figure_eight_stage_one_with_accel(
            &center,
            offsets,
            aligned,
            acceleration,
            config,
        )
    }

    fn fit_input(&self) -> Option<FigureEightFitInput<'_>> {
        let pair = self.pair().filter(|_| self.locked)?;
        let tracker = self.samples.trackers.get(&pair.tracker)?;
        Some(FigureEightFitInput {
            offset_ms: pair.offset_ms,
            tracker: through(tracker, self.sample_limit),
            controller: &self.fit_samples,
        })
    }

    /// Mean position of the same aligned figure-eight samples used by the fit.
    /// Returned coordinates already have the fitted axis map applied.
    pub fn fitted_tracker_mean(
        &self,
        axis: crate::AxisMap,
        offset_ms: i32,
        config: &FigureEightConfig,
    ) -> Option<crate::Vec3> {
        let input = self.fit_input()?;
        let samples = input.aligned(offset_ms, config);
        if samples.is_empty() {
            return None;
        }
        let mut mean = crate::Vec3::ZERO;
        for (index, sample) in samples.iter().enumerate() {
            let position = axis.apply_position(sample.tracker.position);
            mean = mean + (position - mean) * (1.0 / (index + 1) as f64);
        }
        [mean.x, mean.y, mean.z]
            .into_iter()
            .all(f64::is_finite)
            .then_some(mean)
    }

    /// Optional replay analysis of the final selected pair and position offset.
    /// This method does not change fitting, counting, or any persisted record.
    pub fn motion_diagnostics(
        &self,
        config: &FigureEightConfig,
        diagnostics: &FigureEightDiagnostics,
    ) -> Option<crate::calib::MotionDiagnostics> {
        let fit = diagnostics.fit?;
        let refinement = diagnostics.refinement?;
        let pair = self.pair().filter(|_| self.locked)?;
        let tracker_poses = through(self.samples.trackers.get(&pair.tracker)?, self.sample_limit);
        let intervals: BTreeMap<_, _> = self
            .observations
            .iter()
            .filter(|observation| {
                observation.controller == pair.controller
                    && observation.conditions.figure_eight()
                    && observation.pair.is_some_and(|observed| {
                        observed.tracker == pair.tracker && observed.controller == pair.controller
                    })
            })
            .map(|observation| {
                (
                    observation.at,
                    observation.interval.min(config.count.max_sample_interval),
                )
            })
            .collect();
        let mut samples = Vec::with_capacity(self.fit_samples.len());
        for sample in &self.fit_samples {
            let Some(at) = tracker_time(sample.at, refinement.position_offset_ms) else {
                continue;
            };
            let Some(tracker) = pose_at(tracker_poses, at, config.max_sample_gap) else {
                continue;
            };
            samples.push((
                SamplePair {
                    controller_at: sample.at,
                    tracker,
                    controller: sample.pose,
                },
                *intervals.get(&sample.at)?,
            ));
        }
        let controllers = through(
            self.samples.controllers.get(&pair.controller)?,
            self.sample_limit,
        );
        Some(crate::calib::motion::analyze(
            &samples,
            controllers,
            fit.axis_map,
            config,
        ))
    }

    fn observe(
        &mut self,
        until: Duration,
        selected: Option<MatchedPair>,
        at_deadline: bool,
        config: &FigureEightConfig,
    ) {
        // The central velocity estimate needs a later pose. Leave enough time
        // for that pose even when the tracker's samples carry later timestamps.
        let future = Duration::from_millis(u64::try_from(config.max_offset_ms).unwrap_or(0));
        let wait = (config.pair.speed_window / 2).saturating_add(future);
        let streaming_limit = until.checked_sub(wait);
        let forward_window = config.pair.speed_window - config.pair.speed_window / 2;
        let tracker = selected
            .and_then(|pair| self.samples.trackers.get(&pair.tracker))
            .map(|frames| through(frames, until));
        let velocity =
            |poses, at| velocity_at(poses, at, config.pair.speed_window, config.max_sample_gap);

        for (&device, stream) in &self.samples.controllers {
            let poses = through(stream, until);
            let pairing = selected
                .filter(|pair| pair.controller == device)
                .zip(tracker);
            let mature_at = if at_deadline {
                final_maturity(poses, pairing, forward_window)
            } else {
                streaming_limit
            };
            let Some(mature_at) = mature_at else {
                continue;
            };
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
                let controller_speed = speed.map(|value| value.norm());
                let conditions = if let Some((pair, poses)) = pairing {
                    let tracker_at = tracker_time(sample.at, pair.offset_ms);
                    let paired = tracker_at
                        .is_some_and(|at| pose_at(poses, at, config.max_sample_gap).is_some());
                    let conditions = self.count.observe(
                        CountSample {
                            at: sample.at,
                            interval,
                            position: sample.pose.position,
                            controller_speed,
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
                    conditions
                } else {
                    SampleConditions {
                        c2: controller_speed
                            .is_some_and(|speed| speed >= config.count.min_moving_speed_m_s),
                        c4,
                        ..SampleConditions::default()
                    }
                };
                let matching_tracker = (conditions.c1 && conditions.c3)
                    || (conditions.c2
                        && self.finder.current().is_some()
                        && self.finder.scores().iter().any(|score| {
                            if score.controller != device
                                || score.correlation < config.min_correlation
                            {
                                return false;
                            }
                            let Some((at, poses)) = tracker_time(sample.at, score.offset_ms)
                                .zip(self.samples.trackers.get(&score.tracker))
                            else {
                                return false;
                            };
                            let poses = through(poses, until);
                            controller_speed
                                .zip(velocity(poses, at).map(|value| value.norm()))
                                .is_some_and(|(controller, tracker)| {
                                    config.count.speeds_agree(controller, tracker)
                                })
                        }));
                self.observations.push(ControllerObservation {
                    controller: device,
                    at: sample.at,
                    interval: interval.min(config.count.max_sample_interval),
                    pair: pairing.map(|(pair, _)| pair),
                    conditions,
                    matching_tracker,
                });
            }
        }
    }
}

/// Both fit entry points use the same raw prefix and accepted controller samples.
struct FigureEightFitInput<'a> {
    offset_ms: i32,
    tracker: &'a [TimedSample],
    controller: &'a [TimedSample],
}

impl FigureEightFitInput<'_> {
    fn aligned(&self, offset_ms: i32, config: &FigureEightConfig) -> Vec<SamplePair> {
        self.controller
            .iter()
            .filter_map(|sample| {
                let at = tracker_time(sample.at, offset_ms)?;
                Some(SamplePair {
                    controller_at: sample.at,
                    tracker: pose_at(self.tracker, at, config.max_sample_gap)?,
                    controller: sample.pose,
                })
            })
            .collect()
    }
}

fn final_maturity(
    controllers: &[TimedSample],
    pairing: Option<(MatchedPair, &[TimedSample])>,
    forward_window: Duration,
) -> Option<Duration> {
    let controller_end = controllers.last()?.at.checked_sub(forward_window)?;
    let Some((pair, trackers)) = pairing else {
        return Some(controller_end);
    };
    let tracker_end = trackers.last()?.at.checked_sub(forward_window)?;
    // The tracker is evaluated at controller time minus the offset, so
    // translate the tracker's bound back into controller time by adding it.
    let shift = Duration::from_millis(u64::from(pair.offset_ms.unsigned_abs()));
    let aligned_end = if pair.offset_ms < 0 {
        tracker_end.checked_sub(shift)?
    } else {
        tracker_end.saturating_add(shift)
    };
    Some(controller_end.min(aligned_end))
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use crate::{Pose, Quat, Vec3};

    use super::*;

    const START: Duration = Duration::from_secs(2);
    const DEADLINE_FRAME: u64 = 600;

    fn frame_at(frame: u64) -> Duration {
        START + Duration::from_nanos(frame * 1_000_000_000 / 30)
    }

    fn figure_eight_pose(seconds: f64) -> Pose {
        let phase = seconds * TAU / 3.0;
        Pose {
            position: Vec3::new(0.25 * phase.sin(), 0.15 * (2.0 * phase).sin(), -0.55),
            rotation: Quat::IDENTITY,
        }
    }

    fn collecting_at_deadline(
        config: &FigureEightConfig,
        offset_ms: i32,
        controller_last: u64,
        tracker_last: u64,
    ) -> FigureEightCollector {
        let mut collector = FigureEightCollector::new(START);
        for frame in 0..=controller_last.max(tracker_last) {
            let at = frame_at(frame);
            let seconds = (at - START).as_secs_f64();
            if frame <= controller_last {
                assert!(collector.add_controller(
                    2,
                    TimedSample {
                        at,
                        pose: figure_eight_pose(seconds),
                    }
                ));
            }
            if frame <= tracker_last {
                assert!(collector.add_tracker(
                    1,
                    TimedSample {
                        at,
                        pose: figure_eight_pose(seconds + f64::from(offset_ms) / 1_000.0),
                    }
                ));
            }
        }

        for frame in 0..DEADLINE_FRAME {
            collector.update(frame_at(frame), config);
        }
        assert_eq!(collector.pair().unwrap().offset_ms, offset_ms);
        assert!(collector.lock_pair());
        collector
    }

    #[test]
    fn deadline_fit_uses_the_same_final_samples_as_waiting_for_streaming_maturity() {
        let config = FigureEightConfig::default();
        let longer = FigureEightConfig {
            timeout: Duration::from_secs(21),
            ..config.clone()
        };
        let mut on_time = collecting_at_deadline(&config, 0, DEADLINE_FRAME, DEADLINE_FRAME);
        let mut last_retry = collecting_at_deadline(&longer, 0, DEADLINE_FRAME, DEADLINE_FRAME);
        let mut streaming = collecting_at_deadline(&longer, 0, DEADLINE_FRAME, DEADLINE_FRAME);
        let before = on_time.fit_samples.len();

        streaming.update(frame_at(DEADLINE_FRAME), &longer);
        assert_eq!(streaming.last_sample().unwrap().0, frame_at(594)); // 19.800 s
        streaming.update(frame_at(598) + Duration::from_millis(200), &longer);
        let expected = streaming.last_sample().unwrap();
        assert_eq!(expected.0, frame_at(598)); // 19.933… s
        assert!(expected.1.figure_eight());

        on_time.update(frame_at(DEADLINE_FRAME), &config);
        assert_eq!(on_time.last_sample(), Some(expected));
        assert_eq!(on_time.fit_samples, streaming.fit_samples);
        assert!(on_time.fit_samples.len() > before);
        assert_eq!(on_time.fit_samples.last().unwrap().at, frame_at(598));

        last_retry.update(frame_at(DEADLINE_FRAME), &longer);
        assert!(last_retry.fit_samples.len() < on_time.fit_samples.len());
        last_retry.flush_mature_fit_samples(&longer);
        assert_eq!(last_retry.fit_samples, on_time.fit_samples);
    }

    #[test]
    fn fitted_tracker_mean_uses_only_locked_aligned_figure_eight_samples() {
        let config = FigureEightConfig::default();
        let axis = "+z+y-x".parse().unwrap();
        assert!(
            FigureEightCollector::new(START)
                .fitted_tracker_mean(axis, 0, &config)
                .is_none()
        );
        let mut collector = collecting_at_deadline(&config, 100, 606, 606);
        collector.update(frame_at(DEADLINE_FRAME), &config);
        let samples = collector.fit_input().unwrap().aligned(100, &config);
        let expected = samples.iter().fold(Vec3::ZERO, |sum, sample| {
            sum + axis.apply_position(sample.tracker.position)
        }) * (1.0 / samples.len() as f64);
        let actual = collector.fitted_tracker_mean(axis, 100, &config).unwrap();
        assert!((actual - expected).norm() < 1e-12);
        // Unobserved later tracker poses cannot shift the frozen fitted input.
        collector.add_tracker(
            1,
            TimedSample {
                at: frame_at(700),
                pose: Pose {
                    position: Vec3::new(100.0, 200.0, 300.0),
                    rotation: Quat::IDENTITY,
                },
            },
        );
        assert_eq!(
            collector.fitted_tracker_mean(axis, 100, &config),
            Some(actual)
        );
    }

    #[test]
    fn deadline_maturity_accounts_for_signed_shifts_and_actual_stream_ends() {
        let config = FigureEightConfig::default();
        for (offset_ms, controller_last, tracker_last, final_frame) in [
            (-100, 606, 606, 595),
            (100, 606, 606, 598),
            (0, 600, 597, 595),
            (0, 597, 600, 595),
        ] {
            let mut collector =
                collecting_at_deadline(&config, offset_ms, controller_last, tracker_last);
            collector.update(frame_at(DEADLINE_FRAME), &config);
            assert_eq!(
                collector.last_sample().unwrap().0,
                frame_at(final_frame),
                "offset {offset_ms} ms, controller {controller_last}, tracker {tracker_last}"
            );
        }
    }

    #[test]
    fn pending_second_stage_owns_the_first_stage_samples_and_settings() {
        let mut config = FigureEightConfig {
            scale_method: crate::calib::ScaleMethod::Staged,
            ..FigureEightConfig::default()
        };
        let mut collector = collecting_at_deadline(&config, 0, DEADLINE_FRAME, DEADLINE_FRAME);
        collector.update(frame_at(DEADLINE_FRAME), &config);
        let expected = collector.fit(&config);
        let (step, diagnostics) = collector.fit_stage_one(&config);
        let FigureEightFitStep::Pending(pending) = step.unwrap() else {
            panic!("the regular staged fit must yield T1 first");
        };
        assert_eq!(pending.first_fit(), diagnostics.stage1.unwrap().fit);

        // Both stream data and settings change after T1. The pending solve must
        // neither borrow these values nor admit observations from this later tick.
        config.timeout = Duration::from_secs(21);
        config.stage2_reference = crate::calib::Stage2Reference::Grip;
        config.min_scale = 2.0;
        config.max_scale = 3.0;
        for frame in DEADLINE_FRAME + 1..DEADLINE_FRAME + 30 {
            let at = frame_at(frame);
            let mut pose = figure_eight_pose((at - START).as_secs_f64());
            pose.position = pose.position + Vec3::new(1.0, -2.0, 3.0);
            collector.add_tracker(1, TimedSample { at, pose });
            collector.add_controller(2, TimedSample { at, pose });
        }
        collector.update(frame_at(DEADLINE_FRAME + 29), &config);
        drop(collector);
        assert_eq!(pending.finish(), expected);
    }
}
