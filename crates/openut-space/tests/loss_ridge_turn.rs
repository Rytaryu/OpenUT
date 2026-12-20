//! Inclusive turn-gate boundaries must not depend on the loss's world rotation.

use openut_space::estimate::{
    Estimator, EventKind, Gate, Method, Phase, Reason, Reference, ReferenceId, TrackerSample,
};
use openut_space::{Quat, Vec3};

fn rotation_x(angle: f64) -> Quat {
    let (sin, cos) = (angle * 0.5).sin_cos();
    Quat::new(cos, sin, 0.0, 0.0)
}

fn rotation_z(angle: f64) -> Quat {
    let (sin, cos) = (angle * 0.5).sin_cos();
    Quat::new(cos, 0.0, 0.0, sin)
}

fn axis_rotation(axis: Vec3, degrees: f64) -> Quat {
    let (sin, cos) = (degrees.to_radians() * 0.5).sin_cos();
    let axis = axis * (sin / axis.norm());
    Quat::new(cos, axis.x, axis.y, axis.z)
}

fn signed(quaternion: Quat, sign: f64) -> Quat {
    Quat::new(
        quaternion.w * sign,
        quaternion.x * sign,
        quaternion.y * sign,
        quaternion.z * sign,
    )
}

fn pose(at_us: u64, status: i8, rotation: Quat) -> (TrackerSample, Reference) {
    (
        TrackerSample {
            dev: 1,
            at_us,
            status,
            position: Vec3::new(0.0, 0.8, 0.0),
            rotation,
            velocity: Vec3::ZERO,
            state: 0,
        },
        Reference {
            id: ReferenceId::Hmd,
            at_us,
            position: Vec3::new(0.0, 1.6, 0.0),
            rotation: Quat::IDENTITY,
            valid: true,
            worn: Some(true),
        },
    )
}

fn position_bits(position: Vec3) -> [u64; 3] {
    [position.x, position.y, position.z].map(f64::to_bits)
}

#[test]
fn ten_degree_turn_is_inclusive_from_nonidentity_origins_and_either_quaternion_sign() {
    // Learn once using the default sample count, horizons and score threshold.
    // Static tracking gives a usable pair even though it cannot beat holding;
    // turn gating must deliberately ignore that hold-score comparison.
    let mut trained = Estimator::default();
    trained.set_method(Method::Joint);
    trained.set_gate(Gate::Turn);
    trained.set_calibrated(true, 0);
    for tick in 0..=650 {
        let (sample, hmd) = pose(tick * 100_000, 2, Quat::IDENTITY);
        trained.step(sample, &[hmd]);
    }
    assert!(trained.pair_status(1, ReferenceId::Hmd).unwrap().ready);

    let axes = [
        Vec3::new(1.0, 0.0, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(0.0, 0.0, 1.0),
        Vec3::new(1.0, 2.0, 3.0),
    ];
    // Index 3 with the final axis reproduces a one-ULP threshold overshoot in
    // the normalized dot product; the other origins exercise different axes.
    for index in [3, 7, 23, 91] {
        let t = f64::from(index);
        let origin = Quat::yaw(t * 0.137) * rotation_x(t * 0.071) * rotation_z(t * 0.043);
        for axis in axes {
            for sign in [1.0, -1.0] {
                let mut estimator = trained.clone();
                let (loss, hmd) = pose(65_100_000, 4, origin);
                let held = estimator.step(loss, &[hmd]);
                assert_eq!(held.phase, Phase::Holding);
                assert!(held.events.iter().any(|event| {
                    event.kind == EventKind::Hold && event.reason == Some(Reason::Still)
                }));

                let (almost, hmd) = pose(
                    65_200_000,
                    4,
                    signed(origin * axis_rotation(axis, 9.9), sign),
                );
                let almost = estimator.step(almost, &[hmd]);
                assert_eq!(
                    almost.phase,
                    Phase::Holding,
                    "origin={index} axis={axis:?} sign={sign}"
                );
                assert_eq!(position_bits(almost.position), position_bits(held.position));
                assert!(
                    !almost
                        .events
                        .iter()
                        .any(|event| event.kind == EventKind::Resume)
                );

                let (threshold, hmd) = pose(
                    65_300_000,
                    4,
                    signed(origin * axis_rotation(axis, 10.0), sign),
                );
                let resumed = estimator.step(threshold, &[hmd]);
                assert_eq!(
                    resumed.phase,
                    Phase::Estimating,
                    "origin={index} axis={axis:?} sign={sign}"
                );
                assert!(
                    resumed
                        .events
                        .iter()
                        .any(|event| event.kind == EventKind::Resume)
                );
                assert_eq!(
                    position_bits(resumed.position),
                    position_bits(almost.position)
                );

                let (returned, hmd) = pose(65_400_000, 4, signed(origin, sign));
                let returned = estimator.step(returned, &[hmd]);
                assert_eq!(returned.phase, Phase::Estimating);
                assert!(
                    !returned
                        .events
                        .iter()
                        .any(|event| event.kind == EventKind::Hold)
                );
            }
        }
    }
}
