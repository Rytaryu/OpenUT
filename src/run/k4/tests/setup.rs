use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};

use openut_command::{Report, TrackerAddress};
use openut_core::display::{CalibrationView, MapView};
use openut_core::event::PoseStatus;
use openut_dongle::record::TrackerLabel;
use openut_runtime::setup::scan::{ProgressMode, ScanConfig, ScanSettings};
use openut_runtime::setup::{
    Failure, MapReport, Saving, Setup, SetupConfig, SetupGate, SetupInput, SetupOutput,
    SetupSendKind, Stage,
};
use openut_runtime::{ConnId, SendSeq as IntentSeq, Slot, Target};
use openut_space::Quat;

use crate::dongle_send::FeatureSink;
use crate::dongle_send::gate::HookPoint;
use crate::run::send_safety::{SafetyReason, SendSafety};

use super::*;

const SAVE_AT: u64 = 25_501;
const MOUNTED: Quat = Quat::new(
    std::f64::consts::FRAC_1_SQRT_2,
    -std::f64::consts::FRAC_1_SQRT_2,
    0.0,
    0.0,
);
const SAVE_TRACE: &str = include_str!("../../../../tests/replay/k6-setup/confirm-save.trace");
const TRIAL: SetupGate = SetupGate {
    feature_enabled: true,
    dongle_present: true,
    hub_running: false,
};

struct TestSetup {
    flow: Setup,
    pending: Vec<SetupSend>,
    receipts: Vec<(IntentSeq, SendOutcome)>,
}

impl TestSetup {
    fn feed(&mut self, at_ms: u64, input: SetupInput) {
        self.pending.extend(
            self.flow
                .apply(at_ms, input)
                .into_iter()
                .filter_map(|output| match output {
                    SetupOutput::Send(send) => Some(send),
                    _ => None,
                }),
        );
    }

    fn ready_to_save(host: SetupConnection) -> Self {
        let other = SetupConnection {
            target: Target {
                slot: Slot::new((host.target.slot.number() + 1) % Slot::COUNT as u8).unwrap(),
                label: TrackerLabel('B'),
            },
            conn: ConnId(u64::MAX),
        };
        let scan = ScanConfig::try_from(ScanSettings {
            progress: ProgressMode::Timer,
            area_timer: Duration::from_secs(1),
            ..ScanSettings::default()
        })
        .unwrap();
        let mut setup = Self {
            flow: Setup::new(SetupConfig {
                scan,
                ..SetupConfig::default()
            }),
            pending: Vec::new(),
            receipts: Vec::new(),
        };
        let target = |label: &str| match label {
            "A" => host,
            "B" => other,
            _ => panic!("unknown synthetic tracker"),
        };

        for line in SAVE_TRACE.lines().filter(|line| !line.starts_with('#')) {
            let columns: Vec<_> = line.split_ascii_whitespace().collect();
            let at_ms = columns[0].parse().unwrap();
            if at_ms > SAVE_AT {
                break;
            }
            let input = match &columns[1..] {
                ["gate"] => SetupInput::Gate(TRIAL),
                ["connect", label] => SetupInput::Connected(target(label)),
                ["host", label] => SetupInput::CurrentHost(Some(target(label))),
                ["start"] => SetupInput::Start,
                ["button", label] => SetupInput::Button(target(label)),
                ["pose", label, sample] => {
                    let (status, orientation) = match *sample {
                        "lost" => (PoseStatus::Lost, None),
                        "level" => (PoseStatus::Ok, Some(MOUNTED)),
                        "tilt" => {
                            let (sin, cos) = (-30.0_f64.to_radians()).sin_cos();
                            (
                                PoseStatus::Ok,
                                Some(Quat::new(cos, sin, 0.0, 0.0) * MOUNTED),
                            )
                        }
                        _ => panic!("unknown synthetic pose type"),
                    };
                    SetupInput::Pose {
                        connection: target(label),
                        status,
                        orientation,
                    }
                }
                ["tick"] => SetupInput::Tick,
                ["refined", label] => SetupInput::Refined(target(label)),
                ["quality", label] => SetupInput::MapQuality {
                    connection: target(label),
                    values: [70; 8],
                },
                ["map", label, value] => SetupInput::Map {
                    connection: target(label),
                    report: MapReport::Status(value.parse().unwrap()),
                },
                ["sent", kind] => {
                    let kind = match *kind {
                        "fw2" => SetupSendKind::Fw2,
                        "country" => SetupSendKind::WifiCountry,
                        "start" => SetupSendKind::StartMapping,
                        _ => panic!("unexpected synthetic receipt before save"),
                    };
                    let seq = setup
                        .pending
                        .iter()
                        .rfind(|send| send.kind == kind)
                        .unwrap()
                        .seq;
                    SetupInput::SendResult {
                        seq,
                        outcome: SendOutcome::Sent,
                    }
                }
                _ => panic!("unknown synthetic input"),
            };
            setup.feed(at_ms, input);
        }
        // Pure replay establishes the save state. Only its final intent uses the
        // fake worker, so no earlier send can satisfy the gate or sink assertions.
        setup
            .pending
            .retain(|send| send.kind == SetupSendKind::SaveMap);
        assert_eq!(setup.pending.len(), 1);
        assert_eq!(setup.flow.view().stage, Stage::Saving);
        setup
    }
}

impl SetupSender for TestSetup {
    fn take_sends(&mut self) -> Vec<SetupSend> {
        std::mem::take(&mut self.pending)
    }

    fn is_current(&self, send: SetupSend) -> bool {
        self.flow.is_current(send)
    }

    fn assemble(
        &self,
        send: SetupSend,
        _: &TrackerEvents,
        country: [u8; 2],
    ) -> Result<Vec<Report>, DropReason> {
        assert!(self.is_current(send));
        send.build(TrackerAddress::from_bytes([0, 0, 0, 0, 1]), country)
            .unwrap()
            .map_err(|_| DropReason::Stopped)
    }

    fn outcome(&mut self, at_ms: u64, seq: IntentSeq, outcome: SendOutcome) {
        self.receipts.push((seq, outcome));
        self.feed(at_ms, SetupInput::SendResult { seq, outcome });
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Boundary {
    BeforeGate,
    AfterAcceptance,
    SinkBlocked,
}

struct Pause {
    entered: mpsc::SyncSender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl Pause {
    fn wait(&self) {
        self.entered.send(()).unwrap();
        self.release.lock().unwrap().recv().unwrap();
    }
}

struct FakeSink {
    sends: Arc<AtomicUsize>,
    pause: Option<Arc<Pause>>,
}

impl FeatureSink for FakeSink {
    fn send(&mut self, _: &Report) -> bool {
        self.sends.fetch_add(1, Ordering::Relaxed);
        if let Some(pause) = &self.pause {
            pause.wait();
        }
        false
    }
}

#[test]
fn an_out_of_scope_setup_intent_cannot_use_either_transport_entry() {
    struct UnbuildableSetup(TestSetup);

    impl SetupSender for UnbuildableSetup {
        fn take_sends(&mut self) -> Vec<SetupSend> {
            self.0.take_sends()
        }

        fn is_current(&self, send: SetupSend) -> bool {
            self.0.is_current(send)
        }

        fn assemble(
            &self,
            _: SetupSend,
            _: &TrackerEvents,
            _: [u8; 2],
        ) -> Result<Vec<Report>, DropReason> {
            panic!("scope rejection must precede setup report assembly")
        }

        fn outcome(&mut self, at_ms: u64, seq: IntentSeq, outcome: SendOutcome) {
            self.0.outcome(at_ms, seq, outcome);
        }
    }

    for generic_entry in [false, true] {
        let mut tracker = TrackerEvents::trial();
        tracker.start(0);
        let host = fixture()
            .iter()
            .find_map(|report| {
                tracker.report(report);
                tracker
                    .current()
                    .connections
                    .iter()
                    .enumerate()
                    .find_map(|(index, conn)| {
                        Some(SetupConnection {
                            target: Target {
                                slot: Slot::new(index as u8)?,
                                label: TrackerLabel('A'),
                            },
                            conn: (*conn)?,
                        })
                    })
            })
            .expect("synthetic tracker connection");
        let mut setup = UnbuildableSetup(TestSetup::ready_to_save(host));
        let intent = setup.0.pending[0];
        assert!(setup.is_current(intent));
        let send = crate::run::k4::setup_send(intent);
        assert_eq!(send.valid.check(send.target, &tracker.current()), Ok(()));
        let outputs = if generic_entry {
            setup.0.pending.clear();
            vec![Output::Send(send)]
        } else {
            Vec::new()
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(SendGate::with_features(
            tracker.current(),
            openut_command::FeatureSet::all().restricted_to(&[
                openut_command::Operation::Tracking,
                openut_command::Operation::Pairing,
            ]),
        ));
        let worker = SendWorker::spawn(Arc::clone(&gate), {
            let sends = Arc::clone(&calls);
            move || Some(FakeSink { sends, pause: None })
        })
        .unwrap();
        let mut transport = K4Transport::with_worker(0, gate, worker, CameraRate::Hz50, *b"FR");
        transport.step_with_setup(SAVE_AT, 0, &mut tracker, outputs, &mut setup);
        assert!(!transport.needs_tick());
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        assert_eq!(
            setup.0.receipts,
            [(
                intent.seq,
                SendOutcome::Dropped(DropReason::CommandNotAllowed)
            )]
        );
        let logs = transport.take_logs();
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].id, CommandId::Tc33);
        assert_eq!(
            logs[0].action,
            LogAction::Dropped {
                reason: DropReason::CommandNotAllowed,
                site: crate::dongle_send::queue::CheckSite::Queue,
            }
        );
        assert!(logs[0].to_string().contains("許していない命令"));
        transport.stop_with_setup(SAVE_AT + 1, &mut tracker, &mut setup);
    }
}

#[test]
fn stops_at_the_save_gate_boundary_even_while_a_map_report_is_pending() {
    for boundary in [
        Boundary::BeforeGate,
        Boundary::AfterAcceptance,
        Boundary::SinkBlocked,
    ] {
        let mut tracker = TrackerEvents::trial();
        tracker.start(0);
        let host = fixture()
            .iter()
            .find_map(|report| {
                tracker.report(report);
                tracker
                    .current()
                    .connections
                    .iter()
                    .enumerate()
                    .find_map(|(index, conn)| {
                        Some(SetupConnection {
                            target: Target {
                                slot: Slot::new(index as u8)?,
                                label: TrackerLabel('A'),
                            },
                            conn: (*conn)?,
                        })
                    })
            })
            .expect("synthetic tracker connection");
        let mut setup = TestSetup::ready_to_save(host);
        let intent = setup.pending[0];
        let sends = Arc::new(AtomicUsize::new(0));

        let (entered_tx, entered) = mpsc::sync_channel(1);
        let (release, release_rx) = mpsc::sync_channel(1);
        let pause = Arc::new(Pause {
            entered: entered_tx,
            release: Mutex::new(release_rx),
        });
        let gate_pause = Arc::clone(&pause);
        let gate = Arc::new(SendGate::with_hook(
            tracker.current(),
            openut_command::FeatureSet::all().restricted_to(&[
                openut_command::Operation::Tracking,
                openut_command::Operation::Setup,
            ]),
            move |point| {
                if matches!(
                    (boundary, point),
                    (Boundary::BeforeGate, HookPoint::BeforeCheckLock)
                        | (Boundary::AfterAcceptance, HookPoint::AfterAccept)
                ) {
                    gate_pause.wait();
                }
            },
        ));
        let worker = SendWorker::spawn(Arc::clone(&gate), {
            let sends = Arc::clone(&sends);
            move || {
                Some(FakeSink {
                    sends,
                    pause: (boundary == Boundary::SinkBlocked).then_some(pause),
                })
            }
        })
        .unwrap();
        let safety = SendSafety::new(Arc::clone(&gate));
        let mut transport = K4Transport::with_worker(0, gate, worker, CameraRate::Hz50, *b"FR");
        transport.step_with_setup(SAVE_AT, 0, &mut tracker, Vec::new(), &mut setup);
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            sends.load(Ordering::Relaxed),
            usize::from(boundary == Boundary::SinkBlocked),
        );
        assert!(setup.receipts.is_empty());

        safety.trip(SAVE_AT + 1, SafetyReason::HubAppeared);
        let notice = safety.notice().unwrap();
        assert_eq!(
            notice.started.map(|started| started.id),
            (boundary != Boundary::BeforeGate).then_some(intent.id()),
        );
        setup.feed(
            SAVE_AT + 1,
            SetupInput::Gate(SetupGate {
                hub_running: true,
                ..TRIAL
            }),
        );
        transport.stop_after_notice_with_setup(SAVE_AT + 1, &mut tracker, notice, &mut setup);
        setup.feed(
            SAVE_AT + 2,
            SetupInput::Map {
                connection: host,
                report: MapReport::Status(1),
            },
        );
        assert_eq!(setup.flow.view().saving, Some(Saving::Saving));
        assert!(setup.receipts.is_empty());

        let finish_at = if boundary == Boundary::SinkBlocked {
            setup.feed(SAVE_AT + 29_999, SetupInput::Tick);
            assert_eq!(setup.flow.view().stage, Stage::Saving);
            setup.feed(SAVE_AT + 30_000, SetupInput::Tick);
            assert_eq!(setup.flow.view().stage, Stage::SaveUnconfirmed);
            assert_eq!(setup.flow.view().saving, Some(Saving::Unknown));
            assert!(setup.receipts.is_empty());
            SAVE_AT + 30_001
        } else {
            SAVE_AT + 3
        };
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while transport.needs_tick() {
            assert!(Instant::now() < deadline, "fake save worker did not finish");
            transport.step_with_setup(finish_at, 0, &mut tracker, Vec::new(), &mut setup);
            thread::yield_now();
        }

        let before_gate = boundary == Boundary::BeforeGate;
        let expected = if before_gate {
            SendOutcome::Dropped(DropReason::Stopped)
        } else {
            SendOutcome::Failed
        };
        assert_eq!(setup.receipts, [(intent.seq, expected)]);
        assert_eq!(sends.load(Ordering::Relaxed), usize::from(!before_gate));
        let map = setup
            .flow
            .display(MapView::Ready, CalibrationView::Needed)
            .0;
        if before_gate {
            assert_eq!(setup.flow.view().failure, Some(Failure::HubRunning));
            assert_eq!(map, MapView::Needed);
        } else {
            assert_eq!(setup.flow.view().stage, Stage::SaveUnconfirmed);
            assert_eq!(setup.flow.view().saving, Some(Saving::Unknown));
            assert_eq!(map, MapView::Unconfirmed);
        }
        let logs = transport.take_logs();
        assert!(logs.iter().all(|log| log.id == intent.id()));
        let starts: Vec<_> = logs
            .iter()
            .filter(|log| log.action == LogAction::StartedBeforeChange(DropReason::Stopped))
            .map(|log| log.at_ms)
            .collect();
        assert_eq!(starts, (!before_gate).then_some(SAVE_AT + 1).as_slice());
        assert_eq!(
            logs.iter()
                .filter(|log| log.action == LogAction::WorkerFailed)
                .count(),
            usize::from(!before_gate),
        );
    }
}
