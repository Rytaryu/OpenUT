//! Fixed physical device origins, applied after the calibration's scale.

use std::fmt;
use std::str::FromStr;

use crate::{AxisMap, Calibration, Quat, Vec3, body_angular_velocity};

/// VIVE Hub's device origin in the raw dongle body's coordinates, in metres.
pub const VIVE_HUB_BODY_ORIGIN_M: Vec3 = Vec3::new(-0.0170, 0.0095, 0.0155);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum BodyOrigin {
    #[default]
    ViveHub,
    Dongle,
}

impl BodyOrigin {
    /// A physical length: calibration yaw and the position basis apply, but
    /// calibration scale/translation and the output body rotation do not.
    pub fn displacement(self, map: AxisMap, calibration: Calibration, rotation: Quat) -> Vec3 {
        match self {
            Self::ViveHub => Quat::yaw(calibration.yaw_rad)
                .rotate(map.apply_position(rotation.rotate(VIVE_HUB_BODY_ORIGIN_M))),
            Self::Dongle => Vec3::ZERO,
        }
    }

    /// The origin's rotational velocity in output world coordinates. Callers
    /// validate the raw body rate and apply their tracking-state velocity gate.
    pub fn velocity(
        self,
        map: AxisMap,
        calibration: Calibration,
        rotation: Quat,
        angular_velocity: Vec3,
    ) -> Vec3 {
        match self {
            Self::ViveHub => body_angular_velocity(map, calibration, rotation, angular_velocity)
                .cross(self.displacement(map, calibration, rotation)),
            Self::Dongle => Vec3::ZERO,
        }
    }
}

impl fmt::Display for BodyOrigin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ViveHub => "vive_hub",
            Self::Dongle => "dongle",
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ParseBodyOriginError;

impl FromStr for BodyOrigin {
    type Err = ParseBodyOriginError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "vive_hub" => Ok(Self::ViveHub),
            "dongle" => Ok(Self::Dongle),
            _ => Err(ParseBodyOriginError),
        }
    }
}

impl fmt::Display for ParseBodyOriginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("expected vive_hub or dongle")
    }
}

impl std::error::Error for ParseBodyOriginError {}
