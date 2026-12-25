//! Coordinate transforms and tracking-state conversion for OpenUT poses.

mod axis;
pub mod calib;
mod eigen;
pub mod estimate;
pub mod fingerprint;
mod hold;
mod linalg;
mod math;
mod origin;
pub mod origin_change;
mod transform;

pub use axis::{AxisGroup, AxisMap, BodyRotation, Handedness, ParseAxisError, SignedAxis};
pub use eigen::symmetric_eigen;
pub use hold::{HeldPose, PoseHold, RotationOnlyLoss, RotationReturn};
pub use math::{Mat3, Quat, Vec3};
pub use origin::{BodyOrigin, ParseBodyOriginError, VIVE_HUB_BODY_ORIGIN_M};
pub use transform::Calibration;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub position: Vec3,
    pub rotation: Quat,
}

/// Maps body angular velocity into the same world space as the outgoing pose.
/// `rotation` is the raw unit orientation of this sample, before axis remapping.
/// Angular velocity is axial, so reflections reverse its sign. Calibration
/// scale/translation and the fixed body rotation do not affect it.
pub fn body_angular_velocity(
    map: AxisMap,
    calibration: Calibration,
    rotation: Quat,
    angular_velocity: Vec3,
) -> Vec3 {
    Quat::yaw(calibration.yaw_rad).rotate(map.apply_position(rotation.rotate(angular_velocity)))
        * map.matrix().determinant()
}

/// Maps received body angular velocity into the outgoing device's local frame.
/// M is the position basis and N the fixed body rotation. Angular velocity is
/// axial, so the determinant also covers reflected bases. Calibration and the
/// raw orientation cancel: det(M) * N^T * M * omega.
pub fn local_angular_velocity(map: AxisMap, body: BodyRotation, angular_velocity: Vec3) -> Vec3 {
    (body.matrix().transpose() * map.apply_position(angular_velocity)) * map.matrix().determinant()
}
