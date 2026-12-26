//! Windows OpenVR C API adapter. The SteamVR worker owns the session and its overlays.

#![allow(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CStr, CString};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use openut_space::{
    Mat3, Pose, Quat, Vec3,
    fingerprint::{SpaceChangeCause, SpaceFingerprint},
};
use openvr_sys as vr;

use crate::calib_flow::ControllerHand;
use crate::hub_process::HubProcess;

use super::client::{
    Backend, CreatedOverlay, ImageUpload, MotionDevice, MouseEvent, MouseEventKind, OverlayCommand,
    OverlayHandles, OverlayResult, SteamVrEvent, TRACKING_RUNNING_OK, TrackedDeviceClass,
    TrackedPose,
};

use super::image_path::{ImageKind, ImagePath, ImagePaths, ImageSink};

// These names identify the exact FnTable layouts shipped by openvr_sys 2.1.4.
const SYSTEM_VERSION: &CStr = c"FnTable:IVRSystem_026";
const CHAPERONE_VERSION: &CStr = c"FnTable:IVRChaperone_004";
const OVERLAY_VERSION: &CStr = c"FnTable:IVROverlay_028";
const POSE_COUNT: usize = vr::k_unMaxTrackedDeviceCount as usize;
const EVENT_BYTES: u32 = size_of::<vr::VREvent_t>() as u32;
const RGBA_BYTES_PER_PIXEL: u32 = 4;
const SERVER_CHECK_INTERVAL: Duration = Duration::from_secs(10);
const _: () = assert!(vr::ETrackingResult_TrackingResult_Running_OK as i64 == TRACKING_RUNNING_OK);

fn hmd_worn_from_activity(activity: vr::EDeviceActivityLevel) -> Option<bool> {
    match activity {
        vr::EDeviceActivityLevel_k_EDeviceActivityLevel_UserInteraction => Some(true),
        vr::EDeviceActivityLevel_k_EDeviceActivityLevel_Idle
        | vr::EDeviceActivityLevel_k_EDeviceActivityLevel_UserInteraction_Timeout
        | vr::EDeviceActivityLevel_k_EDeviceActivityLevel_Standby
        | vr::EDeviceActivityLevel_k_EDeviceActivityLevel_Idle_Timeout => Some(false),
        _ => None,
    }
}

pub(super) struct OpenVrBackend {
    session: Option<Session>,
    next_server_check: Instant,
}

impl OpenVrBackend {
    pub(super) fn running_only() -> Self {
        Self {
            session: None,
            next_server_check: Instant::now(),
        }
    }

    fn check_server(&mut self, now: Instant) -> Option<bool> {
        self.next_server_check = now.checked_add(SERVER_CHECK_INTERVAL).unwrap_or(now);
        HubProcess.check(&["vrserver.exe".to_owned()])
    }
}

impl Backend for OpenVrBackend {
    fn connect(&mut self) -> Result<(), String> {
        if self.session.is_none() {
            // Overlay initialization can launch SteamVR. Both run and the watcher
            // must confirm that the user has started it, including after a Quit.
            self.session = Some(super::connect_running(
                self.check_server(Instant::now()),
                Session::connect,
            )?);
        }
        Ok(())
    }

    fn disconnect(&mut self) {
        self.session = None;
    }

    fn poll_event(&mut self) -> Option<SteamVrEvent> {
        let now = Instant::now();
        if now >= self.next_server_check && self.check_server(now) == Some(false) {
            // SteamVR can disappear without delivering a Quit event after an abnormal exit.
            return Some(SteamVrEvent::Quit);
        }
        self.session.as_ref()?.poll_event()
    }

    fn calibration_visible(&mut self) -> bool {
        self.session
            .as_ref()
            .is_some_and(Session::dashboard_visible)
    }

    fn hmd_worn(&mut self) -> Option<bool> {
        let session = self.session.as_ref()?;
        let read = session.system().GetTrackedDeviceActivityLevel?;
        // SAFETY: The table belongs to this live session and HMD is the SDK's fixed index.
        hmd_worn_from_activity(unsafe { read(vr::k_unTrackedDeviceIndex_Hmd) })
    }

    fn raw_poses(&mut self) -> Vec<TrackedPose> {
        self.session
            .as_ref()
            .map_or_else(Vec::new, Session::raw_poses)
    }

    fn motion_devices(&mut self) -> Vec<MotionDevice> {
        use crate::pose_compare::sample::{DeviceProperties, StringProperty};
        let Some(session) = &self.session else {
            return Vec::new();
        };
        let Some(class) = session.system().GetTrackedDeviceClass else {
            return Vec::new();
        };
        let mut properties = ReadOnlySystem(session.system());
        (0..POSE_COUNT as u32)
            .filter_map(|device| {
                // SAFETY: The index is within this live session's fixed SDK array.
                let class = tracked_class(unsafe { class(device) })?;
                let openut = class == TrackedDeviceClass::GenericTracker
                    && properties
                        .string_property(device, StringProperty::TrackingSystemName)
                        .as_deref()
                        == Some("openut");
                Some(MotionDevice {
                    device,
                    class,
                    hand: (class == TrackedDeviceClass::Controller)
                        .then(|| session.controller_hand(device))
                        .flatten(),
                    openut,
                })
            })
            .collect()
    }

    fn motion_poses(&mut self, devices: &[MotionDevice]) -> Vec<TrackedPose> {
        self.session.as_ref().map_or_else(Vec::new, |session| {
            session.read_poses(0.0, |device| {
                devices
                    .iter()
                    .find(|known| known.device == device)
                    .map(|known| known.class)
            })
        })
    }

    fn after_devices(&mut self) -> Vec<(u32, u32)> {
        use crate::pose_compare::sample::{Driver, discover_devices};
        let Some(session) = &self.session else {
            return Vec::new();
        };
        let mut properties = ReadOnlySystem(session.system());
        discover_devices(&mut properties, POSE_COUNT as u32)
            .into_iter()
            .filter(|device| device.driver == Driver::OpenUt)
            .filter_map(|device| device.name_number.map(|number| (device.index, number)))
            .collect()
    }

    fn display_horizon(&mut self) -> Option<f64> {
        let system = ReadOnlySystem(self.session.as_ref()?.system());
        let display = crate::pose_compare::sample::DisplayTiming {
            frequency_hz: system
                .float_property(vr::ETrackedDeviceProperty_Prop_DisplayFrequency_Float)?,
            seconds_to_photons: system
                .float_property(vr::ETrackedDeviceProperty_Prop_SecondsFromVsyncToPhotons_Float)?,
        };
        crate::pose_compare::sample::prediction_horizon(Some(display), system.vsync()?.0)
    }

    fn raw_display_poses(&mut self, horizon_s: f64) -> Vec<TrackedPose> {
        self.session.as_ref().map_or_else(Vec::new, |session| {
            session.predicted_poses(horizon_s as f32)
        })
    }

    fn controller_hand(&mut self, device: u32) -> Option<ControllerHand> {
        self.session.as_ref()?.controller_hand(device)
    }

    fn fingerprint(&mut self) -> Option<SpaceFingerprint> {
        self.session.as_ref()?.fingerprint()
    }

    fn take_image_upload(&mut self) -> Option<ImageUpload> {
        self.session.as_mut()?.last_image_upload.take()
    }

    fn overlay(&mut self, command: OverlayCommand) -> OverlayResult {
        self.session
            .as_mut()
            .ok_or_else(|| "SteamVR is disconnected".to_owned())?
            .command(command)
    }
}

// The SDK shim holds one client context per process. The guard releases it only after
// the session has finished using its tables.
static IN_USE: AtomicBool = AtomicBool::new(false);

struct Runtime;

impl Runtime {
    fn start(application_type: vr::EVRApplicationType) -> Result<Self, String> {
        if IN_USE
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return Err("OpenVR already has a client in this process".to_owned());
        }

        let mut error = vr::EVRInitError_VRInitError_None;
        // SAFETY: This thread exclusively owns the SDK context and error is a writable enum.
        unsafe { vr::VR_InitInternal(&mut error, application_type) };
        if error != vr::EVRInitError_VRInitError_None {
            IN_USE.store(false, Ordering::Release);
            return Err(format!("OpenVR overlay initialization failed ({error})"));
        }
        Ok(Self)
    }

    // The caller supplies the generated type corresponding to this exact SDK table name.
    unsafe fn table<T>(&self, version: &CStr) -> Result<NonNull<T>, String> {
        let mut error = vr::EVRInitError_VRInitError_None;
        // SAFETY: The initialized context is live, the name is NUL-terminated, and error is writable.
        let address = unsafe { vr::VR_GetGenericInterface(version.as_ptr(), &mut error) };
        if error == vr::EVRInitError_VRInitError_None
            && let Some(table) = NonNull::new(address as *mut T)
        {
            return Ok(table);
        }
        Err(format!("OpenVR table {version:?} is unavailable ({error})"))
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: This guard uniquely owns a successfully initialized SDK context.
        unsafe { vr::VR_ShutdownInternal() };
        IN_USE.store(false, Ordering::Release);
    }
}

/// A read-only background client, independent of the overlay worker's session.
/// The command owns it on one thread until all samples have been read.
pub(super) struct ComparisonBackend {
    system: NonNull<vr::VR_IVRSystem_FnTable>,
    devices: Vec<u32>,
    _runtime: Runtime,
}

impl ComparisonBackend {
    pub(super) fn connect() -> Result<Self, String> {
        // Unlike Overlay initialization, Background is specified not to start SteamVR.
        let runtime = Runtime::start(vr::EVRApplicationType_VRApplication_Background)
            .map_err(|_| crate::pose_compare::STEAMVR_UNAVAILABLE.to_owned())?;
        // SAFETY: SYSTEM_VERSION names the exact generated FnTable type, and runtime
        // keeps the initialized SDK context alive until after this pointer is retired.
        let system = unsafe { runtime.table::<vr::VR_IVRSystem_FnTable>(SYSTEM_VERSION) }
            .map_err(|_| crate::pose_compare::STEAMVR_UNAVAILABLE.to_owned())?;
        Ok(Self {
            system,
            devices: Vec::new(),
            _runtime: runtime,
        })
    }

    fn system(&self) -> &vr::VR_IVRSystem_FnTable {
        // SAFETY: This matching FnTable belongs to the live, thread-owned Runtime.
        unsafe { self.system.as_ref() }
    }

    fn float_property(&self, property: vr::ETrackedDeviceProperty) -> Option<f64> {
        ReadOnlySystem(self.system()).float_property(property)
    }
}

/// Bounded, read-only getters shared by the two thread-owned client contexts.
struct ReadOnlySystem<'a>(&'a vr::VR_IVRSystem_FnTable);

impl ReadOnlySystem<'_> {
    fn system(&self) -> &vr::VR_IVRSystem_FnTable {
        self.0
    }
    fn float_property(&self, property: vr::ETrackedDeviceProperty) -> Option<f64> {
        let read = self.system().GetFloatTrackedDeviceProperty?;
        let mut error = vr::ETrackedPropertyError_TrackedProp_Success;
        // SAFETY: The HMD index and property match this getter; error is writable.
        let value = unsafe { read(vr::k_unTrackedDeviceIndex_Hmd, property, &mut error) };
        (error == vr::ETrackedPropertyError_TrackedProp_Success && value.is_finite())
            .then_some(f64::from(value))
    }
    fn vsync(&self) -> Option<(f64, u64)> {
        let read = self.system().GetTimeSinceLastVsync?;
        let mut seconds = 0.0;
        let mut frame = 0;
        // SAFETY: Both outputs are writable, nonoverlapping SDK scalar values.
        let reported = unsafe { read(&mut seconds, &mut frame) };
        (reported && seconds.is_finite() && seconds >= 0.0).then_some((f64::from(seconds), frame))
    }
}

impl crate::pose_compare::sample::DeviceProperties for ReadOnlySystem<'_> {
    fn is_tracker(&mut self, device: u32) -> bool {
        if device >= POSE_COUNT as u32 {
            return false;
        }
        let Some(class) = self.system().GetTrackedDeviceClass else {
            return false;
        };
        // SAFETY: The index is within the SDK's fixed tracked-device array.
        unsafe { class(device) == vr::ETrackedDeviceClass_TrackedDeviceClass_GenericTracker }
    }

    fn string_property(
        &mut self,
        device: u32,
        property: crate::pose_compare::sample::StringProperty,
    ) -> Option<String> {
        use crate::pose_compare::sample::StringProperty;
        const _: () = assert!(
            StringProperty::TrackingSystemName as vr::ETrackedDeviceProperty
                == vr::ETrackedDeviceProperty_Prop_TrackingSystemName_String
        );
        const _: () = assert!(
            StringProperty::SerialNumber as vr::ETrackedDeviceProperty
                == vr::ETrackedDeviceProperty_Prop_SerialNumber_String
        );
        if device >= POSE_COUNT as u32 {
            return None;
        }
        let read = self.system().GetStringTrackedDeviceProperty?;
        let mut error = vr::ETrackedPropertyError_TrackedProp_Success;
        // Only the tracking-system name and OpenUT's synthetic name are needed.
        // A longer or malformed value is rejected without retaining or reporting it.
        let mut buffer = [0 as std::ffi::c_char; 256];
        // SAFETY: The index is in range, the enum maps only to the two string
        // properties above, and buffer/error remain writable throughout this call.
        let length = unsafe {
            read(
                device,
                property as vr::ETrackedDeviceProperty,
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                &mut error,
            )
        } as usize;
        if error != vr::ETrackedPropertyError_TrackedProp_Success
            || length == 0
            || length > buffer.len()
            || buffer[length - 1] != 0
        {
            return None;
        }
        String::from_utf8(
            buffer[..length - 1]
                .iter()
                .map(|byte| *byte as u8)
                .collect(),
        )
        .ok()
    }
}

impl crate::pose_compare::sample::DeviceProperties for ComparisonBackend {
    fn is_tracker(&mut self, device: u32) -> bool {
        crate::pose_compare::sample::DeviceProperties::is_tracker(
            &mut ReadOnlySystem(self.system()),
            device,
        )
    }
    fn string_property(
        &mut self,
        device: u32,
        property: crate::pose_compare::sample::StringProperty,
    ) -> Option<String> {
        crate::pose_compare::sample::DeviceProperties::string_property(
            &mut ReadOnlySystem(self.system()),
            device,
            property,
        )
    }
}

impl crate::pose_compare::sample::Backend for ComparisonBackend {
    fn display_timing(&mut self) -> Option<crate::pose_compare::sample::DisplayTiming> {
        let frequency_hz =
            self.float_property(vr::ETrackedDeviceProperty_Prop_DisplayFrequency_Float)?;
        let seconds_to_photons =
            self.float_property(vr::ETrackedDeviceProperty_Prop_SecondsFromVsyncToPhotons_Float)?;
        (frequency_hz > 0.0).then_some(crate::pose_compare::sample::DisplayTiming {
            frequency_hz,
            seconds_to_photons,
        })
    }

    fn tracker_devices(&mut self) -> Vec<crate::pose_compare::sample::Device> {
        let devices = crate::pose_compare::sample::discover_devices(self, POSE_COUNT as u32);
        self.devices = devices.iter().map(|device| device.index).collect();
        devices
    }

    fn vsync(&mut self) -> Option<(f64, u64)> {
        ReadOnlySystem(self.system()).vsync()
    }

    fn poses(&mut self, prediction_s: f32) -> Vec<crate::pose_compare::sample::DevicePose> {
        if !prediction_s.is_finite() || !(0.0..=0.2).contains(&prediction_s) {
            return Vec::new();
        }
        let Some(read) = self.system().GetDeviceToAbsoluteTrackingPose else {
            return Vec::new();
        };
        let mut samples = [vr::TrackedDevicePose_t::default(); POSE_COUNT];
        // SAFETY: The array holds POSE_COUNT writable SDK poses. Standing is the
        // same universe for both zero-prediction and display-time reads; no state,
        // events, settings, overlay, or hardware write API is called here.
        unsafe {
            read(
                vr::ETrackingUniverseOrigin_TrackingUniverseStanding,
                prediction_s,
                samples.as_mut_ptr(),
                POSE_COUNT as u32,
            )
        };
        self.devices
            .iter()
            .map(|&device| comparison_pose(device, samples[device as usize]))
            .collect()
    }
}

fn comparison_pose(
    device: u32,
    sample: vr::TrackedDevicePose_t,
) -> crate::pose_compare::sample::DevicePose {
    let pose = matrix_pose(sample.mDeviceToAbsoluteTracking.m);
    let [vx, vy, vz] = sample.vVelocity.v;
    let [wx, wy, wz] = sample.vAngularVelocity.v;
    let finite_velocity = [vx, vy, vz].into_iter().all(f32::is_finite);
    let finite_angular_velocity = [wx, wy, wz].into_iter().all(f32::is_finite);
    crate::pose_compare::sample::DevicePose {
        device,
        connected: sample.bDeviceIsConnected,
        valid: sample.bPoseIsValid
            && sample.bDeviceIsConnected
            && pose.is_some()
            && finite_velocity
            && finite_angular_velocity,
        result: i64::from(sample.eTrackingResult),
        position: pose.map_or(Vec3::ZERO, |pose| pose.position),
        rotation: pose.map_or(Quat::IDENTITY, |pose| pose.rotation),
        velocity: if finite_velocity {
            Vec3::new(f64::from(vx), f64::from(vy), f64::from(vz))
        } else {
            Vec3::ZERO
        },
        angular_velocity: if finite_angular_velocity {
            Vec3::new(f64::from(wx), f64::from(wy), f64::from(wz))
        } else {
            Vec3::ZERO
        },
    }
}

struct Session {
    system: NonNull<vr::VR_IVRSystem_FnTable>,
    chaperone: Option<NonNull<vr::VR_IVRChaperone_FnTable>>,
    overlay: NonNull<vr::VR_IVROverlay_FnTable>,
    /// Each dashboard owns its thumbnail in SteamVR.
    dashboards: BTreeMap<u64, u64>,
    notices: BTreeSet<u64>,
    texture_images: Option<texture::Images>,
    image_paths: ImagePaths,
    last_image_upload: Option<ImageUpload>,
    _runtime: Runtime,
}

impl Session {
    fn connect() -> Result<Self, String> {
        let runtime = Runtime::start(vr::EVRApplicationType_VRApplication_Overlay)?;
        // SAFETY: Each requested version names the corresponding type in the pinned SDK.
        let (system, chaperone, overlay) = unsafe {
            (
                runtime.table(SYSTEM_VERSION)?,
                runtime.table(CHAPERONE_VERSION).ok(),
                runtime.table(OVERLAY_VERSION)?,
            )
        };
        Ok(Self {
            system,
            chaperone,
            overlay,
            dashboards: BTreeMap::new(),
            notices: BTreeSet::new(),
            texture_images: None,
            image_paths: ImagePaths::default(),
            last_image_upload: None,
            _runtime: runtime,
        })
    }

    fn system(&self) -> &vr::VR_IVRSystem_FnTable {
        // SAFETY: The matching table remains readable until the session's SDK guard shuts down.
        unsafe { self.system.as_ref() }
    }

    fn overlay(&self) -> &vr::VR_IVROverlay_FnTable {
        // SAFETY: The matching table remains readable until the session's SDK guard shuts down.
        unsafe { self.overlay.as_ref() }
    }

    fn poll_event(&self) -> Option<SteamVrEvent> {
        let mut event = vr::VREvent_t::default();
        if let Some(poll) = self.system().PollNextEvent {
            // SAFETY: The session owns a live table, and event is writable for EVENT_BYTES bytes.
            if unsafe { poll(&mut event, EVENT_BYTES) } {
                return Some(Self::system_event(event.eventType));
            }
        }
        let poll = self.overlay().PollNextOverlayEvent?;
        for &handle in &self.notices {
            // SAFETY: This notice belongs to this live session, and event is writable.
            if unsafe { poll(handle, &mut event, EVENT_BYTES) } {
                return Some(notice_event(handle, event.eventType));
            }
        }
        for &handle in self.dashboards.keys() {
            // SAFETY: This dashboard belongs to this live session, and event is writable.
            if unsafe { poll(handle, &mut event, EVENT_BYTES) } {
                match event.eventType as vr::EVREventType {
                    vr::EVREventType_VREvent_OverlayShown => {
                        return Some(SteamVrEvent::CalibrationVisibility(true));
                    }
                    vr::EVREventType_VREvent_OverlayHidden => {
                        return Some(SteamVrEvent::CalibrationVisibility(false));
                    }
                    _ => {}
                }
                return Some(mouse_event(handle, &event));
            }
        }
        None
    }

    fn system_event(event_type: u32) -> SteamVrEvent {
        match event_type as vr::EVREventType {
            vr::EVREventType_VREvent_Quit => SteamVrEvent::Quit,
            vr::EVREventType_VREvent_ChaperoneUniverseHasChanged => {
                SteamVrEvent::SpaceChangedBy(SpaceChangeCause::ChaperoneUniverseHasChanged)
            }
            vr::EVREventType_VREvent_ChaperoneRoomSetupCommitted => {
                SteamVrEvent::SpaceChangedBy(SpaceChangeCause::ChaperoneRoomSetupCommitted)
            }
            vr::EVREventType_VREvent_StandingZeroPoseReset => {
                SteamVrEvent::SpaceChangedBy(SpaceChangeCause::StandingZeroPoseReset)
            }
            _ => SteamVrEvent::Other,
        }
    }

    fn dashboard_visible(&self) -> bool {
        let Some(is_visible) = self.overlay().IsOverlayVisible else {
            return false;
        };
        self.dashboards.keys().copied().any(|handle| {
            // SAFETY: Each dashboard handle belongs to this live session.
            unsafe { is_visible(handle) }
        })
    }

    fn controller_hand(&self, device: u32) -> Option<ControllerHand> {
        let role = self.system().GetControllerRoleForTrackedDeviceIndex?;
        // SAFETY: The worker supplies a controller index from this session's pose array.
        match unsafe { role(device) } {
            vr::ETrackedControllerRole_TrackedControllerRole_LeftHand => Some(ControllerHand::Left),
            vr::ETrackedControllerRole_TrackedControllerRole_RightHand => {
                Some(ControllerHand::Right)
            }
            _ => None,
        }
    }

    fn raw_poses(&self) -> Vec<TrackedPose> {
        self.predicted_poses(0.0)
    }

    fn predicted_poses(&self, horizon_s: f32) -> Vec<TrackedPose> {
        let Some(class) = self.system().GetTrackedDeviceClass else {
            return Vec::new();
        };
        self.read_poses(horizon_s, |device| {
            // SAFETY: read_poses supplies only indices within the SDK pose array.
            tracked_class(unsafe { class(device) })
        })
    }

    fn read_poses(
        &self,
        horizon_s: f32,
        mut class: impl FnMut(u32) -> Option<TrackedDeviceClass>,
    ) -> Vec<TrackedPose> {
        if !horizon_s.is_finite() || !(0.0..=0.2).contains(&horizon_s) {
            return Vec::new();
        }
        let Some(read) = self.system().GetDeviceToAbsoluteTrackingPose else {
            return Vec::new();
        };
        let mut samples = [vr::TrackedDevicePose_t::default(); POSE_COUNT];
        // SAFETY: samples contains POSE_COUNT writable entries of the SDK pose type.
        unsafe {
            read(
                vr::ETrackingUniverseOrigin_TrackingUniverseRawAndUncalibrated,
                horizon_s,
                samples.as_mut_ptr(),
                POSE_COUNT as u32,
            )
        };
        samples
            .into_iter()
            .enumerate()
            .map(|(index, sample)| {
                let device = index as u32;
                let class = class(device);
                let matrix = sample.mDeviceToAbsoluteTracking.m;
                TrackedPose {
                    device,
                    class,
                    connected: sample.bDeviceIsConnected,
                    valid: sample.bPoseIsValid,
                    tracking_result: i64::from(sample.eTrackingResult),
                    matrix,
                    velocity_mps: {
                        let [x, y, z] = sample.vVelocity.v.map(f64::from);
                        Vec3::new(x, y, z)
                    },
                    angular_velocity_rps: {
                        let [x, y, z] = sample.vAngularVelocity.v.map(f64::from);
                        Vec3::new(x, y, z)
                    },
                    pose: if sample.bDeviceIsConnected {
                        matrix_pose(matrix)
                    } else {
                        None
                    },
                }
            })
            .collect()
    }

    fn fingerprint(&self) -> Option<SpaceFingerprint> {
        let id = self.system().GetUint64TrackedDeviceProperty?;
        let standing_origin = self.system().GetRawZeroPoseToStandingAbsoluteTrackingPose?;
        let mut error = vr::ETrackedPropertyError_TrackedProp_Success;
        // SAFETY: The table is live and the SDK HMD index and property match this getter.
        let universe = unsafe {
            id(
                vr::k_unTrackedDeviceIndex_Hmd,
                vr::ETrackedDeviceProperty_Prop_CurrentUniverseId_Uint64,
                &mut error,
            )
        };
        if error != vr::ETrackedPropertyError_TrackedProp_Success {
            return None;
        }
        // SAFETY: This argument-free getter belongs to the live system table.
        let origin = standing_pose_in_raw_space(unsafe { standing_origin() }.m)?;
        SpaceFingerprint::new(universe, origin, self.play_area())
    }

    fn play_area(&self) -> Option<[f64; 2]> {
        // SAFETY: When available, the matching table is readable for the session lifetime.
        let chaperone = unsafe { self.chaperone?.as_ref() };
        let size = chaperone.GetPlayAreaSize?;
        let (mut width, mut depth) = (0.0, 0.0);
        // SAFETY: Both SDK scalar output pointers are writable and distinct.
        let reported = unsafe { size(&mut width, &mut depth) };
        reported.then_some([f64::from(width), f64::from(depth)])
    }

    fn command(&mut self, command: OverlayCommand) -> OverlayResult {
        self.last_image_upload = None;
        match command {
            OverlayCommand::CreateDashboard { key, name } => {
                return self
                    .create_dashboard(key, name)
                    .map(CreatedOverlay::Dashboard)
                    .map(Some);
            }
            OverlayCommand::CreateNotice {
                key,
                name,
                width_m,
                transform,
                sort_order,
                visible_in_dashboard,
            } => {
                let handle = self.create_notice(key, name, width_m, transform)?;
                let layer_error = [
                    self.set_sort_order(handle, sort_order),
                    self.set_visible_in_dashboard(handle, visible_in_dashboard),
                ]
                .into_iter()
                .filter_map(Result::err)
                .reduce(|first, second| format!("{first}, {second}"));
                return Ok(Some(CreatedOverlay::Notice {
                    handle,
                    layer_error,
                }));
            }
            OverlayCommand::SetImage {
                handle,
                width,
                height,
                mut rgba,
            } => {
                self.set_image(handle, width, height, &mut rgba)?;
            }
            OverlayCommand::SetTextureImage {
                handle,
                width,
                height,
                mut rgba,
            } => self.set_texture_image(handle, width, height, &mut rgba)?,
            OverlayCommand::SetWidth { handle, meters } => {
                self.set_width(handle, meters)?;
            }
            OverlayCommand::SetMouseScale {
                handle,
                width,
                height,
            } => {
                self.set_mouse_scale(handle, width, height)?;
            }
            OverlayCommand::Show { handle } => self.show_notice(handle)?,
            OverlayCommand::Hide { handle } => self.hide_notice(handle)?,
            OverlayCommand::Destroy { handle } => self.destroy_overlay(handle)?,
        }
        Ok(None)
    }

    fn create_notice(
        &mut self,
        key: String,
        name: String,
        width_m: f32,
        transform: [[f32; 4]; 3],
    ) -> Result<u64, String> {
        if !positive_finite(width_m) || !transform.into_iter().flatten().all(f32::is_finite) {
            return Err("Invalid OpenVR notice overlay geometry".to_owned());
        }
        let mut key = overlay_string(key)?;
        let mut name = overlay_string(name)?;
        let create = interface_method(self.overlay().CreateOverlay)?;
        let set_width = interface_method(self.overlay().SetOverlayWidthInMeters)?;
        let set_transform =
            interface_method(self.overlay().SetOverlayTransformTrackedDeviceRelative)?;
        let destroy = interface_method(self.overlay().DestroyOverlay)?;
        let mut handle = 0;
        // SAFETY: Both strings have a terminal NUL and the handle output is writable.
        let result = unsafe {
            create(
                key.as_mut_ptr().cast(),
                name.as_mut_ptr().cast(),
                &mut handle,
            )
        };
        overlay_result("create notice overlay", result)?;

        self.notices.insert(handle);
        let mut matrix = vr::HmdMatrix34_t { m: transform };
        // SAFETY: The session owns this newly created handle and width_m is positive and finite.
        let configured = overlay_result("set notice overlay width", unsafe {
            set_width(handle, width_m)
        })
        .and_then(|()| {
            // SAFETY: The handle belongs to the live session. The SDK HMD index and the
            // writable matrix remain valid throughout this synchronous setter.
            let result =
                unsafe { set_transform(handle, vr::k_unTrackedDeviceIndex_Hmd, &mut matrix) };
            overlay_result("position notice overlay relative to HMD", result)
        });
        if let Err(error) = configured {
            // SAFETY: The session still owns the newly created handle. Retain it for teardown
            // if SteamVR cannot destroy it here.
            if unsafe { destroy(handle) } == vr::EVROverlayError_VROverlayError_None {
                self.notices.remove(&handle);
            }
            return Err(error);
        }
        Ok(handle)
    }

    fn set_sort_order(&self, handle: u64, order: u32) -> Result<(), String> {
        let set = interface_method(self.overlay().SetOverlaySortOrder)?;
        // SAFETY: The session owns the handle, and the setter takes plain values.
        overlay_result("set notice overlay sort order", unsafe {
            set(handle, order)
        })
    }

    fn set_visible_in_dashboard(&self, handle: u64, visible: bool) -> Result<(), String> {
        let set = interface_method(self.overlay().SetOverlayFlag)?;
        // SAFETY: The session owns the handle, and the flag is one of the SDK's constants.
        overlay_result("show notice overlay in the dashboard", unsafe {
            set(handle, vr::VROverlayFlags_VisibleInDashboard, visible)
        })
    }

    fn create_dashboard(&mut self, key: String, name: String) -> Result<OverlayHandles, String> {
        let mut key = overlay_string(key)?;
        let mut name = overlay_string(name)?;
        let create = interface_method(self.overlay().CreateDashboardOverlay)?;
        let set_input = interface_method(self.overlay().SetOverlayInputMethod)?;
        let destroy = interface_method(self.overlay().DestroyOverlay)?;
        let (mut dashboard, mut thumbnail) = (0, 0);
        // SAFETY: Both strings have a terminal NUL and both handle outputs are writable.
        let result = unsafe {
            create(
                key.as_mut_ptr().cast(),
                name.as_mut_ptr().cast(),
                &mut dashboard,
                &mut thumbnail,
            )
        };
        overlay_result("create dashboard", result)?;
        // SAFETY: dashboard belongs to this live session following a successful creation.
        let result = unsafe { set_input(dashboard, vr::VROverlayInputMethod_Mouse) };
        if let Err(error) = overlay_result("enable dashboard mouse input", result) {
            // SAFETY: Removing the newly created dashboard also drops its thumbnail.
            unsafe { destroy(dashboard) };
            return Err(error);
        }
        self.dashboards.insert(dashboard, thumbnail);
        Ok(OverlayHandles {
            dashboard,
            thumbnail,
        })
    }

    fn set_image(
        &mut self,
        handle: u64,
        width: u32,
        height: u32,
        rgba: &mut [u8],
    ) -> Result<(), String> {
        self.require_overlay(handle)?;
        validate_rgba(width, height, rgba)?;
        self.last_image_upload = Some(ImageUpload {
            path: ImagePath::Raw,
            elapsed: Duration::ZERO,
        });
        let set = interface_method(self.overlay().SetOverlayRaw)?;
        // SAFETY: The exclusively borrowed buffer contains exactly width × height × 4
        // writable bytes and stays live throughout the synchronous upload.
        let started = Instant::now();
        let result = unsafe {
            set(
                handle,
                rgba.as_mut_ptr().cast(),
                width,
                height,
                RGBA_BYTES_PER_PIXEL,
            )
        };
        self.last_image_upload = Some(ImageUpload {
            path: ImagePath::Raw,
            elapsed: started.elapsed(),
        });
        overlay_result("upload RGBA image", result)
    }

    fn set_texture_image(
        &mut self,
        handle: u64,
        width: u32,
        height: u32,
        rgba: &mut [u8],
    ) -> Result<(), String> {
        self.require_overlay(handle)?;
        validate_rgba(width, height, rgba)?;
        let kind = if self.dashboards.contains_key(&handle) {
            ImageKind::Dashboard
        } else if self
            .dashboards
            .values()
            .any(|thumbnail| *thumbnail == handle)
        {
            ImageKind::Thumbnail
        } else {
            ImageKind::Notice
        };
        // The sink borrows this session, so move its tiny policy state out for one call.
        // OpenVR runs synchronously on this one worker; the policy cannot be re-entered.
        let mut paths = std::mem::take(&mut self.image_paths);
        let result = paths.send(
            kind,
            &mut NativeImage {
                session: self,
                handle,
                width,
                height,
                rgba,
            },
        );
        self.image_paths = paths;
        result.map(|_| ())
    }

    fn upload_texture(
        &mut self,
        handle: u64,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<(), String> {
        let set = self
            .overlay()
            .SetOverlayTexture
            .ok_or_else(|| graphics_error("SetOverlayTexture method", -2_147_467_262))?;
        if self.texture_images.is_none() {
            let read = self
                .system()
                .GetOutputDevice
                .ok_or_else(|| graphics_error("GetOutputDevice method", -2_147_467_262))?;
            let mut luid = 0_u64;
            // SAFETY: The live system table writes a u64 LUID. DirectX has no Vulkan instance.
            unsafe {
                read(
                    &mut luid,
                    vr::ETextureType_TextureType_DirectX,
                    std::ptr::null_mut(),
                )
            };
            self.texture_images = Some(texture::Images::new(luid)?);
        }
        let images = self
            .texture_images
            .as_mut()
            .ok_or_else(|| graphics_error("device", -2_147_467_261))?;
        let (pointer, started) = images.upload(handle, width, height, rgba)?;
        let mut texture = vr::Texture_t {
            handle: pointer,
            eType: vr::ETextureType_TextureType_DirectX,
            eColorSpace: vr::EColorSpace_ColorSpace_Auto,
        };
        // SAFETY: This worker retains the D3D11 texture through overlay destruction.
        // OpenVR copies changed pixels on every submission.
        let result = unsafe { set(handle, &mut texture) };
        images.flush();
        self.last_image_upload = Some(ImageUpload {
            path: ImagePath::Texture,
            elapsed: started.elapsed(),
        });
        // The removed-device query is deliberately outside UpdateSubresource→Flush timing.
        let device = images.device_status();
        if result != vr::EVROverlayError_VROverlayError_None {
            return Err(graphics_error("SetOverlayTexture", i64::from(result)));
        }
        device
    }

    fn set_width(&self, handle: u64, meters: f32) -> Result<(), String> {
        self.require_overlay(handle)?;
        if !positive_finite(meters) {
            return Err("Invalid OpenVR overlay width".to_owned());
        }
        let set = interface_method(self.overlay().SetOverlayWidthInMeters)?;
        // SAFETY: The live session owns this handle, and meters is a positive finite value.
        overlay_result("set overlay width", unsafe { set(handle, meters) })
    }

    fn set_mouse_scale(&self, handle: u64, width: f32, height: f32) -> Result<(), String> {
        self.require_overlay(handle)?;
        if !positive_finite(width) || !positive_finite(height) {
            return Err("Invalid OpenVR overlay mouse scale".to_owned());
        }
        let set = interface_method(self.overlay().SetOverlayMouseScale)?;
        let mut scale = vr::HmdVector2_t { v: [width, height] };
        // SAFETY: The session owns the handle, and scale lives throughout the synchronous setter.
        overlay_result("set mouse scale", unsafe { set(handle, &mut scale) })
    }

    fn require_overlay(&self, handle: u64) -> Result<(), String> {
        if self.dashboards.contains_key(&handle)
            || self.dashboards.values().any(|&thumb| thumb == handle)
            || self.notices.contains(&handle)
        {
            Ok(())
        } else {
            Err("OpenVR overlay is unavailable in this session".to_owned())
        }
    }

    fn require_notice(&self, handle: u64) -> Result<(), String> {
        if self.notices.contains(&handle) {
            Ok(())
        } else {
            Err("OpenVR notice overlay is unavailable in this session".to_owned())
        }
    }

    fn show_notice(&self, handle: u64) -> Result<(), String> {
        self.require_notice(handle)?;
        let show = interface_method(self.overlay().ShowOverlay)?;
        // SAFETY: This notice belongs to the live session.
        overlay_result("show notice overlay", unsafe { show(handle) })
    }

    fn hide_notice(&self, handle: u64) -> Result<(), String> {
        self.require_notice(handle)?;
        let hide = interface_method(self.overlay().HideOverlay)?;
        // SAFETY: This notice belongs to the live session.
        overlay_result("hide notice overlay", unsafe { hide(handle) })
    }

    fn destroy_overlay(&mut self, handle: u64) -> Result<(), String> {
        if !self.dashboards.contains_key(&handle) && !self.notices.contains(&handle) {
            return Err("OpenVR overlay is unavailable in this session".to_owned());
        }
        let destroy = interface_method(self.overlay().DestroyOverlay)?;
        // SAFETY: The live session owns the notice or dashboard, including any dashboard thumbnail.
        overlay_result("destroy overlay", unsafe { destroy(handle) })?;
        let thumbnail = self.dashboards.remove(&handle);
        self.notices.remove(&handle);
        if let Some(images) = &mut self.texture_images {
            images.remove(handle);
            if let Some(thumbnail) = thumbnail {
                images.remove(thumbnail);
            }
        }
        Ok(())
    }
}

fn validate_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    let size = usize::try_from(width)
        .ok()
        .zip(usize::try_from(height).ok())
        .and_then(|(width, height)| width.checked_mul(height))
        .and_then(|pixels| pixels.checked_mul(RGBA_BYTES_PER_PIXEL as usize));
    if rgba.is_empty() || size != Some(rgba.len()) {
        Err("Invalid OpenVR RGBA image dimensions or byte count".to_owned())
    } else {
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(destroy) = self.overlay().DestroyOverlay {
            for &handle in self.dashboards.keys().chain(&self.notices) {
                // SAFETY: This session still owns each overlay and its SDK context is live.
                unsafe { destroy(handle) };
            }
        }
        // Even if an overlay could not be destroyed, retain its texture until this final
        // teardown point. Release all D3D resources before _runtime shuts OpenVR down.
        self.texture_images = None;
    }
}

struct NativeImage<'a> {
    session: &'a mut Session,
    handle: u64,
    width: u32,
    height: u32,
    rgba: &'a mut [u8],
}

impl ImageSink for NativeImage<'_> {
    type Error = String;

    fn texture(&mut self) -> Result<(), String> {
        self.session
            .upload_texture(self.handle, self.width, self.height, self.rgba)
    }

    fn raw(&mut self) -> Result<(), String> {
        self.session
            .set_image(self.handle, self.width, self.height, self.rgba)
    }

    fn fallback(&mut self, error: String) {
        // Failures contain only a fixed stage and numeric SDK/HRESULT code, never a GPU name.
        crate::run::AppLog::open().write(format_args!(
            "キャリブレーションの画像を raw に戻します（{error}）。"
        ));
    }
}

fn graphics_error(stage: &str, code: i64) -> String {
    format!("stage={stage}, code={code}")
}

fn interface_method<T>(method: Option<T>) -> Result<T, String> {
    method.ok_or_else(|| "OpenVR overlay method is unavailable".to_owned())
}

fn overlay_result(operation: &str, result: vr::EVROverlayError) -> Result<(), String> {
    if result == vr::EVROverlayError_VROverlayError_None {
        Ok(())
    } else {
        Err(format!("OpenVR could not {operation} ({result})"))
    }
}

fn overlay_string(value: String) -> Result<Vec<u8>, String> {
    CString::new(value)
        .map(CString::into_bytes_with_nul)
        .map_err(|_| "OpenVR overlay text contains a NUL byte".to_owned())
}

fn positive_finite(value: f32) -> bool {
    value.is_finite() && value > 0.0
}

fn notice_event(handle: u64, event_type: u32) -> SteamVrEvent {
    if event_type as vr::EVREventType == vr::EVREventType_VREvent_ImageFailed {
        SteamVrEvent::OverlayImageFailed { handle }
    } else {
        SteamVrEvent::Other
    }
}

fn tracked_class(class: vr::ETrackedDeviceClass) -> Option<TrackedDeviceClass> {
    match class {
        vr::ETrackedDeviceClass_TrackedDeviceClass_HMD => Some(TrackedDeviceClass::Hmd),
        vr::ETrackedDeviceClass_TrackedDeviceClass_Controller => {
            Some(TrackedDeviceClass::Controller)
        }
        vr::ETrackedDeviceClass_TrackedDeviceClass_GenericTracker => {
            Some(TrackedDeviceClass::GenericTracker)
        }
        vr::ETrackedDeviceClass_TrackedDeviceClass_Invalid => None,
        _ => Some(TrackedDeviceClass::Other),
    }
}

fn matrix_pose(matrix: [[f32; 4]; 3]) -> Option<Pose> {
    let [[xx, xy, xz, x], [yx, yy, yz, y], [zx, zy, zz, z]] = matrix;
    if ![x, y, z].into_iter().all(f32::is_finite) {
        return None;
    }
    let rotation = [[xx, xy, xz], [yx, yy, yz], [zx, zy, zz]].map(|row| row.map(f64::from));
    Some(Pose {
        position: Vec3::new(f64::from(x), f64::from(y), f64::from(z)),
        rotation: Quat::from_matrix(Mat3::new(rotation))?,
    })
}

fn standing_pose_in_raw_space(raw_to_standing: [[f32; 4]; 3]) -> Option<Pose> {
    let transform = matrix_pose(raw_to_standing)?;
    let rotation = transform.rotation.conjugate();
    Some(Pose {
        position: rotation.rotate(transform.position * -1.0),
        rotation,
    })
}

fn mouse_event(handle: u64, event: &vr::VREvent_t) -> SteamVrEvent {
    let event_type = event.eventType as vr::EVREventType;
    if event_type == vr::EVREventType_VREvent_FocusLeave {
        // Focus events do not carry the mouse union payload.
        return SteamVrEvent::Mouse(MouseEvent {
            handle,
            kind: MouseEventKind::Leave,
            x: 0.0,
            y: 0.0,
            button: 0,
        });
    }
    let kind = match event_type {
        vr::EVREventType_VREvent_MouseMove => MouseEventKind::Move,
        vr::EVREventType_VREvent_MouseButtonDown => MouseEventKind::ButtonDown,
        vr::EVREventType_VREvent_MouseButtonUp => MouseEventKind::ButtonUp,
        _ => return SteamVrEvent::Other,
    };
    // SAFETY: Only the three SDK mouse event types reach this read of the mouse payload.
    let mouse = unsafe { event.data.mouse };
    if !mouse.x.is_finite() || !mouse.y.is_finite() {
        return SteamVrEvent::Other;
    }
    SteamVrEvent::Mouse(MouseEvent {
        handle,
        kind,
        x: mouse.x,
        y: mouse.y,
        button: mouse.button,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn hmd_activity_uses_only_the_sdk_user_interaction_state() {
        use super::*;
        assert_eq!(
            hmd_worn_from_activity(vr::EDeviceActivityLevel_k_EDeviceActivityLevel_UserInteraction),
            Some(true)
        );
        for value in [
            vr::EDeviceActivityLevel_k_EDeviceActivityLevel_Idle,
            vr::EDeviceActivityLevel_k_EDeviceActivityLevel_UserInteraction_Timeout,
            vr::EDeviceActivityLevel_k_EDeviceActivityLevel_Standby,
            vr::EDeviceActivityLevel_k_EDeviceActivityLevel_Idle_Timeout,
        ] {
            assert_eq!(hmd_worn_from_activity(value), Some(false));
        }
        assert_eq!(
            hmd_worn_from_activity(vr::EDeviceActivityLevel_k_EDeviceActivityLevel_Unknown),
            None
        );
        assert_eq!(hmd_worn_from_activity(99), None);
    }
    use super::*;

    #[test]
    fn comparison_projection_keeps_sdk_velocity_and_validity_without_a_live_runtime() {
        let sample = vr::TrackedDevicePose_t {
            mDeviceToAbsoluteTracking: vr::HmdMatrix34_t {
                m: [
                    [1.0, 0.0, 0.0, 1.0],
                    [0.0, 1.0, 0.0, 2.0],
                    [0.0, 0.0, 1.0, 3.0],
                ],
            },
            vVelocity: vr::HmdVector3_t { v: [0.5, 1.0, 1.5] },
            vAngularVelocity: vr::HmdVector3_t { v: [0.0, 2.0, 0.0] },
            eTrackingResult: vr::ETrackingResult_TrackingResult_Running_OK,
            bPoseIsValid: true,
            bDeviceIsConnected: true,
        };
        let projected = comparison_pose(7, sample);
        assert_eq!(projected.device, 7);
        assert!(projected.connected && projected.valid);
        assert_eq!(projected.result, TRACKING_RUNNING_OK);
        assert_eq!(projected.position, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(projected.rotation, Quat::IDENTITY);
        assert_eq!(projected.velocity, Vec3::new(0.5, 1.0, 1.5));
        assert_eq!(projected.angular_velocity, Vec3::new(0.0, 2.0, 0.0));
    }

    #[test]
    fn comparison_projection_marks_nonfinite_inputs_invalid_and_outputs_finite_placeholders() {
        let mut sample = vr::TrackedDevicePose_t {
            bPoseIsValid: true,
            bDeviceIsConnected: true,
            vVelocity: vr::HmdVector3_t {
                v: [f32::NAN, 0.0, 0.0],
            },
            vAngularVelocity: vr::HmdVector3_t {
                v: [0.0, f32::INFINITY, 0.0],
            },
            ..Default::default()
        };
        sample.mDeviceToAbsoluteTracking.m[0][3] = f32::NAN;
        let projected = comparison_pose(2, sample);
        assert!(!projected.valid);
        assert_eq!(projected.position, Vec3::ZERO);
        assert_eq!(projected.rotation, Quat::IDENTITY);
        assert_eq!(projected.velocity, Vec3::ZERO);
        assert_eq!(projected.angular_velocity, Vec3::ZERO);
    }

    #[test]
    fn leaving_dashboard_focus_clears_hover_without_reading_a_mouse_payload() {
        let mut event = vr::VREvent_t {
            eventType: vr::EVREventType_VREvent_FocusLeave as u32,
            ..Default::default()
        };
        // FocusLeave has a different union payload. Non-finite mouse bytes must not
        // prevent it from clearing hover, or leak into the returned coordinates.
        event.data.mouse = vr::VREvent_Mouse_t {
            x: f32::NAN,
            y: f32::NAN,
            button: u32::MAX,
            cursorIndex: u32::MAX,
        };
        assert_eq!(
            mouse_event(41, &event),
            SteamVrEvent::Mouse(MouseEvent {
                handle: 41,
                kind: MouseEventKind::Leave,
                x: 0.0,
                y: 0.0,
                button: 0,
            })
        );
    }

    #[test]
    fn origin_event_types_retain_their_diagnostic_cause() {
        for (event, cause) in [
            (
                vr::EVREventType_VREvent_ChaperoneUniverseHasChanged,
                SpaceChangeCause::ChaperoneUniverseHasChanged,
            ),
            (
                vr::EVREventType_VREvent_ChaperoneRoomSetupCommitted,
                SpaceChangeCause::ChaperoneRoomSetupCommitted,
            ),
            (
                vr::EVREventType_VREvent_StandingZeroPoseReset,
                SpaceChangeCause::StandingZeroPoseReset,
            ),
        ] {
            assert_eq!(
                Session::system_event(event as u32),
                SteamVrEvent::SpaceChangedBy(cause)
            );
        }
    }

    #[test]
    fn standing_origin_is_expressed_in_raw_coordinates() {
        let position = Vec3::new(2.0, 3.0, 5.0);
        let translated = standing_pose_in_raw_space([
            [1.0, 0.0, 0.0, -2.0],
            [0.0, 1.0, 0.0, -3.0],
            [0.0, 0.0, 1.0, -5.0],
        ])
        .unwrap();
        let turned = standing_pose_in_raw_space([
            [0.0, 0.0, 1.0, -5.0],
            [0.0, 1.0, 0.0, -3.0],
            [-1.0, 0.0, 0.0, 2.0],
        ])
        .unwrap();
        assert_eq!(translated.position, position);
        assert!((turned.position - position).norm() < 1e-12);
        assert!(
            (turned.rotation.rotate(Vec3::new(0.0, 0.0, 1.0)) - Vec3::new(-1.0, 0.0, 0.0)).norm()
                < 1e-12
        );
    }

    #[test]
    fn invalid_matrices_are_not_exposed_as_poses() {
        assert!(matrix_pose([[0.0; 4]; 3]).is_none());
        assert!(
            matrix_pose([
                [1.0, 0.0, 0.0, f32::NAN],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ])
            .is_none()
        );
    }
}

/// Persistent D3D11 images, confined to the owning SteamVR worker.
mod texture {

    use std::collections::BTreeMap;
    use std::ffi::c_void;

    use std::time::Instant;
    use windows::Win32::Foundation::{HMODULE, LUID};
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_FLAG, D3D11_SDK_VERSION,
        D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device,
        ID3D11DeviceContext, ID3D11Texture2D,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
    use windows::core::Interface;

    pub(super) struct Images {
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        images: BTreeMap<u64, Image>,
    }

    struct Image {
        width: u32,
        height: u32,
        texture: ID3D11Texture2D,
    }

    impl Images {
        pub(super) fn new(luid: u64) -> Result<Self, String> {
            if luid == 0 {
                return Err(super::graphics_error("GetOutputDevice", 0));
            }
            // SAFETY: The requested COM type is a DXGI factory interface. The returned
            // objects remain owned by this worker, and no COM pointers cross threads.
            let factory: IDXGIFactory4 = unsafe { CreateDXGIFactory1() }.map_err(|error| {
                super::graphics_error("CreateDXGIFactory1", i64::from(error.code().0))
            })?;
            let luid = LUID {
                LowPart: luid as u32,
                HighPart: (luid >> 32) as u32 as i32,
            };
            // SAFETY: The factory is live and the exact adapter LUID comes from OpenVR.
            let adapter: IDXGIAdapter =
                unsafe { factory.EnumAdapterByLuid(luid) }.map_err(|error| {
                    super::graphics_error("EnumAdapterByLuid", i64::from(error.code().0))
                })?;
            let (mut device, mut context) = (None, None);
            // SAFETY: The adapter is live, the output pointers are distinct and writable,
            // and UNKNOWN is required when supplying an explicit adapter.
            unsafe {
                D3D11CreateDevice(
                    &adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_FLAG(0),
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            }
            .map_err(|error| {
                super::graphics_error("D3D11CreateDevice", i64::from(error.code().0))
            })?;
            Self::from_device(device, context)
        }

        fn from_device(
            device: Option<ID3D11Device>,
            context: Option<ID3D11DeviceContext>,
        ) -> Result<Self, String> {
            Ok(Self {
                device: device
                    .ok_or_else(|| super::graphics_error("D3D11 device", -2_147_467_261))?,
                context: context
                    .ok_or_else(|| super::graphics_error("D3D11 context", -2_147_467_261))?,
                images: BTreeMap::new(),
            })
        }

        pub(super) fn upload(
            &mut self,
            handle: u64,
            width: u32,
            height: u32,
            rgba: &[u8],
        ) -> Result<(*mut c_void, Instant), String> {
            super::validate_rgba(width, height, rgba)
                .map_err(|_| super::graphics_error("texture dimensions", -2_147_024_809))?;
            if !self
                .images
                .get(&handle)
                .is_some_and(|image| image.width == width && image.height == height)
            {
                let descriptor = D3D11_TEXTURE2D_DESC {
                    Width: width,
                    Height: height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    ..Default::default()
                };
                let mut texture = None;
                // SAFETY: The descriptor is a single-sampled RGBA8 texture with one mip.
                // The output is writable; no initial-data pointer is supplied.
                unsafe {
                    self.device
                        .CreateTexture2D(&descriptor, None, Some(&mut texture))
                }
                .map_err(|error| {
                    super::graphics_error("CreateTexture2D", i64::from(error.code().0))
                })?;
                self.images.insert(
                    handle,
                    Image {
                        width,
                        height,
                        texture: texture.ok_or_else(|| {
                            super::graphics_error("D3D11 texture", -2_147_467_261)
                        })?,
                    },
                );
            }
            let image = self
                .images
                .get(&handle)
                .ok_or_else(|| super::graphics_error("texture", -2_147_467_261))?;
            let pitch = width
                .checked_mul(4)
                .ok_or_else(|| super::graphics_error("texture dimensions", -2_147_024_809))?;
            // SAFETY: validate_rgba checked the complete buffer size; pitch is checked.
            // UpdateSubresource snapshots the CPU bytes before returning. The default
            // texture and immediate context are used only by this owning worker.
            let started = Instant::now();
            unsafe {
                self.context.UpdateSubresource(
                    &image.texture,
                    0,
                    None,
                    rgba.as_ptr().cast(),
                    pitch,
                    0,
                );
            }
            Ok((image.texture.as_raw(), started))
        }

        pub(super) fn flush(&self) {
            // SAFETY: This is the owning worker's live immediate context. Flush submits
            // the update and OpenVR's texture copy; it does not wait for GPU completion.
            unsafe { self.context.Flush() };
        }

        pub(super) fn device_status(&self) -> Result<(), String> {
            // SAFETY: This is the same device as the live worker-owned immediate context.
            unsafe { self.device.GetDeviceRemovedReason() }.map_err(|error| {
                super::graphics_error("GetDeviceRemovedReason", i64::from(error.code().0))
            })
        }

        pub(super) fn remove(&mut self, handle: u64) {
            self.images.remove(&handle);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;

        #[test]
        fn a_zero_luid_is_rejected_before_creating_any_graphics_device() {
            let error = Images::new(0).err().expect("zero LUID must fail");
            assert_eq!(error, "stage=GetOutputDevice, code=0");
        }

        #[test]
        fn updates_reuse_a_texture_until_size_or_overlay_changes() {
            let (mut device, mut context) = (None, None);
            // SAFETY: WARP is the Windows software adapter, so this test needs neither
            // SteamVR nor a physical GPU. Both output pointers are writable.
            unsafe {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_WARP,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_FLAG(0),
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            }
            .expect("Windows WARP device");
            let mut images = Images::from_device(device, context).unwrap();
            let first = images.upload(1, 4, 4, &[0; 64]).unwrap().0;
            let changed = images.upload(1, 4, 4, &[255; 64]).unwrap().0;
            assert_eq!(first, changed, "changed pixels retain the GPU allocation");
            let second = images.upload(2, 4, 4, &[0; 64]).unwrap().0;
            assert_ne!(first, second, "overlays own separate live textures");
            assert!(images.upload(1, 4, 4, &[0; 63]).is_err());
            let resized = images.upload(1, 8, 4, &[0; 128]).unwrap().0;
            assert_ne!(resized, first, "resizing replaces the live texture");
            images.flush();
            images.device_status().unwrap();
            images.remove(1);
            assert!(!images.images.contains_key(&1));
            assert!(images.images.contains_key(&2));
        }
    }
}
