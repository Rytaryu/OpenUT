//! Comparable measurements on one anchor-selected interval and common sample mask.

use std::time::Duration;

use super::{
    GAP, MIN_INTERVAL, OverlapError, OverlapTransform, Pair, TimedSample, Vec3, discrepancy,
    finite, fit_grip, ordered_valid, pose_at, select_interval, statistics, tracker_time,
};

/// An anchor transform determines these bounds and controller timestamps only once.
#[derive(Clone, Debug, PartialEq)]
pub struct OverlapInterval {
    pub start: Duration,
    pub end: Duration,
    pub controller_times: Vec<Duration>,
}

impl OverlapInterval {
    pub fn duration(&self) -> Duration {
        self.end.saturating_sub(self.start)
    }
}

/// Unrounded position errors, with a separately fitted grip for this transform.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlapStatistics {
    pub sample_count: usize,
    pub grip_m: Vec3,
    pub rms_m: f64,
    pub median_m: f64,
}

/// Statistics follow the supplied transform order and all use controller_times.
#[derive(Clone, Debug, PartialEq)]
pub struct OverlapBatch {
    pub controller_times: Vec<Duration>,
    pub statistics: Vec<OverlapStatistics>,
}

/// Uses the existing three-second grip and sustained separation rule once.
pub fn select_overlap_interval(
    tracker: &[TimedSample],
    controller: &[TimedSample],
    anchor: OverlapTransform,
) -> Result<OverlapInterval, OverlapError> {
    if !anchor.valid() {
        return Err(OverlapError::InvalidTransform);
    }
    let tracker = ordered_valid(tracker);
    let controller = ordered_valid(controller);
    let mut pairs: Vec<_> = controller
        .iter()
        .filter_map(|sample| aligned_pair(&tracker, sample, anchor))
        .collect();
    let (start, end) = select_interval(&mut pairs, None)?;
    // An overflowing or otherwise unusable anchor must not select a misleading interval.
    let grip = fit_grip(&pairs);
    if !finite(grip)
        || pairs
            .iter()
            .any(|pair| !discrepancy(pair, grip).is_finite())
    {
        return Err(OverlapError::Unsolved);
    }
    Ok(OverlapInterval {
        start,
        end,
        controller_times: pairs.into_iter().map(|pair| pair.at).collect(),
    })
}

/// Keeps only timestamps supported by every transform, then refits every grip.
/// The anchor bounds are never selected again from any of the evaluated transforms.
pub fn evaluate_overlap_batch_on_interval(
    tracker: &[TimedSample],
    controller: &[TimedSample],
    interval: &OverlapInterval,
    transforms: &[OverlapTransform],
) -> Result<OverlapBatch, OverlapError> {
    if transforms.is_empty() {
        return Err(OverlapError::NoSamples);
    }
    if transforms.iter().any(|transform| !transform.valid()) {
        return Err(OverlapError::InvalidTransform);
    }
    validate_times(&interval.controller_times)?;
    if interval.duration() < MIN_INTERVAL
        || interval.controller_times[0] < interval.start
        || interval
            .controller_times
            .last()
            .is_some_and(|at| *at > interval.end)
    {
        return Err(OverlapError::TooShort);
    }
    let tracker = ordered_valid(tracker);
    let controller = ordered_valid(controller);
    let controller_times: Vec<_> = interval
        .controller_times
        .iter()
        .copied()
        .filter(|at| {
            controller_at(&controller, *at).is_some_and(|sample| {
                transforms
                    .iter()
                    .all(|transform| aligned_pair(&tracker, sample, *transform).is_some())
            })
        })
        .collect();
    validate_times(&controller_times)?;
    let statistics = transforms
        .iter()
        .map(|transform| evaluate_ordered(&tracker, &controller, *transform, &controller_times))
        .collect::<Result<_, _>>()?;
    Ok(OverlapBatch {
        controller_times,
        statistics,
    })
}

/// Evaluates exactly these timestamps. Missing samples produce an error, not a smaller mask.
pub fn evaluate_overlap_on_times(
    tracker: &[TimedSample],
    controller: &[TimedSample],
    transform: OverlapTransform,
    controller_times: &[Duration],
) -> Result<OverlapStatistics, OverlapError> {
    if !transform.valid() {
        return Err(OverlapError::InvalidTransform);
    }
    validate_times(controller_times)?;
    evaluate_ordered(
        &ordered_valid(tracker),
        &ordered_valid(controller),
        transform,
        controller_times,
    )
}

fn validate_times(times: &[Duration]) -> Result<(), OverlapError> {
    times.first().ok_or(OverlapError::NoSamples)?;
    if times.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(OverlapError::NoSamples);
    }
    if times.len() < 2 {
        return Err(OverlapError::TooShort);
    }
    Ok(())
}

fn controller_at(controller: &[TimedSample], at: Duration) -> Option<&TimedSample> {
    controller
        .binary_search_by_key(&at, |sample| sample.at)
        .ok()
        .map(|index| &controller[index])
}

fn aligned_pair(
    tracker: &[TimedSample],
    controller: &TimedSample,
    transform: OverlapTransform,
) -> Option<Pair> {
    let at = tracker_time(controller.at, transform.position_offset_ms)?;
    let tracker = transform.apply(pose_at(tracker, at, GAP)?);
    (finite(tracker.position) && finite(controller.pose.position)).then_some(Pair {
        at: controller.at,
        tracker,
        controller: controller.pose.position,
    })
}

fn evaluate_ordered(
    tracker: &[TimedSample],
    controller: &[TimedSample],
    transform: OverlapTransform,
    times: &[Duration],
) -> Result<OverlapStatistics, OverlapError> {
    let pairs = times
        .iter()
        .map(|at| {
            controller_at(controller, *at)
                .and_then(|sample| aligned_pair(tracker, sample, transform))
                .ok_or(OverlapError::NoSamples)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let grip_m = fit_grip(&pairs);
    let errors: Vec<_> = pairs.iter().map(|pair| discrepancy(pair, grip_m)).collect();
    if !finite(grip_m) || errors.iter().any(|error| !error.is_finite()) {
        return Err(OverlapError::Unsolved);
    }
    let maximum = errors.iter().copied().fold(0.0_f64, f64::max);
    let rms_m = if maximum == 0.0 {
        0.0
    } else {
        maximum
            * (errors
                .iter()
                .map(|error| (error / maximum).powi(2))
                .sum::<f64>()
                / errors.len() as f64)
                .sqrt()
    };
    let median_m = statistics(errors)[0].ok_or(OverlapError::NoSamples)?;
    if !rms_m.is_finite() || !median_m.is_finite() {
        return Err(OverlapError::Unsolved);
    }
    Ok(OverlapStatistics {
        sample_count: pairs.len(),
        grip_m,
        rms_m,
        median_m,
    })
}

#[cfg(test)]
mod tests;
