//! Recording-aware numeric projections for offline bundle comparison.
//! Coordinates and unknown bytes are available only to in-memory reducers;
//! Debug output deliberately contains neither them nor tracker identifiers.

use std::fmt;

use crate::decode::{Decoder, DongleEvent, PoseSample, declared_report, normalize, pose_payload};
use crate::record::TrackerLabel;

/// Independent reasons a pose fails the shared recording-export checks.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PoseFailures {
    pub over_100m: bool,
    pub rotation: bool,
    pub other: bool,
}

impl PoseFailures {
    pub fn any(self) -> bool {
        self.over_100m || self.rotation || self.other
    }
}

/// Opaque unknown payload bytes. Never format these values into public output.
#[derive(Clone, Eq, PartialEq)]
pub struct RawBytes(Vec<u8>);

impl RawBytes {
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for RawBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawBytes")
            .field("len", &self.0.len())
            .finish()
    }
}

/// A supported-length pose retains finite positions even when export checks fail.
/// An unsupported-length body has no position; a short body has no tracking state.
#[derive(Clone, PartialEq)]
pub struct PoseProjection {
    pub tracker: Option<TrackerLabel>,
    pub payload_len: usize,
    pub position_m: Option<[f64; 3]>,
    pub rotation_wxyz: Option<[f64; 4]>,
    pub velocity_m_s: Option<[f64; 3]>,
    pub angular_velocity_rad_s: Option<[f64; 3]>,
    pub tracking_status: Option<i8>,
    pub tracking_flags: u8,
    pub failures: PoseFailures,
    tail: RawBytes,
}

impl PoseProjection {
    /// Unknown bytes at zero-based pose payload offsets 37 and later.
    pub fn tail(&self) -> &[u8] {
        self.tail.as_bytes()
    }
}

impl fmt::Debug for PoseProjection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PoseProjection")
            .field("tracker", &self.tracker)
            .field("payload_len", &self.payload_len)
            .field("tracking_status", &self.tracking_status)
            .field("tracking_flags", &self.tracking_flags)
            .field("failures", &self.failures)
            .field("tail_len", &self.tail.0.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ReportProjection {
    Pose(PoseProjection),
    /// Complete 0x29 body, excluding its four-byte common report header.
    Unclassified(RawBytes),
    Other,
}

/// Feed every report in recording order before filtering a selected A-Z label.
/// This mirrors export aliases, including full headers with malformed bodies.
pub struct RecordingDecoder {
    decoder: Decoder,
}

impl RecordingDecoder {
    pub fn new(anonymized: bool) -> Self {
        Self {
            decoder: Decoder::for_recording(anonymized),
        }
    }

    pub fn decode(&mut self, bytes: &[u8]) -> ReportProjection {
        let event = self.decoder.decode(bytes);
        let report = normalize(bytes);
        if report.first() == Some(&0x29) {
            return declared_report(report)
                .ok()
                .and_then(|report| report.get(4..))
                .map(|body| ReportProjection::Unclassified(RawBytes(body.to_vec())))
                .unwrap_or(ReportProjection::Other);
        }
        if report.first() != Some(&0x28) {
            return ReportProjection::Other;
        }
        // Register malformed text/unknown-payload headers too, as export does.
        let tracker = self.decoder.tracker_data_label(bytes);
        let Some(header) = report.get(..12) else {
            return ReportProjection::Other;
        };
        if u16::from_le_bytes([header[9], header[10]]) != 0x0110 {
            return ReportProjection::Other;
        }
        let payload_len = usize::from(header[11]);
        let payload = pose_payload(bytes);
        let sample = match &event {
            DongleEvent::Pose { sample, .. } => Some(sample),
            _ => None,
        };
        let position_m = sample
            .filter(|_| matches!(payload_len, 37 | 39 | 50))
            .filter(|sample| sample.position_m.iter().all(|value| value.is_finite()))
            .map(|sample| sample.position_m.map(f64::from));
        let rotation_wxyz = sample
            .filter(|_| matches!(payload_len, 37 | 39 | 50))
            .filter(|sample| sample.rotation_wxyz.iter().all(|value| value.is_finite()))
            .map(|sample| sample.rotation_wxyz.map(f64::from));
        let angular_velocity_rad_s = sample
            .filter(|_| matches!(payload_len, 37 | 39 | 50))
            .filter(|sample| {
                sample
                    .angular_velocity_rad_s
                    .iter()
                    .all(|value| value.is_finite())
            })
            .map(|sample| sample.angular_velocity_rad_s.map(f64::from));
        let velocity_m_s = sample
            .filter(|_| matches!(payload_len, 37 | 39 | 50))
            .filter(|sample| sample.velocity_m_s.iter().all(|value| value.is_finite()))
            .map(|sample| sample.velocity_m_s.map(f64::from));
        ReportProjection::Pose(PoseProjection {
            tracker,
            payload_len,
            position_m,
            rotation_wxyz,
            velocity_m_s,
            angular_velocity_rad_s,
            tracking_status: sample.map(|sample| sample.tracking_status),
            tracking_flags: sample.map_or(0, |sample| sample.tracking_flags),
            failures: pose_failures(payload_len, sample),
            tail: RawBytes(
                payload
                    .and_then(|payload| payload.get(37..))
                    .unwrap_or_default()
                    .to_vec(),
            ),
        })
    }
}

/// The same predicate supplies export's allowlist and raw-range failure counts.
/// Byte zero is a sequence counter; it is not a tracker slot.
pub(crate) fn pose_failures(payload_len: usize, sample: Option<&PoseSample>) -> PoseFailures {
    if !matches!(payload_len, 37 | 39 | 50) {
        return PoseFailures {
            other: true,
            ..PoseFailures::default()
        };
    }
    let Some(sample) = sample else {
        return PoseFailures {
            other: true,
            ..PoseFailures::default()
        };
    };
    let position_finite = sample.position_m.iter().all(|value| value.is_finite());
    let rotation_finite = sample.rotation_wxyz.iter().all(|value| value.is_finite());
    let norm_squared = |values: &[f32]| {
        values
            .iter()
            .map(|&value| f64::from(value).powi(2))
            .sum::<f64>()
    };
    let position = norm_squared(&sample.position_m);
    let rotation = norm_squared(&sample.rotation_wxyz);
    PoseFailures {
        over_100m: position_finite && position > 100.0_f64.powi(2),
        rotation: rotation_finite
            && !((0.9_f64.powi(2)..=1.1_f64.powi(2)).contains(&rotation)
                || (position == 0.0 && rotation == 0.0)),
        other: !(-1..=4).contains(&sample.tracking_status)
            || !position_finite
            || !rotation_finite
            || !sample
                .velocity_m_s
                .iter()
                .chain(&sample.angular_velocity_rad_s)
                .all(|value| value.is_finite()),
    }
}
