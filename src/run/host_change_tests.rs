//! Raw reports through the coordinator, the send queue, the estimator and the
//! motion record, joined as in the main loop: who is told about a new host.
//! `standby_restart_tests` runs the same session through a long loss.

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use std::{num::NonZeroU32, thread};

use openut_bridge::{Packet, Payload, TrackingState};
use openut_command::{CameraRate, FeatureSet, Report};
use openut_dongle::record::RawReport;
use openut_dongle::run::Stamp;
use openut_runtime::Output;
use openut_space::{AxisMap, BodyRotation, Calibration, Pose, Quat, Vec3};

use super::display::input::TrackerEvents;
use super::k4::K4Transport;
use super::motion::MainProducer;
use super::pipeline::Pipeline;
use crate::config::{EstimateMode, EstimateSettings};
use crate::dongle_send::{FeatureSink, SendGate, SendWorker};
use crate::motion_record::{DeviceClass, Host, Row, Vr, VrDevice};

pub(super) const TRACKED: u8 = 2;
pub(super) const ROTATION_ONLY: u8 = 3;
pub(super) const LOST: u8 = 4;
/// Three trackers connect in this order; the first becomes the host.
pub(super) const SLOTS: [u8; 3] = [0, 1, 2];
pub(super) const S: u64 = 1_000_000;
pub(super) const LEARNED: u64 = 110 * S;

/// Keeps the slot and the text of every command which reached the dongle.
pub(super) struct Sink(pub(super) mpsc::Sender<(u8, String)>);

impl FeatureSink for Sink {
    fn send(&mut self, report: &Report) -> bool {
        let bytes = report.as_bytes_for_transport();
        let end = 12 + usize::from(bytes[11]);
        let text = String::from_utf8_lossy(&bytes[12..end]).into_owned();
        self.0.send((bytes[4] & 0xf, text)).is_ok()
    }
}

pub(super) struct Session {
    pub(super) tracking: TrackerEvents,
    pub(super) transport: K4Transport,
    pub(super) pipeline: Pipeline,
    main: MainProducer,
    recorded: mpsc::Receiver<Row>,
    pub(super) rows: Vec<Row>,
    /// Log lines of the estimator and of the coordinator.
    pub(super) logs: Vec<String>,
    pub(super) commands: mpsc::Receiver<(u8, String)>,
    packets: Vec<Packet>,
}

impl Session {
    /// `physical` is false while VIVE Hub controls the dongle.
    fn new(physical: bool) -> Self {
        Self::with(TrackerEvents::trial(), physical)
    }

    pub(super) fn with(mut tracking: TrackerEvents, physical: bool) -> Self {
        let (sink, commands) = mpsc::channel();
        let gate = Arc::new(SendGate::with_features(
            tracking.current(),
            FeatureSet::all(),
        ));
        let transport = if physical {
            let worker = SendWorker::spawn(Arc::clone(&gate), move || Some(Sink(sink))).unwrap();
            K4Transport::with_worker(0, gate, worker, CameraRate::Hz50, *b"FR")
        } else {
            K4Transport::shadow(0, tracking.current(), FeatureSet::all())
        };
        let mut pipeline = Pipeline::new(
            NonZeroU32::MIN,
            0,
            AxisMap::IDENTITY,
            BodyRotation::IDENTITY,
        )
        .with_identify_wait_ms(0)
        .with_estimation(EstimateSettings {
            mode: EstimateMode::Estimate,
            ..EstimateSettings::default()
        });
        pipeline.enable_motion_recording();
        pipeline.set_calibration(AxisMap::IDENTITY, Calibration::IDENTITY);
        let initial = tracking.start(0);
        let (main, recorded) = MainProducer::test_channel(64);
        let mut session = Self {
            tracking,
            transport,
            pipeline,
            main,
            recorded,
            rows: Vec::new(),
            logs: Vec::new(),
            commands,
            packets: Vec::new(),
        };
        session.input(0, initial, None);
        session
    }

    fn input(&mut self, at_us: u64, events: Vec<Output>, report: Option<&RawReport>) {
        let at_ms = at_us / 1_000;
        let outputs = self.transport.step(at_ms, 1234, &mut self.tracking, events);
        super::record_runtime_logs(&outputs, |line| self.logs.push(line.to_string()));
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.transport.needs_tick() {
            assert!(Instant::now() < deadline, "synthetic worker stalled");
            thread::yield_now();
            self.transport
                .step(at_ms, 1234, &mut self.tracking, Vec::new());
        }
        let at = Stamp {
            mono_us: at_us,
            wall_ms: at_ms as i64,
        };
        super::observe_role_starts(
            &mut self.transport,
            &mut self.pipeline,
            Some(&mut self.main),
            at,
        );
        self.tracking
            .set_losses_excluded(self.pipeline.long_loss_excluded());
        let packets = match report {
            Some(report) => self.pipeline.report(report, at_us),
            None => self.pipeline.advance_to(at_us),
        };
        let motion = self.pipeline.take_motion_pose();
        for packet in &packets {
            if let Payload::Pose(pose) = &packet.payload {
                self.pipeline.learn_estimate_for_sent_device(pose.device);
            }
        }
        super::record_estimate_part_logs(&mut self.pipeline, |line| {
            self.logs.push(line.to_owned());
        });
        let estimates = self.pipeline.take_estimate_events();
        self.main.flush_with_est(at, motion, estimates);
        self.rows.extend(self.recorded.try_iter());
        self.packets = packets;
    }

    pub(super) fn report(&mut self, report: RawReport) {
        let events = self.tracking.report(&report);
        self.input(report.mono_us, events, Some(&report));
    }

    fn idle(&mut self, at_us: u64) {
        let events = self.tracking.advance_to(at_us / 1_000);
        self.input(at_us, events, None);
    }

    /// Every tracker answers, and the first one shares its Wi-Fi if asked to.
    pub(super) fn connect(&mut self, wifi: bool) {
        for slot in SLOTS {
            let at_us = 10_000 + u64::from(slot) * 30_000;
            let mut bytes = vec![0x18, 12, 0, 0, 0, 0, 0, 0xa0 | slot];
            bytes.extend([0, 0, 0, slot + 1]);
            self.report(raw(at_us, bytes));
            self.report(text(at_us + 1_000, slot, b"NAZZ"));
        }
        self.idle(3 * S);
        assert_eq!(self.host(), Some(0));
        if wifi {
            self.report(text(3_100_000, 0, b"WHtest-network-xy,test-password,5170"));
            for slot in [1, 2] {
                let at_us = 3_200_000 + u64::from(slot) * 10_000;
                self.report(text(at_us, slot, b"WS"));
                self.report(text(at_us + 1_000, slot, b"WC1"));
            }
        }
    }

    pub(super) fn host(&self) -> Option<u8> {
        let view = self.tracking.connection_runtime_view();
        view.host.map(openut_runtime::Slot::number)
    }

    /// One pose from each listed tracker, with the HMD's pose just before.
    pub(super) fn frame(&mut self, at_us: u64, trackers: &[(u8, u8)]) {
        let (hmd, poses) = scene(at_us as f64 / S as f64);
        let p = [hmd.position.x, hmd.position.y, hmd.position.z];
        let q = [
            hmd.rotation.w,
            hmd.rotation.x,
            hmd.rotation.y,
            hmd.rotation.z,
        ];
        let mut device = VrDevice::new(0, DeviceClass::Hmd, None, true, true, 200)
            .with_pose(p.map(|v| v as f32), q.map(|v| v as f32));
        device.worn = Some(true);
        self.pipeline.observe_vr_references(Vr {
            t: at_us,
            dev: vec![device],
        });
        for &(slot, status) in trackers {
            self.report(pose(at_us, slot, status, poses[usize::from(slot)]));
        }
    }

    pub(super) fn frames(&mut self, from: u64, to: u64, trackers: &[(u8, u8)]) {
        for at_us in (from..to).step_by(100_000) {
            self.frame(at_us, trackers);
        }
    }

    pub(super) fn hosts(&self) -> Vec<Host> {
        self.rows
            .iter()
            .filter_map(|row| match row {
                Row::Host(host) => Some(*host),
                _ => None,
            })
            .collect()
    }

    /// Recorded estimator events of a device as (event, reason) from a time on.
    pub(super) fn events(&self, dev: u32, from: u64) -> Vec<(&str, Option<&str>)> {
        self.rows
            .iter()
            .filter_map(|row| match row {
                Row::Est(est) if est.dev == dev && est.t >= from => {
                    Some((est.event.as_str(), est.reason.as_deref()))
                }
                _ => None,
            })
            .collect()
    }

    pub(super) fn restart_logs(&self) -> Vec<&String> {
        self.logs
            .iter()
            .filter(|line| line.contains("学習を残します"))
            .collect()
    }
}

fn raw(at_us: u64, bytes: Vec<u8>) -> RawReport {
    RawReport {
        mono_us: at_us,
        wall_ms: (at_us / 1_000) as i64,
        bytes,
    }
}

fn data(at_us: u64, slot: u8, kind: u8, payload: &[u8]) -> RawReport {
    let mut bytes = vec![0x28, 0, 0, 0, 0xa0 | slot, 0, 0, 0, slot + 1, kind, 1];
    bytes.push(u8::try_from(payload.len()).unwrap());
    bytes.extend(payload);
    raw(at_us, bytes)
}

pub(super) fn text(at_us: u64, slot: u8, payload: &[u8]) -> RawReport {
    data(at_us, slot, 1, payload)
}

pub(super) fn pose(at_us: u64, slot: u8, status: u8, value: Pose) -> RawReport {
    let (p, q) = (value.position, value.rotation);
    let mut payload = [0; 37];
    payload[0] = (at_us / 100_000) as u8;
    for (index, value) in [p.x, p.y, p.z].into_iter().enumerate() {
        payload[2 + index * 4..6 + index * 4].copy_from_slice(&(value as f32).to_le_bytes());
    }
    for (index, value) in [q.x, q.y, q.z, q.w].into_iter().enumerate() {
        let bytes = half(value as f32).to_le_bytes();
        payload[14 + index * 2..16 + index * 2].copy_from_slice(&bytes);
    }
    payload[36] = status;
    data(at_us, slot, 0x10, &payload)
}

/// The nearest binary16 value of a rotation component, by the decoder's table.
fn half(value: f32) -> u16 {
    let magnitude = |bits: u16| (openut_dongle::half::to_f32(bits) - value.abs()).abs();
    let (mut low, mut high) = (0_u16, 0x3c00_u16);
    while low < high {
        let middle = low + (high - low) / 2;
        if openut_dongle::half::to_f32(middle) < value.abs() {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    let nearest = if low > 0 && magnitude(low - 1) < magnitude(low) {
        low - 1
    } else {
        low
    };
    nearest | if value.is_sign_negative() { 0x8000 } else { 0 }
}

/// The HMD, then a waist and two feet which follow it.
fn scene(t: f64) -> (Pose, [Pose; 3]) {
    let facing = Quat::yaw(0.5 * (t * 0.17).sin());
    let lean = |angle: f64| Quat::new((angle * 0.5).cos(), (angle * 0.5).sin(), 0.0, 0.0);
    let torso = facing * lean(0.2 * (1.0 + (t * 0.23).sin()));
    let hmd = Pose {
        position: Vec3::new(
            0.4 * (t * 0.18).sin(),
            1.65 + 0.05 * (t * 0.31).sin(),
            0.3 * (t * 0.15).sin(),
        ),
        rotation: torso * Quat::yaw(0.4 * (t * 0.37).sin()),
    };
    let foot = |side: f64| Pose {
        position: hmd.position + facing.rotate(Vec3::new(side * 0.12, -1.5, 0.0)),
        rotation: facing * lean(0.3 * (t * 0.9 + side).sin()),
    };
    let waist = Pose {
        position: hmd.position + torso.rotate(Vec3::new(0.0, -0.7, 0.05)),
        rotation: torso,
    };
    (hmd, [waist, foot(-1.0), foot(1.0)])
}

#[test]
fn publishing_a_display_language_keeps_the_live_connection_and_bridge_poses() {
    use crate::config::UiLanguage;
    use crate::language::{DisplayLanguage, DisplayState, Language};

    fn tracked_pose(packets: &[Packet]) -> &Packet {
        packets
            .iter()
            .find(|packet| matches!(packet.payload, Payload::Pose(pose) if pose.state == TrackingState::Tracked))
            .expect("synthetic frame sent a tracked pose to the bridge")
    }

    let replay = |selection: Option<Language>| {
        let display = DisplayState::new();
        display.publish(DisplayLanguage::default(), "Japanese fonts");
        let mut session = Session::new(true);
        session.connect(true);
        session.frame(3_300_000, &[(0, TRACKED)]);
        let before = std::mem::take(&mut session.packets);
        let connections = session.tracking.current().connections;
        assert!(connections[0].is_some());
        assert!(session.commands.try_iter().count() > 0);

        let expected = selection.unwrap_or(Language::Ja);
        if let Some(chosen) = selection {
            let preference = UiLanguage::Manual(chosen);
            let language = preference.resolve(["ja-JP"], crate::language::released());
            display.publish(
                DisplayLanguage {
                    language,
                    preference,
                    warning: None,
                },
                "Selected fonts",
            );
            assert_eq!(display.fonts(), Some((chosen, "Selected fonts")));
        }

        session.frame(3_320_000, &[(0, TRACKED)]);
        assert_eq!(session.tracking.current().connections, connections);
        assert_eq!(session.commands.try_iter().count(), 0);
        assert_eq!(display.language().language, expected);
        let first = tracked_pose(&before);
        let next = tracked_pose(&session.packets);
        assert_eq!(next.session, first.session);
        assert_eq!(next.seq, first.seq + 1);
        [before, session.packets]
    };

    let japanese = replay(None);
    for &language in crate::language::released() {
        assert_eq!(replay(Some(language)), japanese, "{}", language.tag());
    }
}

/// The night of 12/24: the host at the waist leaves while the feet are tracked,
/// and a foot becomes the host.
fn waist_leaves(physical: bool) -> Session {
    let mut session = Session::new(physical);
    session.connect(true);
    let all = SLOTS.map(|slot| (slot, TRACKED));
    session.frames(4 * S, LEARNED, &all);
    assert!(session.hosts().is_empty(), "the first host is not a change");
    let counts = session.pipeline.estimate_counts().unwrap();
    assert_eq!(counts.ready_ridge_trackers, 3);

    session.report(text(LEARNED, 0, b"APF"));
    assert_eq!(session.host(), Some(1));
    // The new host restarts: no pose for 6 seconds, then state 3 for 1 second.
    session.frames(LEARNED + 100_000, LEARNED + 6 * S, &[(2, TRACKED)]);
    let back = LEARNED + 7 * S;
    session.frames(LEARNED + 6 * S, back, &[(1, ROTATION_ONLY), (2, TRACKED)]);
    session.frames(back, back + 2 * S, &[(1, TRACKED), (2, TRACKED)]);
    session.frames(back + 2 * S, back + 12 * S, &[(1, LOST), (2, TRACKED)]);
    session
}

#[test]
fn a_foot_which_becomes_the_host_keeps_its_learning_for_the_next_loss() {
    let session = waist_leaves(true);
    assert_eq!(session.hosts(), [Host { t: LEARNED, dev: 1 }]);
    let events = session.events(1, LEARNED);
    assert_eq!(events[0], ("hold", Some("state3")), "{events:?}");
    assert!(!events.contains(&("reset", Some("state3"))), "{events:?}");
    assert_eq!(session.pipeline.estimating_slots().collect::<Vec<_>>(), [1]);

    let logs = session.restart_logs();
    assert_eq!(logs.len(), 1);
    assert_eq!(
        logs[0],
        "位置の推定: トラッカー #2 がホストへの切り替えから 6.0 秒後に状態 3 になりました。学習を残します。"
    );

    // The row precedes every later pose, so that a replay marks the same state.
    let index = |found: fn(&Row) -> bool| session.rows.iter().position(found).unwrap();
    let host = index(|row| matches!(row, Row::Host(_)));
    let after = index(|row| matches!(row, Row::Pose(pose) if pose.t > LEARNED));
    assert!(host < after);
}

#[test]
fn a_shadow_queue_never_marks_because_openut_did_not_restart_the_tracker() {
    let session = waist_leaves(false);
    assert!(session.hosts().is_empty());
    assert!(session.restart_logs().is_empty());
    let events = session.events(1, LEARNED);
    assert_eq!(events[0], ("reset", Some("state3")), "{events:?}");
    assert_eq!(session.pipeline.estimating_slots().count(), 0);
}

#[test]
fn a_client_which_was_never_tracked_is_not_marked() {
    let mut session = Session::new(true);
    session.connect(true);
    let trackers = [(0, TRACKED), (1, ROTATION_ONLY), (2, ROTATION_ONLY)];
    session.frames(4 * S, 10 * S, &trackers);
    session.report(text(10 * S, 0, b"APF"));
    assert_eq!(session.host(), Some(1));
    session.frames(10 * S + 100_000, 12 * S, &[(1, LOST), (2, ROTATION_ONLY)]);
    session.frames(12 * S, 13 * S, &[(1, ROTATION_ONLY)]);
    assert!(session.hosts().is_empty());
    assert!(session.restart_logs().is_empty());
}

#[test]
fn choosing_the_first_host_and_restarting_it_are_not_changes() {
    let mut session = Session::new(true);
    // No Wi-Fi arrives, so the coordinator starts the same host once more.
    session.connect(false);
    session.frames(4 * S, 20 * S, &SLOTS.map(|slot| (slot, TRACKED)));
    assert_eq!(session.host(), Some(0));
    let restarts = session
        .transport
        .take_logs()
        .iter()
        .filter(|line| line.id == openut_command::CommandId::Tc02)
        .count();
    assert!(restarts > SLOTS.len(), "the host was started twice");
    assert!(session.hosts().is_empty());
    session.frame(20 * S, &[(0, ROTATION_ONLY)]);
    assert_eq!(
        session.events(0, 20 * S),
        [("reset", Some("state3"))],
        "an unmarked state 3 discards as before"
    );
}
