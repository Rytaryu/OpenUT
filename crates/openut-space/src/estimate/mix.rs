//! Experimental loss predictors and their coordinate-free uncertainty.
use std::collections::{BTreeMap, VecDeque};

use super::model::{self, JointMix};
use super::ridge::{self, Frame};
use super::{Params, Reference, ReferenceId, TrackerSample, finite, seconds};
use crate::{Quat, Vec3};

/// Coordinate-free values for the mixture actually used by the last output.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MixDiagnostics {
    pub leverage: f64,
    pub hold_weight: f64,
    /// The fitted leg RMS, floored at 1 cm, only when used.
    pub leg_sigma_m: Option<f64>,
    pub leg_weight: Option<f64>,
}

/// Uncertainty of the prediction used for the last prepared loss pose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LossDiagnostics {
    pub hold_weight: f64,
    pub leverage: Option<f64>,
    pub sigma_m: Option<f64>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Anchor {
    pub(super) at_us: u64,
    pub(super) position: Vec3,
    pub(super) rotation: Quat,
    pub(super) hmd: Vec3,
}
impl Anchor {
    pub(super) fn new(sample: &TrackerSample, position: Vec3, hmd: Vec3) -> Option<Self> {
        (finite(position) && finite(hmd)).then_some(Self {
            at_us: sample.at_us,
            position,
            rotation: sample.rotation.normalized()?,
            hmd,
        })
    }
}

#[derive(Clone, Debug)]
pub(super) struct Active {
    pub(super) joint: Option<(ReferenceId, JointMix)>,
    pub(super) anchor: Option<Anchor>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct State {
    // Only samples accepted by the actual ridge learner reach this ring.
    samples: VecDeque<Anchor>,
    bucket: Option<u64>,
    gram: [f64; 3],
    rhs: [f64; 2],
    coefficients: [f64; 2],
    last_us: Option<u64>,
    pub(super) pairs: u64,
    mean: Vec3,
    mean_weight: f64,
    mean_us: Option<u64>,
    rigid_m2: f64,
    pub(super) enabled: bool,
    pub(super) torso: bool,
    pub(super) anchor: Option<Anchor>,
    pub(super) sent: VecDeque<(u64, Option<Anchor>)>,
    pub(super) active: Option<Active>,
    pub(super) diagnostics: Option<MixDiagnostics>,
    pub(super) loss_diagnostics: Option<LossDiagnostics>,
}
impl State {
    pub(super) fn ready(&self) -> bool {
        self.pairs >= 300
    }
    pub(super) fn learn(&mut self, sample: &TrackerSample, hmd: Vec3, params: &Params) {
        let Some(now) = Anchor::new(sample, sample.position, hmd) else {
            return;
        };
        let body = now.rotation.conjugate().rotate(now.position - now.hmd);
        let decay = self.mean_us.map_or(1.0, |last| {
            (-seconds(now.at_us.saturating_sub(last)) / params.ridge_tau_s).exp()
        });
        let old_mean = (params.ood_mix == 1.0 && self.mean_weight > 0.0)
            .then(|| self.mean * self.mean_weight.recip());
        self.mean = self.mean * decay + body;
        self.mean_weight = self.mean_weight * decay + 1.0;
        self.mean_us = Some(now.at_us);
        if let Some(old_mean) = old_mean {
            // Sum the three centered coordinate variances with the same
            // forgetting weights as the rigid predictor's mean.
            let mean = self.mean * self.mean_weight.recip();
            self.rigid_m2 = self.rigid_m2 * decay + (body - old_mean).dot(body - mean);
        }
        let bucket = sample.at_us / 500_000;
        if self.bucket.is_some_and(|old| bucket <= old) {
            return;
        }
        self.bucket = Some(bucket);
        for lag in [3_000_000, 30_000_000] {
            let Some(target) = now.at_us.checked_sub(lag) else {
                continue;
            };
            if let Some(old) = self.samples.iter().rev().find(|old| old.at_us <= target)
                && target.saturating_sub(old.at_us) < 500_000
            {
                let x = [
                    rotation_square(old.rotation, now.rotation),
                    square(now.hmd - old.hmd),
                ];
                self.observe_pair(
                    x,
                    square(now.position - old.position),
                    now.at_us,
                    params.ridge_tau_s,
                );
            }
        }
        // Compare before pruning: the sample exactly 30 seconds old is needed.
        while self
            .samples
            .front()
            .is_some_and(|old| now.at_us.saturating_sub(old.at_us) >= 30_000_000)
        {
            self.samples.pop_front();
        }
        self.samples.push_back(now);
    }
    fn observe_pair(&mut self, x: [f64; 2], y: f64, at_us: u64, tau: f64) {
        if !x.into_iter().chain([y]).all(|v| v.is_finite() && v >= 0.0) {
            return;
        }
        let decay = self.last_us.map_or(1.0, |last| {
            (-seconds(at_us.saturating_sub(last)) / tau).exp()
        });
        self.gram = [
            self.gram[0] * decay + x[0] * x[0],
            self.gram[1] * decay + x[0] * x[1],
            self.gram[2] * decay + x[1] * x[1],
        ];
        for (rhs, x) in self.rhs.iter_mut().zip(x) {
            *rhs = *rhs * decay + x * y;
        }
        self.last_us = Some(at_us);
        self.pairs = self.pairs.saturating_add(1);
        self.coefficients = nnls(self.gram, self.rhs);
    }
    pub(super) fn holding_variance(
        &self,
        sample: &TrackerSample,
        refs: &BTreeMap<ReferenceId, Reference>,
    ) -> Option<f64> {
        if !self.ready() {
            return None;
        }
        let anchor = self.anchor?;
        let hmd = refs.get(&ReferenceId::Hmd)?;
        let variance = hold_variance(
            self.coefficients,
            anchor,
            sample.rotation.normalized()?,
            hmd.position,
        );
        (variance.is_finite() && variance >= 0.0).then_some(variance)
    }
    fn rigid_variance(&self) -> f64 {
        let variance = self.rigid_m2 / self.mean_weight;
        if variance.is_finite() {
            variance.max(0.01_f64.powi(2))
        } else {
            f64::NAN
        }
    }
    pub(super) fn remember(
        &mut self,
        sample: &TrackerSample,
        position: Vec3,
        hmd: Option<Vec3>,
        params: &Params,
    ) {
        let window = (params.runaway_back_s * 1_000_000.0) as u64;
        while self
            .sent
            .front()
            .is_some_and(|(at, _)| sample.at_us.saturating_sub(*at) > window)
        {
            self.sent.pop_front();
        }
        if self
            .sent
            .back()
            .is_none_or(|(at, _)| *at / 100_000 < sample.at_us / 100_000)
        {
            self.sent.push_back((
                sample.at_us,
                hmd.and_then(|hmd| Anchor::new(sample, position, hmd)),
            ));
        }
    }
    pub(super) fn runaway_anchor(&mut self, at_us: u64, params: &Params) {
        let window = (params.runaway_back_s * 1_000_000.0) as u64;
        // Select the sent timestamp before inspecting its metadata. A missing
        // HMD at the return target must not silently select a different target.
        self.anchor = (window > 0)
            .then(|| {
                self.sent
                    .iter()
                    .find(|(at, _)| at_us.saturating_sub(*at) <= window)
                    .and_then(|(_, anchor)| *anchor)
            })
            .flatten();
        self.active = None;
    }
    pub(super) fn predict(
        &self,
        active: &Active,
        model: &ridge::Frozen,
        frame: &Frame,
        sample: &TrackerSample,
        refs: &BTreeMap<ReferenceId, Reference>,
        params: &Params,
    ) -> Option<Prediction> {
        let p_r = model.predict(frame)?;
        let leverage = model.leverage(frame)?;
        let rotation = sample.rotation.normalized()?;
        let joint = active.joint.as_ref().and_then(|(id, joint)| {
            let reference = refs.get(id)?;
            let p = model::predict(joint.theta, reference, rotation);
            let l = if params.mix_joint == 1.0 {
                joint.leverage(reference, rotation)?
            } else {
                1.0
            };
            finite(p).then_some((
                p,
                joint.sigma * joint.sigma * (1.0 + params.mix_gain * (l - 1.0).max(0.0)),
            ))
        });
        if params.ood_mix == 1.0 {
            let rigid = (self.torso && self.mean_weight > 0.0)
                .then(|| {
                    refs.get(&ReferenceId::Hmd).map(|hmd| {
                        hmd.position + rotation.rotate(self.mean * self.mean_weight.recip())
                    })
                })
                .flatten();
            let fallback = rigid
                .or(joint.map(|(p, _)| p))
                .or(active.anchor.map(|a| a.position));
            let hold = rigid.is_none() && joint.is_none() && active.anchor.is_some();
            let v = model.excess(frame, params)?;
            let lambda = if fallback.is_some() {
                range_weight(v, params.mix_range)
            } else {
                0.0
            };
            let position = p_r * (1.0 - lambda) + fallback.unwrap_or(p_r) * lambda;
            let var_r = model
                .variance_at_leverage(frame, leverage, params)
                .unwrap_or(f64::NAN);
            let var_f = if rigid.is_some() {
                self.rigid_variance()
            } else if joint.is_some() {
                active
                    .joint
                    .as_ref()
                    .and_then(|(id, joint)| joint.variance(refs.get(id)?, rotation, params))
                    .unwrap_or(f64::NAN)
            } else if let Some(anchor) = active.anchor {
                refs.get(&ReferenceId::Hmd).map_or(var_r, |hmd| {
                    hold_variance(self.coefficients, anchor, rotation, hmd.position)
                })
            } else {
                var_r
            };
            return finite(position).then_some(Prediction {
                position,
                variance: interpolated_variance(var_r, var_f, p_r, fallback.unwrap_or(p_r), lambda),
                diagnostics: MixDiagnostics {
                    leverage,
                    hold_weight: if hold { lambda } else { 0.0 },
                    leg_sigma_m: None,
                    leg_weight: None,
                },
            });
        }
        let var_r = if params.torso_est == 1.0 {
            model.variance_at_leverage(frame, leverage, params)?
        } else {
            ridge_variance(model.sigma, leverage, params.mix_gain)
        };
        let exclude_hold = params.mix_hold == 0.0 && joint.is_some();
        let hold = if exclude_hold {
            None
        } else {
            active
                .anchor
                .zip(refs.get(&ReferenceId::Hmd))
                .map(|(anchor, hmd)| {
                    let k = self.coefficients;
                    let variance = hold_variance(k, anchor, rotation, hmd.position);
                    (anchor.position, variance)
                })
        };
        let mut prediction = precision(
            p_r,
            var_r,
            hold,
            (params.mix_joint == 1.0).then_some(joint).flatten(),
            leverage,
        )?;
        if exclude_hold {
            prediction.diagnostics.hold_weight = 0.0;
        }
        Some(prediction)
    }
}

pub(super) struct Prediction {
    pub(super) position: Vec3,
    pub(super) variance: f64,
    pub(super) diagnostics: MixDiagnostics,
}

impl Prediction {
    pub(super) fn single(position: Vec3, variance: f64, leverage: f64) -> Option<Self> {
        (finite(position) && variance.is_finite() && variance >= 0.0).then_some(Self {
            position,
            variance,
            diagnostics: MixDiagnostics {
                leverage,
                hold_weight: 0.0,
                leg_sigma_m: None,
                leg_weight: None,
            },
        })
    }

    pub(super) fn blend_leg(&mut self, blend: super::leg::Blend) -> bool {
        self.position = blend.position;
        self.variance = blend.variance;
        self.diagnostics.hold_weight *= 1.0 - blend.weight;
        self.diagnostics.leg_sigma_m = Some(blend.sigma);
        self.diagnostics.leg_weight = Some(blend.weight);
        blend.reconnect
    }
}

fn interpolated_variance(var_r: f64, var_f: f64, p_r: Vec3, p_f: Vec3, lambda: f64) -> f64 {
    if lambda == 0.0 {
        return var_r;
    }
    if lambda == 1.0 {
        return var_f;
    }
    (1.0 - lambda) * var_r + lambda * var_f + lambda * (1.0 - lambda) * square(p_r - p_f)
}

fn range_weight(excess: f64, range: f64) -> f64 {
    excess / (excess + range)
}
fn ridge_variance(sigma: f64, leverage: f64, gain: f64) -> f64 {
    sigma.max(0.01).powi(2) * (1.0 + gain * (leverage - 1.0).max(0.0))
}
fn hold_variance(k: [f64; 2], anchor: Anchor, rotation: Quat, hmd: Vec3) -> f64 {
    k[0] * rotation_square(anchor.rotation, rotation) + k[1] * square(hmd - anchor.hmd) + 0.0001
}
fn square(value: Vec3) -> f64 {
    value.dot(value)
}
fn rotation_square(a: Quat, b: Quat) -> f64 {
    let dot = (a.w * b.w + a.x * b.x + a.y * b.y + a.z * b.z)
        .abs()
        .min(1.0);
    4.0 * (1.0 - dot * dot).max(0.0)
}

/// Nonnegative two-variable least squares. A boundary solution re-solves the
/// other coefficient; clipping an unconstrained solution is not equivalent.
fn nnls(a: [f64; 3], b: [f64; 2]) -> [f64; 2] {
    let det = a[0] * a[2] - a[1] * a[1];
    if det > 0.0 {
        let x = [
            (b[0] * a[2] - b[1] * a[1]) / det,
            (b[1] * a[0] - b[0] * a[1]) / det,
        ];
        if x.into_iter().all(|v| v.is_finite() && v >= 0.0) {
            return x;
        }
    }
    let one = if a[0] > 0.0 {
        (b[0] / a[0]).max(0.0)
    } else {
        0.0
    };
    let two = if a[2] > 0.0 {
        (b[1] / a[2]).max(0.0)
    } else {
        0.0
    };
    if b[0] * one >= b[1] * two {
        [one, 0.0]
    } else {
        [0.0, two]
    }
}

fn precision(
    p_r: Vec3,
    var_r: f64,
    hold: Option<(Vec3, f64)>,
    joint: Option<(Vec3, f64)>,
    leverage: f64,
) -> Option<Prediction> {
    // Only the optional joint can have zero variance. This is the unique
    // inverse-variance limit, not an extra floor or selection rule.
    if let Some((position, variance)) = joint
        && variance == 0.0
    {
        return finite(position).then_some(Prediction {
            position,
            variance: 0.0,
            diagnostics: MixDiagnostics {
                leverage,
                hold_weight: 0.0,
                leg_sigma_m: None,
                leg_weight: None,
            },
        });
    }
    if !var_r.is_finite() || var_r <= 0.0 {
        return None;
    }
    let terms = [
        Some((p_r, var_r, false)),
        hold.map(|(p, v)| (p, v, true)),
        joint.map(|(p, v)| (p, v, false)),
    ];
    if terms
        .iter()
        .flatten()
        .any(|(p, v, _)| !finite(*p) || !v.is_finite() || *v <= 0.0)
    {
        return None;
    }
    // Scaling by the smallest variance avoids overflowing reciprocals.
    let scale = terms
        .iter()
        .flatten()
        .map(|(_, v, _)| *v)
        .fold(f64::INFINITY, f64::min);
    let sum = terms
        .iter()
        .flatten()
        .map(|(_, v, _)| scale / v)
        .sum::<f64>();
    let position = terms
        .iter()
        .flatten()
        .fold(Vec3::ZERO, |p, (q, v, _)| p + *q * ((scale / v) / sum));
    let hold_weight = terms
        .iter()
        .flatten()
        .filter(|(_, _, hold)| *hold)
        .map(|(_, v, _)| (scale / v) / sum)
        .sum();
    finite(position).then_some(Prediction {
        position,
        variance: scale / sum,
        diagnostics: MixDiagnostics {
            leverage,
            hold_weight,
            leg_sigma_m: None,
            leg_weight: None,
        },
    })
}

#[cfg(test)]
mod tests;
