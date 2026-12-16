//! Deterministic recordings captured with the pre-optimization worker.

use super::*;
use std::cell::Cell;
use std::sync::atomic::AtomicUsize;

thread_local! {
    pub(super) static ENCODED_LINES: Cell<usize> = const { Cell::new(0) };
}

const WALL: i64 = 1_767_225_600_000;

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-record-encoding-{}-{}",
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

#[derive(Clone, Copy, Debug)]
enum Scenario {
    Stream,
    Rotation,
    Resume,
    WriteFailure,
}
impl Scenario {
    fn name(self) -> &'static str {
        match self {
            Self::Stream => "stream",
            Self::Rotation => "rotation",
            Self::Resume => "resume",
            Self::WriteFailure => "write-failure",
        }
    }
}

struct FailOnce(AtomicUsize);
impl FileOps for FailOnce {
    fn remove_file(&self, path: &Path) -> io::Result<()> {
        fs::remove_file(path)
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }
    fn before_write(&self, _path: &Path) -> io::Result<()> {
        if self.0.fetch_add(1, Ordering::Relaxed) == 3 {
            Err(io::ErrorKind::PermissionDenied.into())
        } else {
            Ok(())
        }
    }
}

fn stamp(mono_us: u64) -> Stamp {
    Stamp {
        mono_us,
        wall_ms: WALL + (mono_us / 1_000) as i64,
    }
}
fn report(mono_us: u64, tracker: u8) -> Input {
    let mut pose = [0; 37];
    pose[20..22].copy_from_slice(&0x3c00_u16.to_le_bytes());
    pose[36] = 2;
    // Invented endpoints and poses; no physical device identifiers.
    let mut bytes = vec![0x28, 0xa0, 0, 0, 0xa0, 0, 0, 0, tracker + 1, 0x10, 1, 37];
    bytes.extend(pose);
    Input::Report(RawReport {
        mono_us,
        wall_ms: stamp(mono_us).wall_ms,
        bytes,
    })
}

fn replay(trackers: u8, scenario: Scenario) -> Vec<u8> {
    let directory = Directory::new();
    let budget = Budget::new(0, 1_000_000);
    let active = Mutex::new(None);
    let (_, receiver) = mpsc::channel();
    let (notices, observed) = mpsc::channel();
    let args = Args {
        session_name: SessionName::default(),
        local: directory.0.clone(),
        at: stamp(0),
        device: Device {
            vid: 1,
            pid: 2,
            interface: 0,
            usage_page: 1,
            usage: 2,
        },
        hub: false,
        receiver,
        notices,
        ending: Arc::new(Mutex::new(Finish {
            at: stamp(4_000_000),
            reason: EndReason::Complete,
            gap: 0,
        })),
        cleanup_stop: Arc::new(AtomicBool::new(false)),
        dropped: Arc::new(AtomicU64::new(11)),
        config: Config {
            limits: Limits {
                segment_bytes: if matches!(scenario, Scenario::Rotation) {
                    1_024
                } else {
                    64 * 1_024
                },
                segment_us: u64::MAX,
                footer_bytes: 512,
                resume_bytes: 4_096,
                ..Limits::default()
            },
            space: Arc::new(|_| None),
            files: if matches!(scenario, Scenario::WriteFailure) {
                Arc::new(FailOnce(AtomicUsize::new(0)))
            } else {
                Arc::new(cleanup::RealFiles)
            },
            ..Config::default()
        },
    };
    // No background cleaner: tests control its generation and freed space so
    // replay bytes cannot depend on worker scheduling or filesystem timing.
    let (sender, _) = mpsc::sync_channel(1);
    let cleaner = Cleaner {
        sender,
        generation: Arc::new(AtomicU64::new(0)),
        stop: Arc::clone(&args.cleanup_stop),
        thread: None,
    };
    let header = Header {
        tool: "openut synthetic-encoding-replay".to_owned(),
        mode: Mode::Record,
        started_wall_ms: WALL,
        device: args.device,
        server_running_at_start: false,
        anonymized: false,
    };
    let mut session = Session {
        motion: None,
        root: &directory.0,
        directory: directory.0.clone(),
        name: "synthetic".to_owned(),
        header_line: RecordWriter::new(Vec::new(), &header).unwrap().into_inner(),
        index: 0,
        segment: None,
        budget: &budget,
        active: &active,
        cleaner: &cleaner,
        args: &args,
        decoder: Decoder::default(),
        last_us: 0,
        last_wall: WALL,
        last_tick: 0,
        reports: 0,
        malformed: 0,
        reversed: 0,
        gap: 0,
        paused_generation: 0,
        paused: false,
    };
    assert!(session.open(0).unwrap());
    let mut failed = false;
    for round in 0..3 {
        for tracker in 0..trackers {
            let mono = round * 1_000_000 + u64::from(tracker) * 1_000;
            let message = Message {
                input: report(mono, tracker),
                gap: if round == 1 && tracker == 0 { 7 } else { 0 },
            };
            if let Err(error) = session.process(message) {
                assert!(matches!(scenario, Scenario::WriteFailure));
                assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
                session
                    .close(session.last_us, session.last_wall, EndReason::ReadError)
                    .unwrap();
                failed = true;
                break;
            }
        }
        if failed {
            break;
        }
        if round == 0 && matches!(scenario, Scenario::Resume) {
            let pressure = budget.remaining();
            assert!(budget.try_reserve(pressure));
            for mono in [10_000, 20_000] {
                assert!(
                    session
                        .process(Message {
                            input: report(mono, 0),
                            gap: 0,
                        })
                        .unwrap()
                );
            }
            assert!(session.paused);
            assert_eq!(session.gap, 2);
            budget.release(pressure);
            cleaner.generation.fetch_add(1, Ordering::Release);
        }
        assert!(
            session
                .process(Message {
                    input: Input::Idle(stamp(round * 1_000_000 + 500_000)),
                    gap: 0,
                })
                .unwrap()
        );
    }
    if !failed {
        session
            .close(4_000_000, stamp(4_000_000).wall_ms, EndReason::Complete)
            .unwrap();
    }
    let mut trace = Vec::new();
    for index in 1..=session.index {
        trace.extend(format!("--- segment {index} ---\n").bytes());
        let path = directory.0.join(format!("synthetic-{index:03}.jsonl"));
        let bytes = fs::read(path).unwrap();
        assert!(bytes.len() as u64 <= args.config.limits.segment_bytes);
        trace.extend(bytes);
    }
    let transitions: Vec<_> = observed
        .try_iter()
        .map(|notice| match notice {
            Notice::Paused(_) => "paused",
            Notice::Resumed(2) => "resumed:2",
            _ => panic!("unexpected synchronous replay notice"),
        })
        .collect();
    if matches!(scenario, Scenario::Resume) {
        assert_eq!(transitions, ["paused", "resumed:2"]);
    } else {
        assert!(transitions.is_empty());
    }
    trace
}

// Frozen before changing worker.rs at main 46a6fceb. Each fixture contains
// every segment's complete bytes, including its header, gaps and footer.
const CASES: [(u8, Scenario, &[u8], usize, usize); 8] = [
    (
        3,
        Scenario::Stream,
        include_bytes!("fixtures/stream-3.txt"),
        28,
        16,
    ),
    (
        5,
        Scenario::Stream,
        include_bytes!("fixtures/stream-5.txt"),
        40,
        22,
    ),
    (
        3,
        Scenario::Rotation,
        include_bytes!("fixtures/rotation-3.txt"),
        36,
        24,
    ),
    (
        5,
        Scenario::Rotation,
        include_bytes!("fixtures/rotation-5.txt"),
        54,
        36,
    ),
    (
        3,
        Scenario::Resume,
        include_bytes!("fixtures/resume-3.txt"),
        33,
        19,
    ),
    (
        5,
        Scenario::Resume,
        include_bytes!("fixtures/resume-5.txt"),
        45,
        25,
    ),
    (
        3,
        Scenario::WriteFailure,
        include_bytes!("fixtures/write-failure-3.txt"),
        7,
        4,
    ),
    (
        5,
        Scenario::WriteFailure,
        include_bytes!("fixtures/write-failure-5.txt"),
        7,
        4,
    ),
];

#[test]
fn replay_matches_preoptimization_bytes_for_three_and_five_trackers() {
    for (trackers, scenario, expected, _, _) in CASES {
        assert_eq!(
            replay(trackers, scenario),
            expected,
            "{trackers} {scenario:?}"
        );
    }
}

#[test]
fn replay_encodes_each_prepared_line_once() {
    for (trackers, scenario, _, before, after) in CASES {
        ENCODED_LINES.with(|count| count.set(0));
        let bytes = replay(trackers, scenario).len();
        let actual = ENCODED_LINES.with(Cell::get);
        assert_eq!(actual, after, "{trackers} {scenario:?}");
        assert!(after < before);
        println!(
            "{} {trackers} trackers: {bytes} trace bytes unchanged, line encodes {before} -> {actual}",
            scenario.name(),
        );
    }
}
