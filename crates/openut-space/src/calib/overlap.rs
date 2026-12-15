//! Offline overlap measurements; these values never change the applied calibration.

use std::time::Duration;

use crate::linalg::NormalEquations;
use crate::{AxisMap, Calibration, Pose, Quat, Vec3};

use super::TimedSample;
use super::collect::{pose_at, tracker_time};

mod fixed;
mod reference;
pub use fixed::{
    OverlapBatch, OverlapInterval, OverlapStatistics, evaluate_overlap_batch_on_interval,
    evaluate_overlap_on_times, select_overlap_interval,
};
pub use reference::{AfterReferenceError, AfterReferenceScale, fit_after_reference};

const GAP: Duration = Duration::from_millis(50);
const INITIAL: Duration = Duration::from_secs(3);
const MIN_INTERVAL: Duration = Duration::from_secs(1);
const SEPARATED: Duration = Duration::from_millis(500);
const STOP_WINDOW: Duration = Duration::from_millis(500);
const STOP_SETTLE: Duration = Duration::from_millis(200);

/// A complete raw-tracker to SteamVR transform and its position clock alignment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlapTransform {
    pub axis_map: AxisMap,
    pub calibration: Calibration,
    pub position_offset_ms: i32,
}

impl OverlapTransform {
    fn valid(self) -> bool {
        self.calibration.scale > 0.0
            && [
                self.calibration.yaw_rad,
                self.calibration.scale,
                self.calibration.translation.x,
                self.calibration.translation.y,
                self.calibration.translation.z,
            ]
            .into_iter()
            .all(f64::is_finite)
    }

    fn apply(self, pose: Pose) -> Pose {
        self.calibration.apply(Pose {
            position: self.axis_map.apply_position(pose.position),
            rotation: self.axis_map.apply_rotation(pose.rotation),
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OverlapError {
    NoSamples,
    TooShort,
    InvalidTransform,
    UnobservableTranslation,
    InsufficientStopIntervals,
    StopSpanTooSmall,
    StopOrientationsTooDifferent,
    Unsolved,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OverlapMotion {
    Stationary,
    Rotation,
    Translation,
    Stopping,
    Other,
}

impl OverlapMotion {
    pub const ALL: [Self; 5] = [
        Self::Stationary,
        Self::Rotation,
        Self::Translation,
        Self::Stopping,
        Self::Other,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlapMotionSummary {
    pub kind: OverlapMotion,
    pub count: usize,
    pub duration: Duration,
    pub median_m: Option<f64>,
    pub p95_m: Option<f64>,
    pub max_m: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlapStopSummary {
    pub count: usize,
    pub median_max_m: Option<f64>,
    pub max_m: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlapTranslation {
    /// Add this SteamVR-space vector to the evaluated translation, t.
    pub correction_m: Vec3,
    pub standard_error_m: Vec3,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlapScale {
    /// Multiply the evaluated scale by 1 + rho.
    pub rho: f64,
    pub scale: f64,
    pub uncertainty: f64,
    pub interval_count: usize,
    pub span_m: f64,
    pub orientation_span_rad: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OverlapEvaluation {
    pub duration: Duration,
    pub grip_m: Vec3,
    pub motions: [OverlapMotionSummary; 5],
    pub stops: OverlapStopSummary,
    pub translation_correction: Result<OverlapTranslation, OverlapError>,
    pub static_scale: Result<OverlapScale, OverlapError>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransformDifference {
    /// Signed second minus first values; yaw uses the shortest signed angle.
    pub yaw_rad: f64,
    pub translation_m: Vec3,
    pub scale: f64,
    pub hand_distance_m: f64,
    pub below_distance_m: f64,
}

/// Mean raw map position at the counted controller times, using the same alignment.
pub fn mean_tracker_position(
    tracker: &[TimedSample],
    controller_times: &[Duration],
    position_offset_ms: i32,
) -> Option<Vec3> {
    let tracker = ordered_valid(tracker);
    let mut sum = Vec3::ZERO;
    let mut count = 0;
    for &at in controller_times {
        if let Some(pose) =
            tracker_time(at, position_offset_ms).and_then(|at| pose_at(&tracker, at, GAP))
        {
            sum = sum + pose.position;
            count += 1;
        }
    }
    let mean = sum * (count as f64).recip();
    (count != 0 && finite(mean)).then_some(mean)
}

/// Compares both transforms at one raw map-space point and one metre along map -y.
pub fn compare_transforms(
    first: OverlapTransform,
    second: OverlapTransform,
    hand_map: Vec3,
) -> Option<TransformDifference> {
    if !first.valid() || !second.valid() || !finite(hand_map) {
        return None;
    }
    let map = |transform: OverlapTransform, point| {
        transform
            .apply(Pose {
                position: point,
                rotation: Quat::IDENTITY,
            })
            .position
    };
    let distance = |point| (map(second, point) - map(first, point)).norm();
    let result = TransformDifference {
        yaw_rad: (second.calibration.yaw_rad - first.calibration.yaw_rad + std::f64::consts::PI)
            .rem_euclid(std::f64::consts::TAU)
            - std::f64::consts::PI,
        translation_m: second.calibration.translation - first.calibration.translation,
        scale: second.calibration.scale - first.calibration.scale,
        hand_distance_m: distance(hand_map),
        below_distance_m: distance(hand_map - Vec3::new(0.0, 1.0, 0.0)),
    };
    [
        result.yaw_rad,
        result.scale,
        result.hand_distance_m,
        result.below_distance_m,
    ]
    .into_iter()
    .all(f64::is_finite)
    .then_some(result)
}

/// Fits a separate grip for this transform, then measures the overlapping interval.
pub fn evaluate_overlap(
    tracker: &[TimedSample],
    controller: &[TimedSample],
    transform: OverlapTransform,
) -> Result<OverlapEvaluation, OverlapError> {
    evaluate_overlap_with_grip(tracker, controller, transform, None)
}

/// A supplied grip is useful for an incomplete attempt evaluated by another record.
/// Its coordinates are the mapped tracker-body basis, after scaling the lever length.
pub fn evaluate_overlap_with_grip(
    tracker: &[TimedSample],
    controller: &[TimedSample],
    transform: OverlapTransform,
    grip_m: Option<Vec3>,
) -> Result<OverlapEvaluation, OverlapError> {
    if !transform.valid() || grip_m.is_some_and(|grip| !finite(grip)) {
        return Err(OverlapError::InvalidTransform);
    }
    let tracker = ordered_valid(tracker);
    let controller = ordered_valid(controller);
    let mut pairs: Vec<_> = controller
        .iter()
        .filter_map(|sample| {
            let at = tracker_time(sample.at, transform.position_offset_ms)?;
            let tracker = transform.apply(pose_at(&tracker, at, GAP)?);
            (finite(tracker.position) && finite(sample.pose.position)).then_some(Pair {
                at: sample.at,
                tracker,
                controller: sample.pose.position,
            })
        })
        .collect();
    let (first, interval_end) = select_interval(&mut pairs, grip_m)?;
    let grip_m = grip_m.unwrap_or_else(|| fit_grip(&pairs));
    let rates = rates(&pairs);
    let (kinds, stop_ranges) = classify(&pairs, &rates);
    let errors: Vec<_> = pairs.iter().map(|pair| discrepancy(pair, grip_m)).collect();
    if !finite(grip_m) || errors.iter().any(|value| !value.is_finite()) {
        return Err(OverlapError::Unsolved);
    }
    let motions = OverlapMotion::ALL.map(|kind| {
        let mut values = Vec::new();
        let mut duration = Duration::ZERO;
        for (index, pair) in pairs.iter().enumerate() {
            if kinds[index] == kind {
                values.push(errors[index]);
                let end = pairs.get(index + 1).map_or(interval_end, |next| next.at);
                duration += (end - pair.at).min(GAP);
            }
        }
        let count = values.len();
        let [median_m, p95_m, max_m] = statistics(values);
        OverlapMotionSummary {
            kind,
            count,
            duration,
            median_m,
            p95_m,
            max_m,
        }
    });
    let maxima: Vec<_> = stop_ranges
        .iter()
        .filter_map(|&(start, end)| {
            pairs
                .iter()
                .zip(&errors)
                .filter(|(pair, _)| pair.at >= start && pair.at < end)
                .map(|(_, &error)| error)
                .max_by(f64::total_cmp)
        })
        .collect();
    let count = maxima.len();
    let [median_max_m, _, max_m] = statistics(maxima);
    Ok(OverlapEvaluation {
        duration: interval_end - first,
        grip_m,
        motions,
        stops: OverlapStopSummary {
            count,
            median_max_m,
            max_m,
        },
        translation_correction: translation_correction(&pairs, &kinds),
        static_scale: static_scale(&pairs, &rates, grip_m, transform.calibration.scale),
    })
}

#[derive(Clone, Copy)]
struct Pair {
    at: Duration,
    tracker: Pose,
    controller: Vec3,
}

/// Selects the held interval once; callers can then reuse its exact timestamps.
fn select_interval(
    pairs: &mut Vec<Pair>,
    grip_m: Option<Vec3>,
) -> Result<(Duration, Duration), OverlapError> {
    let first = pairs.first().ok_or(OverlapError::NoSamples)?.at;
    let last = pairs.last().ok_or(OverlapError::NoSamples)?.at;
    if last - first < MIN_INTERVAL {
        return Err(OverlapError::TooShort);
    }
    let initial_end = first.saturating_add(INITIAL);
    let initial_count = pairs.partition_point(|pair| pair.at <= initial_end);
    let initial_grip = grip_m.unwrap_or_else(|| fit_grip(&pairs[..initial_count]));
    let mut separated_since = None;
    let mut interval_end = last;
    for (index, pair) in pairs.iter().enumerate() {
        if index != 0 && pair.at - pairs[index - 1].at > GAP {
            separated_since = None;
        }
        if discrepancy(pair, initial_grip) > 0.060 {
            let start = *separated_since.get_or_insert(pair.at);
            if pair.at - start >= SEPARATED {
                interval_end = start;
                break;
            }
        } else {
            separated_since = None;
        }
    }
    pairs.truncate(pairs.partition_point(|pair| {
        pair.at < interval_end || (interval_end == last && pair.at == last)
    }));
    if interval_end - first < MIN_INTERVAL || pairs.len() < 2 {
        return Err(OverlapError::TooShort);
    }
    Ok((first, interval_end))
}

#[derive(Clone, Copy)]
struct Rates {
    tracker_speed: f64,
    controller_speed: f64,
    angular_speed: f64,
}

fn finite(value: Vec3) -> bool {
    [value.x, value.y, value.z].into_iter().all(f64::is_finite)
}

fn ordered_valid(samples: &[TimedSample]) -> Vec<TimedSample> {
    let mut result: Vec<_> = samples
        .iter()
        .filter_map(|sample| {
            finite(sample.pose.position).then_some(TimedSample {
                at: sample.at,
                pose: Pose {
                    position: sample.pose.position,
                    rotation: sample.pose.rotation.normalized()?,
                },
            })
        })
        .collect();
    result.sort_by_key(|sample| sample.at);
    // Match Collector: the last valid observation replaces the same timestamp.
    result.dedup_by(|later, earlier| {
        if later.at != earlier.at {
            return false;
        }
        *earlier = *later;
        true
    });
    result
}

fn fit_grip(pairs: &[Pair]) -> Vec3 {
    pairs.iter().fold(Vec3::ZERO, |sum, pair| {
        sum + pair
            .tracker
            .rotation
            .conjugate()
            .rotate(pair.controller - pair.tracker.position)
    }) * (pairs.len() as f64).recip()
}

fn discrepancy(pair: &Pair, grip: Vec3) -> f64 {
    (pair.controller - pair.tracker.position - pair.tracker.rotation.rotate(grip)).norm()
}

fn angle(first: Quat, second: Quat) -> f64 {
    let delta = second * first.conjugate();
    2.0 * Vec3::new(delta.x, delta.y, delta.z)
        .norm()
        .atan2(delta.w.abs())
}

fn rates(pairs: &[Pair]) -> Vec<Option<Rates>> {
    let tracker: Vec<_> = pairs
        .iter()
        .map(|pair| TimedSample {
            at: pair.at,
            pose: pair.tracker,
        })
        .collect();
    let controller: Vec<_> = pairs
        .iter()
        .map(|pair| TimedSample {
            at: pair.at,
            pose: Pose {
                position: pair.controller,
                rotation: Quat::IDENTITY,
            },
        })
        .collect();
    pairs
        .iter()
        .map(|pair| {
            // The measurement uses a symmetric 100 ms span. Missing either
            // endpoint leaves this sample unclassified instead of using a
            // shorter one-sided derivative near the recording boundaries.
            let before = pair.at.checked_sub(GAP)?;
            let after = pair.at.checked_add(GAP)?;
            let seconds = (after - before).as_secs_f64();
            if seconds <= 0.0 {
                return None;
            }
            let t0 = pose_at(&tracker, before, GAP)?;
            let t1 = pose_at(&tracker, after, GAP)?;
            let c0 = pose_at(&controller, before, GAP)?;
            let c1 = pose_at(&controller, after, GAP)?;
            Some(Rates {
                tracker_speed: (t1.position - t0.position).norm() / seconds,
                controller_speed: (c1.position - c0.position).norm() / seconds,
                angular_speed: angle(t0.rotation, t1.rotation) / seconds,
            })
        })
        .collect()
}

fn classify(
    pairs: &[Pair],
    rates: &[Option<Rates>],
) -> (Vec<OverlapMotion>, Vec<(Duration, Duration)>) {
    let mut kinds = Vec::with_capacity(pairs.len());
    let mut stops = Vec::new();
    let mut moving_since = None;
    let mut peak_speed: f64 = 0.0;
    let mut stopping_until = Duration::ZERO;
    for (index, (pair, rate)) in pairs.iter().zip(rates).enumerate() {
        if index != 0 && pair.at - pairs[index - 1].at > GAP {
            moving_since = None;
            stopping_until = Duration::ZERO;
        }
        let Some(rate) = rate else {
            moving_since = None;
            kinds.push(OverlapMotion::Other);
            continue;
        };
        let base = if rate.tracker_speed < 0.03 && rate.angular_speed.to_degrees() < 10.0 {
            OverlapMotion::Stationary
        } else if rate.angular_speed.to_degrees() >= 30.0
            && rate.tracker_speed < rate.angular_speed * 0.15
        {
            OverlapMotion::Rotation
        } else if rate.tracker_speed >= 0.10 && rate.tracker_speed >= rate.angular_speed * 0.15 {
            OverlapMotion::Translation
        } else {
            OverlapMotion::Other
        };
        if base == OverlapMotion::Translation {
            if moving_since.is_none() {
                moving_since = Some(pair.at);
                peak_speed = 0.0;
            }
            peak_speed = peak_speed.max(rate.tracker_speed);
        } else if let Some(start) = moving_since.take()
            && pair.at - start >= Duration::from_millis(300)
            && peak_speed >= 0.3
            && rate.tracker_speed < 0.10
        {
            stopping_until = pair.at.saturating_add(STOP_WINDOW);
            stops.push((pair.at, stopping_until));
        }
        kinds.push(if pair.at < stopping_until {
            OverlapMotion::Stopping
        } else {
            base
        });
    }
    (kinds, stops)
}

fn statistics(mut values: Vec<f64>) -> [Option<f64>; 3] {
    if values.is_empty() {
        return [None; 3];
    }
    values.sort_by(f64::total_cmp);
    let percentile = |fraction: f64| {
        let index = fraction * (values.len() - 1) as f64;
        let lower = index.floor() as usize;
        let upper = index.ceil() as usize;
        values[lower] + (values[upper] - values[lower]) * index.fract()
    };
    [
        Some(percentile(0.5)),
        Some(percentile(0.95)),
        values.last().copied(),
    ]
}

fn translation_correction(
    pairs: &[Pair],
    kinds: &[OverlapMotion],
) -> Result<OverlapTranslation, OverlapError> {
    let samples: Vec<_> = pairs
        .iter()
        .zip(kinds)
        .filter(|(_, kind)| matches!(kind, OverlapMotion::Stationary | OverlapMotion::Rotation))
        .map(|(pair, _)| pair)
        .collect();
    if samples.len() < 3 {
        return Err(OverlapError::UnobservableTranslation);
    }
    let mut equations = NormalEquations::<6>::new();
    for pair in &samples {
        let residual = pair.controller - pair.tracker.position;
        for (axis, (row, target)) in pair
            .tracker
            .rotation
            .to_matrix()
            .rows
            .into_iter()
            .zip([residual.x, residual.y, residual.z])
            .enumerate()
        {
            let mut coefficients = [row[0], row[1], row[2], 0.0, 0.0, 0.0];
            coefficients[axis + 3] = 1.0;
            equations.add_row(coefficients, target);
        }
    }
    let solution = equations
        .solve(1e-9)
        .ok_or(OverlapError::UnobservableTranslation)?;
    let lever = Vec3::new(solution[0], solution[1], solution[2]);
    let correction_m = Vec3::new(solution[3], solution[4], solution[5]);
    let variance = samples
        .iter()
        .map(|pair| {
            let residual = pair.controller
                - pair.tracker.position
                - pair.tracker.rotation.rotate(lever)
                - correction_m;
            residual.dot(residual)
        })
        .sum::<f64>()
        / samples.len() as f64;
    let mut errors = [0.0; 3];
    for (axis, error) in errors.iter_mut().enumerate() {
        let mut unit = [0.0; 6];
        unit[axis + 3] = 1.0;
        let inverse = equations
            .solve_with_rhs(unit, 1e-9)
            .ok_or(OverlapError::UnobservableTranslation)?;
        *error = (inverse[axis + 3].max(0.0) * variance).sqrt();
    }
    if !errors
        .into_iter()
        .all(|error| error.is_finite() && error <= 0.003)
    {
        return Err(OverlapError::UnobservableTranslation);
    }
    Ok(OverlapTranslation {
        correction_m,
        standard_error_m: Vec3::new(errors[0], errors[1], errors[2]),
    })
}

#[derive(Clone, Copy)]
struct StopPoint {
    tracker: Vec3,
    target: Vec3,
    rotation: Quat,
}

fn static_scale(
    pairs: &[Pair],
    rates: &[Option<Rates>],
    grip: Vec3,
    scale: f64,
) -> Result<OverlapScale, OverlapError> {
    let mut points = Vec::new();
    let mut start = 0;
    while start < pairs.len() {
        let stationary = |index: usize| {
            rates[index].is_some_and(|rate| {
                rate.tracker_speed < 0.03
                    && rate.controller_speed < 0.03
                    && rate.angular_speed.to_degrees() < 10.0
            })
        };
        if !stationary(start) {
            start += 1;
            continue;
        }
        let mut end = start + 1;
        while end < pairs.len() && stationary(end) && pairs[end].at - pairs[end - 1].at <= GAP {
            end += 1;
        }
        if pairs[end - 1].at - pairs[start].at >= STOP_WINDOW {
            let settled = pairs[start].at.saturating_add(STOP_SETTLE);
            let kept = &pairs[pairs.partition_point(|pair| pair.at < settled).min(end)..end];
            if !kept.is_empty() {
                let mut tracker = Vec3::ZERO;
                let mut target = Vec3::ZERO;
                let first = kept[0].tracker.rotation;
                let mut q = [0.0; 4];
                for pair in kept {
                    tracker = tracker + pair.tracker.position;
                    target = target + pair.controller - pair.tracker.rotation.rotate(grip);
                    let rotation = pair.tracker.rotation;
                    let sign = if first.w * rotation.w
                        + first.x * rotation.x
                        + first.y * rotation.y
                        + first.z * rotation.z
                        < 0.0
                    {
                        -1.0
                    } else {
                        1.0
                    };
                    for (sum, value) in q
                        .iter_mut()
                        .zip([rotation.w, rotation.x, rotation.y, rotation.z])
                    {
                        *sum += sign * value;
                    }
                }
                if let Some(rotation) = Quat::new(q[0], q[1], q[2], q[3]).normalized() {
                    let weight = (kept.len() as f64).recip();
                    points.push(StopPoint {
                        tracker: tracker * weight,
                        target: target * weight,
                        rotation,
                    });
                }
            }
        }
        start = end;
    }
    let count = points.len();
    if count < 4 {
        return Err(OverlapError::InsufficientStopIntervals);
    }
    let mut span_m: f64 = 0.0;
    let mut orientation_span_rad: f64 = 0.0;
    for (index, point) in points.iter().enumerate() {
        for other in &points[..index] {
            span_m = span_m.max((point.tracker - other.tracker).norm());
            orientation_span_rad = orientation_span_rad.max(angle(point.rotation, other.rotation));
        }
    }
    if span_m < 0.3 {
        return Err(OverlapError::StopSpanTooSmall);
    }
    if orientation_span_rad > 10.0_f64.to_radians() {
        return Err(OverlapError::StopOrientationsTooDifferent);
    }
    let rho = stop_rho(&points).ok_or(OverlapError::Unsolved)?;
    let mut omitted = Vec::with_capacity(count);
    for exclude in 0..count {
        let subset: Vec<_> = points
            .iter()
            .enumerate()
            .filter_map(|(index, point)| (index != exclude).then_some(*point))
            .collect();
        omitted.push(stop_rho(&subset).ok_or(OverlapError::Unsolved)?);
    }
    let mean = omitted.iter().sum::<f64>() / count as f64;
    let jackknife = (((count - 1) as f64 / count as f64)
        * omitted
            .iter()
            .map(|value| (value - mean).powi(2))
            .sum::<f64>())
    .sqrt();
    let grip_uncertainty = 0.02 * orientation_span_rad / span_m;
    let result = OverlapScale {
        rho,
        scale: scale * (1.0 + rho),
        uncertainty: jackknife.hypot(grip_uncertainty),
        interval_count: count,
        span_m,
        orientation_span_rad,
    };
    if ![
        result.rho,
        result.scale,
        result.uncertainty,
        result.span_m,
        result.orientation_span_rad,
    ]
    .into_iter()
    .all(f64::is_finite)
    {
        return Err(OverlapError::Unsolved);
    }
    Ok(result)
}

fn stop_rho(points: &[StopPoint]) -> Option<f64> {
    let weight = (points.len() as f64).recip();
    let mean_tracker = points
        .iter()
        .fold(Vec3::ZERO, |sum, point| sum + point.tracker)
        * weight;
    let mean_target = points
        .iter()
        .fold(Vec3::ZERO, |sum, point| sum + point.target)
        * weight;
    let mut covariance = 0.0;
    let mut variance = 0.0;
    for point in points {
        let source = point.tracker - mean_tracker;
        covariance += source.dot(point.target - mean_target);
        variance += source.dot(source);
    }
    let rho = covariance / variance - 1.0;
    (variance > 1e-12 && rho.is_finite()).then_some(rho)
}

#[cfg(test)]
mod tests;
