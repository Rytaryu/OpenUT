use crate::calib_flow::CalibrationFlowConfig;
use openut_space::calib::{
    FigureEightDiagnostics, OverlapInterval, OverlapStatistics, OverlapTransform, ScaleEstimator,
    ScaleMethod,
};
use openut_space::{AxisMap, Calibration, Vec3};
use serde::Deserialize;
use std::time::Duration;

/// The method order used by the design's comparison table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Method {
    Saved,
    Scale1,
    Joint3,
    Static3,
    Static5,
    Static10,
    StaticNone,
    Accel3,
    Accel5,
    Accel10,
    AccelNone,
    Hist2,
    Hist3,
    Hist5,
    Hist,
}

impl Method {
    pub const ALL: [Self; 15] = [
        Self::Saved,
        Self::Scale1,
        Self::Joint3,
        Self::Static3,
        Self::Static5,
        Self::Static10,
        Self::StaticNone,
        Self::Accel3,
        Self::Accel5,
        Self::Accel10,
        Self::AccelNone,
        Self::Hist2,
        Self::Hist3,
        Self::Hist5,
        Self::Hist,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Saved => "saved",
            Self::Scale1 => "scale1",
            Self::Joint3 => "joint-3",
            Self::Static3 => "static-3",
            Self::Static5 => "static-5",
            Self::Static10 => "static-10",
            Self::StaticNone => "static-none",
            Self::Accel3 => "accel-3",
            Self::Accel5 => "accel-5",
            Self::Accel10 => "accel-10",
            Self::AccelNone => "accel-none",
            Self::Hist2 => "hist-2",
            Self::Hist3 => "hist-3",
            Self::Hist5 => "hist-5",
            Self::Hist => "hist",
        }
    }

    pub fn history_sd(self) -> Option<f64> {
        match self {
            Self::Hist2 => Some(0.02),
            Self::Hist3 => Some(0.03),
            Self::Hist5 => Some(0.05),
            _ => None,
        }
    }

    /// Parses a selection without sorting it or accepting repeated method names.
    pub fn parse_list(value: &str) -> Option<Vec<Self>> {
        let mut selected = Vec::new();
        for name in value.split(',') {
            let method = Self::ALL.into_iter().find(|method| method.name() == name)?;
            if selected.contains(&method) {
                return None;
            }
            selected.push(method);
        }
        (!selected.is_empty()).then_some(selected)
    }

    /// Apply only the fields defining the method, after common replay overrides.
    pub fn configure(self, config: &mut CalibrationFlowConfig) {
        if self == Self::Saved {
            return;
        }
        config.fit.scale_prior_center = 1.0;
        config.fit.scale_method = if self == Self::Joint3 {
            ScaleMethod::Joint
        } else {
            ScaleMethod::Staged
        };
        config.fit.min_scale = if self == Self::Joint3 { 0.9 } else { 0.85 };
        config.fit.max_scale = if self == Self::Joint3 { 1.1 } else { 1.15 };
        // T1 is extracted from the staged replay without changing its other settings.
        if self == Self::Scale1 {
            return;
        }
        config.fit.scale_estimator = if matches!(
            self,
            Self::Accel3
                | Self::Accel5
                | Self::Accel10
                | Self::AccelNone
                | Self::Hist2
                | Self::Hist3
                | Self::Hist5
                | Self::Hist
        ) {
            ScaleEstimator::Accel
        } else {
            ScaleEstimator::Static
        };
        config.fit.scale_prior_sd = match self {
            Self::Joint3 | Self::Static3 | Self::Accel3 => 0.03,
            Self::Static5 | Self::Accel5 | Self::Hist2 | Self::Hist3 | Self::Hist5 | Self::Hist => {
                0.05
            }
            Self::Static10 | Self::Accel10 => 0.10,
            Self::StaticNone | Self::AccelNone => 1000.0,
            Self::Saved | Self::Scale1 => unreachable!(),
        };
    }
}

#[derive(Clone, Debug)]
pub struct MethodOutcome {
    pub transform: Option<OverlapTransform>,
    /// None also covers a missing saved transform, which is not a replay failure.
    pub failure: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SyntheticTruth {
    pub scale: f64,
    pub yaw_rad: f64,
    pub translation: [f64; 3],
    pub delay_s: f64,
    pub hand_map_m: [f64; 3],
}

impl SyntheticTruth {
    pub(super) fn valid(&self) -> bool {
        self.scale.is_finite()
            && self.scale > 0.0
            && self.yaw_rad.is_finite()
            && self
                .translation
                .iter()
                .chain(&self.hand_map_m)
                .all(|n| n.is_finite())
            && self.delay_s.is_finite()
            && (i32::MIN as f64..=i32::MAX as f64).contains(&(self.delay_s * 1000.0).round())
    }

    pub fn transform(&self) -> OverlapTransform {
        OverlapTransform {
            axis_map: AxisMap::IDENTITY,
            calibration: Calibration {
                scale: self.scale,
                yaw_rad: self.yaw_rad,
                translation: Vec3::new(
                    self.translation[0],
                    self.translation[1],
                    self.translation[2],
                ),
            },
            position_offset_ms: (self.delay_s * 1000.0).round() as i32,
        }
    }

    pub(super) fn hand(&self) -> Vec3 {
        Vec3::new(self.hand_map_m[0], self.hand_map_m[1], self.hand_map_m[2])
    }
}

#[derive(Clone, Debug)]
pub struct RecordReport {
    pub file_name: String,
    pub exclusion: Option<String>,
    pub diagnostics: Option<FigureEightDiagnostics>,
    pub diagnostic_failure: Option<String>,
    pub interval: Option<OverlapInterval>,
    pub methods: Vec<MethodOutcome>,
    pub synthetic_truth: Option<SyntheticTruth>,
    pub completed: bool,
    pub history: Option<super::history::HistoryReport>,
    pub after_reference: Option<
        Result<openut_space::calib::AfterReferenceScale, openut_space::calib::AfterReferenceError>,
    >,
    pub after_reference_failure: Option<String>,
}

/// One source transform set evaluated on one target's anchor-selected interval.
#[derive(Clone, Debug)]
pub struct EvaluationCell {
    pub source: usize,
    pub target: usize,
    /// Exact common controller-time mask, shared by every available method.
    pub controller_times: Vec<Duration>,
    /// Order matches ComparisonReport.methods; failed/missing methods are None.
    pub statistics: Vec<Option<OverlapStatistics>>,
    pub failure: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ComparisonReport {
    pub methods: Vec<Method>,
    pub records: Vec<RecordReport>,
    pub cells: Vec<EvaluationCell>,
    pub diagnostics_replayed: bool,
}
