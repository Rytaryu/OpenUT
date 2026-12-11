//! I/O-free comparison of bundle Euler conventions with recorded orientations.

use std::fmt;
use std::str::FromStr;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ParseConventionError;

impl fmt::Display for ParseConventionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid orientation convention")
    }
}
impl std::error::Error for ParseConventionError {}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CameraAxis {
    PosX,
    NegX,
    PosY,
    #[default]
    NegY,
    PosZ,
    NegZ,
}

impl CameraAxis {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PosX => "+X",
            Self::NegX => "-X",
            Self::PosY => "+Y",
            Self::NegY => "-Y",
            Self::PosZ => "+Z",
            Self::NegZ => "-Z",
        }
    }

    fn vector(self) -> [f64; 3] {
        match self {
            Self::PosX => [1.0, 0.0, 0.0],
            Self::NegX => [-1.0, 0.0, 0.0],
            Self::PosY => [0.0, 1.0, 0.0],
            Self::NegY => [0.0, -1.0, 0.0],
            Self::PosZ => [0.0, 0.0, 1.0],
            Self::NegZ => [0.0, 0.0, -1.0],
        }
    }
}

impl fmt::Display for CameraAxis {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for CameraAxis {
    type Err = ParseConventionError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "+X" => Ok(Self::PosX),
            "-X" => Ok(Self::NegX),
            "+Y" => Ok(Self::PosY),
            "-Y" => Ok(Self::NegY),
            "+Z" => Ok(Self::PosZ),
            "-Z" => Ok(Self::NegZ),
            _ => Err(ParseConventionError),
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Term {
    axis: usize,
    angle: usize,
    negative: bool,
}

/// Three distinct signed angles and axes, in matrix multiplication order.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct EulerSpec([Term; 3]);

impl Default for EulerSpec {
    fn default() -> Self {
        Self([
            Term {
                axis: 1,
                angle: 0,
                negative: false,
            },
            Term {
                axis: 0,
                angle: 1,
                negative: false,
            },
            Term {
                axis: 2,
                angle: 2,
                negative: false,
            },
        ])
    }
}

impl EulerSpec {
    pub fn candidates() -> Vec<Self> {
        const ORDERS: [[usize; 3]; 6] = [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ];
        let mut result = Vec::with_capacity(288);
        for assignment in ORDERS {
            for order in ORDERS {
                for signs in 0..8 {
                    result.push(Self(std::array::from_fn(|index| Term {
                        axis: assignment[order[index]],
                        angle: order[index],
                        negative: signs & (1 << index) != 0,
                    })));
                }
            }
        }
        result.sort_by_cached_key(ToString::to_string);
        result
    }

    /// The input is [yaw, pitch, roll] in radians, already converted by CsvReader.
    pub fn rotation(self, angles_rad: [f64; 3]) -> Option<Rotation> {
        if !angles_rad.into_iter().all(f64::is_finite) {
            return None;
        }
        let mut quaternion = [1.0, 0.0, 0.0, 0.0];
        for term in self.0 {
            let angle = angles_rad[term.angle] * if term.negative { -0.5 } else { 0.5 };
            let (sin, cos) = angle.sin_cos();
            let mut factor = [cos, 0.0, 0.0, 0.0];
            factor[term.axis + 1] = sin;
            quaternion = multiply(quaternion, factor);
        }
        Rotation::from_quaternion(quaternion)
    }
}

impl FromStr for EulerSpec {
    type Err = ParseConventionError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let mut terms = Vec::new();
        let mut axes = 0_u8;
        let mut angles = 0_u8;
        for text in value.split(',') {
            let bytes = text.as_bytes();
            let axis = match bytes.first() {
                Some(b'X') => 0,
                Some(b'Y') => 1,
                Some(b'Z') => 2,
                _ => return Err(ParseConventionError),
            };
            let negative = match bytes.get(1) {
                Some(b'+') => false,
                Some(b'-') => true,
                _ => return Err(ParseConventionError),
            };
            let angle = match text.get(2..) {
                Some("yaw") => 0,
                Some("pitch") => 1,
                Some("roll") => 2,
                _ => return Err(ParseConventionError),
            };
            if terms.len() == 3 || axes & (1 << axis) != 0 || angles & (1 << angle) != 0 {
                return Err(ParseConventionError);
            }
            axes |= 1 << axis;
            angles |= 1 << angle;
            terms.push(Term {
                axis,
                angle,
                negative,
            });
        }
        let terms = terms.try_into().map_err(|_| ParseConventionError)?;
        Ok(Self(terms))
    }
}

impl fmt::Display for EulerSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, term) in self.0.iter().enumerate() {
            if index != 0 {
                f.write_str(",")?;
            }
            let axis = ["X", "Y", "Z"][term.axis];
            let angle = ["yaw", "pitch", "roll"][term.angle];
            write!(f, "{axis}{}{angle}", if term.negative { '-' } else { '+' })?;
        }
        Ok(())
    }
}

impl fmt::Debug for EulerSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// A normalized rotation. Debug deliberately omits its raw quaternion.
#[derive(Clone, Copy, PartialEq)]
pub struct Rotation([f64; 4]);

impl Rotation {
    pub fn from_quaternion(values: [f64; 4]) -> Option<Self> {
        if !values.into_iter().all(f64::is_finite) {
            return None;
        }
        let largest = values.into_iter().map(f64::abs).fold(0.0, f64::max);
        if largest == 0.0 {
            return None;
        }
        let scaled = values.map(|value| value / largest);
        let norm = scaled.into_iter().fold(0.0, f64::hypot);
        let mut quaternion = scaled.map(|value| value / norm);
        if quaternion
            .iter()
            .find(|value| **value != 0.0)
            .is_some_and(|value| value.is_sign_negative())
        {
            quaternion = quaternion.map(|value| -value);
        }
        Some(Self(quaternion))
    }

    pub const fn quaternion(self) -> [f64; 4] {
        self.0
    }

    pub fn apply(self, vector: [f64; 3]) -> [f64; 3] {
        let [w, x, y, z] = self.0;
        let twice = [
            2.0 * (y * vector[2] - z * vector[1]),
            2.0 * (z * vector[0] - x * vector[2]),
            2.0 * (x * vector[1] - y * vector[0]),
        ];
        [
            vector[0] + w * twice[0] + y * twice[2] - z * twice[1],
            vector[1] + w * twice[1] + z * twice[0] - x * twice[2],
            vector[2] + w * twice[2] + x * twice[1] - y * twice[0],
        ]
    }

    pub fn angle_deg(self, other: Self) -> f64 {
        let [w, x, y, z] = self.0;
        let relative = multiply([w, -x, -y, -z], other.0);
        let sine = relative[1].hypot(relative[2]).hypot(relative[3]);
        // Re-normalizing the same quaternion can leave a few product-roundoff
        // ulps here. Preserve an exact zero threshold for identical rotations.
        if sine <= 8.0 * f64::EPSILON {
            return 0.0;
        }
        (2.0 * sine.atan2(relative[0].abs())).to_degrees()
    }

    pub fn camera_direction(self, axis: CameraAxis) -> [f64; 3] {
        self.apply(axis.vector())
    }
}

impl fmt::Debug for Rotation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Rotation { .. }")
    }
}

fn multiply(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    let [w, x, y, z] = a;
    let [v, u, t, s] = b;
    [
        w * v - x * u - y * t - z * s,
        w * u + x * v + y * s - z * t,
        w * t - x * s + y * v + z * u,
        w * s + x * t - y * u + z * v,
    ]
}

pub(crate) fn vector_angle_deg(a: [f64; 3], b: [f64; 3]) -> f64 {
    let cross = [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    let sine = cross[0].hypot(cross[1]).hypot(cross[2]);
    let cosine = a.into_iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    if sine <= 8.0 * f64::EPSILON && cosine > 0.0 {
        return 0.0;
    }
    sine.atan2(cosine).to_degrees()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrientConfig {
    pub max_dt_s: f64,
    pub step_s: f64,
    pub max_rate_dps: f64,
    pub min_pairs: usize,
    pub max_deg: f64,
    pub margin_deg: f64,
}

impl Default for OrientConfig {
    fn default() -> Self {
        Self {
            max_dt_s: 0.02,
            step_s: 0.5,
            max_rate_dps: 30.0,
            min_pairs: 600,
            max_deg: 3.0,
            margin_deg: 5.0,
        }
    }
}

impl OrientConfig {
    pub fn validate(&self) -> Result<(), OrientError> {
        if self.min_pairs == 0
            || ![
                self.max_dt_s,
                self.max_rate_dps,
                self.max_deg,
                self.margin_deg,
            ]
            .into_iter()
            .all(|value| value.is_finite() && value >= 0.0)
            || !(self.step_s.is_finite() && self.step_s > 0.0)
        {
            return Err(OrientError::InvalidConfig);
        }
        to_micros(self.max_dt_s).map_err(|_| OrientError::InvalidConfig)?;
        if to_micros(self.step_s).map_err(|_| OrientError::InvalidConfig)? == 0 {
            return Err(OrientError::InvalidConfig);
        }
        Ok(())
    }
}

/// One readable, tracked bundle orientation; raw values are never Debug output.
#[derive(Clone, Copy, PartialEq)]
pub struct BundleOrientation {
    pub at: i64,
    pub angles_rad: [f64; 3],
}

impl fmt::Debug for BundleOrientation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BundleOrientation")
            .field("at", &self.at)
            .finish_non_exhaustive()
    }
}

/// Only the export boundary decides validity of the whole dongle pose.
#[derive(Clone, Copy, PartialEq)]
pub struct PoseOrientation {
    pub at: i64,
    pub rotation_wxyz: Option<[f64; 4]>,
    pub angular_velocity_rad_s: Option<[f64; 3]>,
    pub state: Option<i8>,
    pub valid: bool,
}

impl fmt::Debug for PoseOrientation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PoseOrientation")
            .field("at", &self.at)
            .field("state", &self.state)
            .field("valid", &self.valid)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Skipped {
    pub fast: u64,
    pub no_pose: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    FewPairs,
    NoMatch,
    Ambiguous,
}

impl Failure {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FewPairs => "few_pairs",
            Self::NoMatch => "no_match",
            Self::Ambiguous => "ambiguous",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub euler: EulerSpec,
    pub median_deg: f64,
    pub p95_deg: f64,
    pub camera_median_deg: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OrientReport {
    pub pairs: usize,
    pub skipped: Skipped,
    pub determined: bool,
    pub failed: Vec<Failure>,
    pub candidates: Vec<Candidate>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OrientError {
    InvalidConfig,
    TimeOverflow,
}

impl fmt::Display for OrientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidConfig => "invalid orientation configuration",
            Self::TimeOverflow => "orientation timestamp overflow",
        })
    }
}
impl std::error::Error for OrientError {}

struct ValidPose {
    at: i64,
    rotation: Rotation,
    rate_rad_s: f64,
}

struct Pair {
    angles_rad: [f64; 3],
    rotation: Rotation,
}

/// Positive offset moves the recording clock forward to the bundle clock.
/// Every result contains only convention names and aggregate angles/counts.
pub fn compare(
    bundle: &[BundleOrientation],
    poses: &[PoseOrientation],
    offset_s: f64,
    config: &OrientConfig,
    camera_axis: CameraAxis,
) -> Result<OrientReport, OrientError> {
    config.validate()?;
    let offset = to_micros(offset_s)?;
    let max_dt =
        u64::try_from(to_micros(config.max_dt_s)?).map_err(|_| OrientError::InvalidConfig)?;
    let step = to_micros(config.step_s)?;
    let mut valid = Vec::new();
    for pose in poses {
        if pose.state != Some(2) || !pose.valid {
            continue;
        }
        let Some(rotation) = pose.rotation_wxyz.and_then(Rotation::from_quaternion) else {
            continue;
        };
        let Some(rate) = pose
            .angular_velocity_rad_s
            .filter(|values| values.iter().all(|v| v.is_finite()))
        else {
            continue;
        };
        valid.push(ValidPose {
            at: pose
                .at
                .checked_add(offset)
                .ok_or(OrientError::TimeOverflow)?,
            rotation,
            rate_rad_s: rate[0].hypot(rate[1]).hypot(rate[2]),
        });
    }
    valid.sort_by(|a, b| {
        a.at.cmp(&b.at)
            .then_with(|| compare_values(a.rotation.0, b.rotation.0))
            .then_with(|| a.rate_rad_s.total_cmp(&b.rate_rad_s))
    });
    let slow: Vec<_> = (0..valid.len())
        .filter(|&index| valid[index].rate_rad_s <= config.max_rate_dps.to_radians())
        .collect();
    let mut rows: Vec<_> = bundle
        .iter()
        .filter(|row| row.angles_rad.into_iter().all(f64::is_finite))
        .collect();
    rows.sort_by(|a, b| {
        a.at.cmp(&b.at)
            .then_with(|| compare_values(a.angles_rad, b.angles_rad))
    });
    let mut skipped = Skipped::default();
    let mut last_bin = None;
    let mut pairs = Vec::new();
    for row in rows {
        let selected = nearest(&slow, row.at, |&index| valid[index].at)
            .filter(|&&index| valid[index].at.abs_diff(row.at) <= max_dt);
        let Some(&index) = selected else {
            if nearest(&valid, row.at, |pose| pose.at)
                .is_some_and(|pose| pose.at.abs_diff(row.at) <= max_dt)
            {
                skipped.fast = skipped.fast.saturating_add(1);
            } else {
                skipped.no_pose = skipped.no_pose.saturating_add(1);
            }
            continue;
        };
        let bin = row.at.div_euclid(step);
        if last_bin != Some(bin) {
            last_bin = Some(bin);
            pairs.push(Pair {
                angles_rad: row.angles_rad,
                rotation: valid[index].rotation,
            });
        }
    }
    let mut candidates = Vec::new();
    if !pairs.is_empty() {
        for euler in EulerSpec::candidates() {
            let mut errors = Vec::with_capacity(pairs.len());
            let mut cameras = Vec::with_capacity(pairs.len());
            for pair in &pairs {
                // Finite Euler angles and normalized factors always make a rotation.
                if let Some(rotation) = euler.rotation(pair.angles_rad) {
                    errors.push(rotation.angle_deg(pair.rotation));
                    cameras.push(vector_angle_deg(
                        rotation.camera_direction(camera_axis),
                        pair.rotation.camera_direction(camera_axis),
                    ));
                }
            }
            errors.sort_by(f64::total_cmp);
            cameras.sort_by(f64::total_cmp);
            if let (Some(median_deg), Some(camera_median_deg)) = (median(&errors), median(&cameras))
            {
                // ceil(0.95*n) = n - floor(n/20), without multiplying a large count.
                let p95_deg = errors[errors.len() - errors.len() / 20 - 1];
                candidates.push(Candidate {
                    euler,
                    median_deg,
                    p95_deg,
                    camera_median_deg,
                });
            }
        }
        candidates.sort_by(|a, b| {
            a.median_deg
                .total_cmp(&b.median_deg)
                .then_with(|| a.euler.to_string().cmp(&b.euler.to_string()))
        });
    }
    let mut failed = Vec::new();
    if pairs.len() < config.min_pairs {
        failed.push(Failure::FewPairs);
    }
    if candidates
        .first()
        .is_none_or(|best| best.median_deg > config.max_deg)
    {
        failed.push(Failure::NoMatch);
    }
    if candidates
        .first()
        .zip(candidates.get(1))
        .is_none_or(|(best, second)| second.median_deg - best.median_deg < config.margin_deg)
    {
        failed.push(Failure::Ambiguous);
    }
    candidates.truncate(5);
    Ok(OrientReport {
        pairs: pairs.len(),
        skipped,
        determined: failed.is_empty(),
        failed,
        candidates,
    })
}

fn compare_values<const N: usize>(a: [f64; N], b: [f64; N]) -> std::cmp::Ordering {
    a.into_iter()
        .zip(b)
        .map(|(a, b)| a.total_cmp(&b))
        .find(|order| !order.is_eq())
        .unwrap_or(std::cmp::Ordering::Equal)
}

fn nearest<T>(items: &[T], at: i64, time: impl Fn(&T) -> i64) -> Option<&T> {
    let after = items.partition_point(|item| time(item) <= at);
    let left = after.checked_sub(1).and_then(|index| items.get(index));
    let right = items.get(after);
    match (left, right) {
        (Some(a), Some(b)) => Some(
            if (time(a).abs_diff(at), time(a)) <= (time(b).abs_diff(at), time(b)) {
                a
            } else {
                b
            },
        ),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn median(values: &[f64]) -> Option<f64> {
    let middle = values.len() / 2;
    let upper = *values.get(middle)?;
    Some(if values.len().is_multiple_of(2) {
        values[middle - 1] * 0.5 + upper * 0.5
    } else {
        upper
    })
}

fn to_micros(seconds: f64) -> Result<i64, OrientError> {
    let rounded = (seconds * 1_000_000.0).round();
    if !rounded.is_finite() || rounded < i64::MIN as f64 || rounded >= i64::MAX as f64 {
        return Err(OrientError::TimeOverflow);
    }
    Ok(rounded as i64)
}
