use std::sync::{
    Arc,
    mpsc::{Receiver, Sender, channel},
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use openut_command::{FwStage, TrackerAddress, TrackerCommand, WifiSecret, tracker_builder};
use openut_dongle::record::TrackerLabel;
use openut_runtime::setup::{SetupConnection, SetupSend, SetupSendKind};
use openut_runtime::{ConnId, HostGen, SendKind, SendReason, SendSeq as IntentSeq, Slot, WifiGen};

use super::*;

const TIMEOUT: Duration = Duration::from_secs(10);
const ORIGINAL: Current = Current {
    connections: [None, None, Some(ConnId(3)), None, None],
    latest_connections: [None, None, Some(ConnId(3)), None, None],
    departing: [false; Slot::COUNT],
    host: HostGen(7),
    wifi: WifiGen(9),
    slot_revisions: [openut_runtime::SlotRev(0); Slot::COUNT],
};

#[derive(Clone, Copy, Debug)]
enum Change {
    Stop,
    Disconnect,
    Reconnect,
    Departing,
    HostLeaves,
    HostSwitches,
    WifiClears,
    WifiReplaces,
}

const CHANGES: [Change; 8] = [
    Change::Stop,
    Change::Disconnect,
    Change::Reconnect,
    Change::Departing,
    Change::HostLeaves,
    Change::HostSwitches,
    Change::WifiClears,
    Change::WifiReplaces,
];

const INTENTS: [SendKind; 3] = [SendKind::Atw, SendKind::Fw2, SendKind::ShareWifi];

impl Change {
    fn state(self) -> (Current, bool) {
        let mut current = ORIGINAL;
        match self {
            Self::Stop => return (current, true),
            Self::Disconnect => current.connections[2] = None,
            Self::Reconnect => current.connections[2] = Some(ConnId(4)),
            Self::Departing => current.departing[2] = true,
            Self::HostLeaves => {
                current.host = HostGen(8);
                current.wifi = WifiGen(10);
            }
            Self::HostSwitches => {
                current.host = HostGen(9);
                current.wifi = WifiGen(11);
            }
            Self::WifiClears => current.wifi = WifiGen(10),
            Self::WifiReplaces => current.wifi = WifiGen(11),
        }
        (current, false)
    }

    fn expected_drop(self, kind: SendKind) -> Option<DropReason> {
        match self {
            Self::Stop => Some(DropReason::Stopped),
            Self::Disconnect | Self::Reconnect => Some(DropReason::Disconnected),
            Self::Departing => Some(DropReason::Departing),
            Self::HostLeaves | Self::HostSwitches if kind != SendKind::Atw => {
                Some(DropReason::HostChanged)
            }
            Self::WifiClears | Self::WifiReplaces if kind == SendKind::ShareWifi => {
                Some(DropReason::WifiChanged)
            }
            _ => None,
        }
    }

    fn publish(self, gate: &SendGate) -> Applied {
        let (current, stopped) = self.state();
        gate.publish(current, stopped)
            .expect("test gate is healthy")
    }
}

fn handed(kind: SendKind, seq: u64) -> Handed {
    let wifi = WifiSecret::new(5180, "TEST-NET", "01", "TEST-KEY");
    let command = match kind {
        SendKind::Atw => TrackerCommand::Atw,
        SendKind::Fw2 => TrackerCommand::FwStage(FwStage::BeforeTracking),
        SendKind::ShareWifi => TrackerCommand::Wifi(&wifi),
        _ => panic!("unexpected test intent"),
    };
    let report = tracker_builder(command.id())
        .unwrap()
        .build(TrackerAddress::from_bytes([0xa2, 1, 2, 3, 4]), command)
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    Handed {
        seq: SendSeq(seq),
        send: Send {
            seq: IntentSeq(seq),
            kind,
            reason: SendReason::Initialize,
            target: Target {
                slot: Slot::new(2).unwrap(),
                label: TrackerLabel('C'),
            },
            valid: Validity::Connection {
                conn: ConnId(3),
                host: (kind != SendKind::Atw).then_some(ORIGINAL.host),
                wifi: (kind == SendKind::ShareWifi).then_some(ORIGINAL.wifi),
            },
            at_ms: 0,
        },
        report,
    }
}

fn forged_operation_handoffs() -> Vec<Handed> {
    use openut_runtime::pairing::{Pairing, PairingAction, PairingInput, PairingOutput};
    use openut_runtime::power::PowerSend;
    use openut_runtime::wake::{Wake, WakeConfig, WakeFacts, WakeInput, WakeOutput};

    let mut result = vec![handed(SendKind::Atw, 100)];
    let pairing = Pairing::new(Default::default())
        .apply(0, PairingInput::Action(PairingAction::Open), Ok(()))
        .into_iter()
        .find_map(|output| match output {
            PairingOutput::Send(intent) => Some(intent),
            _ => None,
        })
        .unwrap();
    result.push(Handed {
        seq: SendSeq(101),
        send: pairing.into(),
        report: pairing.build().unwrap(),
    });
    let mut power = handed(SendKind::Atw, 102);
    let intent = PowerSend {
        seq: power.send.seq,
        at_ms: 0,
        target: power.send.target,
        conn: ConnId(3),
    };
    power.send.kind = SendKind::Power(intent);
    power.send.reason = SendReason::UserPower;
    power.report = intent
        .build(TrackerAddress::from_bytes([0, 0, 0, 0, 1]))
        .unwrap()
        .remove(0);
    result.push(power);
    let mut setup = handed(SendKind::Atw, 103);
    let intent = SetupSend {
        seq: setup.send.seq,
        connection: SetupConnection {
            target: setup.send.target,
            conn: ConnId(3),
        },
        kind: SetupSendKind::SaveMap,
        at_ms: 0,
    };
    setup.send.kind = SendKind::Setup(intent.kind);
    setup.send.reason = SendReason::Setup;
    setup.report = intent
        .build(TrackerAddress::from_bytes([0, 0, 0, 0, 1]), *b"FR")
        .unwrap()
        .unwrap()
        .remove(0);
    result.push(setup);
    let wake = Wake::new(WakeConfig::default(), 0)
        .apply(
            3_000,
            WakeInput::Tick,
            WakeFacts {
                current: Current::default(),
                unpairing: [false; Slot::COUNT],
                permitted: true,
            },
        )
        .into_iter()
        .find_map(|output| match output {
            WakeOutput::Send(intent) => Some(intent),
            _ => None,
        })
        .unwrap();
    result.push(Handed {
        seq: SendSeq(104),
        send: wake.into(),
        report: wake.build().unwrap(),
    });
    result
}

struct CountingSink(usize);

impl FeatureSink for CountingSink {
    fn send(&mut self, _: &Report) -> bool {
        self.0 += 1;
        true
    }
}

#[test]
fn default_gate_fails_closed_even_for_preassembled_valid_handoffs() {
    for handoff in forged_operation_handoffs() {
        let gate = SendGate::new(ORIGINAL);
        assert_eq!(gate.features(), FeatureSet::none());
        assert_eq!(
            handoff.send.valid.check(handoff.send.target, &ORIGINAL),
            Ok(())
        );
        gate.set_setup_permit(Some(handoff.seq)).unwrap();
        let mut sink = CountingSink(0);
        assert_eq!(
            gate.send_checked(&mut sink, handoff),
            SendOutcome::Dropped(DropReason::CommandNotAllowed)
        );
        assert_eq!(sink.0, 0);
    }
}

#[test]
fn release_policy_is_rechecked_at_the_sink_for_every_operation_without_a_queue() {
    use openut_command::{COMMANDS, CommandSpec};

    let catalog: Vec<_> = COMMANDS
        .iter()
        .map(|spec| CommandSpec {
            owner_confirmation: None,
            ..*spec
        })
        .collect();

    for opted_in in [false, true] {
        let features = FeatureSet::available(true, opted_in, &catalog);
        for handoff in forged_operation_handoffs() {
            // Keep every unconfirmed operation denied as the real catalog gains proof.
            assert!(!features.allows(handoff.send.id()));
            let gate = SendGate::with_features(ORIGINAL, features);
            gate.set_setup_permit(Some(handoff.seq)).unwrap();
            assert_eq!(
                handoff.send.valid.check(handoff.send.target, &ORIGINAL),
                Ok(())
            );
            let mut sink = CountingSink(0);
            assert_eq!(
                gate.send_checked(&mut sink, handoff),
                SendOutcome::Dropped(DropReason::CommandNotAllowed)
            );
            assert_eq!(sink.0, 0);
        }
    }
}

#[test]
fn current_catalog_allows_only_tc41_at_the_sink_without_development_opt_in() {
    for (release, opted_in) in [(true, false), (true, true), (false, false)] {
        let features = FeatureSet::available(release, opted_in, openut_command::COMMANDS);
        for handoff in forged_operation_handoffs() {
            let is_power = handoff.send.id() == CommandId::Tc41;
            assert_eq!(features.allows(handoff.send.id()), is_power);
            assert_eq!(
                handoff.send.valid.check(handoff.send.target, &ORIGINAL),
                Ok(())
            );
            let gate = SendGate::with_features(ORIGINAL, features);
            gate.set_setup_permit(Some(handoff.seq)).unwrap();
            let mut sink = CountingSink(0);
            let expected = if is_power {
                SendOutcome::Sent
            } else {
                SendOutcome::Dropped(DropReason::CommandNotAllowed)
            };
            assert_eq!(gate.send_checked(&mut sink, handoff), expected);
            assert_eq!(sink.0, usize::from(is_power));
        }
    }
}

#[test]
fn explicit_development_permissions_keep_each_valid_operation_sendable() {
    for handoff in forged_operation_handoffs() {
        let features = FeatureSet::available(false, true, openut_command::COMMANDS);
        let gate = SendGate::with_features(ORIGINAL, features);
        gate.set_setup_permit(Some(handoff.seq)).unwrap();
        let mut sink = CountingSink(0);
        assert_eq!(gate.send_checked(&mut sink, handoff), SendOutcome::Sent);
        assert_eq!(sink.0, 1);
    }
}

#[test]
fn host_wifi_query_prefix_and_request_require_both_features_at_the_sink() {
    use openut_command::Operation;

    for operations in [
        &[][..],
        &[Operation::Tracking][..],
        &[Operation::HostWifiQuery][..],
        &[Operation::Tracking, Operation::HostWifiQuery][..],
    ] {
        let features = FeatureSet::all().restricted_to(operations);
        let permitted =
            features.contains(Operation::Tracking) && features.contains(Operation::HostWifiQuery);
        for kind in [SendKind::Fw2, SendKind::QueryHostWifi] {
            let mut handoff = handed(SendKind::Fw2, 200);
            handoff.send.kind = kind;
            handoff.send.reason = SendReason::HostWifiQuery;
            if kind == SendKind::QueryHostWifi {
                handoff.report = tracker_builder(CommandId::Tc22)
                    .unwrap()
                    .build(
                        TrackerAddress::from_bytes([0xa2, 1, 2, 3, 4]),
                        TrackerCommand::HostWifiQuery,
                    )
                    .unwrap()
                    .remove(0);
            }
            assert_eq!(
                handoff.send.valid.check(handoff.send.target, &ORIGINAL),
                Ok(())
            );
            let gate = SendGate::with_features(ORIGINAL, features);
            let mut sink = CountingSink(0);
            assert_eq!(
                gate.send_checked(&mut sink, handoff),
                if permitted {
                    SendOutcome::Sent
                } else {
                    SendOutcome::Dropped(DropReason::CommandNotAllowed)
                },
                "{operations:?} {kind:?}",
            );
            assert_eq!(sink.0, usize::from(permitted));
        }
    }
    // The same TC-09 remains available for ordinary tracking initialization.
    let features = FeatureSet::all().restricted_to(&[Operation::Tracking]);
    let gate = SendGate::with_features(ORIGINAL, features);
    let mut sink = CountingSink(0);
    assert_eq!(
        gate.send_checked(&mut sink, handed(SendKind::Fw2, 201)),
        SendOutcome::Sent,
    );
    assert_eq!(sink.0, 1);
}

struct Pause {
    arrived: Receiver<()>,
    resume: Sender<()>,
}

struct Checkpoint {
    arrived: Sender<()>,
    resume: Mutex<Option<Receiver<()>>>,
}

fn checkpoint() -> (Pause, Checkpoint) {
    let (arrived_sender, arrived) = channel();
    let (resume, resume_receiver) = channel();
    (
        Pause { arrived, resume },
        Checkpoint {
            arrived: arrived_sender,
            resume: Mutex::new(Some(resume_receiver)),
        },
    )
}

impl Pause {
    fn wait(&self) {
        self.arrived
            .recv_timeout(TIMEOUT)
            .expect("worker should reach checkpoint");
    }

    fn release(&self) {
        self.resume.send(()).expect("worker should still be paused");
    }
}

impl Checkpoint {
    fn pause(&self) {
        let resume = self.resume.lock().unwrap().take();
        if let Some(resume) = resume {
            self.arrived
                .send(())
                .expect("test should wait at checkpoint");
            resume
                .recv_timeout(TIMEOUT)
                .expect("test should release checkpoint");
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct SinkCall {
    accepted: Started,
    entered: GateVersion,
    left: GateVersion,
}

struct Sink<'a> {
    gate: &'a SendGate,
    entry: Option<Checkpoint>,
    inside: Option<Checkpoint>,
    calls: Vec<SinkCall>,
    succeeds: bool,
}

impl FeatureSink for Sink<'_> {
    fn send(&mut self, _report: &Report) -> bool {
        let (accepted, entered) = {
            let state = self.gate.state.lock().unwrap();
            (
                state.started.expect("sink call must be accepted"),
                state.version,
            )
        };
        if let Some(entry) = &self.entry {
            entry.pause();
        }
        self.calls.push(SinkCall {
            accepted,
            entered,
            left: entered,
        });
        if let Some(inside) = &self.inside {
            inside.pause();
        }
        self.calls.last_mut().unwrap().left = self.gate.state.lock().unwrap().version;
        self.succeeds
    }
}

fn fixture(checkpoints: Vec<(HookPoint, Checkpoint)>) -> Arc<SendGate> {
    Arc::new(SendGate::with_hook(
        ORIGINAL,
        openut_command::FeatureSet::all(),
        move |point| {
            for (checkpoint_point, checkpoint) in &checkpoints {
                if point == *checkpoint_point {
                    checkpoint.pause();
                }
            }
        },
    ))
}

#[test]
fn revoked_setup_permission_does_not_reach_the_sink() {
    let gate = SendGate::with_features(ORIGINAL, openut_command::FeatureSet::all());
    let mut sink = Sink {
        gate: &gate,
        entry: None,
        inside: None,
        calls: Vec::new(),
        succeeds: true,
    };
    let report = || {
        let mut handoff = handed(SendKind::Atw, 42);
        let intent = SetupSend {
            seq: handoff.send.seq,
            connection: SetupConnection {
                target: handoff.send.target,
                conn: ConnId(3),
            },
            kind: SetupSendKind::Identify,
            at_ms: handoff.send.at_ms,
        };
        handoff.send.kind = SendKind::Setup(intent.kind);
        handoff.send.reason = SendReason::Setup;
        handoff.report = intent
            .build(TrackerAddress::from_bytes([0, 0, 0, 0, 1]), *b"FR")
            .unwrap()
            .unwrap()
            .remove(0);
        handoff
    };
    let sequence = report().seq;
    gate.set_setup_permit(Some(sequence)).unwrap();
    gate.set_setup_permit(None).unwrap();
    assert_eq!(
        gate.send_checked(&mut sink, report()),
        SendOutcome::Dropped(DropReason::Stopped)
    );
    assert!(sink.calls.is_empty());

    gate.set_setup_permit(Some(sequence)).unwrap();
    assert_eq!(gate.send_checked(&mut sink, report()), SendOutcome::Sent);
    assert_eq!(
        gate.send_checked(&mut sink, report()),
        SendOutcome::Dropped(DropReason::Stopped)
    );
    assert_eq!(sink.calls.len(), 1);
}

fn worker(
    gate: Arc<SendGate>,
    kind: SendKind,
    entry: Option<Checkpoint>,
    inside: Option<Checkpoint>,
    succeeds: bool,
) -> JoinHandle<(SendOutcome, Vec<SinkCall>)> {
    thread::spawn(move || {
        let mut sink = Sink {
            gate: &gate,
            entry,
            inside,
            calls: Vec::new(),
            succeeds,
        };
        let outcome = gate.send_checked(&mut sink, handed(kind, 1));
        (outcome, sink.calls)
    })
}

fn assert_versions(applied: Applied, change: Change, calls: &[SinkCall]) {
    let (current, stopped) = change.state();
    for call in calls {
        assert!(call.accepted.version <= call.entered);
        assert!(call.entered <= call.left);
        if call.accepted.version >= applied.version {
            assert!(!stopped, "accepted after stopping");
            assert_eq!(
                call.accepted.valid.check(call.accepted.target, &current),
                Ok(())
            );
        } else if call.left >= applied.version {
            assert_eq!(applied.started, Some(call.accepted));
        }
    }
}

fn assert_new_check_uses_published_state(
    gate: &Arc<SendGate>,
    applied: Applied,
    change: Change,
    kind: SendKind,
) {
    let (outcome, calls) = worker(Arc::clone(gate), kind, None, None, true)
        .join()
        .unwrap();
    if let Some(reason) = change.expected_drop(kind) {
        assert_eq!(
            outcome,
            SendOutcome::Dropped(reason),
            "{change:?} / {kind:?}"
        );
        assert!(calls.is_empty(), "{change:?} / {kind:?}");
    } else {
        assert_eq!(outcome, SendOutcome::Sent, "{change:?} / {kind:?}");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].accepted.version, applied.version);
        assert_versions(applied, change, &calls);
    }
}

#[test]
fn publication_before_acceptance_rechecks_handed_reports() {
    for change in CHANGES {
        for kind in INTENTS {
            let (paused, before_check) = checkpoint();
            let gate = fixture(vec![(HookPoint::BeforeCheckLock, before_check)]);
            let sending = worker(Arc::clone(&gate), kind, None, None, true);

            paused.wait();
            let applied = change.publish(&gate);
            assert_eq!(
                applied,
                Applied {
                    version: GateVersion(1),
                    started: None,
                    was_stopped: false,
                }
            );
            paused.release();

            let (outcome, calls) = sending.join().unwrap();
            if let Some(reason) = change.expected_drop(kind) {
                assert_eq!(
                    outcome,
                    SendOutcome::Dropped(reason),
                    "{change:?} / {kind:?}"
                );
                assert!(calls.is_empty());
            } else {
                assert_eq!(outcome, SendOutcome::Sent, "{change:?} / {kind:?}");
                assert_eq!(calls.len(), 1);
                assert_eq!(calls[0].accepted.version, applied.version);
            }
            assert_versions(applied, change, &calls);
        }
    }
}

fn exercise_under_lock(change: Change, kind: SendKind, clear_before_publish: bool) {
    let (check_paused, holding_lock) = checkpoint();
    let (publish_paused, before_publish) = checkpoint();
    let (result_paused, after_check) = checkpoint();
    let mut hooks = vec![
        (HookPoint::BeforeCheck, holding_lock),
        (HookPoint::BeforePublishLock, before_publish),
    ];
    let entry = if clear_before_publish {
        hooks.push((HookPoint::AfterClear, after_check));
        None
    } else {
        Some(after_check)
    };
    let gate = fixture(hooks);
    let sending = worker(Arc::clone(&gate), kind, entry, None, true);
    check_paused.wait();

    let (published, application) = channel();
    let publishing_gate = Arc::clone(&gate);
    let publishing = thread::spawn(move || {
        published.send(change.publish(&publishing_gate)).unwrap();
    });
    publish_paused.wait();

    if clear_before_publish {
        check_paused.release();
        result_paused.wait();
        publish_paused.release();
    } else {
        publish_paused.release();
        check_paused.release();
        result_paused.wait();
    }
    let applied = application.recv_timeout(TIMEOUT).unwrap();
    result_paused.release();
    publishing.join().unwrap();

    let (outcome, calls) = sending.join().unwrap();
    assert_eq!(outcome, SendOutcome::Sent);
    let [call] = calls.as_slice() else {
        panic!("only the accepted transmission may reach the sink");
    };
    assert_eq!(call.accepted.version, GateVersion(0));
    assert_eq!(applied.version, GateVersion(1));
    if clear_before_publish {
        assert_eq!(applied.started, None);
        assert_eq!(call.left, GateVersion(0));
    } else {
        assert_eq!(applied.started, Some(call.accepted));
        assert_eq!(call.left, applied.version);
    }
    assert_versions(applied, change, &calls);
    assert_new_check_uses_published_state(&gate, applied, change, kind);
}

#[test]
fn a_waiting_publication_observes_started_if_the_worker_cannot_clear_it_yet() {
    for change in CHANGES {
        for kind in INTENTS {
            exercise_under_lock(change, kind, false);
        }
    }
}

#[test]
fn clearing_before_publication_leaves_no_old_send_in_applied() {
    for change in CHANGES {
        for kind in INTENTS {
            exercise_under_lock(change, kind, true);
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Boundary {
    SinkEntry,
    InsideSink,
    SinkReturned,
    MarkerCleared,
}

#[test]
fn publication_reports_the_marker_at_each_transport_boundary() {
    for change in CHANGES {
        for kind in INTENTS {
            for boundary in [
                Boundary::SinkEntry,
                Boundary::InsideSink,
                Boundary::SinkReturned,
                Boundary::MarkerCleared,
            ] {
                let (paused, hook) = checkpoint();
                let (hooks, entry, inside) = match boundary {
                    Boundary::SinkEntry => (vec![], Some(hook), None),
                    Boundary::InsideSink => (vec![], None, Some(hook)),
                    Boundary::SinkReturned => (vec![(HookPoint::AfterSink, hook)], None, None),
                    Boundary::MarkerCleared => (vec![(HookPoint::AfterClear, hook)], None, None),
                };
                let gate = fixture(hooks);
                let sending = worker(Arc::clone(&gate), kind, entry, inside, true);

                paused.wait();
                let applied = change.publish(&gate);
                paused.release();
                let (outcome, calls) = sending.join().unwrap();
                assert_eq!(outcome, SendOutcome::Sent);
                assert_eq!(calls.len(), 1);
                let call = calls[0];
                assert_eq!(call.accepted.version, GateVersion(0));
                let expected =
                    (!matches!(boundary, Boundary::MarkerCleared)).then_some(call.accepted);
                assert_eq!(applied.started, expected, "{boundary:?}");
                assert_versions(applied, change, &calls);
                assert_new_check_uses_published_state(&gate, applied, change, kind);
            }
        }
    }
}

fn poison(gate: &Arc<SendGate>) {
    let gate = Arc::clone(gate);
    assert!(
        thread::spawn(move || {
            let _guard = gate.state.lock().unwrap();
            panic!("synthetic gate poison");
        })
        .join()
        .is_err()
    );
}

#[test]
fn blocked_transport_allows_repeated_publications_and_only_one_accepted_send() {
    let (paused, inside) = checkpoint();
    let gate = fixture(vec![]);
    let sending = worker(
        Arc::clone(&gate),
        SendKind::ShareWifi,
        None,
        Some(inside),
        true,
    );
    paused.wait();

    let mut observed = None;
    for version in 1..=4 {
        let applied = Change::WifiReplaces.publish(&gate);
        assert_eq!(applied.version, GateVersion(version));
        let started = applied.started.expect("only outstanding transmission");
        assert_eq!(started.seq, SendSeq(1));
        assert!(observed.is_none() || observed == Some(started));
        observed = Some(started);
    }
    // Submit a still-valid request while the older accepted call holds the marker.
    let (outcome, calls) = worker(Arc::clone(&gate), SendKind::Atw, None, None, true)
        .join()
        .unwrap();
    assert_eq!(outcome, SendOutcome::Dropped(DropReason::Stopped));
    assert!(calls.is_empty());

    paused.release();
    let (outcome, calls) = sending.join().unwrap();
    assert_eq!(outcome, SendOutcome::Sent);
    assert_eq!(calls.len(), 1);
    assert_eq!(observed, Some(calls[0].accepted));
    assert_eq!(Change::WifiReplaces.publish(&gate).started, None);
}

#[test]
fn publishing_fresh_state_after_stop_cannot_restart_the_gate() {
    let gate = fixture(vec![]);
    let stopped = gate.latch_stop().unwrap();
    assert!(!stopped.was_stopped);
    let applied = gate.publish(ORIGINAL, false).unwrap();
    assert_eq!(applied.version, GateVersion(2));
    assert_eq!(applied.started, None);
    assert!(applied.was_stopped);
    assert!(gate.latch_stop().unwrap().was_stopped);

    let (outcome, calls) = worker(gate, SendKind::ShareWifi, None, None, true)
        .join()
        .unwrap();
    assert_eq!(outcome, SendOutcome::Dropped(DropReason::Stopped));
    assert!(calls.is_empty());
}

#[test]
fn poison_prevents_publication_and_transport() {
    let gate = fixture(vec![]);
    poison(&gate);
    assert_eq!(gate.publish(ORIGINAL, false), Err(GateBroken));
    let (outcome, calls) = worker(gate, SendKind::ShareWifi, None, None, true)
        .join()
        .unwrap();
    assert_eq!(outcome, SendOutcome::Dropped(DropReason::Stopped));
    assert!(calls.is_empty());
}

#[test]
fn poison_after_transport_preserves_the_physical_result() {
    for succeeds in [false, true] {
        let (paused, after_sink) = checkpoint();
        let gate = fixture(vec![(HookPoint::AfterSink, after_sink)]);
        let sending = worker(Arc::clone(&gate), SendKind::ShareWifi, None, None, succeeds);
        paused.wait();
        poison(&gate);
        paused.release();

        let (outcome, calls) = sending.join().unwrap();
        assert_eq!(
            outcome,
            if succeeds {
                SendOutcome::Sent
            } else {
                SendOutcome::Failed
            }
        );
        assert_eq!(calls.len(), 1);
        assert!(
            gate.state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .started
                .is_none()
        );
        assert_eq!(gate.publish(ORIGINAL, false), Err(GateBroken));
    }
}
