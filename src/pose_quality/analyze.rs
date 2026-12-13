//! Pure diagnostics of received poses. No identifiers or coordinates enter the result.

use std::collections::BTreeMap;

use openut_space::{Quat, Vec3};
use serde::Serialize;

pub const STATIC_HALF_US: u64 = 25_000;
pub const DERIVATIVE_HALF_US: u64 = 24_000;
pub const STATIC_MIN_US: u64 = 1_000_000;
pub const MEAN_HALF_US: u64 = 250_000;
pub const GAP_US: u64 = 20_000;
pub const STATIC_SPEED_MPS: f64 = 0.03;
pub const MOVING_SPEED_MPS: f64 = 0.3;
pub const POSITION_JUMP_M: f64 = 0.003;
pub const ORIENTATION_JUMP_DEG: f64 = 1.0;
const MIN_BASELINE: f64 = 1e-9;

#[derive(Clone, Copy)]
pub struct Sample {
    pub t_us: u64,
    pub state: i8,
    pub position: Vec3,
    pub rotation: Quat,
    pub velocity: Vec3,
    /// Body-frame radians per second, exactly as received.
    pub angular_velocity: Vec3,
}

#[derive(Clone, Debug, Serialize)]
pub struct PredictionBin {
    pub lower: f64,
    pub upper: Option<f64>,
    pub samples: u64,
    pub error_median: Option<f64>,
    pub baseline_median: Option<f64>,
    pub ratio: Option<f64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Prediction {
    pub delta_ms: u32,
    /// Bounds in m/s, errors in mm.
    pub position: Vec<PredictionBin>,
    /// Bounds in degrees/s, errors in degrees.
    pub orientation: Vec<PredictionBin>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Metrics {
    pub samples: u64,
    pub tracking_s: f64,
    pub stationary_samples: u64,
    pub position_jitter_rms_mm: Option<f64>,
    pub orientation_jitter_rms_deg: Option<f64>,
    pub position_jumps: u64,
    pub position_jumps_per_min: Option<f64>,
    pub position_jump_p95_mm: Option<f64>,
    pub position_jump_max_mm: Option<f64>,
    pub orientation_jumps: u64,
    pub velocity_rms_mps: Option<f64>,
    pub angular_velocity_rms_rps: Option<f64>,
    pub receive_interval_median_ms: Option<f64>,
    pub receive_interval_p95_ms: Option<f64>,
    pub receive_gaps: u64,
    pub predictions: Vec<Prediction>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Window {
    pub index: u64,
    pub start_s: f64,
    pub end_s: f64,
    pub metrics: Metrics,
}

#[derive(Clone, Debug, Serialize)]
pub struct TrackerAnalysis {
    pub overall: Metrics,
    pub windows: Vec<Window>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnalyzeError {
    InvalidWindow,
}

pub fn analyze(samples: &[Sample], window_min: u32) -> Result<TrackerAnalysis, AnalyzeError> {
    if !(1..=60).contains(&window_min) {
        return Err(AnalyzeError::InvalidWindow);
    }
    let width = u64::from(window_min) * 60_000_000;
    let mut windows = BTreeMap::<u64, Vec<Sample>>::new();
    for sample in samples {
        windows
            .entry(sample.t_us / width)
            .or_default()
            .push(*sample);
    }
    Ok(TrackerAnalysis {
        overall: metrics(samples),
        windows: windows
            .into_iter()
            .map(|(index, samples)| Window {
                index,
                start_s: index as f64 * width as f64 / 1e6,
                end_s: (index as f64 + 1.0) * width as f64 / 1e6,
                metrics: metrics(&samples),
            })
            .collect(),
    })
}

#[derive(Clone, Copy)]
struct Frame {
    t: u64,
    p: Vec3,
    q: Quat,
    v: Vec3,
    w: Vec3,
}

fn finite(v: Vec3) -> bool {
    [v.x, v.y, v.z].into_iter().all(f64::is_finite)
}

fn frame(sample: Sample) -> Option<Frame> {
    if sample.state != 2
        || !finite(sample.position)
        || !finite(sample.velocity)
        || !finite(sample.angular_velocity)
    {
        return None;
    }
    let q = sample.rotation.normalized()?;
    Some(Frame {
        t: sample.t_us,
        p: sample.position,
        q,
        v: sample.velocity,
        w: q.rotate(sample.angular_velocity),
    })
}

fn segments(samples: &[Sample]) -> Vec<Vec<Frame>> {
    let mut result = Vec::new();
    let mut current: Vec<Frame> = Vec::new();
    for sample in samples {
        let next = frame(*sample);
        let repeated = current
            .last()
            .zip(next)
            .is_some_and(|(last, next)| next.t <= last.t);
        if (next.is_none()
            || current
                .last()
                .zip(next)
                .is_some_and(|(last, next)| next.t <= last.t || next.t - last.t > GAP_US))
            && !current.is_empty()
        {
            result.push(std::mem::take(&mut current));
        }
        if let Some(next) = next.filter(|_| !repeated) {
            current.push(next);
        }
    }
    if !current.is_empty() {
        result.push(current);
    }
    result
}

fn at(frames: &[Frame], t: u64) -> Option<Frame> {
    match frames.binary_search_by_key(&t, |frame| frame.t) {
        Ok(index) => Some(frames[index]),
        Err(index) if index > 0 && index < frames.len() => {
            let a = frames[index - 1];
            let b = frames[index];
            let fraction = (t - a.t) as f64 / (b.t - a.t) as f64;
            Some(Frame {
                t,
                p: a.p + (b.p - a.p) * fraction,
                q: a.q.slerp(b.q, fraction)?,
                v: a.v + (b.v - a.v) * fraction,
                w: a.w + (b.w - a.w) * fraction,
            })
        }
        _ => None,
    }
}

fn derivative(frames: &[Frame], t: u64, half_us: u64) -> Option<(Vec3, Vec3)> {
    let a = at(frames, t.checked_sub(half_us)?)?;
    let b = at(frames, t.checked_add(half_us)?)?;
    let seconds = 2.0 * half_us as f64 / 1e6;
    Some((
        (b.p - a.p) * seconds.recip(),
        rotation_vector(b.q * a.q.conjugate()) * seconds.recip(),
    ))
}

fn rotation_vector(q: Quat) -> Vec3 {
    let sign = if q.w < 0.0 { -1.0 } else { 1.0 };
    let imaginary = Vec3::new(q.x, q.y, q.z) * sign;
    let length = imaginary.norm();
    if length <= 1e-15 {
        imaginary * 2.0
    } else {
        imaginary * (2.0 * length.atan2(q.w.abs()) / length)
    }
}

pub fn rotation_step(w: Vec3, seconds: f64) -> Quat {
    let length = w.norm();
    if length <= 1e-15 {
        Quat::IDENTITY
    } else {
        let (s, c) = (length * seconds * 0.5).sin_cos();
        Quat::new(c, w.x * s / length, w.y * s / length, w.z * s / length)
    }
}

fn angle(a: Quat, b: Quat) -> f64 {
    rotation_vector(a * b.conjugate()).norm().to_degrees()
}

fn mean_orientation(frames: &[Frame], reference: Quat) -> Option<Quat> {
    let mut sum = [0.0; 4];
    for frame in frames {
        let q = frame.q;
        let sign = if q.w * reference.w + q.x * reference.x + q.y * reference.y + q.z * reference.z
            < 0.0
        {
            -1.0
        } else {
            1.0
        };
        for (sum, value) in sum.iter_mut().zip([q.w, q.x, q.y, q.z]) {
            *sum += sign * value;
        }
    }
    Quat::new(sum[0], sum[1], sum[2], sum[3]).normalized()
}

fn percentile(values: &[f64], percent: usize) -> Option<f64> {
    let mut sorted: Vec<_> = values.iter().copied().filter(|v| v.is_finite()).collect();
    sorted.sort_by(f64::total_cmp);
    (!sorted.is_empty()).then(|| sorted[(sorted.len() * percent).div_ceil(100).saturating_sub(1)])
}

fn median(values: &[f64]) -> Option<f64> {
    let mut sorted: Vec<_> = values.iter().copied().filter(|v| v.is_finite()).collect();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    if n == 0 {
        None
    } else if n.is_multiple_of(2) {
        Some(sorted[n / 2 - 1] * 0.5 + sorted[n / 2] * 0.5)
    } else {
        Some(sorted[n / 2])
    }
}

fn rms(values: &[f64]) -> Option<f64> {
    let maximum = values
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .fold(0.0_f64, f64::max);
    if values.is_empty() {
        None
    } else if maximum == 0.0 {
        Some(0.0)
    } else {
        let result = maximum
            * (values.iter().map(|v| (v / maximum).powi(2)).sum::<f64>() / values.len() as f64)
                .sqrt();
        result.is_finite().then_some(result)
    }
}

fn jitter(frames: &[Frame], position: &mut Vec<f64>, orientation: &mut Vec<f64>) {
    let mut start = None;
    for index in 0..=frames.len() {
        let stationary = frames.get(index).is_some_and(|frame| {
            derivative(frames, frame.t, STATIC_HALF_US)
                .is_some_and(|(v, _)| v.norm() < STATIC_SPEED_MPS)
        });
        if stationary {
            start.get_or_insert(index);
        } else if let Some(first) = start.take() {
            let last = index - 1;
            if frames[last].t - frames[first].t < STATIC_MIN_US {
                continue;
            }
            let region = &frames[first..=last];
            for frame in region {
                let lower = frame.t.saturating_sub(MEAN_HALF_US);
                let upper = frame.t.saturating_add(MEAN_HALF_US);
                let begin = region.partition_point(|frame| frame.t < lower);
                let end = region.partition_point(|frame| frame.t <= upper);
                let around = &region[begin..end];
                let mean = around.iter().fold(Vec3::ZERO, |sum, frame| sum + frame.p)
                    * (around.len() as f64).recip();
                position.push((frame.p - mean).norm() * 1000.0);
                if let Some(mean) = mean_orientation(around, frame.q) {
                    orientation.push(angle(frame.q, mean));
                }
            }
        }
    }
}

fn prediction(frames: &[Vec<Frame>], delta_ms: u32) -> Prediction {
    let position_bounds = [0.3, 0.6, 1.0];
    let orientation_bounds = [90.0, 180.0, 360.0];
    let mut position: [Vec<(f64, f64)>; 3] = std::array::from_fn(|_| Vec::new());
    let mut orientation: [Vec<(f64, f64)>; 3] = std::array::from_fn(|_| Vec::new());
    for segment in frames {
        for current in segment {
            let Some(target) = current
                .t
                .checked_add(u64::from(delta_ms) * 1000)
                .and_then(|t| at(segment, t))
            else {
                continue;
            };
            let Some((velocity, angular)) = derivative(segment, current.t, DERIVATIVE_HALF_US)
            else {
                continue;
            };
            let seconds = f64::from(delta_ms) / 1000.0;
            if let Some(bin) = position_bounds
                .iter()
                .rposition(|lower| velocity.norm() >= *lower)
            {
                position[bin].push((
                    (current.p + current.v * seconds - target.p).norm() * 1000.0,
                    (current.p - target.p).norm() * 1000.0,
                ));
            }
            if let Some(bin) = orientation_bounds
                .iter()
                .rposition(|lower| angular.norm().to_degrees() >= *lower)
            {
                orientation[bin].push((
                    angle(rotation_step(current.w, seconds) * current.q, target.q),
                    angle(current.q, target.q),
                ));
            }
        }
    }
    let finish = |bounds: [f64; 3], values: [Vec<(f64, f64)>; 3]| {
        values
            .into_iter()
            .enumerate()
            .map(|(index, values)| {
                let errors: Vec<_> = values.iter().map(|(error, _)| *error).collect();
                let baselines: Vec<_> = values.iter().map(|(_, baseline)| *baseline).collect();
                let error_median = median(&errors);
                let baseline_median = median(&baselines);
                PredictionBin {
                    lower: bounds[index],
                    upper: bounds.get(index + 1).copied(),
                    samples: values.len() as u64,
                    error_median,
                    baseline_median,
                    ratio: error_median
                        .zip(baseline_median)
                        .filter(|(_, baseline)| *baseline > MIN_BASELINE)
                        .map(|(error, baseline)| error / baseline),
                }
            })
            .collect()
    };
    Prediction {
        delta_ms,
        position: finish(position_bounds, position),
        orientation: finish(orientation_bounds, orientation),
    }
}

fn metrics(samples: &[Sample]) -> Metrics {
    let segments = segments(samples);
    let mut intervals = Vec::new();
    let mut previous = None;
    for sample in samples {
        let next = frame(*sample);
        if let Some(next) = next {
            if let Some(last) = previous
                && next.t > last
            {
                intervals.push((next.t - last) as f64 / 1000.0);
            }
            previous = Some(next.t);
        } else {
            previous = None;
        }
    }
    let mut position_jumps = Vec::new();
    let mut orientation_jumps = 0;
    let mut velocity_errors = Vec::new();
    let mut angular_errors = Vec::new();
    let mut stationary_position = Vec::new();
    let mut stationary_orientation = Vec::new();
    let mut tracking_s = 0.0;
    for segment in &segments {
        if let Some(first) = segment.first()
            && let Some(last) = segment.last()
        {
            tracking_s += (last.t - first.t) as f64 / 1e6;
        }
        for pair in segment.windows(2) {
            let [a, b] = [pair[0], pair[1]];
            let seconds = (b.t - a.t) as f64 / 1e6;
            let residual = (b.p - a.p - a.v * seconds).norm();
            if residual > POSITION_JUMP_M {
                position_jumps.push(residual * 1000.0);
            }
            if angle(rotation_step(a.w, seconds) * a.q, b.q) > ORIENTATION_JUMP_DEG {
                orientation_jumps += 1;
            }
        }
        for frame in segment {
            if let Some((v, w)) = derivative(segment, frame.t, DERIVATIVE_HALF_US)
                && v.norm() >= MOVING_SPEED_MPS
            {
                velocity_errors.push((frame.v - v).norm());
                angular_errors.push((frame.w - w).norm());
            }
        }
        jitter(
            segment,
            &mut stationary_position,
            &mut stationary_orientation,
        );
    }
    Metrics {
        samples: segments.iter().map(|s| s.len() as u64).sum(),
        tracking_s,
        stationary_samples: stationary_position.len() as u64,
        position_jitter_rms_mm: rms(&stationary_position),
        orientation_jitter_rms_deg: rms(&stationary_orientation),
        position_jumps: position_jumps.len() as u64,
        position_jumps_per_min: (tracking_s > 0.0)
            .then(|| position_jumps.len() as f64 * 60.0 / tracking_s),
        position_jump_p95_mm: percentile(&position_jumps, 95),
        position_jump_max_mm: position_jumps.iter().copied().reduce(f64::max),
        orientation_jumps,
        velocity_rms_mps: rms(&velocity_errors),
        angular_velocity_rms_rps: rms(&angular_errors),
        receive_interval_median_ms: median(&intervals),
        receive_interval_p95_ms: percentile(&intervals, 95),
        receive_gaps: intervals.iter().filter(|ms| **ms > 20.0).count() as u64,
        predictions: [20, 40]
            .into_iter()
            .map(|delta| prediction(&segments, delta))
            .collect(),
    }
}

#[cfg(test)]
mod tests;
