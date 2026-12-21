//! SteamVR space evidence and the calibration change thresholds.

use std::fmt;

use crate::{Pose, Vec3};

const POSITION_THRESHOLD_M: f64 = 0.05;
const ROTATION_THRESHOLD_RAD: f64 = 2.0_f64.to_radians();
const IDENTITY_POSITION_THRESHOLD_M: f64 = 0.001;
const IDENTITY_ROTATION_THRESHOLD_RAD: f64 = 0.01_f64.to_radians();
// Compensate only for floating-point arithmetic at an inclusive boundary.
const COMPARISON_ROUNDOFF: f64 = 8.0 * f64::EPSILON;

#[derive(Clone, Copy, PartialEq)]
pub struct SpaceFingerprint {
    /// FNV-1a of the eight little-endian bytes of the reported universe ID.
    pub universe_hash: u64,
    pub standing_origin: Pose,
    /// Play-area width and depth. SteamVR can leave these unavailable.
    pub play_area_m: Option<[f64; 2]>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpaceChange {
    Same,
    Changed,
}

/// How the live client obtained the currently retained space evidence.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SpaceChangeCause {
    #[default]
    Connection,
    ConnectionSettled,
    ChaperoneUniverseHasChanged,
    ChaperoneRoomSetupCommitted,
    StandingZeroPoseReset,
    UnknownEvent,
}

impl fmt::Display for SpaceChangeCause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Connection => "connection",
            Self::ConnectionSettled => "connection_settled",
            Self::ChaperoneUniverseHasChanged => "ChaperoneUniverseHasChanged",
            Self::ChaperoneRoomSetupCommitted => "ChaperoneRoomSetupCommitted",
            Self::StandingZeroPoseReset => "StandingZeroPoseReset",
            Self::UnknownEvent => "event",
        })
    }
}

/// Differences suitable for diagnostics, without origin poses or universe IDs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpaceDifference {
    pub universe_same: bool,
    /// Euclidean distance, or unavailable for a non-finite origin difference.
    pub translation_m: Option<f64>,
    /// Shortest rotation angle, or unavailable for an invalid quaternion.
    pub rotation_deg: Option<f64>,
    /// Signed +Y twist in [-180, 180] degrees, rather than an Euler heading.
    /// Unavailable for invalid rotations or a half turn about a horizontal axis.
    pub yaw_deg: Option<f64>,
    /// Horizontal magnitude of D's translation, where D = O_new O_old^-1.
    pub horizontal_m: Option<f64>,
    /// Signed vertical component of D's translation.
    pub vertical_m: Option<f64>,
    /// Rotation left after removing the vertical twist, in degrees.
    pub tilt_deg: Option<f64>,
    pub play_area_changed: bool,
}

impl SpaceFingerprint {
    /// Hashes the reported ID immediately and validates the standing origin.
    pub fn new(
        universe_id: u64,
        mut standing_origin: Pose,
        play_area_m: Option<[f64; 2]>,
    ) -> Option<Self> {
        let Vec3 { x, y, z } = standing_origin.position;
        if ![x, y, z].into_iter().all(f64::is_finite) {
            return None;
        }
        standing_origin.rotation = standing_origin.rotation.normalized()?;
        let play_area_m =
            play_area_m.filter(|area| area.iter().all(|size| size.is_finite() && *size > 0.0));
        Some(Self {
            universe_hash: fnv1a_64(&universe_id.to_le_bytes()),
            standing_origin,
            play_area_m,
        })
    }

    /// Reports a nearly identity origin independently of change thresholds.
    pub fn origin_is_identity(&self) -> bool {
        let distance = self.standing_origin.position.norm();
        if !distance.is_finite() || distance >= IDENTITY_POSITION_THRESHOLD_M {
            return false;
        }
        let Some(rotation) = self.standing_origin.rotation.normalized() else {
            return false;
        };
        let imaginary_norm = Vec3::new(rotation.x, rotation.y, rotation.z).norm();
        let (sin, cos) = (IDENTITY_ROTATION_THRESHOLD_RAD * 0.5).sin_cos();
        // Compare half angles directly: atan2 can round the exact boundary down.
        imaginary_norm * cos < rotation.w.abs() * sin
    }

    /// Measures differences independently of the recalibration thresholds.
    pub fn difference(&self, current: &Self) -> SpaceDifference {
        let origin = crate::origin_change::OriginDelta::between(self, current)
            .map(crate::origin_change::OriginDelta::difference);
        let distance = (current.standing_origin.position - self.standing_origin.position).norm();
        let delta = self
            .standing_origin
            .rotation
            .normalized()
            .zip(current.standing_origin.rotation.normalized())
            .map(|(saved, current)| current * saved.conjugate());
        let rotation_deg = delta.map(|delta| {
            (2.0 * Vec3::new(delta.x, delta.y, delta.z)
                .norm()
                .atan2(delta.w.abs()))
            .to_degrees()
        });
        let yaw_deg = delta.and_then(|delta| {
            // The twist around +Y is the normalized (w, 0, y, 0) projection.
            // At a horizontal half turn that projection is zero, not zero yaw.
            if delta.w == 0.0 && delta.y == 0.0 {
                return None;
            }
            // Choose the shorter twist and a consistent sign for q and -q.
            let sign = if delta.w < 0.0 || (delta.w == 0.0 && delta.y < 0.0) {
                -1.0
            } else {
                1.0
            };
            Some((2.0 * (sign * delta.y).atan2(sign * delta.w)).to_degrees())
        });
        SpaceDifference {
            universe_same: self.universe_hash == current.universe_hash,
            translation_m: distance.is_finite().then_some(distance),
            rotation_deg,
            yaw_deg,
            horizontal_m: origin.map(|difference| difference.horizontal_m),
            vertical_m: origin.map(|difference| difference.vertical_m),
            tilt_deg: origin.map(|difference| difference.tilt_deg),
            play_area_changed: self.play_area_m != current.play_area_m,
        }
    }

    /// Compares the universe and standing origin. The play area is retained as evidence.
    pub fn compare(&self, current: &Self) -> SpaceChange {
        if self.universe_hash != current.universe_hash {
            return SpaceChange::Changed;
        }

        let distance = (current.standing_origin.position - self.standing_origin.position).norm();
        if !distance.is_finite() || distance + COMPARISON_ROUNDOFF >= POSITION_THRESHOLD_M {
            return SpaceChange::Changed;
        }

        let (Some(saved), Some(current)) = (
            self.standing_origin.rotation.normalized(),
            current.standing_origin.rotation.normalized(),
        ) else {
            return SpaceChange::Changed;
        };
        let delta = current * saved.conjugate();
        let angle = 2.0
            * Vec3::new(delta.x, delta.y, delta.z)
                .norm()
                .atan2(delta.w.abs());
        if angle + COMPARISON_ROUNDOFF >= ROTATION_THRESHOLD_RAD {
            SpaceChange::Changed
        } else {
            SpaceChange::Same
        }
    }
}

impl fmt::Debug for SpaceFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpaceFingerprint")
            .field("standing_origin", &self.standing_origin)
            .field("play_area_m", &self.play_area_m)
            .finish_non_exhaustive()
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;
    bytes.iter().fold(OFFSET_BASIS, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(PRIME)
    })
}

#[cfg(test)]
mod tests {
    use crate::Quat;

    use super::*;
    use SpaceChange::{Changed, Same};

    fn fingerprint(id: u64, position: Vec3, rotation: Quat) -> SpaceFingerprint {
        SpaceFingerprint::new(id, Pose { position, rotation }, Some([2.5, 3.0])).unwrap()
    }

    fn close(actual: Option<f64>, expected: f64) {
        assert!(
            (actual.unwrap() - expected).abs() < 1e-10,
            "{actual:?} != {expected}"
        );
    }

    #[test]
    fn settled_connection_cause_has_a_distinct_diagnostic_name() {
        assert_eq!(SpaceChangeCause::default(), SpaceChangeCause::Connection);
        assert_eq!(SpaceChangeCause::Connection.to_string(), "connection");
        assert_eq!(
            SpaceChangeCause::ConnectionSettled.to_string(),
            "connection_settled"
        );
    }

    #[test]
    fn origin_identity_uses_strict_independent_translation_and_rotation_limits() {
        let identity = fingerprint(1, Vec3::ZERO, Quat::IDENTITY);
        assert!(identity.origin_is_identity());
        for (distance, degrees, expected) in [
            (0.000_999, 0.009_999_f64, true),
            (0.001, 0.0, false),
            (0.001_001, 0.0, false),
            (0.002, 0.0, false),
            (0.0, 0.01, false),
            (0.0, 0.010_001, false),
            (0.0, 1.0, false),
        ] {
            let (sin, cos) = (degrees.to_radians() * 0.5).sin_cos();
            for rotation in [
                Quat::new(cos, sin, 0.0, 0.0),
                Quat::new(cos, 0.0, sin, 0.0),
                Quat::new(cos, 0.0, 0.0, sin),
            ] {
                let current = fingerprint(1, Vec3::new(distance, 0.0, 0.0), rotation);
                assert_eq!(
                    current.origin_is_identity(),
                    expected,
                    "{distance} m, {degrees} degrees, {rotation:?}"
                );
                // Identity diagnostics must not reuse the 5 cm / 2 degree limits.
                assert_eq!(identity.compare(&current), Same);
            }
        }
        assert!(
            !fingerprint(1, Vec3::new(0.000_6, 0.000_8, 0.0), Quat::IDENTITY).origin_is_identity()
        );
    }

    #[test]
    fn origin_identity_ignores_quaternion_sign_scale_universe_and_play_area() {
        for rotation in [Quat::IDENTITY, Quat::new(-2.0, 0.0, 0.0, 0.0)] {
            let mut current = fingerprint(7, Vec3::ZERO, rotation);
            assert!(current.origin_is_identity());
            current.universe_hash = current.universe_hash.wrapping_add(1);
            current.play_area_m = None;
            assert!(current.origin_is_identity());
        }
    }

    #[test]
    fn origin_identity_rejects_invalid_public_pose_fields() {
        let identity = fingerprint(1, Vec3::ZERO, Quat::IDENTITY);
        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::MAX] {
            let mut current = identity;
            current.standing_origin.position.x = invalid;
            assert!(!current.origin_is_identity());
        }
        for rotation in [
            Quat::new(0.0, 0.0, 0.0, 0.0),
            Quat::new(f64::NAN, 0.0, 0.0, 0.0),
            Quat::new(1.0, f64::INFINITY, 0.0, 0.0),
        ] {
            let mut current = identity;
            current.standing_origin.rotation = rotation;
            assert!(!current.origin_is_identity());
        }
    }

    #[test]
    fn diagnostic_difference_separates_translation_and_universe_changes() {
        let saved = fingerprint(1, Vec3::new(9.0, -4.0, 2.0), Quat::yaw(0.6));
        let translated = fingerprint(1, Vec3::new(9.03, -3.96, 2.0), Quat::yaw(0.6));
        let difference = saved.difference(&translated);
        assert!(difference.universe_same);
        close(difference.translation_m, 0.05);
        close(difference.rotation_deg, 0.0);
        close(difference.yaw_deg, 0.0);
        assert!(!difference.play_area_changed);

        let different_universe = fingerprint(2, saved.standing_origin.position, Quat::yaw(0.6));
        let difference = saved.difference(&different_universe);
        assert!(!difference.universe_same);
        close(difference.translation_m, 0.0);
        close(difference.rotation_deg, 0.0);
        close(difference.yaw_deg, 0.0);
        assert_eq!(saved.compare(&different_universe), Changed);
    }

    #[test]
    fn diagnostic_yaw_uses_the_shorter_signed_vertical_twist_for_both_quaternion_signs() {
        let baseline = Quat::new(0.5, 0.5, 0.5, 0.5);
        let saved = fingerprint(1, Vec3::ZERO, baseline);
        for (degrees, expected) in [
            (0.0_f64, 0.0_f64),
            (12.0, 12.0),
            (-12.0, -12.0),
            (179.9, 179.9),
            (-179.9, -179.9),
            (359.0, -1.0),
        ] {
            let rotation = Quat::yaw(degrees.to_radians()) * baseline;
            for rotation in [
                rotation,
                Quat::new(-rotation.w, -rotation.x, -rotation.y, -rotation.z),
            ] {
                let difference = saved.difference(&fingerprint(1, Vec3::ZERO, rotation));
                close(difference.rotation_deg, expected.abs());
                close(difference.yaw_deg, expected);
            }
        }
        let identity = fingerprint(1, Vec3::ZERO, Quat::IDENTITY);
        for rotation in [
            Quat::new(0.0, 0.0, 1.0, 0.0),
            Quat::new(-0.0, 0.0, -1.0, 0.0),
        ] {
            let difference = identity.difference(&fingerprint(1, Vec3::ZERO, rotation));
            close(difference.rotation_deg, 180.0);
            close(difference.yaw_deg, 180.0);
        }
    }

    #[test]
    fn diagnostic_rotation_keeps_tilt_and_vertical_twist_distinct() {
        let saved = fingerprint(1, Vec3::ZERO, Quat::IDENTITY);
        let (sin, cos) = 20.0_f64.to_radians().sin_cos();
        let tilt = Quat::new(cos, sin, 0.0, 0.0);
        let tilted = saved.difference(&fingerprint(1, Vec3::ZERO, tilt));
        close(tilted.rotation_deg, 40.0);
        close(tilted.yaw_deg, 0.0);

        let mixed = saved.difference(&fingerprint(
            1,
            Vec3::ZERO,
            tilt * Quat::yaw(15.0_f64.to_radians()),
        ));
        close(
            mixed.rotation_deg,
            (2.0 * (cos * 7.5_f64.to_radians().cos()).acos()).to_degrees(),
        );
        close(mixed.yaw_deg, 15.0);

        let horizontal_half_turn =
            saved.difference(&fingerprint(1, Vec3::ZERO, Quat::new(0.0, 1.0, 0.0, 0.0)));
        close(horizontal_half_turn.rotation_deg, 180.0);
        assert_eq!(horizontal_half_turn.yaw_deg, None);
    }

    #[test]
    fn diagnostic_play_area_changes_do_not_change_the_recalibration_decision() {
        let saved = fingerprint(1, Vec3::ZERO, Quat::IDENTITY);
        let mut current = saved;
        assert!(!saved.difference(&current).play_area_changed);
        for area in [Some([4.0, 3.0]), None] {
            current.play_area_m = area;
            let difference = saved.difference(&current);
            assert!(difference.play_area_changed);
            assert!(difference.universe_same);
            close(difference.translation_m, 0.0);
            close(difference.rotation_deg, 0.0);
            close(difference.yaw_deg, 0.0);
            assert_eq!(saved.compare(&current), Same);
        }
    }

    #[test]
    fn diagnostic_components_use_the_rigid_origin_delta_without_changing_thresholds() {
        let saved = fingerprint(1, Vec3::new(2.0, 3.0, 5.0), Quat::yaw(-0.4));
        let rotation = Quat::yaw(0.25);
        let translation = Vec3::new(0.12, -0.03, 0.09);
        let current = fingerprint(
            1,
            rotation.rotate(saved.standing_origin.position) + translation,
            rotation * saved.standing_origin.rotation,
        );
        let difference = saved.difference(&current);
        close(difference.horizontal_m, 0.15);
        close(difference.vertical_m, -0.03);
        close(difference.yaw_deg, 0.25_f64.to_degrees());
        close(difference.tilt_deg, 0.0);
        close(
            difference.translation_m,
            (current.standing_origin.position - saved.standing_origin.position).norm(),
        );
        assert_eq!(saved.compare(&current), Changed);
    }

    #[test]
    fn diagnostic_difference_marks_invalid_components_unavailable() {
        let saved = fingerprint(1, Vec3::ZERO, Quat::IDENTITY);
        let mut current = saved;
        for invalid in [f64::NAN, f64::INFINITY] {
            current.standing_origin.position.x = invalid;
            let difference = saved.difference(&current);
            assert_eq!(difference.translation_m, None);
            close(difference.rotation_deg, 0.0);
        }
        current.standing_origin.position = Vec3::new(f64::MAX, 0.0, 0.0);
        let mut opposite = saved;
        opposite.standing_origin.position.x = -f64::MAX;
        assert_eq!(opposite.difference(&current).translation_m, None);
        current.standing_origin.position = Vec3::ZERO;
        for rotation in [
            Quat::new(0.0, 0.0, 0.0, 0.0),
            Quat::new(f64::NAN, 0.0, 0.0, 0.0),
        ] {
            current.standing_origin.rotation = rotation;
            let difference = saved.difference(&current);
            close(difference.translation_m, 0.0);
            assert_eq!(difference.rotation_deg, None);
            assert_eq!(difference.yaw_deg, None);
        }
    }

    #[test]
    fn diagnostic_summary_contains_no_origin_or_identifier_fields() {
        let saved = fingerprint(
            0x0123_4567_89ab_cdef,
            Vec3::new(9.0, 4.0, 2.0),
            Quat::yaw(0.6),
        );
        let mut current = saved;
        current.universe_hash = current.universe_hash.wrapping_add(1);
        let text = format!("{:?}", saved.difference(&current));
        for private in [
            "standing_origin".to_owned(),
            "universe_hash".to_owned(),
            "play_area_m".to_owned(),
            "position".to_owned(),
            "Quat".to_owned(),
            saved.universe_hash.to_string(),
            current.universe_hash.to_string(),
            0x0123_4567_89ab_cdef_u64.to_string(),
        ] {
            assert!(!text.contains(&private), "unexpected field: {private}");
        }
    }

    #[test]
    fn published_fnv1a_64_vectors() {
        // RFC 9923, section 8.3: the 64-bit string and block test cases.
        assert_eq!(fnv1a_64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a_64(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a_64(b"foobar"), 0x8594_4171_f739_67e8);
        assert_eq!(fnv1a_64(b"foobar\0"), 0x3453_1ca7_168b_8f38);
    }

    #[test]
    fn universe_hash_uses_fixed_byte_order_and_is_omitted_from_debug_output() {
        let raw = 0x0123_4567_89ab_cdef;
        let evidence = fingerprint(raw, Vec3::ZERO, Quat::IDENTITY);
        assert_eq!(
            evidence.universe_hash,
            fnv1a_64(&[0xef, 0xcd, 0xab, 0x89, 0x67, 0x45, 0x23, 0x01])
        );
        assert_ne!(evidence.universe_hash, raw);
        assert!(!format!("{evidence:?}").contains(&evidence.universe_hash.to_string()));
        assert_eq!(evidence.compare(&evidence), Same);
        assert_eq!(
            evidence.compare(&fingerprint(raw + 1, Vec3::ZERO, Quat::IDENTITY)),
            Changed
        );
    }

    #[test]
    fn standing_origin_translation_or_rotation_at_the_threshold_counts_as_changed() {
        let baseline = Quat::yaw(0.6);
        let saved = fingerprint(1, Vec3::ZERO, baseline);
        for (distance, degrees, expected) in [
            (0.049, 1.9_f64, Same),
            (0.05 - 1e-12, 2.0 - 1e-10, Same),
            (0.05, 0.0, Changed),
            (0.051, 0.0, Changed),
            (0.0, 2.0, Changed),
            (0.0, 2.1, Changed),
        ] {
            let (sin, cos) = (degrees.to_radians() * 0.5).sin_cos();
            let rotation = Quat::new(cos, 0.0, 0.0, sin) * baseline;
            let current = fingerprint(1, Vec3::new(distance, 0.0, 0.0), rotation);
            assert_eq!(
                saved.compare(&current),
                expected,
                "{distance} m, {degrees}°"
            );
            assert_eq!(
                current.compare(&saved),
                expected,
                "{distance} m, {degrees}°"
            );
        }
        let diagonal = fingerprint(1, Vec3::new(0.03, 0.04, 0.0), baseline);
        assert_eq!(saved.compare(&diagonal), Changed);
        let shifted = fingerprint(1, Vec3::new(0.25, 0.0, 0.0), baseline);
        let moved = fingerprint(1, Vec3::new(0.30, 0.0, 0.0), baseline);
        assert_eq!(shifted.compare(&moved), Changed);
    }

    #[test]
    fn equivalent_quaternions_and_play_area_changes_do_not_change_the_origin() {
        let saved = fingerprint(1, Vec3::ZERO, Quat::IDENTITY);
        let mut current = fingerprint(1, Vec3::ZERO, Quat::new(-2.0, 0.0, 0.0, 0.0));
        current.play_area_m = Some([4.0, 3.0]);
        assert_eq!(saved.play_area_m, Some([2.5, 3.0]));
        assert_eq!(saved.compare(&current), Same);
        current.play_area_m = None;
        assert_eq!(saved.compare(&current), Same);
    }

    #[test]
    fn unusable_origins_are_rejected_and_unavailable_play_areas_are_allowed() {
        let pose = Pose {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        };
        assert!(
            SpaceFingerprint::new(
                1,
                Pose {
                    position: Vec3::new(f64::NAN, 0.0, 0.0),
                    ..pose
                },
                None
            )
            .is_none()
        );
        assert!(
            SpaceFingerprint::new(
                1,
                Pose {
                    rotation: Quat::new(0.0, 0.0, 0.0, 0.0),
                    ..pose
                },
                None
            )
            .is_none()
        );
        assert_eq!(
            SpaceFingerprint::new(1, pose, None).unwrap().play_area_m,
            None
        );
        assert_eq!(
            SpaceFingerprint::new(1, pose, Some([2.0, f64::NAN]))
                .unwrap()
                .play_area_m,
            None
        );
    }
}
