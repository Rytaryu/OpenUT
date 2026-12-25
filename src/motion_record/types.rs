//! Version-one wire values. Runtime collection and storage are separate work.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize, Serializer, ser::Error};

pub const FORMAT: &str = "openut.motion-record";
pub const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Row {
    Header(Header),
    Pose(Pose),
    Vr(Vr),
    Est(Est),
    Setting(Setting),
    Host(Host),
    Restart(Restart),
    Space(Space),
    #[serde(rename = "steamvr")]
    SteamVr(SteamVr),
    Gap(Gap),
    Clock(Clock),
    Footer(Footer),
}

impl Row {
    pub fn t(&self) -> Option<u64> {
        match self {
            Self::Header(_) => None,
            Self::Pose(row) => Some(row.t),
            Self::Vr(row) => Some(row.t),
            Self::Est(row) => Some(row.t),
            Self::Setting(row) => Some(row.t),
            Self::Host(row) => Some(row.t),
            Self::Restart(row) => Some(row.t),
            Self::Space(row) => Some(row.t),
            Self::SteamVr(row) => Some(row.t),
            Self::Gap(row) => Some(row.t),
            Self::Clock(row) => Some(row.t),
            Self::Footer(row) => Some(row.t),
        }
    }
}

/// A successfully persisted UI change, stamped at its first affected pose.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setting {
    pub t: u64,
    pub estimate_mode: crate::config::EstimateMode,
}

/// OpenUT made this connected, already tracked device the host, stamped at the
/// input it was handled with. A replay needs it to keep the same learning.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Host {
    pub t: u64,
    pub dev: u8,
}

/// OpenUT repeated the start commands of this device's current role during a
/// long loss. Stamped and replayed like a new host, but the host stays the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Restart {
    pub t: u64,
    pub dev: u8,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Header {
    pub format: String,
    pub version: u32,
    pub tool: String,
    pub session: String,
    pub started_wall_ms: u64,
    pub dongle_session: Option<String>,
    pub vr_rate_hz: u32,
    pub settings: Settings,
}

impl Header {
    pub fn new(
        tool_version: &str,
        session: String,
        started_wall_ms: u64,
        dongle_session: Option<String>,
        settings: Settings,
    ) -> Self {
        Self {
            format: FORMAT.to_owned(),
            version: VERSION,
            tool: format!("openut {tool_version}"),
            session,
            started_wall_ms,
            dongle_session,
            vr_rate_hz: 60,
            settings,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub send_velocity: bool,
    pub angular_velocity: AngularVelocity,
    pub extra_prediction_ms: u8,
    pub stop_horizon_ms: u64,
    #[serde(default)]
    pub estimate_mode: crate::config::EstimateMode,
    #[serde(default)]
    pub estimate_report: crate::config::EstimateReport,
    #[serde(default)]
    pub estimate_runaway: bool,
    #[serde(default)]
    pub estimate_method: crate::config::EstimateMethod,
    #[serde(default)]
    pub estimate_gate: crate::config::EstimateGate,
    #[serde(default = "legacy_turn_deg")]
    pub estimate_turn_torso_deg: u16,
    #[serde(default = "legacy_turn_deg")]
    pub estimate_turn_foot_deg: u16,
    #[serde(default = "legacy_turn_deg")]
    pub estimate_turn_undecided_deg: u16,
}

fn legacy_turn_deg() -> u16 {
    10
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AngularVelocity {
    Off,
    Body,
    Local,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pose {
    pub t: u64,
    pub slot: char,
    pub dev: Option<u8>,
    pub seq: u8,
    pub st: i8,
    pub fl: u8,
    #[serde(serialize_with = "finite_optional")]
    pub p: Option<[f32; 3]>,
    #[serde(serialize_with = "finite_optional")]
    pub q: Option<[f32; 4]>,
    #[serde(serialize_with = "finite_optional")]
    pub v: Option<[f32; 3]>,
    #[serde(serialize_with = "finite_optional")]
    pub w: Option<[f32; 3]>,
    pub tt: u16,
    pub out: Option<OutputPose>,
}

impl Pose {
    /// Copies only the specified values, never report bytes or device names.
    pub fn from_sample(
        t: u64,
        slot: openut_dongle::record::TrackerLabel,
        dev: Option<u8>,
        sample: &openut_dongle::decode::PoseSample,
        out: Option<&openut_bridge::Pose>,
    ) -> Self {
        Self {
            t,
            slot: slot.0,
            dev,
            seq: sample.sequence,
            st: sample.tracking_status,
            fl: sample.tracking_flags,
            p: finite(sample.position_m),
            q: finite(sample.rotation_wxyz),
            v: finite(sample.velocity_m_s),
            w: finite(sample.angular_velocity_rad_s),
            tt: u16::from_le_bytes(sample.unknown_34_35),
            out: out.map(OutputPose::from),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutputPose {
    pub s: u8,
    #[serde(serialize_with = "finite_optional")]
    pub p: Option<[f32; 3]>,
    #[serde(serialize_with = "finite_optional")]
    pub q: Option<[f32; 4]>,
}

impl From<&openut_bridge::Pose> for OutputPose {
    fn from(pose: &openut_bridge::Pose) -> Self {
        Self {
            s: pose.state as u8,
            p: finite(pose.position),
            q: finite(pose.rotation),
        }
    }
}

/// Coordinate-free estimator transitions; outgoing positions remain in `pose.out`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Est {
    pub t: u64,
    pub dev: u32,
    pub event: String,
    #[serde(rename = "ref")]
    pub reference: Option<String>,
    pub score_mm: Option<u64>,
    pub offset_mm: u64,
    pub reason: Option<String>,
}

impl From<openut_space::estimate::Event> for Est {
    fn from(value: openut_space::estimate::Event) -> Self {
        use openut_space::estimate::{EventKind, Reason};
        Self {
            t: value.at_us,
            dev: value.dev,
            event: match value.kind {
                EventKind::Start => "start",
                EventKind::Hold => "hold",
                EventKind::Switch => "switch",
                EventKind::Resume => "resume",
                EventKind::Recover => "recover",
                EventKind::Tracked => "tracked",
                EventKind::Runaway => "runaway",
                EventKind::Reset => "reset",
            }
            .to_owned(),
            reference: value.reference.map(|id| id.name()),
            score_mm: value.score_mm,
            offset_mm: value.offset_mm,
            reason: value.reason.map(|reason| {
                match reason {
                    Reason::Calibration => "calibration",
                    Reason::SpaceChange => "space_change",
                    Reason::Reconnect => "reconnect",
                    Reason::State3 => "state3",
                    Reason::Outlier => "outlier",
                    Reason::RefLost => "ref_lost",
                    Reason::NoModel => "no_model",
                    Reason::NotReady => "not_ready",
                    Reason::Still => "still",
                    Reason::Ood => "ood",
                    Reason::Far => "far",
                    Reason::Residual => "residual",
                    Reason::Agreed => "agreed",
                    Reason::Timeout => "timeout",
                    Reason::Runaway => "runaway",
                    Reason::Guarded => "guarded",
                    Reason::Return => "return",
                    Reason::Continued => "continued",
                    Reason::Near => "near",
                }
                .to_owned()
            }),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Vr {
    pub t: u64,
    pub dev: Vec<VrDevice>,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct VrDevice {
    pub i: u32,
    pub c: DeviceClass,
    pub hand: Option<Hand>,
    pub on: bool,
    pub ok: bool,
    pub r: i32,
    #[serde(default)]
    pub worn: Option<bool>,
    pub p: Option<[f32; 3]>,
    pub q: Option<[f32; 4]>,
}

impl VrDevice {
    pub fn new(i: u32, c: DeviceClass, hand: Option<Hand>, on: bool, ok: bool, r: i32) -> Self {
        Self {
            i,
            c,
            hand,
            on,
            ok,
            r,
            worn: None,
            p: None,
            q: None,
        }
    }

    /// Disconnected or non-finite samples carry neither coordinate field.
    pub fn with_pose(mut self, position: [f32; 3], rotation: [f32; 4]) -> Self {
        self.p = None;
        self.q = None;
        if self.on && position.into_iter().chain(rotation).all(f32::is_finite) {
            self.p = Some(position);
            self.q = Some(rotation);
        }
        self
    }
}

impl Serialize for VrDevice {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("i", &self.i)?;
        map.serialize_entry("c", &self.c)?;
        if let Some(hand) = self.hand {
            map.serialize_entry("hand", &hand)?;
        }
        map.serialize_entry("on", &self.on)?;
        map.serialize_entry("ok", &self.ok)?;
        map.serialize_entry("r", &self.r)?;
        if self.c == DeviceClass::Hmd
            && let Some(worn) = self.worn
        {
            map.serialize_entry("worn", &worn)?;
        }
        if self.on
            && let Some((position, rotation)) = self.p.zip(self.q)
            && position.into_iter().chain(rotation).all(f32::is_finite)
        {
            map.serialize_entry("p", &position)?;
            map.serialize_entry("q", &rotation)?;
        }
        map.end()
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceClass {
    Hmd,
    Controller,
    Tracker,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Hand {
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Space {
    pub t: u64,
    pub cause: SpaceCause,
    pub axis_map: String,
    pub calibration: Option<Calibration>,
    pub body_rotation: String,
    pub body_origin: BodyOrigin,
    #[serde(serialize_with = "finite_array")]
    pub origin_offset: [f64; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Calibration {
    #[serde(serialize_with = "finite_number")]
    pub yaw_rad: f64,
    #[serde(serialize_with = "finite_array")]
    pub translation: [f64; 3],
    #[serde(serialize_with = "finite_number")]
    pub scale: f64,
}

impl From<openut_space::Calibration> for Calibration {
    fn from(calibration: openut_space::Calibration) -> Self {
        let position = calibration.translation;
        Self {
            yaw_rad: calibration.yaw_rad,
            translation: [position.x, position.y, position.z],
            scale: calibration.scale,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpaceCause {
    Start,
    Calibration,
    File,
    SpaceChange,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyOrigin {
    ViveHub,
    Dongle,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SteamVr {
    pub t: u64,
    pub event: SteamVrEvent,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cause: Option<SteamVrCause>,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SteamVrEvent {
    Connected,
    Disconnected,
    SpaceChanged,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub enum SteamVrCause {
    #[serde(rename = "connection")]
    Connection,
    ChaperoneUniverseHasChanged,
    ChaperoneRoomSetupCommitted,
    StandingZeroPoseReset,
    #[serde(rename = "event")]
    UnknownEvent,
}

impl From<openut_space::fingerprint::SpaceChangeCause> for SteamVrCause {
    fn from(cause: openut_space::fingerprint::SpaceChangeCause) -> Self {
        use openut_space::fingerprint::SpaceChangeCause as Cause;
        match cause {
            // Settling is a connection-phase observation, not a new recorded event.
            Cause::Connection | Cause::ConnectionSettled => Self::Connection,
            Cause::ChaperoneUniverseHasChanged => Self::ChaperoneUniverseHasChanged,
            Cause::ChaperoneRoomSetupCommitted => Self::ChaperoneRoomSetupCommitted,
            Cause::StandingZeroPoseReset => Self::StandingZeroPoseReset,
            Cause::UnknownEvent => Self::UnknownEvent,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Gap {
    pub t: u64,
    pub items: u64,
    pub reason: GapReason,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub src: Option<GapSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_lost: Option<bool>,
}

impl Gap {
    pub fn main_queue(t: u64, items: u64, space_lost: bool) -> Self {
        Self {
            t,
            items,
            reason: GapReason::Queue,
            src: Some(GapSource::Main),
            space_lost: Some(space_lost),
        }
    }
    pub fn client_queue(t: u64, items: u64) -> Self {
        Self {
            t,
            items,
            reason: GapReason::Queue,
            src: Some(GapSource::Client),
            space_lost: None,
        }
    }
    pub fn limit(t: u64, items: u64) -> Self {
        Self {
            t,
            items,
            reason: GapReason::Limit,
            src: None,
            space_lost: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GapReason {
    Queue,
    Limit,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GapSource {
    Main,
    Client,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Clock {
    pub t: u64,
    pub wall_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Footer {
    pub t: u64,
    pub reason: FooterReason,
    pub lines: BTreeMap<String, u64>,
    pub gap_items: u64,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FooterReason {
    Complete,
    Duration,
    Stopped,
    Limit,
}

fn finite<const N: usize>(values: [f32; N]) -> Option<[f32; N]> {
    values
        .iter()
        .all(|value| value.is_finite())
        .then_some(values)
}

fn finite_optional<S: Serializer, const N: usize>(
    values: &Option<[f32; N]>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match values.filter(|values| values.iter().all(|value| value.is_finite())) {
        Some(values) => serializer.serialize_some(values.as_slice()),
        None => serializer.serialize_none(),
    }
}

fn finite_number<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    if !value.is_finite() {
        return Err(S::Error::custom("non-finite transform"));
    }
    serializer.serialize_f64(*value)
}

fn finite_array<S: Serializer, const N: usize>(
    values: &[f64; N],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if !values.iter().all(|value| value.is_finite()) {
        return Err(S::Error::custom("non-finite transform"));
    }
    values.as_slice().serialize(serializer)
}
