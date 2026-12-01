//! Windows OpenVR C API adapter. The SteamVR worker owns the session and its overlays.

#![allow(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CStr, CString};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use openut_space::{Mat3, Pose, Quat, Vec3, fingerprint::SpaceFingerprint};
use openvr_sys as vr;

use crate::calib_flow::ControllerHand;
use crate::hub_process::HubProcess;

use super::client::{
    Backend, CreatedOverlay, MouseEvent, MouseEventKind, OverlayCommand, OverlayHandles,
    OverlayResult, SteamVrEvent, TRACKING_RUNNING_OK, TrackedDeviceClass, TrackedPose,
};

// These names identify the exact FnTable layouts shipped by openvr_sys 2.1.4.
const SYSTEM_VERSION: &CStr = c"FnTable:IVRSystem_026";
const CHAPERONE_VERSION: &CStr = c"FnTable:IVRChaperone_004";
const OVERLAY_VERSION: &CStr = c"FnTable:IVROverlay_028";
const POSE_COUNT: usize = vr::k_unMaxTrackedDeviceCount as usize;
const EVENT_BYTES: u32 = size_of::<vr::VREvent_t>() as u32;
const RGBA_BYTES_PER_PIXEL: u32 = 4;
const SERVER_CHECK_INTERVAL: Duration = Duration::from_secs(10);
const _: () = assert!(vr::ETrackingResult_TrackingResult_Running_OK as i64 == TRACKING_RUNNING_OK);

#[derive(Default)]
pub(super) struct OpenVrBackend {
    session: Option<Session>,
    next_server_check: Option<Instant>,
}

impl OpenVrBackend {
    pub(super) fn running_only() -> Self {
        Self {
            next_server_check: Some(Instant::now()),
            ..Self::default()
        }
    }

    fn check_server(&mut self, now: Instant) -> Option<bool> {
        self.next_server_check = now.checked_add(SERVER_CHECK_INTERVAL).or(Some(now));
        HubProcess.check(&["vrserver.exe".to_owned()])
    }
}

impl Backend for OpenVrBackend {
    fn connect(&mut self) -> Result<(), String> {
        if self.session.is_none() {
            // Overlay applications can initialize the runtime. The watcher should
            // only join a running SteamVR server so desktop routing works while it is off.
            if self.next_server_check.is_some() && self.check_server(Instant::now()) != Some(true) {
                return Err("SteamVR server is not running or could not be checked".to_owned());
            }
            self.session = Some(Session::connect()?);
        }
        Ok(())
    }

    fn disconnect(&mut self) {
        self.session = None;
    }

    fn poll_event(&mut self) -> Option<SteamVrEvent> {
        let now = Instant::now();
        if self.next_server_check.is_some_and(|next| now >= next)
            && self.check_server(now) == Some(false)
        {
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

    fn raw_poses(&mut self) -> Vec<TrackedPose> {
        self.session
            .as_ref()
            .map_or_else(Vec::new, Session::raw_poses)
    }

    fn controller_hand(&mut self, device: u32) -> Option<ControllerHand> {
        self.session.as_ref()?.controller_hand(device)
    }

    fn fingerprint(&mut self) -> Option<SpaceFingerprint> {
        self.session.as_ref()?.fingerprint()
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
    fn start() -> Result<Self, String> {
        if IN_USE
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return Err("OpenVR already has a client in this process".to_owned());
        }

        let mut error = vr::EVRInitError_VRInitError_None;
        // SAFETY: This thread exclusively owns the SDK context and error is a writable enum.
        unsafe { vr::VR_InitInternal(&mut error, vr::EVRApplicationType_VRApplication_Overlay) };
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

struct Session {
    system: NonNull<vr::VR_IVRSystem_FnTable>,
    chaperone: Option<NonNull<vr::VR_IVRChaperone_FnTable>>,
    overlay: NonNull<vr::VR_IVROverlay_FnTable>,
    /// Each dashboard owns its thumbnail in SteamVR.
    dashboards: BTreeMap<u64, u64>,
    notices: BTreeSet<u64>,
    _runtime: Runtime,
}

impl Session {
    fn connect() -> Result<Self, String> {
        let runtime = Runtime::start()?;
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
                return Some(mouse_event(handle, &event));
            }
        }
        None
    }

    fn system_event(event_type: u32) -> SteamVrEvent {
        match event_type as vr::EVREventType {
            vr::EVREventType_VREvent_Quit => SteamVrEvent::Quit,
            vr::EVREventType_VREvent_ChaperoneUniverseHasChanged
            | vr::EVREventType_VREvent_ChaperoneRoomSetupCommitted
            | vr::EVREventType_VREvent_StandingZeroPoseReset => SteamVrEvent::SpaceChanged,
            _ => SteamVrEvent::Other,
        }
    }

    fn dashboard_visible(&self) -> bool {
        let Some(is_active) = self.overlay().IsActiveDashboardOverlay else {
            return false;
        };
        self.dashboards.keys().copied().any(|handle| {
            // SAFETY: Each dashboard handle belongs to this live session.
            unsafe { is_active(handle) }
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
        let (Some(read), Some(class)) = (
            self.system().GetDeviceToAbsoluteTrackingPose,
            self.system().GetTrackedDeviceClass,
        ) else {
            return Vec::new();
        };
        let mut samples = [vr::TrackedDevicePose_t::default(); POSE_COUNT];
        // SAFETY: samples contains POSE_COUNT writable entries of the SDK pose type.
        unsafe {
            read(
                vr::ETrackingUniverseOrigin_TrackingUniverseRawAndUncalibrated,
                0.0,
                samples.as_mut_ptr(),
                POSE_COUNT as u32,
            )
        };
        samples
            .into_iter()
            .enumerate()
            .map(|(index, sample)| {
                let device = index as u32;
                // SAFETY: The index comes from the runtime pose array and is below its device limit.
                let class = match unsafe { class(device) } {
                    vr::ETrackedDeviceClass_TrackedDeviceClass_HMD => Some(TrackedDeviceClass::Hmd),
                    vr::ETrackedDeviceClass_TrackedDeviceClass_Controller => {
                        Some(TrackedDeviceClass::Controller)
                    }
                    vr::ETrackedDeviceClass_TrackedDeviceClass_Invalid => None,
                    _ => Some(TrackedDeviceClass::Other),
                };
                let matrix = sample.mDeviceToAbsoluteTracking.m;
                TrackedPose {
                    device,
                    class,
                    connected: sample.bDeviceIsConnected,
                    valid: sample.bPoseIsValid,
                    tracking_result: i64::from(sample.eTrackingResult),
                    matrix,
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
            } => {
                return self
                    .create_notice(key, name, width_m, transform)
                    .map(CreatedOverlay::Notice)
                    .map(Some);
            }
            OverlayCommand::SetImage {
                handle,
                width,
                height,
                rgba,
            } => {
                self.set_image(handle, width, height, rgba)?;
            }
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
        &self,
        handle: u64,
        width: u32,
        height: u32,
        mut rgba: Vec<u8>,
    ) -> Result<(), String> {
        self.require_overlay(handle)?;
        let size = usize::try_from(width)
            .ok()
            .zip(usize::try_from(height).ok())
            .and_then(|(width, height)| width.checked_mul(height))
            .and_then(|pixels| pixels.checked_mul(RGBA_BYTES_PER_PIXEL as usize));
        if rgba.is_empty() || size != Some(rgba.len()) {
            return Err("Invalid OpenVR RGBA image dimensions or byte count".to_owned());
        }
        let set = interface_method(self.overlay().SetOverlayRaw)?;
        // SAFETY: The owned buffer contains exactly width × height × 4 writable bytes
        // and stays live throughout the synchronous upload.
        let result = unsafe {
            set(
                handle,
                rgba.as_mut_ptr().cast(),
                width,
                height,
                RGBA_BYTES_PER_PIXEL,
            )
        };
        overlay_result("upload RGBA image", result)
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
        self.dashboards.remove(&handle);
        self.notices.remove(&handle);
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
    }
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
    let kind = match event.eventType as vr::EVREventType {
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
    use super::*;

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
