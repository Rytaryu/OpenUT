//! Analytic, deterministic two-joint leg fixture for LE-10. No random source is
//! used, so there is no seed or platform-dependent random generator to replay.
//! The 60-second cycle is repeated for ten minutes: stand (0..5), walk in
//! place (5..15), walk forward (15..25), sit (25..30), sit still (30..40), rise
//! (40..45), and stand (45..60). A cubic smoothstep connects sitting and rising.
//! Hip-to-knee and knee-to-ankle lengths are both exactly 0.45 m. Walking uses
//! thigh = 25deg*sin(phase), knee = 30deg*(1+sin(phase)); the other leg is half
//! a cycle later. Sitting has horizontal thighs and vertical shins, while the
//! pelvis lowers 0.45 m and pitches backward 10deg. The yaw changes slowly so
//! the full scene also exercises HMD-relative coordinates. Body B changes only
//! the walking knee phase from sin to cos, as specified by LE-15.

use super::{Quat, Reference, ReferenceId, TrackerSample, Vec3};

pub const WAIST: u32 = 1;
pub const LEFT_ANKLE: u32 = 2;
pub const RIGHT_ANKLE: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyKind {
    A,
    #[allow(dead_code)] // Unit tests that reuse only the original fixture.
    B,
}

impl BodyKind {
    #[allow(dead_code)] // The unit-test include does not print comparison tables.
    pub fn name(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
        }
    }
}

#[derive(Clone)]
pub struct Body {
    pub samples: [TrackerSample; 3],
    pub references: Vec<Reference>,
}

impl Body {
    pub fn references_for(&self, dev: u32, unavailable: &[u32]) -> Vec<Reference> {
        self.references
            .iter()
            .copied()
            .filter(|r| match r.id {
                ReferenceId::Tracker(id) => id != dev && !unavailable.contains(&id),
                _ => true,
            })
            .collect()
    }
}

pub fn rx(angle: f64) -> Quat {
    let (s, c) = (angle * 0.5).sin_cos();
    Quat::new(c, s, 0.0, 0.0)
}

fn smooth(u: f64) -> f64 {
    let u = u.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

pub fn body(at_us: u64) -> Body {
    body_kind(at_us, BodyKind::A)
}

pub fn body_kind(at_us: u64, kind: BodyKind) -> Body {
    let t = at_us as f64 / 1e6;
    let cycle = t.rem_euclid(60.0);
    let seated = if cycle < 25.0 {
        0.0
    } else if cycle < 30.0 {
        smooth((cycle - 25.0) / 5.0)
    } else if cycle < 40.0 {
        1.0
    } else {
        1.0 - smooth((cycle - 40.0) / 5.0)
    };
    // A short smooth envelope avoids a jump from standing to walking.
    let walking = smooth((cycle - 5.0) / 1.0) * (1.0 - smooth((cycle - 24.0) / 1.0));
    let yaw = 0.7 * (t * 0.017).sin();
    let facing = Quat::yaw(yaw);
    // +X rotation sends local up toward +Z, the backward direction (-Z is forward).
    let pelvis_rotation = facing * rx(10.0_f64.to_radians() * seated);
    let forward = if cycle <= 15.0 {
        0.0
    } else if cycle < 25.0 {
        (cycle - 15.0) * 0.08
    } else {
        0.8
    };
    // Each forward walk adds 0.8 m; the next cycle continues at that origin.
    let distance = (t / 60.0).floor() * 0.8 + forward;
    let translation = Vec3::new(0.25 * (t * 0.027).sin(), 0.0, -0.008 * t - distance);
    let pelvis = translation + Vec3::new(0.0, 0.95 - 0.45 * seated, 0.0);
    let mut samples = [TrackerSample {
        dev: WAIST,
        at_us,
        status: 2,
        position: pelvis,
        rotation: pelvis_rotation,
        velocity: Vec3::ZERO,
        state: 0,
    }; 3];
    for (index, lateral) in [(1, -0.10), (2, 0.10)] {
        let phase = std::f64::consts::TAU * t * 0.8
            + if index == 1 {
                0.0
            } else {
                std::f64::consts::PI
            };
        let thigh_walk = 25.0_f64.to_radians() * phase.sin();
        let knee_wave = match kind {
            BodyKind::A => phase.sin(),
            BodyKind::B => phase.cos(),
        };
        let knee_walk = 30.0_f64.to_radians() * (1.0 + knee_wave);
        let thigh = walking * thigh_walk + seated * std::f64::consts::FRAC_PI_2;
        let shin = walking * (thigh_walk - knee_walk);
        let hip = pelvis + facing.rotate(Vec3::new(lateral, 0.0, 0.0));
        samples[index] = TrackerSample {
            dev: if index == 1 { LEFT_ANKLE } else { RIGHT_ANKLE },
            position: hip
                + (facing * rx(thigh)).rotate(Vec3::new(0.0, -0.45, 0.0))
                + (facing * rx(shin)).rotate(Vec3::new(0.0, -0.45, 0.0)),
            rotation: facing * rx(shin),
            ..samples[0]
        };
    }
    let mut references = vec![Reference {
        id: ReferenceId::Hmd,
        at_us,
        position: pelvis + pelvis_rotation.rotate(Vec3::new(0.0, 0.72, 0.0)),
        rotation: pelvis_rotation
            * Quat::yaw(0.25 * (t * 0.31).sin())
            * rx(0.15 * (t * 0.23).sin()),
        valid: true,
        worn: Some(true),
    }];
    for (id, side) in [(ReferenceId::Left, -1.0), (ReferenceId::Right, 1.0)] {
        let phase = t * 1.7 + side;
        references.push(Reference {
            id,
            position: pelvis
                + pelvis_rotation.rotate(Vec3::new(
                    0.28 * side,
                    0.38 + 0.07 * phase.sin(),
                    -0.22 + 0.08 * phase.cos(),
                )),
            rotation: pelvis_rotation * rx(0.4 * phase.sin()) * Quat::yaw(side * 0.3),
            ..references[0]
        });
    }
    references.extend(samples.iter().map(|s| Reference {
        id: ReferenceId::Tracker(s.dev),
        at_us,
        position: s.position,
        rotation: s.rotation,
        valid: true,
        worn: None,
    }));
    Body {
        samples,
        references,
    }
}

/// Training replay for the leg geometry experiment. Keep the common fixture
/// unchanged; add independent sideways leg rotations about each hip to
/// populate more shin-direction bins and start with a standing baseline.
#[allow(dead_code)]
pub fn leg_geometry_body(at_us: u64) -> Body {
    let mut scene = body(at_us);
    let t = at_us as f64 / 1e6;
    if t < 30.0 {
        scene = body(0);
    } else {
        let torso = scene.samples[0];
        let amplitude = ((t - 30.0) / 4.0).clamp(0.0, 1.0);
        for (index, side) in [(1, -1.0), (2, 1.0)] {
            let ankle = &mut scene.samples[index];
            let hip = torso.position + torso.rotation.rotate(Vec3::new(side * 0.10, 0.0, 0.0));
            let yaw = Quat::yaw(0.48 * (t * 1.39).cos() * amplitude);
            let angle = (0.27 + 0.24 * (t * 0.65 + side).sin()) * side * amplitude;
            let (sin, cos) = (angle * 0.5).sin_cos();
            // One common world rotation preserves both segments and the hinge.
            let rotate = yaw * Quat::new(cos, 0.0, 0.0, sin);
            ankle.position = hip + rotate.rotate(ankle.position - hip);
            ankle.rotation = rotate * ankle.rotation;
        }
    }
    for sample in &mut scene.samples {
        sample.at_us = at_us;
    }
    for reference in &mut scene.references {
        reference.at_us = at_us;
        if let ReferenceId::Tracker(dev) = reference.id
            && let Some(sample) = scene.samples.iter().find(|sample| sample.dev == dev)
        {
            reference.position = sample.position;
            reference.rotation = sample.rotation;
        }
    }
    scene
}
