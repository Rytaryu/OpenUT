//! Pure arithmetic for comparing and optionally following SteamVR origin changes.

use std::f64::consts::{PI, TAU};
use std::fmt;

use crate::calib::{ScaleHistoryMapCheck, ScaleHistoryMapReason};
use crate::fingerprint::SpaceFingerprint;
use crate::{AxisMap, Calibration, Pose, Quat, Vec3};

const MAX_FOLLOW_TILT_RAD: f64 = 0.5_f64.to_radians();
const COMPARISON_ROUNDOFF: f64 = 8.0 * f64::EPSILON;
const DISCRIMINATION_M: f64 = 0.03;
const SCALE_HISTORY_MAP_CHANGE_M: f64 = 0.1;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum OriginChangePolicy {
    Notify,
    #[default]
    Keep,
    Follow,
}

impl OriginChangePolicy {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "notify" => Some(Self::Notify),
            "keep" => Some(Self::Keep),
            "follow" => Some(Self::Follow),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Notify => "notify",
            Self::Keep => "keep",
            Self::Follow => "follow",
        }
    }
}

/// Scalar diagnostics that do not contain an origin pose or universe identifier.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OriginDifference {
    pub universe_same: bool,
    pub horizontal_m: f64,
    pub vertical_m: f64,
    pub yaw_deg: Option<f64>,
    pub tilt_deg: f64,
}

/// D = O_new O_old^-1, including its full rotation for diagnostic predictions.
#[derive(Clone, Copy)]
pub struct OriginDelta {
    rotation: Quat,
    translation: Vec3,
    yaw_rad: Option<f64>,
    tilt_rad: f64,
    yaw_translation: Option<Vec3>,
    universe_same: bool,
}

impl OriginDelta {
    pub fn between(saved: &SpaceFingerprint, current: &SpaceFingerprint) -> Option<Self> {
        let old = valid_pose(saved.standing_origin)?;
        let new = valid_pose(current.standing_origin)?;
        let rotation = (new.rotation * old.rotation.conjugate()).normalized()?;
        let translation = new.position - rotation.rotate(old.position);
        if !finite_vector(translation) || !translation.norm().is_finite() {
            return None;
        }
        let yaw_rad = vertical_twist(rotation);
        let tilt_rad = yaw_rad.map_or(PI, |yaw| {
            rotation_angle(rotation * Quat::yaw(yaw).conjugate())
        });
        let yaw_translation = yaw_rad
            .map(|yaw| new.position - Quat::yaw(yaw).rotate(old.position))
            .filter(|value| finite_vector(*value));
        Some(Self {
            rotation,
            translation,
            yaw_rad,
            tilt_rad,
            yaw_translation,
            universe_same: saved.universe_hash == current.universe_hash,
        })
    }

    pub fn difference(self) -> OriginDifference {
        OriginDifference {
            universe_same: self.universe_same,
            horizontal_m: self.translation.x.hypot(self.translation.z),
            vertical_m: self.translation.y,
            yaw_deg: self.yaw_rad.map(f64::to_degrees),
            tilt_deg: self.tilt_rad.to_degrees(),
        }
    }

    pub fn apply_position(self, position: Vec3) -> Vec3 {
        self.rotation.rotate(position) + self.translation
    }

    pub fn apply_pose(self, pose: Pose) -> Pose {
        Pose {
            position: self.apply_position(pose.position),
            rotation: self.rotation * pose.rotation,
        }
    }

    /// Drops only a permitted small tilt and preserves the calibration's scale.
    pub fn follow(self, calibration: Calibration) -> Option<Calibration> {
        if !self.universe_same
            || self.tilt_rad > MAX_FOLLOW_TILT_RAD + COMPARISON_ROUNDOFF
            || !valid_calibration(calibration)
        {
            return None;
        }
        let yaw = self.yaw_rad?;
        let translation = Quat::yaw(yaw).rotate(calibration.translation) + self.yaw_translation?;
        finite_vector(translation).then_some(Calibration::new(
            wrap_angle(calibration.yaw_rad + yaw),
            translation,
            calibration.scale,
        ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionErrors {
    pub hand_m: f64,
    pub below_hand_m: f64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ComparisonConclusion {
    Indistinguishable,
    Keep,
    Follow,
    InverseReading,
    Neither,
}

impl ComparisonConclusion {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Keep => "case_a",
            Self::Follow => "case_b",
            Self::InverseReading => "case_b_inverse",
            Self::Neither => "neither",
            Self::Indistinguishable => "indistinguishable",
        }
    }
}

impl fmt::Display for ComparisonConclusion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Distances and angles only; safe to include in a diagnostic summary.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalibrationComparison {
    pub origin: OriginDifference,
    pub prediction_separation: PositionErrors,
    pub keep: PositionErrors,
    pub follow: PositionErrors,
    pub inverse_reading: PositionErrors,
    pub keep_yaw_deg: f64,
    pub follow_yaw_deg: Option<f64>,
}

impl CalibrationComparison {
    /// A diagnostic classification, never a policy selection for the application.
    pub fn conclusion(self) -> ComparisonConclusion {
        if self.prediction_separation.hand_m < DISCRIMINATION_M {
            ComparisonConclusion::Indistinguishable
        } else if fits(self.keep.hand_m, self.follow.hand_m) {
            ComparisonConclusion::Keep
        } else if fits(self.follow.hand_m, self.keep.hand_m) {
            ComparisonConclusion::Follow
        } else if fits(self.inverse_reading.hand_m, self.keep.hand_m) {
            ComparisonConclusion::InverseReading
        } else {
            ComparisonConclusion::Neither
        }
    }
}

/// Tests map continuity using T1, before selecting the second-stage scale.
/// A changed origin can explain the rigid part; unavailable origins leave A only.
pub fn scale_history_map_check(
    previous_axis: AxisMap,
    previous: Calibration,
    previous_fingerprint: &SpaceFingerprint,
    first_axis: AxisMap,
    first: Calibration,
    first_fingerprint: &SpaceFingerprint,
    hand_mean: Vec3,
) -> Option<ScaleHistoryMapCheck> {
    if previous_axis != first_axis {
        return Some(ScaleHistoryMapCheck {
            changed: true,
            reason: Some(ScaleHistoryMapReason::AxisMap),
            hand_distance_m: None,
        });
    }
    if !valid_calibration(previous) || !valid_calibration(first) || !finite_vector(hand_mean) {
        return None;
    }
    let keep = (apply_position(first, hand_mean) - apply_position(previous, hand_mean)).norm();
    if !keep.is_finite() {
        return None;
    }
    let distance = compare_calibrations(
        previous,
        first,
        previous_fingerprint,
        first_fingerprint,
        hand_mean,
    )
    .map_or(keep, |comparison| {
        comparison
            .keep
            .hand_m
            .min(comparison.follow.hand_m)
            .min(comparison.inverse_reading.hand_m)
    });
    let changed = distance > SCALE_HISTORY_MAP_CHANGE_M + COMPARISON_ROUNDOFF;
    Some(ScaleHistoryMapCheck {
        changed,
        reason: changed.then_some(ScaleHistoryMapReason::Distance),
        hand_distance_m: Some(distance),
    })
}

/// Compares at a hand mean already expressed in remapped tracker coordinates.
/// The caller checks that both records use the same axis map before calling.
pub fn compare_calibrations(
    old: Calibration,
    new: Calibration,
    saved: &SpaceFingerprint,
    current: &SpaceFingerprint,
    hand_mean: Vec3,
) -> Option<CalibrationComparison> {
    if !valid_calibration(old) || !valid_calibration(new) || !finite_vector(hand_mean) {
        return None;
    }
    let delta = OriginDelta::between(saved, current)?;
    let keep_yaw_deg = wrap_angle(new.yaw_rad - old.yaw_rad).to_degrees();
    let follow_yaw_deg = delta
        .yaw_rad
        .map(|yaw| wrap_angle(new.yaw_rad - old.yaw_rad - yaw).to_degrees());
    if !keep_yaw_deg.is_finite() || follow_yaw_deg.is_some_and(|angle| !angle.is_finite()) {
        return None;
    }
    let old_origin = valid_pose(saved.standing_origin)?;
    let new_origin = valid_pose(current.standing_origin)?;
    // D' = O_new^-1 O_old deliberately differs from D^-1 for general origins.
    let inverse_rotation = new_origin.rotation.conjugate() * old_origin.rotation;
    let inverse_translation = new_origin
        .rotation
        .conjugate()
        .rotate(old_origin.position - new_origin.position);
    let points = [hand_mean, hand_mean + Vec3::new(0.0, -1.0, 0.0)];
    let mut separation = [0.0; 2];
    let mut keep = [0.0; 2];
    let mut follow = [0.0; 2];
    let mut inverse = [0.0; 2];
    for (index, position) in points.into_iter().enumerate() {
        let old_point = apply_position(old, position);
        let new_point = apply_position(new, position);
        let followed = delta.apply_position(old_point);
        let inverse_reading = inverse_rotation.rotate(old_point) + inverse_translation;
        separation[index] = (followed - old_point).norm();
        keep[index] = (new_point - old_point).norm();
        follow[index] = (new_point - followed).norm();
        inverse[index] = (new_point - inverse_reading).norm();
    }
    if !separation
        .into_iter()
        .chain(keep)
        .chain(follow)
        .chain(inverse)
        .all(f64::is_finite)
    {
        return None;
    }
    Some(CalibrationComparison {
        origin: delta.difference(),
        prediction_separation: errors(separation),
        keep: errors(keep),
        follow: errors(follow),
        inverse_reading: errors(inverse),
        keep_yaw_deg,
        follow_yaw_deg,
    })
}

fn fits(error: f64, alternative: f64) -> bool {
    error <= DISCRIMINATION_M && error <= alternative * 0.5
}

fn errors([hand_m, below_hand_m]: [f64; 2]) -> PositionErrors {
    PositionErrors {
        hand_m,
        below_hand_m,
    }
}

fn apply_position(calibration: Calibration, position: Vec3) -> Vec3 {
    Quat::yaw(calibration.yaw_rad).rotate(position) * calibration.scale + calibration.translation
}

fn valid_calibration(calibration: Calibration) -> bool {
    calibration.yaw_rad.is_finite()
        && calibration.scale.is_finite()
        && calibration.scale > 0.0
        && finite_vector(calibration.translation)
}

fn valid_pose(mut pose: Pose) -> Option<Pose> {
    if !finite_vector(pose.position) {
        return None;
    }
    pose.rotation = pose.rotation.normalized()?;
    Some(pose)
}

fn finite_vector(vector: Vec3) -> bool {
    [vector.x, vector.y, vector.z]
        .into_iter()
        .all(f64::is_finite)
}

fn vertical_twist(rotation: Quat) -> Option<f64> {
    if rotation.w == 0.0 && rotation.y == 0.0 {
        None
    } else {
        Some(wrap_angle(2.0 * rotation.y.atan2(rotation.w)))
    }
}

fn rotation_angle(rotation: Quat) -> f64 {
    2.0 * Vec3::new(rotation.x, rotation.y, rotation.z)
        .norm()
        .atan2(rotation.w.abs())
}

fn wrap_angle(radians: f64) -> f64 {
    (radians + PI).rem_euclid(TAU) - PI
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_change_policy_defaults_to_keep_and_keeps_explicit_names() {
        assert_eq!(OriginChangePolicy::default(), OriginChangePolicy::Keep);
        assert_eq!(OriginChangePolicy::default().name(), "keep");
        for policy in [
            OriginChangePolicy::Notify,
            OriginChangePolicy::Keep,
            OriginChangePolicy::Follow,
        ] {
            assert_eq!(OriginChangePolicy::from_name(policy.name()), Some(policy));
        }
        assert_eq!(OriginChangePolicy::from_name("Notify"), None);
    }

    #[test]
    fn comparison_conclusion_labels_match_the_diagnostic_contract() {
        for (conclusion, label) in [
            (ComparisonConclusion::Keep, "case_a"),
            (ComparisonConclusion::Follow, "case_b"),
            (ComparisonConclusion::InverseReading, "case_b_inverse"),
            (ComparisonConclusion::Neither, "neither"),
            (ComparisonConclusion::Indistinguishable, "indistinguishable"),
        ] {
            assert_eq!(conclusion.as_str(), label);
            assert_eq!(conclusion.to_string(), label);
        }
    }

    fn origin(universe: u64, position: Vec3, rotation: Quat) -> SpaceFingerprint {
        SpaceFingerprint::new(universe, Pose { position, rotation }, None).unwrap()
    }

    fn compose(left: Pose, right: Pose) -> Pose {
        Pose {
            position: left.rotation.rotate(right.position) + left.position,
            rotation: left.rotation * right.rotation,
        }
    }

    fn inverse(pose: Pose) -> Pose {
        Pose {
            position: pose.rotation.conjugate().rotate(pose.position * -1.0),
            rotation: pose.rotation.conjugate(),
        }
    }

    fn close_pose(actual: Pose, expected: Pose) {
        assert!((actual.position - expected.position).norm() <= 1e-9);
        assert!(rotation_angle(actual.rotation * expected.rotation.conjugate()) <= 1e-9);
    }

    fn close_transform(actual: Calibration, expected: Calibration) {
        assert!(wrap_angle(actual.yaw_rad - expected.yaw_rad).abs() <= 1e-12);
        assert!((actual.translation - expected.translation).norm() <= 1e-12);
        assert!((actual.scale - expected.scale).abs() <= 1e-12);
    }

    fn baseline() -> SpaceFingerprint {
        origin(11, Vec3::new(2.4, -0.1, -1.7), Quat::yaw(-0.41))
    }

    fn moved(saved: SpaceFingerprint, change: Pose) -> SpaceFingerprint {
        origin(
            11,
            compose(change, saved.standing_origin).position,
            compose(change, saved.standing_origin).rotation,
        )
    }

    #[test]
    fn scale_history_map_check_uses_axis_and_an_inclusive_ten_centimeter_boundary() {
        let saved = baseline();
        let hand = Vec3::new(0.2, 1.3, -0.6);
        let first = Calibration::new(0.2, Vec3::new(0.4, -0.05, -0.1), 1.0);
        for (distance, changed) in [(0.1, false), (0.15, true)] {
            let previous = Calibration::new(
                first.yaw_rad,
                first.translation + Vec3::new(distance, 0.0, 0.0),
                1.0,
            );
            let check = scale_history_map_check(
                AxisMap::IDENTITY,
                previous,
                &saved,
                AxisMap::IDENTITY,
                first,
                &saved,
                hand,
            )
            .unwrap();
            assert_eq!(check.changed, changed);
            assert_eq!(
                check.reason,
                changed.then_some(ScaleHistoryMapReason::Distance)
            );
            assert!((check.hand_distance_m.unwrap() - distance).abs() < 1e-12);
        }
        let other_axis = AxisMap::all()
            .find(|axis| *axis != AxisMap::IDENTITY)
            .unwrap();
        let check = scale_history_map_check(
            other_axis,
            first,
            &saved,
            AxisMap::IDENTITY,
            first,
            &saved,
            hand,
        )
        .unwrap();
        assert_eq!(
            check,
            ScaleHistoryMapCheck {
                changed: true,
                reason: Some(ScaleHistoryMapReason::AxisMap),
                hand_distance_m: None
            }
        );
    }

    #[test]
    fn scale_history_map_check_accepts_each_rigid_origin_explanation_and_falls_back_to_a() {
        let old = Calibration::new(0.2, Vec3::new(0.4, -0.05, -0.1), 1.0);
        let saved = baseline();
        let current = moved(
            saved,
            Pose {
                position: Vec3::new(0.6, -0.2, 0.4),
                rotation: Quat::yaw(0.3),
            },
        );
        let hand = Vec3::new(0.2, 1.3, -0.6);
        let followed = OriginDelta::between(&saved, &current)
            .unwrap()
            .follow(old)
            .unwrap();
        let inverse_delta = compose(inverse(current.standing_origin), saved.standing_origin);
        let inverse = Calibration::new(
            old.yaw_rad + vertical_twist(inverse_delta.rotation).unwrap(),
            inverse_delta.rotation.rotate(old.translation) + inverse_delta.position,
            old.scale,
        );
        for first in [old, followed, inverse] {
            let check = scale_history_map_check(
                AxisMap::IDENTITY,
                old,
                &saved,
                AxisMap::IDENTITY,
                first,
                &current,
                hand,
            )
            .unwrap();
            assert!(!check.changed);
            assert_eq!(check.reason, None);
            assert!(check.hand_distance_m.unwrap() < 1e-12);
        }
        let mut unavailable = saved;
        unavailable.standing_origin.rotation = Quat::new(0.0, 0.0, 0.0, 0.0);
        for (distance, changed) in [(0.1, false), (0.15, true)] {
            let first = Calibration::new(
                old.yaw_rad,
                old.translation + Vec3::new(distance, 0.0, 0.0),
                old.scale,
            );
            let check = scale_history_map_check(
                AxisMap::IDENTITY,
                old,
                &unavailable,
                AxisMap::IDENTITY,
                first,
                &current,
                hand,
            )
            .unwrap();
            assert_eq!(check.changed, changed);
            assert!((check.hand_distance_m.unwrap() - distance).abs() < 1e-12);
        }
        assert!(
            scale_history_map_check(
                AxisMap::IDENTITY,
                old,
                &saved,
                AxisMap::IDENTITY,
                old,
                &current,
                Vec3::new(f64::NAN, 0.0, 0.0)
            )
            .is_none()
        );
    }

    #[test]
    fn origin_follow_preserves_relative_and_standing_poses_in_case_b_with_scale() {
        // A fixed generator makes the whole synthetic pose sequence reproducible.
        let mut seed = 0xcabc_9900_1234_5678_u64;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((seed >> 11) as f64 / ((1_u64 << 53) as f64)) * 2.0 - 1.0
        };
        for scale in [0.85, 1.0, 1.07, 1.15] {
            for _ in 0..24 {
                let old = Calibration::new(next(), Vec3::new(next(), next(), next()), scale);
                let saved = baseline();
                let change = Pose {
                    position: Vec3::new(next(), next(), next()),
                    rotation: Quat::yaw(next()),
                };
                let current = moved(saved, change);
                let delta = OriginDelta::between(&saved, &current).unwrap();
                let corrected = delta.follow(old).unwrap();
                let tracker = Pose {
                    position: Vec3::new(next(), next(), next()),
                    rotation: Quat::new(next(), next(), next(), next())
                        .normalized()
                        .unwrap(),
                };
                let grip = Pose {
                    position: Vec3::new(0.021, -0.032, 0.017),
                    rotation: Quat::yaw(-0.31),
                };
                let old_tracker = old.apply(tracker);
                let new_controller = compose(change, compose(old_tracker, grip));
                let new_tracker = corrected.apply(tracker);
                close_pose(compose(inverse(new_tracker), new_controller), grip);
                close_pose(
                    compose(inverse(current.standing_origin), new_tracker),
                    compose(inverse(saved.standing_origin), old_tracker),
                );
                assert_eq!(corrected.scale, scale);
            }
        }
    }

    #[test]
    fn origin_follow_is_wrong_in_case_a_but_keeping_transform_preserves_grip() {
        let old = Calibration::new(0.37, Vec3::new(0.4, -0.2, 0.3), 1.07);
        let tracker = Pose {
            position: Vec3::new(0.2, 1.3, -0.3),
            rotation: Quat::yaw(0.2),
        };
        let grip = Pose {
            position: Vec3::new(0.03, 0.0, 0.01),
            rotation: Quat::yaw(-0.1),
        };
        let saved = baseline();
        let change = Pose {
            position: Vec3::new(0.16, 0.0, -0.08),
            rotation: Quat::yaw(0.2),
        };
        let current = moved(saved, change);
        let controller = compose(old.apply(tracker), grip);
        close_pose(compose(inverse(old.apply(tracker)), controller), grip);
        let corrected = OriginDelta::between(&saved, &current)
            .unwrap()
            .follow(old)
            .unwrap();
        assert!((corrected.apply(tracker).position - old.apply(tracker).position).norm() > 0.1);
        let wrongly_corrected_grip = compose(inverse(corrected.apply(tracker)), controller);
        assert!(rotation_angle(wrongly_corrected_grip.rotation * grip.rotation.conjugate()) > 0.19);
    }

    #[test]
    fn origin_follow_tilt_boundary_and_universe_are_checked_without_changing_scale() {
        let saved = baseline();
        for (degrees, accepted) in [(0.5_f64, true), (0.5 + 1e-8, false), (1.0, false)] {
            let (sin, cos) = (0.5 * degrees.to_radians()).sin_cos();
            let change = Pose {
                position: Vec3::new(0.12, -0.01, 0.08),
                rotation: Quat::new(cos, sin, 0.0, 0.0) * Quat::yaw(0.23),
            };
            let current = moved(saved, change);
            let delta = OriginDelta::between(&saved, &current).unwrap();
            assert_eq!(delta.follow(Calibration::IDENTITY).is_some(), accepted);
            assert!((delta.difference().tilt_deg - degrees).abs() < 1e-10);
            if accepted {
                let followed = delta.follow(Calibration::IDENTITY).unwrap();
                let yaw = delta.yaw_rad.unwrap();
                assert!(
                    (followed.translation
                        - (current.standing_origin.position
                            - Quat::yaw(yaw).rotate(saved.standing_origin.position)))
                    .norm()
                        < 1e-12
                );
            }
        }
        let mut current = moved(
            saved,
            Pose {
                position: Vec3::new(0.1, 0.0, 0.0),
                rotation: Quat::IDENTITY,
            },
        );
        current.universe_hash = current.universe_hash.wrapping_add(1);
        assert!(
            OriginDelta::between(&saved, &current)
                .unwrap()
                .follow(Calibration::IDENTITY)
                .is_none()
        );
    }

    #[test]
    fn origin_follow_composes_across_repeated_changes() {
        let saved = baseline();
        let first = moved(
            saved,
            Pose {
                position: Vec3::new(0.11, 0.01, -0.08),
                rotation: Quat::yaw(0.31),
            },
        );
        let second = moved(
            first,
            Pose {
                position: Vec3::new(-0.08, -0.03, 0.14),
                rotation: Quat::yaw(-0.17),
            },
        );
        let old = Calibration::new(-0.5, Vec3::new(0.5, 0.2, -0.9), 1.09);
        let once = OriginDelta::between(&saved, &first)
            .unwrap()
            .follow(old)
            .unwrap();
        let twice = OriginDelta::between(&first, &second)
            .unwrap()
            .follow(once)
            .unwrap();
        let combined = OriginDelta::between(&saved, &second)
            .unwrap()
            .follow(old)
            .unwrap();
        close_transform(twice, combined);
    }

    #[test]
    fn origin_comparison_distinguishes_keep_follow_and_inverse_reading() {
        let old = Calibration::new(0.2, Vec3::new(0.4, -0.05, -0.1), 1.07);
        let saved = baseline();
        let current = moved(
            saved,
            Pose {
                position: Vec3::new(0.13, -0.02, 0.11),
                rotation: Quat::yaw(0.13),
            },
        );
        let hand = Vec3::new(0.2, 1.3, -0.6);
        let kept = compare_calibrations(old, old, &saved, &current, hand).unwrap();
        assert_eq!(kept.conclusion(), ComparisonConclusion::Keep);
        assert!(kept.keep.hand_m < 1e-12 && kept.keep.below_hand_m < 1e-12);
        let corrected = OriginDelta::between(&saved, &current)
            .unwrap()
            .follow(old)
            .unwrap();
        let followed = compare_calibrations(old, corrected, &saved, &current, hand).unwrap();
        assert_eq!(followed.conclusion(), ComparisonConclusion::Follow);
        assert!(followed.follow.hand_m < 1e-12 && followed.follow.below_hand_m < 1e-12);
        assert!(followed.follow_yaw_deg.unwrap().abs() < 1e-12);
        let inverse_delta = compose(inverse(current.standing_origin), saved.standing_origin);
        let inverse_transform = Calibration::new(
            old.yaw_rad + vertical_twist(inverse_delta.rotation).unwrap(),
            inverse_delta.rotation.rotate(old.translation) + inverse_delta.position,
            old.scale,
        );
        let inverse = compare_calibrations(old, inverse_transform, &saved, &current, hand).unwrap();
        assert_eq!(inverse.conclusion(), ComparisonConclusion::InverseReading);
        assert!(
            inverse.inverse_reading.hand_m < 1e-12 && inverse.inverse_reading.below_hand_m < 1e-12
        );
        assert!(inverse.follow.hand_m > 0.03);
    }

    #[test]
    fn origin_comparison_uses_full_tilt_and_requires_separated_predictions() {
        let saved = origin(11, Vec3::ZERO, Quat::IDENTITY);
        let current = moved(
            saved,
            Pose {
                position: Vec3::new(0.01, 0.0, 0.0),
                rotation: Quat::IDENTITY,
            },
        );
        let result = compare_calibrations(
            Calibration::IDENTITY,
            Calibration::IDENTITY,
            &saved,
            &current,
            Vec3::new(0.0, 1.0, 0.0),
        )
        .unwrap();
        assert_eq!(result.conclusion(), ComparisonConclusion::Indistinguishable);
        let (sin, cos) = 10.0_f64.to_radians().sin_cos();
        let current = origin(11, Vec3::ZERO, Quat::new(cos, sin, 0.0, 0.0));
        let result = compare_calibrations(
            Calibration::IDENTITY,
            Calibration::IDENTITY,
            &saved,
            &current,
            Vec3::new(0.0, 1.0, 0.0),
        )
        .unwrap();
        assert!(result.follow.hand_m > 0.3);
        assert!(result.follow.below_hand_m < 1e-12);
        assert!((result.origin.tilt_deg - 20.0).abs() < 1e-12);
        assert!(
            OriginDelta::between(&saved, &current)
                .unwrap()
                .follow(Calibration::IDENTITY)
                .is_none()
        );
    }

    #[test]
    fn origin_math_rejects_nonfinite_inputs_and_ambiguous_horizontal_half_turn() {
        let saved = baseline();
        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut current = saved;
            current.standing_origin.position.x = invalid;
            assert!(OriginDelta::between(&saved, &current).is_none());
            current = saved;
            current.standing_origin.rotation.w = invalid;
            assert!(OriginDelta::between(&saved, &current).is_none());
            assert!(
                compare_calibrations(
                    Calibration::new(0.0, Vec3::ZERO, invalid),
                    Calibration::IDENTITY,
                    &saved,
                    &saved,
                    Vec3::ZERO
                )
                .is_none()
            );
        }
        let identity = origin(11, Vec3::ZERO, Quat::IDENTITY);
        let half_turn = origin(11, Vec3::ZERO, Quat::new(0.0, 1.0, 0.0, 0.0));
        let delta = OriginDelta::between(&identity, &half_turn).unwrap();
        assert_eq!(delta.difference().yaw_deg, None);
        assert_eq!(delta.difference().tilt_deg, 180.0);
        assert!(delta.follow(Calibration::IDENTITY).is_none());
    }
}
