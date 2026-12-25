//! Poses for a tracker that went to standby during a loss and sends nothing.
//!
//! Only the offline evaluation builds a `Standby` (`motion eval --long`,
//! `standby_s`). The runtime still invalidates a tracker that switched off.

use std::collections::BTreeMap;

use super::super::ridge::{HIP_MASK, OthersModel, horizontal};
use super::super::{Gate, Offset, Params, Reference, ReferenceId, TrackerSample, seconds};
use super::{Estimator, available, bounded, guarded};
use crate::{Mat3, Quat, Vec3};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StandbyMethod {
    /// Stays at the last pose.
    #[default]
    Hold,
    /// Moves and turns with the HMD over the floor.
    Follow,
    /// Predicts from the HMD and the other trackers by ridge regression.
    Ridge,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StandbyPose {
    pub position: Vec3,
    pub rotation: Quat,
    /// Nothing gave a new pose, so this is the previous one.
    pub held: bool,
}

/// The first usable HMD pose, and the tracker's pose at that time.
#[derive(Clone, Copy, Debug)]
struct Anchor {
    hmd: Vec3,
    yaw: Mat3,
    position: Vec3,
    rotation: Quat,
}

/// The subset in use, with the differences that remain from the pose before it.
#[derive(Clone, Copy, Debug)]
struct Connection {
    mask: u8,
    at_us: u64,
    position: Offset,
    /// A rotation vector, so that it shrinks exactly like the position does.
    rotation: Offset,
}

#[derive(Clone, Debug)]
pub struct Standby {
    dev: u32,
    method: StandbyMethod,
    torso: bool,
    at_us: u64,
    position: Vec3,
    rotation: Quat,
    anchor: Option<Anchor>,
    /// Learning has ended, so each subset is solved only once.
    models: BTreeMap<u8, Option<OthersModel>>,
    connection: Option<Connection>,
}

impl Standby {
    /// Continues from the last pose given for the tracker. `torso` lets
    /// `Follow` change the height together with the HMD.
    pub fn new(
        dev: u32,
        method: StandbyMethod,
        torso: bool,
        at_us: u64,
        position: Vec3,
        rotation: Quat,
    ) -> Self {
        Self {
            dev,
            method,
            torso,
            at_us,
            position,
            rotation: rotation.normalized().unwrap_or(Quat::IDENTITY),
            anchor: None,
            models: BTreeMap::new(),
            connection: None,
        }
    }

    /// `estimator` is the one that saw the tracker until standby. It must keep
    /// receiving the other trackers, and nothing more from this one.
    pub fn step(
        &mut self,
        estimator: &mut Estimator,
        references: &[Reference],
        at_us: u64,
    ) -> StandbyPose {
        let (refs, _) = available(references, at_us, self.dev, &estimator.params);
        let pose = match self.method {
            StandbyMethod::Hold => None,
            StandbyMethod::Follow => refs.get(&ReferenceId::Hmd).and_then(|hmd| self.follow(hmd)),
            StandbyMethod::Ridge => {
                let pose = self.ridge(estimator, &refs, at_us);
                if pose.is_none() {
                    self.connection = None;
                }
                pose
            }
        };
        if let Some((position, rotation)) = pose {
            self.position = position;
            self.rotation = rotation;
        }
        self.at_us = at_us;
        StandbyPose {
            position: self.position,
            rotation: self.rotation,
            held: pose.is_none(),
        }
    }

    fn follow(&mut self, hmd: &Reference) -> Option<(Vec3, Quat)> {
        let yaw = horizontal(hmd)?;
        let anchor = *self.anchor.get_or_insert(Anchor {
            hmd: hmd.position,
            yaw,
            position: self.position,
            rotation: self.rotation,
        });
        let turn = yaw * anchor.yaw.transpose();
        let mut position = hmd.position + turn * (anchor.position - anchor.hmd);
        position.y = anchor.position.y;
        if self.torso {
            position.y += hmd.position.y - anchor.hmd.y;
        }
        let rotation = Quat::from_matrix(turn)? * anchor.rotation;
        Some((position, rotation.normalized()?))
    }

    fn ridge(
        &mut self,
        estimator: &mut Estimator,
        refs: &BTreeMap<ReferenceId, Reference>,
        at_us: u64,
    ) -> Option<(Vec3, Quat)> {
        if !estimator.calibrated {
            return None;
        }
        // `prepare` lowers the floor from the same references during a loss.
        for reference in refs.values() {
            if matches!(
                reference.id,
                ReferenceId::Left | ReferenceId::Right | ReferenceId::Tracker(_)
            ) {
                estimator.observe_floor(reference.position.y);
            }
        }
        let mut refs = guarded(refs, &estimator.guards, at_us);
        estimator.drop_distrusted(&mut refs, at_us);
        let floor = estimator.floor_for(self.dev);
        let hmd = refs.get(&ReferenceId::Hmd)?.position;
        let params = &estimator.params;
        let ridge = estimator.trackers.get_mut(&self.dev)?.ridge.as_mut()?;
        // No rotation arrives. The models used here do not read this one.
        let unposed = TrackerSample {
            dev: self.dev,
            at_us,
            status: 4,
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            velocity: Vec3::ZERO,
            state: 2,
        };
        let frame = ridge.frame(&unposed, &refs, params)?;
        let usable = ridge.usable_masks(&frame, estimator.gate == Gate::Turn, params);
        let best = *usable.first()?;
        for &mask in &usable {
            self.models
                .entry(mask)
                .or_insert_with(|| ridge.others_model(mask, params));
        }
        let models = &self.models;
        let in_range = |mask: u8| {
            let model = models.get(&mask).and_then(Option::as_ref);
            model.filter(|model| model.in_range(&frame, params))
        };
        // As during a loss: only a subset with more references replaces the one
        // in use, and only when the inputs are in its range.
        let current = self
            .connection
            .filter(|current| usable.contains(&current.mask) && in_range(current.mask).is_some());
        let size = |mask: u8| ((mask & !HIP_MASK).count_ones(), mask & HIP_MASK != 0);
        let mask = match current {
            Some(current) if size(best) <= size(current.mask) || in_range(best).is_none() => {
                current.mask
            }
            _ => best,
        };
        let model = in_range(mask)?;
        let (predicted, turned) = model.predict(&frame)?;
        let turned = Quat::from_matrix(turned)?;
        let dt = seconds(at_us.saturating_sub(self.at_us));
        let (position, rotation) = match current.filter(|current| current.mask == mask) {
            Some(current) => {
                let elapsed = seconds(at_us.saturating_sub(current.at_us));
                let params = Params {
                    offset_tau_s: params.ridge_offset_tau_s,
                    ..params.clone()
                };
                (
                    predicted + current.position.value(elapsed, &params),
                    from_vector(current.rotation.value(elapsed, &params)) * turned,
                )
            }
            None => {
                self.connection = Some(Connection {
                    mask,
                    at_us,
                    position: Offset::new(self.position - predicted, model.sigma, params),
                    rotation: Offset {
                        initial: to_vector(self.rotation * turned.conjugate()),
                        fixing: false,
                    },
                });
                (self.position, self.rotation)
            }
        };
        let (position, _) = bounded(position, Some(hmd), floor, Some(self.position), dt, params);
        Some((position, rotation.normalized()?)).filter(|(position, _)| super::finite(*position))
    }
}

/// The shorter rotation as its axis times its angle in radians.
fn to_vector(rotation: Quat) -> Vec3 {
    let sign = if rotation.w < 0.0 { -1.0 } else { 1.0 };
    let half = Vec3::new(rotation.x, rotation.y, rotation.z) * sign;
    let sine = half.norm();
    if sine == 0.0 {
        return Vec3::ZERO;
    }
    half * (2.0 * sine.atan2(rotation.w * sign) / sine)
}

fn from_vector(vector: Vec3) -> Quat {
    let angle = vector.norm();
    if angle == 0.0 {
        return Quat::IDENTITY;
    }
    let (sine, cosine) = (angle * 0.5).sin_cos();
    let axis = vector * (sine / angle);
    Quat::new(cosine, axis.x, axis.y, axis.z)
}

#[cfg(test)]
#[path = "standby_tests.rs"]
mod tests;
