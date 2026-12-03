use super::*;

fn latency_lines(calls: &[Call]) -> Vec<&str> {
    calls
        .iter()
        .filter_map(|call| match call {
            Call::Log(line) if line.starts_with("openut: latency ") => Some(line.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn frame_replay_counts_every_sample_without_changing_pose_values_or_order() {
    let fixture = Fixture::new(true);
    fixture.list(1, &["OpenUT-TestA"]);
    fixture.run(0);
    fixture.run(0);
    fixture.host.take();
    let mut expected = Vec::new();
    let mut received_us = 0;
    let mut seq = 2;
    for frame_us in [11_100, 22_200, 33_300, 44_400, 55_500] {
        while received_us <= frame_us {
            let packet = BridgePose {
                device: 0,
                state: if seq == 3 {
                    TrackingState::RotationOnly
                } else {
                    TrackingState::Tracked
                },
                age_us: 12_345,
                position: [seq as f32, -2.0, 3.5],
                rotation: [0.5, 0.5, -0.5, 0.5],
                velocity: [0.125, 0.25, 0.5],
                angular_velocity: [0.5, 0.25, -0.125],
            };
            fixture.inbox().push_packet(ReceivedPacket {
                packet: Packet {
                    session: 1,
                    seq,
                    payload: Payload::Pose(packet),
                },
                received_at: fixture.start + Duration::from_micros(received_us),
            });
            expected.push((
                FIRST_INDEX,
                Pose::from_packet(packet, Duration::from_micros(frame_us - received_us)),
            ));
            received_us += 8_000;
            seq += 1;
        }
        fixture
            .frame
            .run_frame(fixture.start + Duration::from_micros(frame_us));
    }
    let calls = fixture.host.take();
    assert!(latency_lines(&calls).is_empty());
    assert_eq!(poses(calls), expected);
    fixture.run(10_000);
    let calls = fixture.host.take();
    // Seven updates of the same tracker include multiple updates in one frame.
    assert_eq!(
        latency_lines(&calls),
        [
            "openut: latency runframe_interval_ms p50=11.1 p95=11.1 max=11.1 pose_wait_ms p50=6.2 p95=11.1 max=11.1 updates=7"
        ]
    );
    assert_eq!(poses(calls), [(FIRST_INDEX, Pose::invalid(false))]);
    fixture.run(20_000);
    assert!(latency_lines(&fixture.host.take()).is_empty());
    fixture.frame.cleanup(None, None);
}

#[test]
fn stale_disconnected_and_dropped_prepared_poses_do_not_count_as_updates() {
    let fixture = Fixture::new(true);
    fixture.list(1, &["OpenUT-TestA", "OpenUT-TestB"]);
    fixture.run(0);
    fixture.run(0);
    fixture.host.take();
    let weak = Arc::downgrade(&fixture.frame);
    fixture.host.hook(move |call| {
        if matches!(call, Call::Pose(FIRST_INDEX, _)) {
            let frame = weak.upgrade().unwrap();
            let device = lock(&frame.slots).get(1).unwrap();
            frame.deactivate(&device);
        }
    });
    fixture.pose(2, 0, 1.0);
    fixture.pose(3, 1, 2.0);
    fixture.run(10);
    assert_eq!(poses(fixture.host.take()).len(), 1);
    assert_eq!(fixture.frame.dropped_actions.load(Ordering::Relaxed), 1);
    fixture.run(501);
    assert_eq!(
        poses(fixture.host.take()),
        [(FIRST_INDEX, Pose::invalid(true))]
    );
    fixture.run(3_001);
    assert_eq!(
        poses(fixture.host.take()),
        [(FIRST_INDEX, Pose::invalid(false))]
    );
    fixture.run(10_000);
    let calls = fixture.host.take();
    let lines = latency_lines(&calls);
    assert_eq!(lines.len(), 1);
    assert!(lines[0].ends_with("pose_wait_ms p50=10.0 p95=10.0 max=10.0 updates=1"));
    fixture.frame.cleanup(None, None);
}

#[test]
fn frames_without_samples_do_not_emit_latency_lines() {
    let fixture = Fixture::new(true);
    fixture.list(1, &["OpenUT-TestA"]);
    for ms in [0, 1, 10_000, 20_000] {
        fixture.run(ms);
        assert!(latency_lines(&fixture.host.take()).is_empty());
    }
    fixture.frame.cleanup(None, None);
}
