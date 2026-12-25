//! A deterministic clock and manually released budget exercise the shared writer.
use super::*;
use crate::motion_record::{AngularVelocity, BodyOrigin, Settings, SpaceCause};

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-motion-writer-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn at(t: u64) -> Stamp {
    Stamp {
        mono_us: t,
        wall_ms: 1_767_225_600_000 + (t / 1000) as i64,
    }
}
fn space(scale: f64) -> motion::Space {
    motion::Space {
        t: 0,
        cause: SpaceCause::Start,
        axis_map: "+x+y+z".into(),
        calibration: Some(motion::Calibration {
            yaw_rad: 0.0,
            translation: [0.0; 3],
            scale,
        }),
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
fn pose(t: u64) -> MotionRow {
    MotionRow::Pose(motion::Pose {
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
        tt: 0,
        out: None,
    })
}
fn message(row: MotionRow) -> Message {
    Message {
        input: Input::Motion(row.clone(), at(row.t().unwrap())),
        gap: 0,
    }
}
fn rows(directory: &Path) -> Vec<Vec<MotionRow>> {
    let mut paths: Vec<_> = fs::read_dir(directory)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .collect();
    paths.sort();
    paths
        .iter()
        .map(|p| {
            fs::read_to_string(p)
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect()
        })
        .collect()
}

fn replay(scenario: impl FnMut(&mut Session<'_>, &Budget, &Cleaner)) -> Vec<Vec<MotionRow>> {
    replay_with_segment_us(1000, scenario)
}
fn replay_with_segment_us(
    segment_us: u64,
    mut scenario: impl FnMut(&mut Session<'_>, &Budget, &Cleaner),
) -> Vec<Vec<MotionRow>> {
    let directory = Directory::new();
    let budget = Budget::new(0, 100_000);
    let active = Mutex::new(None);
    let (sender, receiver) = mpsc::sync_channel(2);
    let (notices, _) = mpsc::channel();
    let config = Config {
        motion: Some(MotionConfig {
            settings: settings(),
            initial_space: space(1.0),
            dongle_session: None,
        }),
        limits: Limits {
            segment_bytes: 8000,
            footer_bytes: 512,
            resume_bytes: 1024,
            segment_us,
            ..Limits::default()
        },
        space: Arc::new(|_| None),
        ..Config::default()
    };
    let args = Args {
        session_name: SessionName::default(),
        local: directory.0.clone(),
        at: at(0),
        device: Device {
            vid: 0,
            pid: 0,
            interface: 0,
            usage_page: 0,
            usage: 0,
        },
        hub: false,
        receiver,
        notices,
        ending: Arc::new(Mutex::new(Finish {
            at: at(100),
            reason: EndReason::Complete,
            gap: 0,
        })),
        cleanup_stop: Arc::new(AtomicBool::new(false)),
        dropped: Arc::new(AtomicU64::new(0)),
        config,
    };
    let (cleaner_sender, _) = mpsc::sync_channel(1);
    let cleaner = Cleaner {
        sender: cleaner_sender,
        generation: Arc::new(AtomicU64::new(0)),
        stop: args.cleanup_stop.clone(),
        thread: None,
    };
    let header = motion::Header::new(
        "test",
        "synthetic".into(),
        at(0).wall_ms as u64,
        Some("dongle-synthetic-2".into()),
        settings(),
    );
    let mut session = Session {
        motion: Some(MotionState {
            latest_space: Some(space(1.0)),
            ..MotionState::default()
        }),
        root: &directory.0,
        directory: directory.0.clone(),
        name: "synthetic".into(),
        header_line: motion_line(&MotionRow::Header(header)).unwrap(),
        index: 0,
        segment: None,
        budget: &budget,
        active: &active,
        cleaner: &cleaner,
        args: &args,
        decoder: Decoder::default(),
        last_us: 0,
        last_wall: at(0).wall_ms,
        last_tick: 0,
        reports: 0,
        malformed: 0,
        reversed: 0,
        gap: 0,
        paused_generation: 0,
        paused: false,
    };
    session.open(0).unwrap();
    scenario(&mut session, &budget, &cleaner);
    session
        .close(session.last_us, session.last_wall, EndReason::Complete)
        .unwrap();
    drop(sender);
    rows(&directory.0)
}

#[test]
fn every_rotated_motion_segment_starts_with_the_same_header_and_latest_space() {
    let files = replay(|session, _, _| {
        for t in [1, 1001, 2001] {
            session.process(message(pose(t))).unwrap();
        }
    });
    assert_eq!(files.len(), 3);
    for rows in &files {
        assert_eq!(rows[0], files[0][0]);
        assert!(matches!(&rows[1],MotionRow::Space(s) if s.calibration.unwrap().scale==1.0));
        assert!(matches!(&rows.last().unwrap(), MotionRow::Footer(_)));
    }
    assert!(
        matches!(&files[0].last().unwrap(),MotionRow::Footer(f) if f.reason==motion::FooterReason::Duration && f.lines.get("pose")==Some(&1))
    );
}

#[test]
fn budget_pause_keeps_unwritten_space_then_resumes_header_space_gap_pose() {
    use crate::run::pipeline::Pipeline;
    use openut_space::{AxisMap, BodyRotation, Calibration as Transform, Vec3};
    let mut pipeline = Pipeline::new(
        std::num::NonZeroU32::MIN,
        0,
        AxisMap::IDENTITY,
        BodyRotation::IDENTITY,
    )
    .with_identify_wait_ms(0);
    pipeline.enable_motion_recording();
    let sample = |pipeline: &mut Pipeline, t| {
        let event = openut_dongle::decode::DongleEvent::Pose {
            tracker: openut_dongle::record::TrackerLabel('A'),
            sample: openut_dongle::decode::PoseSample {
                sequence: t as u8,
                tracking_status: 2,
                tracking_flags: 0,
                position_m: [0.25, 0.5, 0.75],
                rotation_wxyz: [1.0, 0.0, 0.0, 0.0],
                velocity_m_s: [0.0; 3],
                angular_velocity_rad_s: [0.0; 3],
                unknown_34_35: [0, 0],
                buttons_raw: 0,
                extra: vec![],
            },
        };
        let packets = pipeline.apply_event(t, t, &event);
        let mut row = pipeline.take_motion_pose().unwrap();
        for packet in packets {
            if let openut_bridge::Payload::Pose(sent) = packet.payload {
                row.out = Some(motion::OutputPose::from(&sent));
            }
        }
        MotionRow::Pose(row)
    };
    let files = replay(|session, budget, cleaner| {
        session.process(message(sample(&mut pipeline, 1))).unwrap();
        let pressure = budget.remaining();
        assert!(budget.try_reserve(pressure));
        session.process(message(sample(&mut pipeline, 2))).unwrap();
        assert!(session.paused);
        pipeline.set_calibration(AxisMap::IDENTITY, Transform::new(0.0, Vec3::ZERO, 2.0));
        session
            .process(message(MotionRow::Space(
                pipeline.take_motion_space(3).unwrap(),
            )))
            .unwrap();
        session
            .process(message(MotionRow::Gap(motion::Gap::main_queue(4, 5, true))))
            .unwrap();
        session.process(message(sample(&mut pipeline, 5))).unwrap();
        budget.release(pressure);
        cleaner.generation.fetch_add(1, Ordering::Release);
        session.process(message(sample(&mut pipeline, 6))).unwrap();
    });
    assert_eq!(files.len(), 2);
    assert!(
        matches!(files[0].last().unwrap(),MotionRow::Footer(f) if f.reason==motion::FooterReason::Limit)
    );
    let resumed = &files[1];
    assert!(matches!(&resumed[0], MotionRow::Header(_)));
    assert!(
        matches!(&resumed[1],MotionRow::Space(s) if s.calibration.unwrap().scale==2.0 && s.t==6)
    );
    assert!(
        matches!(&resumed[2],MotionRow::Gap(g) if g.items==7 && g.reason==motion::GapReason::Limit && g.src.is_none() && g.space_lost.is_none())
    );
    assert!(matches!(&resumed[3],MotionRow::Pose(p) if p.t==6));

    let directory = Directory::new();
    let path = directory.0.join("synthetic");
    fs::create_dir_all(&path).unwrap();
    for (index, rows) in files.iter().enumerate() {
        let bytes: Vec<_> = rows
            .iter()
            .flat_map(|row| motion_line(row).unwrap())
            .collect();
        fs::write(
            path.join(format!("synthetic-{:03}.jsonl", index + 1)),
            bytes,
        )
        .unwrap();
    }
    let mut reader = motion::Reader::open(&path).unwrap();
    let mut checked = 0;
    for record in reader.by_ref() {
        let record = record.unwrap();
        let MotionRow::Pose(pose) = record.row else {
            continue;
        };
        let c = record.space.unwrap().calibration.unwrap();
        let input = pose.p.unwrap();
        let expected = Transform::new(
            c.yaw_rad,
            Vec3::new(c.translation[0], c.translation[1], c.translation[2]),
            c.scale,
        )
        .apply(openut_space::Pose {
            position: Vec3::new(
                f64::from(input[0]),
                f64::from(input[1]),
                f64::from(input[2]),
            ),
            rotation: openut_space::Quat::IDENTITY,
        });
        assert_eq!(
            pose.out.unwrap().p.unwrap().map(f32::to_bits),
            [
                expected.position.x as f32,
                expected.position.y as f32,
                expected.position.z as f32
            ]
            .map(f32::to_bits)
        );
        checked += 1;
    }
    assert_eq!(reader.stats().unknown_transform_poses, 0);
    assert_eq!(checked, 2);
}

#[test]
fn replacing_an_unwritten_space_counts_only_the_replaced_transform() {
    let files = replay(|session, budget, cleaner| {
        let pressure = budget.remaining();
        assert!(budget.try_reserve(pressure));
        session.process(message(pose(1))).unwrap();
        session
            .process(message(MotionRow::Space(motion::Space {
                t: 2,
                ..space(2.0)
            })))
            .unwrap();
        session
            .process(message(MotionRow::Space(motion::Space {
                t: 3,
                ..space(3.0)
            })))
            .unwrap();
        budget.release(pressure);
        cleaner.generation.fetch_add(1, Ordering::Release);
        session.process(message(pose(4))).unwrap();
    });
    assert!(matches!(&files[1][1],MotionRow::Space(s) if s.calibration.unwrap().scale==3.0));
    assert!(matches!(&files[1][2],MotionRow::Gap(g) if g.items==2));
}

#[test]
fn quiet_runtime_heartbeats_write_one_clock_per_minute_and_rotate_at_ten_minutes() {
    let files = replay_with_segment_us(600_000_000, |session, _, _| {
        for second in 0..=600 {
            let t = second * 1_000_000;
            session
                .process(Message {
                    input: Input::Idle(at(t)),
                    gap: 0,
                })
                .unwrap();
            // A second wakeup at exactly the same instant never duplicates a clock.
            session
                .process(Message {
                    input: Input::Idle(at(t)),
                    gap: 0,
                })
                .unwrap();
        }
    });
    assert_eq!(files.len(), 2);
    let clocks: Vec<_> = files
        .iter()
        .flatten()
        .filter_map(|row| {
            if let MotionRow::Clock(c) = row {
                Some(c.t)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        clocks,
        (1..=10)
            .map(|minute| minute * 60_000_000)
            .collect::<Vec<_>>()
    );
    assert!(
        matches!(files[0].last().unwrap(),MotionRow::Footer(f) if f.reason==motion::FooterReason::Duration)
    );
    assert!(matches!(&files[1][0], MotionRow::Header(_)));
    assert!(matches!(&files[1][1], MotionRow::Space(_)));
    assert!(matches!(&files[1][2],MotionRow::Clock(c) if c.t==600_000_000));
}

#[test]
fn row_and_idle_at_the_clock_boundary_share_one_clock_without_early_writes() {
    let files = replay_with_segment_us(600_000_000, |session, _, _| {
        session
            .process(Message {
                input: Input::Idle(at(59_999_999)),
                gap: 0,
            })
            .unwrap();
        assert!(!session.motion.as_ref().unwrap().lines.contains_key("clock"));
        session
            .process(message(MotionRow::Vr(motion::Vr {
                t: 60_000_000,
                dev: vec![],
            })))
            .unwrap();
        session
            .process(Message {
                input: Input::Idle(at(60_000_000)),
                gap: 0,
            })
            .unwrap();
        session
            .process(Message {
                input: Input::Idle(at(119_999_999)),
                gap: 0,
            })
            .unwrap();
        session
            .process(Message {
                input: Input::Idle(at(120_000_000)),
                gap: 0,
            })
            .unwrap();
        session
            .process(message(MotionRow::Vr(motion::Vr {
                t: 120_000_000,
                dev: vec![],
            })))
            .unwrap();
    });
    let clocks: Vec<_> = files
        .iter()
        .flatten()
        .filter_map(|row| {
            if let MotionRow::Clock(c) = row {
                Some(c.t)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(clocks, [60_000_000, 120_000_000]);
}

#[test]
fn discarded_clock_wakeups_while_paused_are_not_counted_as_collected_items() {
    let files = replay_with_segment_us(600_000_000, |session, budget, cleaner| {
        let pressure = budget.remaining();
        assert!(budget.try_reserve(pressure));
        session
            .process(Message {
                input: Input::Idle(at(60_000_000)),
                gap: 0,
            })
            .unwrap();
        assert!(session.paused);
        session
            .process(Message {
                input: Input::Idle(at(60_000_001)),
                gap: 0,
            })
            .unwrap();
        assert_eq!(session.motion.as_ref().unwrap().pending_limit, 0);
        budget.release(pressure);
        cleaner.generation.fetch_add(1, Ordering::Release);
        session
            .process(Message {
                input: Input::Idle(at(120_000_000)),
                gap: 0,
            })
            .unwrap();
    });
    assert!(
        !files
            .iter()
            .flatten()
            .any(|row| matches!(row, MotionRow::Gap(_)))
    );
    assert!(matches!(files.last().unwrap().last().unwrap(),MotionRow::Footer(f) if f.gap_items==0));
}
