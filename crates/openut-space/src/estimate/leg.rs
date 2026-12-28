//! Session-local thigh and shin geometry. Samples and fits never leave the estimator.
use std::collections::{BTreeMap, VecDeque};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

use super::{FitBaseline, Part, Reference, TrackerSample, finite, prior::height_bin, ridge};
use crate::{Quat, Vec3};

const PER_BIN: usize = 8;
const SAMPLE_CAP: usize = 512;
const FIT_PERIOD_US: u64 = 60_000_000;
const FIT_STEPS: u8 = 24;
const HUBER_M: f64 = 0.05;
const DIMENSIONS: usize = 9; // The unit hinge axis has two free components.
const STEPS: usize = 72;
const STEP: f64 = TAU / STEPS as f64;
const SWITCH_GAIN: f64 = 1.0;
const SWITCH_US: u64 = 500_000;
const AXES: [Vec3; 3] = [
    Vec3::new(1.0, 0.0, 0.0),
    Vec3::new(0.0, 1.0, 0.0),
    Vec3::new(0.0, 0.0, 1.0),
];
type Bin = [i8; 4];

#[derive(Clone, Copy, Debug)]
pub(super) struct Torso {
    position: Vec3,
    rotation: Quat,
    variance: f64,
}

impl From<&Reference> for Torso {
    fn from(reference: &Reference) -> Self {
        Self {
            position: reference.position,
            rotation: reference.rotation,
            variance: 0.0,
        }
    }
}

impl From<ridge::EstimatedTorso> for Torso {
    fn from(torso: ridge::EstimatedTorso) -> Self {
        Self {
            position: torso.position,
            rotation: torso.rotation,
            variance: torso.variance,
        }
    }
}

/// Standing axes in the two trackers' local frames.
#[derive(Clone, Copy, Debug)]
pub(super) struct Baselines {
    torso_up: Vec3,
    torso_forward: Vec3,
    foot_up: Vec3,
    foot_forward: Vec3,
    torso_above_foot: f64,
    side: f64,
}

impl Baselines {
    pub(super) fn new(part: Part, foot: &FitBaseline, torso: &FitBaseline) -> Option<Self> {
        let side = match part {
            Part::Left => -1.0,
            Part::Right => 1.0,
            Part::Torso => return None,
        };
        Some(Self {
            torso_up: torso.up,
            torso_forward: horizontal(torso.up, torso.forward)?,
            foot_up: foot.up,
            foot_forward: horizontal(foot.up, foot.forward)?,
            torso_above_foot: torso.height_m - foot.height_m,
            side,
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct Sample {
    at_us: u64,
    foot_rotation: Quat,
    torso_rotation: Quat,
    separation: Vec3,
}

#[derive(Clone, Debug, Default)]
struct Samples {
    bins: BTreeMap<Bin, VecDeque<Sample>>,
    count: usize,
}

impl Samples {
    fn push(&mut self, bin: Bin, sample: Sample) {
        if let Some(samples) = self.bins.get_mut(&bin)
            && samples.len() == PER_BIN
        {
            samples.pop_front();
            samples.push_back(sample);
            return;
        }
        if self.count == SAMPLE_CAP
            && let Some(oldest) = self
                .bins
                .iter()
                .filter_map(|(&key, samples)| Some((samples.front()?.at_us, key)))
                .min()
                .map(|(_, key)| key)
            && let Some(samples) = self.bins.get_mut(&oldest)
        {
            samples.pop_front();
            if samples.is_empty() {
                self.bins.remove(&oldest);
            }
            self.count -= 1;
        }
        self.bins.entry(bin).or_default().push_back(sample);
        self.count += 1;
    }

    fn ready(&self) -> bool {
        self.count >= 100 && self.bins.len() >= 5
    }

    fn iter(&self) -> impl Iterator<Item = Sample> + '_ {
        self.bins.values().flatten().copied()
    }
}

#[derive(Clone, Copy, Debug)]
struct Model {
    hip: Vec3,
    shin: Vec3,
    hinge: Vec3,
    thigh: f64,
}

impl Model {
    fn initial(baselines: Baselines) -> Self {
        let torso_right = baselines.torso_forward.cross(baselines.torso_up);
        Self {
            hip: torso_right * (0.10 * baselines.side)
                + baselines.torso_up * (0.86 - baselines.torso_above_foot).clamp(-0.7, 0.2),
            shin: baselines.foot_up * -0.43,
            hinge: baselines.foot_forward.cross(baselines.foot_up),
            thigh: 0.43,
        }
    }

    fn residual(self, sample: Sample) -> (Vec3, Vec3, [f64; 2]) {
        let thigh = sample.separation
            - sample.foot_rotation.rotate(self.shin)
            - sample.torso_rotation.rotate(self.hip);
        let axis = sample.foot_rotation.rotate(self.hinge);
        (thigh, axis, [thigh.norm() - self.thigh, thigh.dot(axis)])
    }

    /// One damped Gauss–Newton iteration. Retraction onto the unit sphere
    /// keeps the axis normalized without fitting an unobservable third component.
    fn iterate(self, samples: &Samples, damping: f64) -> Option<(Self, f64)> {
        let (e1, e2) = perpendicular(self.hinge, AXES[1])?;
        let mut gram = [0.0; DIMENSIONS * (DIMENSIONS + 1) / 2];
        let mut rhs = [[0.0]; DIMENSIONS];
        let mut initial_cost = 0.0;
        for sample in samples.iter() {
            let (d, hinge, residuals) = self.residual(sample);
            let norm = unit(d).unwrap_or(Vec3::ZERO);
            let torso = sample.torso_rotation.conjugate();
            let foot = sample.foot_rotation.conjugate();
            let a = torso.rotate(norm) * -1.0;
            let b = foot.rotate(norm) * -1.0;
            let c = torso.rotate(hinge) * -1.0;
            let local_d = foot.rotate(d);
            let rows = [
                [a.x, a.y, a.z, b.x, b.y, b.z, 0.0, 0.0, -1.0],
                [
                    c.x,
                    c.y,
                    c.z,
                    -self.hinge.x,
                    -self.hinge.y,
                    -self.hinge.z,
                    local_d.dot(e1),
                    local_d.dot(e2),
                    0.0,
                ],
            ];
            for (r, j) in residuals.into_iter().zip(rows) {
                initial_cost += robust_loss(r);
                let weight = (HUBER_M / r.abs()).min(1.0);
                for i in 0..DIMENSIONS {
                    rhs[i][0] -= weight * j[i] * r;
                    for k in 0..=i {
                        gram[i * (i + 1) / 2 + k] += weight * j[i] * j[k];
                    }
                }
            }
        }
        for i in 0..DIMENSIONS {
            let diag = &mut gram[i * (i + 1) / 2 + i];
            *diag += damping * diag.max(1.0);
        }
        let d = ridge::solve(&gram, &rhs)?;
        let next = Self {
            hip: self.hip + Vec3::new(d[0][0], d[1][0], d[2][0]),
            shin: self.shin + Vec3::new(d[3][0], d[4][0], d[5][0]),
            hinge: unit(self.hinge + e1 * d[6][0] + e2 * d[7][0])?,
            thigh: self.thigh + d[8][0],
        };
        let cost = samples
            .iter()
            .flat_map(|sample| next.residual(sample).2)
            .map(robust_loss)
            .sum::<f64>();
        let improvement = initial_cost - cost;
        improvement.is_finite().then_some((next, improvement))
    }

    fn rms(self, samples: &Samples) -> f64 {
        (samples
            .iter()
            .flat_map(|sample| self.residual(sample).2)
            .map(|r| r * r)
            .sum::<f64>()
            / (2 * samples.count) as f64)
            .sqrt()
    }
}

fn robust_loss(r: f64) -> f64 {
    let a = r.abs();
    if a <= HUBER_M {
        0.5 * r * r
    } else {
        HUBER_M * (a - 0.5 * HUBER_M)
    }
}

fn unit(v: Vec3) -> Option<Vec3> {
    let norm = v.norm();
    (norm.is_finite() && norm > 1e-10).then(|| v * norm.recip())
}

fn horizontal(up: Vec3, direction: Vec3) -> Option<Vec3> {
    unit(direction - up * up.dot(direction))
}

fn perpendicular(axis: Vec3, preferred: Vec3) -> Option<(Vec3, Vec3)> {
    let first = horizontal(axis, preferred)
        .or_else(|| AXES.into_iter().find_map(|v| horizontal(axis, v)))?;
    Some((first, axis.cross(first)))
}

#[derive(Clone, Copy, Debug)]
struct Fitted {
    model: Model,
    rms: f64,
}

#[derive(Clone, Debug, Default)]
pub(super) struct State {
    samples: Samples,
    fitted: Option<Fitted>,
    iterating: Option<(Model, f64, u8)>,
    next_fit_at: Option<u64>,
    branch: Branch,
    applied: bool,
    refitted_at: Option<u64>,
}

impl State {
    pub(super) fn refit(&mut self, at_us: u64) {
        *self = Self {
            refitted_at: Some(at_us),
            ..Self::default()
        };
    }

    pub(super) fn observe(
        &mut self,
        foot: &TrackerSample,
        torso: &Reference,
        hmd_y: f64,
        baselines: Baselines,
        solve_budget: bool,
    ) {
        if self.refitted_at == Some(foot.at_us) {
            return;
        }
        let (Some(foot_rotation), Some(torso_rotation)) =
            (foot.rotation.normalized(), torso.rotation.normalized())
        else {
            return;
        };
        let shin = torso_rotation
            .conjugate()
            .rotate(foot_rotation.rotate(baselines.foot_up));
        let bin = [
            height_bin(hmd_y) as i8,
            (shin.x / 0.4).floor() as i8,
            (shin.y / 0.4).floor() as i8,
            (shin.z / 0.4).floor() as i8,
        ];
        let separation = foot.position - torso.position;
        if !finite(separation) || !hmd_y.is_finite() {
            return;
        }
        self.samples.push(
            bin,
            Sample {
                at_us: foot.at_us,
                foot_rotation,
                torso_rotation,
                separation,
            },
        );
        let next = *self
            .next_fit_at
            .get_or_insert_with(|| foot.at_us.saturating_add(FIT_PERIOD_US));
        if !self.samples.ready() || !solve_budget {
            return;
        }
        if self.iterating.is_none() && foot.at_us >= next {
            let initial = self
                .fitted
                .map_or_else(|| Model::initial(baselines), |fitted| fitted.model);
            self.iterating = Some((initial, 0.001, FIT_STEPS));
            self.next_fit_at = Some(foot.at_us.saturating_add(FIT_PERIOD_US));
        }
        if let Some((mut model, mut damping, steps)) = self.iterating.take() {
            let mut done = steps <= 1;
            if let Some((next, improvement)) = model.iterate(&self.samples, damping) {
                if improvement >= 0.0 {
                    model = next;
                    damping = (damping / 3.0).max(1e-9);
                    done |= improvement < 1e-13;
                } else {
                    damping *= 10.0;
                }
            } else {
                done = true;
            }
            if done {
                let rms = model.rms(&self.samples);
                self.fitted = rms.is_finite().then_some(Fitted { model, rms });
            } else {
                self.iterating = Some((model, damping, steps - 1));
            }
        }
    }

    pub(super) fn blend(
        &mut self,
        sample: &TrackerSample,
        torso: Torso,
        baselines: Baselines,
        position: Vec3,
        variance: f64,
    ) -> Option<Blend> {
        let Fitted { model, rms } = self.fitted?;
        let sigma = rms.max(0.01);
        let leg_variance = sigma * sigma + torso.variance;
        let sum_variance = variance + leg_variance;
        if !(0.2..=0.6).contains(&model.thigh)
            || !self.samples.ready()
            || !variance.is_finite()
            || variance <= 0.0
            || !sum_variance.is_finite()
            || torso.variance < 0.0
        {
            return None;
        }
        let circle = Circle::new(model, sample.rotation, torso, baselines)?;
        let (angle, switched) = self.branch.choose(sample.at_us, |angle| {
            circle.cost(angle, position, sum_variance)
        })?;
        let weight = variance / sum_variance;
        let combined = position * (1.0 - weight) + circle.point(angle) * weight;
        if !finite(combined) {
            return None;
        }
        let first = !std::mem::replace(&mut self.applied, true);
        Some(Blend {
            position: combined,
            variance: leg_variance * weight,
            sigma,
            weight,
            reconnect: switched || first,
        })
    }

    pub(super) fn interrupt(&mut self) {
        self.branch.pending = None;
    }

    pub(super) fn pause(&mut self) -> bool {
        self.branch = Branch::default();
        std::mem::take(&mut self.applied)
    }
}

pub(super) struct Blend {
    pub(super) position: Vec3,
    pub(super) variance: f64,
    pub(super) sigma: f64,
    pub(super) weight: f64,
    pub(super) reconnect: bool,
}

#[derive(Clone, Copy)]
struct Circle {
    hip: Vec3,
    shin: Vec3,
    first: Vec3,
    second: Vec3,
    up: Vec3,
    forward: Vec3,
}

impl Circle {
    fn new(model: Model, foot: Quat, torso: Torso, baselines: Baselines) -> Option<Self> {
        let foot = foot.normalized()?;
        let torso_rotation = torso.rotation.normalized()?;
        let (first, second) = perpendicular(model.hinge, baselines.foot_up * -1.0)?;
        Some(Self {
            hip: torso.position + torso_rotation.rotate(model.hip),
            shin: foot.rotate(model.shin),
            first: foot.rotate(first) * model.thigh,
            second: foot.rotate(second) * model.thigh,
            up: torso_rotation.rotate(baselines.torso_up),
            forward: torso_rotation.rotate(baselines.torso_forward),
        })
    }

    fn thigh(self, angle: f64) -> Vec3 {
        let (sin, cos) = angle.sin_cos();
        self.first * cos + self.second * sin
    }

    fn point(self, angle: f64) -> Vec3 {
        self.hip + self.shin + self.thigh(angle)
    }

    fn cost(self, angle: f64, position: Vec3, variance: f64) -> f64 {
        let thigh = self.thigh(angle);
        let difference = self.hip + self.shin + thigh - position;
        let degrees = thigh
            .dot(self.forward)
            .atan2(-thigh.dot(self.up))
            .to_degrees();
        let beyond = degrees - degrees.clamp(-30.0, 135.0);
        difference.dot(difference) / variance + (beyond / 10.0).powi(2)
    }
}

fn angle_distance(a: f64, b: f64) -> f64 {
    ((a - b + PI).rem_euclid(TAU) - PI).abs()
}

#[derive(Clone, Copy)]
struct Minimum {
    angle: f64,
    cost: f64,
}

fn refine(mut best: Minimum, cost: &impl Fn(f64) -> f64) -> Minimum {
    let at = |angle| Minimum {
        angle,
        cost: cost(angle),
    };
    let mut lo = best.angle - STEP;
    let mut hi = best.angle + STEP;
    let left = cost(lo);
    let right = cost(hi);
    let curve = left + right - 2.0 * best.cost;
    if curve > 0.0 {
        let interpolated = at(best.angle + (0.5 * (left - right) / curve).clamp(-1.0, 1.0) * STEP);
        if interpolated.cost < best.cost {
            best = interpolated;
        }
    }

    // The hip penalty changes curvature at its limits. Keep the original
    // bracket after interpolation and narrow it to less than 0.02°, reusing
    // one cost per step. A smaller parabola around the last guess can miss.
    const GOLDEN: f64 = 0.618_033_988_749_894_8;
    let mut a = at(hi - GOLDEN * (hi - lo));
    let mut b = at(lo + GOLDEN * (hi - lo));
    for _ in 0..14 {
        if a.cost <= b.cost {
            hi = b.angle;
            b = a;
            a = at(hi - GOLDEN * (hi - lo));
        } else {
            lo = a.angle;
            a = b;
            b = at(lo + GOLDEN * (hi - lo));
        }
    }
    for candidate in [a, b] {
        if candidate.cost < best.cost {
            best = candidate;
        }
    }
    best
}

#[derive(Clone, Debug, Default)]
struct Branch {
    last: Option<f64>,
    pending: Option<(f64, u64, u64)>,
}

impl Branch {
    fn choose(&mut self, at_us: u64, cost: impl Fn(f64) -> f64) -> Option<(f64, bool)> {
        let values: [f64; STEPS] = std::array::from_fn(|i| cost(i as f64 * STEP));
        let best_index = (0..STEPS)
            .filter(|&i| values[i].is_finite())
            .min_by(|&i, &j| values[i].total_cmp(&values[j]))?;
        let initial = Minimum {
            angle: best_index as f64 * STEP,
            cost: values[best_index],
        };
        let mut best = refine(initial, &cost);
        let first = best;
        // Follow the nearest local minimum in the foot's own circular frame.
        // The old point is a fallback if its minimum disappears.
        let last = self.last;
        let mut continued = last.map(|angle| Minimum {
            angle,
            cost: cost(angle),
        });
        let mut distance = FRAC_PI_2;
        for i in 0..STEPS {
            let candidate = if i == best_index {
                first
            } else if values[i] <= values[(i + STEPS - 1) % STEPS]
                && values[i] < values[(i + 1) % STEPS]
            {
                refine(
                    Minimum {
                        angle: i as f64 * STEP,
                        cost: values[i],
                    },
                    &cost,
                )
            } else {
                continue;
            };
            if candidate.cost < best.cost {
                best = candidate;
            }
            if let Some(last) = last {
                let gap = angle_distance(last, candidate.angle);
                if gap < distance {
                    distance = gap;
                    continued = Some(candidate);
                }
            }
        }
        let Some(old) = continued.filter(|old| old.angle != best.angle) else {
            self.pending = None;
            self.last = Some(best.angle);
            return Some((best.angle, false));
        };
        if old.cost - best.cost >= SWITCH_GAIN {
            let since = self
                .pending
                .filter(|(angle, _, seen)| {
                    angle_distance(*angle, best.angle) < FRAC_PI_2
                        && at_us.saturating_sub(*seen) < SWITCH_US
                })
                .map_or(at_us, |(_, since, _)| since);
            if at_us.saturating_sub(since) >= SWITCH_US {
                self.pending = None;
                self.last = Some(best.angle);
                return Some((best.angle, true));
            }
            self.pending = Some((best.angle, since, at_us));
        } else {
            self.pending = None;
        }
        self.last = Some(old.angle);
        Some((old.angle, false))
    }
}

#[cfg(test)]
mod tests;
