//! Read-only separation of pose timing, prediction and calibration residuals.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use crate::{Pose, Quat, Vec3};

use super::collect::{pose_at, tracker_time};
use super::{OverlapTransform, TimedSample};

const MAX_GAP: Duration = Duration::from_millis(50);
const RATE_HALF_WINDOW: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TimeSearchReason {
    InsufficientRotation,
    InsufficientStationary,
    InsufficientTranslation,
    Edge,
    AbsorbedByGrip,
    AbsorbedByConstant,
    NoMotion,
    Unstable,
    NoSamples,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimeEstimate {
    pub offset_ms: i32,
    pub standard_error_ms: f64,
    pub eta: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimeSearch {
    pub estimate: Option<TimeEstimate>,
    pub reason: Option<TimeSearchReason>,
    /// Retained for checking identifiability; no offset is retained on failure.
    pub eta: Option<f64>,
    pub sample_count: usize,
}

impl TimeSearch {
    fn failed(reason: TimeSearchReason, sample_count: usize, eta: Option<f64>) -> Self {
        Self {
            estimate: None,
            reason: Some(reason),
            eta,
            sample_count,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VrTiming {
    pub grip_m: Option<Vec3>,
    pub position: TimeSearch,
    pub orientation: TimeSearch,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PredictionSample {
    pub sample: TimedSample,
    pub horizon_s: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ResidualBin {
    pub sample_count: usize,
    pub median_m: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AngleResidualBin {
    pub sample_count: usize,
    pub median_m: Option<f64>,
    pub orientation_median_rad: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResidualDiagnostics {
    pub speed_bins: [ResidualBin; 5],
    pub angular_speed_bins: [ResidualBin; 5],
    pub slow_angle_bins: [AngleResidualBin; 4],
    /// Vector residuals about their centered 0.5-second mean, within stationary
    /// runs lasting at least 0.3 seconds; absent when there is no usable run.
    pub stationary_jitter_rms_m: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PredictionBin {
    pub sample_count: usize,
    /// Metres for speed bins, radians for angular-speed bins.
    pub median_error: Option<f64>,
    pub baseline_ratio: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PredictionDiagnostics {
    pub speed_bins: [PredictionBin; 3],
    pub angular_speed_bins: [PredictionBin; 3],
}

#[derive(Clone, Copy)]
struct SearchRow {
    target: Vec3,
    rotation: Quat,
    relative: Quat,
    motion_s: f64,
}

#[derive(Clone, Copy)]
enum Nuisance {
    Grip(Vec3),
    Translation(Vec3),
    Rotation(Quat),
}

#[derive(Clone, Copy)]
enum SearchKind {
    Grip,
    Translation,
    Rotation,
}

impl SearchKind {
    fn information_floor(self, count: usize) -> f64 {
        let per_sample = match self {
            Self::Rotation => 0.05_f64.to_radians().powi(2),
            _ => 0.0001_f64.powi(2),
        };
        per_sample * count as f64
    }
}

fn choose_cost_candidate(costs: &[f64], center: usize, floor: f64) -> Option<usize> {
    let minimum = costs.iter().copied().fold(f64::INFINITY, f64::min);
    if !minimum.is_finite() {
        return None;
    }
    // Scale numerical ties by the same physical-unit information threshold
    // used for eta. Apply it even when the residual is above numerical zero.
    let tolerance = (minimum * 1e-12).max(floor * 1e-6);
    costs
        .iter()
        .enumerate()
        .filter(|(_, cost)| **cost <= minimum + tolerance)
        .min_by_key(|(index, _)| (index.abs_diff(center), *index))
        .map(|(index, _)| index)
}

struct Search {
    center_ms: i32,
    half_width_ms: i32,
    kind: SearchKind,
    /// Every candidate uses exactly the same observations, including omissions.
    candidates: Vec<Vec<SearchRow>>,
}

impl Search {
    fn fit(&self, candidate: usize, indices: &[usize]) -> (Nuisance, f64) {
        let rows = &self.candidates[candidate];
        let inverse_count = (indices.len() as f64).recip();
        let nuisance = match self.kind {
            SearchKind::Grip => Nuisance::Grip(
                indices.iter().fold(Vec3::ZERO, |sum, &i| {
                    sum + rows[i].rotation.conjugate().rotate(rows[i].target)
                }) * inverse_count,
            ),
            SearchKind::Translation => Nuisance::Translation(
                indices
                    .iter()
                    .fold(Vec3::ZERO, |sum, &i| sum + rows[i].target)
                    * inverse_count,
            ),
            SearchKind::Rotation => {
                Nuisance::Rotation(mean_rotation(indices.iter().map(|&i| rows[i].relative)))
            }
        };
        (nuisance, self.cost(candidate, indices, nuisance))
    }

    fn cost(&self, candidate: usize, indices: &[usize], nuisance: Nuisance) -> f64 {
        indices
            .iter()
            .map(|&i| {
                let row = self.candidates[candidate][i];
                match nuisance {
                    Nuisance::Grip(grip) => squared(row.target - row.rotation.rotate(grip)),
                    Nuisance::Translation(offset) => squared(row.target - offset),
                    Nuisance::Rotation(rotation) => angle(row.relative, rotation).powi(2),
                }
            })
            .sum()
    }

    fn optimum(&self, indices: &[usize]) -> Result<(i32, f64), (TimeSearchReason, Option<f64>)> {
        if indices.is_empty() {
            return Err((TimeSearchReason::NoSamples, None));
        }
        let fits: Vec<_> = (0..self.candidates.len())
            .map(|candidate| self.fit(candidate, indices))
            .collect();
        let costs: Vec<_> = fits.iter().map(|(_, cost)| *cost).collect();
        let floor = self.kind.information_floor(indices.len());
        let best = choose_cost_candidate(&costs, self.half_width_ms as usize, floor)
            .ok_or((TimeSearchReason::NoSamples, None))?;
        let first_ms = self.center_ms - self.half_width_ms;
        let (nuisance, minimum) = fits[best];
        let rows = &self.candidates[best];
        let motion_s: f64 = indices.iter().map(|&i| rows[i].motion_s).sum();
        let evidence = match nuisance {
            Nuisance::Grip(grip) => motion_s >= 2.0 && grip.norm() >= 0.05,
            Nuisance::Translation(_) => indices.len() >= 30,
            Nuisance::Rotation(_) => motion_s >= 2.0,
        };
        if !evidence {
            let reason = match self.kind {
                SearchKind::Translation => TimeSearchReason::InsufficientTranslation,
                _ => TimeSearchReason::InsufficientRotation,
            };
            return Err((reason, None));
        }
        if best < 5 || best + 5 >= self.candidates.len() {
            return Err((TimeSearchReason::Edge, None));
        }
        let fixed_increase =
            (self.cost(best - 5, indices, nuisance) + self.cost(best + 5, indices, nuisance)) * 0.5
                - minimum;
        if fixed_increase <= floor {
            return Err((TimeSearchReason::NoMotion, None));
        }
        let increase = (fits[best - 5].1 + fits[best + 5].1) * 0.5 - minimum;
        let eta = (increase / fixed_increase).max(0.0);
        if eta < 0.25 {
            let reason = match self.kind {
                SearchKind::Grip => TimeSearchReason::AbsorbedByGrip,
                _ => TimeSearchReason::AbsorbedByConstant,
            };
            return Err((reason, Some(eta)));
        }
        Ok((first_ms + best as i32, eta))
    }

    /// One identifiability gate shared by all three time-offset estimators.
    fn evaluate(&self) -> TimeSearch {
        let count = self.candidates.first().map_or(0, Vec::len);
        if count == 0 {
            let reason = match self.kind {
                SearchKind::Translation => TimeSearchReason::InsufficientTranslation,
                SearchKind::Rotation => TimeSearchReason::InsufficientRotation,
                SearchKind::Grip => TimeSearchReason::NoSamples,
            };
            return TimeSearch::failed(reason, count, None);
        }
        let indices: Vec<_> = (0..count).collect();
        let (offset_ms, eta) = match self.optimum(&indices) {
            Ok(value) => value,
            Err((reason, eta)) => return TimeSearch::failed(reason, count, eta),
        };
        let mut leave_one_out = [0.0; 6];
        let block_size = count / 6;
        for (block, result) in leave_one_out.iter_mut().enumerate() {
            let start = block * block_size;
            let end = if block == 5 {
                count
            } else {
                start + block_size
            };
            let remaining: Vec<_> = indices
                .iter()
                .copied()
                .filter(|&index| index < start || index >= end)
                .collect();
            match self.optimum(&remaining) {
                Ok((offset, _)) => *result = f64::from(offset),
                Err(_) => return TimeSearch::failed(TimeSearchReason::Unstable, count, Some(eta)),
            }
        }
        let mean = leave_one_out.iter().sum::<f64>() / 6.0;
        let standard_error_ms = (5.0 / 6.0
            * leave_one_out
                .iter()
                .map(|x| (x - mean).powi(2))
                .sum::<f64>())
        .sqrt();
        if standard_error_ms > 2.0 {
            return TimeSearch::failed(TimeSearchReason::Unstable, count, Some(eta));
        }
        TimeSearch {
            estimate: Some(TimeEstimate {
                offset_ms,
                standard_error_ms,
                eta,
            }),
            reason: None,
            eta: Some(eta),
            sample_count: count,
        }
    }
}

/// Keeps the spatial transform and position offset fixed while refitting the grip.
/// A positive result samples tracker orientation at controller time minus offset.
pub fn estimate_grip_timing(
    tracker: &[TimedSample],
    controller: &[TimedSample],
    transform: OverlapTransform,
    times: &[Duration],
) -> TimeSearch {
    if !valid_transform(transform) {
        return TimeSearch::failed(TimeSearchReason::NoSamples, 0, None);
    }
    let tracker = ordered(tracker);
    let controller = ordered(controller);
    let Some(first_ms) = transform.position_offset_ms.checked_sub(20) else {
        return TimeSearch::failed(TimeSearchReason::NoSamples, 0, None);
    };
    if transform.position_offset_ms.checked_add(20).is_none() {
        return TimeSearch::failed(TimeSearchReason::NoSamples, 0, None);
    }
    let mut candidates = vec![Vec::new(); 41];
    for at in ordered_times(times) {
        let Some(position_at) = tracker_time(at, transform.position_offset_ms) else {
            continue;
        };
        let Some(position) = pose_at(&tracker, position_at, MAX_GAP) else {
            continue;
        };
        let Some(controller_pose) = pose_at(&controller, at, MAX_GAP) else {
            continue;
        };
        let Some((_, angular_speed)) = rates(&tracker, position_at) else {
            continue;
        };
        let target = controller_pose.position - mapped(transform, position).position;
        let rotations: Option<Vec<_>> = (0..41)
            .map(|index| {
                let at = tracker_time(at, first_ms + index)?;
                Some(mapped(transform, pose_at(&tracker, at, MAX_GAP)?).rotation)
            })
            .collect();
        let Some(rotations) = rotations else { continue };
        let motion_s = if angular_speed > 90.0_f64.to_radians() {
            sample_span(&controller, at)
        } else {
            0.0
        };
        for (candidate, rotation) in candidates.iter_mut().zip(rotations) {
            candidate.push(SearchRow {
                target,
                rotation,
                relative: Quat::IDENTITY,
                motion_s,
            });
        }
    }
    Search {
        center_ms: transform.position_offset_ms,
        half_width_ms: 20,
        kind: SearchKind::Grip,
        candidates,
    }
    .evaluate()
}

/// Estimates tracker delays inside SteamVR. Positive delays sample the tracker
/// later than the controller. Display streams reuse the zero-prediction grip.
pub fn estimate_vr_timing(
    tracker: &[TimedSample],
    controller: &[TimedSample],
    times: &[Duration],
    stationary_grip: Option<Vec3>,
) -> VrTiming {
    let tracker = ordered(tracker);
    let controller = ordered(controller);
    let times = ordered_times(times);
    let still_times = stationary_times(&tracker, &times);
    let still: Vec<_> = times
        .iter()
        .filter_map(|&at| {
            if !still_times.contains(&at) {
                return None;
            }
            let tracker = pose_at(&tracker, at, MAX_GAP)?;
            let controller = pose_at(&controller, at, MAX_GAP)?;
            Some(
                tracker
                    .rotation
                    .conjugate()
                    .rotate(controller.position - tracker.position),
            )
        })
        .collect();
    let grip_m = stationary_grip.filter(|grip| finite(*grip)).or_else(|| {
        (still.len() >= 30).then(|| {
            still.iter().copied().fold(Vec3::ZERO, |a, b| a + b) * (still.len() as f64).recip()
        })
    });
    let mut rotation_candidates = vec![Vec::new(); 81];
    let mut position_candidates = vec![Vec::new(); 81];
    for at in times {
        let Some(controller_pose) = pose_at(&controller, at, MAX_GAP) else {
            continue;
        };
        let Some((_, angular_speed)) = rates(&tracker, at) else {
            continue;
        };
        let poses: Option<Vec<_>> = (-40..=40)
            .map(|offset| pose_at(&tracker, tracker_time(at, -offset)?, MAX_GAP))
            .collect();
        let Some(poses) = poses else { continue };
        if angular_speed >= 90.0_f64.to_radians() {
            let motion_s = sample_span(&controller, at);
            for (candidate, pose) in rotation_candidates.iter_mut().zip(&poses) {
                candidate.push(SearchRow {
                    target: Vec3::ZERO,
                    rotation: Quat::IDENTITY,
                    relative: pose.rotation.conjugate() * controller_pose.rotation,
                    motion_s,
                });
            }
        }
        let Some(grip) = grip_m else { continue };
        let Some((controller_speed, _)) = rates(&controller, at) else {
            continue;
        };
        if controller_speed < 0.3 {
            continue;
        }
        // Check every millisecond of the complete search neighbourhood, so
        // orientation-only delays cannot masquerade as translation delays.
        let maximum_angular: Option<Vec<_>> = (-40..=40)
            .map(|offset| rates(&tracker, tracker_time(at, -offset)?).map(|(_, omega)| omega))
            .collect();
        let Some(maximum_angular) = maximum_angular else {
            continue;
        };
        let maximum_angular = maximum_angular.into_iter().fold(0.0, f64::max);
        if maximum_angular * grip.norm() > 0.1 * controller_speed {
            continue;
        }
        for (candidate, pose) in position_candidates.iter_mut().zip(poses) {
            candidate.push(SearchRow {
                target: controller_pose.position - pose.position - pose.rotation.rotate(grip),
                rotation: Quat::IDENTITY,
                relative: Quat::IDENTITY,
                motion_s: 0.0,
            });
        }
    }
    let orientation = Search {
        center_ms: 0,
        half_width_ms: 40,
        kind: SearchKind::Rotation,
        candidates: rotation_candidates,
    }
    .evaluate();
    let position = if grip_m.is_some() {
        Search {
            center_ms: 0,
            half_width_ms: 40,
            kind: SearchKind::Translation,
            candidates: position_candidates,
        }
        .evaluate()
    } else {
        TimeSearch::failed(TimeSearchReason::InsufficientStationary, 0, None)
    };
    VrTiming {
        grip_m,
        position,
        orientation,
    }
}

/// Compares each prediction with the zero-prediction pose at its future time.
pub fn prediction_errors(
    zero: &[TimedSample],
    display: &[PredictionSample],
) -> PredictionDiagnostics {
    let zero = ordered(zero);
    let mut position: [Vec<(f64, f64)>; 3] = std::array::from_fn(|_| Vec::new());
    let mut orientation: [Vec<(f64, f64)>; 3] = std::array::from_fn(|_| Vec::new());
    for predicted in display {
        if !predicted.horizon_s.is_finite() || !(0.0..=0.2).contains(&predicted.horizon_s) {
            continue;
        }
        let Some(rotation) = predicted.sample.pose.rotation.normalized() else {
            continue;
        };
        if !finite(predicted.sample.pose.position) {
            continue;
        }
        let at = predicted.sample.at;
        let Some(future_at) = at.checked_add(Duration::from_secs_f64(predicted.horizon_s)) else {
            continue;
        };
        let Some(current) = pose_at(&zero, at, MAX_GAP) else {
            continue;
        };
        let Some(future) = pose_at(&zero, future_at, MAX_GAP) else {
            continue;
        };
        let Some((speed, angular)) = rates(&zero, at) else {
            continue;
        };
        if speed >= 0.3 {
            let index = bin(speed, &[0.6, 1.0]);
            let error = (predicted.sample.pose.position - future.position).norm();
            let baseline = (current.position - future.position).norm();
            if error.is_finite() && baseline.is_finite() {
                position[index].push((error, baseline));
            }
        }
        if angular >= 90.0_f64.to_radians() {
            let index = bin(angular.to_degrees(), &[180.0, 360.0]);
            orientation[index].push((
                angle(rotation, future.rotation),
                angle(current.rotation, future.rotation),
            ));
        }
    }
    PredictionDiagnostics {
        speed_bins: position.map(prediction_bin),
        angular_speed_bins: orientation.map(prediction_bin),
    }
}

/// Uses a caller-selected held interval and refits its grip independently for
/// each pose form. Counts below five deliberately have no reported median.
pub fn residual_diagnostics(
    tracker: &[TimedSample],
    controller: &[TimedSample],
    transform: OverlapTransform,
    times: &[Duration],
) -> Option<ResidualDiagnostics> {
    if !valid_transform(transform) {
        return None;
    }
    let tracker = ordered(tracker);
    let controller = ordered(controller);
    let pairs: Vec<_> = ordered_times(times)
        .into_iter()
        .filter_map(|at| {
            let tracker_at = tracker_time(at, transform.position_offset_ms)?;
            Some((
                at,
                mapped(transform, pose_at(&tracker, tracker_at, MAX_GAP)?),
                pose_at(&controller, at, MAX_GAP)?,
            ))
        })
        .collect();
    if pairs.is_empty() {
        return None;
    }
    let grip = pairs
        .iter()
        .fold(Vec3::ZERO, |sum, (_, tracker, controller)| {
            sum + tracker
                .rotation
                .conjugate()
                .rotate(controller.position - tracker.position)
        })
        * (pairs.len() as f64).recip();
    let orientation = mean_rotation(
        pairs
            .iter()
            .map(|(_, tracker, controller)| tracker.rotation.conjugate() * controller.rotation),
    );
    let initial_rotation = pairs[0].1.rotation;
    let held_tracker: Vec<_> = pairs
        .iter()
        .map(|&(at, pose, _)| TimedSample { at, pose })
        .collect();
    let still_times = stationary_times(&held_tracker, &ordered_times(times));
    let mut speed_bins: [Vec<f64>; 5] = std::array::from_fn(|_| Vec::new());
    let mut angular_bins: [Vec<f64>; 5] = std::array::from_fn(|_| Vec::new());
    let mut slow_bins: [Vec<(f64, f64)>; 4] = std::array::from_fn(|_| Vec::new());
    let stationary: Vec<_> = pairs
        .iter()
        .map(|&(at, tracker, controller)| {
            let residual = controller.position - tracker.position - tracker.rotation.rotate(grip);
            (
                at,
                (still_times.contains(&at) && finite(residual)).then_some(residual),
            )
        })
        .collect();
    for (at, tracker_pose, controller_pose) in pairs {
        let tracker_at = tracker_time(at, transform.position_offset_ms)?;
        let Some((raw_speed, angular_speed)) = rates(&tracker, tracker_at) else {
            continue;
        };
        let speed = raw_speed * transform.calibration.scale;
        let residual =
            (controller_pose.position - tracker_pose.position - tracker_pose.rotation.rotate(grip))
                .norm();
        if !residual.is_finite() || !speed.is_finite() || !angular_speed.is_finite() {
            continue;
        }
        speed_bins[bin(speed, &[0.1, 0.3, 0.6, 1.0])].push(residual);
        angular_bins[bin(angular_speed.to_degrees(), &[30.0, 90.0, 180.0, 360.0])].push(residual);
        if speed < 0.1 && angular_speed < 30.0_f64.to_radians() {
            let index = bin(
                angle(initial_rotation, tracker_pose.rotation).to_degrees(),
                &[30.0, 60.0, 90.0],
            );
            slow_bins[index].push((
                residual,
                angle(
                    controller_pose.rotation,
                    tracker_pose.rotation * orientation,
                ),
            ));
        }
    }
    let slow_angle_bins = slow_bins.map(|values| AngleResidualBin {
        sample_count: values.len(),
        median_m: (values.len() >= 5).then(|| median(values.iter().map(|value| value.0).collect())),
        orientation_median_rad: (values.len() >= 5)
            .then(|| median(values.iter().map(|value| value.1).collect())),
    });
    Some(ResidualDiagnostics {
        speed_bins: speed_bins.map(residual_bin),
        angular_speed_bins: angular_bins.map(residual_bin),
        slow_angle_bins,
        stationary_jitter_rms_m: stationary_jitter(&stationary),
    })
}

fn prediction_bin(values: Vec<(f64, f64)>) -> PredictionBin {
    if values.len() < 5 {
        return PredictionBin {
            sample_count: values.len(),
            ..PredictionBin::default()
        };
    }
    let error = median(values.iter().map(|value| value.0).collect());
    let baseline = median(values.iter().map(|value| value.1).collect());
    PredictionBin {
        sample_count: values.len(),
        median_error: Some(error),
        baseline_ratio: (baseline > 1e-12).then_some(error / baseline),
    }
}

fn residual_bin(values: Vec<f64>) -> ResidualBin {
    ResidualBin {
        sample_count: values.len(),
        median_m: (values.len() >= 5).then(|| median(values)),
    }
}

fn stationary_jitter(samples: &[(Duration, Option<Vec3>)]) -> Option<f64> {
    let mut squared_deviations = Vec::new();
    let mut first = 0;
    while first < samples.len() {
        if samples[first].1.is_none() {
            first += 1;
            continue;
        }
        let mut end = first + 1;
        while end < samples.len()
            && samples[end].1.is_some()
            && samples[end].0 - samples[end - 1].0 <= MAX_GAP
        {
            end += 1;
        }
        let run = &samples[first..end];
        // Center the mean inside this one stationary run. A change in the
        // remaining calibration offset must not change the measured noise.
        if run[run.len() - 1].0 - run[0].0 >= Duration::from_millis(300) {
            for &(at, value) in run {
                let Some(value) = value else { continue };
                let lower = at.saturating_sub(Duration::from_millis(250));
                let upper = at.saturating_add(Duration::from_millis(250));
                let begin = run.partition_point(|(at, _)| *at < lower);
                let end = run.partition_point(|(at, _)| *at <= upper);
                let neighbours = &run[begin..end];
                let mean = neighbours
                    .iter()
                    .filter_map(|(_, value)| *value)
                    .fold(Vec3::ZERO, |sum, value| sum + value)
                    * (neighbours.len() as f64).recip();
                squared_deviations.push(squared(value - mean));
            }
        }
        first = end;
    }
    (!squared_deviations.is_empty())
        .then(|| (squared_deviations.iter().sum::<f64>() / squared_deviations.len() as f64).sqrt())
}

fn rates(samples: &[TimedSample], at: Duration) -> Option<(f64, f64)> {
    let earlier = pose_at(samples, at.checked_sub(RATE_HALF_WINDOW)?, MAX_GAP)?;
    let later = pose_at(samples, at.checked_add(RATE_HALF_WINDOW)?, MAX_GAP)?;
    Some((
        (later.position - earlier.position).norm() / 0.1,
        angle(earlier.rotation, later.rotation) / 0.1,
    ))
}

fn stationary_times(samples: &[TimedSample], times: &[Duration]) -> BTreeSet<Duration> {
    let samples: Vec<_> = times
        .iter()
        .filter_map(|&at| {
            Some(TimedSample {
                at,
                pose: pose_at(samples, at, MAX_GAP)?,
            })
        })
        .collect();
    let mut stationary = BTreeSet::new();
    let mut moving_since = None;
    let mut peak_speed = 0.0_f64;
    let mut stopping_until = Duration::ZERO;
    let mut previous = None;
    for sample in &samples {
        let at = sample.at;
        if previous.is_some_and(|previous| at - previous > MAX_GAP) {
            moving_since = None;
            stopping_until = Duration::ZERO;
        }
        previous = Some(at);
        let Some((speed, angular)) = rates(&samples, at) else {
            moving_since = None;
            continue;
        };
        // Keep the overlap classification's stop precedence: the first half
        // second after a qualifying movement is stopping, not stationary.
        let translating = speed >= 0.10 && speed >= angular * 0.15;
        if translating {
            if moving_since.is_none() {
                moving_since = Some(at);
                peak_speed = 0.0;
            }
            peak_speed = peak_speed.max(speed);
        } else if let Some(start) = moving_since.take()
            && at - start >= Duration::from_millis(300)
            && peak_speed >= 0.3
            && speed < 0.10
        {
            stopping_until = at.saturating_add(Duration::from_millis(500));
        }
        if at >= stopping_until && speed < 0.03 && angular < 10.0_f64.to_radians() {
            stationary.insert(at);
        }
    }
    stationary
}

fn sample_span(samples: &[TimedSample], at: Duration) -> f64 {
    let index = samples.partition_point(|sample| sample.at < at);
    let Some(previous) = index.checked_sub(1).and_then(|index| samples.get(index)) else {
        return 0.0;
    };
    let Some(current) = samples.get(index) else {
        return 0.0;
    };
    (current.at - previous.at).min(MAX_GAP).as_secs_f64()
}

fn ordered(samples: &[TimedSample]) -> Vec<TimedSample> {
    let mut valid = BTreeMap::new();
    for sample in samples {
        if !finite(sample.pose.position) {
            continue;
        }
        if let Some(rotation) = sample.pose.rotation.normalized() {
            valid.insert(
                sample.at,
                TimedSample {
                    at: sample.at,
                    pose: Pose {
                        position: sample.pose.position,
                        rotation,
                    },
                },
            );
        }
    }
    valid.into_values().collect()
}

fn ordered_times(times: &[Duration]) -> Vec<Duration> {
    let mut times = times.to_vec();
    times.sort_unstable();
    times.dedup();
    times
}

fn mapped(transform: OverlapTransform, pose: Pose) -> Pose {
    transform.calibration.apply(Pose {
        position: transform.axis_map.apply_position(pose.position),
        rotation: transform.axis_map.apply_rotation(pose.rotation),
    })
}

fn valid_transform(transform: OverlapTransform) -> bool {
    transform.calibration.scale.is_finite()
        && transform.calibration.scale > 0.0
        && transform.calibration.yaw_rad.is_finite()
        && finite(transform.calibration.translation)
}

fn mean_rotation(rotations: impl Iterator<Item = Quat>) -> Quat {
    let mut reference = None;
    let mut sum = [0.0; 4];
    for rotation in rotations {
        let first = *reference.get_or_insert(rotation);
        let dot = first.w * rotation.w
            + first.x * rotation.x
            + first.y * rotation.y
            + first.z * rotation.z;
        let sign = if dot < 0.0 { -1.0 } else { 1.0 };
        for (sum, value) in sum
            .iter_mut()
            .zip([rotation.w, rotation.x, rotation.y, rotation.z])
        {
            *sum += sign * value;
        }
    }
    Quat::new(sum[0], sum[1], sum[2], sum[3])
        .normalized()
        .unwrap_or(Quat::IDENTITY)
}

fn angle(first: Quat, second: Quat) -> f64 {
    let relative = first.conjugate() * second;
    2.0 * relative
        .x
        .hypot(relative.y)
        .hypot(relative.z)
        .atan2(relative.w.abs())
}

fn finite(vector: Vec3) -> bool {
    [vector.x, vector.y, vector.z]
        .into_iter()
        .all(f64::is_finite)
}
fn squared(vector: Vec3) -> f64 {
    vector.dot(vector)
}
fn bin(value: f64, edges: &[f64]) -> usize {
    edges.partition_point(|edge| value >= *edge)
}
fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    if values.len().is_multiple_of(2) {
        (values[middle - 1] + values[middle]) * 0.5
    } else {
        values[middle]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_cost_arrays_choose_the_center_above_and_below_the_old_zero_boundary() {
        for kind in [
            SearchKind::Grip,
            SearchKind::Translation,
            SearchKind::Rotation,
        ] {
            for count in [30, 150, 1800] {
                let floor = kind.information_floor(count);
                for per_sample_minimum in [0.0, 1e-20, 3e-18, 1e-16] {
                    let costs: Vec<_> = (0..41)
                        .map(|index| {
                            // The exact minimum is away from the center; all
                            // differences are at most 1e-20 per observation.
                            count as f64
                                * (per_sample_minimum + (index * 7 % 17) as f64 / 16.0 * 1e-20)
                        })
                        .collect();
                    assert_eq!(choose_cost_candidate(&costs, 20, floor), Some(20));
                }
            }
        }
    }

    #[test]
    fn resolved_quadratic_cost_arrays_keep_the_three_ms_minimum() {
        for kind in [
            SearchKind::Grip,
            SearchKind::Translation,
            SearchKind::Rotation,
        ] {
            for count in [30, 150, 1800] {
                let floor = kind.information_floor(count);
                for per_sample_minimum in [0.0, 1e-20, 3e-18, 1e-16] {
                    let costs: Vec<_> = (0_i32..41)
                        .map(|index| {
                            count as f64 * per_sample_minimum
                                + floor * 0.05 * f64::from(index - 23).powi(2)
                        })
                        .collect();
                    assert_eq!(choose_cost_candidate(&costs, 20, floor), Some(23));
                }
            }
        }
    }

    fn translation_search(target: impl Fn(i32, usize) -> f64) -> Search {
        Search {
            center_ms: 0,
            half_width_ms: 40,
            kind: SearchKind::Translation,
            candidates: (-40..=40)
                .map(|offset| {
                    (0..360)
                        .map(|index| SearchRow {
                            target: Vec3::new(target(offset, index), 0.0, 0.0),
                            rotation: Quat::IDENTITY,
                            relative: Quat::IDENTITY,
                            motion_s: 0.0,
                        })
                        .collect()
                })
                .collect(),
        }
    }

    #[test]
    fn identical_costs_choose_nearest_center_then_smaller_offset() {
        let search = translation_search(|offset, index| {
            let sign = if index.is_multiple_of(2) { 1.0 } else { -1.0 };
            f64::from(offset.abs() - 8) * 0.001 * sign
        });
        let estimate = search.evaluate().estimate.unwrap();
        assert_eq!(estimate.offset_ms, -8);
        assert_eq!(estimate.standard_error_ms, 0.0);
    }

    #[test]
    fn six_contiguous_blocks_reject_an_offset_that_varies_between_blocks() {
        let search = translation_search(|offset, index| {
            let true_offset = if index < 180 { -8 } else { 8 };
            let sign = if index.is_multiple_of(2) { 1.0 } else { -1.0 };
            f64::from(offset - true_offset) * 0.001 * sign
        });
        let result = search.evaluate();
        assert_eq!(result.reason, Some(TimeSearchReason::Unstable));
        assert!(result.estimate.is_none());
        assert!(result.eta.unwrap() >= 0.25);
    }

    #[test]
    fn curvature_below_the_position_information_floor_is_not_motion() {
        let result = translation_search(|offset, index| {
            let sign = if index.is_multiple_of(2) { 1.0 } else { -1.0 };
            f64::from(offset) * 0.000001 * sign
        })
        .evaluate();
        assert_eq!(result.reason, Some(TimeSearchReason::NoMotion));
        assert!(result.estimate.is_none());
    }

    #[test]
    fn an_edge_five_ms_inside_is_allowed_but_four_ms_is_not() {
        for offset in [35, 36] {
            let result = translation_search(|candidate, index| {
                let sign = if index.is_multiple_of(2) { 1.0 } else { -1.0 };
                f64::from(candidate - offset) * 0.001 * sign
            })
            .evaluate();
            if offset == 35 {
                assert_eq!(result.estimate.unwrap().offset_ms, 35);
            } else {
                assert_eq!(result.reason, Some(TimeSearchReason::Edge));
            }
        }
    }

    #[test]
    fn stopping_samples_do_not_supply_stationary_evidence() {
        let samples: Vec<_> = (0..=90)
            .map(|index| {
                let t = f64::from(index) / 30.0;
                TimedSample {
                    at: Duration::from_secs_f64(t + 1.0),
                    pose: Pose {
                        position: Vec3::new(t.min(1.0) * 0.5, 0.0, 0.0),
                        rotation: Quat::IDENTITY,
                    },
                }
            })
            .collect();
        let times: Vec<_> = samples.iter().map(|sample| sample.at).collect();
        let stationary = stationary_times(&samples, &times);
        assert!(!stationary.contains(&Duration::from_millis(2_300)));
        assert!(stationary.contains(&Duration::from_millis(2_700)));
    }

    #[test]
    fn a_motion_sample_separates_stationary_vector_means_even_at_dense_sample_rates() {
        let region = |origin: u64, offset: f64| {
            (0..=16).map(move |index| {
                let noise = if index % 2 == 0 { 0.0005 } else { -0.0005 };
                (
                    Duration::from_millis(origin + index * 20),
                    Some(Vec3::new(noise, 0.0, offset)),
                )
            })
        };
        let mut baseline: Vec<_> = region(0, 0.0).collect();
        baseline.push((Duration::from_millis(340), None));
        baseline.extend(region(360, 0.0));
        let mut shifted: Vec<_> = region(0, 0.0).collect();
        shifted.push((Duration::from_millis(340), None));
        shifted.extend(region(360, 0.1));
        // The stationary observations around the motion sample are only
        // 40 ms apart. A gap threshold alone must not join their means.
        assert!(
            (stationary_jitter(&baseline).unwrap() - stationary_jitter(&shifted).unwrap()).abs()
                < 1e-12
        );
    }

    #[test]
    fn the_stationary_run_duration_limit_includes_three_tenths_exactly() {
        let samples: Vec<_> = (0..=6)
            .map(|index| {
                (
                    Duration::from_millis(index * 50),
                    Some(Vec3::new(index as f64 * 0.0001, 0.0, 0.0)),
                )
            })
            .collect();
        assert!(stationary_jitter(&samples).is_some());
        assert!(stationary_jitter(&samples[..6]).is_none());
    }
}
