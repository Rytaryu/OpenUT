//! A free position-only fit for the comparison report, never a calibration input.

use super::super::solve::{self, CandidateError};
use super::super::{FigureEightConfig, SamplePair, ScaleMode};
use super::{
    GAP, OverlapInterval, OverlapTransform, TimedSample, ordered_valid, pose_at, tracker_time,
};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AfterReferenceScale {
    pub scale: f64,
    /// Bartlett HAC error (lag 10), divided by the free fitted scale.
    pub relative_hac_se: f64,
    pub duration: Duration,
    pub sample_count: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AfterReferenceError {
    TooShort,
    TooFewSamples,
    Unsolved,
    NonPositiveScale,
}

/// Fits yaw, scale, translation and grip to the already selected AFTER interval.
/// Only the saved axis map and position delay are retained; no acceleration term,
/// prior, scale limits or orientation-yaw evidence enter this reference value.
pub fn fit_after_reference(
    tracker: &[TimedSample],
    controller: &[TimedSample],
    anchor: OverlapTransform,
    interval: &OverlapInterval,
) -> Result<AfterReferenceScale, AfterReferenceError> {
    if interval.duration() < Duration::from_secs(2) {
        return Err(AfterReferenceError::TooShort);
    }
    if interval.controller_times.len() < 20 {
        return Err(AfterReferenceError::TooFewSamples);
    }
    if !anchor.valid()
        || interval
            .controller_times
            .first()
            .is_some_and(|at| *at < interval.start)
        || interval
            .controller_times
            .last()
            .is_some_and(|at| *at > interval.end)
        || interval
            .controller_times
            .windows(2)
            .any(|pair| pair[0] >= pair[1])
    {
        return Err(AfterReferenceError::Unsolved);
    }
    let tracker = ordered_valid(tracker);
    let controller = ordered_valid(controller);
    let samples = interval
        .controller_times
        .iter()
        .map(|&at| {
            let controller = controller
                .binary_search_by_key(&at, |sample| sample.at)
                .ok()
                .map(|index| controller[index].pose)?;
            let tracker = tracker_time(at, anchor.position_offset_ms)
                .and_then(|time| pose_at(&tracker, time, GAP))?;
            Some(SamplePair {
                controller_at: at,
                tracker,
                controller,
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(AfterReferenceError::Unsolved)?;
    let config = FigureEightConfig {
        lever_regularization: 0.0025,
        theta_orientation_weight: 0.0,
        scale_hac_lag: 10,
        ..FigureEightConfig::default()
    };
    // Estimated selects the same seven linear parameters plus yaw search used
    // by the free figure-eight fit, without its subsequent quality/shrinkage gates.
    let fitted = solve::solve(&samples, anchor.axis_map, ScaleMode::Estimated, &config).map_err(
        |error| match error {
            CandidateError::Unsolved => AfterReferenceError::Unsolved,
            CandidateError::NonPositiveScale => AfterReferenceError::NonPositiveScale,
        },
    )?;
    let scale = fitted.calibration.scale;
    let relative_hac_se = solve::scale_se_hac(
        &samples,
        anchor.axis_map,
        fitted.calibration.yaw_rad,
        &config,
    )
    .map(|error| error / scale)
    .filter(|error| error.is_finite())
    .ok_or(AfterReferenceError::Unsolved)?;
    Ok(AfterReferenceScale {
        scale,
        relative_hac_se,
        duration: interval.duration(),
        sample_count: samples.len(),
    })
}

#[cfg(test)]
mod tests;
