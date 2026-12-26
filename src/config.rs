//! Settings for the SteamVR bridge and the Hub log watcher.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use openut_core::engine::EngineConfig;
use openut_runtime::Config as RuntimeConfig;
use openut_runtime::setup::{
    SetupConfig,
    scan::{ProgressMode, ScanConfig, ScanSettings},
};
use openut_space::origin_change::OriginChangePolicy;
use openut_space::{AxisMap, BodyOrigin, BodyRotation, Handedness, SignedAxis};
use serde::{Deserialize, Serialize};
use toml::{Table, Value};

mod estimate;
mod release;
pub use release::ReleaseSettings;

#[cfg(test)]
mod motion_tests;

pub const DEFAULT_BRIDGE_PORT: u16 = 27_316;
pub const DEFAULT_BRIDGE_IDENTIFY_WAIT_MS: u64 = 10_000;
pub const DEFAULT_HUB_PROCESS: &str = "ViveTrackerServer.exe";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RunConfig {
    pub port: u16,
    pub bridge: BridgeSettings,
    pub axis_map: AxisMap,
    pub body_rotation: BodyRotation,
    pub body_origin: BodyOrigin,
    pub calibration_fix_scale: bool,
    pub calibration_scale_history: bool,
    pub space_origin_change: OriginChangePolicy,
    pub record_motion: bool,
    pub estimate: EstimateSettings,
    pub k4: K4Settings,
    pub setup: SetupConfig,
}

impl Default for RunConfig {
    fn default() -> Self {
        Self {
            port: DEFAULT_BRIDGE_PORT,
            bridge: BridgeSettings::default(),
            axis_map: AxisMap::IDENTITY,
            body_rotation: BodyRotation::VIVE_HUB,
            body_origin: BodyOrigin::default(),
            calibration_fix_scale: false,
            calibration_scale_history: true,
            space_origin_change: OriginChangePolicy::default(),
            record_motion: false,
            estimate: EstimateSettings::default(),
            k4: K4Settings::default(),
            setup: SetupConfig::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EstimateMode {
    // Historical motion-record headers without this field predate estimation.
    #[default]
    Hold,
    Estimate,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EstimateReport {
    // Historical motion-record headers without this field used rotation-only.
    #[default]
    RotationOnly,
    Tracked,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EstimateMethod {
    // Historical motion-record headers without this field used the joint model.
    #[default]
    Joint,
    Ridge,
}

impl From<EstimateMethod> for openut_space::estimate::Method {
    fn from(method: EstimateMethod) -> Self {
        match method {
            EstimateMethod::Joint => Self::Joint,
            EstimateMethod::Ridge => Self::Ridge,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EstimateGate {
    // Historical motion-record headers without this field used score selection.
    #[default]
    Score,
    Turn,
}

impl From<EstimateGate> for openut_space::estimate::Gate {
    fn from(gate: EstimateGate) -> Self {
        match gate {
            EstimateGate::Score => Self::Score,
            EstimateGate::Turn => Self::Turn,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EstimateSettings {
    pub mode: EstimateMode,
    pub report: EstimateReport,
    pub runaway: bool,
    pub method: EstimateMethod,
    pub gate: EstimateGate,
    pub history: bool,
    pub turn_torso_deg: u16,
    pub turn_foot_deg: u16,
    pub turn_undecided_deg: u16,
}

impl Default for EstimateSettings {
    fn default() -> Self {
        Self {
            mode: EstimateMode::Estimate,
            report: EstimateReport::Tracked,
            runaway: true,
            method: EstimateMethod::Ridge,
            gate: EstimateGate::Turn,
            history: true,
            turn_torso_deg: 5,
            turn_foot_deg: 10,
            turn_undecided_deg: 10,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BridgeSettings {
    pub send_velocity: bool,
    pub angular_velocity: AngularVelocity,
    pub extra_prediction_ms: u8,
    pub identify_wait_ms: u64,
}

impl Default for BridgeSettings {
    fn default() -> Self {
        Self {
            send_velocity: true,
            angular_velocity: AngularVelocity::default(),
            extra_prediction_ms: 0,
            identify_wait_ms: DEFAULT_BRIDGE_IDENTIFY_WAIT_MS,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AngularVelocity {
    Off,
    Body,
    #[default]
    Local,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct K4Settings {
    pub runtime: RuntimeConfig,
    pub send_gap_ms: u64,
    pub hub_check_ms: u64,
    pub wake: bool,
    pub rewake: bool,
    pub wake_watch_ms: u64,
    pub wake_reply_ms: u64,
    pub reconnect_hint_s: u64,
    /// An explicit user setting; absent or invalid values defer to the Hub log.
    pub camera_fps: Option<u8>,
    pub wifi_country: [u8; 2],
}

impl Default for K4Settings {
    fn default() -> Self {
        Self {
            runtime: RuntimeConfig::default(),
            send_gap_ms: 10,
            hub_check_ms: 250,
            wake: true,
            rewake: true,
            wake_watch_ms: 3_000,
            wake_reply_ms: 1_000,
            reconnect_hint_s: 30,
            camera_fps: None,
            wifi_country: *b"FR",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigWarning {
    Read,
    Syntax,
    Port,
    BridgeMotion,
    BridgeIdentifyWait,
    RecordMotion,
    Estimate,
    AxisMap,
    BodyRotation,
    BodyOrigin,
    OriginChange,
    K4Option,
    ClientRelink,
    StandbyRestart,
    CameraRate,
    SetupOption,
    SetupScanAngles,
    WatchOption,
    UnknownEngineOption,
    EngineValue,
    LegacyTrackers,
}

impl ConfigWarning {
    pub fn message(self) -> &'static str {
        match self {
            Self::Read => "設定を読めなかったため、既定値を使います。",
            Self::Syntax => "設定の形式が違うため、既定値を使います。",
            Self::Port => "bridge.port は 1〜65535 にしてください。既定値を使います。",
            Self::BridgeMotion => {
                "bridge.send_velocity は true または false、angular_velocity は 'off'、'body'、'local' のどれか、extra_prediction_ms は 0〜50 の整数にしてください。不正な項目だけ、それぞれ true、'local'、0 を使います。"
            }
            Self::BridgeIdentifyWait => {
                "bridge.identify_wait_ms は 1,000〜30,000 の整数にしてください。既定値の 10,000 ms を使います。"
            }
            Self::RecordMotion => {
                "record.motion は true または false にしてください。false を使います。"
            }
            Self::Estimate => {
                "estimate.mode は 'hold' か 'estimate'、report は 'rotation_only' か 'tracked'、runaway と history は true または false、method は 'joint' か 'ridge'、gate は 'score' か 'turn'、turn_torso_deg、turn_foot_deg、turn_undecided_deg は 0〜180 の整数にしてください。不正な項目には既定値を使います。"
            }
            Self::AxisMap => {
                "space.axis_map は向きを反転しない軸の組にしてください。既定値を使います。"
            }
            Self::BodyRotation => "space.body_rotation を読み取れません。既定値を使います。",
            Self::BodyOrigin => "space.body_origin を読み取れません。既定値を使います。",
            Self::OriginChange => "space.origin_change を読み取れません。既定値を使います。",
            Self::K4Option => "K4 の設定値が不正なため、既定値を使います。",
            Self::ClientRelink => {
                "k4.client_relink_max は 0〜5 の整数にしてください。既定値の 2 回を使います。"
            }
            Self::StandbyRestart => {
                "k4.standby_restart_s は 0 か 600〜890 の整数にしてください。0（送り直さない）を使います。"
            }
            Self::CameraRate => {
                "tracker.camera_fps は 50 か 60 にしてください。VIVE Hub のログか既定値を使います。"
            }
            Self::SetupOption => "セットアップの設定値が不正なため、既定値を使います。",
            Self::SetupScanAngles => {
                "セットアップの角度が判定の条件を満たさないため、上・下・左右・旋回の4つに既定値を使います。"
            }
            Self::WatchOption => "監視の設定値が不正なため、既定値を使います。",
            Self::UnknownEngineOption => "規則・集計・通知の設定名を読み取れません。",
            Self::EngineValue => "規則・集計・通知の設定値を読み取れません。",
            Self::LegacyTrackers => "以前の trackers 設定は読み飛ばしました。",
        }
    }
}

#[cfg(test)]
mod origin_policy_tests {
    use super::*;

    #[test]
    fn parses_origin_change_policies_and_keeps_calibration_by_default() {
        assert_eq!(
            RunConfig::parse("").unwrap().space_origin_change,
            OriginChangePolicy::Keep
        );
        assert_eq!(
            RunConfig::default().space_origin_change,
            OriginChangePolicy::default()
        );
        assert_eq!(
            RunConfig::parse("[space]").unwrap().space_origin_change,
            OriginChangePolicy::Keep
        );
        for (name, expected) in [
            ("notify", OriginChangePolicy::Notify),
            ("keep", OriginChangePolicy::Keep),
            ("follow", OriginChangePolicy::Follow),
        ] {
            let settings = RunConfig::parse(&format!(
                "[bridge]\nport=32167\n[space]\norigin_change='{name}'"
            ))
            .unwrap();
            assert_eq!(settings.space_origin_change, expected);
            assert_eq!(settings.port, 32167);
            assert_eq!(settings.axis_map, RunConfig::default().axis_map);
        }
        for value in [
            "'Notify'",
            "1",
            "'synthetic-private-value'",
            "42",
            "true",
            "[]",
        ] {
            assert_eq!(
                RunConfig::parse(&format!("[space]\norigin_change={value}")),
                Err(ConfigWarning::OriginChange)
            );
        }
        assert!(
            !ConfigWarning::OriginChange
                .message()
                .contains("synthetic-private-value")
        );
    }
}

impl fmt::Display for ConfigWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ConfigFile {
    bridge: BridgeConfig,
    space: SpaceConfig,
    calibration: CalibrationSettings,
    k4: K4File,
    tracker: TrackerFile,
    setup: SetupFile,
    record: RecordConfig,
    estimate: EstimateFile,
}

#[derive(Default, Deserialize)]
struct EstimateFile {
    mode: Option<Value>,
    report: Option<Value>,
    runaway: Option<Value>,
    method: Option<Value>,
    gate: Option<Value>,
    history: Option<Value>,
    turn_torso_deg: Option<Value>,
    turn_foot_deg: Option<Value>,
    turn_undecided_deg: Option<Value>,
}

impl EstimateFile {
    fn into_settings(self) -> (EstimateSettings, Option<ConfigWarning>) {
        let mode = self
            .mode
            .as_ref()
            .and_then(Value::as_str)
            .and_then(|value| match value {
                "hold" => Some(EstimateMode::Hold),
                "estimate" => Some(EstimateMode::Estimate),
                _ => None,
            });
        let report = self
            .report
            .as_ref()
            .and_then(Value::as_str)
            .and_then(|value| match value {
                "rotation_only" => Some(EstimateReport::RotationOnly),
                "tracked" => Some(EstimateReport::Tracked),
                _ => None,
            });
        let runaway = self.runaway.as_ref().and_then(Value::as_bool);
        let history = self.history.as_ref().and_then(Value::as_bool);
        let method = self
            .method
            .as_ref()
            .and_then(Value::as_str)
            .and_then(|value| match value {
                "joint" => Some(EstimateMethod::Joint),
                "ridge" => Some(EstimateMethod::Ridge),
                _ => None,
            });
        let gate = self
            .gate
            .as_ref()
            .and_then(Value::as_str)
            .and_then(|value| match value {
                "score" => Some(EstimateGate::Score),
                "turn" => Some(EstimateGate::Turn),
                _ => None,
            });
        let angle = |value: &Option<Value>| {
            value
                .as_ref()
                .and_then(Value::as_integer)
                .filter(|value| (0..=180).contains(value))
                .map(|value| value as u16)
        };
        let turn_torso_deg = angle(&self.turn_torso_deg);
        let turn_foot_deg = angle(&self.turn_foot_deg);
        let turn_undecided_deg = angle(&self.turn_undecided_deg);
        let invalid = (self.mode.is_some() && mode.is_none())
            || (self.report.is_some() && report.is_none())
            || (self.runaway.is_some() && runaway.is_none())
            || (self.method.is_some() && method.is_none())
            || (self.gate.is_some() && gate.is_none())
            || (self.history.is_some() && history.is_none())
            || (self.turn_torso_deg.is_some() && turn_torso_deg.is_none())
            || (self.turn_foot_deg.is_some() && turn_foot_deg.is_none())
            || (self.turn_undecided_deg.is_some() && turn_undecided_deg.is_none());
        (
            EstimateSettings {
                mode: mode.unwrap_or(EstimateSettings::default().mode),
                report: report.unwrap_or(EstimateSettings::default().report),
                runaway: runaway.unwrap_or(EstimateSettings::default().runaway),
                method: method.unwrap_or(EstimateSettings::default().method),
                gate: gate.unwrap_or(EstimateSettings::default().gate),
                history: history.unwrap_or(EstimateSettings::default().history),
                turn_torso_deg: turn_torso_deg
                    .unwrap_or(EstimateSettings::default().turn_torso_deg),
                turn_foot_deg: turn_foot_deg.unwrap_or(EstimateSettings::default().turn_foot_deg),
                turn_undecided_deg: turn_undecided_deg
                    .unwrap_or(EstimateSettings::default().turn_undecided_deg),
            },
            invalid.then_some(ConfigWarning::Estimate),
        )
    }
}

#[derive(Default, Deserialize)]
struct RecordConfig {
    motion: Option<Value>,
}

#[derive(Default, Deserialize)]
struct BridgeConfig {
    port: Option<u16>,
    send_velocity: Option<Value>,
    angular_velocity: Option<Value>,
    extra_prediction_ms: Option<Value>,
    identify_wait_ms: Option<Value>,
}

impl BridgeConfig {
    fn into_settings(self) -> (BridgeSettings, Option<ConfigWarning>) {
        // Keep a mistyped bridge option local to that option, rather than rejecting the file.
        let send_velocity = self.send_velocity.as_ref().and_then(Value::as_bool);
        let angular_velocity = self
            .angular_velocity
            .as_ref()
            .and_then(Value::as_str)
            .and_then(|value| match value {
                "off" => Some(AngularVelocity::Off),
                "body" => Some(AngularVelocity::Body),
                "local" => Some(AngularVelocity::Local),
                _ => None,
            });
        let extra_prediction_ms = self
            .extra_prediction_ms
            .as_ref()
            .and_then(Value::as_integer)
            .and_then(|value| u8::try_from(value).ok())
            .filter(|value| *value <= 50);
        let identify_wait_ms = self
            .identify_wait_ms
            .as_ref()
            .and_then(Value::as_integer)
            .and_then(|value| u64::try_from(value).ok())
            .filter(|value| (1_000..=30_000).contains(value));
        let invalid_motion = (self.send_velocity.is_some() && send_velocity.is_none())
            || (self.angular_velocity.is_some() && angular_velocity.is_none())
            || (self.extra_prediction_ms.is_some() && extra_prediction_ms.is_none());
        let invalid_identify_wait = self.identify_wait_ms.is_some() && identify_wait_ms.is_none();
        (
            BridgeSettings {
                send_velocity: send_velocity.unwrap_or(BridgeSettings::default().send_velocity),
                angular_velocity: angular_velocity.unwrap_or_default(),
                extra_prediction_ms: extra_prediction_ms.unwrap_or_default(),
                identify_wait_ms: identify_wait_ms.unwrap_or(DEFAULT_BRIDGE_IDENTIFY_WAIT_MS),
            },
            invalid_motion
                .then_some(ConfigWarning::BridgeMotion)
                .or(invalid_identify_wait.then_some(ConfigWarning::BridgeIdentifyWait)),
        )
    }
}

#[derive(Default, Deserialize)]
struct SpaceConfig {
    axis_map: Option<String>,
    body_rotation: Option<String>,
    body_origin: Option<Value>,
    origin_change: Option<Value>,
}

#[derive(Deserialize)]
#[serde(default)]
struct CalibrationSettings {
    fix_scale: bool,
    #[serde(default = "default_scale_history")]
    scale_history: bool,
}

fn default_scale_history() -> bool {
    true
}

impl Default for CalibrationSettings {
    fn default() -> Self {
        Self {
            fix_scale: false,
            scale_history: true,
        }
    }
}

#[derive(Default, Deserialize)]
struct K4File {
    host_pick_ms: Option<u64>,
    host_wifi_wait_ms: Option<u64>,
    restart_wait_ms: Option<u64>,
    client_relink_max: Option<Value>,
    standby_restart_s: Option<Value>,
    handover: Option<Value>,
    handoff_roles: Option<Value>,
    host_query: Option<Value>,
    send_gap_ms: Option<u64>,
    hub_check_ms: Option<u64>,
    wake: Option<Value>,
    rewake: Option<Value>,
    wake_watch_ms: Option<Value>,
    wake_reply_ms: Option<Value>,
    reconnect_hint_s: Option<Value>,
    wifi_country: Option<String>,
}

#[derive(Default, Deserialize)]
struct TrackerFile {
    camera_fps: Option<Value>,
}

fn configured_camera_fps(value: Option<&Value>) -> Option<u8> {
    let value = value?.as_integer()?;
    match value {
        50 => Some(50),
        60 => Some(60),
        _ => None,
    }
}

fn configured_client_relink_max(value: Option<&Value>) -> Option<u8> {
    u8::try_from(value?.as_integer()?)
        .ok()
        .filter(|value| *value <= 5)
}

/// An unproven attempt, so an invalid value never enables it.
fn configured_standby_restart_s(value: Option<&Value>) -> Option<u64> {
    u64::try_from(value?.as_integer()?)
        .ok()
        .filter(|value| matches!(value, 0 | 600..=890))
}

#[derive(Default, Deserialize)]
struct SetupFile {
    button_short_s: Option<f64>,
    identify_every_s: Option<f64>,
    settle_s: Option<f64>,
    start_wait_s: Option<f64>,
    intro_s: Option<f64>,
    next_area_s: Option<f64>,
    high_next_s: Option<f64>,
    turn_hold_s: Option<f64>,
    lost_show_s: Option<f64>,
    lost_max_s: Option<f64>,
    refine_wait_s: Option<f64>,
    save_delay_s: Option<f64>,
    save_wait_s: Option<f64>,
    sync_grace_s: Option<f64>,
    max_s: Option<f64>,
    level_deg: Option<f64>,
    reach_up_deg: Option<f64>,
    reach_down_deg: Option<f64>,
    reach_side_deg: Option<f64>,
    turn_tol_deg: Option<f64>,
    max_turn_deg_s: Option<f64>,
    hold_s: Option<f64>,
    overspeed_hold_s: Option<f64>,
    area_max_s: Option<f64>,
    area_timer_s: Option<f64>,
    handedness: Option<String>,
    camera_axis: Option<String>,
    progress: Option<String>,
}

impl K4Settings {
    fn from_file(k4: K4File, tracker: TrackerFile) -> Result<Self, ConfigWarning> {
        let defaults = Self::default();
        let runtime = RuntimeConfig {
            host_pick_ms: k4.host_pick_ms.unwrap_or(defaults.runtime.host_pick_ms),
            host_wifi_wait_ms: k4
                .host_wifi_wait_ms
                .unwrap_or(defaults.runtime.host_wifi_wait_ms),
            restart_wait_ms: k4
                .restart_wait_ms
                .unwrap_or(defaults.runtime.restart_wait_ms),
            client_relink_max: configured_client_relink_max(k4.client_relink_max.as_ref())
                .unwrap_or(defaults.runtime.client_relink_max),
            handover: match k4.handover {
                None => defaults.runtime.handover,
                Some(Value::Boolean(value)) => value,
                _ => return Err(ConfigWarning::K4Option),
            },
            handoff_roles: match k4.handoff_roles {
                None => defaults.runtime.handoff_roles,
                Some(Value::Boolean(value)) => value,
                _ => return Err(ConfigWarning::K4Option),
            },
            host_query: match k4.host_query {
                None => defaults.runtime.host_query,
                Some(Value::Boolean(value)) => value,
                _ => return Err(ConfigWarning::K4Option),
            },
            host_query_available: false,
            standby_restart_ms: configured_standby_restart_s(k4.standby_restart_s.as_ref())
                .map_or(defaults.runtime.standby_restart_ms, |seconds| {
                    seconds * 1_000
                }),
        };
        let send_gap_ms = k4.send_gap_ms.unwrap_or(defaults.send_gap_ms);
        let hub_check_ms = k4.hub_check_ms.unwrap_or(defaults.hub_check_ms);
        let wake = match k4.wake {
            None => defaults.wake,
            Some(Value::Boolean(value)) => value,
            _ => return Err(ConfigWarning::K4Option),
        };
        let rewake = match k4.rewake {
            None => defaults.rewake,
            Some(Value::Boolean(value)) => value,
            _ => return Err(ConfigWarning::K4Option),
        };
        let wake_ms =
            |value: Option<Value>, fallback, range: std::ops::RangeInclusive<u64>| match value {
                None => Ok(fallback),
                Some(Value::Integer(value)) => u64::try_from(value)
                    .ok()
                    .filter(|value| range.contains(value))
                    .ok_or(ConfigWarning::K4Option),
                _ => Err(ConfigWarning::K4Option),
            };
        let wake_watch_ms = wake_ms(k4.wake_watch_ms, defaults.wake_watch_ms, 500..=30_000)?;
        let wake_reply_ms = wake_ms(k4.wake_reply_ms, defaults.wake_reply_ms, 200..=10_000)?;
        let reconnect_hint_s = match k4.reconnect_hint_s {
            None => defaults.reconnect_hint_s,
            Some(Value::Integer(seconds)) => u64::try_from(seconds)
                .ok()
                .filter(|seconds| seconds.checked_mul(1_000).is_some())
                .ok_or(ConfigWarning::K4Option)?,
            _ => return Err(ConfigWarning::K4Option),
        };
        let camera_fps = configured_camera_fps(tracker.camera_fps.as_ref());
        let wifi_country = match k4.wifi_country {
            Some(country) => <[u8; 2]>::try_from(country.as_bytes())
                .ok()
                .filter(|bytes| bytes.iter().all(u8::is_ascii_uppercase))
                .ok_or(ConfigWarning::K4Option)?,
            None => defaults.wifi_country,
        };
        if [
            runtime.host_pick_ms,
            runtime.host_wifi_wait_ms,
            runtime.restart_wait_ms,
            send_gap_ms,
            hub_check_ms,
            reconnect_hint_s,
        ]
        .contains(&0)
        {
            return Err(ConfigWarning::K4Option);
        }
        Ok(Self {
            runtime,
            send_gap_ms,
            hub_check_ms,
            wake,
            rewake,
            wake_watch_ms,
            wake_reply_ms,
            reconnect_hint_s,
            camera_fps,
            wifi_country,
        })
    }
}

impl SetupFile {
    fn into_config(self) -> Result<(SetupConfig, Option<ConfigWarning>), ConfigWarning> {
        let defaults = SetupConfig::default();
        let button_short_ms = setup_ms(self.button_short_s, defaults.button_short_ms)?;
        if button_short_ms == 0 {
            return Err(ConfigWarning::SetupOption);
        }
        let scan_defaults = ScanSettings::default();
        let scan = ScanSettings {
            camera_axis: match self.camera_axis.as_deref() {
                Some(axis) => setup_camera_axis(axis).ok_or(ConfigWarning::SetupOption)?,
                None => scan_defaults.camera_axis,
            },
            handedness: match self.handedness.as_deref() {
                None | Some("right") => Handedness::Preserving,
                Some("left") => Handedness::Reversing,
                _ => return Err(ConfigWarning::SetupOption),
            },
            progress: match self.progress.as_deref() {
                None | Some("pose") => ProgressMode::Pose,
                Some("timer") => ProgressMode::Timer,
                Some("button") => ProgressMode::Button,
                _ => return Err(ConfigWarning::SetupOption),
            },
            level_deg: self.level_deg.unwrap_or(scan_defaults.level_deg),
            reach_up_deg: self.reach_up_deg.unwrap_or(scan_defaults.reach_up_deg),
            reach_down_deg: self.reach_down_deg.unwrap_or(scan_defaults.reach_down_deg),
            reach_side_deg: self.reach_side_deg.unwrap_or(scan_defaults.reach_side_deg),
            turn_tol_deg: self.turn_tol_deg.unwrap_or(scan_defaults.turn_tol_deg),
            max_turn_deg_s: self.max_turn_deg_s.unwrap_or(scan_defaults.max_turn_deg_s),
            hold: setup_duration(self.hold_s, scan_defaults.hold)?,
            overspeed_hold: setup_duration(self.overspeed_hold_s, scan_defaults.overspeed_hold)?,
            area_max: setup_duration(self.area_max_s, scan_defaults.area_max)?,
            area_timer: setup_duration(self.area_timer_s, scan_defaults.area_timer)?,
            next_area: setup_duration(self.next_area_s, scan_defaults.next_area)?,
            high_next: setup_duration(self.high_next_s, scan_defaults.high_next)?,
            turn_hold: setup_duration(self.turn_hold_s, scan_defaults.turn_hold)?,
            ..scan_defaults
        };
        let (scan, warning) = match ScanConfig::try_from(scan) {
            Ok(scan) => (scan, None),
            Err(_) => {
                let fallback = ScanSettings {
                    reach_up_deg: scan_defaults.reach_up_deg,
                    reach_down_deg: scan_defaults.reach_down_deg,
                    reach_side_deg: scan_defaults.reach_side_deg,
                    turn_tol_deg: scan_defaults.turn_tol_deg,
                    ..scan
                };
                (
                    ScanConfig::try_from(fallback).map_err(|_| ConfigWarning::SetupOption)?,
                    Some(ConfigWarning::SetupScanAngles),
                )
            }
        };
        Ok((
            SetupConfig {
                scan,
                button_short_ms,
                identify_every_ms: setup_ms(self.identify_every_s, defaults.identify_every_ms)?,
                settle_ms: setup_ms(self.settle_s, defaults.settle_ms)?,
                start_wait_ms: setup_ms(self.start_wait_s, defaults.start_wait_ms)?,
                intro_ms: setup_ms(self.intro_s, defaults.intro_ms)?,
                lost_show_ms: setup_ms(self.lost_show_s, defaults.lost_show_ms)?,
                lost_max_ms: setup_ms(self.lost_max_s, defaults.lost_max_ms)?,
                refine_wait_ms: setup_ms(self.refine_wait_s, defaults.refine_wait_ms)?,
                save_delay_ms: setup_ms(self.save_delay_s, defaults.save_delay_ms)?,
                save_wait_ms: setup_ms(self.save_wait_s, defaults.save_wait_ms)?,
                sync_grace_ms: setup_ms(self.sync_grace_s, defaults.sync_grace_ms)?,
                max_ms: setup_ms(self.max_s, defaults.max_ms)?,
            },
            warning,
        ))
    }
}

fn setup_camera_axis(axis: &str) -> Option<SignedAxis> {
    match axis.as_bytes() {
        [b'+', b'x' | b'X'] => Some(SignedAxis::PosX),
        [b'-', b'x' | b'X'] => Some(SignedAxis::NegX),
        [b'+', b'y' | b'Y'] => Some(SignedAxis::PosY),
        [b'-', b'y' | b'Y'] => Some(SignedAxis::NegY),
        [b'+', b'z' | b'Z'] => Some(SignedAxis::PosZ),
        [b'-', b'z' | b'Z'] => Some(SignedAxis::NegZ),
        _ => None,
    }
}

fn setup_duration(seconds: Option<f64>, fallback: Duration) -> Result<Duration, ConfigWarning> {
    seconds.map_or(Ok(fallback), |seconds| {
        Duration::try_from_secs_f64(seconds).map_err(|_| ConfigWarning::SetupOption)
    })
}

fn setup_ms(seconds: Option<f64>, fallback: u64) -> Result<u64, ConfigWarning> {
    let duration = setup_duration(seconds, Duration::from_millis(fallback))?;
    u64::try_from(duration.as_millis()).map_err(|_| ConfigWarning::SetupOption)
}

impl RunConfig {
    pub fn parse(text: &str) -> Result<Self, ConfigWarning> {
        Self::parse_with_warning(text).map(|(config, _)| config)
    }

    pub(crate) fn parse_with_warning(
        text: &str,
    ) -> Result<(Self, Option<ConfigWarning>), ConfigWarning> {
        let config: ConfigFile = toml::from_str(text).map_err(|_| ConfigWarning::Syntax)?;
        let port = config.bridge.port.unwrap_or(DEFAULT_BRIDGE_PORT);
        if port == 0 {
            return Err(ConfigWarning::Port);
        }
        let (bridge, bridge_warning) = config.bridge.into_settings();
        let (estimate, estimate_warning) = config.estimate.into_settings();
        let record_motion = config.record.motion.as_ref().and_then(Value::as_bool);
        let invalid_record_motion = config.record.motion.is_some() && record_motion.is_none();
        let axis_map = config
            .space
            .axis_map
            .unwrap_or_else(|| "+x+y+z".to_owned())
            .parse::<AxisMap>()
            .map_err(|_| ConfigWarning::AxisMap)?;
        // The configured fallback is a proper rotation. Calibration can select a reflection.
        if axis_map.group().handedness != Handedness::Preserving {
            return Err(ConfigWarning::AxisMap);
        }
        let body_rotation = config
            .space
            .body_rotation
            .unwrap_or_else(|| "+x-y-z".to_owned())
            .parse()
            .map_err(|_| ConfigWarning::BodyRotation)?;
        let body_origin = match config.space.body_origin {
            None => BodyOrigin::default(),
            Some(Value::String(value)) => value.parse().map_err(|_| ConfigWarning::BodyOrigin)?,
            Some(_) => return Err(ConfigWarning::BodyOrigin),
        };
        let space_origin_change = match config.space.origin_change {
            None => OriginChangePolicy::default(),
            Some(Value::String(value)) => {
                OriginChangePolicy::from_name(&value).ok_or(ConfigWarning::OriginChange)?
            }
            Some(_) => return Err(ConfigWarning::OriginChange),
        };
        let invalid_camera_fps = config.tracker.camera_fps.is_some()
            && configured_camera_fps(config.tracker.camera_fps.as_ref()).is_none();
        let invalid_client_relink_max = config.k4.client_relink_max.is_some()
            && configured_client_relink_max(config.k4.client_relink_max.as_ref()).is_none();
        let invalid_standby_restart = config.k4.standby_restart_s.is_some()
            && configured_standby_restart_s(config.k4.standby_restart_s.as_ref()).is_none();
        let (setup, warning) = config.setup.into_config()?;
        Ok((
            Self {
                port,
                bridge,
                axis_map,
                body_rotation,
                body_origin,
                calibration_fix_scale: config.calibration.fix_scale,
                calibration_scale_history: config.calibration.scale_history,
                space_origin_change,
                record_motion: record_motion.unwrap_or(false),
                estimate,
                k4: K4Settings::from_file(config.k4, config.tracker)?,
                setup,
            },
            bridge_warning
                .or(estimate_warning)
                .or(invalid_record_motion.then_some(ConfigWarning::RecordMotion))
                .or(invalid_client_relink_max.then_some(ConfigWarning::ClientRelink))
                .or(invalid_standby_restart.then_some(ConfigWarning::StandbyRestart))
                .or(invalid_camera_fps.then_some(ConfigWarning::CameraRate))
                .or(warning),
        ))
    }

    /// A missing config is ordinary. Malformed input yields a fixed diagnostic.
    pub fn read(path: Option<&Path>) -> (Self, Option<ConfigWarning>) {
        let Some(path) = path else {
            return (Self::default(), None);
        };
        let mut wake_disabled = false;
        let mut rewake_disabled = false;
        let mut handover_disabled = false;
        let mut handoff_roles_disabled = false;
        let mut host_query_disabled = false;
        let mut angular_velocity_disabled = false;
        let result = match std::fs::read_to_string(path) {
            Ok(text) => {
                // An explicit off switch survives unrelated validation failures.
                let parsed = toml::from_str::<Value>(&text).ok();
                angular_velocity_disabled = parsed
                    .as_ref()
                    .and_then(|value| value.get("bridge"))
                    .and_then(|bridge| bridge.get("angular_velocity"))
                    .and_then(Value::as_str)
                    == Some("off");
                if let Some(k4) = parsed.and_then(|value| value.get("k4").cloned()) {
                    wake_disabled = k4.get("wake").and_then(Value::as_bool) == Some(false);
                    rewake_disabled = k4.get("rewake").and_then(Value::as_bool) == Some(false);
                    handover_disabled = k4.get("handover").and_then(Value::as_bool) == Some(false);
                    handoff_roles_disabled =
                        k4.get("handoff_roles").and_then(Value::as_bool) == Some(false);
                    host_query_disabled =
                        k4.get("host_query").and_then(Value::as_bool) == Some(false);
                }
                Self::parse_with_warning(&text)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok((Self::default(), None))
            }
            Err(_) => Err(ConfigWarning::Read),
        };
        match result {
            Ok(config) => config,
            Err(warning) => {
                let mut fallback = Self::default();
                if angular_velocity_disabled {
                    fallback.bridge.angular_velocity = AngularVelocity::Off;
                }
                if wake_disabled {
                    fallback.k4.wake = false;
                }
                if rewake_disabled {
                    fallback.k4.rewake = false;
                }
                if handover_disabled {
                    fallback.k4.runtime.handover = false;
                }
                if handoff_roles_disabled {
                    fallback.k4.runtime.handoff_roles = false;
                }
                if host_query_disabled {
                    fallback.k4.runtime.host_query = false;
                }
                (fallback, Some(warning))
            }
        }
    }

    /// Persists an explicit frequency choice without changing unrelated settings.
    pub fn save_camera_rate(path: &Path, fps: u8) -> io::Result<()> {
        if !matches!(fps, 50 | 60) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut table: Table = match fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|_| invalid_config())?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Table::new(),
            Err(error) => return Err(error),
        };
        let tracker = table
            .entry("tracker".to_owned())
            .or_insert_with(|| Value::Table(Table::new()))
            .as_table_mut()
            .ok_or_else(invalid_config)?;
        tracker.insert("camera_fps".to_owned(), Value::Integer(i64::from(fps)));
        let text = toml::to_string_pretty(&table).map_err(|_| invalid_config())?;
        crate::paths::replace_file(path, text.as_bytes())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(default)]
pub struct NotifyConfig {
    pub steamvr: bool,
    pub desktop: bool,
}

impl Default for NotifyConfig {
    fn default() -> Self {
        Self {
            steamvr: true,
            desktop: true,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WatchConfig {
    pub engine: EngineConfig,
    pub log_dir: Option<PathBuf>,
    pub hub_process_names: Vec<String>,
    pub process_check_s: u64,
    pub start_wait_s: u64,
    pub poll_ms: u64,
    pub lateness_ms: i64,
    pub notify: NotifyConfig,
    pub steamvr_show_s: u64,
    pub hmd_distance: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct WatchFile {
    log_dir: Option<PathBuf>,
    watch: WatchSettings,
    notify: NotifyConfig,
    steamvr: SteamVrSettings,
}

#[derive(Deserialize)]
#[serde(default)]
struct SteamVrSettings {
    show_s: u64,
}

impl Default for SteamVrSettings {
    fn default() -> Self {
        Self { show_s: 10 }
    }
}

#[derive(Deserialize)]
#[serde(default)]
struct WatchSettings {
    hub_process_names: Vec<String>,
    process_check_s: u64,
    start_wait_s: u64,
    poll_ms: u64,
    lateness_ms: i64,
    hmd_distance: bool,
}

impl Default for WatchSettings {
    fn default() -> Self {
        Self {
            hub_process_names: Vec::new(),
            process_check_s: 10,
            start_wait_s: 60,
            poll_ms: 500,
            lateness_ms: 10_000,
            hmd_distance: false,
        }
    }
}

impl Default for WatchConfig {
    fn default() -> Self {
        Self::from_file(WatchFile::default(), EngineConfig::default())
    }
}

impl WatchConfig {
    /// A legacy tracker-name table is ignored without discarding other settings.
    pub fn parse(text: &str) -> Result<(Self, Option<ConfigWarning>), ConfigWarning> {
        let table: Table = toml::from_str(text).map_err(|_| ConfigWarning::Syntax)?;
        let ignored_trackers = table.contains_key("trackers");
        let mut engine = EngineConfig::default();
        apply_engine_config(&mut engine, &table)?;
        let file: WatchFile = table.try_into().map_err(|_| ConfigWarning::Syntax)?;
        let settings = &file.watch;
        let max_whole_seconds = (i64::MAX / 1_000) as u64;
        if file
            .log_dir
            .as_ref()
            .is_some_and(|dir| dir.as_os_str().is_empty())
            || !(1..=max_whole_seconds).contains(&settings.process_check_s)
            || settings.start_wait_s > max_whole_seconds
            || settings.poll_ms == 0
            || settings.lateness_ms < 0
            || !(1..=max_whole_seconds).contains(&file.steamvr.show_s)
            || settings
                .hub_process_names
                .iter()
                .any(|name| name.trim().is_empty() || name.contains(['/', '\\', ':', '\0']))
        {
            return Err(ConfigWarning::WatchOption);
        }
        Ok((
            Self::from_file(file, engine),
            ignored_trackers.then_some(ConfigWarning::LegacyTrackers),
        ))
    }

    /// Reads watcher settings with defaults when the file is missing or unusable.
    pub fn read(path: Option<&Path>) -> (Self, Option<ConfigWarning>) {
        let Some(path) = path else {
            return (Self::default(), None);
        };
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).unwrap_or_else(|error| (Self::default(), Some(error))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (Self::default(), None),
            Err(_) => (Self::default(), Some(ConfigWarning::Read)),
        }
    }

    /// Saves the user selections and keeps all other TOML settings in the file.
    pub fn save_selections(
        path: &Path,
        log_dir: Option<&Path>,
        notify: NotifyConfig,
    ) -> io::Result<()> {
        let mut table: Table = match fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|_| invalid_config())?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Table::new(),
            Err(error) => return Err(error),
        };
        match log_dir {
            Some(dir) => {
                let dir = dir.to_str().filter(|dir| !dir.is_empty()).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "invalid log directory setting")
                })?;
                table.insert("log_dir".to_owned(), Value::String(dir.to_owned()));
            }
            None => {
                table.remove("log_dir");
            }
        }
        let notifications = table
            .entry("notify".to_owned())
            .or_insert_with(|| Value::Table(Table::new()))
            .as_table_mut()
            .ok_or_else(invalid_config)?;
        notifications.insert("steamvr".to_owned(), Value::Boolean(notify.steamvr));
        notifications.insert("desktop".to_owned(), Value::Boolean(notify.desktop));

        let settings = toml::to_string_pretty(&table).map_err(|_| invalid_config())?;
        let contents =
            format!("# OpenUT の設定。OpenUT が書き直すと、コメントは消えます。\n\n{settings}");
        crate::paths::replace_file(path, contents.as_bytes())
    }

    fn from_file(file: WatchFile, engine: EngineConfig) -> Self {
        let mut hub_process_names = vec![DEFAULT_HUB_PROCESS.to_owned()];
        for name in file.watch.hub_process_names {
            if !hub_process_names
                .iter()
                .any(|known| known.eq_ignore_ascii_case(&name))
            {
                hub_process_names.push(name);
            }
        }
        Self {
            engine,
            log_dir: file.log_dir,
            hub_process_names,
            process_check_s: file.watch.process_check_s,
            start_wait_s: file.watch.start_wait_s,
            poll_ms: file.watch.poll_ms,
            lateness_ms: file.watch.lateness_ms,
            notify: file.notify,
            steamvr_show_s: file.steamvr.show_s,
            hmd_distance: file.watch.hmd_distance,
        }
    }
}

fn invalid_config() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "could not rewrite config settings",
    )
}

/// Applies named engine sections, leaving the engine unchanged on an invalid option.
pub fn apply_engine_config(engine: &mut EngineConfig, table: &Table) -> Result<(), ConfigWarning> {
    let mut updated = engine.clone();
    for name in ["rules", "state", "notice", "summary"] {
        if let Some(value) = table.get(name) {
            apply_engine_section(&mut updated, name, value)?;
        }
    }
    *engine = updated;
    Ok(())
}

fn apply_engine_section(
    engine: &mut EngineConfig,
    name: &str,
    value: &Value,
) -> Result<(), ConfigWarning> {
    if let Some(table) = value.as_table() {
        for (key, value) in table {
            apply_engine_section(engine, &format!("{name}.{key}"), value)?;
        }
        Ok(())
    } else {
        set_engine_value(engine, name, value)
    }
}

/// Applies a single dotted key, as used by a replay `--set` override.
pub fn set_engine_value(
    engine: &mut EngineConfig,
    key: &str,
    value: &Value,
) -> Result<(), ConfigWarning> {
    let integer = || {
        value
            .as_integer()
            .filter(|value| *value >= 0)
            .ok_or(ConfigWarning::EngineValue)
    };
    let number = || integer().map(|value| value as u64);
    let flag = || value.as_bool().ok_or(ConfigWarning::EngineValue);
    match key {
        "rules.r1.count" => {
            let count = number()?;
            if count == 0 {
                return Err(ConfigWarning::EngineValue);
            }
            engine.rules.r1.count = count;
        }
        "rules.r1.span_s" => engine.rules.r1.span_s = number()?,
        "rules.r1.gap_s" => engine.rules.r1.gap_s = number()?,
        "rules.r1.escalate_s" => engine.rules.r1.escalate_s = number()?,
        "rules.r1.quiet_s" => engine.rules.r1.quiet_s = number()?,
        "rules.r2.wait_s" => engine.rules.r2.wait_s = number()?,
        "rules.r3.wait_s" => engine.rules.r3.wait_s = number()?,
        "rules.r3.clients" => engine.rules.r3.clients = flag()?,
        "rules.r4.cmd_window_s" => engine.rules.r4.cmd_window_s = number()?,
        "rules.r4.min_connected_s" => engine.rules.r4.min_connected_s = number()?,
        "rules.r4.burst_s" => engine.rules.r4.burst_s = number()?,
        "rules.r4.server_s" => engine.rules.r4.server_s = number()?,
        "rules.r4.exclude_power_off" => engine.rules.r4.exclude_power_off = flag()?,
        "rules.r4.notice_before_s" => engine.rules.r4.notice_before_s = number()?,
        "rules.r4.notice_after_s" => engine.rules.r4.notice_after_s = number()?,
        "rules.r4.back_s" => engine.rules.r4.back_s = number()?,
        "rules.r5.wait_s" => engine.rules.r5.wait_s = number()?,
        "rules.r5.enabled" => engine.rules.r5.enabled = flag()?,
        "state.dup_ms" => engine.state.dup_ms = integer()?,
        "notice.cooldown_s" => engine.notice.cooldown_s = number()?,
        "notice.min_gap_s" => engine.notice.min_gap_s = number()?,
        "notice.battery_low_percent" => {
            engine.notice.battery_low_percent = integer()?
                .try_into()
                .ok()
                .filter(|percent| *percent <= 100)
                .ok_or(ConfigWarning::EngineValue)?;
        }
        "summary.gap_s" => engine.summary.gap_s = number()?,
        "summary.finalize_delay_s" => engine.summary.finalize_delay_s = number()?,
        "summary.map_time_wait_s" => engine.summary.map_time_wait_s = number()?,
        _ => return Err(ConfigWarning::UnknownEngineOption),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::TestDirectory;

    #[test]
    fn client_relink_limit_accepts_zero_through_five_and_defaults_to_two() {
        assert_eq!(
            RunConfig::parse("").unwrap().k4.runtime.client_relink_max,
            2
        );
        for value in 0..=5 {
            let (config, warning) =
                RunConfig::parse_with_warning(&format!("[k4]\nclient_relink_max = {value}\n"))
                    .unwrap();
            assert_eq!(config.k4.runtime.client_relink_max, value);
            assert_eq!(warning, None);
        }
    }

    #[test]
    fn invalid_client_relink_limit_only_falls_back_that_value_with_one_safe_warning()
    -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        for value in [
            "-1",
            "6",
            "256",
            "2.0",
            "true",
            "[]",
            "{}",
            "'synthetic-private-value'",
        ] {
            fs::write(
                &path,
                format!(
                    "[bridge]\nport = 32167\n[k4]\nclient_relink_max = {value}\nwake = false\nsend_gap_ms = 17\n"
                ),
            )?;
            let (config, warning) = RunConfig::read(Some(&path));
            assert_eq!(config.k4.runtime.client_relink_max, 2, "{value}");
            assert_eq!(config.port, 32_167);
            assert_eq!(config.k4.send_gap_ms, 17);
            assert!(!config.k4.wake);
            assert_eq!(warning, Some(ConfigWarning::ClientRelink));
            assert!(
                !warning
                    .unwrap()
                    .message()
                    .contains("synthetic-private-value")
            );
        }
        Ok(())
    }

    #[test]
    fn repeated_starts_before_standby_are_off_unless_a_valid_time_is_set() {
        let restart = |text: &str| {
            let (config, warning) = RunConfig::parse_with_warning(text).unwrap();
            (config.k4.runtime.standby_restart_ms, warning)
        };
        assert_eq!(restart(""), (0, None));
        for (seconds, ms) in [(0, 0), (600, 600_000), (870, 870_000), (890, 890_000)] {
            let text = format!("[k4]\nstandby_restart_s = {seconds}\n");
            assert_eq!(restart(&text), (ms, None));
        }
    }

    #[test]
    fn an_invalid_standby_restart_time_stays_off_with_one_safe_warning() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        for value in [
            "599",
            "891",
            "1",
            "-870",
            "870.0",
            "870.5",
            "true",
            "'870'",
            "'synthetic-private-value'",
            "[870]",
            "99999999999999999",
        ] {
            fs::write(
                &path,
                format!(
                    "[bridge]\nport = 32167\n[k4]\nstandby_restart_s = {value}\nsend_gap_ms = 17\n"
                ),
            )?;
            let (config, warning) = RunConfig::read(Some(&path));
            assert_eq!(warning, Some(ConfigWarning::StandbyRestart), "{value}");
            assert!(!warning.unwrap().message().contains("private"));
            // Only this value falls back, and the start commands stay as before.
            let expected = K4Settings {
                send_gap_ms: 17,
                ..K4Settings::default()
            };
            assert_eq!(config.k4, expected);
            assert_eq!(config.port, 32_167);
        }
        Ok(())
    }

    #[test]
    fn invalid_camera_rate_is_ignored_without_discarding_other_run_settings() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        for value in [
            "55",
            "300",
            "1000",
            "-1",
            "'synthetic-private-value'",
            "true",
            "[]",
        ] {
            fs::write(
                &path,
                format!(
                    "[bridge]\nport = 32167\n[k4]\nsend_gap_ms = 17\nwifi_country = 'JP'\n[tracker]\ncamera_fps = {value}\n"
                ),
            )?;
            let (config, warning) = RunConfig::read(Some(&path));
            assert_eq!(warning, Some(ConfigWarning::CameraRate));
            assert_eq!(config.port, 32_167);
            assert_eq!(config.k4.send_gap_ms, 17);
            assert_eq!(config.k4.wifi_country, *b"JP");
            assert_eq!(config.k4.camera_fps, None);
            assert!(
                !warning
                    .unwrap()
                    .message()
                    .contains("synthetic-private-value")
            );
        }
        assert_eq!(RunConfig::parse("").unwrap().k4.camera_fps, None);
        assert_eq!(
            RunConfig::parse("[tracker]\ncamera_fps = 50")
                .unwrap()
                .k4
                .camera_fps,
            Some(50)
        );
        assert_eq!(
            RunConfig::parse("[tracker]\ncamera_fps = 60")
                .unwrap()
                .k4
                .camera_fps,
            Some(60)
        );
        Ok(())
    }

    #[test]
    fn saving_frequency_changes_only_the_explicit_tracker_value()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        let original = "log_dir = 'synthetic logs'\n[notify]\nsteamvr = false\ndesktop = true\n[k4]\nsend_gap_ms = 17\n[tracker]\ncamera_fps = 50\ncustom = 'keep'\n[future]\noption = 123\n";
        fs::write(&path, original)?;
        let mut expected: Table = toml::from_str(original)?;
        for rate in [60, 60, 50] {
            RunConfig::save_camera_rate(&path, rate)?;
            expected["tracker"]["camera_fps"] = Value::Integer(i64::from(rate));
            let saved: Table = toml::from_str(&fs::read_to_string(&path)?)?;
            assert_eq!(saved, expected);
        }
        let saved = fs::read_to_string(&path)?;
        assert_eq!(
            RunConfig::save_camera_rate(&path, 55).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(fs::read_to_string(&path)?, saved);
        Ok(())
    }

    #[test]
    fn choosing_a_rate_creates_only_tracker_preferences_and_rejects_malformed_files()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        RunConfig::save_camera_rate(&path, 50)?;
        let saved: Table = toml::from_str(&fs::read_to_string(&path)?)?;
        assert_eq!(
            saved,
            toml::from_str::<Table>("[tracker]\ncamera_fps = 50")?
        );
        for original in ["[broken", "tracker = 'not a table'"] {
            fs::write(&path, original)?;
            assert_eq!(
                RunConfig::save_camera_rate(&path, 60).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert_eq!(fs::read_to_string(&path)?, original);
        }
        Ok(())
    }

    #[test]
    fn shared_config_has_defaults_and_accepts_proper_rotations() {
        assert_eq!(RunConfig::parse(""), Ok(RunConfig::default()));
        let config = RunConfig::parse(concat!(
            "[bridge]\nport = 32167\n[space]\naxis_map = '+z+y-x'\nbody_rotation = '-x-y+z'\n",
            "[calibration]\nfix_scale = true\n[watch]\nignored = true\n",
        ))
        .unwrap();
        assert_eq!(config.port, 32_167);
        assert_eq!(config.axis_map, "+z+y-x".parse().unwrap());
        assert_eq!(config.body_rotation, "-x-y+z".parse().unwrap());
        assert!(config.calibration_fix_scale);
    }

    #[test]
    fn unreadable_body_origin_uses_the_same_read_fallback_as_body_rotation() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        for value in ["'hub'", "42", "''"] {
            fs::write(&path, format!("[space]\nbody_origin={value}"))?;
            assert_eq!(
                RunConfig::read(Some(&path)),
                (RunConfig::default(), Some(ConfigWarning::BodyOrigin))
            );
        }
        fs::write(&path, "[space]\nbody_rotation='synthetic-private-value'")?;
        assert_eq!(
            RunConfig::read(Some(&path)),
            (RunConfig::default(), Some(ConfigWarning::BodyRotation))
        );
        Ok(())
    }

    #[test]
    fn bridge_motion_defaults_and_valid_values_survive_config_read() -> io::Result<()> {
        assert_eq!(
            RunConfig::default().bridge,
            BridgeSettings {
                send_velocity: true,
                angular_velocity: AngularVelocity::Local,
                extra_prediction_ms: 0,
                identify_wait_ms: 10_000,
            }
        );
        assert_eq!(RunConfig::read(None), (RunConfig::default(), None));
        for text in ["", "[bridge]\nport = 27316\n"] {
            assert_eq!(
                RunConfig::parse_with_warning(text),
                Ok((RunConfig::default(), None))
            );
        }
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        for send_velocity in [false, true] {
            for (name, angular_velocity) in [
                ("off", AngularVelocity::Off),
                ("body", AngularVelocity::Body),
                ("local", AngularVelocity::Local),
            ] {
                for extra_prediction_ms in [0, 1, 50] {
                    let text = format!(
                        "[bridge]\nport = 32167\nsend_velocity = {send_velocity}\nangular_velocity = '{name}'\nextra_prediction_ms = {extra_prediction_ms}\n"
                    );
                    let expected = RunConfig {
                        port: 32_167,
                        bridge: BridgeSettings {
                            send_velocity,
                            angular_velocity,
                            extra_prediction_ms,
                            ..BridgeSettings::default()
                        },
                        ..RunConfig::default()
                    };
                    assert_eq!(RunConfig::parse_with_warning(&text), Ok((expected, None)));
                    fs::write(&path, &text)?;
                    assert_eq!(RunConfig::read(Some(&path)), (expected, None));
                    assert_eq!(fs::read_to_string(&path)?, text);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn explicit_angular_off_survives_validation_fallback_without_rewriting_config() -> io::Result<()>
    {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        assert_eq!(RunConfig::read(Some(&path)), (RunConfig::default(), None));
        assert!(!path.exists());
        for angular in [
            "'off'", "'body'", "'local'", "'OFF'", "true", "0", "['off']", "{}",
        ] {
            for (invalid, warning) in [
                ("port = 0\n", ConfigWarning::Port),
                ("port = 'synthetic-private-port'\n", ConfigWarning::Syntax),
                ("[space]\naxis_map = 'invalid'\n", ConfigWarning::AxisMap),
            ] {
                let text = format!(
                    "[bridge]\nangular_velocity = {angular}\n{invalid}[k4]\nwake = false\n"
                );
                fs::write(&path, &text)?;
                let mut expected = RunConfig::default();
                expected.k4.wake = false;
                if angular == "'off'" {
                    expected.bridge.angular_velocity = AngularVelocity::Off;
                }
                assert_eq!(
                    RunConfig::read(Some(&path)),
                    (expected, Some(warning)),
                    "{text}"
                );
                assert_eq!(fs::read_to_string(&path)?, text);
            }
        }
        Ok(())
    }

    #[test]
    fn bridge_identify_wait_rejects_invalid_values_without_changing_other_settings() {
        let settings = |identify_wait| {
            format!(
                "[bridge]\nport = 32167\nsend_velocity = true\nidentify_wait_ms = {identify_wait}\n[k4]\nhost_pick_ms = 1300\n"
            )
        };
        let (baseline, warning) = RunConfig::parse_with_warning(&settings("1000")).unwrap();
        assert_eq!(warning, None);
        assert_eq!(baseline.bridge.identify_wait_ms, 1_000);
        assert_eq!(baseline.k4.runtime.host_pick_ms, 1_300);

        let (config, warning) = RunConfig::parse_with_warning(&settings("30000")).unwrap();
        assert_eq!(warning, None);
        assert_eq!(config.bridge.identify_wait_ms, 30_000);

        let mut expected = baseline;
        expected.bridge.identify_wait_ms = 10_000;
        for value in ["-1", "999", "30001", "1000.0", "'1000'", "true", "[]"] {
            assert_eq!(
                RunConfig::parse_with_warning(&settings(value)),
                Ok((expected, Some(ConfigWarning::BridgeIdentifyWait))),
                "bridge.identify_wait_ms = {value}"
            );
        }
    }

    #[test]
    fn obsolete_k4_identify_wait_is_ignored_without_resetting_other_settings() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        let settings = concat!(
            "[bridge]\nport = 32167\nidentify_wait_ms = 1200\n",
            "[tracker]\ncamera_fps = 60\n",
            "[k4]\nhost_pick_ms = 1300\nhost_wifi_wait_ms = 3800\n",
            "handover = false\nwake = false\nrewake = false\n",
        );
        let expected = RunConfig::parse(settings).unwrap();
        assert_eq!(expected.bridge.identify_wait_ms, 1_200);
        assert_eq!(expected.k4.runtime.host_pick_ms, 1_300);
        assert_eq!(expected.k4.runtime.host_wifi_wait_ms, 3_800);
        assert_eq!(expected.k4.camera_fps, Some(60));
        assert!(!expected.k4.runtime.handover);
        assert!(!expected.k4.wake);
        assert!(!expected.k4.rewake);
        for value in ["2400", "'synthetic-private-value'"] {
            let text = format!("{settings}identify_wait_ms = {value}\n");
            assert_eq!(RunConfig::parse_with_warning(&text), Ok((expected, None)));
            fs::write(&path, text)?;
            assert_eq!(RunConfig::read(Some(&path)), (expected, None));
        }
        Ok(())
    }

    #[test]
    fn invalid_bridge_motion_values_revert_only_the_invalid_field() {
        let unrelated = concat!(
            "[space]\naxis_map = '+z+y-x'\nbody_rotation = '-x-y+z'\n",
            "[calibration]\nfix_scale = true\n[k4]\nhost_pick_ms = 1300\n",
            "[tracker]\ncamera_fps = 60\n[setup]\nintro_s = 5\n",
        );
        let baseline = RunConfig::parse(&format!(
            "[bridge]\nport = 32167\nsend_velocity = false\nangular_velocity = 'body'\nextra_prediction_ms = 25\n{unrelated}"
        )).unwrap();
        let invalid: [(&str, &[&str]); 3] = [
            (
                "send_velocity",
                &["'true'", "0", "1", "nan", "[true]", "{}"],
            ),
            (
                "angular_velocity",
                &[
                    "'world'",
                    "'BODY'",
                    "'body '",
                    "'synthetic-private-value'",
                    "'OFF'",
                    "'off '",
                    "true",
                    "0",
                    "['off']",
                    "{}",
                ],
            ),
            (
                "extra_prediction_ms",
                &[
                    "-1", "51", "256", "1.5", "nan", "inf", "-inf", "'25'", "true", "[]", "{}",
                ],
            ),
        ];
        for (field, values) in invalid {
            for value in values {
                let (send, angular, prediction) = match field {
                    "send_velocity" => (*value, "'body'", "25"),
                    "angular_velocity" => ("false", *value, "25"),
                    "extra_prediction_ms" => ("false", "'body'", *value),
                    _ => unreachable!("only the three bridge motion fields are in this matrix"),
                };
                let text = format!(
                    "[bridge]\nport = 32167\nsend_velocity = {send}\nangular_velocity = {angular}\nextra_prediction_ms = {prediction}\n{unrelated}"
                );
                let mut expected = baseline;
                match field {
                    "send_velocity" => expected.bridge.send_velocity = true,
                    "extra_prediction_ms" => expected.bridge.extra_prediction_ms = 0,
                    "angular_velocity" => expected.bridge.angular_velocity = AngularVelocity::Local,
                    _ => unreachable!("only the three bridge motion fields are in this matrix"),
                }
                assert_eq!(
                    RunConfig::parse_with_warning(&text),
                    Ok((expected, Some(ConfigWarning::BridgeMotion))),
                    "{field} = {value}",
                );
            }
        }
    }

    #[test]
    fn combined_bridge_motion_errors_keep_other_settings_and_one_fixed_warning() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        fs::write(
            &path,
            concat!(
                "[bridge]\nport = 32167\nsend_velocity = 'synthetic-private-flag'\n",
                "angular_velocity = 'synthetic-private-frame'\nextra_prediction_ms = 'synthetic-private-time'\n",
                "[space]\naxis_map = '+z+y-x'\nbody_rotation = '-x-y+z'\n",
                "[calibration]\nfix_scale = true\n[k4]\nhost_pick_ms = 1300\n[setup]\nintro_s = 5\n",
            ),
        )?;
        let (config, warning) = RunConfig::read(Some(&path));
        let expected = RunConfig::parse(concat!(
            "[bridge]\nport = 32167\n[space]\naxis_map = '+z+y-x'\nbody_rotation = '-x-y+z'\n",
            "[calibration]\nfix_scale = true\n[k4]\nhost_pick_ms = 1300\n[setup]\nintro_s = 5\n",
        ))
        .unwrap();
        assert_eq!(config, expected);
        assert_eq!(warning, Some(ConfigWarning::BridgeMotion));
        let message = warning.unwrap().to_string();
        assert_eq!(message, ConfigWarning::BridgeMotion.message());
        assert_eq!(
            message,
            "bridge.send_velocity は true または false、angular_velocity は 'off'、'body'、'local' のどれか、extra_prediction_ms は 0〜50 の整数にしてください。不正な項目だけ、それぞれ true、'local'、0 を使います。"
        );
        assert!(!message.contains("synthetic-private"));
        assert!(!message.contains(path.to_string_lossy().as_ref()));
        Ok(())
    }

    #[test]
    fn run_config_reads_the_documented_k4_and_tracker_settings() {
        assert_eq!(
            RunConfig::default().k4,
            K4Settings {
                runtime: RuntimeConfig {
                    host_pick_ms: 1_000,
                    host_wifi_wait_ms: 3_000,
                    restart_wait_ms: 3_000,
                    client_relink_max: 2,
                    handover: true,
                    handoff_roles: true,
                    host_query: true,
                    host_query_available: false,
                    standby_restart_ms: 0,
                },
                send_gap_ms: 10,
                hub_check_ms: 250,
                wake: true,
                rewake: true,
                wake_watch_ms: 3_000,
                wake_reply_ms: 1_000,
                reconnect_hint_s: 30,
                camera_fps: None,
                wifi_country: *b"FR",
            }
        );
        let config = RunConfig::parse(concat!(
            "[k4]\nhost_pick_ms = 1300\n",
            "host_wifi_wait_ms = 3800\nrestart_wait_ms = 3900\nsend_gap_ms = 16\n",
            "hub_check_ms = 160\nwifi_country = 'JP'\n[tracker]\ncamera_fps = 60\n",
        ))
        .unwrap();
        assert_eq!(
            config.k4,
            K4Settings {
                runtime: RuntimeConfig {
                    host_pick_ms: 1_300,
                    host_wifi_wait_ms: 3_800,
                    restart_wait_ms: 3_900,
                    client_relink_max: 2,
                    handover: true,
                    handoff_roles: true,
                    host_query: true,
                    host_query_available: false,
                    standby_restart_ms: 0,
                },
                send_gap_ms: 16,
                hub_check_ms: 160,
                wake: true,
                rewake: true,
                wake_watch_ms: 3_000,
                wake_reply_ms: 1_000,
                reconnect_hint_s: 30,
                camera_fps: Some(60),
                wifi_country: *b"JP",
            }
        );
        assert_eq!(
            RunConfig::parse("[k4]\nhub_check_ms = 1").unwrap().k4,
            K4Settings {
                hub_check_ms: 1,
                ..K4Settings::default()
            }
        );
    }

    #[test]
    fn startup_wake_settings_use_documented_defaults_and_accept_only_bounded_milliseconds() {
        for (watch, reply) in [(500, 200), (30_000, 10_000)] {
            let parsed = RunConfig::parse(&format!(
                "[k4]\nwake = false\nwake_watch_ms = {watch}\nwake_reply_ms = {reply}\n"
            ))
            .unwrap();
            assert!(!parsed.k4.wake);
            assert_eq!(parsed.k4.wake_watch_ms, watch);
            assert_eq!(parsed.k4.wake_reply_ms, reply);
        }
        for (key, values) in [
            (
                "wake_watch_ms",
                &[
                    "499",
                    "30001",
                    "-1",
                    "3.5",
                    "true",
                    "'synthetic-private-value'",
                ][..],
            ),
            (
                "wake_reply_ms",
                &[
                    "199",
                    "10001",
                    "-1",
                    "3.5",
                    "false",
                    "'synthetic-private-value'",
                ][..],
            ),
            ("wake", &["0", "1", "'false'", "[]"][..]),
        ] {
            for value in values {
                assert_eq!(
                    RunConfig::parse(&format!("[k4]\n{key} = {value}\n")),
                    Err(ConfigWarning::K4Option)
                );
            }
        }
        assert_eq!(
            RunConfig::parse("[k4]\nwake = true\ntry = 'MVP'\n").unwrap(),
            RunConfig::default()
        );
    }

    #[test]
    fn handover_accepts_only_booleans_and_defaults_to_enabled() {
        assert!(RunConfig::default().k4.runtime.handover);
        for enabled in [false, true] {
            let config = RunConfig::parse(&format!("[k4]\nhandover = {enabled}\n")).unwrap();
            assert_eq!(config.k4.runtime.handover, enabled);
        }
        for value in ["0", "1", "'false'", "[]", "1.0"] {
            assert_eq!(
                RunConfig::parse(&format!("[k4]\nhandover = {value}\n")),
                Err(ConfigWarning::K4Option)
            );
        }
    }

    #[test]
    fn restart_host_options_accept_only_booleans_and_default_to_enabled() {
        let defaults = RunConfig::parse("").unwrap();
        assert!(defaults.k4.runtime.handoff_roles);
        assert!(defaults.k4.runtime.host_query);
        assert!(!defaults.k4.runtime.host_query_available);
        for option in ["handoff_roles", "host_query"] {
            for enabled in [false, true] {
                let config = RunConfig::parse(&format!("[k4]\n{option} = {enabled}\n")).unwrap();
                if option == "handoff_roles" {
                    assert_eq!(config.k4.runtime.handoff_roles, enabled);
                    assert!(config.k4.runtime.host_query);
                } else {
                    assert_eq!(config.k4.runtime.host_query, enabled);
                    assert!(config.k4.runtime.handoff_roles);
                }
                assert!(!config.k4.runtime.host_query_available);
            }
            for value in ["0", "1", "'false'", "[]", "1.0", "{}"] {
                assert_eq!(
                    RunConfig::parse(&format!("[k4]\n{option} = {value}\n")),
                    Err(ConfigWarning::K4Option),
                    "{option} = {value}",
                );
            }
        }
        let disabled =
            RunConfig::parse("[k4]\nhandoff_roles = false\nhost_query = false\n").unwrap();
        assert!(!disabled.k4.runtime.handoff_roles);
        assert!(!disabled.k4.runtime.host_query);
        assert!(!disabled.k4.runtime.host_query_available);
    }

    #[test]
    fn restart_host_off_switches_survive_unrelated_validation_failures() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        for switches in [
            "handoff_roles = false\n",
            "host_query = false\n",
            "handoff_roles = false\nhost_query = false\n",
        ] {
            for (prefix, invalid, warning) in [
                ("", "wake_watch_ms = 499\n", ConfigWarning::K4Option),
                ("[bridge]\nport = 0\n", "", ConfigWarning::Port),
                (
                    "",
                    "host_pick_ms = 'synthetic-private-value'\n",
                    ConfigWarning::Syntax,
                ),
            ] {
                fs::write(&path, format!("{prefix}[k4]\n{switches}{invalid}"))?;
                let (fallback, actual_warning) = RunConfig::read(Some(&path));
                let expected = RunConfig::parse(&format!("[k4]\n{switches}")).unwrap();
                assert_eq!(fallback, expected, "{switches}{invalid}");
                assert_eq!(actual_warning, Some(warning));
                assert!(!fallback.k4.runtime.host_query_available);
            }
        }
        Ok(())
    }

    #[test]
    fn invalid_restart_host_option_does_not_clear_the_other_off_switch() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        for (valid, invalid) in [
            ("handoff_roles", "host_query"),
            ("host_query", "handoff_roles"),
        ] {
            fs::write(
                &path,
                format!("[k4]\n{valid} = false\n{invalid} = 'false'\n"),
            )?;
            let expected = RunConfig::parse(&format!("[k4]\n{valid} = false\n")).unwrap();
            assert_eq!(
                RunConfig::read(Some(&path)),
                (expected, Some(ConfigWarning::K4Option))
            );
        }
        Ok(())
    }

    #[test]
    fn configuration_cannot_override_runtime_host_query_availability() {
        let config =
            RunConfig::parse("[k4]\nhost_query = true\nhost_query_available = true\n").unwrap();
        assert!(config.k4.runtime.host_query);
        assert!(!config.k4.runtime.host_query_available);
    }

    #[test]
    fn handover_off_survives_other_invalid_settings() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        for (text, warning) in [
            (
                "[k4]\nhandover = false\nwake_watch_ms = 499\n",
                ConfigWarning::K4Option,
            ),
            (
                "[bridge]\nport = 0\n[k4]\nhandover = false\n",
                ConfigWarning::Port,
            ),
            (
                "[k4]\nhandover = false\nhost_pick_ms = 'synthetic-private-value'\n",
                ConfigWarning::Syntax,
            ),
        ] {
            fs::write(&path, text)?;
            let mut fallback = RunConfig::default();
            fallback.k4.runtime.handover = false;
            assert_eq!(RunConfig::read(Some(&path)), (fallback, Some(warning)));
        }
        fs::write(&path, "[k4]\nhandover = 'false'\n")?;
        assert_eq!(
            RunConfig::read(Some(&path)),
            (RunConfig::default(), Some(ConfigWarning::K4Option))
        );
        Ok(())
    }

    #[test]
    fn rewake_accepts_only_booleans_and_defaults_to_enabled() {
        assert!(RunConfig::default().k4.rewake);
        for enabled in [false, true] {
            let config = RunConfig::parse(&format!("[k4]\nrewake = {enabled}\n")).unwrap();
            assert_eq!(config.k4.rewake, enabled);
        }
        for value in ["0", "1", "'false'", "[]", "1.0"] {
            assert_eq!(
                RunConfig::parse(&format!("[k4]\nrewake = {value}\n")),
                Err(ConfigWarning::K4Option)
            );
        }
    }

    #[test]
    fn explicit_reconnect_off_switches_survive_validation_fallback() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        for (text, warning) in [
            (
                "[k4]\nwake = false\nrewake = false\nhandover = false\nwake_watch_ms = 499\n",
                ConfigWarning::K4Option,
            ),
            (
                "[bridge]\nport = 0\n[k4]\nwake = false\nrewake = false\nhandover = false\n",
                ConfigWarning::Port,
            ),
            (
                "[k4]\nwake = false\nrewake = false\nhandover = false\nhost_pick_ms = 'synthetic-private-value'\n",
                ConfigWarning::Syntax,
            ),
        ] {
            fs::write(&path, text)?;
            let mut fallback = RunConfig::default();
            fallback.k4.wake = false;
            fallback.k4.rewake = false;
            fallback.k4.runtime.handover = false;
            assert_eq!(RunConfig::read(Some(&path)), (fallback, Some(warning)));
        }
        fs::write(&path, "[k4]\nrewake = 'false'\n")?;
        assert_eq!(
            RunConfig::read(Some(&path)),
            (RunConfig::default(), Some(ConfigWarning::K4Option))
        );
        Ok(())
    }

    #[test]
    fn explicit_wake_off_survives_other_invalid_settings_and_fixed_fallback() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        for (text, warning) in [
            (
                "[k4]\nwake = false\nwake_watch_ms = 499\n",
                ConfigWarning::K4Option,
            ),
            (
                "[k4]\nwake = false\nsend_gap_ms = 0\n",
                ConfigWarning::K4Option,
            ),
            (
                "[bridge]\nport = 0\n[k4]\nwake = false\n",
                ConfigWarning::Port,
            ),
            (
                "[k4]\nwake = false\nhost_pick_ms = 'synthetic-private-value'\n",
                ConfigWarning::Syntax,
            ),
        ] {
            fs::write(&path, text)?;
            let mut fallback = RunConfig::default();
            fallback.k4.wake = false;
            assert_eq!(RunConfig::read(Some(&path)), (fallback, Some(warning)));
            assert!(!warning.message().contains("synthetic-private-value"));
        }
        fs::write(&path, "[k4]\nwake = 'false'\n")?;
        assert_eq!(
            RunConfig::read(Some(&path)),
            (RunConfig::default(), Some(ConfigWarning::K4Option))
        );
        Ok(())
    }

    #[test]
    fn reconnect_hint_defaults_to_thirty_seconds_and_accepts_positive_whole_seconds() {
        assert_eq!(RunConfig::default().k4.reconnect_hint_s, 30);
        assert_eq!(
            RunConfig::parse("[k4]\nreconnect_hint_s = 7\n")
                .unwrap()
                .k4
                .reconnect_hint_s,
            7
        );
        for value in [
            "0",
            "-1",
            "1.5",
            "true",
            "'synthetic-private-value'",
            "9223372036854775807",
        ] {
            assert_eq!(
                RunConfig::parse(&format!("[k4]\nreconnect_hint_s = {value}\n")),
                Err(ConfigWarning::K4Option),
            );
        }
    }

    #[test]
    fn run_config_has_no_file_option_for_trial_authorization() {
        assert_eq!(
            RunConfig::parse(concat!(
                "try = 'K4'\n[k4]\ntry = 'K4'\n",
                "[setup]\ntry = 'K6'\nfeature_enabled = true\n",
            )),
            Ok(RunConfig::default())
        );
    }

    #[test]
    fn setup_camera_axis_defaults_to_negative_y_and_accepts_the_legacy_positive_z() {
        let negative_y = ScanConfig::try_from(ScanSettings {
            camera_axis: SignedAxis::NegY,
            ..ScanSettings::default()
        })
        .unwrap();
        for source in ["", "[setup]\n", "[setup]\nintro_s = 5\n"] {
            assert_eq!(RunConfig::parse(source).unwrap().setup.scan, negative_y);
        }
        let positive_z = ScanConfig::try_from(ScanSettings {
            camera_axis: SignedAxis::PosZ,
            ..ScanSettings::default()
        })
        .unwrap();
        assert_eq!(
            RunConfig::parse("[setup]\ncamera_axis = '+Z'\n")
                .unwrap()
                .setup
                .scan,
            positive_z
        );
        assert!(positive_z.level_ok(openut_space::Quat::IDENTITY));
        assert!(!negative_y.level_ok(openut_space::Quat::IDENTITY));
    }

    #[test]
    fn setup_heading_defaults_are_twenty_five_degrees_and_one_and_a_half_seconds() {
        let expected = ScanConfig::try_from(ScanSettings {
            turn_tol_deg: 25.0,
            turn_hold: Duration::from_millis(1_500),
            ..ScanSettings::default()
        })
        .unwrap();
        for source in ["", "[setup]\n", "[setup]\nintro_s = 5\n"] {
            assert_eq!(RunConfig::parse(source).unwrap().setup.scan, expected);
        }
        let legacy = ScanConfig::try_from(ScanSettings {
            turn_tol_deg: 20.0,
            turn_hold: Duration::from_secs(1),
            ..ScanSettings::default()
        })
        .unwrap();
        assert_ne!(expected, legacy);
        assert_eq!(
            RunConfig::parse("[setup]\nturn_tol_deg = 20\nturn_hold_s = 1.0\n")
                .unwrap()
                .setup
                .scan,
            legacy
        );
    }

    #[test]
    fn run_config_reads_setup_timings_and_scan_settings() {
        let config = RunConfig::parse(concat!(
            "[setup]\nbutton_short_s = 0.75\nidentify_every_s = 2.8\nsettle_s = 2\nstart_wait_s = 31\n",
            "intro_s = 4.25\nrefine_wait_s = 6\nsave_delay_s = 3.125\n",
            "lost_show_s = 0.625\nlost_max_s = 21.5\n",
            "save_wait_s = 32\nsync_grace_s = 183\nmax_s = 901\n",
            "camera_axis = '-X'\nhandedness = 'left'\nprogress = 'timer'\n",
            "level_deg = 24\nreach_up_deg = 41\nreach_down_deg = 26\nreach_side_deg = 46\n",
            "turn_tol_deg = 29\nmax_turn_deg_s = 175\nhold_s = 0.125\n",
            "overspeed_hold_s = 1.5\narea_max_s = 65\narea_timer_s = 23\n",
            "next_area_s = 4.75\nhigh_next_s = 5.25\nturn_hold_s = 0.875\n",
        ))
        .unwrap();
        assert_eq!(
            config.setup,
            SetupConfig {
                button_short_ms: 750,
                scan: ScanConfig::try_from(ScanSettings {
                    camera_axis: SignedAxis::NegX,
                    handedness: Handedness::Reversing,
                    progress: ProgressMode::Timer,
                    level_deg: 24.0,
                    reach_up_deg: 41.0,
                    reach_down_deg: 26.0,
                    reach_side_deg: 46.0,
                    turn_tol_deg: 29.0,
                    max_turn_deg_s: 175.0,
                    hold: Duration::from_millis(125),
                    overspeed_hold: Duration::from_millis(1_500),
                    area_max: Duration::from_secs(65),
                    area_timer: Duration::from_secs(23),
                    next_area: Duration::from_millis(4_750),
                    high_next: Duration::from_millis(5_250),
                    turn_hold: Duration::from_millis(875),
                    ..ScanSettings::default()
                })
                .unwrap(),
                identify_every_ms: 2_800,
                settle_ms: 2_000,
                start_wait_ms: 31_000,
                intro_ms: 4_250,
                lost_show_ms: 625,
                lost_max_ms: 21_500,
                refine_wait_ms: 6_000,
                save_delay_ms: 3_125,
                save_wait_ms: 32_000,
                sync_grace_ms: 183_000,
                max_ms: 901_000,
            }
        );
    }

    #[test]
    fn setup_tracking_loss_durations_have_the_approved_defaults() {
        for source in ["", "[setup]\n", "[setup]\nintro_s = 5\n"] {
            let setup = RunConfig::parse(source).unwrap().setup;
            assert_eq!(setup.lost_show_ms, 500);
            assert_eq!(setup.lost_max_ms, 20_000);
        }
        let setup = RunConfig::parse("[setup]\nlost_show_s = 0\nlost_max_s = 0\n")
            .unwrap()
            .setup;
        assert_eq!(setup.lost_show_ms, 0);
        assert_eq!(setup.lost_max_ms, 0);
    }

    #[test]
    fn setup_reverts_the_four_scan_angles_together_without_losing_other_settings() -> io::Result<()>
    {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        for (name, invalid) in [
            ("reach_up_deg", "0"),
            ("reach_up_deg", "90.01"),
            ("reach_up_deg", "nan"),
            ("reach_down_deg", "-1"),
            ("reach_down_deg", "91"),
            ("reach_down_deg", "inf"),
            ("reach_side_deg", "0"),
            ("reach_side_deg", "91"),
            ("reach_side_deg", "-inf"),
            ("turn_tol_deg", "0"),
            ("turn_tol_deg", "45"),
            ("turn_tol_deg", "nan"),
        ] {
            let angles = [
                ("reach_up_deg", "42"),
                ("reach_down_deg", "27"),
                ("reach_side_deg", "49"),
                ("turn_tol_deg", "21"),
            ]
            .map(|(key, valid)| format!("{key} = {}", if key == name { invalid } else { valid }))
            .join("\n");
            fs::write(
                &path,
                format!(
                    "[bridge]\nport = 32167\n[setup]\n{angles}\nprogress = 'button'\nlevel_deg = 26\nintro_s = 5\nnext_area_s = 6\nhigh_next_s = 7\nturn_hold_s = 0.5"
                ),
            )?;
            let (config, warning) = RunConfig::read(Some(&path));
            assert_eq!(
                warning,
                Some(ConfigWarning::SetupScanAngles),
                "{name}={invalid}"
            );
            assert_eq!(config.port, 32_167);
            assert_eq!(config.setup.intro_ms, 5_000);
            assert_eq!(
                config.setup.scan,
                ScanConfig::try_from(ScanSettings {
                    level_deg: 26.0,
                    progress: ProgressMode::Button,
                    next_area: Duration::from_secs(6),
                    high_next: Duration::from_secs(7),
                    turn_hold: Duration::from_millis(500),
                    ..ScanSettings::default()
                })
                .unwrap(),
                "all four angles reset together for {name}={invalid}"
            );
        }
        Ok(())
    }

    #[test]
    fn setup_reads_boundary_angles_and_zero_new_durations() {
        let setup = RunConfig::parse(concat!(
            "[setup]\nreach_up_deg = 90\nreach_down_deg = 90\nreach_side_deg = 90\n",
            "turn_tol_deg = 44.999\nnext_area_s = 0\nhigh_next_s = 0\nturn_hold_s = 0\n",
        ))
        .unwrap()
        .setup;
        assert_eq!(
            setup.scan,
            ScanConfig::try_from(ScanSettings {
                reach_up_deg: 90.0,
                reach_down_deg: 90.0,
                reach_side_deg: 90.0,
                turn_tol_deg: 44.999,
                next_area: Duration::ZERO,
                high_next: Duration::ZERO,
                turn_hold: Duration::ZERO,
                ..ScanSettings::default()
            })
            .unwrap()
        );
        let defaults = RunConfig::parse("[setup]\n").unwrap().setup;
        assert_eq!(defaults.settle_ms, 0);
        assert_eq!(defaults.scan.reach_angles().up_deg, 40.0);
        assert_eq!(defaults.scan.reach_angles().down_deg, 25.0);
        assert_eq!(defaults.scan.reach_angles().side_deg, 45.0);
        assert_eq!(
            defaults.scan.next_area_delay(),
            Duration::from_millis(4_400)
        );
        assert_eq!(
            defaults.scan.high_next_delay(),
            Duration::from_millis(4_900)
        );
    }

    #[test]
    fn retired_setup_angle_keys_are_ignored_without_a_warning() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        fs::write(
            &path,
            concat!(
                "[setup]\nfront_deg = 'retired'\nreach_tol_deg = nan\nturn_min_deg = -1000\n",
                "reach_up_deg = 43\nreach_down_deg = 28\nreach_side_deg = 47\nturn_tol_deg = 22\n",
            ),
        )?;
        let (config, warning) = RunConfig::read(Some(&path));
        assert_eq!(warning, None);
        assert_eq!(
            config.setup.scan,
            ScanConfig::try_from(ScanSettings {
                reach_up_deg: 43.0,
                reach_down_deg: 28.0,
                reach_side_deg: 47.0,
                turn_tol_deg: 22.0,
                ..ScanSettings::default()
            })
            .unwrap()
        );
        Ok(())
    }

    #[test]
    fn invalid_setup_settings_return_a_fixed_warning() {
        for setting in [
            "button_short_s = 0",
            "button_short_s = -1",
            "button_short_s = inf",
            "identify_every_s = -1",
            "settle_s = inf",
            "next_area_s = -0.1",
            "high_next_s = -1",
            "turn_hold_s = -1",
            "next_area_s = nan",
            "high_next_s = inf",
            "turn_hold_s = 1.0e30",
            "lost_show_s = -0.5",
            "lost_show_s = nan",
            "lost_max_s = inf",
            "lost_max_s = 1.0e30",
            "max_s = 1.0e30",
            "area_max_s = 0",
            "camera_axis = 'unknown'",
            "progress = 'unknown'",
            "handedness = 'unknown'",
            "level_deg = 90",
        ] {
            assert_eq!(
                RunConfig::parse(&format!("[setup]\n{setting}")),
                Err(ConfigWarning::SetupOption)
            );
        }
    }

    #[test]
    fn invalid_k4_settings_use_a_fixed_warning_and_defaults() -> io::Result<()> {
        for setting in [
            "host_pick_ms",
            "host_wifi_wait_ms",
            "restart_wait_ms",
            "send_gap_ms",
            "hub_check_ms",
        ] {
            assert_eq!(
                RunConfig::parse(&format!("[k4]\n{setting} = 0")),
                Err(ConfigWarning::K4Option),
            );
        }
        for country in ["", "fr", "1A", "é", "synthetic-private-value"] {
            assert_eq!(
                RunConfig::parse(&format!("[k4]\nwifi_country = '{country}'")),
                Err(ConfigWarning::K4Option),
            );
        }
        assert_eq!(
            RunConfig::parse("[k4]\nhub_check_ms = -1"),
            Err(ConfigWarning::Syntax)
        );
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        fs::write(&path, "[k4]\nwifi_country = 'synthetic-private-value'")?;
        assert_eq!(
            RunConfig::read(Some(&path)),
            (RunConfig::default(), Some(ConfigWarning::K4Option))
        );
        assert!(
            !ConfigWarning::K4Option
                .message()
                .contains("synthetic-private-value")
        );
        Ok(())
    }

    #[test]
    fn rejects_zero_port_invalid_formats_and_mirrors_without_echoing_values() {
        assert_eq!(
            RunConfig::parse("[bridge]\nport = 0"),
            Err(ConfigWarning::Port)
        );
        assert_eq!(
            RunConfig::parse("[space]\naxis_map = '-x+y+z'"),
            Err(ConfigWarning::AxisMap)
        );
        assert_eq!(
            RunConfig::parse("[space]\nbody_rotation = '-x+y+z'"),
            Err(ConfigWarning::BodyRotation)
        );
        let result = RunConfig::parse("[space]\nbody_rotation = 'private-value'")
            .expect_err("unexpected setting must be rejected");
        assert!(!result.message().contains("private-value"));
    }

    #[test]
    fn watch_reads_documented_options_and_ignores_old_tracker_names() {
        let (config, warning) = WatchConfig::parse(
            "log_dir = 'synthetic-logs'\n\
             [notify]\nsteamvr = false\ndesktop = false\n\
             [steamvr]\nshow_s = 12\n\
             [watch]\nhub_process_names = ['SyntheticHub.exe', 'VIVETRACKERSERVER.EXE']\n\
             process_check_s = 11\nstart_wait_s = 61\npoll_ms = 400\nlateness_ms = 9000\n\
             [rules]\nr1.count = 4\nr3.clients = true\n\
             [summary]\ngap_s = 500\nfinalize_delay_s = 45\nmap_time_wait_s = 9\n\
             [notice]\ncooldown_s = 25\nbattery_low_percent = 17\n\
             [trackers.'synthetic-tracker']\nname = 'unused'\n",
        )
        .unwrap();
        assert_eq!(warning, Some(ConfigWarning::LegacyTrackers));
        assert_eq!(config.log_dir.as_deref(), Some(Path::new("synthetic-logs")));
        assert_eq!(
            config.notify,
            NotifyConfig {
                steamvr: false,
                desktop: false
            }
        );
        assert_eq!(
            config.hub_process_names,
            [DEFAULT_HUB_PROCESS, "SyntheticHub.exe"]
        );
        assert_eq!((config.process_check_s, config.start_wait_s), (11, 61));
        assert_eq!((config.poll_ms, config.lateness_ms), (400, 9000));
        assert_eq!(config.steamvr_show_s, 12);
        assert_eq!(config.engine.rules.r1.count, 4);
        assert!(config.engine.rules.r3.clients);
        assert_eq!(config.engine.notice.cooldown_s, 25);
        assert_eq!(config.engine.notice.battery_low_percent, 17);
        assert_eq!(config.engine.summary.gap_s, 500);
        assert_eq!(config.engine.summary.finalize_delay_s, 45);
        assert_eq!(config.engine.summary.map_time_wait_s, 9);
    }

    #[test]
    fn hmd_distance_logging_requires_an_explicit_boolean_opt_in_and_survives_selection_saves() {
        assert!(!WatchConfig::default().hmd_distance);
        assert!(!WatchConfig::parse("").unwrap().0.hmd_distance);
        assert!(
            !WatchConfig::parse("watch.hmd_distance = false")
                .unwrap()
                .0
                .hmd_distance
        );
        assert!(
            WatchConfig::parse("watch.hmd_distance = true")
                .unwrap()
                .0
                .hmd_distance
        );
        let directory = TestDirectory::new().unwrap();
        let path = directory.0.join("config.toml");
        fs::write(&path, "watch.hmd_distance = true").unwrap();
        WatchConfig::save_selections(&path, None, NotifyConfig::default()).unwrap();
        assert!(WatchConfig::read(Some(&path)).0.hmd_distance);
        for invalid in ["'true'", "1", "[]"] {
            fs::write(&path, format!("watch.hmd_distance = {invalid}")).unwrap();
            let (config, warning) = WatchConfig::read(Some(&path));
            assert!(!config.hmd_distance);
            assert_eq!(warning, Some(ConfigWarning::Syntax));
        }
    }

    #[test]
    fn watch_defaults_on_missing_or_invalid_files() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        assert_eq!(
            WatchConfig::read(Some(&path)),
            (WatchConfig::default(), None)
        );
        assert_eq!(WatchConfig::parse(""), Ok((WatchConfig::default(), None)));
        assert_eq!(WatchConfig::default().steamvr_show_s, 10);

        for (text, warning) in [
            ("[watch", ConfigWarning::Syntax),
            ("[watch]\npoll_ms = 0", ConfigWarning::WatchOption),
            ("[steamvr]\nshow_s = 0", ConfigWarning::WatchOption),
            ("[watch]\nprocess_check_s = 0", ConfigWarning::WatchOption),
            ("[watch]\nlateness_ms = -1", ConfigWarning::WatchOption),
            (
                "[watch]\nhub_process_names = ['bad/path']",
                ConfigWarning::WatchOption,
            ),
            ("[rules.r1]\ncount = 0", ConfigWarning::EngineValue),
            ("[rules.r3]\nclients = 'bad'", ConfigWarning::EngineValue),
            (
                "[notice]\nbattery_low_percent = -1",
                ConfigWarning::EngineValue,
            ),
            (
                "[notice]\nbattery_low_percent = 101",
                ConfigWarning::EngineValue,
            ),
        ] {
            fs::write(&path, text)?;
            assert_eq!(
                WatchConfig::read(Some(&path)),
                (WatchConfig::default(), Some(warning))
            );
        }
        Ok(())
    }

    #[test]
    fn selection_rewrite_keeps_other_settings_and_round_trips() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        fs::write(
            &path,
            "[bridge]\nport = 32167\n[rules.r1]\ncount = 4\n[notify]\nother_setting = true\n",
        )?;
        let notify = NotifyConfig {
            steamvr: false,
            desktop: false,
        };
        let selected = Path::new("synthetic-logs");
        WatchConfig::save_selections(&path, Some(selected), notify)?;

        let text = fs::read_to_string(&path)?;
        assert!(text.starts_with('#'));
        let table: Table = toml::from_str(&text).unwrap();
        assert_eq!(table["notify"]["other_setting"].as_bool(), Some(true));
        assert_eq!(RunConfig::parse(&text).unwrap().port, 32_167);
        let (watch, warning) = WatchConfig::read(Some(&path));
        assert_eq!(warning, None);
        assert_eq!(watch.log_dir.as_deref(), Some(selected));
        assert_eq!(watch.notify, notify);
        assert_eq!(watch.engine.rules.r1.count, 4);

        WatchConfig::save_selections(&path, None, NotifyConfig::default())?;
        let (watch, _) = WatchConfig::read(Some(&path));
        assert_eq!(watch.log_dir, None);
        assert_eq!(watch.notify, NotifyConfig::default());
        assert_eq!(fs::read_dir(&directory.0)?.count(), 1);
        Ok(())
    }

    #[test]
    fn malformed_user_settings_are_not_replaced_by_ui_selections() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        let old = "[invalid";
        fs::write(&path, old)?;
        let error = WatchConfig::save_selections(&path, None, NotifyConfig::default()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::read_to_string(path)?, old);
        Ok(())
    }

    #[test]
    fn replay_and_file_overrides_validate_the_same_named_settings() {
        let mut engine = EngineConfig::default();
        set_engine_value(&mut engine, "rules.r5.enabled", &Value::Boolean(true)).unwrap();
        assert!(engine.rules.r5.enabled);
        let before = engine.clone();
        let malformed = "[rules.r1]\ncount = 4\n[summary]\ngap_s = -1"
            .parse()
            .unwrap();
        assert_eq!(
            apply_engine_config(&mut engine, &malformed),
            Err(ConfigWarning::EngineValue)
        );
        assert_eq!(engine, before);
        assert_eq!(
            set_engine_value(&mut engine, "rule-name", &Value::Boolean(true)),
            Err(ConfigWarning::UnknownEngineOption)
        );
    }

    #[test]
    fn scale_history_is_experimental_default_with_an_independent_boolean_switch() {
        assert!(RunConfig::default().calibration_scale_history);
        for enabled in [false, true] {
            let parsed = RunConfig::parse(&format!(
                "[calibration]\nscale_history = {enabled}\nfix_scale = true\n"
            ))
            .unwrap();
            assert_eq!(parsed.calibration_scale_history, enabled);
            assert!(parsed.calibration_fix_scale);
        }
        assert!(RunConfig::parse("[calibration]\nscale_history = 'false'\n").is_err());
    }
}
