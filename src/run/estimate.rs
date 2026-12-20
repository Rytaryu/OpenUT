//! Runtime adapter for the pure estimator; preparation and learning are separated.

use std::collections::{BTreeMap, VecDeque};

use openut_bridge::{Pose as BridgePose, TrackingState};
use openut_space::estimate::{
    Estimator, Event, EventKind, Phase, Reason, Reference, ReferenceId, TrackerSample,
};
use openut_space::{Quat, Vec3};

use crate::config::{EstimateReport, EstimateSettings};
use crate::motion_record::{DeviceClass, Hand, Vr};

const HISTORY: usize = 64;
const PENDING_UPDATES: usize = 128;

enum Update {
    Snapshot(Vr),
    Reset(u64),
}
impl Update {
    fn at_us(&self) -> u64 {
        match self {
            Self::Snapshot(vr) => vr.t,
            Self::Reset(at_us) => *at_us,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub starts: u64,
    pub holds: u64,
    pub runaways: u64,
    pub recoveries: u64,
    pub resets: BTreeMap<&'static str, u64>,
    pub ready_pairs: u64,
}

pub(super) struct RuntimeEstimate {
    engine: Estimator,
    references: BTreeMap<ReferenceId, VecDeque<Reference>>,
    devices: BTreeMap<u32, ReferenceId>,
    updates: VecDeque<Update>,
    trackers: BTreeMap<u32, Phase>,
    pending: Option<(TrackerSample, Vec<Reference>, Phase)>,
    events: Vec<Event>,
    counts: Counts,
    #[cfg(test)]
    pub(super) learn_probe: Option<Box<dyn FnMut() + Send>>,
}

impl RuntimeEstimate {
    pub(super) fn new(settings: EstimateSettings) -> Self {
        let mut engine = Estimator::default();
        engine.set_report_tracked(settings.report == EstimateReport::Tracked);
        engine.set_runaway(settings.runaway);
        Self {
            engine,
            references: BTreeMap::new(),
            devices: BTreeMap::new(),
            updates: VecDeque::new(),
            trackers: BTreeMap::new(),
            pending: None,
            events: Vec::new(),
            counts: Counts::default(),
            #[cfg(test)]
            learn_probe: None,
        }
    }

    fn events(&mut self, events: Vec<Event>) {
        for event in &events {
            match event.kind {
                EventKind::Start => self.counts.starts = self.counts.starts.saturating_add(1),
                EventKind::Hold => self.counts.holds = self.counts.holds.saturating_add(1),
                EventKind::Runaway => self.counts.runaways = self.counts.runaways.saturating_add(1),
                EventKind::Recover => {
                    self.counts.recoveries = self.counts.recoveries.saturating_add(1)
                }
                EventKind::Reset => {
                    let reason = reason_name(event.reason.unwrap_or(Reason::NotReady));
                    let count = self.counts.resets.entry(reason).or_default();
                    *count = count.saturating_add(1);
                }
                _ => {}
            }
        }
        self.events.extend(events);
    }

    pub(super) fn calibrated(&mut self, available: bool, at_us: u64) {
        let events = self.engine.set_calibrated(available, at_us);
        self.events(events);
    }

    pub(super) fn seed_position(&mut self, dev: u32, [x, y, z]: [f32; 3], lost: bool) {
        self.engine
            .seed_position(dev, Vec3::new(f64::from(x), f64::from(y), f64::from(z)));
        if lost {
            // Preserve a pending loss across multiple UI choices before a pose.
            self.trackers.insert(dev, Phase::Holding);
        }
    }

    pub(super) fn lost(&self, dev: u32) -> bool {
        self.trackers.get(&dev).is_some_and(|phase| {
            matches!(phase, Phase::Estimating | Phase::Holding | Phase::Runaway)
        })
    }

    #[cfg(any(windows, test))]
    pub(super) fn estimating(&self, dev: u32) -> bool {
        self.trackers.get(&dev) == Some(&Phase::Estimating)
    }

    pub(super) fn reset_all(&mut self, reason: Reason, at_us: u64) {
        let events = self.engine.reset_all(reason, at_us);
        self.events(events);
        self.pending = None;
        self.trackers.clear();
        self.references.clear();
        self.devices.clear();
    }

    pub(super) fn reset_tracker(&mut self, dev: u32, at_us: u64) {
        let events = self.engine.reset_tracker(dev, Reason::Reconnect, at_us);
        self.events(events);
        self.clear_tracker_state(dev);
    }

    pub(super) fn disconnect_tracker(&mut self, dev: u32, at_us: u64) {
        let events = self.engine.disconnect_tracker(dev, at_us);
        self.events(events);
        self.clear_tracker_state(dev);
    }

    fn clear_tracker_state(&mut self, dev: u32) {
        self.references.remove(&ReferenceId::Tracker(dev));
        self.trackers.remove(&dev);
        if self
            .pending
            .as_ref()
            .is_some_and(|(sample, _, _)| sample.dev == dev)
        {
            self.pending = None;
        }
    }

    pub(super) fn reference_snapshot(&mut self, vr: Vr) {
        self.queue_update(Update::Snapshot(vr));
    }

    pub(super) fn reference_reset(&mut self, at_us: u64) {
        self.queue_update(Update::Reset(at_us));
    }

    fn queue_update(&mut self, update: Update) {
        if self.updates.len() == PENDING_UPDATES {
            // Never wait on the client. Retain a pending reset before dropping a
            // redundant newest pose. Resets are rare and coalesce safely when
            // no snapshot exists between them.
            if let Some(index) = self
                .updates
                .iter()
                .rposition(|entry| matches!(entry, Update::Snapshot(_)))
            {
                self.updates.remove(index);
            } else {
                self.updates.pop_back();
            }
        }
        let index = self
            .updates
            .iter()
            .position(|old| old.at_us() > update.at_us())
            .unwrap_or(self.updates.len());
        self.updates.insert(index, update);
    }

    fn apply_updates(&mut self, at_us: u64) {
        while self
            .updates
            .front()
            .is_some_and(|update| update.at_us() <= at_us)
        {
            match self.updates.pop_front() {
                Some(Update::Snapshot(vr)) => self.apply_snapshot(vr),
                Some(Update::Reset(at)) => self.reset_all(Reason::SpaceChange, at),
                None => break,
            }
        }
    }

    fn apply_snapshot(&mut self, vr: Vr) {
        let devices: BTreeMap<_, _> = vr
            .dev
            .iter()
            .filter_map(|device| reference_id(device).map(|id| (device.i, id)))
            .collect();
        let lost: Vec<_> = self
            .devices
            .iter()
            .filter(|(i, id)| devices.get(i) != Some(id))
            .map(|(i, id)| (*id, vr.dev.iter().any(|device| device.i == *i)))
            .collect();
        for (id, changed) in lost {
            let events = if changed {
                self.engine.forget_reference(id, vr.t)
            } else {
                self.engine.disconnect_reference(id, vr.t)
            };
            self.events(events);
            self.references.remove(&id);
        }
        // Forget old role/index ownership before inserting the replacement
        // sample, so a left/right swap cannot erase the new valid snapshot.
        for device in vr.dev {
            let Some(id) = reference_id(&device) else {
                continue;
            };
            let position = device.p.map_or(Vec3::ZERO, |[x, y, z]| {
                Vec3::new(f64::from(x), f64::from(y), f64::from(z))
            });
            let rotation = device.q.map_or(Quat::IDENTITY, |[w, x, y, z]| {
                Quat::new(f64::from(w), f64::from(x), f64::from(y), f64::from(z))
            });
            if !device.on {
                // Connectivity is independent of pose validity: an invalid
                // frame immediately before disconnect must still discard fit.
                let events = self.engine.disconnect_reference(id, vr.t);
                self.events(events);
            }
            self.insert_reference(Reference {
                id,
                at_us: vr.t,
                position,
                rotation,
                valid: device.on
                    && device.ok
                    && device.r == 200
                    && device.p.is_some()
                    && device.q.is_some(),
                worn: device.worn,
            });
        }
        self.devices = devices;
    }

    fn insert_reference(&mut self, reference: Reference) {
        let history = self.references.entry(reference.id).or_default();
        // Client and main sources are each monotonic. Late client reads cannot
        // supersede newer values or make a future read available to an old pose.
        if history
            .back()
            .is_some_and(|old| reference.at_us < old.at_us)
        {
            return;
        }
        if history
            .back()
            .is_some_and(|old| reference.at_us == old.at_us)
        {
            history.pop_back();
        }
        history.push_back(reference);
        while history.len() > HISTORY {
            history.pop_front();
        }
    }

    pub(super) fn prepare(&mut self, at_us: u64, status: i8, pose: &mut BridgePose) {
        self.apply_updates(at_us);
        // Invalid reports retain the existing bridge placeholder but must not
        // teach that placeholder as if the camera had observed it.
        let status = if pose.state == TrackingState::Invalid {
            -1
        } else {
            status
        };
        let vector = |[x, y, z]: [f32; 3]| Vec3::new(f64::from(x), f64::from(y), f64::from(z));
        let [w, x, y, z] = pose.rotation;
        let sample = TrackerSample {
            dev: u32::from(pose.device),
            at_us,
            status,
            position: vector(pose.position),
            rotation: Quat::new(f64::from(w), f64::from(x), f64::from(y), f64::from(z)),
            velocity: vector(pose.velocity),
            state: pose.state as u8,
        };
        let references: Vec<_> = self
            .references
            .values()
            .filter_map(|history| history.iter().rev().find(|r| r.at_us <= at_us))
            .copied()
            .collect();
        let output = self.engine.prepare(sample, &references);
        // Normal tracking must retain every outgoing f32 bit, including -0.
        if output.phase != Phase::Tracking && matches!(status, 2..=4) {
            pose.position = [
                output.position.x as f32,
                output.position.y as f32,
                output.position.z as f32,
            ];
            pose.velocity = [
                output.velocity.x as f32,
                output.velocity.y as f32,
                output.velocity.z as f32,
            ];
            pose.state = match output.state {
                0 => TrackingState::Tracked,
                1 => TrackingState::RotationOnly,
                _ => TrackingState::Invalid,
            };
        }
        self.events(output.events);
        self.trackers.insert(sample.dev, output.phase);
        self.pending = Some((sample, references, output.phase));
    }

    #[cfg(any(windows, test))]
    pub(super) fn learn_for_device(&mut self, dev: u8) {
        if self
            .pending
            .as_ref()
            .is_some_and(|(sample, _, _)| sample.dev == u32::from(dev))
        {
            self.learn_after_send();
        }
    }

    /// The runtime calls this only after its bridge send attempt has returned.
    pub(super) fn learn_after_send(&mut self) {
        let Some((sample, references, phase)) = self.pending.take() else {
            return;
        };
        #[cfg(test)]
        if let Some(probe) = &mut self.learn_probe {
            probe();
        }
        let events = self.engine.learn(sample, &references);
        self.events(events);
        if phase == Phase::Tracking && sample.state == 0 && sample.status == 2 {
            self.insert_reference(Reference {
                id: ReferenceId::Tracker(sample.dev),
                at_us: sample.at_us,
                position: sample.position,
                rotation: sample.rotation,
                valid: true,
                worn: None,
            });
        } else {
            // Retain timestamp history, but prevent an estimate from becoming a
            // reference even when a caller selected report="tracked".
            self.insert_reference(Reference {
                id: ReferenceId::Tracker(sample.dev),
                at_us: sample.at_us,
                position: sample.position,
                rotation: sample.rotation,
                valid: false,
                worn: None,
            });
        }
    }

    pub(super) fn take_events(&mut self) -> Vec<crate::motion_record::Est> {
        std::mem::take(&mut self.events)
            .into_iter()
            .map(Into::into)
            .collect()
    }

    pub(super) fn counts(&self) -> Counts {
        let mut counts = self.counts.clone();
        counts.ready_pairs = self
            .trackers
            .keys()
            .flat_map(|&dev| self.references.keys().map(move |&id| (dev, id)))
            .filter(|&(dev, id)| {
                self.engine
                    .pair_status(dev, id)
                    .is_some_and(|pair| pair.ready)
            })
            .count() as u64;
        counts
    }
}

fn reference_id(device: &crate::motion_record::VrDevice) -> Option<ReferenceId> {
    match (device.c, device.hand) {
        (DeviceClass::Hmd, _) => Some(ReferenceId::Hmd),
        (DeviceClass::Controller, Some(Hand::Left)) => Some(ReferenceId::Left),
        (DeviceClass::Controller, Some(Hand::Right)) => Some(ReferenceId::Right),
        (DeviceClass::Tracker, _) => Some(ReferenceId::Vr(device.i)),
        _ => None,
    }
}

fn reason_name(reason: Reason) -> &'static str {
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion_record::VrDevice;

    fn pose() -> BridgePose {
        BridgePose {
            device: 0,
            state: TrackingState::Tracked,
            age_us: 0,
            position: [0.2, 1.0, 0.0],
            rotation: [1.0, 0.0, 0.0, 0.0],
            velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
        }
    }
    fn snapshot(t: u64, on: bool, ok: bool) -> Vr {
        Vr {
            t,
            dev: vec![
                VrDevice::new(0, DeviceClass::Hmd, None, on, ok, 200)
                    .with_pose([0.0, 1.7, 0.0], [1.0, 0.0, 0.0, 0.0]),
            ],
        }
    }
    fn trained() -> RuntimeEstimate {
        let mut adapter = RuntimeEstimate::new(EstimateSettings::default());
        adapter.calibrated(true, 0);
        for at_us in (0..=2_000_000).step_by(100_000) {
            adapter.reference_snapshot(snapshot(at_us, true, true));
            adapter.prepare(at_us, 2, &mut pose());
            adapter.learn_after_send();
        }
        assert!(
            adapter
                .engine
                .pair_status(0, ReferenceId::Hmd)
                .unwrap()
                .samples
                > 0
        );
        adapter.take_events();
        adapter
    }

    #[test]
    fn disconnect_after_an_invalid_frame_discards_the_previous_fit() {
        let mut adapter = trained();
        adapter.reference_snapshot(snapshot(2_100_000, true, false));
        adapter.prepare(2_100_000, 2, &mut pose());
        adapter.learn_after_send();
        assert!(adapter.engine.pair_status(0, ReferenceId::Hmd).is_some());
        adapter.reference_snapshot(snapshot(2_200_000, false, false));
        adapter.prepare(2_200_000, 2, &mut pose());
        adapter.learn_after_send();
        assert!(adapter.engine.pair_status(0, ReferenceId::Hmd).is_none());
        adapter.reference_snapshot(snapshot(2_300_000, true, true));
        adapter.prepare(2_300_000, 2, &mut pose());
        assert!(adapter.engine.pair_status(0, ReferenceId::Hmd).is_none());
        assert_eq!(
            adapter
                .take_events()
                .iter()
                .filter(|e| e.event == "reset" && e.reason.as_deref() == Some("ref_lost"))
                .count(),
            1
        );
    }

    #[test]
    fn future_disconnect_and_space_events_do_not_erase_a_past_captures_model() {
        for reset in [false, true] {
            let mut adapter = trained();
            if reset {
                adapter.reference_reset(2_200_000);
            } else {
                adapter.reference_snapshot(snapshot(2_200_000, false, false));
            }
            adapter.prepare(2_050_000, 2, &mut pose());
            assert!(
                adapter.engine.pair_status(0, ReferenceId::Hmd).is_some(),
                "future event cannot reset an older captured report"
            );
            assert!(adapter.take_events().iter().all(|e| e.event != "reset"));
            adapter.learn_after_send();
            adapter.prepare(2_200_000, 2, &mut pose());
            assert!(adapter.engine.pair_status(0, ReferenceId::Hmd).is_none());
            assert!(adapter.take_events().iter().any(|e| e.event == "reset"));
        }
    }
}

#[cfg(test)]
mod roster_tests {
    use super::*;
    use crate::motion_record::VrDevice;

    #[test]
    fn tracker_departure_keeps_dependent_ridge_learning_until_reconnect() {
        let mut adapter = RuntimeEstimate::new(EstimateSettings::default());
        adapter
            .engine
            .set_method(openut_space::estimate::Method::Ridge);
        adapter.calibrated(true, 0);
        for t in (0..=2_000_000).step_by(100_000) {
            adapter.reference_snapshot(Vr {
                t,
                dev: vec![
                    VrDevice::new(0, DeviceClass::Hmd, None, true, true, 200)
                        .with_pose([0.0, 1.7, 0.0], [1.0, 0.0, 0.0, 0.0]),
                ],
            });
            for device in [1, 0] {
                let mut pose = BridgePose {
                    device,
                    state: TrackingState::Tracked,
                    age_us: 0,
                    position: [if device == 0 { 0.2 } else { -0.2 }, 1.0, 0.0],
                    rotation: [1.0, 0.0, 0.0, 0.0],
                    velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                };
                adapter.prepare(t, 2, &mut pose);
                adapter.learn_after_send();
            }
        }
        let before = adapter.engine.ridge_status(0).unwrap();
        let bit = 1
            << before
                .slots
                .iter()
                .position(|id| *id == ReferenceId::Tracker(1))
                .unwrap();
        assert!(
            before
                .subsets
                .iter()
                .any(|subset| subset.mask & bit != 0 && subset.samples > 0)
        );
        assert!(adapter.engine.ridge_status(1).is_some());
        adapter.disconnect_tracker(1, 2_100_000);
        assert!(adapter.engine.ridge_status(1).is_none());
        assert_eq!(adapter.engine.ridge_status(0).unwrap(), before);
        assert!(!adapter.references.contains_key(&ReferenceId::Tracker(1)));
        adapter.reset_tracker(1, 2_200_000);
        let reconnected = adapter.engine.ridge_status(0).unwrap();
        assert_eq!(reconnected.slots, before.slots);
        for (old, new) in before.subsets.iter().zip(&reconnected.subsets) {
            if old.mask & bit == 0 {
                assert_eq!(new, old);
            } else {
                assert_eq!(new.samples, 0);
            }
        }
    }

    #[test]
    fn disconnect_retains_ridge_learning_but_kind_change_resets_dependent_subsets() {
        let mut adapter = RuntimeEstimate::new(EstimateSettings::default());
        adapter
            .engine
            .set_method(openut_space::estimate::Method::Ridge);
        adapter.calibrated(true, 0);
        let snapshot = |t, left_class, right_on| Vr {
            t,
            dev: vec![
                VrDevice::new(0, DeviceClass::Hmd, None, true, true, 200)
                    .with_pose([0.0, 1.7, 0.0], [1.0, 0.0, 0.0, 0.0]),
                VrDevice::new(1, left_class, Some(Hand::Left), true, true, 200)
                    .with_pose([-0.3, 1.0, 0.0], [1.0, 0.0, 0.0, 0.0]),
                VrDevice::new(
                    2,
                    DeviceClass::Controller,
                    Some(Hand::Right),
                    right_on,
                    true,
                    200,
                )
                .with_pose([0.3, 1.0, 0.0], [1.0, 0.0, 0.0, 0.0]),
            ],
        };
        let mut pose = BridgePose {
            device: 0,
            state: TrackingState::Tracked,
            age_us: 0,
            position: [0.2, 1.0, 0.0],
            rotation: [1.0, 0.0, 0.0, 0.0],
            velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
        };
        for t in (0..=2_000_000).step_by(100_000) {
            adapter.reference_snapshot(snapshot(t, DeviceClass::Controller, true));
            adapter.prepare(t, 2, &mut pose);
            adapter.learn_after_send();
        }
        let before = adapter.engine.ridge_status(0).unwrap();
        assert!(
            before
                .subsets
                .iter()
                .filter(|subset| usize::from(subset.mask) < 1 << before.slots.len())
                .all(|subset| subset.samples > 0)
        );
        adapter.reference_snapshot(snapshot(2_100_000, DeviceClass::Controller, false));
        adapter.prepare(2_100_000, 2, &mut pose);
        let disconnected = adapter.engine.ridge_status(0).unwrap();
        assert_eq!(disconnected.subsets, before.subsets);
        assert_eq!(disconnected.slots, before.slots);
        assert!(adapter.engine.pair_status(0, ReferenceId::Right).is_none());

        adapter.reference_snapshot(snapshot(2_200_000, DeviceClass::Tracker, false));
        adapter.prepare(2_200_000, 2, &mut pose);
        let changed = adapter.engine.ridge_status(0).unwrap();
        assert_eq!(&changed.slots[..before.slots.len()], before.slots);
        let left_bit = 1
            << before
                .slots
                .iter()
                .position(|id| *id == ReferenceId::Left)
                .unwrap();
        for (old, new) in before.subsets.iter().zip(&changed.subsets) {
            if old.mask & left_bit == 0 {
                assert_eq!(new, old);
            } else {
                assert_eq!(new.samples, 0);
                assert!(new.coefficients.is_empty());
            }
        }
    }

    #[test]
    fn role_changes_keep_the_new_snapshot_after_forgetting_old_owners() {
        let mut adapter = RuntimeEstimate::new(EstimateSettings::default());
        let controller = |i, hand, x| {
            VrDevice::new(i, DeviceClass::Controller, Some(hand), true, true, 200)
                .with_pose([x, 1.0, 0.0], [1.0, 0.0, 0.0, 0.0])
        };
        adapter.reference_snapshot(Vr {
            t: 10,
            dev: vec![
                controller(1, Hand::Left, 0.1),
                controller(2, Hand::Right, 0.2),
            ],
        });
        adapter.apply_updates(10);
        adapter.reference_snapshot(Vr {
            t: 20,
            dev: vec![
                controller(1, Hand::Right, 0.3),
                controller(2, Hand::Left, 0.4),
            ],
        });
        adapter.apply_updates(20);
        assert_eq!(
            adapter.references[&ReferenceId::Left].back().unwrap().at_us,
            20
        );
        assert_eq!(
            adapter.references[&ReferenceId::Right]
                .back()
                .unwrap()
                .at_us,
            20
        );
        assert_eq!(
            adapter.references[&ReferenceId::Left]
                .back()
                .unwrap()
                .position
                .x,
            f64::from(0.4_f32)
        );
        assert_eq!(
            adapter.references[&ReferenceId::Right]
                .back()
                .unwrap()
                .position
                .x,
            f64::from(0.3_f32)
        );
    }
}
