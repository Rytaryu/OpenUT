use super::*;
use crate::motion_record::{AngularVelocity, BodyOrigin, SpaceCause, Vr};

fn space() -> Space {
    Space {
        t: 0,
        cause: SpaceCause::Start,
        axis_map: "+x+y+z".into(),
        calibration: None,
        body_rotation: "+x+y+z".into(),
        body_origin: BodyOrigin::Dongle,
        origin_offset: [0.0; 3],
    }
}
fn settings() -> Settings {
    Settings {
        send_velocity: false,
        angular_velocity: AngularVelocity::Off,
        extra_prediction_ms: 0,
        stop_horizon_ms: 0,
        estimate_mode: crate::config::EstimateMode::Hold,
        estimate_report: crate::config::EstimateReport::RotationOnly,
        estimate_runaway: false,
        estimate_method: crate::config::EstimateMethod::Joint,
        estimate_gate: crate::config::EstimateGate::Score,
        estimate_turn_torso_deg: 10,
        estimate_turn_foot_deg: 10,
        estimate_turn_undecided_deg: 10,
    }
}
fn at(mono_us: u64) -> Stamp {
    Stamp {
        mono_us,
        wall_ms: 1_767_225_600_000 + (mono_us / 1000) as i64,
    }
}
fn pose(t: u64) -> Pose {
    Pose {
        t,
        slot: 'A',
        dev: Some(0),
        seq: 1,
        st: 2,
        fl: 0,
        p: Some([1.0; 3]),
        q: Some([1.0, 0.0, 0.0, 0.0]),
        v: Some([0.0; 3]),
        w: Some([0.0; 3]),
        tt: 1,
        out: None,
    }
}

#[test]
fn client_full_queue_counts_rejected_items_before_the_next_row() {
    let (mut client, receiver) = ClientProducer::test_channel(2);
    for t in 0..4 {
        client.send(Row::Vr(Vr { t, dev: vec![] }));
    }
    assert_eq!(receiver.try_iter().count(), 2);
    client.send(Row::Vr(Vr { t: 10, dev: vec![] }));
    let rows: Vec<_> = receiver.try_iter().collect();
    assert!(
        matches!(&rows[0], Row::Gap(g) if g.items==2 && g.src==Some(crate::motion_record::GapSource::Client))
    );
    assert!(matches!(&rows[1], Row::Vr(v) if v.t==10));
}

#[test]
fn main_never_records_pose_before_the_pending_transform() {
    let (sender, receiver) = std::sync::mpsc::sync_channel(2);
    let mut main = MainProducer {
        output: Output {
            sender: Some(Transport::Test(sender)),
            dropped: Arc::new(AtomicU64::new(0)),
            at: at(100),
        },
        pending_space: Some(space()),
        pending_gap: 0,
        pending_settings: Default::default(),
        pending_starts: Vec::new(),
    };
    main.flush(at(200), Some(pose(200)));
    assert!(matches!(receiver.try_recv().unwrap(),Row::Space(s) if s.t==100));
    main.mark_space(Space {
        calibration: Some(crate::motion_record::Calibration {
            yaw_rad: 0.0,
            translation: [0.0; 3],
            scale: 2.0,
        }),
        ..space()
    });
    main.flush(at(300), Some(pose(300)));
    assert!(matches!(receiver.try_recv().unwrap(),Row::Pose(p) if p.t==100));
    assert!(
        matches!(receiver.try_recv().unwrap(),Row::Space(s) if s.calibration.unwrap().scale==2.0)
    );
    main.flush(at(400), Some(pose(400)));
    let rows: Vec<_> = receiver.try_iter().collect();
    assert!(matches!(&rows[0],Row::Gap(g) if g.items==1 && g.space_lost==Some(false)));
    assert!(matches!(&rows[1],Row::Pose(p) if p.t==300));
}

#[test]
fn motion_limits_reserve_two_segments_and_keep_thirty_days() {
    let limits = Limits {
        total_bytes: TOTAL_BYTES,
        retention_ms: RETENTION_MS,
        ..Limits::default()
    };
    assert_eq!(limits.cleanup_target(), 3968 * 1024 * 1024);
    assert_eq!(limits.retention_ms, 30 * 24 * 60 * 60 * 1000);
    assert_ne!(limits.total_bytes, Limits::default().total_bytes);
    let _ = settings();
}

struct Directory(std::path::PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-motion-live-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn config() -> Config {
    Config {
        motion: Some(MotionConfig {
            settings: settings(),
            initial_space: space(),
            dongle_session: None,
        }),
        space: Arc::new(|_| None),
        minimum_space: 0,
        finish_wait: std::time::Duration::from_secs(2),
        ..Config::default()
    }
}

#[test]
fn actual_file_has_matching_dongle_session_and_preserves_wire_values() {
    let directory = Directory::new();
    let dongle = Recording::open_with(
        &directory.0,
        at(123),
        dummy_device(),
        false,
        Config {
            space: Arc::new(|_| None),
            minimum_space: 0,
            ..Config::default()
        },
    )
    .unwrap();
    let mut cfg = config();
    cfg.motion.as_mut().unwrap().dongle_session = Some(dongle.session_name());
    let recording = MotionRecording::open_with(&directory.0, at(123), space(), cfg).unwrap();
    let mut main = recording.main();
    let mut client = recording.client();
    let expected = pose(456);
    main.flush(at(456), Some(expected.clone()));
    client.send(Row::Vr(Vr {
        t: 790,
        dev: vec![],
    }));
    drop(main);
    drop(client);
    let notices = recording.finish(at(1000), EndReason::Complete);
    assert!(
        notices
            .iter()
            .any(|line| line.starts_with("動きの記録を始めました（motion\\"))
    );
    assert!(
        notices
            .iter()
            .any(|line| line.contains("入らなかった項目 0 件"))
    );
    let dongle_name = dongle.session_name().get().unwrap();
    dongle.finish_and_join(at(1000), EndReason::Complete);
    let root = directory.0.join("OpenUT/motion");
    let session = std::fs::read_dir(root)
        .unwrap()
        .find_map(|entry| {
            let entry = entry.unwrap();
            entry.file_type().unwrap().is_dir().then_some(entry.path())
        })
        .unwrap();
    let file = std::fs::read_dir(&session)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let rows: Vec<Row> = std::fs::read_to_string(file)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(
        matches!(&rows[0],Row::Header(header) if header.dongle_session.as_deref()==Some(&dongle_name))
    );
    assert!(matches!(&rows[1], Row::Space(_)));
    let recorded = rows
        .iter()
        .find_map(|row| {
            if let Row::Pose(p) = row {
                Some(p)
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(recorded, &Pose { t: 333, ..expected });
    assert!(rows.iter().any(|row| matches!(row,Row::Vr(v) if v.t==667)));
    let mut reader = crate::motion_record::Reader::open(&session).unwrap();
    let read: Vec<_> = reader.by_ref().collect::<Result<_, _>>().unwrap();
    assert!(!read.is_empty());
    assert_eq!(reader.stats().unknown_transform_poses, 0);
}

#[test]
fn runtime_defaults_reach_the_actual_motion_file_header() {
    use crate::config::{EstimateGate, EstimateMethod, RunConfig};

    let directory = Directory::new();
    let missing = directory.0.join("missing-config.toml");
    let invalid = RunConfig::parse_with_warning("[estimate]\nmethod=42\ngate='invalid'").unwrap();
    assert_eq!(invalid.1, Some(crate::config::ConfigWarning::Estimate));
    for (config, method, gate) in [
        (
            RunConfig::read(None).0,
            EstimateMethod::Ridge,
            EstimateGate::Turn,
        ),
        (
            RunConfig::read(Some(&missing)).0,
            EstimateMethod::Ridge,
            EstimateGate::Turn,
        ),
        (
            RunConfig::parse("").unwrap(),
            EstimateMethod::Ridge,
            EstimateGate::Turn,
        ),
        (
            RunConfig::parse("[estimate]").unwrap(),
            EstimateMethod::Ridge,
            EstimateGate::Turn,
        ),
        (invalid.0, EstimateMethod::Ridge, EstimateGate::Turn),
        (
            RunConfig::parse("[estimate]\nmethod='joint'\ngate='score'").unwrap(),
            EstimateMethod::Joint,
            EstimateGate::Score,
        ),
        (
            RunConfig::parse(
                "[estimate]\nturn_torso_deg=0\nturn_foot_deg=180\nturn_undecided_deg=7",
            )
            .unwrap(),
            EstimateMethod::Ridge,
            EstimateGate::Turn,
        ),
    ] {
        let output = Directory::new();
        let recording =
            MotionRecording::open(&output.0, at(123), None, super::settings(config), space())
                .unwrap();
        let session_name = recording.recording.session_name();
        let notices = recording.finish(at(1000), EndReason::Complete);
        assert!(
            notices
                .iter()
                .any(|line| line.starts_with("動きの記録を始めました（motion\\"))
        );
        // The root also contains .lock; use the writer's published session,
        // independent of the filesystem's directory-entry order.
        let session = output.0.join("OpenUT/motion").join(
            session_name
                .get()
                .expect("the writer must publish its session"),
        );
        let mut reader = crate::motion_record::Reader::open(&session).unwrap();
        let Row::Header(header) = reader.next().unwrap().unwrap().row else {
            panic!("the real writer must start with a header");
        };
        assert_eq!(header.settings.estimate_method, method);
        assert_eq!(header.settings.estimate_gate, gate);
        assert_eq!(header.settings.estimate_mode, config.estimate.mode);
        assert_eq!(header.settings.estimate_report, config.estimate.report);
        assert_eq!(header.settings.estimate_runaway, config.estimate.runaway);
        assert_eq!(
            header.settings.estimate_turn_torso_deg,
            config.estimate.turn_torso_deg
        );
        assert_eq!(
            header.settings.estimate_turn_foot_deg,
            config.estimate.turn_foot_deg
        );
        assert_eq!(
            header.settings.estimate_turn_undecided_deg,
            config.estimate.turn_undecided_deg
        );
        assert_eq!(header.version, 1);
        let value = serde_json::to_value(header).unwrap();
        assert_eq!(
            value["settings"]["estimate_method"],
            match method {
                EstimateMethod::Joint => "joint",
                EstimateMethod::Ridge => "ridge",
            }
        );
        assert_eq!(
            value["settings"]["estimate_gate"],
            match gate {
                EstimateGate::Score => "score",
                EstimateGate::Turn => "turn",
            }
        );
    }
}

#[test]
fn each_main_send_rejection_keeps_new_transform_before_recorded_poses() {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    for rejected in 0..3 {
        let rows = Arc::new(Mutex::new(Vec::new()));
        let accepts = Arc::new(Mutex::new(VecDeque::<bool>::new()));
        let sink_rows = rows.clone();
        let decisions = accepts.clone();
        let dropped = Arc::new(AtomicU64::new(0));
        let mut main = MainProducer {
            output: Output {
                sender: Some(Transport::Script(Box::new(move |row| {
                    if decisions.lock().unwrap().pop_front().unwrap_or(true) {
                        sink_rows.lock().unwrap().push(row);
                        Ok(())
                    } else {
                        Err(false)
                    }
                }))),
                dropped: dropped.clone(),
                at: at(0),
            },
            pending_space: Some(space()),
            pending_gap: 0,
            pending_settings: Default::default(),
            pending_starts: Vec::new(),
        };
        main.flush(at(1), Some(pose(1)));
        // Create a queue gap, then reject space, gap-before-space, or pose.
        accepts.lock().unwrap().push_back(false);
        main.flush(at(2), Some(pose(2)));
        main.mark_space(Space {
            calibration: Some(crate::motion_record::Calibration {
                yaw_rad: 0.0,
                translation: [0.0; 3],
                scale: 2.0,
            }),
            ..space()
        });
        let flags = match rejected {
            0 => vec![false],
            1 => vec![true, false],
            _ => vec![true, true, false],
        };
        accepts.lock().unwrap().extend(flags);
        main.flush(at(3), Some(pose(3)));
        main.flush(at(4), Some(pose(4)));
        let rows = rows.lock().unwrap();
        let mut scale = 1.0;
        for row in rows.iter() {
            match row {
                Row::Space(space) => scale = space.calibration.map_or(1.0, |c| c.scale),
                Row::Pose(pose) if pose.t >= 3 => assert_eq!(scale, 2.0),
                _ => {}
            }
        }
        assert!(rows.iter().any(|row| matches!(row,Row::Pose(p) if p.t==4)));
        assert_eq!(dropped.load(Ordering::Relaxed), 2);
    }
}

#[test]
fn disabled_cleanup_neither_creates_a_missing_root_nor_touches_dongle_recordings() {
    let directory = Directory::new();
    let mut cfg = config();
    cfg.cleanup_only = true;
    cfg.limits.retention_ms = 1;
    Recording::open_with(&directory.0, at(0), dummy_device(), false, cfg.clone())
        .unwrap()
        .finish_and_join(at(0), EndReason::Complete);
    assert!(!directory.0.join("OpenUT").exists());
    let motion = directory.0.join("OpenUT/motion/synthetic");
    let dongle = directory.0.join("OpenUT/dongle/sessions/synthetic");
    std::fs::create_dir_all(&motion).unwrap();
    std::fs::create_dir_all(&dongle).unwrap();
    for root in [&motion, &dongle] {
        let file = std::fs::File::create(root.join("synthetic-001.jsonl")).unwrap();
        use std::io::Write;
        (&file).write_all(b"private synthetic recording\n").unwrap();
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1))
            .unwrap();
    }
    Recording::open_with(&directory.0, at(0), dummy_device(), false, cfg)
        .unwrap()
        .finish_and_join(at(0), EndReason::Complete);
    assert!(!motion.join("synthetic-001.jsonl").exists());
    assert_eq!(
        std::fs::read(dongle.join("synthetic-001.jsonl")).unwrap(),
        b"private synthetic recording\n"
    );
}

#[test]
fn dongle_bytes_never_consume_the_motion_budget() {
    let directory = Directory::new();
    let dongle = directory.0.join("OpenUT/dongle/sessions/synthetic");
    std::fs::create_dir_all(&dongle).unwrap();
    std::fs::write(dongle.join("synthetic-001.jsonl"), vec![0; 100_000]).unwrap();
    let mut cfg = config();
    cfg.limits = Limits {
        total_bytes: 4000,
        segment_bytes: 2000,
        footer_bytes: 512,
        resume_bytes: 1024,
        ..Limits::default()
    };
    let recording = MotionRecording::open_with(&directory.0, at(0), space(), cfg).unwrap();
    let mut main = recording.main();
    main.flush(at(1), Some(pose(1)));
    drop(main);
    let notices = recording.finish(at(2), EndReason::Complete);
    assert!(
        notices
            .iter()
            .any(|line| line.starts_with("動きの記録を始めました"))
    );
    assert!(!notices.iter().any(|line| line.contains("上限に達した")));
    assert_eq!(
        std::fs::metadata(dongle.join("synthetic-001.jsonl"))
            .unwrap()
            .len(),
        100_000
    );
}

#[test]
fn failed_open_does_not_announce_that_motion_recording_started() {
    let directory = Directory::new();
    let mut cfg = config();
    cfg.minimum_space = 1000;
    cfg.space = Arc::new(|_| Some(999));
    let recording = MotionRecording::open_with(&directory.0, at(0), space(), cfg).unwrap();
    let notices = recording.finish(at(1), EndReason::Complete);
    assert!(
        notices
            .iter()
            .any(|line| line.contains("ディスクの空きが少ない"))
    );
    assert!(
        !notices
            .iter()
            .any(|line| line.starts_with("動きの記録を始めました"))
    );
    assert!(!notices.iter().any(|line| line.contains("1.234567")));
}

#[test]
fn a_stalled_motion_writer_never_blocks_producers_or_unbounded_shutdown() {
    use std::sync::{Condvar, Mutex};
    struct Stall {
        state: Arc<(Mutex<(bool, bool)>, Condvar)>,
    }
    impl super::super::recording::cleanup::FileOps for Stall {
        fn remove_file(&self, p: &Path) -> io::Result<()> {
            std::fs::remove_file(p)
        }
        fn rename(&self, a: &Path, b: &Path) -> io::Result<()> {
            std::fs::rename(a, b)
        }
        fn before_write(&self, _: &Path) -> io::Result<()> {
            let (lock, wake) = &*self.state;
            let mut state = lock.lock().unwrap();
            state.0 = true;
            wake.notify_all();
            while !state.1 {
                state = wake.wait(state).unwrap();
            }
            Ok(())
        }
    }
    let directory = Directory::new();
    let state = Arc::new((Mutex::new((false, false)), Condvar::new()));
    let mut cfg = config();
    cfg.files = Arc::new(Stall {
        state: state.clone(),
    });
    cfg.capacity = 2;
    cfg.finish_wait = std::time::Duration::from_millis(10);
    let recording = MotionRecording::open_with(&directory.0, at(0), space(), cfg).unwrap();
    {
        let (lock, wake) = &*state;
        let mut state = lock.lock().unwrap();
        while !state.0 {
            let (next, timed) = wake
                .wait_timeout(state, std::time::Duration::from_secs(2))
                .unwrap();
            state = next;
            assert!(!timed.timed_out());
        }
    }
    let mut main = recording.main();
    let mut client = recording.client();
    for t in 0..1000 {
        main.flush(at(t), Some(pose(t)));
        client.send(Row::Vr(Vr { t, dev: vec![] }));
    }
    let began = std::time::Instant::now();
    let notices = recording.finish(at(1000), EndReason::Complete);
    assert!(began.elapsed() < std::time::Duration::from_secs(1));
    assert!(notices.iter().any(|line| line.contains("待ち時間を過ぎた")));
    drop(main);
    drop(client);
    {
        let (lock, wake) = &*state;
        lock.lock().unwrap().1 = true;
        wake.notify_all();
    }
}

#[test]
fn pipeline_queue_rejections_replay_with_bit_exact_transforms_and_unchanged_bridge_stream() {
    use crate::run::pipeline::Pipeline;
    use openut_dongle::decode::{DongleEvent, PoseSample};
    use openut_dongle::record::TrackerLabel;
    use openut_space::{AxisMap, BodyRotation, Calibration, Quat, Vec3};
    use std::collections::VecDeque;
    use std::num::NonZeroU32;
    use std::sync::Mutex;
    for rejected in 0..3 {
        let directory = Directory::new();
        let rows = Arc::new(Mutex::new(Vec::new()));
        let accepts = Arc::new(Mutex::new(VecDeque::<bool>::new()));
        let mut recorded = Pipeline::new(
            NonZeroU32::MIN,
            0,
            AxisMap::IDENTITY,
            BodyRotation::IDENTITY,
        )
        .with_identify_wait_ms(0);
        let mut baseline = Pipeline::new(
            NonZeroU32::MIN,
            0,
            AxisMap::IDENTITY,
            BodyRotation::IDENTITY,
        )
        .with_identify_wait_ms(0);
        recorded.enable_motion_recording();
        let sink_rows = rows.clone();
        let decisions = accepts.clone();
        let mut main = MainProducer {
            output: Output {
                sender: Some(Transport::Script(Box::new(move |row| {
                    if decisions.lock().unwrap().pop_front().unwrap_or(true) {
                        sink_rows.lock().unwrap().push(row);
                        Ok(())
                    } else {
                        Err(false)
                    }
                }))),
                dropped: Arc::new(AtomicU64::new(0)),
                at: at(0),
            },
            pending_space: Some(recorded.motion_space(0, SpaceCause::Start)),
            pending_gap: 0,
            pending_settings: Default::default(),
            pending_starts: Vec::new(),
        };
        let mut baseline_packets = Vec::new();
        let mut recorded_packets = Vec::new();
        for i in 0..6_u8 {
            let t = 1000 + u64::from(i) * 8000;
            if i == 1 {
                accepts.lock().unwrap().push_back(false);
            }
            if i == 2 {
                let calibration = Calibration::new(0.0, Vec3::ZERO, 2.0);
                recorded.set_calibration(AxisMap::IDENTITY, calibration);
                baseline.set_calibration(AxisMap::IDENTITY, calibration);
                accepts.lock().unwrap().extend(match rejected {
                    0 => vec![false],
                    1 => vec![true, false],
                    _ => vec![true, true, false],
                });
            }
            let event = DongleEvent::Pose {
                tracker: TrackerLabel('A'),
                sample: PoseSample {
                    sequence: i,
                    tracking_status: 2,
                    tracking_flags: 0,
                    position_m: [0.25 + f32::from(i) * 0.01, 0.5, 0.75],
                    rotation_wxyz: [1.0, 0.0, 0.0, 0.0],
                    velocity_m_s: [0.0; 3],
                    angular_velocity_rad_s: [0.0; 3],
                    unknown_34_35: [0, 0],
                    buttons_raw: 0,
                    extra: vec![],
                },
            };
            let packets = recorded.apply_event(t, t, &event);
            let other = baseline.apply_event(t, t, &event);
            let mut row = recorded.take_motion_pose().unwrap();
            // The fake bridge accepts exactly the same packets as production.
            for packet in &packets {
                recorded_packets.push(openut_bridge::encode(packet).unwrap());
                if let openut_bridge::Payload::Pose(sent) = &packet.payload {
                    row.out = Some(crate::motion_record::OutputPose::from(sent));
                }
            }
            for packet in &other {
                baseline_packets.push(openut_bridge::encode(packet).unwrap());
            }
            if let Some(space) = recorded.take_motion_space(t) {
                main.mark_space(space);
            }
            main.flush(at(t), Some(row));
        }
        assert_eq!(recorded_packets, baseline_packets);
        let rows = rows.lock().unwrap();
        let mut bytes = serde_json::to_vec(&Row::Header(crate::motion_record::Header::new(
            "test",
            "synthetic".into(),
            at(0).wall_ms as u64,
            None,
            settings(),
        )))
        .unwrap();
        bytes.push(b'\n');
        for row in rows.iter() {
            serde_json::to_writer(&mut bytes, row).unwrap();
            bytes.push(b'\n');
        }
        let path = directory.0.join("synthetic.jsonl");
        std::fs::write(&path, bytes).unwrap();
        let mut reader = crate::motion_record::Reader::open(&path).unwrap();
        let mut checked = 0;
        for record in reader.by_ref() {
            let record = record.unwrap();
            let Row::Pose(pose) = record.row else {
                continue;
            };
            let space = record.space.unwrap();
            let Some(out) = pose.out else {
                panic!("tracked synthetic pose did not reach the fake bridge")
            };
            let p = pose.p.unwrap();
            let q = pose.q.unwrap();
            let c = space.calibration.map_or(Calibration::IDENTITY, |c| {
                Calibration::new(
                    c.yaw_rad,
                    Vec3::new(c.translation[0], c.translation[1], c.translation[2]),
                    c.scale,
                )
            });
            let input = openut_space::Pose {
                position: Vec3::new(f64::from(p[0]), f64::from(p[1]), f64::from(p[2])),
                rotation: Quat::new(
                    f64::from(q[0]),
                    f64::from(q[1]),
                    f64::from(q[2]),
                    f64::from(q[3]),
                ),
            };
            let expected = c.apply(input);
            assert_eq!(
                out.p.unwrap().map(f32::to_bits),
                [
                    expected.position.x as f32,
                    expected.position.y as f32,
                    expected.position.z as f32
                ]
                .map(f32::to_bits)
            );
            assert_eq!(
                out.q.unwrap().map(f32::to_bits),
                [
                    expected.rotation.w as f32,
                    expected.rotation.x as f32,
                    expected.rotation.y as f32,
                    expected.rotation.z as f32
                ]
                .map(f32::to_bits)
            );
            checked += 1;
        }
        assert!(checked >= 3);
        assert_eq!(reader.stats().unknown_transform_poses, 0);
        assert!(
            rows.iter()
                .any(|row| matches!(row,Row::Gap(g) if g.space_lost==Some(rejected!=2)))
        );
    }
}

#[test]
fn a_short_session_reports_typed_start_even_when_first_observed_at_shutdown() {
    let directory = Directory::new();
    let recording = MotionRecording::open_with(&directory.0, at(0), space(), config()).unwrap();
    let (lines, started) = recording.finish_with_started(at(1), EndReason::Complete);
    assert!(started);
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("動きの記録を始めました"))
    );
}

#[cfg(unix)]
#[test]
fn motion_root_links_cannot_redirect_cleanup_into_dongle_recordings() {
    let directory = Directory::new();
    let dongle = directory.0.join("OpenUT/dongle/sessions/synthetic");
    std::fs::create_dir_all(&dongle).unwrap();
    let file = dongle.join("synthetic-001.jsonl");
    std::fs::write(&file, b"synthetic private bytes").unwrap();
    std::fs::File::open(&file)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH)
        .unwrap();
    std::os::unix::fs::symlink(
        directory.0.join("OpenUT/dongle/sessions"),
        directory.0.join("OpenUT/motion"),
    )
    .unwrap();
    let mut cfg = config();
    cfg.cleanup_only = true;
    cfg.limits.retention_ms = 1;
    let notices = Recording::open_with(&directory.0, at(0), dummy_device(), false, cfg)
        .unwrap()
        .finish_and_join(at(0), EndReason::Complete);
    assert!(notices.iter().any(|line| line.contains("InvalidData")));
    assert_eq!(std::fs::read(file).unwrap(), b"synthetic private bytes");
}

#[test]
fn a_rejected_internal_heartbeat_never_creates_a_queue_gap() {
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let dropped = Arc::new(AtomicU64::new(0));
    let mut main = MainProducer {
        output: Output {
            sender: Some(Transport::Worker(sender)),
            dropped: dropped.clone(),
            at: at(0),
        },
        pending_space: None,
        pending_gap: 0,
        pending_settings: Default::default(),
        pending_starts: Vec::new(),
    };
    main.flush(at(1), None);
    main.flush(at(2), None);
    assert!(matches!(receiver.try_recv().unwrap().input,Input::Idle(stamp) if stamp.mono_us==1));
    main.flush(at(3), Some(pose(3)));
    assert!(matches!(receiver.try_recv().unwrap().input,Input::Motion(Row::Pose(p),_) if p.t==3));
    assert_eq!(main.pending_gap, 0);
    assert_eq!(dropped.load(Ordering::Relaxed), 0);
}

fn estimate_event(t: u64) -> crate::motion_record::Est {
    crate::motion_record::Est {
        t,
        dev: 0,
        event: "start".into(),
        reference: Some("hmd".into()),
        score_mm: Some(12),
        offset_mm: 34,
        reason: None,
    }
}

fn setting_main(capacity: usize) -> (MainProducer, std::sync::mpsc::Receiver<Row>) {
    let (sender, receiver) = std::sync::mpsc::sync_channel(capacity);
    (
        MainProducer {
            output: Output {
                sender: Some(Transport::Test(sender)),
                dropped: Arc::new(AtomicU64::new(0)),
                at: at(100),
            },
            pending_space: None,
            pending_gap: 0,
            pending_settings: Default::default(),
            pending_starts: Vec::new(),
        },
        receiver,
    )
}

#[test]
fn settings_wait_for_a_pose_and_follow_gap_space_before_pose_and_est() {
    use crate::config::EstimateMode::{Estimate, Hold};
    let (mut main, receiver) = setting_main(16);
    main.mark_estimate_mode(Hold);
    main.mark_estimate_mode(Estimate);
    main.flush(at(150), None);
    assert!(receiver.try_recv().is_err());
    main.lose(3);
    main.mark_space(space());
    main.flush_with_est(at(200), Some(pose(200)), vec![estimate_event(200)]);
    let rows: Vec<_> = receiver.try_iter().collect();
    assert_eq!(rows.len(), 6);
    assert!(matches!(&rows[0], Row::Gap(gap) if gap.items == 3));
    assert!(matches!(&rows[1], Row::Space(_)));
    assert!(matches!(&rows[2], Row::Setting(row) if row.estimate_mode == Hold));
    assert!(matches!(&rows[3], Row::Setting(row) if row.estimate_mode == Estimate));
    assert!(matches!(&rows[4], Row::Pose(_)));
    assert!(matches!(&rows[5], Row::Est(_)));
    assert!(rows.iter().all(|row| row.t() == Some(100)));
    main.flush(at(300), Some(pose(300)));
    assert!(matches!(receiver.try_recv().unwrap(), Row::Pose(_)));
    assert!(receiver.try_recv().is_err(), "settings are emitted once");
}

#[test]
fn a_new_host_is_recorded_at_the_next_flush_even_without_a_pose() {
    let (mut main, receiver) = setting_main(16);
    main.mark_host(2);
    main.mark_estimate_mode(crate::config::EstimateMode::Hold);
    main.flush(at(150), None);
    let rows: Vec<_> = receiver.try_iter().collect();
    assert_eq!(rows, [Row::Host(Host { t: 50, dev: 2 })]);

    // The transform it was handled with comes first, its own pose later.
    main.mark_space(space());
    main.mark_host(0);
    main.flush(at(200), Some(pose(200)));
    let rows: Vec<_> = receiver.try_iter().collect();
    assert!(matches!(&rows[0], Row::Space(_)));
    assert_eq!(rows[1], Row::Host(Host { t: 100, dev: 0 }));
    assert!(matches!(&rows[2], Row::Setting(_)));
    assert!(matches!(&rows[3], Row::Pose(_)));
    assert_eq!(rows.len(), 4);
    main.flush(at(300), None);
    assert!(receiver.try_recv().is_err(), "a host row is emitted once");
}

#[test]
fn a_repeated_start_takes_the_place_of_a_host_row_and_is_counted_like_one() {
    let (mut main, receiver) = setting_main(16);
    main.mark_space(space());
    main.mark_restart(1);
    main.mark_host(2);
    main.mark_estimate_mode(crate::config::EstimateMode::Hold);
    main.flush(at(200), Some(pose(200)));
    let rows: Vec<_> = receiver.try_iter().collect();
    assert!(matches!(&rows[0], Row::Space(_)));
    assert_eq!(rows[1], Row::Restart(Restart { t: 100, dev: 1 }));
    assert_eq!(rows[2], Row::Host(Host { t: 100, dev: 2 }));
    assert!(matches!(&rows[3], Row::Setting(_)));
    assert!(matches!(&rows[4], Row::Pose(_)));
    assert_eq!(rows.len(), 5);
    // An input without a pose is enough, and the row is emitted once.
    main.mark_restart(0);
    main.flush(at(300), None);
    main.flush(at(400), None);
    let rows: Vec<_> = receiver.try_iter().collect();
    assert_eq!(rows, [Row::Restart(Restart { t: 200, dev: 0 })]);

    // A rejected row and a row without an input are counted, never late.
    let (mut main, receiver) = setting_main(1);
    main.output.send(Row::Vr(Vr { t: 0, dev: vec![] }), at(100));
    main.mark_restart(1);
    main.flush(at(200), None);
    main.mark_restart(1);
    main.discard_settings();
    assert_eq!(main.output.dropped.load(Ordering::Relaxed), 2);
    assert!(matches!(receiver.try_recv().unwrap(), Row::Vr(_)));
    main.flush(at(300), None);
    assert!(matches!(receiver.try_recv().unwrap(), Row::Gap(gap) if gap.items == 2));
}

#[test]
fn rejected_host_rows_are_counted_once_and_never_recorded_late() {
    for blocked_prefix in [None, Some("gap"), Some("space")] {
        let (mut main, receiver) = setting_main(1);
        main.output.send(Row::Vr(Vr { t: 0, dev: vec![] }), at(100));
        if blocked_prefix == Some("gap") {
            main.lose(4);
        }
        if blocked_prefix == Some("space") {
            main.mark_space(space());
        }
        main.mark_host(1);
        main.flush(at(200), None);
        let expected = if blocked_prefix == Some("gap") { 5 } else { 1 };
        assert_eq!(main.output.dropped.load(Ordering::Relaxed), expected);
        assert!(matches!(receiver.try_recv().unwrap(), Row::Vr(_)));
        main.flush(at(300), None);
        assert!(matches!(receiver.try_recv().unwrap(), Row::Gap(gap) if gap.items == expected));
    }
    // A shutdown before the flush leaves no input to date the row with.
    let (mut main, receiver) = setting_main(8);
    main.mark_host(1);
    main.discard_settings();
    main.flush(at(200), None);
    let rows: Vec<_> = receiver.try_iter().collect();
    assert!(matches!(rows.as_slice(), [Row::Gap(gap)] if gap.items == 1));
}

#[test]
fn rejected_settings_are_counted_with_pose_and_est_in_the_main_gap() {
    use crate::config::EstimateMode::{Estimate, Hold};
    for blocked_prefix in [None, Some("gap"), Some("space")] {
        let (mut main, receiver) = setting_main(1);
        // Keep the queue full through the whole attempted pose group.
        main.output.send(Row::Vr(Vr { t: 0, dev: vec![] }), at(100));
        if blocked_prefix == Some("gap") {
            main.lose(4);
        }
        if blocked_prefix == Some("space") {
            main.mark_space(space());
        }
        main.mark_estimate_mode(Hold);
        main.mark_estimate_mode(Estimate);
        main.flush_with_est(at(200), Some(pose(200)), vec![estimate_event(200)]);
        let expected = if blocked_prefix == Some("gap") { 8 } else { 4 };
        assert_eq!(main.output.dropped.load(Ordering::Relaxed), expected);
        assert!(main.pending_settings.is_empty());
        assert!(matches!(receiver.try_recv().unwrap(), Row::Vr(_)));
        main.flush(at(300), None);
        let Row::Gap(gap) = receiver.try_recv().unwrap() else {
            panic!("main gap")
        };
        assert_eq!(gap.items, expected);
        assert_eq!(gap.src, Some(crate::motion_record::GapSource::Main));
    }
}

#[test]
fn a_rejected_setting_does_not_block_an_independently_accepted_pose() {
    let accepted = Arc::new(std::sync::Mutex::new(Vec::new()));
    let saved = Arc::clone(&accepted);
    let mut main = setting_main(1).0;
    main.output.sender = Some(Transport::Script(Box::new(move |row| {
        if matches!(&row, Row::Setting(_)) {
            return Err(false);
        }
        saved.lock().unwrap().push(row);
        Ok(())
    })));
    main.mark_estimate_mode(crate::config::EstimateMode::Hold);
    main.flush(at(200), Some(pose(200)));
    main.flush(at(300), Some(pose(300)));
    let rows = accepted.lock().unwrap();
    assert!(matches!(&rows[0], Row::Pose(row) if row.t == 100));
    assert!(matches!(&rows[1], Row::Gap(row) if row.items == 1));
    assert!(matches!(&rows[2], Row::Pose(row) if row.t == 200));
}

#[test]
fn shutdown_counts_choices_without_assigning_them_to_unprocessed_captures() {
    let (mut main, receiver) = setting_main(8);
    main.mark_estimate_mode(crate::config::EstimateMode::Hold);
    main.discard_settings();
    main.flush(at(200), Some(pose(200)));
    let rows: Vec<_> = receiver.try_iter().collect();
    assert!(matches!(&rows[0], Row::Gap(gap) if gap.items == 1));
    assert!(matches!(&rows[1], Row::Pose(_)));
    assert_eq!(rows.len(), 2);
}

#[test]
fn estimate_records_follow_their_pose_and_both_kinds_of_rejection_count_in_main_gap() {
    for capacity in [1, 2] {
        let (sender, receiver) = std::sync::mpsc::sync_channel(capacity);
        let dropped = Arc::new(AtomicU64::new(0));
        let mut main = MainProducer {
            output: Output {
                sender: Some(Transport::Test(sender)),
                dropped: Arc::clone(&dropped),
                at: at(0),
            },
            pending_space: None,
            pending_gap: 0,
            pending_settings: Default::default(),
            pending_starts: Vec::new(),
        };
        if capacity == 1 {
            main.output.send(Row::Vr(Vr { t: 0, dev: vec![] }), at(0));
        }
        let events = vec![estimate_event(5), estimate_event(8)];
        main.flush_with_est(at(100), Some(pose(100)), events);
        let rows: Vec<_> = receiver.try_iter().collect();
        if capacity == 1 {
            assert_eq!(
                dropped.load(Ordering::Relaxed),
                3,
                "rejected pose also rejects both est events"
            );
            assert!(!rows.iter().any(|row| matches!(row, Row::Est(_))));
        } else {
            assert!(matches!(&rows[0], Row::Pose(p) if p.t==100));
            assert!(matches!(&rows[1], Row::Est(e) if e.t==100));
            assert_eq!(
                dropped.load(Ordering::Relaxed),
                1,
                "only second est row is rejected"
            );
        }
        main.flush_with_est(at(200), Some(pose(200)), Vec::new());
        let rows: Vec<_> = receiver.try_iter().collect();
        assert!(
            matches!(&rows[0], Row::Gap(g) if g.items==if capacity==1 {3}else{1} && g.src==Some(crate::motion_record::GapSource::Main))
        );
    }
}

#[test]
fn estimator_rows_round_trip_through_mr1_without_unknown_fields_or_coordinates() {
    use crate::motion_record::{DeviceClass, VrDevice, parse_line};
    let row = Row::Est(estimate_event(123));
    let bytes = serde_json::to_vec(&row).unwrap();
    let parsed = parse_line(&bytes).unwrap();
    assert_eq!(parsed.row, Some(row));
    assert_eq!(parsed.unknown_fields, 0);
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(value.as_object().unwrap().len(), 8);
    for field in ["p", "q", "position", "rotation", "x", "y", "z"] {
        assert!(value.get(field).is_none());
    }
    let mut hmd = VrDevice::new(0, DeviceClass::Hmd, None, true, true, 200);
    hmd.worn = Some(false);
    let row = Row::Vr(Vr {
        t: 0,
        dev: vec![hmd],
    });
    let parsed = parse_line(&serde_json::to_vec(&row).unwrap()).unwrap();
    assert_eq!(parsed.row, Some(row));
    assert_eq!(parsed.unknown_fields, 0);
    let old = br#"{"type":"header","format":"openut.motion-record","version":1,"tool":"openut 0.1.5","session":"20000101-000000","started_wall_ms":0,"dongle_session":null,"vr_rate_hz":60,"settings":{"send_velocity":true,"angular_velocity":"local","extra_prediction_ms":0,"stop_horizon_ms":0}}"#;
    let Row::Header(header) = parse_line(old).unwrap().row.unwrap() else {
        panic!("header");
    };
    assert_eq!(
        header.settings.estimate_mode,
        crate::config::EstimateMode::Hold
    );
    assert_eq!(
        header.settings.estimate_report,
        crate::config::EstimateReport::RotationOnly
    );
    assert!(!header.settings.estimate_runaway);
    let encoded = serde_json::to_value(header).unwrap();
    assert_eq!(encoded["settings"]["estimate_mode"], "hold");
    assert_eq!(encoded["settings"]["estimate_report"], "rotation_only");
    assert_eq!(encoded["settings"]["estimate_runaway"], false);
}

#[test]
fn shutdown_without_another_capture_counts_retained_estimates_without_emitting_est_rows() {
    for full in [false, true] {
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let dropped = Arc::new(AtomicU64::new(0));
        let mut main = MainProducer {
            output: Output {
                sender: Some(Transport::Test(sender)),
                dropped: Arc::clone(&dropped),
                at: at(0),
            },
            pending_space: None,
            pending_gap: 0,
            pending_settings: Default::default(),
            pending_starts: Vec::new(),
        };
        main.flush(at(1_000), Some(pose(1_000)));
        if !full {
            assert!(matches!(receiver.try_recv().unwrap(),Row::Pose(p) if p.t==1_000));
        }
        // A calibration reset occurred during an iteration with no capture.
        let mut event = estimate_event(1_000);
        event.event = "reset".into();
        event.reason = Some("calibration".into());
        main.finish_estimates(at(2_000), vec![event]);
        let rows: Vec<_> = receiver.try_iter().collect();
        assert!(!rows.iter().any(|row| matches!(row, Row::Est(_))));
        assert_eq!(
            dropped.load(Ordering::Relaxed),
            1,
            "the footer's shared loss total includes the retained reset even with a full queue"
        );
        if full {
            assert_eq!(main.pending_gap, 1);
            assert!(matches!(&rows[0],Row::Pose(p) if p.t==1_000));
        } else {
            assert_eq!(main.pending_gap, 0);
            assert!(
                matches!(&rows[0],Row::Gap(g) if g.t==2_000 && g.items==1 && g.src==Some(crate::motion_record::GapSource::Main))
            );
        }
    }
}
