//! Pure comparison of client-visible poses. No device identifiers or positions
//! are retained in the resulting diagnostics.

use std::collections::BTreeMap;

use openut_space::{Quat, Vec3, symmetric_eigen};

const STEP_US: u64 = 1_000;
const DERIVATIVE_MS: usize = 8;
const MAX_POINTS: usize = 120_001;
const MOVING_SPEED: f64 = 0.3;

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub t_us: u64,
    pub h_seconds: Option<f64>,
    pub connected: bool,
    pub valid: bool,
    pub running_ok: bool,
    pub p0: Vec3,
    pub q0: Quat,
    pub ph: Option<Vec3>,
    pub qh: Option<Quat>,
    pub velocity: Vec3,
    pub angular_velocity: Vec3,
}

#[derive(Clone, Debug)]
pub struct Device {
    pub device: u32,
    pub openut: bool,
    pub name_number: Option<u32>,
    pub samples: Vec<Sample>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Distribution {
    pub median: f64,
    pub p95: f64,
    pub max: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VelocityStats {
    /// None means that no moving interval was available.
    pub provided: Option<bool>,
    pub slope: Option<f64>,
    pub correlation: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OvershootStats {
    pub median_m: f64,
    pub max_m: f64,
    pub count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChangeStats {
    pub observable: bool,
    pub per_second: Option<f64>,
    pub interval_ms: Option<Distribution>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceAnalysis {
    pub device: u32,
    pub openut: bool,
    pub name_number: Option<u32>,
    pub moving_seconds: f64,
    pub velocity: VelocityStats,
    pub angular_velocity_provided: Option<bool>,
    pub overshoot: Option<OvershootStats>,
    pub changes: ChangeStats,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpatialStats {
    /// None when the second principal spread is less than 3 cm.
    pub rotation_deg: Option<f64>,
    pub scale: f64,
    pub residual_rms_m: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeparationStats {
    pub rms_m: f64,
    pub p95_m: f64,
    pub spatial_mismatch: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PairAnalysis {
    pub openut_device: u32,
    pub other_device: u32,
    pub correlation: f64,
    pub delay_0_ms: Option<f64>,
    pub delay_h_ms: Option<f64>,
    pub insufficient_motion: bool,
    pub spatial: Option<SpatialStats>,
    pub separation: Option<SeparationStats>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Analysis {
    pub devices: Vec<DeviceAnalysis>,
    pub pairs: Vec<PairAnalysis>,
    pub unpaired: Vec<u32>,
    pub h_ms: Option<Distribution>,
}

#[derive(Clone, Copy)]
struct Frame {
    p0: Vec3,
    q0: Quat,
    ph: Option<Vec3>,
    velocity: Vec3,
    angular_velocity: Vec3,
}

struct Grid {
    start_ms: u64,
    frames: Vec<Option<Frame>>,
    velocity_0: Vec<Option<Vec3>>,
    velocity_h: Vec<Option<Vec3>>,
}

fn finite(v: Vec3) -> bool {
    [v.x, v.y, v.z].into_iter().all(f64::is_finite)
}

fn valid(sample: Sample) -> bool {
    sample.connected
        && sample.valid
        && sample.running_ok
        && finite(sample.p0)
        && finite(sample.velocity)
        && finite(sample.angular_velocity)
        && sample.q0.normalized().is_some()
}

fn predicted(sample: Sample) -> Option<Vec3> {
    sample
        .h_seconds
        .filter(|h| h.is_finite() && (0.0..=0.2).contains(h))?;
    sample.qh?.normalized()?;
    sample.ph.filter(|p| finite(*p))
}

fn interpolate(a: Sample, b: Sample, t: u64) -> Option<Frame> {
    if !valid(a) || !valid(b) || t < a.t_us || t > b.t_us {
        return None;
    }
    let f = if a.t_us == b.t_us {
        0.0
    } else {
        (t - a.t_us) as f64 / (b.t_us - a.t_us) as f64
    };
    let mix = |x: Vec3, y: Vec3| x * (1.0 - f) + y * f;
    let qa = a.q0.normalized()?;
    let mut qb = b.q0.normalized()?;
    if qa.w * qb.w + qa.x * qb.x + qa.y * qb.y + qa.z * qb.z < 0.0 {
        qb = Quat::new(-qb.w, -qb.x, -qb.y, -qb.z);
    }
    let q0 = Quat::new(
        qa.w * (1.0 - f) + qb.w * f,
        qa.x * (1.0 - f) + qb.x * f,
        qa.y * (1.0 - f) + qb.y * f,
        qa.z * (1.0 - f) + qb.z * f,
    )
    .normalized()?;
    Some(Frame {
        p0: mix(a.p0, b.p0),
        q0,
        ph: predicted(a).zip(predicted(b)).map(|(a, b)| mix(a, b)),
        velocity: mix(a.velocity, b.velocity),
        angular_velocity: mix(a.angular_velocity, b.angular_velocity),
    })
}

impl Grid {
    fn new(raw: &[Sample]) -> Self {
        let empty = || Self {
            start_ms: 0,
            frames: Vec::new(),
            velocity_0: Vec::new(),
            velocity_h: Vec::new(),
        };
        let Some(first) = raw.first() else {
            return empty();
        };
        let Some(last) = raw.last() else {
            return empty();
        };
        let start_ms = first.t_us.div_ceil(STEP_US);
        let end_ms = last.t_us / STEP_US;
        let Some(count) = end_ms.checked_sub(start_ms).and_then(|n| n.checked_add(1)) else {
            return empty();
        };
        let Ok(count) = usize::try_from(count) else {
            return empty();
        };
        if count > MAX_POINTS {
            return empty();
        }
        let invalid: Vec<_> = raw.iter().filter(|s| !valid(**s)).map(|s| s.t_us).collect();
        // The second read can become invalid independently. A skipped read
        // because H is unavailable is not a tracking-invalid observation.
        let invalid_predicted: Vec<_> = raw
            .iter()
            .filter(|s| {
                valid(**s)
                    && s.h_seconds
                        .is_some_and(|h| h.is_finite() && (0.0..=0.2).contains(&h))
                    && predicted(**s).is_none()
            })
            .map(|s| s.t_us)
            .collect();
        let mut frames = Vec::with_capacity(count);
        let mut right = 0;
        let mut invalid_index = 0;
        let mut invalid_predicted_index = 0;
        for offset in 0..count {
            let t = (start_ms + offset as u64) * STEP_US;
            while invalid_index < invalid.len() && invalid[invalid_index].saturating_add(50_000) < t
            {
                invalid_index += 1;
            }
            if invalid
                .get(invalid_index)
                .is_some_and(|bad| *bad <= t.saturating_add(50_000))
            {
                frames.push(None);
                continue;
            }
            while right < raw.len() && raw[right].t_us < t {
                right += 1;
            }
            let mut frame = raw.get(right).and_then(|&b| {
                let a = if b.t_us == t {
                    b
                } else {
                    *raw.get(right.checked_sub(1)?)?
                };
                interpolate(a, b, t)
            });
            while invalid_predicted_index < invalid_predicted.len()
                && invalid_predicted[invalid_predicted_index].saturating_add(50_000) < t
            {
                invalid_predicted_index += 1;
            }
            if invalid_predicted
                .get(invalid_predicted_index)
                .is_some_and(|bad| *bad <= t.saturating_add(50_000))
                && let Some(frame) = &mut frame
            {
                frame.ph = None;
            }
            frames.push(frame);
        }
        let derivatives = |predicted: bool| {
            (0..frames.len())
                .map(|i| {
                    let a = frames.get(i.checked_sub(DERIVATIVE_MS)?)?.as_ref()?;
                    let b = frames.get(i + DERIVATIVE_MS)?.as_ref()?;
                    let (a, b) = if predicted {
                        (a.ph?, b.ph?)
                    } else {
                        (a.p0, b.p0)
                    };
                    let value = (b - a) * (1.0 / 0.016);
                    finite(value).then_some(value)
                })
                .collect()
        };
        let velocity_0 = derivatives(false);
        let velocity_h = derivatives(true);
        Self {
            start_ms,
            frames,
            velocity_0,
            velocity_h,
        }
    }

    fn at(&self, time_ms: f64, predicted: bool) -> Option<Vec3> {
        let offset = time_ms - self.start_ms as f64;
        if !offset.is_finite() || offset < 0.0 {
            return None;
        }
        let i = offset.floor() as usize;
        let a = self.frames.get(i)?.as_ref()?;
        let pick = |frame: &Frame| if predicted { frame.ph } else { Some(frame.p0) };
        let a = pick(a)?;
        let f = offset - i as f64;
        if f < 1e-9 {
            return Some(a);
        }
        let b = pick(self.frames.get(i + 1)?.as_ref()?)?;
        Some(a * (1.0 - f) + b * f)
    }

    fn moving(&self, i: usize) -> bool {
        self.velocity_0
            .get(i)
            .copied()
            .flatten()
            .is_some_and(|v| v.norm() > MOVING_SPEED)
    }
}

fn distribution(values: &[f64]) -> Option<Distribution> {
    let mut values: Vec<_> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let n = values.len();
    Some(Distribution {
        median: if n % 2 == 0 {
            values[n / 2 - 1] * 0.5 + values[n / 2] * 0.5
        } else {
            values[n / 2]
        },
        p95: values[(n * 95).div_ceil(100) - 1],
        max: values[n - 1],
    })
}

#[derive(Default)]
struct Correlation {
    n: usize,
    x: f64,
    y: f64,
    xx: f64,
    yy: f64,
    xy: f64,
}

impl Correlation {
    fn add(&mut self, x: f64, y: f64) {
        self.n += 1;
        let dx = x - self.x;
        let dy = y - self.y;
        self.x += dx / self.n as f64;
        self.y += dy / self.n as f64;
        self.xx += dx * (x - self.x);
        self.yy += dy * (y - self.y);
        self.xy += dx * (y - self.y);
    }

    fn value(&self) -> Option<f64> {
        let denominator = self.xx.sqrt() * self.yy.sqrt();
        (self.n >= 3 && denominator > 1e-15)
            .then(|| self.xy / denominator)
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(-1.0, 1.0))
    }
}

#[derive(Clone, Copy)]
struct Lag {
    ms: f64,
    correlation: f64,
    moving_ms: usize,
}

fn lag(a: &Grid, b: &Grid, predicted: bool) -> Option<Lag> {
    let av = if predicted {
        &a.velocity_h
    } else {
        &a.velocity_0
    };
    let bv = if predicted {
        &b.velocity_h
    } else {
        &b.velocity_0
    };
    let mut correlations = [None; 401];
    let mut moving = [0; 401];
    for shift in -200_i64..=200 {
        let mut correlation = Correlation::default();
        for (i, a_velocity) in av.iter().enumerate() {
            let Some(a_velocity) = a_velocity else {
                continue;
            };
            // A positive shift compares delayed OpenUT(t) with other(t - shift).
            let j = a.start_ms as i128 + i as i128 - shift as i128 - b.start_ms as i128;
            let Ok(j) = usize::try_from(j) else { continue };
            let Some(Some(b_velocity)) = bv.get(j) else {
                continue;
            };
            let x = a_velocity.norm();
            let y = b_velocity.norm();
            correlation.add(x, y);
            if x > MOVING_SPEED || y > MOVING_SPEED {
                moving[(shift + 200) as usize] += 1;
            }
        }
        correlations[(shift + 200) as usize] = correlation.value();
    }
    let best = correlations
        .iter()
        .enumerate()
        .filter_map(|(i, c)| c.map(|c| (i, c)))
        .max_by(|(ia, ca), (ib, cb)| {
            ca.total_cmp(cb)
                .then_with(|| ia.abs_diff(200).cmp(&ib.abs_diff(200)).reverse())
        })?;
    let (index, correlation) = best;
    let correction = index
        .checked_sub(1)
        .and_then(|left| {
            let cm = correlations[left]?;
            let cp = *correlations.get(index + 1)?.as_ref()?;
            let denominator = cm - 2.0 * correlation + cp;
            (denominator < -1e-12).then(|| (0.5 * (cm - cp) / denominator).clamp(-1.0, 1.0))
        })
        .unwrap_or(0.0);
    Some(Lag {
        ms: index as f64 - 200.0 + correction,
        correlation,
        moving_ms: moving[index],
    })
}

struct Transform {
    rotation: Quat,
    scale: f64,
    translation: Vec3,
    stats: SpatialStats,
}

impl Transform {
    fn apply(&self, position: Vec3) -> Vec3 {
        self.rotation.rotate(position) * self.scale + self.translation
    }
}

fn spatial_fit(a: &Grid, b: &Grid, delay_ms: f64) -> Option<Transform> {
    let points: Vec<_> = a
        .frames
        .iter()
        .enumerate()
        .filter_map(|(i, frame)| {
            let x = frame.as_ref()?.p0;
            let y = b.at(a.start_ms as f64 + i as f64 - delay_ms, false)?;
            Some((x, y))
        })
        .collect();
    if points.len() < 3 {
        return None;
    }
    let mean = |first: bool| {
        points
            .iter()
            .fold(Vec3::ZERO, |sum, &(a, b)| sum + if first { a } else { b })
            * (1.0 / points.len() as f64)
    };
    let mx = mean(true);
    let my = mean(false);
    let mut covariance = [[0.0; 3]; 3];
    let mut spread = [[0.0; 3]; 3];
    let mut energy = 0.0;
    for &(x, y) in &points {
        let x = x - mx;
        let y = y - my;
        let xv = [x.x, x.y, x.z];
        let yv = [y.x, y.y, y.z];
        energy += x.dot(x);
        for i in 0..3 {
            for j in 0..3 {
                covariance[i][j] += xv[i] * yv[j];
                spread[i][j] += xv[i] * xv[j] / points.len() as f64;
            }
        }
    }
    if energy <= 1e-15 || !energy.is_finite() {
        return None;
    }
    let [[xx, xy, xz], [yx, yy, yz], [zx, zy, zz]] = covariance;
    let horn = [
        [xx + yy + zz, yz - zy, zx - xz, xy - yx],
        [yz - zy, xx - yy - zz, xy + yx, zx + xz],
        [zx - xz, xy + yx, -xx + yy - zz, yz + zy],
        [xy - yx, zx + xz, yz + zy, -xx - yy + zz],
    ];
    let (values, vectors) = symmetric_eigen(horn)?;
    let best = (0..4).max_by(|&i, &j| values[i].total_cmp(&values[j]))?;
    let rotation = Quat::new(
        vectors[0][best],
        vectors[1][best],
        vectors[2][best],
        vectors[3][best],
    )
    .normalized()?;
    let scale = points
        .iter()
        .map(|&(x, y)| rotation.rotate(x - mx).dot(y - my))
        .sum::<f64>()
        / energy;
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let translation = my - rotation.rotate(mx) * scale;
    let residual = (points
        .iter()
        .map(|&(x, y)| {
            (rotation.rotate(x) * scale + translation - y)
                .norm()
                .powi(2)
        })
        .sum::<f64>()
        / points.len() as f64)
        .sqrt();
    let (mut values, _) = symmetric_eigen(spread)?;
    values.sort_by(f64::total_cmp);
    let rotation_deg = (values[1].max(0.0).sqrt() >= 0.03)
        .then(|| 2.0 * rotation.w.abs().clamp(0.0, 1.0).acos().to_degrees());
    residual.is_finite().then_some(Transform {
        rotation,
        scale,
        translation,
        stats: SpatialStats {
            rotation_deg,
            scale,
            residual_rms_m: residual,
        },
    })
}

fn separation(a: &Grid, b: &Grid, transform: &Transform) -> Option<SeparationStats> {
    let mut values = Vec::new();
    for (i, frame) in a.frames.iter().enumerate() {
        let Some(frame) = frame else { continue };
        let time = a.start_ms as i128 + i as i128;
        let Ok(j) = usize::try_from(time - b.start_ms as i128) else {
            continue;
        };
        if !a.moving(i) && !b.moving(j) {
            continue;
        }
        let Some((x, y)) = frame.ph.zip(b.at(time as f64, true)) else {
            continue;
        };
        let distance = (transform.apply(x) - y).norm();
        if distance.is_finite() {
            values.push(distance);
        }
    }
    let stats = distribution(&values)?;
    Some(SeparationStats {
        rms_m: (values.iter().map(|v| v * v).sum::<f64>() / values.len() as f64).sqrt(),
        p95_m: stats.p95,
        spatial_mismatch: transform.stats.residual_rms_m > 0.01,
    })
}

fn velocity_stats(grid: &Grid) -> VelocityStats {
    let mut moving = 0;
    let mut provided = 0;
    let mut numerator = 0.0;
    let mut denominator = 0.0;
    let mut correlation = Correlation::default();
    for (i, frame) in grid.frames.iter().enumerate() {
        let Some(frame) = frame else { continue };
        let Some(fd) = grid.velocity_0[i] else {
            continue;
        };
        if fd.norm() <= MOVING_SPEED {
            continue;
        }
        moving += 1;
        provided += usize::from(frame.velocity.norm() > 0.05);
        numerator += fd.dot(frame.velocity);
        denominator += fd.dot(fd);
        for (x, y) in [
            (fd.x, frame.velocity.x),
            (fd.y, frame.velocity.y),
            (fd.z, frame.velocity.z),
        ] {
            correlation.add(x, y);
        }
    }
    let supplied = moving > 0 && provided as f64 >= moving as f64 * 0.1;
    VelocityStats {
        provided: (moving > 0).then_some(supplied),
        slope: supplied
            .then(|| numerator / denominator)
            .filter(|v| v.is_finite()),
        correlation: supplied.then(|| correlation.value()).flatten(),
    }
}

fn angular_stats(grid: &Grid) -> Option<bool> {
    let mut rotating = 0;
    let mut provided = 0;
    for (i, frame) in grid.frames.iter().enumerate() {
        let Some(frame) = frame else { continue };
        let Some(left) = i.checked_sub(DERIVATIVE_MS) else {
            continue;
        };
        let Some(Some(a)) = grid.frames.get(left) else {
            continue;
        };
        let Some(Some(b)) = grid.frames.get(i + DERIVATIVE_MS) else {
            continue;
        };
        let delta = b.q0 * a.q0.conjugate();
        let speed = 2.0
            * Vec3::new(delta.x, delta.y, delta.z)
                .norm()
                .atan2(delta.w.abs())
            / 0.016;
        if speed > 1.0 {
            rotating += 1;
            provided += usize::from(frame.angular_velocity.norm() > 0.05);
        }
    }
    (rotating > 0).then_some(provided as f64 >= rotating as f64 * 0.1)
}

fn overshoot(grid: &Grid) -> Option<OvershootStats> {
    let mut values = Vec::new();
    let mut i = 0;
    while i < grid.frames.len() {
        if !grid.velocity_0[i].is_some_and(|v| v.norm() < 0.05) {
            i += 1;
            continue;
        }
        let start = i;
        while i < grid.frames.len() && grid.velocity_0[i].is_some_and(|v| v.norm() < 0.05) {
            i += 1;
        }
        if i - start < 300 || start < 300 || start + 300 >= grid.frames.len() {
            continue;
        }
        let approach = &grid.velocity_0[start - 300..=start];
        if !approach.iter().flatten().any(|v| v.norm() >= 0.5) {
            continue;
        }
        let rest = &grid.frames[start + 200..=start + 300];
        let Some(rest) = rest.iter().copied().collect::<Option<Vec<_>>>() else {
            continue;
        };
        let p1 = rest.iter().fold(Vec3::ZERO, |s, f| s + f.p0) * (1.0 / rest.len() as f64);
        let Some(p2) = rest.iter().map(|f| f.ph).collect::<Option<Vec<_>>>() else {
            continue;
        };
        let p2 = p2.iter().fold(Vec3::ZERO, |s, p| s + *p) * (1.0 / p2.len() as f64);
        let Some(Some(first)) = grid.frames.get(start - 300) else {
            continue;
        };
        let direction = p1 - first.p0;
        let distance = direction.norm();
        if distance < 0.02 {
            continue;
        }
        let direction = direction * (1.0 / distance);
        let interval = &grid.frames[start - 300..=start + 300];
        let Some(positions) = interval
            .iter()
            .map(|f| f.and_then(|f| f.ph))
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let maximum = positions
            .into_iter()
            .map(|p| (p - p2).dot(direction))
            .fold(0.0, f64::max);
        if maximum.is_finite() {
            values.push(maximum);
        }
    }
    let stats = distribution(&values)?;
    Some(OvershootStats {
        median_m: stats.median,
        max_m: stats.max,
        count: values.len(),
    })
}

fn changes(grid: &Grid, raw: &[Sample]) -> ChangeStats {
    let mut moving_ms = 0;
    let mut events = 0;
    let mut invisible_ms = 0.0;
    let mut intervals = Vec::new();
    let mut i = 0;
    while i < grid.frames.len() {
        if !grid.moving(i) {
            i += 1;
            continue;
        }
        let start = i;
        while i < grid.frames.len() && grid.moving(i) {
            i += 1;
        }
        moving_ms += i - start;
        let from = (grid.start_ms + start as u64) * STEP_US;
        let to = (grid.start_ms + i as u64) * STEP_US;
        let mut previous_event = None;
        let mut gap_start = from;
        for pair in raw.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if b.t_us < from || b.t_us >= to || !valid(a) || !valid(b) {
                continue;
            }
            let expected = a.p0 + a.velocity * ((b.t_us - a.t_us) as f64 / 1_000_000.0);
            if (b.p0 - expected).norm() > 0.0001
                || b.velocity != a.velocity
                || b.angular_velocity != a.angular_velocity
            {
                events += 1;
                let gap = (b.t_us - gap_start) as f64 / 1_000.0;
                if gap > 50.0 {
                    invisible_ms += gap;
                }
                if let Some(previous) = previous_event {
                    intervals.push((b.t_us - previous) as f64 / 1_000.0);
                }
                previous_event = Some(b.t_us);
                gap_start = b.t_us;
            }
        }
        let trailing = (to - gap_start) as f64 / 1_000.0;
        if trailing > 50.0 {
            invisible_ms += trailing;
        }
    }
    let observable = moving_ms > 0 && invisible_ms <= moving_ms as f64 * 0.2;
    ChangeStats {
        observable,
        per_second: observable.then(|| events as f64 * 1_000.0 / moving_ms as f64),
        interval_ms: observable.then(|| distribution(&intervals)).flatten(),
    }
}

/// Analyze raw reads without performing IO. Device order is retained; pairing
/// uses the global descending correlation order and never reuses a device.
pub fn analyze(devices: &[Device]) -> Analysis {
    let mut raw = Vec::new();
    let mut horizons = BTreeMap::new();
    for device in devices {
        let mut samples = device.samples.clone();
        samples.sort_by_key(|s| s.t_us);
        samples.dedup_by_key(|s| s.t_us);
        for sample in &samples {
            if let Some(h) = sample
                .h_seconds
                .filter(|h| h.is_finite() && (0.0..=0.2).contains(h))
            {
                horizons.insert(sample.t_us, h * 1_000.0);
            }
        }
        raw.push(samples);
    }
    let grids: Vec<_> = raw.iter().map(|r| Grid::new(r)).collect();
    let mut analysis = Analysis {
        h_ms: distribution(&horizons.into_values().collect::<Vec<_>>()),
        ..Analysis::default()
    };
    for ((device, grid), raw) in devices.iter().zip(&grids).zip(&raw) {
        analysis.devices.push(DeviceAnalysis {
            device: device.device,
            openut: device.openut,
            name_number: device.name_number,
            moving_seconds: (0..grid.frames.len()).filter(|&i| grid.moving(i)).count() as f64
                / 1_000.0,
            velocity: velocity_stats(grid),
            angular_velocity_provided: angular_stats(grid),
            overshoot: overshoot(grid),
            changes: changes(grid, raw),
        });
    }
    let mut candidates = Vec::new();
    for (a, device) in devices.iter().enumerate().filter(|(_, d)| d.openut) {
        for (b, _) in devices.iter().enumerate().filter(|(_, d)| !d.openut) {
            if let Some(lag) = lag(&grids[a], &grids[b], false).filter(|l| l.correlation >= 0.8) {
                candidates.push((a, b, lag));
            }
        }
        let _ = device;
    }
    candidates.sort_by(|a, b| {
        b.2.correlation
            .total_cmp(&a.2.correlation)
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.cmp(&b.1))
    });
    let mut paired = vec![false; devices.len()];
    for (a, b, lag_0) in candidates {
        if paired[a] || paired[b] {
            continue;
        }
        paired[a] = true;
        paired[b] = true;
        let delay_0_ms = (lag_0.moving_ms >= 2_000).then_some(lag_0.ms);
        let delay_h_ms = lag(&grids[a], &grids[b], true)
            .filter(|l| l.moving_ms >= 2_000)
            .map(|l| l.ms);
        let transform = delay_0_ms.and_then(|delay| spatial_fit(&grids[a], &grids[b], delay));
        analysis.pairs.push(PairAnalysis {
            openut_device: devices[a].device,
            other_device: devices[b].device,
            correlation: lag_0.correlation,
            delay_0_ms,
            delay_h_ms,
            insufficient_motion: delay_0_ms.is_none(),
            spatial: transform.as_ref().map(|t| t.stats),
            separation: transform
                .as_ref()
                .and_then(|t| separation(&grids[a], &grids[b], t)),
        });
    }
    analysis.unpaired = devices
        .iter()
        .zip(paired)
        .filter_map(|(d, paired)| (!paired).then_some(d.device))
        .collect();
    analysis
}
