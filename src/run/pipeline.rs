//! Transform read-only tracker reports into the local SteamVR bridge stream.

use std::{fmt, io, num::NonZeroU32, time::Duration};

use openut_bridge::{DeviceEntry, MAX_DEVICES, Packet, Payload, Pose as BridgePose, TrackingState};
use openut_core::time::{LogDate, LogTime, UtcOffset};
use openut_dongle::decode::{Decoder, DongleEvent, PoseSample};
use openut_dongle::record::{RawReport, TrackerLabel};
use openut_dongle::tracker::{Link, TrackerTable, Transition};
use openut_space::calib::TimedSample;
use openut_space::{
    AxisMap, BodyRotation, Calibration, HeldPose, Pose, PoseHold, Quat, Vec3, body_angular_velocity,
};

use crate::calib_flow::devices::TrackerDevice;
use crate::config::AngularVelocity;
use crate::tracker_names::TrackerNames;

const DEVICE_LIST_INTERVAL_US: u64 = 1_000_000;
const DONGLE_SLOT_COUNT: u8 = 5;
const MAX_VELOCITY_M_S: f64 = 10.0;
const MAX_ANGULAR_VELOCITY_RAD_S: f64 = 20.0;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PipelineStats {
    pub device_lists: u64,
    pub poses: u64,
    pub malformed_reports: u64,
    /// Decoded poses for endpoints outside the bridge's registered roster capacity.
    pub routing_capacity_poses: u64,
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
    tracker: TrackerLabel,
    name: String,
    name_checked_on: Option<LogDate>,
    hold: PoseHold,
    name_number: u64,
    last_pose_at: Duration,
    tracking_state: u8,
    last_bridge_state: TrackingState,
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
    send_velocity: bool,
    angular_velocity: AngularVelocity,
    extra_prediction_us: u64,
    devices: Vec<Device>,
    names: Option<PersistentNames>,
    last_list_tick_us: u64,
    stats: PipelineStats,
    routing_capacity_notice_taken: bool,
    tracker_button: Option<TrackerButton>,
}

impl Pipeline {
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
            send_velocity: false,
            angular_velocity: AngularVelocity::Off,
            extra_prediction_us: 0,
            devices: Vec::new(),
            names: None,
            last_list_tick_us: start_us,
            stats: PipelineStats::default(),
            routing_capacity_notice_taken: false,
            tracker_button: None,
        }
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

    pub fn report(&mut self, report: &RawReport, sending_us: u64) -> Vec<Packet> {
        self.report_with_sample(report, sending_us).0
    }

    /// Replaces both parts of the transform before the next pose is sent.
    pub fn set_calibration(&mut self, axis_map: AxisMap, calibration: Calibration) {
        self.mapping = (axis_map, calibration);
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
        // An existing row seen before its first pose is also in use this run.
        if let Some(date) = date
            && let DongleEvent::Pair { tracker, .. }
            | DongleEvent::Text { tracker, .. }
            | DongleEvent::OtherTrackerData { tracker, .. } = &event
        {
            self.observe_known_name(*tracker, date);
        }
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
        let changes = self.table.apply(received_us, event);
        self.observe_link_changes(&changes);
        let previously_known = self.devices.len();
        let (pose, sample) = match event {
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
                let sample = pose.as_ref().zip(raw.flatten()).map(|(bridge_pose, pose)| {
                    (
                        u32::from(bridge_pose.device),
                        TimedSample {
                            at: Duration::from_micros(received_us),
                            pose,
                        },
                    )
                });
                (pose, sample)
            }
            DongleEvent::Malformed { .. } => {
                self.stats.malformed_reports = self.stats.malformed_reports.saturating_add(1);
                (None, None)
            }
            _ => (None, None),
        };

        let list = self.device_list(self.devices.len() != previously_known);
        let pose = pose.map(|pose| self.packet(Payload::Pose(pose)));
        (list.into_iter().chain(pose).collect(), sample)
    }

    /// A redacted record can still identify an incoming tracker report.
    pub fn receive_omitted(&mut self, at_us: u64, label: TrackerLabel) -> Vec<Packet> {
        self.tracker_button = None;
        let changes = self.table.receive_omitted(at_us, label);
        self.observe_link_changes(&changes);
        self.device_list(false).into_iter().collect()
    }

    pub fn advance_to(&mut self, now_us: u64) -> Vec<Packet> {
        self.tracker_button = None;
        let changes = self.table.advance(now_us);
        self.observe_link_changes(&changes);
        self.device_list(false).into_iter().collect()
    }

    pub fn stats(&self) -> PipelineStats {
        self.stats
    }

    /// Consumes at most one value per report. Battery-bearing poses do not imply a release.
    pub fn take_tracker_button(&mut self) -> Option<TrackerButton> {
        self.tracker_button.take()
    }

    /// Returns true once per run, after the first pose rejected due to device capacity.
    pub fn take_routing_capacity_notice(&mut self) -> bool {
        self.stats.routing_capacity_poses > 0
            && !std::mem::replace(&mut self.routing_capacity_notice_taken, true)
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

    /// Non-identifying dashboard state for every tracker routed during this run.
    /// The caller supplies motion from the raw-pose observer on the same clock.
    pub fn calibration_devices(&self) -> Vec<TrackerDevice> {
        self.devices
            .iter()
            .enumerate()
            .map(|(device, tracker)| TrackerDevice {
                device: device as u32,
                name_number: tracker.name_number,
                last_pose_at: tracker.last_pose_at,
                tracking_state: tracker.tracking_state,
                moving: false,
            })
            .collect()
    }

    fn observe_link_changes(&mut self, changes: &[Transition]) {
        for change in changes
            .iter()
            .filter(|change| matches!(change.to, Link::Unpaired | Link::Silent))
        {
            if let Some(device) = self
                .devices
                .iter_mut()
                .find(|device| device.tracker == change.tracker)
            {
                if change.to == Link::Unpaired {
                    device.hold = PoseHold::default();
                }
                device.last_bridge_state = TrackingState::Invalid;
            }
        }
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
        let mut calibration_sample = None;
        if matches!(sample.tracking_status, 2..=4) {
            if let Some(raw) = raw_pose(sample) {
                if sample.tracking_status == 2 {
                    calibration_sample = Some(raw);
                }
                // Held positions stay in dongle coordinates so a changed
                // calibration also applies to the next rotation-only pose.
                let held = self.devices[usize::from(device)]
                    .hold
                    .apply(sample.tracking_status, raw);
                match held {
                    HeldPose::Tracked(value) | HeldPose::RotationOnly(value) => {
                        let (map, calibration) = self.mapping;
                        let value = calibration.apply(Pose {
                            position: map.apply_position(value.position),
                            rotation: self
                                .body_rotation
                                .apply_rotation(map.apply_rotation(value.rotation)),
                        });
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
                        if self.angular_velocity == AngularVelocity::Body {
                            let [x, y, z] = sample.angular_velocity_rad_s.map(f64::from);
                            let body_angular = Vec3::new(x, y, z);
                            let angular =
                                body_angular_velocity(map, calibration, raw.rotation, body_angular);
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
                pose.velocity = [velocity.x as f32, velocity.y as f32, velocity.z as f32];
            } else {
                self.stats.zeroed_velocity_samples =
                    self.stats.zeroed_velocity_samples.saturating_add(1);
            }
        }
        self.devices[usize::from(device)].last_bridge_state = pose.state;
        self.stats.poses = self.stats.poses.saturating_add(1);
        Some((pose, calibration_sample))
    }

    fn device(&mut self, tracker: TrackerLabel, date: Option<LogDate>) -> Option<u8> {
        let existing = self
            .devices
            .iter()
            .position(|device| device.tracker == tracker);

        // Keep announced indices assigned to the same endpoint across reconnects.
        if existing.is_none() && self.devices.len() == MAX_DEVICES {
            // A source can still keep its saved name without a bridge slot.
            if let Some(date) = date {
                self.observe_known_name(tracker, date);
            }
            self.stats.routing_capacity_poses = self.stats.routing_capacity_poses.saturating_add(1);
            return None;
        }
        if let Some(index) = existing {
            let device = &mut self.devices[index];
            if let Some(date) = date
                && device
                    .name_checked_on
                    .is_some_and(|previous| previous != date)
            {
                device.name_checked_on = Some(date);
                self.observe_name(tracker, date);
            }
            return Some(index as u8);
        }
        let index = self.devices.len() as u8;
        let number = date.and_then(|date| self.observe_name(tracker, date));
        let name = if let Some(number) = number {
            format!("OpenUT-tracker-{number}")
        } else if tracker.0.is_ascii_uppercase() {
            format!("OpenUT-tracker-{}", tracker.0)
        } else {
            format!("OpenUT-tracker-{index}")
        };
        self.devices.push(Device {
            tracker,
            name,
            name_checked_on: number.and(date),
            hold: PoseHold::default(),
            name_number: number.unwrap_or(u64::from(index) + 1),
            last_pose_at: Duration::ZERO,
            tracking_state: 0,
            last_bridge_state: TrackingState::Invalid,
        });
        Some(index)
    }

    fn observe_name(&mut self, tracker: TrackerLabel, date: LogDate) -> Option<u64> {
        let names = self.names.as_mut()?;
        let identifier = self.decoder.tracker_identifier(tracker)?;
        names.table.observe(identifier, date, &mut names.save)
    }

    fn observe_known_name(&mut self, tracker: TrackerLabel, date: LogDate) {
        if let Some(names) = &mut self.names
            && let Some(identifier) = self.decoder.tracker_identifier(tracker)
        {
            names.table.observe_known(identifier, date, &mut names.save);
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
