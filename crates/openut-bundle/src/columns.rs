use std::collections::BTreeMap;
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Column {
    Time,
    Status,
    ImuPos,
    ImuRot,
    CvPos,
    CvRot,
    Inlier,
    Inlier0,
    Inlier1,
    Fov,
    Fov0,
    Fov1,
    Exp0,
    Exp1,
    Gain0,
    Gain1,
    Luma0,
    Luma1,
    ImuVel,
    CvVel,
    Blur,
    RelocTime,
    RelocRejected,
    RelocSuccess,
    TrackingState,
    MapState,
    MapStable,
}

impl Column {
    pub const ALL: [Self; 27] = [
        Self::Time,
        Self::Status,
        Self::ImuPos,
        Self::ImuRot,
        Self::CvPos,
        Self::CvRot,
        Self::Inlier,
        Self::Inlier0,
        Self::Inlier1,
        Self::Fov,
        Self::Fov0,
        Self::Fov1,
        Self::Exp0,
        Self::Exp1,
        Self::Gain0,
        Self::Gain1,
        Self::Luma0,
        Self::Luma1,
        Self::ImuVel,
        Self::CvVel,
        Self::Blur,
        Self::RelocTime,
        Self::RelocRejected,
        Self::RelocSuccess,
        Self::TrackingState,
        Self::MapState,
        Self::MapStable,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Time => "time",
            Self::Status => "status",
            Self::ImuPos => "imu_pos",
            Self::ImuRot => "imu_rot",
            Self::CvPos => "cv_pos",
            Self::CvRot => "cv_rot",
            Self::Inlier => "inlier",
            Self::Inlier0 => "inlier0",
            Self::Inlier1 => "inlier1",
            Self::Fov => "fov",
            Self::Fov0 => "fov0",
            Self::Fov1 => "fov1",
            Self::Exp0 => "exp0",
            Self::Exp1 => "exp1",
            Self::Gain0 => "gain0",
            Self::Gain1 => "gain1",
            Self::Luma0 => "luma0",
            Self::Luma1 => "luma1",
            Self::ImuVel => "imu_vel",
            Self::CvVel => "cv_vel",
            Self::Blur => "blur",
            Self::RelocTime => "reloc_time",
            Self::RelocRejected => "reloc_rejected",
            Self::RelocSuccess => "reloc_success",
            Self::TrackingState => "tracking_state",
            Self::MapState => "map_state",
            Self::MapStable => "map_stable",
        }
    }

    pub const fn required(self) -> bool {
        matches!(
            self,
            Self::Time | Self::Status | Self::ImuPos | Self::Inlier
        )
    }

    pub const fn arity(self) -> usize {
        if matches!(
            self,
            Self::ImuPos | Self::ImuRot | Self::CvPos | Self::CvRot
        ) {
            3
        } else {
            1
        }
    }
}

impl fmt::Display for Column {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unit {
    Unitless,
    Millimetres,
    Metres,
    Degrees,
    Radians,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MissingColumn {
    pub column: Column,
    pub names: Vec<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ColumnsReport {
    pub found: Vec<Column>,
    pub missing: Vec<Column>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ColumnOverrideError {
    pub column: Column,
}

impl fmt::Display for ColumnOverrideError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid column override: {}", self.column)
    }
}
impl std::error::Error for ColumnOverrideError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ColumnSpec {
    pub names: Vec<String>,
    pub unit: Unit,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Columns {
    pub(crate) specs: BTreeMap<Column, ColumnSpec>,
}

impl Default for Columns {
    fn default() -> Self {
        use Column::*;
        use Unit::*;
        let defaults: [(Column, &[&str], Unit); 27] = [
            (Time, &["SYS_ENQTS"], Unitless),
            (Status, &["pose_tracking_status"], Unitless),
            (
                ImuPos,
                &["IMU_pose_x", "IMU_pose_y", "IMU_pose_z"],
                Millimetres,
            ),
            (ImuRot, &["IMU_Yaw", "IMU_Pitch", "IMU_Roll"], Degrees),
            (
                CvPos,
                &["CV_pose_x (mm)", "CV_pose_y", "CV_pose_z"],
                Millimetres,
            ),
            (CvRot, &["CV_Yaw", "CV_Pitch", "CV_Roll"], Degrees),
            (Inlier, &["inlier"], Unitless),
            (Inlier0, &["inlier[0]"], Unitless),
            (Inlier1, &["inlier[1]"], Unitless),
            (Fov, &["FOV"], Unitless),
            (Fov0, &["FOV[0]"], Unitless),
            (Fov1, &["FOV[1]"], Unitless),
            (Exp0, &["Exp[0]"], Unitless),
            (Exp1, &["Exp[1]"], Unitless),
            (Gain0, &["Gain[0]"], Unitless),
            (Gain1, &["Gain[1]"], Unitless),
            (Luma0, &["CurLuma[0]"], Unitless),
            (Luma1, &["CurLuma[1]"], Unitless),
            (ImuVel, &["ImuVel"], Unitless),
            (CvVel, &["CVVel"], Unitless),
            (Blur, &["Blur"], Unitless),
            (RelocTime, &["RelocTime"], Unitless),
            (RelocRejected, &["reloc_rejected"], Unitless),
            (RelocSuccess, &["reloc_success_total"], Unitless),
            (TrackingState, &["TrackingState"], Unitless),
            (MapState, &["MapState"], Unitless),
            (MapStable, &["map_stable"], Unitless),
        ];
        Self {
            specs: defaults
                .into_iter()
                .map(|(column, names, unit)| {
                    (
                        column,
                        ColumnSpec {
                            names: names.iter().map(|name| (*name).to_owned()).collect(),
                            unit,
                        },
                    )
                })
                .collect(),
        }
    }
}

impl Columns {
    pub fn names(&self, column: Column) -> &[String] {
        &self.specs[&column].names
    }
    pub fn unit(&self, column: Column) -> Unit {
        self.specs[&column].unit
    }

    pub fn set_names<S: Into<String>>(
        &mut self,
        column: Column,
        names: impl IntoIterator<Item = S>,
    ) -> Result<(), ColumnOverrideError> {
        let names: Vec<String> = names
            .into_iter()
            .map(Into::into)
            .map(|name: String| name.trim().to_owned())
            .collect();
        if names.len() != column.arity() || names.iter().any(String::is_empty) {
            return Err(ColumnOverrideError { column });
        }
        self.specs
            .get_mut(&column)
            .expect("the fixed column table is complete")
            .names = names;
        Ok(())
    }

    pub fn set_unit(&mut self, column: Column, unit: Unit) -> Result<(), ColumnOverrideError> {
        let valid = match column {
            Column::ImuPos | Column::CvPos => matches!(unit, Unit::Millimetres | Unit::Metres),
            Column::ImuRot | Column::CvRot => matches!(unit, Unit::Degrees | Unit::Radians),
            _ => unit == Unit::Unitless,
        };
        if !valid {
            return Err(ColumnOverrideError { column });
        }
        self.specs
            .get_mut(&column)
            .expect("the fixed column table is complete")
            .unit = unit;
        Ok(())
    }
}
