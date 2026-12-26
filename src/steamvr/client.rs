//! The thread that owns the SteamVR connection.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::ops::RangeInclusive;
#[cfg(any(windows, test))]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use openut_bridge::MAX_DEVICES;
use openut_space::calib::TimedSample;
use openut_space::fingerprint::{SpaceChangeCause, SpaceFingerprint};
use openut_space::{Pose, Vec3};
use serde::{Deserialize, Serialize};

use crate::calib_flow::ControllerHand;
use crate::calib_flow::devices::ControllerDevice;
use crate::hmd_distance::{self, DistancePose, TrackerDistance};

pub use super::image_path::ImagePath;

/// The image path actually used and the duration of its native upload calls.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ImageUpload {
    pub path: ImagePath,
    pub elapsed: Duration,
}

const RECONNECT_INTERVAL: Duration = Duration::from_secs(10);
const SPACE_SETTLE_INTERVAL: Duration = Duration::from_secs(10);
const EVENT_INTERVAL: Duration = Duration::from_millis(500);
const SAMPLE_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 30);
const DISTANCE_INTERVAL: Duration = Duration::from_secs(1);
#[cfg(any(windows, test))]
const RECORD_INTERVAL: Duration = Duration::from_nanos(1_000_000_000_u64.div_ceil(60));
const EVENT_CAPACITY: usize = 64;
const SPACE_OBSERVATION_CAPACITY: usize = 64;
const SAMPLE_CAPACITY: usize = 64;
#[cfg(any(windows, test))]
const REFERENCE_CAPACITY: usize = 64;
const OVERLAY_CAPACITY: usize = 16;
const REJECTED_CONTROLLER_CAPACITY: usize = 32;
const CONTROLLER_CAPACITY: usize = 64;
const MOTION_SPEED_WINDOW: Duration = Duration::from_millis(100);
const MOTION_MAX_SAMPLE_GAP: Duration = Duration::from_millis(50);
const MOTION_STOP_DELAY: Duration = Duration::from_millis(300);
const MOTION_MIN_SPEED_M_S: f64 = 0.10;
const MOTION_MIN_ANGULAR_SPEED_RAD_S: f64 = 30.0_f64.to_radians();
// OpenVR's ETrackingResult::TrackingResult_Running_OK.
pub(super) const TRACKING_RUNNING_OK: i64 = 200;

/// Safe SteamVR operations performed by a single owning thread.
pub trait Backend {
    /// A failed attempt leaves the backend disconnected.
    fn connect(&mut self) -> Result<(), String>;
    fn disconnect(&mut self);
    fn poll_event(&mut self) -> Option<SteamVrEvent>;
    fn calibration_visible(&mut self) -> bool {
        false
    }
    /// Unknown when the runtime cannot read the HMD activity level.
    fn hmd_worn(&mut self) -> Option<bool> {
        None
    }
    fn raw_poses(&mut self) -> Vec<TrackedPose>;
    /// Cached recording/reference metadata; persistent identities stay in the adapter.
    #[cfg(any(windows, test))]
    fn motion_devices(&mut self) -> Vec<MotionDevice> {
        Vec::new()
    }
    /// Reads raw, unpredicted poses using the cached metadata, without property queries.
    #[cfg(any(windows, test))]
    fn motion_poses(&mut self, _devices: &[MotionDevice]) -> Vec<TrackedPose> {
        self.raw_poses()
    }
    /// Read-only after-capture discovery: runtime index and OpenUT's numeric name.
    fn after_devices(&mut self) -> Vec<(u32, u32)> {
        Vec::new()
    }
    fn display_horizon(&mut self) -> Option<f64> {
        None
    }
    fn raw_display_poses(&mut self, _horizon_s: f64) -> Vec<TrackedPose> {
        Vec::new()
    }
    fn controller_hand(&mut self, _device: u32) -> Option<ControllerHand> {
        None
    }
    fn fingerprint(&mut self) -> Option<SpaceFingerprint>;
    fn overlay(&mut self, command: OverlayCommand) -> OverlayResult;
    /// Consumed immediately after `overlay`, including failed image uploads.
    /// Native backends exclude initialization and other overlay work from this duration.
    fn take_image_upload(&mut self) -> Option<ImageUpload> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackedPose {
    pub device: u32,
    /// Vacant OpenVR slots have no tracked device class.
    pub class: Option<TrackedDeviceClass>,
    pub connected: bool,
    pub valid: bool,
    pub tracking_result: i64,
    pub matrix: [[f32; 4]; 3],
    pub pose: Option<Pose>,
    pub velocity_mps: Vec3,
    pub angular_velocity_rps: Vec3,
}

impl TrackedPose {
    fn tracking_is_valid(&self) -> bool {
        self.valid && self.tracking_result == TRACKING_RUNNING_OK
    }

    fn controller_pose(&self) -> Option<Pose> {
        if self.class == Some(TrackedDeviceClass::Controller)
            && self.connected
            && self.tracking_is_valid()
        {
            self.pose
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackedDeviceClass {
    Hmd,
    Controller,
    GenericTracker,
    Other,
}

/// Session-local discovery, refreshed once per second when recording or estimating.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MotionDevice {
    pub device: u32,
    pub class: TrackedDeviceClass,
    pub hand: Option<ControllerHand>,
    pub openut: bool,
}

/// A bounded copy of the same raw read used by motion recording. Values use
/// the dongle capture's monotonic origin and never contain persistent IDs.
#[cfg(any(windows, test))]
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ReferenceUpdate {
    Snapshot(crate::motion_record::Vr),
    Reset { at_us: u64, reason: ReferenceReset },
}

#[cfg(any(windows, test))]
#[derive(Debug)]
struct ReferenceEnvelope {
    generation: u64,
    update: ReferenceUpdate,
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReferenceReset {
    Connected,
    Disconnected,
    SpaceChanged,
}

/// Coarse metrics only; no position, orientation or persistent identity crosses the worker.
#[derive(Clone, Debug)]
pub struct HmdDistanceBatch {
    pub at: Duration,
    pub rows: Vec<TrackerDistance>,
    connection_epoch: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PoseRejection {
    InvalidMatrix,
    InvalidTracking,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
pub enum MatrixValue {
    Number(f32),
    NonFinite(NonFiniteMatrixValue),
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum NonFiniteMatrixValue {
    #[serde(rename = "NaN")]
    Nan,
    #[serde(rename = "Infinity")]
    PositiveInfinity,
    #[serde(rename = "-Infinity")]
    NegativeInfinity,
}

impl From<f32> for MatrixValue {
    fn from(value: f32) -> Self {
        if value.is_finite() {
            Self::Number(value)
        } else if value.is_nan() {
            Self::NonFinite(NonFiniteMatrixValue::Nan)
        } else if value.is_sign_negative() {
            Self::NonFinite(NonFiniteMatrixValue::NegativeInfinity)
        } else {
            Self::NonFinite(NonFiniteMatrixValue::PositiveInfinity)
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RejectedControllerPose {
    pub at_ms: u64,
    pub reason: PoseRejection,
    pub valid: bool,
    pub tracking_result: i64,
    pub matrix: [[MatrixValue; 4]; 3],
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct PoseDiagnostics {
    /// Distinct known OpenVR indices per class over the attempt.
    pub classes: BTreeMap<TrackedDeviceClass, u64>,
    /// Rejected pose slots, including vacant slots OpenVR marks disconnected.
    pub disconnected: u64,
    pub invalid_matrix: u64,
    pub unsupported_class: u64,
    pub invalid_tracking: BTreeMap<i64, u64>,
    pub queue_dropped: u64,
    pub epoch_dropped: u64,
    pub time_dropped: u64,
    pub rejected_controllers: Vec<RejectedControllerPose>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SteamVrEvent {
    Quit,
    SpaceChanged,
    SpaceChangedBy(SpaceChangeCause),
    Mouse(MouseEvent),
    OverlayImageFailed { handle: u64 },
    CalibrationVisibility(bool),
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouseEvent {
    pub handle: u64,
    pub kind: MouseEventKind,
    pub x: f32,
    pub y: f32,
    pub button: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MouseEventKind {
    Move,
    ButtonDown,
    ButtonUp,
    Leave,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OverlayHandles {
    pub dashboard: u64,
    pub thumbnail: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CreatedOverlay {
    Dashboard(OverlayHandles),
    Notice {
        handle: u64,
        /// The notice works, but other screens may cover it.
        layer_error: Option<String>,
    },
    /// The dashboard's actual image path and upload time, without queueing or rasterization.
    ImageUploaded {
        elapsed: Duration,
        path: ImagePath,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum OverlayCommand {
    CreateDashboard {
        key: String,
        name: String,
    },
    CreateNotice {
        key: String,
        name: String,
        width_m: f32,
        transform: [[f32; 4]; 3],
        /// Overlays with a higher order are drawn over the others.
        sort_order: u32,
        /// Otherwise an open dashboard hides the overlay.
        visible_in_dashboard: bool,
    },
    SetImage {
        handle: u64,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    /// Updates a dashboard's persistent GPU texture instead of recreating a raw image.
    SetTextureImage {
        handle: u64,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    SetWidth {
        handle: u64,
        meters: f32,
    },
    SetMouseScale {
        handle: u64,
        width: f32,
        height: f32,
    },
    Show {
        handle: u64,
    },
    Hide {
        handle: u64,
    },
    Destroy {
        handle: u64,
    },
}

pub type OverlayResult = Result<Option<CreatedOverlay>, String>;

/// Completed dashboard uploads during an attempt, including its final status image.
/// Native timings cover only image upload calls; other backends use their overlay call.
/// Queueing and CPU rasterization are excluded.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct DashboardUploadDiagnostics {
    pub uploads: u64,
    pub failed: u64,
    pub texture_uploads: u64,
    pub raw_uploads: u64,
    pub total_elapsed: Duration,
    pub max_elapsed: Duration,
}

impl DashboardUploadDiagnostics {
    fn record(&mut self, upload: ImageUpload, failed: bool) {
        self.uploads = self.uploads.saturating_add(1);
        match upload.path {
            ImagePath::Texture => self.texture_uploads = self.texture_uploads.saturating_add(1),
            ImagePath::Raw => self.raw_uploads = self.raw_uploads.saturating_add(1),
        }
        let elapsed = upload.elapsed;
        self.failed = self.failed.saturating_add(u64::from(failed));
        self.total_elapsed = self.total_elapsed.saturating_add(elapsed);
        self.max_elapsed = self.max_elapsed.max(elapsed);
    }

    #[cfg(any(windows, test))]
    pub(crate) fn average_ms(self) -> f64 {
        if self.uploads == 0 {
            0.0
        } else {
            self.total_elapsed.as_secs_f64() * 1_000.0 / self.uploads as f64
        }
    }
}

#[derive(Default)]
struct DashboardUploads {
    trial: Option<u64>,
    generation: u64,
    diagnostics: DashboardUploadDiagnostics,
}

impl DashboardUploads {
    fn start(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.trial = Some(self.generation);
        self.diagnostics = DashboardUploadDiagnostics::default();
    }

    fn record(&mut self, trial: u64, upload: ImageUpload, failed: bool) {
        if self.trial == Some(trial) {
            self.diagnostics.record(upload, failed);
        }
    }

    #[cfg(any(windows, test))]
    fn take(&mut self) -> DashboardUploadDiagnostics {
        self.trial = None;
        std::mem::take(&mut self.diagnostics)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ClientEvent {
    Connected,
    Disconnected,
    ConnectionFailed(String),
    /// Read after connecting, when first available, after a space-change event,
    /// or when the connection settles.
    Fingerprint(Option<SpaceFingerprint>),
    CalibrationVisibility {
        visible: bool,
        at: Duration,
        connection_epoch: u64,
    },
    Mouse(MouseEvent),
    OverlayImageFailed {
        handle: u64,
        connection_epoch: u64,
    },
}

/// One completed fingerprint read, retained independently of client notifications.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpaceObservation {
    pub fingerprint: Option<SpaceFingerprint>,
    pub cause: SpaceChangeCause,
    pub since_connection: Duration,
    pub settled: bool,
    pub connection_epoch: u64,
}

/// Current runtime state, retained even if the notification queue is full.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClientState {
    pub connected: bool,
    /// Changes on every successful connection.
    pub connection_epoch: u64,
    /// True after this connection's one scheduled fingerprint reread.
    pub space_settled: bool,
    /// Age of the current connection at the worker's most recent poll or read.
    pub since_connection: Option<Duration>,
    pub fingerprint: Option<SpaceFingerprint>,
    pub hmd_worn: Option<bool>,
    pub calibration_visible: bool,
    pub fingerprint_cause: SpaceChangeCause,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControllerSample {
    pub device: u32,
    pub sample: TimedSample,
    pub hand: Option<ControllerHand>,
    pub moving: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SteamvrTrackerSample {
    /// The selected bridge tracker index; trace storage later aliases it to a slot.
    pub device: u32,
    pub sample: TimedSample,
    pub velocity_mps: Vec3,
    pub angular_velocity_rps: Vec3,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplaySample {
    pub device: u32,
    pub sample: TimedSample,
    pub horizon_s: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SampleBatch {
    pub connection_epoch: u64,
    pub hmd: Option<TimedSample>,
    pub controllers: Vec<ControllerSample>,
    pub steamvr_tracker: Option<SteamvrTrackerSample>,
    pub controller_display: Option<DisplaySample>,
    pub steamvr_tracker_display: Option<DisplaySample>,
}

impl SampleBatch {
    pub fn pose_count(&self) -> u64 {
        u64::from(self.hmd.is_some())
            + self.controllers.len() as u64
            + u64::from(self.steamvr_tracker.is_some())
            + u64::from(self.controller_display.is_some())
            + u64::from(self.steamvr_tracker_display.is_some())
    }
}

#[derive(Default)]
struct MotionDetector {
    samples: VecDeque<TimedSample>,
    moving: bool,
    quiet_since: Option<Duration>,
    rotation_only: bool,
}

impl MotionDetector {
    fn observe(&mut self, sample: TimedSample) -> bool {
        self.observe_mode(sample, false)
    }

    fn observe_rotation(&mut self, sample: TimedSample) -> bool {
        self.observe_mode(sample, true)
    }

    fn observe_mode(&mut self, mut sample: TimedSample, rotation_only: bool) -> bool {
        let previous = self.samples.back().copied();
        if previous.is_some_and(|previous| sample.at <= previous.at) {
            return self.moving;
        }
        let Some(rotation) = sample.pose.rotation.normalized() else {
            *self = Self::default();
            return false;
        };
        if !rotation_only && !sample.pose.position.norm().is_finite() {
            *self = Self::default();
            return false;
        }
        if self.rotation_only != rotation_only {
            // A held position and a recovered position cannot form a velocity.
            self.samples.clear();
            self.quiet_since = None;
        }
        if rotation_only {
            sample.pose.position = Vec3::ZERO;
        }
        sample.pose.rotation = rotation;
        let mut angular_speed = None;
        if let Some(previous) = previous {
            let interval = sample.at - previous.at;
            if interval > MOTION_MAX_SAMPLE_GAP {
                *self = Self::default();
            } else {
                let turn = rotation * previous.pose.rotation.conjugate();
                let sine = Vec3::new(turn.x, turn.y, turn.z).norm();
                angular_speed = Some(2.0 * sine.atan2(turn.w.abs()) / interval.as_secs_f64());
            }
        }
        self.rotation_only = rotation_only;
        self.samples.push_back(sample);
        // The latest complete 100 ms window is centered 50 ms behind this pose.
        let speed = if rotation_only {
            while self.samples.len() > 2 {
                self.samples.pop_front();
            }
            None
        } else {
            sample
                .at
                .checked_sub(MOTION_SPEED_WINDOW)
                .and_then(|start| self.position_at(start))
                .map(|position| {
                    (sample.pose.position - position).norm() / MOTION_SPEED_WINDOW.as_secs_f64()
                })
        };
        if speed.is_some_and(|speed| speed >= MOTION_MIN_SPEED_M_S)
            || angular_speed.is_some_and(|speed| speed >= MOTION_MIN_ANGULAR_SPEED_RAD_S)
        {
            self.moving = true;
            self.quiet_since = None;
        } else if self.moving && (rotation_only || speed.is_some()) && angular_speed.is_some() {
            let quiet_since = *self.quiet_since.get_or_insert(sample.at);
            if sample.at.saturating_sub(quiet_since) >= MOTION_STOP_DELAY {
                self.moving = false;
            }
        }
        self.moving
    }

    fn position_at(&mut self, at: Duration) -> Option<Vec3> {
        while self.samples.get(1).is_some_and(|sample| sample.at <= at) {
            self.samples.pop_front();
        }
        let before = self.samples.front()?;
        let since_before = at.checked_sub(before.at)?;
        if since_before.is_zero() {
            return Some(before.pose.position);
        }
        let after = self.samples.get(1)?;
        let interval = after.at - before.at;
        let weight = since_before.as_secs_f64() / interval.as_secs_f64();
        Some(before.pose.position + (after.pose.position - before.pose.position) * weight)
    }

    fn moving_at(&self, now: Duration) -> bool {
        self.moving
            && self
                .samples
                .back()
                .and_then(|sample| now.checked_sub(sample.at))
                .is_some_and(|age| age <= MOTION_MAX_SAMPLE_GAP)
    }
}

#[derive(Default)]
struct CalibrationMotion {
    visible: bool,
    visible_since: Duration,
    visibility_generation: u64,
    controllers: BTreeMap<u32, MotionDetector>,
    trackers: [MotionDetector; MAX_DEVICES],
}

impl CalibrationMotion {
    fn observe_controllers(&mut self, poses: &[TrackedPose], at: Duration) {
        self.controllers.retain(|device, _| {
            poses
                .iter()
                .any(|input| input.device == *device && input.controller_pose().is_some())
        });
        for input in poses {
            if let Some(pose) = input.controller_pose() {
                self.controllers
                    .entry(input.device)
                    .or_default()
                    .observe(TimedSample { at, pose });
            }
        }
    }
}

#[derive(Default)]
struct Calibration {
    enabled: bool,
    trial: u64,
    devices: BTreeSet<(TrackedDeviceClass, u32)>,
    diagnostics: PoseDiagnostics,
}

impl Calibration {
    fn accepted_pose(&mut self, input: TrackedPose, at: Duration) -> Option<Pose> {
        let diagnostic_class = input.class.map(|class| match class {
            TrackedDeviceClass::GenericTracker => TrackedDeviceClass::Other,
            class => class,
        });
        if let Some(class) = diagnostic_class
            && self.devices.insert((class, input.device))
        {
            *self.diagnostics.classes.entry(class).or_default() += 1;
        }
        if !input.connected {
            self.diagnostics.disconnected += 1;
            return None;
        }
        let Some(pose) = input.pose else {
            self.diagnostics.invalid_matrix += 1;
            self.remember_controller(input, at, PoseRejection::InvalidMatrix);
            return None;
        };
        if !matches!(
            input.class,
            Some(TrackedDeviceClass::Hmd | TrackedDeviceClass::Controller)
        ) {
            self.diagnostics.unsupported_class += 1;
            return None;
        }
        if !input.tracking_is_valid() {
            *self
                .diagnostics
                .invalid_tracking
                .entry(input.tracking_result)
                .or_default() += 1;
            self.remember_controller(input, at, PoseRejection::InvalidTracking);
            return None;
        }
        Some(pose)
    }

    fn remember_controller(&mut self, input: TrackedPose, at: Duration, reason: PoseRejection) {
        if input.class == Some(TrackedDeviceClass::Controller)
            && self.diagnostics.rejected_controllers.len() < REJECTED_CONTROLLER_CAPACITY
        {
            self.diagnostics
                .rejected_controllers
                .push(RejectedControllerPose {
                    at_ms: u64::try_from(at.as_millis()).unwrap_or(u64::MAX),
                    reason,
                    valid: input.valid,
                    tracking_result: input.tracking_result,
                    matrix: input.matrix.map(|row| row.map(MatrixValue::from)),
                });
        }
    }

    fn current_batch(
        &mut self,
        sample: CalibrationBatch,
        state: ClientState,
    ) -> Option<SampleBatch> {
        if sample.trial != self.trial {
            return None;
        }
        if state.connected && sample.batch.connection_epoch == state.connection_epoch {
            Some(sample.batch)
        } else {
            self.diagnostics.epoch_dropped += sample.batch.pose_count();
            None
        }
    }
}

#[derive(Default)]
struct Control {
    stopping: AtomicBool,
    hmd_distance_enabled: AtomicBool,
    hmd_distances: Mutex<Option<HmdDistanceBatch>>,
    calibration: Mutex<Calibration>,
    after_deadline: Mutex<Option<Duration>>,
    after_pair: Mutex<Option<(u32, u32, Option<u32>)>>,
    motion: Mutex<CalibrationMotion>,
    state: Mutex<ClientState>,
    space_observations: Mutex<VecDeque<SpaceObservation>>,
    controller_devices: Mutex<Vec<ControllerDevice>>,
    dashboard_uploads: Mutex<DashboardUploads>,
    #[cfg(any(windows, test))]
    reference_generation: AtomicU64,
}

impl Control {
    fn state(&self) -> ClientState {
        *self.state.lock().expect("SteamVR state lock")
    }

    fn observe_space(&self, observation: SpaceObservation) {
        // Publishers hold the state lock so state and this queue share a snapshot.
        let mut observations = self
            .space_observations
            .lock()
            .expect("SteamVR space observation lock");
        if observations.len() == SPACE_OBSERVATION_CAPACITY {
            observations.pop_front();
        }
        observations.push_back(observation);
    }

    fn set_calibration(&self, enabled: bool) {
        let mut calibration = self.calibration.lock().expect("SteamVR calibration lock");
        if enabled && !calibration.enabled {
            calibration.trial = calibration.trial.wrapping_add(1);
            calibration.devices.clear();
            calibration.diagnostics = PoseDiagnostics::default();
            self.dashboard_uploads
                .lock()
                .expect("SteamVR dashboard upload lock")
                .start();
        }
        calibration.enabled = enabled;
    }

    fn calibration_trial(&self) -> Option<u64> {
        let calibration = self.calibration.lock().expect("SteamVR calibration lock");
        calibration.enabled.then_some(calibration.trial)
    }

    fn after_active(&self, at: Duration) -> bool {
        self.after_deadline
            .lock()
            .expect("SteamVR post-calibration sampling lock")
            .is_some_and(|deadline| at < deadline)
    }

    fn sampling_trial(&self, at: Duration) -> Option<u64> {
        self.calibration_trial().or_else(|| {
            self.after_active(at).then(|| {
                self.calibration
                    .lock()
                    .expect("SteamVR calibration lock")
                    .trial
            })
        })
    }

    fn calibration_visible(&self) -> bool {
        self.calibration_visibility().0
    }

    fn calibration_visibility(&self) -> (bool, Duration, u64) {
        let motion = self.motion.lock().expect("SteamVR calibration motion lock");
        (
            motion.visible,
            motion.visible_since,
            motion.visibility_generation,
        )
    }

    fn controller_moving(&self, device: u32, now: Duration) -> bool {
        self.motion
            .lock()
            .expect("SteamVR calibration motion lock")
            .controllers
            .get(&device)
            .is_some_and(|controller| controller.moving_at(now))
    }

    fn set_calibration_visible(&self, visible: bool, at: Duration) -> bool {
        let mut motion = self.motion.lock().expect("SteamVR calibration motion lock");
        if motion.visible == visible {
            return false;
        }
        let visibility_generation = motion.visibility_generation.wrapping_add(1);
        *motion = CalibrationMotion {
            visible,
            visible_since: at,
            visibility_generation,
            ..CalibrationMotion::default()
        };
        true
    }
}

struct OverlayRequest {
    connection_epoch: u64,
    dashboard_trial: Option<u64>,
    command: OverlayCommand,
    reply: SyncSender<OverlayResult>,
}

#[cfg_attr(test, derive(Debug, PartialEq))]
struct CalibrationBatch {
    trial: u64,
    batch: SampleBatch,
}

struct Outbox {
    events: SyncSender<ClientEvent>,
    samples: SyncSender<CalibrationBatch>,
}

pub struct Client {
    control: Arc<Control>,
    commands: SyncSender<OverlayRequest>,
    events: Receiver<ClientEvent>,
    samples: Receiver<CalibrationBatch>,
    #[cfg(any(windows, test))]
    references: Receiver<ReferenceEnvelope>,
    thread: Option<JoinHandle<()>>,
}

impl Client {
    /// Constructs and operates the backend on the worker. Use the same
    /// monotonic origin as the dongle reader when aligning calibration poses.
    pub fn start<B: Backend>(
        origin: Instant,
        make_backend: impl FnOnce() -> B + Send + 'static,
    ) -> io::Result<Self> {
        Self::start_configured(origin, make_backend, false, |_| {})
    }

    /// Recording-only constructor retained for focused collection tests.
    #[cfg(test)]
    pub(crate) fn start_with_motion<B: Backend>(
        origin: Instant,
        make_backend: impl FnOnce() -> B + Send + 'static,
        motion: Option<crate::run::motion::ClientProducer>,
    ) -> io::Result<Self> {
        Self::start_with_estimation(origin, make_backend, motion, false)
    }

    /// Estimation and motion recording share one 60 Hz native pose read.
    #[cfg(any(windows, test))]
    pub(crate) fn start_with_estimation<B: Backend>(
        origin: Instant,
        make_backend: impl FnOnce() -> B + Send + 'static,
        motion: Option<crate::run::motion::ClientProducer>,
        estimate_enabled: bool,
    ) -> io::Result<Self> {
        Self::start_configured(origin, make_backend, estimate_enabled, move |worker| {
            worker.motion = motion;
            worker.estimate_enabled = estimate_enabled;
        })
    }

    fn start_configured<B: Backend>(
        origin: Instant,
        make_backend: impl FnOnce() -> B + Send + 'static,
        estimate_enabled: bool,
        configure: impl FnOnce(&mut Worker<B>) + Send + 'static,
    ) -> io::Result<Self> {
        let control = Arc::new(Control::default());
        #[cfg(any(windows, test))]
        control
            .reference_generation
            .store(u64::from(estimate_enabled), Ordering::Release);
        #[cfg(not(any(windows, test)))]
        let _ = estimate_enabled;
        let worker_control = Arc::clone(&control);
        let (commands, requests) = mpsc::sync_channel(OVERLAY_CAPACITY);
        let (events_tx, events) = mpsc::sync_channel(EVENT_CAPACITY);
        let (samples_tx, samples) = mpsc::sync_channel(SAMPLE_CAPACITY);
        #[cfg(any(windows, test))]
        let (references_tx, references) = mpsc::sync_channel(REFERENCE_CAPACITY);
        let thread = thread::Builder::new()
            .name("openut-steamvr".to_owned())
            .spawn(move || {
                let outbox = Outbox {
                    events: events_tx,
                    samples: samples_tx,
                };
                let mut worker = Worker::new(make_backend(), origin, Instant::now());
                configure(&mut worker);
                #[cfg(any(windows, test))]
                {
                    worker.reference_generation = u64::from(worker.estimate_enabled);
                    worker.reference_sender = Some(references_tx.clone());
                    if worker.estimate_enabled {
                        worker.references = Some(references_tx);
                    }
                }
                while !worker_control.stopping.load(Ordering::Acquire) {
                    worker.poll(Instant::now(), Instant::now, &worker_control, &outbox);
                    for _ in 0..OVERLAY_CAPACITY {
                        if worker_control.stopping.load(Ordering::Acquire) {
                            break;
                        }
                        let Ok(request) = requests.try_recv() else {
                            break;
                        };
                        worker.overlay(request, &worker_control);
                    }
                    if worker_control.stopping.load(Ordering::Acquire) {
                        break;
                    }
                    let now = Instant::now();
                    let trial =
                        worker_control.sampling_trial(now.saturating_duration_since(origin));
                    thread::park_timeout(worker.wait(now, trial));
                }
                worker.disconnect(Instant::now(), &worker_control);
            })?;
        Ok(Self {
            control,
            commands,
            events,
            samples,
            #[cfg(any(windows, test))]
            references,
            thread: Some(thread),
        })
    }

    /// Drains immediately available reference updates without waiting for the
    /// SteamVR worker. The caller retains only samples at/before a dongle pose.
    #[cfg(any(windows, test))]
    pub(crate) fn reference_updates(&self) -> impl Iterator<Item = ReferenceUpdate> + '_ {
        self.references.try_iter().filter_map(|envelope| {
            let generation = self.control.reference_generation.load(Ordering::Acquire);
            (generation & 1 == 1 && generation == envelope.generation).then_some(envelope.update)
        })
    }

    /// Cancel old queued/in-flight copies even across a rapid off/on pair.
    #[cfg(any(windows, test))]
    pub(crate) fn set_estimate_enabled(&self, enabled: bool) {
        let _ = self.control.reference_generation.try_update(
            Ordering::AcqRel,
            Ordering::Acquire,
            |generation| Some((generation.wrapping_add(2) & !1) | u64::from(enabled)),
        );
        // Drain now; an in-flight old read is filtered by its generation later.
        for _ in self.references.try_iter() {}
        self.wake();
    }

    /// Enables sample delivery for a new trial when calibration is disabled.
    pub fn set_calibration(&self, enabled: bool) {
        if enabled {
            self.control.set_calibration(true);
            self.wake();
        } else {
            self.end_calibration();
        }
    }

    /// Keeps valid controller samples flowing for the completed attempt only.
    /// This does not start a new calibration trial or reset its diagnostics.
    pub fn set_after_deadline(&self, deadline: Option<Duration>) {
        let mut current = self
            .control
            .after_deadline
            .lock()
            .expect("SteamVR post-calibration sampling lock");
        let changed = *current != deadline;
        *current = deadline;
        drop(current);
        if changed {
            self.wake();
        }
    }

    /// Selects the completed pair for the additional diagnostic SteamVR reads.
    pub fn set_after_capture(
        &self,
        deadline: Option<Duration>,
        pair: Option<(u32, u32)>,
        tracker_name_number: Option<u32>,
    ) {
        *self
            .control
            .after_pair
            .lock()
            .expect("SteamVR post-calibration pair lock") =
            pair.map(|(tracker, controller)| (tracker, controller, tracker_name_number));
        self.set_after_deadline(deadline);
    }

    /// Opt-in used only by the Hub watcher; disabled clients make no distance reads.
    pub fn set_hmd_distance(&self, enabled: bool) {
        self.control
            .hmd_distance_enabled
            .store(enabled, Ordering::Release);
        if !enabled {
            self.control
                .hmd_distances
                .lock()
                .expect("SteamVR distance lock")
                .take();
        }
        self.wake();
    }

    /// Takes the latest batch only. A slow consumer cannot accumulate motion history.
    pub fn take_hmd_distances(&self) -> Option<HmdDistanceBatch> {
        let batch = self
            .control
            .hmd_distances
            .lock()
            .expect("SteamVR distance lock")
            .take()?;
        let state = self.state();
        (self.control.hmd_distance_enabled.load(Ordering::Acquire)
            && state.connected
            && batch.connection_epoch == state.connection_epoch)
            .then_some(batch)
    }

    /// Stops sample delivery and returns the diagnostics for this attempt.
    pub fn end_calibration(&self) -> PoseDiagnostics {
        self.finish_calibration(None)
    }

    /// Counts out-of-window controller samples still queued at the end of the trial.
    pub fn end_calibration_in(&self, window: RangeInclusive<Duration>) -> PoseDiagnostics {
        self.finish_calibration(Some(window))
    }

    fn finish_calibration(&self, window: Option<RangeInclusive<Duration>>) -> PoseDiagnostics {
        let report = {
            let mut calibration = self
                .control
                .calibration
                .lock()
                .expect("SteamVR calibration lock");
            calibration.enabled = false;
            let state = self.state();
            for sample in self.samples.try_iter() {
                if let Some(batch) = calibration.current_batch(sample, state)
                    && let Some(window) = &window
                {
                    calibration.diagnostics.time_dropped += batch
                        .controllers
                        .iter()
                        .filter(|controller| !window.contains(&controller.sample.at))
                        .count() as u64;
                }
            }
            std::mem::take(&mut calibration.diagnostics)
        };
        self.wake();
        report
    }

    /// Submits without blocking and returns any unqueued command to the caller.
    /// The worker rejects any queued command whose connection has changed.
    pub fn overlay(
        &self,
        command: OverlayCommand,
    ) -> Result<Receiver<OverlayResult>, OverlayCommand> {
        self.overlay_for_epoch(self.state().connection_epoch, command)
    }

    pub(crate) fn overlay_for_epoch(
        &self,
        connection_epoch: u64,
        command: OverlayCommand,
    ) -> Result<Receiver<OverlayResult>, OverlayCommand> {
        let (reply, response) = mpsc::sync_channel(1);
        let request = OverlayRequest {
            connection_epoch,
            dashboard_trial: self
                .control
                .dashboard_uploads
                .lock()
                .expect("SteamVR dashboard upload lock")
                .trial,
            command,
            reply,
        };
        match self.commands.try_send(request) {
            Ok(()) => {
                self.wake();
                Ok(response)
            }
            Err(mpsc::TrySendError::Full(request) | mpsc::TrySendError::Disconnected(request)) => {
                Err(request.command)
            }
        }
    }

    pub fn events(&self) -> impl Iterator<Item = ClientEvent> + '_ {
        self.events.try_iter()
    }

    pub fn state(&self) -> ClientState {
        self.control.state()
    }

    /// Atomically snapshots state and drains reads in order. If a consumer
    /// falls behind, retain the latest 64 reads; epochs identify old connections.
    pub fn space_observations(&self) -> (ClientState, Vec<SpaceObservation>) {
        let state = self.control.state.lock().expect("SteamVR state lock");
        let observations = self
            .control
            .space_observations
            .lock()
            .expect("SteamVR space observation lock")
            .drain(..)
            .collect();
        (*state, observations)
    }

    /// Drains completed uploads for the attempt, rejecting any later stale replies.
    /// Call after the dashboard has acknowledged the attempt's final status image.
    #[cfg(any(windows, test))]
    pub(crate) fn take_dashboard_upload_diagnostics(&self) -> DashboardUploadDiagnostics {
        self.control
            .dashboard_uploads
            .lock()
            .expect("SteamVR dashboard upload lock")
            .take()
    }

    /// A save-only retry has a fresh report without enabling pose collection.
    #[cfg(windows)]
    pub(crate) fn restart_dashboard_upload_diagnostics(&self) {
        self.control
            .dashboard_uploads
            .lock()
            .expect("SteamVR dashboard upload lock")
            .start();
    }

    /// Most recently observed visibility of the OpenUT dashboard.
    pub fn calibration_visible(&self) -> bool {
        self.control.calibration_visible()
    }

    /// Latest visibility, its shared-clock transition time, and transition generation.
    /// Retained even when a visibility notification cannot enter the event queue.
    pub fn calibration_visibility(&self) -> (bool, Duration, u64) {
        self.control.calibration_visibility()
    }

    /// Latest slot flags, including disconnected and temporarily invalid controllers.
    pub fn controller_devices(&self, now: Duration) -> Vec<ControllerDevice> {
        self.control
            .controller_devices
            .lock()
            .expect("SteamVR controller device lock")
            .iter()
            .copied()
            .map(|mut controller| {
                controller.moving = self.control.controller_moving(controller.device, now);
                controller
            })
            .collect()
    }

    /// Whether a controller has recent motion while the dashboard is visible.
    pub fn controller_moving(&self, device: u32, now: Duration) -> bool {
        self.control.controller_moving(device, now)
    }

    /// Observes a routed tracker's raw pose and reports whether the dashboard is visible.
    pub fn observe_tracker_motion(&self, device: u32, sample: TimedSample) -> bool {
        let mut motion = self
            .control
            .motion
            .lock()
            .expect("SteamVR calibration motion lock");
        if motion.visible
            && let Some(tracker) = motion.trackers.get_mut(device as usize)
        {
            tracker.observe(sample);
        }
        motion.visible
    }

    /// Rotation-only reports affect card motion, never calibration collection.
    pub fn observe_tracker_rotation(&self, device: u32, sample: TimedSample) {
        let mut motion = self
            .control
            .motion
            .lock()
            .expect("SteamVR calibration motion lock");
        if motion.visible
            && let Some(tracker) = motion.trackers.get_mut(device as usize)
        {
            tracker.observe_rotation(sample);
        }
    }

    pub fn clear_tracker_motion(&self, device: u32) {
        let mut motion = self
            .control
            .motion
            .lock()
            .expect("SteamVR calibration motion lock");
        if let Some(tracker) = motion.trackers.get_mut(device as usize) {
            *tracker = MotionDetector::default();
        }
    }

    /// Whether a routed tracker has recent motion, in its original space.
    pub fn tracker_moving(&self, device: u32, now: Duration) -> bool {
        self.control
            .motion
            .lock()
            .expect("SteamVR calibration motion lock")
            .trackers
            .get(device as usize)
            .is_some_and(|tracker| tracker.moving_at(now))
    }

    /// Delivers samples from the current trial and connection. An iterator from
    /// an earlier trial stops without consuming the new trial's samples.
    /// Restart calibration collection when the connection epoch changes.
    pub fn samples(&self) -> impl Iterator<Item = SampleBatch> + '_ {
        let trial = self.control.calibration_trial();
        std::iter::from_fn(move || {
            let trial = trial?;
            let mut calibration = self
                .control
                .calibration
                .lock()
                .expect("SteamVR calibration lock");
            if !calibration.enabled || calibration.trial != trial {
                return None;
            }
            self.samples
                .try_iter()
                .find_map(|sample| calibration.current_batch(sample, self.state()))
        })
    }

    /// Delivers captured post-calibration batches even if the consumer polls
    /// after the deadline or disconnect. The flow validates each sample time.
    pub fn after_samples(&self, connection_epoch: u64) -> impl Iterator<Item = SampleBatch> + '_ {
        let trial = self
            .control
            .calibration
            .lock()
            .expect("SteamVR calibration lock")
            .trial;
        std::iter::from_fn(move || {
            let calibration = self
                .control
                .calibration
                .lock()
                .expect("SteamVR calibration lock");
            if calibration.trial != trial
                || self
                    .control
                    .after_deadline
                    .lock()
                    .expect("SteamVR post-calibration sampling lock")
                    .is_none()
            {
                return None;
            }
            self.samples.try_iter().find_map(|sample| {
                (sample.trial == trial && sample.batch.connection_epoch == connection_epoch)
                    .then_some(sample.batch)
            })
        })
    }

    pub fn shutdown(&mut self) {
        self.control.stopping.store(true, Ordering::Release);
        self.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    fn wake(&self) {
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct Worker<B: Backend> {
    backend: B,
    origin: Instant,
    connected: bool,
    connected_since: Option<Instant>,
    space_settle_at: Option<Instant>,
    next_connect: Instant,
    next_event: Instant,
    next_sample: Option<(Option<u64>, Instant)>,
    next_distance: Option<Instant>,
    next_after_discovery: Option<Instant>,
    after_devices: Vec<(u32, u32)>,
    #[cfg(any(windows, test))]
    motion: Option<crate::run::motion::ClientProducer>,
    #[cfg(any(windows, test))]
    estimate_enabled: bool,
    #[cfg(any(windows, test))]
    references: Option<SyncSender<ReferenceEnvelope>>,
    #[cfg(any(windows, test))]
    reference_sender: Option<SyncSender<ReferenceEnvelope>>,
    #[cfg(any(windows, test))]
    reference_generation: u64,
    #[cfg(any(windows, test))]
    pending_reference_reset: Option<(u64, ReferenceReset)>,
    #[cfg(any(windows, test))]
    next_motion: Option<Instant>,
    #[cfg(any(windows, test))]
    next_motion_discovery: Option<Instant>,
    #[cfg(any(windows, test))]
    motion_devices: Vec<MotionDevice>,
}

impl<B: Backend> Worker<B> {
    fn new(backend: B, origin: Instant, now: Instant) -> Self {
        Self {
            backend,
            origin,
            connected: false,
            connected_since: None,
            space_settle_at: None,
            next_connect: now,
            next_event: now,
            next_sample: None,
            next_distance: None,
            next_after_discovery: None,
            after_devices: Vec::new(),
            #[cfg(any(windows, test))]
            motion: None,
            #[cfg(any(windows, test))]
            estimate_enabled: false,
            #[cfg(any(windows, test))]
            references: None,
            #[cfg(any(windows, test))]
            reference_sender: None,
            #[cfg(any(windows, test))]
            reference_generation: 0,
            #[cfg(any(windows, test))]
            pending_reference_reset: None,
            #[cfg(any(windows, test))]
            next_motion: None,
            #[cfg(any(windows, test))]
            next_motion_discovery: None,
            #[cfg(any(windows, test))]
            motion_devices: Vec::new(),
        }
    }

    fn poll(
        &mut self,
        now: Instant,
        clock: impl Fn() -> Instant,
        control: &Control,
        outbox: &Outbox,
    ) {
        #[cfg(any(windows, test))]
        {
            self.sync_reference_subscription(control);
            self.flush_reference_reset();
        }
        let connecting = !self.connected;
        if connecting {
            if now < self.next_connect {
                return;
            }
            match self.backend.connect() {
                Ok(()) => {
                    let connected_at = clock();
                    self.connected = true;
                    self.connected_since = Some(connected_at);
                    self.space_settle_at = Some(connected_at + SPACE_SETTLE_INTERVAL);
                    self.next_after_discovery = None;
                    self.after_devices.clear();
                    self.next_event = clock();
                    if control.stopping.load(Ordering::Acquire) {
                        return;
                    }
                    let fingerprint = self.backend.fingerprint();
                    let since_connection = clock().saturating_duration_since(connected_at);
                    let hmd_worn = self.backend.hmd_worn();
                    let calibration_visible = self.backend.calibration_visible();
                    {
                        let mut state = control.state.lock().expect("SteamVR state lock");
                        *state = ClientState {
                            connected: true,
                            connection_epoch: state.connection_epoch.wrapping_add(1),
                            space_settled: false,
                            since_connection: Some(since_connection),
                            fingerprint,
                            hmd_worn,
                            calibration_visible,
                            fingerprint_cause: SpaceChangeCause::Connection,
                        };
                        control.observe_space(SpaceObservation {
                            fingerprint,
                            cause: SpaceChangeCause::Connection,
                            since_connection,
                            settled: false,
                            connection_epoch: state.connection_epoch,
                        });
                    }
                    let _ = outbox.events.try_send(ClientEvent::Connected);
                    #[cfg(any(windows, test))]
                    self.motion_event(clock(), crate::motion_record::SteamVrEvent::Connected, None);
                    let _ = outbox
                        .events
                        .try_send(ClientEvent::Fingerprint(fingerprint));
                }
                Err(error) => {
                    self.next_connect = clock() + RECONNECT_INTERVAL;
                    let _ = outbox.events.try_send(ClientEvent::ConnectionFailed(error));
                    return;
                }
            }
        }

        let now = clock();
        self.update_connection_age(now, control);
        let mut visible = None;
        if now >= self.next_event {
            self.next_event = now + EVENT_INTERVAL;
            // Refresh activity before publishing a newly observed space change.
            control.state.lock().expect("SteamVR state lock").hmd_worn = self.backend.hmd_worn();
            for _ in 0..EVENT_CAPACITY {
                if control.stopping.load(Ordering::Acquire) {
                    return;
                }
                match self.backend.poll_event() {
                    None => break,
                    Some(SteamVrEvent::Quit) => {
                        self.disconnect(clock(), control);
                        self.next_connect = clock() + RECONNECT_INTERVAL;
                        let _ = outbox.events.try_send(ClientEvent::Disconnected);
                        return;
                    }
                    Some(SteamVrEvent::SpaceChanged) => {
                        let fingerprint = self.backend.fingerprint();
                        self.publish_fingerprint(
                            fingerprint,
                            SpaceChangeCause::UnknownEvent,
                            clock(),
                            control,
                            outbox,
                        );
                        #[cfg(any(windows, test))]
                        self.motion_event(
                            clock(),
                            crate::motion_record::SteamVrEvent::SpaceChanged,
                            Some(SpaceChangeCause::UnknownEvent),
                        );
                    }
                    Some(SteamVrEvent::SpaceChangedBy(cause)) => {
                        let fingerprint = self.backend.fingerprint();
                        self.publish_fingerprint(fingerprint, cause, clock(), control, outbox);
                        #[cfg(any(windows, test))]
                        self.motion_event(
                            clock(),
                            crate::motion_record::SteamVrEvent::SpaceChanged,
                            Some(cause),
                        );
                    }
                    Some(SteamVrEvent::Mouse(event)) => {
                        let _ = outbox.events.try_send(ClientEvent::Mouse(event));
                    }
                    Some(SteamVrEvent::OverlayImageFailed { handle }) => {
                        let connection_epoch = control.state().connection_epoch;
                        let _ = outbox.events.try_send(ClientEvent::OverlayImageFailed {
                            handle,
                            connection_epoch,
                        });
                    }
                    Some(SteamVrEvent::CalibrationVisibility(is_visible)) => {
                        Self::publish_calibration_visibility(
                            is_visible,
                            clock().saturating_duration_since(self.origin),
                            control,
                            outbox,
                        );
                        visible = Some(is_visible);
                    }
                    Some(SteamVrEvent::Other) => {}
                }
            }
            // The HMD may report its universe only after the client connects.
            if !connecting
                && !control.stopping.load(Ordering::Acquire)
                && control.state().fingerprint.is_none()
                && self
                    .space_settle_at
                    .is_none_or(|deadline| clock() < deadline)
            {
                let fingerprint = self.backend.fingerprint();
                let cause = match control.state().fingerprint_cause {
                    // Settling describes only the one scheduled reread.
                    SpaceChangeCause::ConnectionSettled => SpaceChangeCause::Connection,
                    cause => cause,
                };
                if fingerprint.is_some() {
                    self.publish_fingerprint(fingerprint, cause, clock(), control, outbox);
                } else {
                    self.observe_fingerprint(fingerprint, cause, clock(), control);
                }
            }
            if visible.is_none() {
                visible = Some(self.update_calibration_visibility(&clock, control, outbox));
            }
        }
        let now = clock();
        if self.space_settle_at.is_some_and(|deadline| now >= deadline)
            && !control.stopping.load(Ordering::Acquire)
        {
            self.space_settle_at = None;
            let fingerprint = self.backend.fingerprint();
            self.publish_fingerprint(
                fingerprint,
                SpaceChangeCause::ConnectionSettled,
                clock(),
                control,
                outbox,
            );
        }
        let now = clock();
        #[cfg(any(windows, test))]
        self.sample_motion(now, &clock, control);
        self.sample_hmd_distances(now, &clock, control);
        let sample_at = now.saturating_duration_since(self.origin);
        let trial = control.sampling_trial(sample_at);
        if trial.is_none() && !visible.unwrap_or_else(|| control.calibration_visible()) {
            self.next_sample = None;
            return;
        }
        if self
            .sample_deadline(trial)
            .is_none_or(|deadline| now >= deadline)
            && !control.stopping.load(Ordering::Acquire)
        {
            let visible = visible
                .unwrap_or_else(|| self.update_calibration_visibility(&clock, control, outbox));
            self.next_sample =
                (visible || trial.is_some()).then_some((trial, now + SAMPLE_INTERVAL));
            if !visible && trial.is_none() {
                return;
            }
            let poses = self.backend.raw_poses();
            let at = clock().saturating_duration_since(self.origin);
            control
                .motion
                .lock()
                .expect("SteamVR calibration motion lock")
                .observe_controllers(&poses, at);
            let controllers = poses
                .iter()
                .filter(|input| input.class == Some(TrackedDeviceClass::Controller))
                .take(CONTROLLER_CAPACITY)
                .map(|input| ControllerDevice {
                    device: input.device,
                    hand: self.backend.controller_hand(input.device),
                    connected: input.connected,
                    valid: input.valid,
                    tracking_result: input.tracking_result,
                    moving: false,
                })
                .collect();
            *control
                .controller_devices
                .lock()
                .expect("SteamVR controller device lock") = controllers;
            let Some(trial) = trial else {
                return;
            };
            let mut batch = SampleBatch {
                connection_epoch: control.state().connection_epoch,
                ..SampleBatch::default()
            };
            let mut calibration = control
                .calibration
                .lock()
                .expect("SteamVR calibration lock");
            if (!calibration.enabled && !control.after_active(at))
                || calibration.trial != trial
                || control.stopping.load(Ordering::Acquire)
            {
                return;
            }
            if !calibration.enabled
                && control.after_active(at)
                && let Some(pair) = *control
                    .after_pair
                    .lock()
                    .expect("SteamVR post-calibration pair lock")
            {
                self.capture_after(&poses, pair, at, &clock, control, &mut batch);
            }
            for input in poses {
                let pose = if calibration.enabled {
                    calibration.accepted_pose(input, at)
                } else {
                    input.controller_pose()
                };
                let Some(pose) = pose else {
                    continue;
                };
                let sample = TimedSample { at, pose };
                match input.class {
                    Some(TrackedDeviceClass::Hmd) => batch.hmd = Some(sample),
                    Some(TrackedDeviceClass::Controller) => {
                        batch.controllers.push(ControllerSample {
                            device: input.device,
                            sample,
                            hand: self.backend.controller_hand(input.device),
                            moving: control.controller_moving(input.device, at),
                        })
                    }
                    _ => {}
                }
            }
            let pose_count = batch.pose_count();
            if pose_count != 0
                && outbox
                    .samples
                    .try_send(CalibrationBatch { trial, batch })
                    .is_err()
            {
                calibration.diagnostics.queue_dropped += pose_count;
            }
        }
    }

    fn sample_deadline(&self, trial: Option<u64>) -> Option<Instant> {
        self.next_sample
            .and_then(|(scheduled_trial, deadline)| (scheduled_trial == trial).then_some(deadline))
    }

    fn capture_after(
        &mut self,
        poses: &[TrackedPose],
        (tracker, controller, name_number): (u32, u32, Option<u32>),
        at: Duration,
        clock: &impl Fn() -> Instant,
        control: &Control,
        batch: &mut SampleBatch,
    ) {
        let now = clock();
        if name_number.is_some() && self.next_after_discovery.is_none_or(|next| now >= next) {
            self.after_devices = self.backend.after_devices();
            self.next_after_discovery = Some(now + Duration::from_secs(1));
        }
        let device = self
            .after_devices
            .iter()
            .find_map(|&(index, number)| (Some(number) == name_number).then_some(index));
        let tracker_pose = |input: &TrackedPose| {
            (input.class == Some(TrackedDeviceClass::GenericTracker)
                && input.connected
                && input.tracking_is_valid())
            .then_some(input.pose)
            .flatten()
        };
        if let Some(input) = poses.iter().find(|input| Some(input.device) == device)
            && let Some(pose) = tracker_pose(input)
            && [
                input.velocity_mps.x,
                input.velocity_mps.y,
                input.velocity_mps.z,
                input.angular_velocity_rps.x,
                input.angular_velocity_rps.y,
                input.angular_velocity_rps.z,
            ]
            .into_iter()
            .all(f64::is_finite)
        {
            batch.steamvr_tracker = Some(SteamvrTrackerSample {
                device: tracker,
                sample: TimedSample { at, pose },
                velocity_mps: input.velocity_mps,
                angular_velocity_rps: input.angular_velocity_rps,
            });
        }
        let Some(horizon_s) = self
            .backend
            .display_horizon()
            .filter(|h| (0.0..=0.2).contains(h))
        else {
            return;
        };
        // Native timing/property reads may cross the end of the capture window.
        // Recheck immediately before the only additional pose call.
        if !control.after_active(clock().saturating_duration_since(self.origin))
            || control.stopping.load(Ordering::Acquire)
        {
            return;
        }
        let predicted = self.backend.raw_display_poses(horizon_s);
        if let Some(pose) = predicted
            .iter()
            .find(|input| input.device == controller)
            .and_then(|input| input.controller_pose())
        {
            batch.controller_display = Some(DisplaySample {
                device: controller,
                sample: TimedSample { at, pose },
                horizon_s,
            });
        }
        if let Some(pose) = predicted
            .iter()
            .find(|input| Some(input.device) == device)
            .and_then(tracker_pose)
        {
            batch.steamvr_tracker_display = Some(DisplaySample {
                device: tracker,
                sample: TimedSample { at, pose },
                horizon_s,
            });
        }
    }

    fn sample_hmd_distances(
        &mut self,
        now: Instant,
        clock: impl Fn() -> Instant,
        control: &Control,
    ) {
        if !control.hmd_distance_enabled.load(Ordering::Acquire) {
            self.next_distance = None;
            return;
        }
        if self.next_distance.is_some_and(|deadline| now < deadline)
            || control.stopping.load(Ordering::Acquire)
        {
            return;
        }
        self.next_distance = Some(now + DISTANCE_INTERVAL);
        let at = clock().saturating_duration_since(self.origin);
        let poses = self.backend.raw_poses();
        let distance_pose = |input: &TrackedPose| DistancePose {
            valid: input.connected && input.valid && input.pose.is_some(),
            position: input.pose.map_or([0.0; 3], |pose| {
                [pose.position.x, pose.position.y, pose.position.z]
            }),
        };
        let rows = poses
            .iter()
            .find(|input| input.class == Some(TrackedDeviceClass::Hmd))
            .map_or_else(Vec::new, |hmd| {
                hmd_distance::measure(
                    distance_pose(hmd),
                    poses
                        .iter()
                        .filter(|input| input.class == Some(TrackedDeviceClass::GenericTracker))
                        .map(|input| (input.device, distance_pose(input))),
                )
            });
        if control.hmd_distance_enabled.load(Ordering::Acquire)
            && !control.stopping.load(Ordering::Acquire)
        {
            let connection_epoch = control.state().connection_epoch;
            *control.hmd_distances.lock().expect("SteamVR distance lock") =
                Some(HmdDistanceBatch {
                    at,
                    rows,
                    connection_epoch,
                });
        }
    }

    #[cfg(any(windows, test))]
    fn sync_reference_subscription(&mut self, control: &Control) {
        let generation = control.reference_generation.load(Ordering::Acquire);
        if generation == self.reference_generation {
            return;
        }
        self.reference_generation = generation;
        self.pending_reference_reset = None;
        self.references = if generation & 1 == 1 {
            self.reference_sender.clone()
        } else {
            None
        };
        if self.motion.is_none() {
            self.next_motion = None;
            self.next_motion_discovery = None;
            self.motion_devices.clear();
        }
    }

    #[cfg(any(windows, test))]
    fn sample_motion(&mut self, now: Instant, clock: impl Fn() -> Instant, control: &Control) {
        if (self.motion.is_none() && self.references.is_none())
            || control.stopping.load(Ordering::Acquire)
        {
            self.next_motion = None;
            return;
        }
        let discovery_due = self.next_motion_discovery.is_none_or(|next| now >= next);
        if !discovery_due && self.next_motion.is_some_and(|next| now < next) {
            return;
        }
        if discovery_due {
            self.motion_devices = self
                .backend
                .motion_devices()
                .into_iter()
                .filter(|device| {
                    matches!(
                        device.class,
                        TrackedDeviceClass::Hmd | TrackedDeviceClass::Controller
                    ) || (device.class == TrackedDeviceClass::GenericTracker && !device.openut)
                })
                .collect();
            self.motion_devices.sort_by_key(|device| device.device);
            self.motion_devices.dedup_by_key(|device| device.device);
            self.next_motion_discovery = Some(now + Duration::from_secs(1));
        }
        // Stamp immediately before the read, using the dongle capture's origin.
        let sampled_at = clock();
        let poses = self.backend.motion_poses(&self.motion_devices);
        let t = sampled_at
            .saturating_duration_since(self.origin)
            .as_micros()
            .min(u128::from(u64::MAX)) as u64;
        let worn = self.backend.hmd_worn();
        let dev = self
            .motion_devices
            .iter()
            .map(|device| {
                let mut row = motion_device_row(device, &poses);
                if device.class == TrackedDeviceClass::Hmd {
                    row.worn = worn;
                }
                row
            })
            .collect();
        let sample = crate::motion_record::Vr { t, dev };
        if self.flush_reference_reset()
            && let Some(references) = &self.references
        {
            // A full queue drops this copy, never delaying native reads or the
            // main thread. Motion recording uses its independent producer.
            let _ = references.try_send(ReferenceEnvelope {
                generation: self.reference_generation,
                update: ReferenceUpdate::Snapshot(sample.clone()),
            });
        }
        if let Some(producer) = &mut self.motion {
            producer.send(crate::motion_record::Row::Vr(sample));
        }
        // Preserve the cadence across ordinary scheduler jitter, but never burst
        // through missed deadlines after a slow native call.
        self.next_motion = Some(
            self.next_motion
                .and_then(|next| next.checked_add(RECORD_INTERVAL))
                .filter(|next| *next > sampled_at)
                .unwrap_or(sampled_at + RECORD_INTERVAL),
        );
    }

    #[cfg(any(windows, test))]
    fn motion_event(
        &mut self,
        now: Instant,
        event: crate::motion_record::SteamVrEvent,
        cause: Option<SpaceChangeCause>,
    ) {
        let at_us = now
            .saturating_duration_since(self.origin)
            .as_micros()
            .min(u128::from(u64::MAX)) as u64;
        if self.references.is_some() {
            let reason = match event {
                crate::motion_record::SteamVrEvent::Connected => ReferenceReset::Connected,
                crate::motion_record::SteamVrEvent::Disconnected => ReferenceReset::Disconnected,
                crate::motion_record::SteamVrEvent::SpaceChanged => ReferenceReset::SpaceChanged,
            };
            // Keep the earliest missing boundary. No new snapshot is sent
            // until it is accepted, so it also invalidates later reset spans.
            // Replacing it with a later time could make a captured pose between
            // the two resets incorrectly reuse pre-reset reference data.
            self.pending_reference_reset.get_or_insert((at_us, reason));
            self.flush_reference_reset();
        }
        if let Some(producer) = &mut self.motion {
            producer.send(crate::motion_record::Row::SteamVr(
                crate::motion_record::SteamVr {
                    t: at_us,
                    event,
                    cause: cause.map(Into::into),
                },
            ));
        }
    }

    #[cfg(any(windows, test))]
    fn flush_reference_reset(&mut self) -> bool {
        let Some((at_us, reason)) = self.pending_reference_reset else {
            return true;
        };
        let Some(references) = &self.references else {
            self.pending_reference_reset = None;
            return true;
        };
        if references
            .try_send(ReferenceEnvelope {
                generation: self.reference_generation,
                update: ReferenceUpdate::Reset { at_us, reason },
            })
            .is_err()
        {
            return false;
        }
        self.pending_reference_reset = None;
        true
    }

    fn update_calibration_visibility(
        &mut self,
        clock: impl Fn() -> Instant,
        control: &Control,
        outbox: &Outbox,
    ) -> bool {
        let visible = self.backend.calibration_visible();
        Self::publish_calibration_visibility(
            visible,
            clock().saturating_duration_since(self.origin),
            control,
            outbox,
        );
        visible
    }

    fn publish_calibration_visibility(
        visible: bool,
        at: Duration,
        control: &Control,
        outbox: &Outbox,
    ) {
        control
            .state
            .lock()
            .expect("SteamVR state lock")
            .calibration_visible = visible;
        if control.set_calibration_visible(visible, at) {
            let _ = outbox.events.try_send(ClientEvent::CalibrationVisibility {
                visible,
                at,
                connection_epoch: control.state().connection_epoch,
            });
        }
    }

    fn wait(&self, now: Instant, trial: Option<u64>) -> Duration {
        let deadline = if !self.connected {
            self.next_connect
        } else if trial.is_some() || self.next_sample.is_some() {
            self.next_event
                .min(self.sample_deadline(trial).unwrap_or(now))
        } else {
            self.next_event
        };
        let deadline = if self.connected {
            let deadline = self
                .next_distance
                .map_or(deadline, |distance| deadline.min(distance));
            self.space_settle_at
                .map_or(deadline, |settle| deadline.min(settle))
        } else {
            deadline
        };
        #[cfg(any(windows, test))]
        let deadline = if self.connected && (self.motion.is_some() || self.references.is_some()) {
            deadline
                .min(self.next_motion.unwrap_or(now))
                .min(self.next_motion_discovery.unwrap_or(now))
        } else {
            deadline
        };
        deadline.saturating_duration_since(now)
    }

    fn update_connection_age(&self, now: Instant, control: &Control) {
        let since_connection = self
            .connected_since
            .map(|started| now.saturating_duration_since(started));
        control
            .state
            .lock()
            .expect("SteamVR state lock")
            .since_connection = since_connection;
    }

    fn observe_fingerprint(
        &self,
        fingerprint: Option<SpaceFingerprint>,
        cause: SpaceChangeCause,
        now: Instant,
        control: &Control,
    ) {
        let mut state = control.state.lock().expect("SteamVR state lock");
        let since_connection = now.saturating_duration_since(self.connected_since.unwrap_or(now));
        state.since_connection = Some(since_connection);
        control.observe_space(SpaceObservation {
            fingerprint,
            cause,
            since_connection,
            settled: state.space_settled,
            connection_epoch: state.connection_epoch,
        });
    }

    fn publish_fingerprint(
        &self,
        fingerprint: Option<SpaceFingerprint>,
        cause: SpaceChangeCause,
        now: Instant,
        control: &Control,
        outbox: &Outbox,
    ) {
        {
            let mut state = control.state.lock().expect("SteamVR state lock");
            // Several OpenVR events can describe the same new fingerprint in
            // one poll. Retain the event that first supplied the changed value.
            if state.fingerprint != fingerprint
                || fingerprint.is_none()
                || cause == SpaceChangeCause::ConnectionSettled
            {
                state.fingerprint_cause = cause;
            }
            state.fingerprint = fingerprint;
            if cause == SpaceChangeCause::ConnectionSettled {
                state.space_settled = true;
            }
            let since_connection =
                now.saturating_duration_since(self.connected_since.unwrap_or(now));
            state.since_connection = Some(since_connection);
            control.observe_space(SpaceObservation {
                fingerprint,
                cause,
                since_connection,
                settled: state.space_settled,
                connection_epoch: state.connection_epoch,
            });
        }
        let _ = outbox
            .events
            .try_send(ClientEvent::Fingerprint(fingerprint));
    }

    fn overlay(&mut self, request: OverlayRequest, control: &Control) {
        let state = control.state();
        let result = if !state.connected {
            Err("SteamVR に接続していません。".to_owned())
        } else if request.connection_epoch != state.connection_epoch {
            Err("SteamVR の接続が変わりました。".to_owned())
        } else {
            let dashboard_image = matches!(request.command, OverlayCommand::SetTextureImage { .. });
            let dashboard_trial = dashboard_image.then_some(request.dashboard_trial).flatten();
            let started = Instant::now();
            let result = self.backend.overlay(request.command);
            let elapsed = started.elapsed();
            let image_upload = self.backend.take_image_upload().unwrap_or(ImageUpload {
                path: ImagePath::Texture,
                elapsed,
            });
            if let Some(trial) = dashboard_trial {
                control
                    .dashboard_uploads
                    .lock()
                    .expect("SteamVR dashboard upload lock")
                    .record(trial, image_upload, result.is_err());
            }
            if dashboard_image {
                result.map(|_| {
                    Some(CreatedOverlay::ImageUploaded {
                        elapsed: image_upload.elapsed,
                        path: image_upload.path,
                    })
                })
            } else {
                result
            }
        };
        let _ = request.reply.try_send(result);
    }

    fn disconnect(&mut self, now: Instant, control: &Control) {
        if std::mem::take(&mut self.connected) {
            #[cfg(any(windows, test))]
            {
                self.motion_event(now, crate::motion_record::SteamVrEvent::Disconnected, None);
                self.next_motion = None;
                self.next_motion_discovery = None;
                self.motion_devices.clear();
            }
            self.next_sample = None;
            self.connected_since = None;
            self.space_settle_at = None;
            self.next_distance = None;
            control
                .hmd_distances
                .lock()
                .expect("SteamVR distance lock")
                .take();
            control.set_calibration_visible(false, now.saturating_duration_since(self.origin));
            control
                .controller_devices
                .lock()
                .expect("SteamVR controller device lock")
                .clear();
            {
                let mut state = control.state.lock().expect("SteamVR state lock");
                state.connected = false;
                state.space_settled = false;
                state.since_connection = None;
                state.hmd_worn = None;
                state.calibration_visible = false;
                state.fingerprint = None;
                state.fingerprint_cause = SpaceChangeCause::Connection;
            }
            self.backend.disconnect();
        }
    }
}

#[cfg(any(windows, test))]
fn motion_device_row(
    device: &MotionDevice,
    poses: &[TrackedPose],
) -> crate::motion_record::VrDevice {
    use crate::motion_record::{DeviceClass, Hand, VrDevice};
    let class = match device.class {
        TrackedDeviceClass::Hmd => DeviceClass::Hmd,
        TrackedDeviceClass::Controller => DeviceClass::Controller,
        // The discovery filter admits only these three device classes.
        _ => DeviceClass::Tracker,
    };
    let hand = (class == DeviceClass::Controller)
        .then_some(device.hand)
        .flatten()
        .map(|hand| match hand {
            ControllerHand::Left => Hand::Left,
            ControllerHand::Right => Hand::Right,
        });
    let Some(input) = poses.iter().find(|input| input.device == device.device) else {
        return VrDevice::new(device.device, class, hand, false, false, 0);
    };
    let row = VrDevice::new(
        device.device,
        class,
        hand,
        input.connected,
        input.valid,
        i32::try_from(input.tracking_result).unwrap_or(0),
    );
    if input
        .matrix
        .iter()
        .flatten()
        .any(|value| !value.is_finite())
    {
        return row;
    }
    input.pose.map_or(row, |pose| {
        row.with_pose(
            [input.matrix[0][3], input.matrix[1][3], input.matrix[2][3]],
            [
                pose.rotation.w,
                pose.rotation.x,
                pose.rotation.y,
                pose.rotation.z,
            ]
            .map(|v| v as f32),
        )
    })
}

impl<B: Backend> Drop for Worker<B> {
    fn drop(&mut self) {
        if self.connected {
            self.backend.disconnect();
        }
    }
}

#[cfg(test)]
mod motion_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::fake_pose_diagnostics;
