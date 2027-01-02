//! Transform read-only tracker reports into the local SteamVR bridge stream.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt, io,
    num::NonZeroU32,
    time::Duration,
};

use openut_bridge::{DeviceEntry, MAX_DEVICES, Packet, Payload, Pose as BridgePose, TrackingState};
use openut_core::time::{LogDate, LogTime, UtcOffset};
use openut_dongle::decode::{Decoder, DeviceInfoField, DongleEvent, PoseSample, TrackerMessage};
use openut_dongle::record::{RawReport, TrackerLabel};
use openut_dongle::tracker::{Link, TrackerTable, Transition};
use openut_space::calib::TimedSample;
use openut_space::{
    AxisMap, BodyOrigin, BodyRotation, Calibration, HeldPose, Pose, PoseHold, Quat,
    RotationOnlyLoss, Vec3, body_angular_velocity, local_angular_velocity,
};

use super::long_loss::{
    Detector as LongLossDetector, EndReason as LongLossEnd, Record as LongLossRecord,
    Role as LongLossRole, STANDBY_CODE,
};

use crate::calib_flow::devices::TrackerDevice;
use crate::config::{AngularVelocity, DEFAULT_BRIDGE_IDENTIFY_WAIT_MS, RunConfig};
use crate::tracker_names::{TrackerNames, TrackerSerial};

const DEVICE_LIST_INTERVAL_US: u64 = 1_000_000;
const REBIND_QUIET_US: u64 = 1_000_000;
const DEPART_HOLD_US: u64 = 10_000_000;
const DEPART_LIVE_US: u64 = 1_000_000;
const DONGLE_SLOT_COUNT: u8 = 5;
pub(crate) const MAX_VELOCITY_M_S: f64 = 10.0;
const MAX_ANGULAR_VELOCITY_RAD_S: f64 = 20.0;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PipelineStats {
    pub device_lists: u64,
    pub poses: u64,
    pub malformed_reports: u64,
    /// Decoded poses for endpoints outside the bridge's registered roster capacity.
    pub routing_capacity_poses: u64,
    pub identify_wait_poses: u64,
    /// Poses discarded while their connection is departing.
    pub departing_poses: u64,
    pub invalid_pose_samples: u64,
    /// Eligible velocity vectors replaced with zero by the finite/speed checks.
    pub zeroed_velocity_samples: u64,
    /// Eligible angular velocity vectors replaced with zero by the finite/speed checks.
    pub zeroed_angular_velocity_samples: u64,
}

/// A decoded button value stamped on the same clock as tracker poses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TrackerButton {
    pub tracker: u32,
    pub at: Duration,
    pub pressed: bool,
}

/// Visual motion input, kept separate from valid calibration samples.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackerMotion {
    pub tracker: u32,
    pub sample: Option<TimedSample>,
    pub rotation_only: bool,
    /// Received dongle motion, before axis/calibration transforms or speed gates.
    pub velocity_mps: Vec3,
    pub angular_velocity_rps: Vec3,
}

/// Only the non-identifying fields required by the console monitor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackerStatus {
    pub label: TrackerLabel,
    pub link: Link,
    pub receiving_data: bool,
    /// Estimated from the endpoint when a raw report supplied it.
    pub slot: Option<u8>,
    pub tracking_status: Option<i8>,
    pub pose_rate_hz: f32,
}

impl fmt::Display for TrackerStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = if self.label.0.is_ascii_uppercase() {
            self.label.0
        } else {
            '?'
        };
        let reception = match self.link {
            Link::Receiving if self.receiving_data => "受信中",
            Link::Receiving => "接続",
            Link::Silent => "受信が途切れています",
            Link::Unpaired => "未接続",
            Link::NotSeen => "未受信",
        };
        write!(f, "トラッカー {label}　")?;
        if let Some(slot) = self.slot {
            write!(f, "推定枠 {slot}　")?;
        }
        let tracking = match self.tracking_status {
            Some(2) => "追跡中",
            Some(3 | 4) => "向きのみ",
            Some(-1..=1) => "追跡待ち",
            _ => "追跡状態不明",
        };
        write!(
            f,
            "{reception}　{tracking}　姿勢 {:.0} 件/秒",
            self.pose_rate_hz
        )
    }
}

struct Device {
    last_tracker: TrackerLabel,
    serial: Option<TrackerSerial>,
    reservation: DeviceReservation,
    name: String,
    numeric_name: Option<u64>,
    hold: PoseHold,
    name_number: u64,
    last_pose_at: Duration,
    tracking_state: u8,
    last_bridge_state: TrackingState,
    last_delivered: Option<BridgePose>,
    switched_hold: Option<[f32; 3]>,
}

enum DeviceReservation {
    Available,
    // The SteamVR row remains after late identification redirected its tracker.
    // Only an owner already on the private name table may use it again.
    Vacated(Option<TrackerSerial>),
}

impl DeviceReservation {
    fn allows(&self, serial: Option<&TrackerSerial>) -> bool {
        match self {
            Self::Available => true,
            Self::Vacated(owner) => owner.as_ref().is_some_and(|owner| Some(owner) == serial),
        }
    }
}

impl Device {
    /// Forgets the pose of a connection that ended.
    #[must_use = "an unfinished loss still needs its log line"]
    fn reset_pose(&mut self) -> Option<RotationOnlyRecord> {
        let record = self.end_rotation_only_loss(LongLossEnd::Disconnected);
        self.hold = PoseHold::default();
        self.last_bridge_state = TrackingState::Invalid;
        self.last_delivered = None;
        self.switched_hold = None;
        record
    }

    fn end_rotation_only_loss(&mut self, end: LongLossEnd) -> Option<RotationOnlyRecord> {
        let loss = self.hold.take_open_loss()?;
        Some(RotationOnlyRecord {
            tracker: self.last_tracker,
            loss,
            end,
        })
    }
}

/// One finished loss that passed through tracking state 3, for the app log.
/// It has no position and no serial number.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RotationOnlyRecord {
    pub tracker: TrackerLabel,
    pub loss: RotationOnlyLoss,
    pub end: LongLossEnd,
}

impl fmt::Display for RotationOnlyRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let loss = &self.loss;
        write!(
            f,
            "状態 3 の向き: トラッカー {}　状態 3 の合計 {:.1} 秒　始まりの差 {:.1}°　続く報告の差の最大 ",
            safe_label(self.tracker),
            loss.total_us as f64 / 1_000_000.0,
            loss.start_rad.to_degrees(),
        )?;
        match loss.max_step_rad {
            Some(step) => write!(f, "{:.1}°", step.to_degrees())?,
            // A single report in state 3 has no neighbour to compare with.
            None => f.write_str("なし")?,
        }
        match loss.returned {
            Some(returned) => write!(
                f,
                "　戻りの差 つないだ向き {:.1}° 届いた向き {:.1}°",
                returned.linked_rad.to_degrees(),
                returned.received_rad.to_degrees(),
            ),
            None => write!(f, "　終わり方 {}", self.end),
        }
    }
}

#[derive(Debug)]
enum Identification {
    Waiting { since_us: u64 },
    Unavailable,
    Known(TrackerSerial),
}

impl Identification {
    fn serial(&self) -> Option<&TrackerSerial> {
        match self {
            Self::Known(serial) => Some(serial),
            _ => None,
        }
    }
}

#[derive(Debug)]
struct Connection {
    identification: Identification,
    last_report_us: u64,
    device: Option<u8>,
    preferred_number: Option<u64>,
    name_checked_on: Option<LogDate>,
    duplicate_noted: bool,
    departing: Option<Departure>,
}

impl Connection {
    fn new(identification: Identification, now_us: u64) -> Self {
        Self {
            identification,
            last_report_us: now_us,
            device: None,
            preferred_number: None,
            name_checked_on: None,
            duplicate_noted: false,
            departing: None,
        }
    }
}

#[derive(Debug)]
struct Departure {
    since_us: u64,
    different_serial_noted: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IdentityNotice {
    DepartingIdentityIgnored { label: TrackerLabel },
    DepartingCancelled { label: TrackerLabel },
    DepartingEnded { label: TrackerLabel },
    Rebound { number: u64 },
    Duplicate,
    SessionName { current: u64, next: Option<u64> },
}

impl fmt::Display for IdentityNotice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::DepartingIdentityIgnored { label } => write!(
                f, "トラッカー {}: 電源を切る知らせのあとに届いた別の名乗りは使いません。", safe_label(label),
            ),
            Self::DepartingCancelled { label } => write!(
                f, "トラッカー {}: 電源を切る知らせのあとも報告が届いているため、同じ接続で続けます。", safe_label(label),
            ),
            Self::DepartingEnded { label } => write!(
                f, "トラッカー {}: 電源を切る知らせのあとで報告が止まったため、接続を終えました。", safe_label(label),
            ),
            Self::Rebound { number } => write!(
                f,
                "トラッカー（名前の番号 {number}）が、別の枠でつながり直しました。同じデバイスとして続けます。"
            ),
            Self::Duplicate => f.write_str(
                "同じトラッカーが 2 つの枠から届いています。あとからつながった方は SteamVR に渡しません。",
            ),
            Self::SessionName { current, next } => {
                write!(f, "トラッカー（名前の番号 {current}）は、この起動では別の名前で渡しています。")?;
                if let Some(next) = next {
                    write!(f, "次の起動から、名前の番号 {next} で渡します。")?;
                }
                Ok(())
            }
        }
    }
}

type SaveNames = dyn FnMut(&[u8]) -> io::Result<()>;

struct PersistentNames {
    table: TrackerNames,
    save: Box<SaveNames>,
}

pub struct Pipeline {
    session: NonZeroU32,
    seq: u32,
    decoder: Decoder,
    table: TrackerTable,
    mapping: (AxisMap, Calibration),
    body_rotation: BodyRotation,
    body_origin: BodyOrigin,
    send_velocity: bool,
    angular_velocity: AngularVelocity,
    extra_prediction_us: u64,
    identify_wait_us: u64,
    connections: BTreeMap<char, Connection>,
    devices: Vec<Device>,
    names: Option<PersistentNames>,
    last_list_tick_us: u64,
    stats: PipelineStats,
    routing_capacity_notice_taken: bool,
    tracker_button: Option<TrackerButton>,
    tracker_motion: Option<TrackerMotion>,
    identity_notice: Option<IdentityNotice>,
    departure_notices: VecDeque<IdentityNotice>,
    long_losses: BTreeMap<char, LongLossDetector>,
    long_loss_slots: BTreeMap<u8, char>,
    long_loss_host_slot: Option<u8>,
    long_loss_excluded: bool,
    long_loss_logs: Vec<LongLossRecord>,
    rotation_only_logs: Vec<RotationOnlyRecord>,
    motion_recording: bool,
    motion_pose: Option<crate::motion_record::Pose>,
    motion_space: Option<crate::motion_record::SpaceCause>,
    calibration_present: bool,
    estimate: Option<super::estimate::RuntimeEstimate>,
    estimate_settings: crate::config::EstimateSettings,
    pending_estimate_events: Vec<crate::motion_record::Est>,
    pending_part_events: Vec<openut_space::estimate::PartEvent>,
    pending_prior_logs: Vec<String>,
    role_restart_logs: Vec<String>,
    /// Devices whose last start command repeated their role.
    repeated_starts: BTreeSet<u8>,
    /// Model changes counted by estimators which have since been replaced.
    replaced_model_swaps: u64,
    estimate_prior: Option<super::estimate_prior::EstimatePrior>,
    startup_prior: super::estimate_prior::PriorStartup,
}

impl Pipeline {
    /// Construct the runtime transform and prediction settings from the resolved
    /// application config, including its VIVE Hub origin and body defaults.
    pub fn from_config(session: NonZeroU32, start_us: u64, config: RunConfig) -> Self {
        Self::new(session, start_us, config.axis_map, config.body_rotation)
            .with_body_origin(config.body_origin)
            .with_prediction(
                config.bridge.send_velocity,
                config.bridge.extra_prediction_ms,
            )
            .with_angular_velocity(config.bridge.angular_velocity)
            .with_identify_wait_ms(config.bridge.identify_wait_ms)
            .with_estimation(config.estimate)
    }

    pub fn new(
        session: NonZeroU32,
        start_us: u64,
        axis_map: AxisMap,
        body_rotation: BodyRotation,
    ) -> Self {
        let mut table = TrackerTable::default();
        table.advance(start_us);
        Self {
            session,
            seq: 0,
            decoder: Decoder::default(),
            table,
            mapping: (axis_map, Calibration::IDENTITY),
            body_rotation,
            body_origin: BodyOrigin::Dongle,
            send_velocity: false,
            angular_velocity: AngularVelocity::Off,
            extra_prediction_us: 0,
            identify_wait_us: DEFAULT_BRIDGE_IDENTIFY_WAIT_MS * 1_000,
            connections: BTreeMap::new(),
            devices: Vec::new(),
            names: None,
            last_list_tick_us: start_us,
            stats: PipelineStats::default(),
            routing_capacity_notice_taken: false,
            tracker_button: None,
            tracker_motion: None,
            identity_notice: None,
            departure_notices: VecDeque::new(),
            long_losses: BTreeMap::new(),
            long_loss_slots: BTreeMap::new(),
            long_loss_host_slot: None,
            long_loss_excluded: false,
            long_loss_logs: Vec::new(),
            rotation_only_logs: Vec::new(),
            motion_recording: false,
            motion_pose: None,
            motion_space: None,
            calibration_present: false,
            estimate: None,
            estimate_settings: crate::config::EstimateSettings {
                mode: crate::config::EstimateMode::Hold,
                ..crate::config::EstimateSettings::default()
            },
            pending_estimate_events: Vec::new(),
            pending_part_events: Vec::new(),
            pending_prior_logs: Vec::new(),
            role_restart_logs: Vec::new(),
            repeated_starts: BTreeSet::new(),
            replaced_model_swaps: 0,
            estimate_prior: None,
            startup_prior: super::estimate_prior::PriorStartup::default(),
        }
    }

    pub fn with_estimation(mut self, settings: crate::config::EstimateSettings) -> Self {
        if let Some(estimate) = &mut self.estimate {
            self.pending_part_events
                .extend(estimate.take_part_events_for_replacement(self.table.now_us()));
            self.pending_prior_logs.extend(estimate.take_prior_logs());
            self.replaced_model_swaps = self
                .replaced_model_swaps
                .saturating_add(estimate.model_swaps());
        }
        self.estimate_settings = settings;
        self.estimate = (settings.mode == crate::config::EstimateMode::Estimate)
            .then(|| self.new_estimate(settings));
        self.apply_startup_prior();
        self
    }

    /// Attach data read before creating the runtime, never reopening its file.
    #[cfg(test)]
    pub(super) fn with_estimate_prior(
        self,
        store: super::estimate_prior::EstimatePrior,
        prior: Option<openut_space::estimate::PriorSnapshot>,
    ) -> Self {
        self.with_prior_startup(
            store,
            super::estimate_prior::PriorStartup {
                legacy: prior,
                ..super::estimate_prior::PriorStartup::default()
            },
        )
    }

    #[cfg(any(windows, test))]
    pub(super) fn with_prior_startup(
        mut self,
        store: super::estimate_prior::EstimatePrior,
        startup: super::estimate_prior::PriorStartup,
    ) -> Self {
        let explicit_params = store.params().is_some();
        self.estimate_prior = Some(store);
        self.startup_prior = startup;
        if explicit_params {
            let settings = self.estimate_settings;
            return self.with_estimation(settings);
        }
        self.apply_startup_prior();
        self
    }

    fn new_estimate(
        &self,
        settings: crate::config::EstimateSettings,
    ) -> super::estimate::RuntimeEstimate {
        match self
            .estimate_prior
            .as_ref()
            .and_then(super::estimate_prior::EstimatePrior::params)
        {
            Some(params) => super::estimate::RuntimeEstimate::with_params(settings, params.clone()),
            None => super::estimate::RuntimeEstimate::new(settings),
        }
    }

    fn prior_enabled(&self) -> bool {
        self.estimate_settings.history
            && self.estimate_settings.method == crate::config::EstimateMethod::Ridge
            && self.estimate_settings.mode == crate::config::EstimateMode::Estimate
    }

    fn apply_startup_prior(&mut self) {
        if self.prior_enabled()
            && let Some(estimate) = &mut self.estimate
        {
            let legacy = self.startup_prior.legacy.clone().unwrap_or_default();
            if self
                .estimate_prior
                .as_ref()
                .is_some_and(super::estimate_prior::EstimatePrior::uses_archive)
            {
                estimate.set_prior_archive(legacy, self.startup_prior.archive.clone());
            } else {
                estimate.set_prior(legacy);
            }
        }
    }

    /// Apply a persisted UI choice before processing the next captured pose.
    pub fn set_estimate_mode(&mut self, mode: crate::config::EstimateMode, at_us: u64) -> bool {
        if self.estimate_settings.mode == mode {
            return false;
        }
        self.estimate_settings.mode = mode;
        match mode {
            crate::config::EstimateMode::Hold => {
                if let Some(estimate) = &mut self.estimate {
                    self.pending_estimate_events.extend(estimate.take_events());
                    self.pending_part_events
                        .extend(estimate.take_part_events_for_replacement(at_us));
                    self.pending_prior_logs.extend(estimate.take_prior_logs());
                    self.replaced_model_swaps = self
                        .replaced_model_swaps
                        .saturating_add(estimate.model_swaps());
                }
                for (dev, device) in self.devices.iter_mut().enumerate() {
                    device.switched_hold = self
                        .estimate
                        .as_ref()
                        .filter(|estimate| estimate.lost(dev as u32))
                        .and(device.last_delivered.map(|pose| pose.position));
                }
                // Drop all learned models, queued snapshots and prepared learning.
                self.estimate = None;
            }
            crate::config::EstimateMode::Estimate => {
                let mut estimate = self.new_estimate(self.estimate_settings);
                estimate.calibrated(self.calibration_present, at_us);
                for (dev, device) in self.devices.iter_mut().enumerate() {
                    if let Some(pose) = device.last_delivered {
                        estimate.seed_position(
                            dev as u32,
                            pose.position,
                            matches!(device.tracking_state, 3 | 4)
                                || device.switched_hold.is_some(),
                        );
                    }
                    device.switched_hold = None;
                }
                self.estimate = Some(estimate);
                self.apply_startup_prior();
            }
        }
        true
    }

    /// Called only for a pose packet accepted by the bridge's datagram sink.
    pub fn note_pose_delivered(&mut self, pose: &BridgePose) {
        if pose.state != TrackingState::Invalid
            && let Some(device) = self.devices.get_mut(usize::from(pose.device))
        {
            device.last_delivered = Some(*pose);
        }
    }

    #[cfg(any(windows, test))]
    pub(crate) fn observe_reference_update(
        &mut self,
        update: crate::steamvr::client::ReferenceUpdate,
    ) {
        use crate::steamvr::client::ReferenceUpdate;
        let Some(estimate) = &mut self.estimate else {
            return;
        };
        match update {
            ReferenceUpdate::Snapshot(snapshot) => estimate.reference_snapshot(snapshot),
            ReferenceUpdate::Reset { at_us, .. } => estimate.reference_reset(at_us),
        }
    }

    /// Observes a shared-clock SteamVR sample without waiting for a future pose.
    pub fn observe_vr_references(&mut self, snapshot: crate::motion_record::Vr) {
        if let Some(estimate) = &mut self.estimate {
            estimate.reference_snapshot(snapshot);
        }
    }

    /// Defers a client-thread space/disconnect event until its shared-clock time.
    pub fn observe_reference_space_change(&mut self, at_us: u64) {
        if let Some(estimate) = &mut self.estimate {
            estimate.reference_reset(at_us);
        }
    }

    #[cfg(test)]
    pub(super) fn set_estimate_learn_probe(&mut self, probe: impl FnMut() + Send + 'static) {
        self.estimate
            .as_mut()
            .expect("test enables estimation")
            .learn_probe = Some(Box::new(probe));
    }

    /// Must follow the last bridge send attempt for the prepared input.
    pub fn learn_estimate_after_send(&mut self) {
        if let Some(estimate) = &mut self.estimate {
            estimate.learn_after_send();
        }
        self.save_estimate_prior_if_due();
    }

    #[cfg(any(windows, test))]
    pub(crate) fn learn_estimate_for_sent_device(&mut self, dev: u8) {
        if let Some(estimate) = &mut self.estimate {
            estimate.learn_for_device(dev);
        }
        self.save_estimate_prior_if_due();
    }

    fn save_estimate_prior_if_due(&mut self) {
        if !self.prior_enabled() {
            return;
        }
        let at = std::time::Duration::from_micros(self.table.now_us());
        if let Some(store) = &mut self.estimate_prior
            && store.due(at)
            && let Some(estimate) = &self.estimate
        {
            if store.uses_archive() {
                store.snapshot_binned(
                    at,
                    estimate.binned_prior_snapshot(),
                    estimate.used_prior_fits(),
                );
            } else {
                store.snapshot(at, estimate.prior_snapshot());
            }
        }
    }

    /// Flush only a clean session; joining the writer happens after capture ends.
    #[cfg(any(windows, test))]
    pub(super) fn finish_estimate_prior(&mut self, clean: bool) -> Vec<String> {
        let estimate = (clean && self.prior_enabled())
            .then_some(self.estimate.as_ref())
            .flatten();
        let Some(store) = &mut self.estimate_prior else {
            return Vec::new();
        };
        let notices = if store.uses_archive() {
            store.finish_binned(
                estimate.map_or_else(Vec::new, |estimate| estimate.binned_prior_snapshot()),
                estimate.map_or_else(Vec::new, |estimate| estimate.used_prior_fits()),
            )
        } else {
            store.finish(
                estimate
                    .map(|estimate| estimate.prior_snapshot())
                    .unwrap_or_default(),
            )
        };
        notices
            .into_iter()
            .map(|notice| notice.message().to_owned())
            .collect()
    }

    #[cfg(any(windows, test))]
    pub(super) fn take_estimate_prior_logs(&mut self) -> Vec<String> {
        let mut logs = std::mem::take(&mut self.pending_prior_logs);
        if let Some(estimate) = &mut self.estimate {
            logs.extend(estimate.take_prior_logs());
        }
        if let Some(store) = &mut self.estimate_prior {
            logs.extend(
                store
                    .take_notices()
                    .into_iter()
                    .map(|notice| notice.message().to_owned()),
            );
        }
        logs
    }

    pub fn take_estimate_events(&mut self) -> Vec<crate::motion_record::Est> {
        let mut events = std::mem::take(&mut self.pending_estimate_events);
        if let Some(estimate) = &mut self.estimate {
            events.extend(estimate.take_events());
        }
        events
    }

    /// Call when OpenUT has made a connected client the host, before routing
    /// the input captured at `at_us`. Returns the bridge device to record, or
    /// `None` when this connection has never been tracked.
    pub fn host_changed(&mut self, tracker: TrackerLabel, at_us: u64) -> Option<u8> {
        let device = self.role_started(tracker, at_us)?;
        self.repeated_starts.remove(&device);
        Some(device)
    }

    /// The same for the start commands which OpenUT repeated in a long loss.
    pub fn start_repeated(&mut self, tracker: TrackerLabel, at_us: u64) -> Option<u8> {
        let device = self.role_started(tracker, at_us)?;
        self.repeated_starts.insert(device);
        Some(device)
    }

    fn role_started(&mut self, tracker: TrackerLabel, at_us: u64) -> Option<u8> {
        let device = self.connections.get(&tracker.0)?.device?;
        if !self.devices.get(usize::from(device))?.hold.has_tracked() {
            return None;
        }
        if let Some(estimate) = &mut self.estimate {
            estimate.host_changed(u32::from(device), at_us);
        }
        Some(device)
    }

    pub fn take_role_restart_logs(&mut self) -> Vec<String> {
        std::mem::take(&mut self.role_restart_logs)
    }

    /// Notifications about the parts and the learning of the estimator are
    /// application logs, not motion-record rows.
    pub fn take_estimate_part_logs(&mut self) -> Vec<String> {
        let mut events = std::mem::take(&mut self.pending_part_events);
        let mut resumes = Vec::new();
        if let Some(estimate) = &mut self.estimate {
            events.extend(estimate.take_part_events());
            resumes = estimate.take_wrong_resumes();
        }
        let number = |dev| {
            self.devices
                .get(usize::try_from(dev).ok()?)
                .map(|device| device.name_number)
        };
        events
            .into_iter()
            .map(|event| super::estimate::part_log(event, number))
            .chain(
                resumes
                    .into_iter()
                    .map(|resume| super::estimate::wrong_resume_log(resume, number(resume.dev))),
            )
            .collect()
    }

    pub fn estimate_counts(&self) -> Option<super::estimate::Counts> {
        self.estimate.as_ref().map(|estimate| {
            let mut counts = estimate.counts();
            // Unlike the other counters, this one covers the whole run even
            // when estimation is switched off and on in the settings.
            counts.model_swaps = counts.model_swaps.saturating_add(self.replaced_model_swaps);
            counts
        })
    }

    /// Join bridge device identities to the current dongle slots after sending.
    #[cfg(any(windows, test))]
    pub(crate) fn estimating_slots(&self) -> impl Iterator<Item = u8> + '_ {
        self.estimate_slots(super::estimate::RuntimeEstimate::estimating)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn runaway_slots(&self) -> impl Iterator<Item = u8> + '_ {
        self.estimate_slots(super::estimate::RuntimeEstimate::runaway_active)
    }

    #[cfg(any(windows, test))]
    fn estimate_slots(
        &self,
        active: fn(&super::estimate::RuntimeEstimate, u32) -> bool,
    ) -> impl Iterator<Item = u8> + '_ {
        self.connections
            .iter()
            .filter_map(move |(label, connection)| {
                let device = connection.device?;
                let current = self.devices.get(usize::from(device))?;
                if current.last_tracker != TrackerLabel(*label)
                    || !active(self.estimate.as_ref()?, u32::from(device))
                {
                    return None;
                }
                // The decoder retains old endpoint hints after a slot is reused.
                // This map follows the current pairing/data binding, so an old
                // estimator cannot mark the new occupant of the same slot.
                self.tracker_slot_hint(TrackerLabel(*label))
                    .filter(|slot| self.long_loss_slots.get(slot) == Some(label))
            })
    }

    /// Configure the output origin before routing reports. The constructor
    /// retains the dongle origin for callers using the original transform API.
    pub fn with_body_origin(mut self, origin: BodyOrigin) -> Self {
        self.body_origin = origin;
        self
    }

    /// Configure linear prediction before routing reports.
    pub fn with_prediction(mut self, send_velocity: bool, extra_prediction_ms: u8) -> Self {
        self.send_velocity = send_velocity;
        self.extra_prediction_us = if extra_prediction_ms <= 50 {
            u64::from(extra_prediction_ms) * 1_000
        } else {
            0
        };
        self
    }

    /// Configure body-frame angular velocity before routing reports.
    pub fn with_angular_velocity(mut self, mode: AngularVelocity) -> Self {
        self.angular_velocity = mode;
        self
    }

    pub fn with_identify_wait_ms(mut self, wait_ms: u64) -> Self {
        self.identify_wait_us = wait_ms.saturating_mul(1_000);
        self
    }

    /// Refresh measured age immediately before sending, without adding prediction twice.
    pub fn update_pose_age(&self, pose: &mut BridgePose, received_us: u64, now_us: u64) {
        pose.age_us = self.pose_age_us(now_us.saturating_sub(received_us));
    }

    /// Remove configured prediction from a sent wire age, without changing the pose.
    pub fn measured_pose_age_us(&self, pose: &BridgePose) -> u64 {
        u64::from(pose.age_us).saturating_sub(self.extra_prediction_us)
    }

    fn pose_age_us(&self, age_us: u64) -> u32 {
        u32::try_from(age_us.saturating_add(self.extra_prediction_us)).unwrap_or(u32::MAX)
    }

    /// Configure persistent names before supplying live reports. Decoded-only replay
    /// and pipelines without a private name table use session-local names.
    pub fn with_tracker_names(
        mut self,
        names: TrackerNames,
        save: impl FnMut(&[u8]) -> io::Result<()> + 'static,
    ) -> Self {
        self.names = Some(PersistentNames {
            table: names,
            save: Box::new(save),
        });
        self
    }

    /// Read the private table without changing names or SteamVR device bindings.
    pub fn tracker_names(&self) -> Option<&TrackerNames> {
        self.names.as_ref().map(|names| &names.table)
    }

    /// The number of table rows and the number added during this run.
    pub fn tracker_name_counts(&self) -> (usize, usize) {
        self.names.as_ref().map_or((0, 0), |names| {
            (names.table.len(), names.table.added_this_run())
        })
    }

    pub fn take_tracker_name_save_notice(&mut self) -> bool {
        self.names
            .as_mut()
            .is_some_and(|names| names.table.take_save_notice())
    }

    pub fn take_identity_notice(&mut self) -> Option<IdentityNotice> {
        self.departure_notices
            .pop_front()
            .or_else(|| self.identity_notice.take())
    }

    pub fn report(&mut self, report: &RawReport, sending_us: u64) -> Vec<Packet> {
        self.report_with_sample(report, sending_us).0
    }

    /// Replaces both parts of the transform before the next pose is sent.
    pub fn set_calibration(&mut self, axis_map: AxisMap, calibration: Calibration) {
        let reapplied = self.calibration_present && self.mapping == (axis_map, calibration);
        self.set_recorded_calibration(axis_map, Some(calibration));
        // A completed calibration is a new learning epoch even when its fitted
        // numbers happen to equal the previous transform. Periodic snapshots
        // use set_recorded_calibration and do not repeatedly discard learning.
        if reapplied && let Some(estimate) = &mut self.estimate {
            estimate.reset_all(
                openut_space::estimate::Reason::Calibration,
                self.table.now_us(),
            );
        }
    }

    /// Retains the distinction between an absent transform and a fitted identity.
    pub fn set_recorded_calibration(
        &mut self,
        axis_map: AxisMap,
        calibration: Option<Calibration>,
    ) {
        let mapping = (axis_map, calibration.unwrap_or(Calibration::IDENTITY));
        let bits = |c: Calibration| {
            [
                c.yaw_rad,
                c.translation.x,
                c.translation.y,
                c.translation.z,
                c.scale,
            ]
            .map(f64::to_bits)
        };
        let changed = self.mapping.0 != mapping.0
            || bits(self.mapping.1) != bits(mapping.1)
            || self.calibration_present != calibration.is_some();
        // Copy even signed-zero changes exactly, as the pre-recording pipeline did.
        self.mapping = mapping;
        self.calibration_present = calibration.is_some();
        if changed && let Some(estimate) = &mut self.estimate {
            estimate.reset_all(
                openut_space::estimate::Reason::Calibration,
                self.table.now_us(),
            );
            estimate.calibrated(calibration.is_some(), self.table.now_us());
        }
        if changed && self.motion_recording && self.motion_space.is_none() {
            self.motion_space = Some(crate::motion_record::SpaceCause::Calibration);
        }
    }

    pub fn enable_motion_recording(&mut self) {
        self.motion_recording = true;
    }

    /// Called when a space event changes or invalidates the active mapping.
    pub fn mark_motion_space_change(&mut self) {
        if let Some(estimate) = &mut self.estimate {
            estimate.reset_all(
                openut_space::estimate::Reason::SpaceChange,
                self.table.now_us(),
            );
        }
        if self.motion_recording {
            self.motion_space = Some(crate::motion_record::SpaceCause::SpaceChange);
        }
    }

    pub fn motion_space(
        &self,
        t: u64,
        cause: crate::motion_record::SpaceCause,
    ) -> crate::motion_record::Space {
        use crate::motion_record::{BodyOrigin as Origin, Space};
        let origin_offset = match self.body_origin {
            BodyOrigin::ViveHub => openut_space::VIVE_HUB_BODY_ORIGIN_M,
            BodyOrigin::Dongle => Vec3::ZERO,
        };
        Space {
            t,
            cause,
            axis_map: self.mapping.0.to_string(),
            calibration: self.calibration_present.then(|| self.mapping.1.into()),
            body_rotation: self.body_rotation.to_string(),
            body_origin: match self.body_origin {
                BodyOrigin::ViveHub => Origin::ViveHub,
                BodyOrigin::Dongle => Origin::Dongle,
            },
            origin_offset: [origin_offset.x, origin_offset.y, origin_offset.z],
        }
    }

    /// Metadata is consumed only after all bridge send attempts for this input.
    pub fn take_motion_pose(&mut self) -> Option<crate::motion_record::Pose> {
        self.motion_pose.take()
    }

    /// Shutdown drains retain the live decoder's endpoint labels but do not
    /// route packets or mutate tracking state after the last bridge send.
    pub fn unrouted_motion_report(
        &mut self,
        report: &RawReport,
    ) -> Option<crate::motion_record::Pose> {
        match self.decoder.decode(&report.bytes) {
            DongleEvent::Pose { tracker, sample } => Some(crate::motion_record::Pose::from_sample(
                report.mono_us,
                tracker,
                None,
                &sample,
                None,
            )),
            _ => None,
        }
    }

    pub fn take_motion_space(&mut self, t: u64) -> Option<crate::motion_record::Space> {
        self.motion_space
            .take()
            .map(|cause| self.motion_space(t, cause))
    }

    /// Decodes once for the outgoing pose and an optional raw calibration sample.
    pub fn report_with_sample(
        &mut self,
        report: &RawReport,
        sending_us: u64,
    ) -> (Vec<Packet>, Option<(u32, TimedSample)>) {
        let event = self.decoder.decode(&report.bytes);
        let date = self
            .names
            .as_ref()
            .map(|_| LogTime(report.wall_ms).to_local(UtcOffset(0)).0);
        self.route_event(report.mono_us, sending_us, &event, date)
    }

    /// Accepts an event already decoded by `openut_dongle::replay`.
    pub fn apply_event(
        &mut self,
        received_us: u64,
        sending_us: u64,
        event: &DongleEvent,
    ) -> Vec<Packet> {
        self.apply_event_with_sample(received_us, sending_us, event)
            .0
    }

    /// Returns a sample only for a valid tracked pose routed to a bridge device.
    pub fn apply_event_with_sample(
        &mut self,
        received_us: u64,
        sending_us: u64,
        event: &DongleEvent,
    ) -> (Vec<Packet>, Option<(u32, TimedSample)>) {
        self.route_event(received_us, sending_us, event, None)
    }

    fn route_event(
        &mut self,
        received_us: u64,
        sending_us: u64,
        event: &DongleEvent,
        date: Option<LogDate>,
    ) -> (Vec<Packet>, Option<(u32, TimedSample)>) {
        self.tracker_button = None;
        self.tracker_motion = None;
        self.motion_pose = None;
        let changes = self.table.apply(received_us, event);
        // The monitor treats these notices as unpaired; bridge identity waits for
        // the dongle's actual unpair notice so tail reports keep this connection.
        let notice_label = match event {
            DongleEvent::Text {
                tracker,
                message: TrackerMessage::PowerOff | TrackerMessage::Reset,
            } => Some(*tracker),
            _ => None,
        };
        let changes: Vec<_> = changes
            .into_iter()
            .filter(|change| !(change.to == Link::Unpaired && Some(change.tracker) == notice_label))
            .collect();
        self.observe_link_changes(&changes);
        let departing_device = match event {
            DongleEvent::Text {
                tracker,
                message: TrackerMessage::PowerOff | TrackerMessage::Reset,
            } => self
                .connections
                .get(&tracker.0)
                .filter(|c| c.departing.is_none())
                .and_then(|c| c.device),
            _ => None,
        };
        self.expire_departures(false);
        self.observe_connection_event(event, date);
        self.observe_long_loss_event(event);
        let departing_pose = matches!(event, DongleEvent::Pose { tracker, .. }
            if self.connections.get(&tracker.0).is_some_and(|c| c.departing.is_some()));
        self.expire_departures(true);
        let previously_known = self.devices.len();
        let (mut pose, sample) = match event {
            DongleEvent::Pose { .. } if departing_pose => {
                self.stats.departing_poses = self.stats.departing_poses.saturating_add(1);
                (None, None)
            }
            DongleEvent::Pose { tracker, sample } => {
                let (pose, raw) = self
                    .pose(
                        *tracker,
                        sample,
                        sending_us.saturating_sub(received_us),
                        date,
                    )
                    .unzip();
                if let Some(pose) = &pose {
                    let device = &mut self.devices[usize::from(pose.device)];
                    device.last_pose_at = Duration::from_micros(self.table.now_us());
                    device.tracking_state = u8::try_from(sample.tracking_status).unwrap_or(u8::MAX);
                    self.tracker_button =
                        sample.power_button_pressed().map(|pressed| TrackerButton {
                            tracker: u32::from(pose.device),
                            at: Duration::from_micros(received_us),
                            pressed,
                        });
                }
                let raw_sample = pose.as_ref().zip(raw.flatten()).map(|(bridge_pose, pose)| {
                    (
                        u32::from(bridge_pose.device),
                        TimedSample {
                            at: Duration::from_micros(received_us),
                            pose,
                        },
                    )
                });
                self.tracker_motion = pose.as_ref().map(|pose| TrackerMotion {
                    tracker: u32::from(pose.device),
                    sample: raw_sample.map(|(_, sample)| sample),
                    rotation_only: matches!(sample.tracking_status, 3 | 4),
                    velocity_mps: {
                        let [x, y, z] = sample.velocity_m_s.map(f64::from);
                        Vec3::new(x, y, z)
                    },
                    angular_velocity_rps: {
                        let [x, y, z] = sample.angular_velocity_rad_s.map(f64::from);
                        Vec3::new(x, y, z)
                    },
                });
                let sample = raw_sample.filter(|_| sample.tracking_status == 2);
                (pose, sample)
            }
            DongleEvent::Malformed { .. } => {
                self.stats.malformed_reports = self.stats.malformed_reports.saturating_add(1);
                (None, None)
            }
            _ => (None, None),
        };

        if let Some(pose) = &mut pose
            && let DongleEvent::Pose { sample, .. } = event
        {
            if let Some(estimate) = &mut self.estimate {
                estimate.prepare(received_us, sample.tracking_status, pose);
                for restart in estimate.take_role_restarts() {
                    let number = self
                        .devices
                        .get(usize::from(pose.device))
                        .map(|device| device.name_number);
                    let repeated = self.repeated_starts.contains(&pose.device);
                    self.role_restart_logs
                        .push(super::estimate::role_restart_log(restart, number, repeated));
                }
            } else {
                let device = &mut self.devices[usize::from(pose.device)];
                if sample.tracking_status == 2 {
                    device.switched_hold = None;
                } else if matches!(sample.tracking_status, 3 | 4)
                    && pose.state != TrackingState::Invalid
                    && let Some(position) = device.switched_hold
                {
                    pose.position = position;
                    pose.state = TrackingState::RotationOnly;
                    pose.velocity = [0.0; 3];
                }
            }
        }

        if self.motion_recording
            && let DongleEvent::Pose { tracker, sample } = event
        {
            // Output is filled by the runtime only after its bridge call.
            self.motion_pose = Some(crate::motion_record::Pose::from_sample(
                received_us,
                *tracker,
                pose.as_ref().map(|pose| pose.device),
                sample,
                None,
            ));
        }
        let list = self.device_list(self.devices.len() != previously_known);
        let invalid = departing_device.map(|device| {
            self.packet(Payload::Pose(BridgePose {
                device,
                state: TrackingState::Invalid,
                age_us: 0,
                position: [0.0; 3],
                rotation: [1.0, 0.0, 0.0, 0.0],
                velocity: [0.0; 3],
                angular_velocity: [0.0; 3],
            }))
        });
        let pose = pose.map(|pose| self.packet(Payload::Pose(pose)));
        (
            list.into_iter().chain(invalid).chain(pose).collect(),
            sample,
        )
    }

    /// A redacted record can still identify an incoming tracker report.
    pub fn receive_omitted(&mut self, at_us: u64, label: TrackerLabel) -> Vec<Packet> {
        self.tracker_button = None;
        self.tracker_motion = None;
        self.motion_pose = None;
        let changes = self.table.receive_omitted(at_us, label);
        self.observe_link_changes(&changes);
        self.expire_departures(false);
        if let Some(connection) = self.connections.get_mut(&label.0) {
            connection.last_report_us = self.table.now_us();
        }
        self.expire_departures(true);
        self.device_list(false).into_iter().collect()
    }

    pub fn advance_to(&mut self, now_us: u64) -> Vec<Packet> {
        self.tracker_button = None;
        self.tracker_motion = None;
        self.motion_pose = None;
        let changes = self.table.advance(now_us);
        self.observe_link_changes(&changes);
        self.expire_departures(true);
        for detector in self.long_losses.values_mut() {
            self.long_loss_logs
                .extend(detector.advance_to(self.table.now_us() / 1_000));
        }
        self.device_list(false).into_iter().collect()
    }

    pub fn stats(&self) -> PipelineStats {
        self.stats
    }

    /// Consumes at most one value per report. Battery-bearing poses do not imply a release.
    pub fn take_tracker_button(&mut self) -> Option<TrackerButton> {
        self.tracker_button.take()
    }

    pub fn take_tracker_motion(&mut self) -> Option<TrackerMotion> {
        self.tracker_motion.take()
    }

    /// Returns true once per run, after the first pose rejected due to device capacity.
    pub fn take_routing_capacity_notice(&mut self) -> bool {
        self.stats.routing_capacity_poses > 0
            && !std::mem::replace(&mut self.routing_capacity_notice_taken, true)
    }

    /// Maps bridge indices to the actual numeric OpenUT serial suffix. Letter
    /// fallbacks are deliberately absent; their display number is not a serial.
    pub fn tracker_name_numbers(&self) -> Vec<(u32, u32)> {
        self.devices
            .iter()
            .enumerate()
            .filter_map(|(index, device)| {
                let number = u32::try_from(device.numeric_name?).ok()?;
                Some((index as u32, number))
            })
            .collect()
    }

    pub fn device_count(&self) -> usize {
        self.devices.len()
    }

    /// Returns an endpoint-derived slot estimate for a tracker decoded by this pipeline.
    pub fn tracker_slot_hint(&self, tracker: TrackerLabel) -> Option<u8> {
        self.decoder
            .slot_hint(tracker)
            .filter(|&slot| slot < DONGLE_SLOT_COUNT)
    }

    pub fn status(&self) -> Vec<TrackerStatus> {
        self.table
            .views()
            .map(|view| TrackerStatus {
                label: view.label,
                link: view.link,
                receiving_data: view.receiving_data,
                slot: self.tracker_slot_hint(view.label),
                tracking_status: view.tracking_status,
                pose_rate_hz: view.pose_rate_hz,
            })
            .collect()
    }

    /// Transient dashboard join facts for every tracker routed during this run.
    /// The caller supplies motion from the raw-pose observer on the same clock.
    pub fn calibration_devices(&self) -> Vec<TrackerDevice> {
        self.devices
            .iter()
            .enumerate()
            .map(|(device, tracker)| TrackerDevice {
                device: device as u32,
                serial: tracker.serial.as_ref().map(TrackerSerial::to_serial),
                slot: self
                    .bound_connection(device as u8)
                    .and_then(|_| self.tracker_slot_hint(tracker.last_tracker)),
                name_number: tracker.name_number,
                connected: self.bound_connection(device as u8).is_some(),
                last_pose_at: tracker.last_pose_at,
                tracking_state: tracker.tracking_state,
                moving: false,
            })
            .collect()
    }

    fn observe_link_changes(&mut self, changes: &[Transition]) {
        for change in changes {
            match change.to {
                Link::Unpaired => self.end_connection(change.tracker),
                Link::Silent => {
                    if let Some(device) = self
                        .connections
                        .get(&change.tracker.0)
                        .and_then(|c| c.device)
                    {
                        self.devices[usize::from(device)].last_bridge_state =
                            TrackingState::Invalid;
                    }
                }
                _ => {}
            }
        }
    }

    fn end_connection(&mut self, tracker: TrackerLabel) {
        self.end_long_loss(tracker, LongLossEnd::Disconnected);
        if let Some(device) = self.connections.remove(&tracker.0).and_then(|c| c.device) {
            self.rotation_only_logs
                .extend(self.devices[usize::from(device)].reset_pose());
            if let Some(estimate) = &mut self.estimate {
                estimate.disconnect_tracker(u32::from(device), self.table.now_us());
            }
        }
    }

    /// Runtime role evidence is used only in passive diagnostic records.
    pub fn set_long_loss_host_slot(&mut self, host: Option<u8>) {
        self.long_loss_host_slot = host.filter(|slot| *slot < DONGLE_SLOT_COUNT);
        if let Some(host) = self.long_loss_host_slot {
            for (label, detector) in &mut self.long_losses {
                if let Some(slot) = self
                    .decoder
                    .slot_hint(TrackerLabel(*label))
                    .filter(|slot| *slot < DONGLE_SLOT_COUNT)
                {
                    detector.set_role(if slot == host {
                        LongLossRole::Host
                    } else {
                        LongLossRole::Client
                    });
                }
            }
        }
    }

    pub fn long_loss_excluded(&self) -> bool {
        self.long_loss_excluded
    }

    /// Excludes setup from every loss timer, including trackers that connect later.
    pub fn set_long_loss_excluded(&mut self, at_ms: u64, excluded: bool) {
        self.long_loss_excluded = excluded;
        for detector in self.long_losses.values_mut() {
            self.long_loss_logs
                .extend(detector.set_excluded(at_ms, excluded));
        }
    }

    pub fn take_long_loss_logs(&mut self) -> Vec<LongLossRecord> {
        std::mem::take(&mut self.long_loss_logs)
    }

    /// Close active records before the runtime loses its connection context.
    pub fn finish_long_losses(&mut self, at_ms: u64, reason: LongLossEnd) {
        for detector in self.long_losses.values_mut() {
            self.long_loss_logs.extend(detector.finish(at_ms, reason));
        }
        self.long_losses.clear();
        self.long_loss_slots.clear();
    }

    /// Records of losses through state 3 that ended since the last call.
    pub fn take_rotation_only_logs(&mut self) -> Vec<RotationOnlyRecord> {
        std::mem::take(&mut self.rotation_only_logs)
    }

    /// Ends the records of losses still open when the runtime stops.
    pub fn finish_rotation_only_losses(&mut self, reason: LongLossEnd) {
        self.rotation_only_logs.extend(
            self.devices
                .iter_mut()
                .filter_map(|device| device.end_rotation_only_loss(reason)),
        );
    }

    fn end_long_loss(&mut self, tracker: TrackerLabel, reason: LongLossEnd) {
        if let Some(mut detector) = self.long_losses.remove(&tracker.0) {
            self.long_loss_logs
                .extend(detector.finish(self.table.now_us() / 1_000, reason));
        }
        self.long_loss_slots.retain(|_, label| *label != tracker.0);
    }

    fn observe_long_loss_event(&mut self, event: &DongleEvent) {
        let tracker = match event {
            DongleEvent::Pair { tracker, .. }
            | DongleEvent::Pose { tracker, .. }
            | DongleEvent::Text { tracker, .. } => *tracker,
            _ => return,
        };
        let slot = self.tracker_slot_hint(tracker);
        if let DongleEvent::Pair { unpaired, .. } = event {
            if !unpaired {
                if let Some(previous) = slot
                    .and_then(|slot| self.long_loss_slots.get(&slot))
                    .copied()
                    && previous != tracker.0
                {
                    self.end_long_loss(TrackerLabel(previous), LongLossEnd::Disconnected);
                }
                self.end_long_loss(tracker, LongLossEnd::Disconnected);
                if let Some(slot) = slot {
                    self.long_loss_slots.insert(slot, tracker.0);
                }
            } else {
                // A delayed unpair belongs only to its own endpoint, not a new occupant.
                self.end_long_loss(tracker, LongLossEnd::Disconnected);
            }
            return;
        }
        if matches!(
            event,
            DongleEvent::Text {
                message: TrackerMessage::PowerOff | TrackerMessage::Reset,
                ..
            }
        ) {
            return;
        }
        if let Some(slot) = slot {
            // Match TrackerEvents: data may attach an empty slot, but only an
            // explicit pairing notice can replace an existing endpoint.
            if self
                .long_loss_slots
                .get(&slot)
                .is_some_and(|label| *label != tracker.0)
            {
                return;
            }
            self.long_loss_slots.insert(slot, tracker.0);
        }
        let at_ms = self.table.now_us() / 1_000;
        match event {
            DongleEvent::Pose { sample, .. } => {
                let role = self
                    .tracker_slot_hint(tracker)
                    .zip(self.long_loss_host_slot)
                    .map(|(slot, host)| {
                        if slot == host {
                            LongLossRole::Host
                        } else {
                            LongLossRole::Client
                        }
                    })
                    .or_else(|| {
                        self.table
                            .views()
                            .find(|view| view.label == tracker)
                            .and_then(|view| view.is_host)
                            .map(|host| {
                                if host {
                                    LongLossRole::Host
                                } else {
                                    LongLossRole::Client
                                }
                            })
                    })
                    .unwrap_or(LongLossRole::Unknown);
                let [w, x, y, z] = sample.rotation_wxyz.map(f64::from);
                let [px, py, pz] = sample.position_m.map(f64::from);
                let detector = self.long_losses.entry(tracker.0).or_insert_with(|| {
                    let mut detector = LongLossDetector::new(tracker);
                    detector.set_excluded(at_ms, self.long_loss_excluded);
                    detector
                });
                self.long_loss_logs.extend(detector.observe_pose(
                    at_ms,
                    sample.tracking_status,
                    Quat::new(w, x, y, z),
                    Vec3::new(px, py, pz),
                    role,
                ));
            }
            DongleEvent::Text {
                message: TrackerMessage::TrackerStatus { subject, code },
                ..
            } => {
                let own = *subject == openut_dongle::decode::TrackerStatusSubject::ThisTracker;
                if let Some(detector) = self.long_losses.get_mut(&tracker.0) {
                    self.long_loss_logs
                        .extend(detector.observe_status(at_ms, own, *code));
                }
                if own
                    && *code == STANDBY_CODE
                    && let Some(device) = self.connections.get(&tracker.0).and_then(|c| c.device)
                {
                    self.rotation_only_logs.extend(
                        self.devices[usize::from(device)]
                            .end_rotation_only_loss(LongLossEnd::Standby),
                    );
                }
            }
            _ => {}
        }
    }

    fn observe_connection_event(&mut self, event: &DongleEvent, date: Option<LogDate>) {
        let now_us = self.table.now_us();
        match event {
            DongleEvent::Pair {
                tracker,
                unpaired: false,
            } => {
                self.end_connection(*tracker);
                self.connections.insert(
                    tracker.0,
                    Connection::new(Identification::Waiting { since_us: now_us }, now_us),
                );
                self.touch_known_name(*tracker, date);
            }
            DongleEvent::Pair {
                tracker,
                unpaired: true,
            } => self.end_connection(*tracker),
            DongleEvent::Text {
                tracker,
                message: TrackerMessage::PowerOff | TrackerMessage::Reset,
            } => {
                if let Some(connection) = self.connections.get_mut(&tracker.0) {
                    connection.last_report_us = now_us;
                    if connection.departing.is_none() {
                        connection.departing = Some(Departure {
                            since_us: now_us,
                            different_serial_noted: false,
                        });
                        if let Some(device) = connection.device.take() {
                            self.rotation_only_logs
                                .extend(self.devices[usize::from(device)].reset_pose());
                            if let Some(estimate) = &mut self.estimate {
                                estimate.disconnect_tracker(u32::from(device), self.table.now_us());
                            }
                        }
                    }
                }
            }
            DongleEvent::Pose { tracker, .. } | DongleEvent::Text { tracker, .. } => {
                let connection = self
                    .connections
                    .entry(tracker.0)
                    .or_insert_with(|| Connection::new(Identification::Unavailable, now_us));
                connection.last_report_us = now_us;
                if connection.departing.is_some() {
                    if let DongleEvent::Text {
                        message:
                            TrackerMessage::DeviceInfo {
                                field: DeviceInfoField::Nads,
                                value,
                            },
                        ..
                    } = event
                        && let Some(serial) = TrackerSerial::new(value.expose())
                        && connection
                            .identification
                            .serial()
                            .is_some_and(|previous| previous != &serial)
                        && let Some(departure) = connection.departing.as_mut()
                        && !std::mem::replace(&mut departure.different_serial_noted, true)
                    {
                        self.departure_notices.push_back(
                            IdentityNotice::DepartingIdentityIgnored { label: *tracker },
                        );
                    }
                    return;
                }
                if let DongleEvent::Text { message, .. } = event {
                    if let TrackerMessage::DeviceInfo {
                        field: DeviceInfoField::Nads,
                        value,
                    } = message
                        && let Some(serial) = TrackerSerial::new(value.expose())
                    {
                        self.learn_serial(*tracker, serial, date);
                    } else {
                        self.touch_known_name(*tracker, date);
                    }
                }
            }
            DongleEvent::OtherTrackerData { tracker, .. } => {
                if let Some(connection) = self.connections.get_mut(&tracker.0) {
                    connection.last_report_us = now_us;
                }
                self.touch_known_name(*tracker, date);
            }
            _ => {}
        }
    }

    fn expire_departures(&mut self, include_boundary: bool) {
        let now_us = self.table.now_us();
        let expired: Vec<_> = self
            .connections
            .iter()
            .filter_map(|(&label, connection)| {
                let departure = connection.departing.as_ref()?;
                let deadline = departure.since_us.saturating_add(DEPART_HOLD_US);
                (now_us > deadline || (include_boundary && now_us == deadline)).then_some((
                    TrackerLabel(label),
                    deadline.saturating_sub(connection.last_report_us) <= DEPART_LIVE_US,
                ))
            })
            .collect();
        for (label, live) in expired {
            if live {
                if let Some(connection) = self.connections.get_mut(&label.0) {
                    connection.departing = None;
                }
                self.departure_notices
                    .push_back(IdentityNotice::DepartingCancelled { label });
            } else {
                self.end_connection(label);
                self.departure_notices
                    .push_back(IdentityNotice::DepartingEnded { label });
            }
        }
    }

    fn learn_serial(
        &mut self,
        tracker: TrackerLabel,
        serial: TrackerSerial,
        date: Option<LogDate>,
    ) {
        let Some(connection) = self.connections.get(&tracker.0) else {
            return;
        };
        match connection.identification.serial() {
            Some(previous) if previous == &serial => return,
            Some(_) => {
                // The pairing notice was missed: do not route this tracker to the old device.
                self.end_connection(tracker);
                self.connections.insert(
                    tracker.0,
                    Connection::new(Identification::Known(serial), self.table.now_us()),
                );
                self.touch_known_name(tracker, date);
                return;
            }
            None => {}
        }
        let Some(connection) = self.connections.get_mut(&tracker.0) else {
            return;
        };
        connection.identification = Identification::Known(serial.clone());
        let Some(device) = connection.device else {
            self.touch_known_name(tracker, date);
            return;
        };
        let index = usize::from(device);
        let another_device_owns_serial = self
            .devices
            .iter()
            .enumerate()
            .any(|(other, device)| other != index && device.serial.as_ref() == Some(&serial));
        let current = &mut self.devices[index];
        if another_device_owns_serial {
            // Do not create a SteamVR device for an already identified tracker.
            // Leave this row disconnected and let the next pose select the serial's device.
            connection.device = None;
            let owner = current
                .numeric_name
                .filter(|&number| connection.preferred_number == Some(number))
                .and_then(|number| self.names.as_ref()?.table.serial_for_number(number))
                .filter(|&owner| owner != &serial)
                .cloned();
            current.reservation = DeviceReservation::Vacated(owner);
            self.rotation_only_logs.extend(current.reset_pose());
        }
        if let Some(date) = date
            && let Some(names) = &mut self.names
            && let Some(identifier) = self.decoder.tracker_identifier(tracker)
            && let Some(number) =
                names
                    .table
                    .learn_late_serial(identifier, &serial, date, &mut names.save)
        {
            connection.preferred_number = Some(number);
            connection.name_checked_on = Some(date);
            if !another_device_owns_serial
                && let Some(current) = current.numeric_name.filter(|&current| current != number)
            {
                self.identity_notice = Some(IdentityNotice::SessionName {
                    current,
                    next: Some(number),
                });
            }
        }
        if !another_device_owns_serial && current.serial.is_none() {
            current.serial = Some(serial);
        }
        if another_device_owns_serial && let Some(estimate) = &mut self.estimate {
            estimate.reset_tracker(u32::from(device), self.table.now_us());
        }
    }

    fn bound_connection(&self, index: u8) -> Option<&Connection> {
        let tracker = self.devices[usize::from(index)].last_tracker;
        self.connections
            .get(&tracker.0)
            .filter(|c| c.device == Some(index))
    }

    fn device_is_free(&self, device: u8) -> bool {
        self.bound_connection(device).is_none_or(|connection| {
            self.table
                .now_us()
                .saturating_sub(connection.last_report_us)
                >= REBIND_QUIET_US
        })
    }

    fn pose(
        &mut self,
        tracker: TrackerLabel,
        sample: &PoseSample,
        age_us: u64,
        date: Option<LogDate>,
    ) -> Option<(BridgePose, Option<Pose>)> {
        let device = self.device(tracker, date)?;
        let mut pose = BridgePose {
            device,
            state: TrackingState::Invalid,
            age_us: self.pose_age_us(age_us),
            position: [0.0; 3],
            rotation: [1.0, 0.0, 0.0, 0.0],
            velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
        };
        let mut raw_sample = None;
        let hold = &mut self.devices[usize::from(device)].hold;
        hold.observe_report(self.table.now_us(), sample.tracking_status);
        if matches!(sample.tracking_status, 2..=4) {
            if let Some(raw) = raw_pose(sample) {
                raw_sample = Some(raw);
                // Held positions and linked orientations stay in dongle
                // coordinates so a changed calibration also applies to the
                // next rotation-only pose.
                let held = hold.apply(sample.tracking_status, raw);
                self.rotation_only_logs
                    .extend(hold.take_returned_loss().map(|loss| RotationOnlyRecord {
                        tracker,
                        loss,
                        end: LongLossEnd::Recovered,
                    }));
                match held {
                    HeldPose::Tracked(value) | HeldPose::RotationOnly(value) => {
                        let (map, calibration) = self.mapping;
                        let rotation = value.rotation;
                        let mut value = calibration.apply(Pose {
                            position: map.apply_position(value.position),
                            rotation: self
                                .body_rotation
                                .apply_rotation(map.apply_rotation(value.rotation)),
                        });
                        value.position = value.position
                            + self.body_origin.displacement(map, calibration, rotation);
                        pose.state = if matches!(held, HeldPose::Tracked(_)) {
                            TrackingState::Tracked
                        } else {
                            TrackingState::RotationOnly
                        };
                        pose.position = [
                            value.position.x as f32,
                            value.position.y as f32,
                            value.position.z as f32,
                        ];
                        pose.rotation = [
                            value.rotation.w as f32,
                            value.rotation.x as f32,
                            value.rotation.y as f32,
                            value.rotation.z as f32,
                        ];
                        if self.angular_velocity != AngularVelocity::Off {
                            let [x, y, z] = sample.angular_velocity_rad_s.map(f64::from);
                            let body_angular = Vec3::new(x, y, z);
                            let angular = match self.angular_velocity {
                                AngularVelocity::Body => {
                                    body_angular_velocity(map, calibration, rotation, body_angular)
                                }
                                AngularVelocity::Local => {
                                    local_angular_velocity(map, self.body_rotation, body_angular)
                                }
                                AngularVelocity::Off => Vec3::ZERO,
                            };
                            // These orthogonal transforms preserve speed. Check the raw
                            // norm so roundoff cannot reject an exact 20 rad/s sample.
                            if [x, y, z].into_iter().all(f64::is_finite)
                                && body_angular.norm() <= MAX_ANGULAR_VELOCITY_RAD_S
                                && [angular.x, angular.y, angular.z]
                                    .into_iter()
                                    .all(f64::is_finite)
                            {
                                pose.angular_velocity =
                                    [angular.x as f32, angular.y as f32, angular.z as f32];
                            } else {
                                self.stats.zeroed_angular_velocity_samples =
                                    self.stats.zeroed_angular_velocity_samples.saturating_add(1);
                            }
                        }
                    }
                    HeldPose::Invalid => {}
                }
            } else {
                self.stats.invalid_pose_samples = self.stats.invalid_pose_samples.saturating_add(1);
            }
        }
        if self.send_velocity
            && pose.state == TrackingState::Tracked
            && self.devices[usize::from(device)].last_bridge_state == TrackingState::Tracked
        {
            let [x, y, z] = sample.velocity_m_s.map(f64::from);
            let (map, calibration) = self.mapping;
            let velocity = calibration.apply_velocity(map.apply_position(Vec3::new(x, y, z)));
            if [velocity.x, velocity.y, velocity.z]
                .into_iter()
                .all(f64::is_finite)
                && velocity.norm() <= MAX_VELOCITY_M_S
            {
                let [x, y, z] = sample.angular_velocity_rad_s.map(f64::from);
                let angular = Vec3::new(x, y, z);
                // This is independent of the angular output option and its
                // counters. Invalid rates omit only this origin correction.
                let origin_velocity = raw_sample
                    .filter(|_| {
                        [x, y, z].into_iter().all(f64::is_finite)
                            && angular.norm() <= MAX_ANGULAR_VELOCITY_RAD_S
                    })
                    .map_or(Vec3::ZERO, |raw| {
                        self.body_origin
                            .velocity(map, calibration, raw.rotation, angular)
                    });
                let velocity = velocity + origin_velocity;
                pose.velocity = [velocity.x as f32, velocity.y as f32, velocity.z as f32];
            } else {
                self.stats.zeroed_velocity_samples =
                    self.stats.zeroed_velocity_samples.saturating_add(1);
            }
        }
        self.devices[usize::from(device)].last_bridge_state = pose.state;
        self.stats.poses = self.stats.poses.saturating_add(1);
        Some((pose, raw_sample))
    }

    fn device(&mut self, tracker: TrackerLabel, date: Option<LogDate>) -> Option<u8> {
        let connection = self.connections.get_mut(&tracker.0)?;
        if connection.departing.is_some() {
            return None;
        }
        if let Some(device) = connection.device {
            if let Some(date) = date
                && connection.name_checked_on != Some(date)
                && let Some(number) = connection.preferred_number
                && let Some(names) = &mut self.names
            {
                connection.name_checked_on = Some(date);
                names.table.observe_number(number, date, &mut names.save);
            }
            return Some(device);
        }
        if let Identification::Waiting { since_us } = connection.identification {
            if self.table.now_us().saturating_sub(since_us) < self.identify_wait_us {
                self.stats.identify_wait_poses = self.stats.identify_wait_poses.saturating_add(1);
                return None;
            }
            connection.identification = Identification::Unavailable;
        }

        let serial = connection.identification.serial().cloned();
        let serial_device = serial.as_ref().and_then(|serial| {
            self.devices
                .iter()
                .position(|device| device.serial.as_ref() == Some(serial))
                .map(|index| index as u8)
        });
        if serial_device.is_some_and(|index| !self.device_is_free(index)) {
            let connection = self.connections.get_mut(&tracker.0)?;
            if !std::mem::replace(&mut connection.duplicate_noted, true) {
                self.observe_preferred_name(tracker, serial.as_ref(), date);
                self.identity_notice = Some(IdentityNotice::Duplicate);
            }
            return None;
        }
        let identifier = self.decoder.tracker_identifier(tracker);
        let known_number = self
            .names
            .as_ref()
            .zip(identifier)
            .and_then(|(names, id)| names.table.find_number(id, serial.as_ref()));
        let candidate = serial_device.or_else(|| self.name_device(tracker, known_number));
        let full = self.devices.len() == MAX_DEVICES;
        if full && !candidate.is_some_and(|device| self.can_bind(device, serial.as_ref())) {
            self.touch_known_name(tracker, date);
            self.stats.routing_capacity_poses = self.stats.routing_capacity_poses.saturating_add(1);
            return None;
        }

        let preferred = if full && known_number.is_none() && serial_device.is_none() {
            // A full roster can still reuse its existing arrival-order device.
            None
        } else {
            self.observe_preferred_name(tracker, serial.as_ref(), date)
        };
        let candidate = serial_device.or_else(|| self.name_device(tracker, preferred));
        let device = if let Some(device) =
            candidate.filter(|&device| self.can_bind(device, serial.as_ref()))
        {
            let previous = self.devices[usize::from(device)].last_tracker;
            if previous != tracker {
                if self.bound_connection(device).is_some() {
                    self.end_connection(previous);
                }
                self.identity_notice = Some(IdentityNotice::Rebound {
                    number: self.devices[usize::from(device)].name_number,
                });
            }
            let entry = &mut self.devices[usize::from(device)];
            self.rotation_only_logs.extend(entry.reset_pose());
            entry.last_tracker = tracker;
            entry.reservation = DeviceReservation::Available;
            if entry.serial.is_none() {
                entry.serial = serial;
            }
            device
        } else {
            if full {
                self.stats.routing_capacity_poses =
                    self.stats.routing_capacity_poses.saturating_add(1);
                return None;
            }
            let mut assigned = preferred;
            if candidate.is_some() && preferred.is_some() {
                assigned = self
                    .names
                    .as_mut()
                    .and_then(|names| names.table.reserve_ephemeral(&mut names.save));
                if let Some(current) = assigned {
                    let next = preferred.filter(|&number| {
                        serial.is_some()
                            && self
                                .names
                                .as_ref()
                                .zip(identifier)
                                .is_some_and(|(names, id)| {
                                    names.table.find_number(id, None) == Some(number)
                                })
                    });
                    self.identity_notice = Some(IdentityNotice::SessionName { current, next });
                }
            }
            self.add_device(tracker, serial, assigned)
        };
        let connection = self.connections.get_mut(&tracker.0)?;
        connection.device = Some(device);
        if let Some(estimate) = &mut self.estimate {
            estimate.reset_tracker(u32::from(device), self.table.now_us());
        }
        connection.preferred_number = preferred;
        connection.name_checked_on = date;
        Some(device)
    }

    fn name_device(&self, tracker: TrackerLabel, preferred: Option<u64>) -> Option<u8> {
        self.devices
            .iter()
            .rposition(|device| match preferred {
                Some(number) => device.numeric_name == Some(number),
                None => device.numeric_name.is_none() && device.last_tracker == tracker,
            })
            .map(|index| index as u8)
    }

    fn can_bind(&self, device: u8, serial: Option<&TrackerSerial>) -> bool {
        let entry = &self.devices[usize::from(device)];
        entry.reservation.allows(serial)
            && self.device_is_free(device)
            && entry
                .serial
                .as_ref()
                .is_none_or(|held| Some(held) == serial)
    }

    fn add_device(
        &mut self,
        tracker: TrackerLabel,
        serial: Option<TrackerSerial>,
        number: Option<u64>,
    ) -> u8 {
        let index = self.devices.len() as u8;
        let name = if let Some(number) = number {
            format!("OpenUT-tracker-{number}")
        } else {
            // A reused label can now refer to more than one device during a run.
            // Prefer the old fallback spelling when that name is still free.
            std::iter::once(tracker.0)
                .filter(char::is_ascii_uppercase)
                .chain('A'..='Z')
                .map(|letter| format!("OpenUT-tracker-{letter}"))
                .find(|name| self.devices.iter().all(|device| device.name != *name))
                .unwrap_or_else(|| format!("OpenUT-tracker-{}", char::from(b'A' + index)))
        };
        self.devices.push(Device {
            last_tracker: tracker,
            serial,
            reservation: DeviceReservation::Available,
            name,
            numeric_name: number,
            hold: PoseHold::default(),
            name_number: number.unwrap_or(u64::from(index) + 1),
            last_pose_at: Duration::ZERO,
            tracking_state: 0,
            last_bridge_state: TrackingState::Invalid,
            last_delivered: None,
            switched_hold: None,
        });
        index
    }

    fn observe_preferred_name(
        &mut self,
        tracker: TrackerLabel,
        serial: Option<&TrackerSerial>,
        date: Option<LogDate>,
    ) -> Option<u64> {
        let names = self.names.as_mut()?;
        let id = self.decoder.tracker_identifier(tracker)?;
        let date = date?;
        if let Some(serial) = serial {
            names
                .table
                .observe_serial(id, serial, date, &mut names.save)
        } else {
            names.table.observe(id, date, &mut names.save)
        }
    }

    fn touch_known_name(&mut self, tracker: TrackerLabel, date: Option<LogDate>) {
        if let Some(date) = date
            && let Some(names) = &mut self.names
            && let Some(identifier) = self.decoder.tracker_identifier(tracker)
        {
            let connection = self.connections.get(&tracker.0);
            let number = if let Some(connection) =
                connection.filter(|connection| connection.device.is_some())
            {
                connection.preferred_number
            } else {
                let serial = connection.and_then(|connection| connection.identification.serial());
                names.table.find_number(identifier, serial)
            };
            if let Some(number) = number {
                names.table.observe_number(number, date, &mut names.save);
            }
        }
    }

    fn device_list(&mut self, grew: bool) -> Option<Packet> {
        let now = self.table.now_us();
        let elapsed = now.saturating_sub(self.last_list_tick_us);
        let passed_ticks = elapsed / DEVICE_LIST_INTERVAL_US;
        if !grew && passed_ticks == 0 {
            return None;
        }
        // Skip missed ticks without sending a burst of redundant lists.
        self.last_list_tick_us += passed_ticks * DEVICE_LIST_INTERVAL_US;
        self.stats.device_lists = self.stats.device_lists.saturating_add(1);
        let entries = self
            .devices
            .iter()
            .enumerate()
            .map(|(id, device)| DeviceEntry {
                device: id as u8,
                name: device.name.clone(),
            })
            .collect();
        Some(self.packet(Payload::DeviceList(entries)))
    }

    fn packet(&mut self, payload: Payload) -> Packet {
        let seq = self.seq;
        self.seq = self.seq.wrapping_add(1);
        Packet {
            session: self.session.get(),
            seq,
            payload,
        }
    }
}

fn raw_pose(sample: &PoseSample) -> Option<Pose> {
    let [w, x, y, z] = sample.rotation_wxyz.map(f64::from);
    let rotation = Quat::new(w, x, y, z).normalized()?;
    let position = if sample.tracking_status == 2 {
        let [x, y, z] = sample.position_m.map(f64::from);
        if ![x, y, z].into_iter().all(f64::is_finite) {
            return None;
        }
        Vec3::new(x, y, z)
    } else {
        // A rotation-only report uses the last tracked position instead.
        Vec3::ZERO
    };
    Some(Pose { position, rotation })
}

pub(super) fn safe_label(label: TrackerLabel) -> char {
    if label.0.is_ascii_uppercase() {
        label.0
    } else {
        '?'
    }
}

#[cfg(test)]
mod estimate_feed_tests {
    use super::*;
    #[test]
    fn shared_client_updates_are_accepted_without_estimation_or_waiting() {
        let mut pipeline = Pipeline::new(
            NonZeroU32::MIN,
            0,
            AxisMap::IDENTITY,
            BodyRotation::IDENTITY,
        );
        pipeline.observe_reference_update(crate::steamvr::client::ReferenceUpdate::Reset {
            at_us: 50,
            reason: crate::steamvr::client::ReferenceReset::Disconnected,
        });
        pipeline.observe_reference_update(crate::steamvr::client::ReferenceUpdate::Snapshot(
            crate::motion_record::Vr { t: 60, dev: vec![] },
        ));
        assert!(pipeline.estimate_counts().is_none());
    }
}

#[cfg(test)]
mod experimental_mode_tests {
    use super::*;
    use crate::config::{EstimateGate, EstimateMethod, EstimateMode};
    use crate::motion_record::{DeviceClass, Vr, VrDevice};
    use openut_dongle::{decode::PoseSample, record::TrackerLabel};

    fn feed(pipeline: &mut Pipeline, at: u64, x: f32) {
        feed_body(pipeline, at, x, 1.7, 0.0, 2);
    }

    fn feed_body(
        pipeline: &mut Pipeline,
        at: u64,
        x: f32,
        hmd_height: f32,
        yaw_deg: f32,
        tracking_status: i8,
    ) {
        let (sin, cos) = (yaw_deg.to_radians() * 0.5).sin_cos();
        pipeline.observe_vr_references(Vr {
            t: at,
            dev: vec![
                VrDevice::new(0, DeviceClass::Hmd, None, true, true, 200)
                    .with_pose([0.0, hmd_height, 0.0], [1.0, 0.0, 0.0, 0.0]),
            ],
        });
        pipeline.apply_event(
            at,
            at,
            &DongleEvent::Pose {
                tracker: TrackerLabel('A'),
                sample: PoseSample {
                    sequence: 0,
                    buttons_raw: 0,
                    position_m: [x, 1.0, 0.0],
                    rotation_wxyz: [cos, 0.0, sin, 0.0],
                    velocity_m_s: [0.0; 3],
                    angular_velocity_rad_s: [0.0; 3],
                    unknown_34_35: [0; 2],
                    tracking_status,
                    tracking_flags: 0,
                    extra: vec![],
                },
            },
        );
        pipeline.learn_estimate_after_send();
    }

    #[test]
    fn model_swaps_match_the_recorded_events_and_survive_the_settings_switch() {
        use openut_space::estimate::{Event, EventKind, ModelSwapCounter, ReferenceId};

        let mut config = RunConfig::default();
        config.bridge.identify_wait_ms = 0;
        config.body_origin = BodyOrigin::Dongle;
        config.body_rotation = BodyRotation::IDENTITY;
        config.estimate.method = EstimateMethod::Ridge;
        config.estimate.gate = EstimateGate::Turn;
        let mut pipeline = Pipeline::from_config(NonZeroU32::MIN, 0, config);
        pipeline.set_calibration(AxisMap::IDENTITY, Calibration::IDENTITY);
        for tick in 0..1_200_u16 {
            let yaw = 20.0 * (f32::from(tick) * 0.1).sin();
            feed_body(&mut pipeline, u64::from(tick) * 100_000, 0.2, 1.7, yaw, 2);
        }
        assert_eq!(pipeline.estimate_counts().unwrap().model_swaps, 0);
        pipeline.take_estimate_events();
        // Raise the HMD out of the learned range twice within one turned loss.
        let first = 120_000_000;
        feed_body(&mut pipeline, first, 0.2, 1.7, 0.0, 4);
        for (step, height) in [1.7, 2.1, 1.7, 2.1, 1.7].into_iter().enumerate() {
            let at = first + (step as u64 + 1) * 100_000;
            feed_body(&mut pipeline, at, 0.2, height, 15.0, 4);
        }
        assert_eq!(pipeline.estimate_counts().unwrap().model_swaps, 4);

        // The recorded rows need no new field to give the same count.
        let kinds = [
            EventKind::Start,
            EventKind::Hold,
            EventKind::Switch,
            EventKind::Resume,
            EventKind::Reset,
        ];
        let mut counter = ModelSwapCounter::default();
        for row in pipeline.take_estimate_events() {
            let event = kinds
                .into_iter()
                .map(|kind| Event {
                    at_us: row.t,
                    dev: row.dev,
                    kind,
                    reference: match row.reference.as_deref() {
                        Some("ridge") => Some(ReferenceId::Ridge),
                        Some(_) => Some(ReferenceId::Hmd),
                        None => None,
                    },
                    score_mm: row.score_mm,
                    offset_mm: row.offset_mm,
                    reason: None,
                })
                .find(|event| crate::motion_record::Est::from(*event).event == row.event)
                .expect("this loss uses only the listed events");
            counter.observe(&event);
        }
        assert_eq!(counter.total(), 4);
        assert_eq!(counter.loss(0).switches, 4);

        // Switching estimation off replaces the estimator, not the run's total.
        assert!(pipeline.set_estimate_mode(EstimateMode::Hold, 121_000_000));
        assert!(pipeline.estimate_counts().is_none());
        assert!(pipeline.set_estimate_mode(EstimateMode::Estimate, 121_100_000));
        let counts = pipeline.estimate_counts().unwrap();
        assert_eq!(counts.model_swaps, 4);
        assert_eq!(counts.starts, 0);
        assert!(pipeline.set_estimate_mode(EstimateMode::Hold, 121_200_000));
        assert!(pipeline.set_estimate_mode(EstimateMode::Estimate, 121_300_000));
        assert_eq!(pipeline.estimate_counts().unwrap().model_swaps, 4);
    }

    #[test]
    fn ui_off_drops_ridge_models_reference_guards_and_queued_updates() {
        let mut config = RunConfig::default();
        config.bridge.identify_wait_ms = 0;
        config.body_origin = BodyOrigin::Dongle;
        config.body_rotation = BodyRotation::IDENTITY;
        config.estimate.method = EstimateMethod::Ridge;
        config.estimate.gate = EstimateGate::Turn;
        // A runaway stop would keep the far pose from the reference guard.
        config.estimate.runaway = false;
        let mut pipeline = Pipeline::from_config(NonZeroU32::MIN, 0, config);
        pipeline.set_calibration(AxisMap::IDENTITY, Calibration::IDENTITY);
        for tick in 0..800 {
            feed(&mut pipeline, tick * 100_000, 0.2);
        }
        assert!(pipeline.estimate_counts().unwrap().ready_ridge_trackers > 0);
        feed(&mut pipeline, 80_000_000, 3.0);
        let counts = pipeline.estimate_counts().unwrap();
        assert!(counts.reference_guard_jump > 0);
        assert!(counts.reference_guard_hmd > 0);
        pipeline.observe_reference_space_change(90_000_000);
        assert!(pipeline.set_estimate_mode(EstimateMode::Hold, 80_100_000));
        assert!(pipeline.estimate_counts().is_none());
        assert_eq!(pipeline.estimate_settings.method, EstimateMethod::Ridge);
        assert_eq!(pipeline.estimate_settings.gate, EstimateGate::Turn);
        assert!(!pipeline.estimate_settings.runaway);
        assert!(pipeline.set_estimate_mode(EstimateMode::Estimate, 80_200_000));
        assert_eq!(
            pipeline.estimate_counts().unwrap(),
            super::super::estimate::Counts {
                parts: Some(openut_space::estimate::PartStatus::default()),
                ..super::super::estimate::Counts::default()
            }
        );
        // A first fresh sample must not jump from the dropped guard's position.
        feed(&mut pipeline, 80_300_000, 0.5);
        let counts = pipeline.estimate_counts().unwrap();
        assert_eq!(counts.reference_guard_jump, 0);
        assert_eq!(counts.reference_guard_hmd, 0);
        assert_eq!(counts.ready_ridge_trackers, 0);
        // The reset queued before switching off must not execute after re-enable.
        feed(&mut pipeline, 90_000_000, 0.5);
        assert_eq!(
            pipeline
                .estimate_counts()
                .unwrap()
                .resets
                .get("space_change"),
            None
        );
    }
}

#[cfg(test)]
mod part_log_tests {
    use super::*;
    use crate::config::{EstimateMethod, EstimateMode, EstimateSettings};
    use crate::motion_record::{DeviceClass, Vr, VrDevice};
    use openut_space::estimate::PartStatus;

    fn recognized_pipeline() -> Pipeline {
        let mut pipeline = empty_pipeline();
        feed(&mut pipeline, 0..=130, [0.2, 0.1, 0.0], 2);
        let parts = pipeline.estimate_counts().unwrap().parts.unwrap();
        assert_eq!(parts.torso, Some(0));
        assert_eq!(parts.left, Some(1));
        assert_eq!(parts.right, Some(2));
        // Public display numbers do not have to match bridge indices.
        for (device, number) in pipeline.devices.iter_mut().zip([42, 7, 19]) {
            device.name_number = number;
        }
        pipeline
    }

    fn empty_pipeline() -> Pipeline {
        let mut config = RunConfig::default();
        config.bridge.identify_wait_ms = 0;
        config.body_origin = BodyOrigin::Dongle;
        config.body_rotation = BodyRotation::IDENTITY;
        config.estimate.method = EstimateMethod::Ridge;
        let mut pipeline = Pipeline::from_config(NonZeroU32::MIN, 0, config);
        pipeline.set_calibration(AxisMap::IDENTITY, Calibration::IDENTITY);
        pipeline
    }

    fn feed(
        pipeline: &mut Pipeline,
        ticks: std::ops::RangeInclusive<u64>,
        right: [f32; 3],
        right_status: i8,
    ) {
        for tick in ticks {
            let at_us = tick * 100_000;
            pipeline.observe_vr_references(Vr {
                t: at_us,
                dev: vec![
                    VrDevice::new(0, DeviceClass::Hmd, None, true, true, 200)
                        .with_pose([0.0, 1.7, 0.0], [1.0, 0.0, 0.0, 0.0]),
                ],
            });
            for (label, position, status) in [
                ('A', [0.0, 1.0, 0.0], 2),
                ('B', [-0.2, 0.1, 0.0], 2),
                ('C', right, right_status),
            ] {
                pipeline.apply_event(
                    at_us,
                    at_us,
                    &DongleEvent::Pose {
                        tracker: TrackerLabel(label),
                        sample: PoseSample {
                            sequence: 0,
                            buttons_raw: 0,
                            position_m: position,
                            rotation_wxyz: [1.0, 0.0, 0.0, 0.0],
                            velocity_m_s: [0.0; 3],
                            angular_velocity_rad_s: [0.0; 3],
                            unknown_34_35: [0; 2],
                            tracking_status: status,
                            tracking_flags: 0,
                            extra: vec![],
                        },
                    },
                );
                pipeline.learn_estimate_after_send();
            }
        }
    }

    #[test]
    fn a_wrong_resume_is_one_app_log_line_with_the_public_number() {
        use openut_space::estimate::{Estimator, Gate, Method, Params};
        let mut engine = Estimator::new(Params {
            resume_guard: 1.0,
            ..Params::default()
        })
        .unwrap();
        engine.set_method(Method::Ridge);
        engine.set_gate(Gate::Turn);
        engine.set_calibrated(true, 0);
        let mut pipeline = empty_pipeline();
        pipeline.estimate.as_mut().unwrap().replace_engine(engine);
        feed(&mut pipeline, 0..=30, [0.2, 0.1, 0.0], 2);
        feed(&mut pipeline, 31..=60, [0.2, 0.1, 0.0], 4);
        feed(&mut pipeline, 61..=100, [0.754_321, 0.1, 0.0], 2);
        pipeline.devices[2].name_number = 19;
        let lines: Vec<_> = pipeline
            .take_estimate_part_logs()
            .into_iter()
            .filter(|line| !line.starts_with("部位: "))
            .collect();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("トラッカー #19"));
        assert!(lines[0].contains("飛び=55.4 cm"), "{lines:?}");
        assert!(lines[0].contains("途切れ=3.00 秒"), "{lines:?}");
        assert!(lines[0].ends_with("side=undecided"), "{lines:?}");
        assert!(!lines[0].contains("754321"), "{lines:?}");
        assert!(pipeline.take_estimate_part_logs().is_empty());
        let rows = format!("{:?}", pipeline.take_estimate_events());
        assert!(!rows.contains("754321"), "{rows}");
    }

    #[test]
    fn app_log_drain_joins_numbers_and_keeps_decisions_and_disable_resets_out_of_est_rows() {
        let mut pipeline = recognized_pipeline();
        let rows = pipeline.take_estimate_events();
        assert!(rows.iter().all(|row| row.event != "part"));
        let mut lines = Vec::new();
        crate::run::record_estimate_part_logs(&mut pipeline, |line| lines.push(line.to_owned()));
        assert!(lines.iter().any(|line| {
            line.starts_with("部位: 胴=#42 左足=#7 右足=#19（決定。票 ")
        }));
        assert!(pipeline.take_estimate_part_logs().is_empty());
        assert!(pipeline.take_estimate_events().is_empty());
        assert!(pipeline.set_estimate_mode(EstimateMode::Hold, 14_000_000));
        assert!(pipeline.estimate_counts().is_none());
        assert_eq!(
            pipeline.take_estimate_part_logs(),
            ["部位: 胴=- 左足=- 右足=-（やり直し。票 0）"]
        );
        assert!(pipeline.take_estimate_events().is_empty());
        assert!(!pipeline.set_estimate_mode(EstimateMode::Hold, 14_100_000));
        assert!(pipeline.take_estimate_part_logs().is_empty());
        assert!(pipeline.set_estimate_mode(EstimateMode::Estimate, 14_200_000));
        assert_eq!(
            pipeline.estimate_counts().unwrap().parts,
            Some(PartStatus::default())
        );
    }

    #[test]
    fn replacing_an_adapter_preserves_pending_part_decisions_and_a_final_reset() {
        let pipeline = recognized_pipeline();
        let mut pipeline = pipeline.with_estimation(EstimateSettings {
            method: EstimateMethod::Joint,
            gate: crate::config::EstimateGate::Score,
            ..EstimateSettings::default()
        });
        assert_eq!(pipeline.estimate_counts().unwrap().parts, None);
        let lines = pipeline.take_estimate_part_logs();
        let decided = lines
            .iter()
            .position(|line| line.starts_with("部位: 胴=#42 左足=#7 右足=#19（決定。票 "))
            .unwrap();
        let reset = lines
            .iter()
            .rposition(|line| line == "部位: 胴=- 左足=- 右足=-（やり直し。票 0）")
            .unwrap();
        assert!(decided < reset);
        assert!(pipeline.take_estimate_part_logs().is_empty());
    }
}

#[cfg(test)]
mod rotation_only_tests;
