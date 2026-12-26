//! Apply one fixed, composed local transform to a chosen recording slot.

use std::collections::BTreeMap;

use openut_space::{Quat, Vec3};

use super::Resolved;
use crate::motion_eval::replay::{Converted, Key};

#[derive(Clone, Debug, Default)]
pub(crate) struct Transform {
    events: Vec<Resolved>,
    last_tracked: BTreeMap<char, Quat>,
}

impl Transform {
    pub fn new(events: &[Resolved]) -> Self {
        let mut events = events.to_vec();
        // Stable sorting also preserves argument order for equal times.
        events.sort_by_key(|event| event.at_us);
        Self {
            events,
            last_tracked: BTreeMap::new(),
        }
    }

    pub fn apply(&mut self, key: Key, value: &mut Converted) -> bool {
        if self.events.is_empty() {
            return false;
        }
        let rotation = value.sample.rotation.normalized().unwrap_or(Quat::IDENTITY);
        if value.sample.status == 2 {
            self.last_tracked.insert(key.0, rotation);
        }
        let mut offset = Vec3::ZERO;
        let mut turn = Quat::IDENTITY;
        let mut active = false;
        for event in &self.events {
            if event.key.0 == key.0 && event.at_us <= value.sample.at_us {
                offset = offset + turn.rotate(event.spec.offset_m);
                turn = turn * event.spec.rotation;
                active = true;
            }
        }
        if !active {
            return false;
        }
        let truth_offset = rotation.rotate(offset);
        let held_offset = self
            .last_tracked
            .get(&key.0)
            .map_or(Vec3::ZERO, |last| last.rotate(offset));
        value.truth = value.truth + truth_offset;
        value.sample.position = value.sample.position + held_offset;
        value.hold = value.hold + held_offset;
        value.sample.rotation = (rotation * turn).normalized().unwrap_or(rotation);
        // Both recorded velocity and outgoing velocity stay byte-for-byte
        // unchanged. A masked pose must not recompute its held S*d from the
        // current rotation, although its truth does use that rotation.
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion_eval::refit::Spec;
    use openut_space::estimate::{Part, TrackerSample};

    fn value(at_us: u64, status: i8, rotation: Quat) -> Converted {
        Converted {
            sample: TrackerSample {
                dev: 1,
                at_us,
                status,
                position: Vec3::new(1.0, 2.0, 3.0),
                rotation,
                velocity: Vec3::new(-0.0, 0.25, -0.5),
                state: u8::from(status != 2),
            },
            truth: Vec3::new(4.0, 5.0, 6.0),
            hold: Vec3::new(1.0, 2.0, 3.0),
            raw_velocity: Vec3::new(0.5, -0.0, 0.75),
        }
    }
    fn event(at_us: u64, offset_m: Vec3, rotation: Quat) -> Resolved {
        Resolved {
            spec: Spec {
                night: 1,
                at_us,
                part: Part::Left,
                offset_m,
                rotation,
            },
            path: "synthetic.jsonl".into(),
            at_us,
            key: Key('A', 1),
        }
    }
    fn close(a: Vec3, b: Vec3) {
        assert!((a - b).norm() < 1e-12);
    }
    fn bits(v: Vec3) -> [u64; 3] {
        [v.x, v.y, v.z].map(f64::to_bits)
    }

    #[test]
    fn no_active_transform_and_other_slots_keep_all_pose_and_velocity_bits() {
        let mut transform = Transform::new(&[event(100, Vec3::new(0.1, 0.0, 0.0), Quat::yaw(0.3))]);
        for (key, at) in [(Key('A', 1), 99), (Key('B', 1), 100)] {
            let mut actual = value(at, 2, Quat::yaw(0.7));
            let before = actual.clone();
            transform.apply(key, &mut actual);
            assert_eq!(actual.sample, before.sample);
            assert_eq!(bits(actual.truth), bits(before.truth));
            assert_eq!(bits(actual.hold), bits(before.hold));
            assert_eq!(bits(actual.raw_velocity), bits(before.raw_velocity));
        }
    }

    #[test]
    fn equal_time_events_compose_in_argument_order_and_fixed_slot_survives_dev_changes() {
        let a = event(
            10,
            Vec3::new(0.1, 0.0, 0.0),
            Quat::yaw(std::f64::consts::FRAC_PI_2),
        );
        let b = event(10, Vec3::new(0.2, 0.0, 0.0), Quat::yaw(0.3));
        let mut transform = Transform::new(&[a.clone(), b.clone()]);
        let mut actual = value(10, 2, Quat::IDENTITY);
        let original = actual.clone();
        transform.apply(Key('A', 4), &mut actual);
        let expected =
            original.sample.position + a.spec.offset_m + a.spec.rotation.rotate(b.spec.offset_m);
        close(actual.sample.position, expected);
        close(actual.hold, expected);
        close(
            actual.sample.rotation.rotate(Vec3::new(1.0, 0.0, 0.0)),
            (a.spec.rotation * b.spec.rotation).rotate(Vec3::new(1.0, 0.0, 0.0)),
        );
        assert_eq!(bits(actual.sample.velocity), bits(original.sample.velocity));
        assert_eq!(bits(actual.raw_velocity), bits(original.raw_velocity));
    }

    #[test]
    fn masked_and_state3_positions_use_frozen_tracking_offset_while_truth_uses_current_rotation() {
        for state in [3, 4] {
            let mut transform =
                Transform::new(&[event(1, Vec3::new(0.1, 0.0, 0.0), Quat::IDENTITY)]);
            transform.apply(Key('A', 1), &mut value(0, 2, Quat::IDENTITY));
            for (at, degrees) in [(2, 40.0_f64), (3, 80.0)] {
                let rotation = Quat::yaw(degrees.to_radians());
                let mut actual = value(at, state, rotation);
                let original = actual.clone();
                transform.apply(Key('A', 1), &mut actual);
                close(
                    actual.sample.position,
                    original.sample.position + Vec3::new(0.1, 0.0, 0.0),
                );
                close(actual.hold, original.hold + Vec3::new(0.1, 0.0, 0.0));
                close(
                    actual.truth,
                    original.truth + rotation.rotate(Vec3::new(0.1, 0.0, 0.0)),
                );
                assert_eq!(bits(actual.sample.velocity), bits(original.sample.velocity));
            }
        }
    }

    #[test]
    fn two_local_changes_match_direct_rigid_pose_composition_within_one_nanometre() {
        let a = event(
            10,
            Vec3::new(0.03, -0.07, 0.05),
            Quat::new(0.9, 0.1, -0.2, 0.3).normalized().unwrap(),
        );
        let b = event(
            20,
            Vec3::new(-0.09, 0.02, 0.11),
            Quat::new(0.8, -0.2, 0.4, 0.1).normalized().unwrap(),
        );
        let mut transform = Transform::new(&[a.clone(), b.clone()]);
        for tick in 0..128 {
            let rotation = Quat::new(0.4, 0.2 + (tick as f64 * 0.03).sin(), -0.3, 0.7)
                .normalized()
                .unwrap();
            let mut actual = value(100 + tick, 2, rotation);
            let before = actual.clone();
            transform.apply(Key('A', 1), &mut actual);
            let first = before.sample.position + rotation.rotate(a.spec.offset_m);
            let expected = first + (rotation * a.spec.rotation).rotate(b.spec.offset_m);
            close(actual.sample.position, expected);
            close(
                actual.sample.rotation.rotate(Vec3::new(0.0, 1.0, 0.0)),
                (rotation * a.spec.rotation * b.spec.rotation).rotate(Vec3::new(0.0, 1.0, 0.0)),
            );
        }
    }
}
