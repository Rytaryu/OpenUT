use openut_space::{
    AxisMap, BodyOrigin, BodyRotation, Calibration, Pose, Quat, VIVE_HUB_BODY_ORIGIN_M, Vec3,
};

fn exp(vector: Vec3) -> Quat {
    let angle = vector.norm();
    let (sin, cos) = (angle * 0.5).sin_cos();
    let vector = vector * (sin / angle);
    Quat::new(cos, vector.x, vector.y, vector.z)
}

fn rotations() -> [Quat; 3] {
    [
        exp(Vec3::new(0.4, -0.7, 0.2)),
        exp(Vec3::new(-0.8, 0.3, 0.6)),
        Quat::yaw(0.9) * exp(Vec3::new(0.2, 0.6, -0.5)),
    ]
}

#[test]
fn origins_have_closed_names_and_hub_default() {
    assert_eq!(BodyOrigin::default(), BodyOrigin::ViveHub);
    for origin in [BodyOrigin::ViveHub, BodyOrigin::Dongle] {
        assert_eq!(origin.to_string().parse(), Ok(origin));
    }
    for value in ["", "hub", "VIVE_HUB", "dongle "] {
        assert!(value.parse::<BodyOrigin>().is_err());
    }
    assert_eq!(BodyRotation::VIVE_HUB.to_string(), "+x-y-z");
}

#[test]
fn physical_origin_is_added_after_scale_in_each_position_basis() {
    let calibration = Calibration::new(30_f64.to_radians(), Vec3::new(1.0, 2.0, 3.0), 1.05);
    let yaw = Quat::yaw(calibration.yaw_rad).to_matrix();
    let position = Vec3::new(0.7, -0.4, 1.2);
    assert_eq!(VIVE_HUB_BODY_ORIGIN_M, Vec3::new(-0.017, 0.0095, 0.0155));
    for axes in ["+x+y+z", "+z+y-x", "+x+y-z"] {
        let map: AxisMap = axes.parse().unwrap();
        for rotation in rotations() {
            for body in [BodyRotation::IDENTITY, BodyRotation::VIVE_HUB] {
                let old = calibration.apply(Pose {
                    position: map.apply_position(position),
                    rotation: body.apply_rotation(map.apply_rotation(rotation)),
                });
                let offset = BodyOrigin::ViveHub.displacement(map, calibration, rotation);
                let expected = yaw * map.matrix() * position * 1.05
                    + calibration.translation
                    + yaw * map.matrix() * rotation.to_matrix() * Vec3::new(-0.017, 0.0095, 0.0155);
                assert!((old.position + offset - expected).norm() < 1e-12);
                assert_eq!(
                    BodyOrigin::Dongle.displacement(map, calibration, rotation),
                    Vec3::ZERO
                );
                assert_eq!(
                    offset,
                    BodyOrigin::ViveHub.displacement(
                        map,
                        Calibration::new(calibration.yaw_rad, Vec3::ZERO, 7.0),
                        rotation,
                    ),
                );
            }
        }
    }
}

#[test]
fn origin_velocity_is_the_derivative_including_reflections() {
    let calibration = Calibration::new(30_f64.to_radians(), Vec3::new(1.0, 2.0, 3.0), 1.05);
    let omega = Vec3::new(0.7, -0.4, 1.1);
    let dt = 1e-4;
    for axes in ["+x+y+z", "+z+y-x", "+x+y-z"] {
        let map = axes.parse().unwrap();
        for rotation in rotations() {
            let offset = BodyOrigin::ViveHub.displacement(map, calibration, rotation);
            let next =
                BodyOrigin::ViveHub.displacement(map, calibration, rotation * exp(omega * dt));
            let velocity = BodyOrigin::ViveHub.velocity(map, calibration, rotation, omega);
            assert!(((next - offset) * dt.recip() - velocity).norm() < 1e-5);
            assert_eq!(
                BodyOrigin::Dongle.velocity(map, calibration, rotation, omega),
                Vec3::ZERO
            );
        }
    }
}
