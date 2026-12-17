//! Exact, non-identifying application pose-latency statistics for ten-second windows.

use std::fmt;

const WINDOW_US: u64 = 10_000_000;

pub(super) struct PoseLatency {
    window_started_us: u64,
    values: Vec<u64>,
}

impl PoseLatency {
    pub(super) fn new(started_us: u64) -> Self {
        Self {
            window_started_us: started_us,
            values: Vec::new(),
        }
    }

    /// Close the previous window before recording a sample at its boundary.
    pub(super) fn observe(&mut self, at_us: u64, measured_age_us: u64) -> Option<LatencySummary> {
        let previous = self.advance(at_us);
        self.values.push(measured_age_us);
        previous
    }

    /// Empty windows produce no line. A backwards clock cannot close a window.
    pub(super) fn advance(&mut self, at_us: u64) -> Option<LatencySummary> {
        let elapsed = at_us.saturating_sub(self.window_started_us);
        if elapsed < WINDOW_US {
            return None;
        }
        self.window_started_us = at_us - elapsed % WINDOW_US;
        let mut values = std::mem::take(&mut self.values);
        if values.is_empty() {
            return None;
        }
        values.sort_unstable();
        let count = values.len();
        let midpoint = count / 2;
        let median_us = if count.is_multiple_of(2) {
            values[midpoint - 1] as f64 / 2.0 + values[midpoint] as f64 / 2.0
        } else {
            values[midpoint] as f64
        };
        // ceil(0.95 * count), without multiplying a potentially large usize.
        let rank95 = count - count / 20;
        Some(LatencySummary {
            median_us,
            p95_us: values[rank95 - 1],
            max_us: values[count - 1],
            count,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LatencySummary {
    median_us: f64,
    p95_us: u64,
    max_us: u64,
    count: usize,
}

impl fmt::Display for LatencySummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "姿勢を受け取ってから送るまで　中央値 {:.1} ms、95% {:.1} ms、最大 {:.1} ms（{} 件）",
            self.median_us / 1_000.0,
            self.p95_us as f64 / 1_000.0,
            self.max_us as f64 / 1_000.0,
            self.count,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::io;
    use std::num::NonZeroU32;
    use std::sync::{Arc, Mutex};

    use crate::bridge_out::{BridgeOut, DatagramSink};
    use crate::run::{pipeline::Pipeline, send_measured_packet};
    use openut_bridge::{Packet, Payload, Pose, TrackingState};
    use openut_space::{AxisMap, BodyRotation};

    struct SyntheticSink {
        accepted: VecDeque<bool>,
        packets: Arc<Mutex<Vec<Vec<u8>>>>,
        calls: Arc<Mutex<usize>>,
    }

    impl DatagramSink for SyntheticSink {
        fn try_send(&mut self, bytes: &[u8]) -> io::Result<usize> {
            *self.calls.lock().unwrap() += 1;
            if self.accepted.pop_front().unwrap_or(true) {
                self.packets.lock().unwrap().push(bytes.to_vec());
                Ok(bytes.len())
            } else {
                Err(io::ErrorKind::WouldBlock.into())
            }
        }
    }

    fn pipeline(prediction_ms: u8) -> Pipeline {
        Pipeline::new(
            NonZeroU32::new(1).unwrap(),
            0,
            AxisMap::IDENTITY,
            BodyRotation::IDENTITY,
        )
        .with_prediction(false, prediction_ms)
    }

    fn packet(seq: u32) -> Packet {
        Packet {
            session: 1,
            seq,
            payload: Payload::Pose(Pose {
                device: 0,
                state: TrackingState::Tracked,
                age_us: 0,
                position: [seq as f32, 1.0, 2.0],
                rotation: [1.0, 0.0, 0.0, 0.0],
                velocity: [0.5, 0.0, 0.0],
                angular_velocity: [0.0, 1.0, 0.0],
            }),
        }
    }

    #[test]
    fn exact_quantiles_match_a_replayed_ten_second_sequence() {
        let mut latency = PoseLatency::new(0);
        for index in 0..20 {
            assert!(latency.observe(index * 8_000, index * 1_000).is_none());
        }
        let summary = latency.advance(WINDOW_US).unwrap();
        assert_eq!(summary.median_us, 9_500.0);
        assert_eq!(summary.p95_us, 18_000);
        assert_eq!(summary.max_us, 19_000);
        assert_eq!(summary.count, 20);
        assert_eq!(
            summary.to_string(),
            "姿勢を受け取ってから送るまで　中央値 9.5 ms、95% 18.0 ms、最大 19.0 ms（20 件）"
        );
    }

    #[test]
    fn boundary_samples_belong_to_the_next_window_and_empty_windows_are_silent() {
        let mut latency = PoseLatency::new(0);
        assert!(latency.advance(WINDOW_US).is_none());
        assert!(latency.observe(WINDOW_US + 1, 2_000).is_none());
        let first = latency.observe(2 * WINDOW_US, 90_000).unwrap();
        assert_eq!((first.count, first.max_us), (1, 2_000));
        let second = latency.advance(3 * WINDOW_US).unwrap();
        assert_eq!((second.count, second.max_us), (1, 90_000));
        assert!(latency.advance(4 * WINDOW_US).is_none());
        assert!(latency.advance(100 * WINDOW_US).is_none());
    }

    #[test]
    fn backwards_and_extreme_times_and_ages_do_not_overflow_or_repeat_windows() {
        let mut latency = PoseLatency::new(10);
        assert!(latency.observe(0, u64::MAX).is_none());
        assert!(latency.advance(9).is_none());
        let summary = latency.observe(u64::MAX, u64::MAX).unwrap();
        assert_eq!(summary.count, 1);
        assert_eq!(summary.max_us, u64::MAX);
        assert!(summary.median_us.is_finite());
        assert!(latency.advance(u64::MAX).is_none());
        assert!(latency.advance(0).is_none());
    }

    #[test]
    fn late_polling_preserves_the_original_ten_second_grid() {
        let mut latency = PoseLatency::new(0);
        assert!(latency.observe(1_000, 2_000).is_none());
        assert_eq!(latency.advance(WINDOW_US + 7).unwrap().count, 1);
        assert!(latency.observe(WINDOW_US + 8, 3_000).is_none());
        assert_eq!(latency.advance(2 * WINDOW_US).unwrap().max_us, 3_000);
        assert!(latency.advance(3 * WINDOW_US).is_none());
    }

    #[test]
    fn prediction_is_excluded_and_observation_preserves_sent_packets_and_order() {
        let mut summaries = Vec::new();
        for prediction_ms in [0, 25] {
            let mut pipeline = pipeline(prediction_ms);
            let mut latency = PoseLatency::new(0);
            let packets = Arc::new(Mutex::new(Vec::new()));
            let calls = Arc::new(Mutex::new(0));
            let mut bridge = BridgeOut::with_sink(SyntheticSink {
                accepted: VecDeque::new(),
                packets: Arc::clone(&packets),
                calls: Arc::clone(&calls),
            });
            let mut expected = Vec::new();
            for (index, delay_us) in [7_000, 11_000, 20_000].into_iter().enumerate() {
                let mut packet = packet(index as u32);
                let Payload::Pose(pose) = &mut packet.payload else {
                    unreachable!()
                };
                pipeline.update_pose_age(pose, 100, 100 + delay_us);
                let before = packet.clone();
                expected.push(openut_bridge::encode(&before).unwrap());
                assert!(
                    send_measured_packet(
                        &mut bridge,
                        &packet,
                        index as u64 * 8_000,
                        &mut pipeline,
                        &mut latency,
                        None,
                        None,
                    )
                    .is_none()
                );
                assert_eq!(packet, before);
            }
            assert_eq!(*calls.lock().unwrap(), 3);
            assert_eq!(*packets.lock().unwrap(), expected);
            assert_eq!(bridge.stats().sent, 3);
            summaries.push(latency.advance(WINDOW_US).unwrap());
        }
        assert_eq!(summaries[0], summaries[1]);
        assert_eq!(summaries[0].median_us, 11_000.0);
        assert_eq!(summaries[0].p95_us, 20_000);
        assert_eq!(summaries[0].count, 3);
    }

    #[test]
    fn does_not_count_device_lists_rejected_packets_or_failed_send_attempts() {
        let mut pipeline = pipeline(0);
        let mut latency = PoseLatency::new(0);
        let packets = Arc::new(Mutex::new(Vec::new()));
        let calls = Arc::new(Mutex::new(0));
        let mut bridge = BridgeOut::with_sink(SyntheticSink {
            accepted: VecDeque::from([true, false, true]),
            packets: Arc::clone(&packets),
            calls: Arc::clone(&calls),
        });
        let mut device_list = packet(0);
        device_list.payload = Payload::DeviceList(Vec::new());
        for packet in [
            device_list,
            packet(1),
            packet(2),
            Packet {
                session: 0,
                ..packet(3)
            },
        ] {
            assert!(
                send_measured_packet(
                    &mut bridge,
                    &packet,
                    1,
                    &mut pipeline,
                    &mut latency,
                    None,
                    None
                )
                .is_none()
            );
        }
        assert_eq!(*calls.lock().unwrap(), 3);
        assert_eq!(bridge.stats().sent, 2);
        assert_eq!(bridge.stats().dropped, 2);
        assert_eq!(packets.lock().unwrap().len(), 2);
        assert_eq!(latency.advance(WINDOW_US).unwrap().count, 1);
    }

    #[test]
    fn motion_output_copies_the_actual_pose_only_after_the_single_bridge_attempt() {
        use crate::motion_record::{OutputPose, Pose as MotionPose};
        for accepted in [true, false] {
            let mut pipeline = pipeline(0);
            let mut latency = PoseLatency::new(0);
            let packets = Arc::new(Mutex::new(Vec::new()));
            let calls = Arc::new(Mutex::new(0));
            let mut bridge = BridgeOut::with_sink(SyntheticSink {
                accepted: VecDeque::from([accepted]),
                packets,
                calls: Arc::clone(&calls),
            });
            let packet = packet(9);
            let mut row = MotionPose {
                t: 1234,
                slot: 'A',
                dev: Some(0),
                seq: 77,
                st: 2,
                fl: 0,
                p: Some([0.1; 3]),
                q: Some([1.0, 0.0, 0.0, 0.0]),
                v: Some([0.0; 3]),
                w: Some([0.0; 3]),
                tt: 1,
                out: None,
            };
            assert!(row.out.is_none());
            assert_eq!(*calls.lock().unwrap(), 0);
            send_measured_packet(
                &mut bridge,
                &packet,
                1234,
                &mut pipeline,
                &mut latency,
                Some(&mut row),
                None,
            );
            assert_eq!(*calls.lock().unwrap(), 1);
            let Payload::Pose(pose) = &packet.payload else {
                unreachable!()
            };
            assert_eq!(row.out, Some(OutputPose::from(pose)));
            assert_eq!(
                row.out.unwrap().p.unwrap().map(f32::to_bits),
                pose.position.map(f32::to_bits)
            );
            assert_eq!(
                row.out.unwrap().q.unwrap().map(f32::to_bits),
                pose.rotation.map(f32::to_bits)
            );
            assert_eq!(bridge.stats().sent, u64::from(accepted));
        }
    }
}

#[cfg(test)]
mod estimate_order_tests {
    use crate::{
        bridge_out::{BridgeOut, DatagramSink},
        config::{EstimateMode, EstimateSettings},
        run::{pipeline::Pipeline, send_measured_packet},
    };
    use openut_bridge::Payload;
    use openut_dongle::{
        decode::{DongleEvent, PoseSample},
        record::TrackerLabel,
    };
    use openut_space::{AxisMap, BodyRotation, Calibration};
    use std::num::NonZeroU32;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    struct ObservedSink(Arc<AtomicBool>);
    impl DatagramSink for ObservedSink {
        fn try_send(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.store(true, Ordering::SeqCst);
            Ok(bytes.len())
        }
    }

    struct SwitchableSink(Arc<AtomicBool>);
    impl DatagramSink for SwitchableSink {
        fn try_send(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.0.load(Ordering::SeqCst) {
                Err(std::io::ErrorKind::WouldBlock.into())
            } else {
                Ok(bytes.len())
            }
        }
    }

    #[test]
    fn switching_off_uses_the_last_accepted_send_despite_failed_prepared_packets() {
        let blocked = Arc::new(AtomicBool::new(false));
        let mut bridge = BridgeOut::with_sink(SwitchableSink(Arc::clone(&blocked)));
        let mut latency = super::PoseLatency::new(0);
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
        pipeline.set_calibration(AxisMap::IDENTITY, Calibration::IDENTITY);
        let mut sample = PoseSample {
            sequence: 0,
            tracking_status: 2,
            tracking_flags: 0,
            position_m: [0.0, 1.0, 0.0],
            rotation_wxyz: [1.0, 0.0, 0.0, 0.0],
            velocity_m_s: [0.0; 3],
            angular_velocity_rad_s: [0.0; 3],
            unknown_34_35: [0; 2],
            buttons_raw: 0,
            extra: vec![],
        };
        for at in 1..=3 {
            sample.sequence = at as u8;
            if at == 2 {
                sample.position_m[0] = 5.0;
                blocked.store(true, Ordering::SeqCst);
            }
            if at == 3 {
                sample.tracking_status = 4;
            }
            let event = DongleEvent::Pose {
                tracker: TrackerLabel('A'),
                sample: sample.clone(),
            };
            let packet = pipeline
                .apply_event(at, at, &event)
                .into_iter()
                .find(|packet| matches!(packet.payload, Payload::Pose(_)))
                .unwrap();
            send_measured_packet(
                &mut bridge,
                &packet,
                at,
                &mut pipeline,
                &mut latency,
                None,
                None,
            );
        }
        assert_eq!(bridge.stats().sent, 1);
        assert_eq!(bridge.stats().dropped, 2);
        pipeline.set_estimate_mode(EstimateMode::Hold, 4);
        let event = DongleEvent::Pose {
            tracker: TrackerLabel('A'),
            sample,
        };
        let pose = pipeline
            .apply_event(4, 4, &event)
            .into_iter()
            .find_map(|packet| {
                if let Payload::Pose(pose) = packet.payload {
                    Some(pose)
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(pose.position, [0.0, 1.0, 0.0]);
        assert_eq!(pose.state, openut_bridge::TrackingState::RotationOnly);
        assert_eq!(pose.velocity, [0.0; 3]);
    }

    #[test]
    fn runtime_learning_probe_is_called_only_after_the_fake_sink_has_returned() {
        let sent = Arc::new(AtomicBool::new(false));
        let learned = Arc::new(AtomicBool::new(false));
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
        pipeline.set_calibration(AxisMap::IDENTITY, Calibration::IDENTITY);
        let probe_sent = Arc::clone(&sent);
        let probe_learned = Arc::clone(&learned);
        pipeline.set_estimate_learn_probe(move || {
            assert!(probe_sent.load(Ordering::SeqCst));
            probe_learned.store(true, Ordering::SeqCst);
        });
        let event = DongleEvent::Pose {
            tracker: TrackerLabel('A'),
            sample: PoseSample {
                sequence: 0,
                tracking_status: 2,
                tracking_flags: 0,
                position_m: [0.0, 1.0, 0.0],
                rotation_wxyz: [1.0, 0.0, 0.0, 0.0],
                velocity_m_s: [0.0; 3],
                angular_velocity_rad_s: [0.0; 3],
                unknown_34_35: [0; 2],
                buttons_raw: 0,
                extra: vec![],
            },
        };
        let packet = pipeline
            .apply_event(1, 1, &event)
            .into_iter()
            .find(|packet| matches!(packet.payload, Payload::Pose(_)))
            .unwrap();
        assert!(!learned.load(Ordering::SeqCst));
        let mut bridge = BridgeOut::with_sink(ObservedSink(sent));
        let mut latency = super::PoseLatency::new(0);
        send_measured_packet(
            &mut bridge,
            &packet,
            1,
            &mut pipeline,
            &mut latency,
            None,
            None,
        );
        assert!(learned.load(Ordering::SeqCst));
    }
}

#[cfg(test)]
mod estimate_idle_tests {
    use crate::{
        config::{EstimateMode, EstimateSettings},
        run::{pipeline::Pipeline, take_estimate_events_for_recording},
    };
    use openut_dongle::{
        decode::{DongleEvent, PoseSample},
        record::TrackerLabel,
        run::Stamp,
    };
    use openut_space::{AxisMap, BodyRotation, Calibration};
    use std::num::NonZeroU32;

    #[test]
    fn estimator_events_without_a_capture_remain_pending_for_the_next_real_stamp() {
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
        pipeline.set_calibration(AxisMap::IDENTITY, Calibration::IDENTITY);
        let event = DongleEvent::Pose {
            tracker: TrackerLabel('A'),
            sample: PoseSample {
                sequence: 0,
                tracking_status: 2,
                tracking_flags: 0,
                position_m: [0.0, 1.0, 0.0],
                rotation_wxyz: [1.0, 0.0, 0.0, 0.0],
                velocity_m_s: [0.0; 3],
                angular_velocity_rad_s: [0.0; 3],
                unknown_34_35: [0; 2],
                buttons_raw: 0,
                extra: vec![],
            },
        };
        pipeline.apply_event(1, 1, &event);
        pipeline.learn_estimate_after_send();
        pipeline.take_estimate_events();
        pipeline.mark_motion_space_change();
        assert!(take_estimate_events_for_recording(&mut pipeline, None, true).is_empty());
        pipeline.set_estimate_mode(EstimateMode::Hold, 2);
        let events = take_estimate_events_for_recording(
            &mut pipeline,
            Some(Stamp {
                mono_us: 2,
                wall_ms: 0,
            }),
            true,
        );
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event, "reset");
        assert_eq!(events[0].reason.as_deref(), Some("space_change"));
        assert!(pipeline.take_estimate_events().is_empty());
    }
}
