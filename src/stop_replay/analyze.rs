//! Read-only measurements of recorded stops; coordinates never leave this module.

use openut_space::{AxisMap, DecelHistory, Vec3};

const HORIZONS: [u32; 4] = [15, 25, 35, 45];
const EXCLUDE_US: u64 = 50_000;

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub time_us: u64,
    pub position: Vec3,
    pub velocity: Vec3,
    pub tracking: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Distribution {
    pub median: f64,
    pub p95: f64,
    pub max: f64,
    pub count: usize,
}

impl Distribution {
    pub fn of(mut values: Vec<f64>) -> Option<Self> {
        values.retain(|value| value.is_finite());
        values.sort_by(f64::total_cmp);
        let count = values.len();
        if count == 0 {
            return None;
        }
        Some(Self {
            median: if count.is_multiple_of(2) {
                values[count / 2 - 1] * 0.5 + values[count / 2] * 0.5
            } else {
                values[count / 2]
            },
            p95: values[(count * 95).div_ceil(100) - 1],
            max: values[count - 1],
            count,
        })
    }
}

#[derive(Clone, Debug)]
pub struct HorizonStats {
    pub horizon_ms: u32,
    pub current: Option<Distribution>,
    pub candidate: Option<Distribution>,
}

#[derive(Clone, Debug)]
pub struct StopStats {
    pub count: usize,
    pub raw: Option<Distribution>,
    pub deceleration: Option<Distribution>,
    pub horizons: Vec<HorizonStats>,
}

#[derive(Clone, Debug)]
pub struct TrackerAnalysis {
    pub stops: StopStats,
    pub downward: Option<StopStats>,
    pub stationary_intervals: usize,
    pub approaching_intervals: usize,
    pub complete_intervals: usize,
    pub deceleration_lag: Option<Distribution>,
    pub other_difference: Option<Distribution>,
    pub velocity_delay_ms: Option<f64>,
    pub velocity_gain: Option<f64>,
    pub still_velocity_rms: Option<f64>,
}

#[derive(Clone, Copy)]
struct MeasuredStop {
    raw: f64,
    deceleration: f64,
    current: [f64; 4],
    candidate: [f64; 4],
    downward: bool,
}

fn stop_stats(stops: &[MeasuredStop]) -> StopStats {
    StopStats {
        count: stops.len(),
        raw: Distribution::of(stops.iter().map(|stop| stop.raw).collect()),
        deceleration: Distribution::of(stops.iter().map(|stop| stop.deceleration).collect()),
        horizons: HORIZONS
            .iter()
            .enumerate()
            .map(|(i, &horizon_ms)| HorizonStats {
                horizon_ms,
                current: Distribution::of(stops.iter().map(|stop| stop.current[i]).collect()),
                candidate: Distribution::of(stops.iter().map(|stop| stop.candidate[i]).collect()),
            })
            .collect(),
    }
}

fn finite(value: Vec3) -> bool {
    [value.x, value.y, value.z].into_iter().all(f64::is_finite)
}

struct Prepared {
    samples: Vec<Sample>,
    valid: Vec<bool>,
}

impl Prepared {
    fn new(input: &[Sample]) -> Self {
        let mut samples: Vec<Sample> = Vec::with_capacity(input.len());
        let mut excluded = Vec::new();
        for &sample in input {
            if let Some(previous) = samples.last() {
                if sample.time_us <= previous.time_us {
                    excluded.push((
                        sample.time_us.saturating_sub(EXCLUDE_US),
                        previous.time_us.saturating_add(EXCLUDE_US),
                    ));
                    continue;
                }
                if sample.time_us - previous.time_us > 30_000 {
                    excluded.push((
                        previous.time_us.saturating_sub(EXCLUDE_US),
                        sample.time_us.saturating_add(EXCLUDE_US),
                    ));
                }
            }
            if !sample.tracking || !finite(sample.position) || !finite(sample.velocity) {
                excluded.push((
                    sample.time_us.saturating_sub(EXCLUDE_US),
                    sample.time_us.saturating_add(EXCLUDE_US),
                ));
            }
            samples.push(sample);
        }
        excluded.sort_unstable();
        let mut merged: Vec<(u64, u64)> = Vec::new();
        for (start, end) in excluded {
            if let Some(last) = merged.last_mut()
                && start <= last.1
            {
                last.1 = last.1.max(end);
            } else {
                merged.push((start, end));
            }
        }
        let mut interval = 0;
        let valid = samples
            .iter()
            .map(|sample| {
                while interval < merged.len() && merged[interval].1 < sample.time_us {
                    interval += 1;
                }
                sample.tracking
                    && finite(sample.position)
                    && finite(sample.velocity)
                    && (interval == merged.len() || sample.time_us < merged[interval].0)
            })
            .collect();
        Self { samples, valid }
    }

    fn bracket(&self, time: u64) -> Option<(usize, usize, f64)> {
        let right = self.samples.partition_point(|sample| sample.time_us < time);
        if right < self.samples.len() && self.samples[right].time_us == time {
            return self.valid[right].then_some((right, right, 0.0));
        }
        let left = right.checked_sub(1)?;
        let upper = self.samples.get(right)?;
        if !self.valid[left]
            || !self.valid[right]
            || upper.time_us - self.samples[left].time_us > 30_000
        {
            return None;
        }
        let amount = (time - self.samples[left].time_us) as f64
            / (upper.time_us - self.samples[left].time_us) as f64;
        Some((left, right, amount))
    }

    fn interpolate(&self, time: u64, values: impl Fn(usize) -> Vec3) -> Option<Vec3> {
        let (left, right, amount) = self.bracket(time)?;
        Some(values(left) * (1.0 - amount) + values(right) * amount)
    }

    fn position(&self, time: u64) -> Option<Vec3> {
        self.interpolate(time, |index| self.samples[index].position)
    }

    fn derivative(&self, time: u64, half_us: u64) -> Option<Vec3> {
        Some(
            (self.position(time.checked_add(half_us)?)?
                - self.position(time.checked_sub(half_us)?)?)
                * (500_000.0 / half_us as f64),
        )
    }

    // This uses future samples only for the offline reference measurement.
    // The C3 candidate is produced independently in chronological order below.
    fn reference_acceleration(&self, index: usize) -> Option<Vec3> {
        let origin = self.samples[index].time_us;
        let mut numerator = Vec3::ZERO;
        let mut denominator = 0.0;
        // Interpolate the five reference velocities at exactly ±8/16 ms,
        // rather than letting irregular capture intervals widen the window.
        // Their centered times sum to zero, so the intercept cancels.
        for offset in [-16_000_i64, -8_000, 0, 8_000, 16_000] {
            let time = origin.checked_add_signed(offset)?;
            let velocity = self.interpolate(time, |i| self.samples[i].velocity)?;
            let seconds = offset as f64 / 1_000_000.0;
            numerator = numerator + velocity * seconds;
            denominator += seconds * seconds;
        }
        (denominator > 0.0)
            .then_some(numerator * denominator.recip())
            .filter(|value| finite(*value))
    }

    fn window_indices(&self, start: u64, end: u64) -> Option<std::ops::Range<usize>> {
        self.position(start)?;
        self.position(end)?;
        let first = self
            .samples
            .partition_point(|sample| sample.time_us < start);
        let after = self.samples.partition_point(|sample| sample.time_us <= end);
        (first < after && (first..after).all(|i| self.valid[i])).then_some(first..after)
    }
}

fn average(
    prepared: &Prepared,
    start: u64,
    end: u64,
    values: impl Fn(usize) -> Vec3,
) -> Option<Vec3> {
    prepared.window_indices(start, end)?;
    let mut sum = Vec3::ZERO;
    let mut count = 0;
    let mut time = start;
    while time <= end {
        sum = sum + prepared.interpolate(time, &values)?;
        count += 1;
        let Some(next) = time.checked_add(1_000) else {
            break;
        };
        time = next;
    }
    Some(sum * (1.0 / f64::from(count)))
}

/// Walk a one-millisecond grid only inside contiguous valid spans. A missing
/// interval, however long, never allocates a grid or becomes a stationary stop.
fn stationary_windows(prepared: &Prepared) -> Vec<(u64, u64)> {
    let mut result = Vec::new();
    let mut index = 0;
    while index < prepared.samples.len() {
        if !prepared.valid[index] {
            index += 1;
            continue;
        }
        let first = index;
        while index + 1 < prepared.samples.len() && prepared.valid[index + 1] {
            index += 1;
        }
        let end = prepared.samples[index].time_us;
        index += 1;
        let first_time = prepared.samples[first].time_us;
        let Some(mut time) = first_time.div_ceil(1_000).checked_mul(1_000) else {
            continue;
        };
        let mut started = None;
        let mut previous = time;
        while time <= end {
            let stationary = prepared
                .derivative(time, 24_000)
                .is_some_and(|velocity| velocity.norm() < 0.05);
            if stationary {
                started.get_or_insert(time);
            } else if let Some(start) = started.take()
                && previous.saturating_sub(start) >= 300_000
            {
                result.push((start, previous));
            }
            previous = time;
            let Some(next) = time.checked_add(1_000) else {
                break;
            };
            time = next;
        }
        if let Some(start) = started
            && previous.saturating_sub(start) >= 300_000
        {
            result.push((start, previous));
        }
    }
    result
}

fn measure_stop(
    prepared: &Prepared,
    candidate: &[Vec3],
    rest_time: u64,
    axis: Option<AxisMap>,
) -> Option<MeasuredStop> {
    let start = rest_time.checked_sub(500_000)?;
    let end = rest_time.checked_add(300_000)?;
    let indices = prepared.window_indices(start, end)?;
    let rest_start = rest_time.checked_add(200_000)?;
    let rest = average(prepared, rest_start, end, |i| prepared.samples[i].position)?;
    let direction = rest - prepared.position(start)?;
    let length = direction.norm();
    if length < 0.02 || !length.is_finite() {
        return None;
    }
    let direction = direction * length.recip();
    let mut raw = 0.0_f64;
    let mut deceleration = 0.0_f64;
    for i in indices.clone() {
        raw = raw.max((prepared.samples[i].position - rest).dot(direction));
        if prepared.samples[i].time_us <= rest_time
            && let Some(acceleration) = prepared.reference_acceleration(i)
        {
            deceleration = deceleration.max(-acceleration.dot(direction));
        }
    }
    let mut current = [0.0_f64; 4];
    let mut corrected = [0.0_f64; 4];
    for (h, milliseconds) in HORIZONS.iter().enumerate() {
        let seconds = f64::from(*milliseconds) / 1_000.0;
        let current_rest = average(prepared, rest_start, end, |i| {
            prepared.samples[i].position + prepared.samples[i].velocity * seconds
        })?;
        let candidate_rest = average(prepared, rest_start, end, |i| {
            prepared.samples[i].position + candidate[i] * seconds
        })?;
        for i in indices.clone() {
            let sample = prepared.samples[i];
            current[h] = current[h]
                .max((sample.position + sample.velocity * seconds - current_rest).dot(direction));
            corrected[h] = corrected[h]
                .max((sample.position + candidate[i] * seconds - candidate_rest).dot(direction));
        }
    }
    Some(MeasuredStop {
        raw,
        deceleration,
        current,
        candidate: corrected,
        downward: axis.is_some_and(|map| map.apply_position(direction).y < -0.8),
    })
}

fn velocity_fit(prepared: &Prepared) -> (Option<f64>, Option<f64>) {
    let mut best: Option<(f64, i32, f64)> = None;
    for delay in -60_i32..=60 {
        let mut vv = 0.0;
        let mut ff = 0.0;
        let mut vf = 0.0;
        let mut count = 0;
        for (i, sample) in prepared.samples.iter().enumerate() {
            if !prepared.valid[i] {
                continue;
            }
            let shifted = i128::from(sample.time_us) - i128::from(delay) * 1_000;
            let Ok(shifted) = u64::try_from(shifted) else {
                continue;
            };
            let Some(reference) = prepared.derivative(shifted, 8_000) else {
                continue;
            };
            if reference.norm() <= 0.3 {
                continue;
            }
            vv += sample.velocity.dot(sample.velocity);
            ff += reference.dot(reference);
            vf += sample.velocity.dot(reference);
            count += 1;
        }
        if count < 3 || vv <= 0.0 || ff <= 0.0 {
            continue;
        }
        let correlation = vf / (vv * ff).sqrt();
        if !correlation.is_finite() {
            continue;
        }
        if best.is_none_or(|(old, old_delay, _)| {
            correlation > old + 1e-14
                || (correlation - old).abs() <= 1e-14 && delay.abs() < old_delay.abs()
        }) {
            best = Some((correlation, delay, vf / ff));
        }
    }
    best.map_or((None, None), |(_, delay, gain)| {
        (Some(f64::from(delay)), gain.is_finite().then_some(gain))
    })
}

pub fn analyze_track(
    samples: &[Sample],
    horizon_ms: u32,
    axis_map: Option<AxisMap>,
) -> TrackerAnalysis {
    let prepared = Prepared::new(samples);
    let mut history = DecelHistory::default();
    let candidate: Vec<_> = prepared
        .samples
        .iter()
        .enumerate()
        .map(|(i, sample)| {
            if !prepared.valid[i] {
                history.clear();
                return sample.velocity;
            }
            history.apply(
                sample.time_us,
                sample.velocity,
                f64::from(horizon_ms) / 1_000.0,
            )
        })
        .collect();
    let mut stops = Vec::new();
    let mut stationary_intervals = 0;
    let mut approaching_intervals = 0;
    let mut complete_intervals = 0;
    for (rest_time, _) in stationary_windows(&prepared) {
        stationary_intervals += 1;
        let Some(start) = rest_time.checked_sub(500_000) else {
            continue;
        };
        let first = prepared
            .samples
            .partition_point(|sample| sample.time_us < start);
        let after = prepared
            .samples
            .partition_point(|sample| sample.time_us <= rest_time);
        let approached = (first..after).any(|i| {
            prepared
                .derivative(prepared.samples[i].time_us, 8_000)
                .is_some_and(|velocity| velocity.norm() >= 0.5)
        });
        if !approached {
            continue;
        }
        approaching_intervals += 1;
        if let Some(stop) = measure_stop(&prepared, &candidate, rest_time, axis_map) {
            complete_intervals += 1;
            stops.push(stop);
        }
    }
    let mut deceleration_lags = Vec::new();
    let mut other_differences = Vec::new();
    let mut still_energy = 0.0;
    let mut still_count = 0;
    for (i, sample) in prepared.samples.iter().enumerate() {
        if !prepared.valid[i] {
            continue;
        }
        if prepared
            .derivative(sample.time_us, 24_000)
            .is_some_and(|velocity| velocity.norm() < 0.05)
        {
            still_energy += sample.velocity.dot(sample.velocity);
            still_count += 1;
        }
        let speed = sample.velocity.norm();
        if speed <= 0.3 {
            continue;
        }
        let Some(reference) = prepared.reference_acceleration(i) else {
            continue;
        };
        let direction = sample.velocity * speed.recip();
        if reference.dot(direction) < -1e-9 {
            if let Some(future) = sample
                .time_us
                .checked_add(25_000)
                .and_then(|time| prepared.position(time))
            {
                deceleration_lags.push(
                    (future - sample.position - candidate[i] * 0.025)
                        .dot(direction)
                        .max(0.0),
                );
            }
        } else {
            other_differences.push((sample.velocity - candidate[i]).norm() * 0.025);
        }
    }
    let (velocity_delay_ms, velocity_gain) = velocity_fit(&prepared);
    let downward: Vec<_> = stops.iter().copied().filter(|stop| stop.downward).collect();
    TrackerAnalysis {
        stops: stop_stats(&stops),
        downward: axis_map.map(|_| stop_stats(&downward)),
        stationary_intervals,
        approaching_intervals,
        complete_intervals,
        deceleration_lag: Distribution::of(deceleration_lags),
        other_difference: Distribution::of(other_differences),
        velocity_delay_ms,
        velocity_gain,
        still_velocity_rms: (still_count > 0)
            .then(|| (still_energy / still_count as f64).sqrt())
            .filter(|value| value.is_finite()),
    }
}
