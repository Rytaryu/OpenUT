use std::time::Duration;

use openut_core::display::{CalibrationView, MapView};
use openut_core::event::PoseStatus;
use openut_dongle::record::TrackerLabel;
use openut_runtime::setup::scan::{
    AreaQuality, ProgressMode, ScanConfig, ScanHeight, ScanSettings,
};
use openut_runtime::setup::{
    AreaOutcome, Failure, MapReport, SaveReason, Saving, Setup, SetupConfig, SetupConnection,
    SetupGate, SetupInput, SetupLogKind, SetupOutput, SetupSend, SetupSendKind, Stage, StartSent,
};
use openut_runtime::{ConnId, DropReason, SendOutcome, Slot, Target};
use openut_space::Quat;

use SetupInput as Input;
use SetupOutput as Output;
use SetupSendKind as Send;

const TRACE: &str = include_str!("../../../tests/replay/k6-setup/confirm-save.trace");
#[path = "setup/map_quality.rs"]
mod map_quality;
// A mounted tracker: body +Z points up and its camera (-Y) points forward.
const FRONT: Quat = Quat::new(
    std::f64::consts::FRAC_1_SQRT_2,
    -std::f64::consts::FRAC_1_SQRT_2,
    0.0,
    0.0,
);
const TRIAL: SetupGate = SetupGate {
    feature_enabled: true,
    dongle_present: true,
    hub_running: false,
};

fn connection(label: char, slot: u8, revision: u64) -> SetupConnection {
    SetupConnection {
        target: Target {
            slot: Slot::new(slot).expect("synthetic slot"),
            label: TrackerLabel(label),
        },
        conn: ConnId(revision),
    }
}

fn demo_connections() -> (SetupConnection, SetupConnection) {
    (connection('A', 0, 1), connection('B', 1, 2))
}

fn looking(left: f64, up: f64) -> Quat {
    let (sin, cos) = (-up.to_radians() * 0.5).sin_cos();
    Quat::yaw(left.to_radians()) * Quat::new(cos, sin, 0.0, 0.0) * FRONT
}

fn pose(connection: SetupConnection, status: PoseStatus, orientation: Option<Quat>) -> Input {
    Input::Pose {
        connection,
        status,
        orientation,
    }
}

fn map(connection: SetupConnection, report: MapReport) -> Input {
    Input::Map { connection, report }
}

fn sends(outputs: &[Output]) -> Vec<SetupSend> {
    outputs
        .iter()
        .filter_map(|output| match output {
            Output::Send(send) => Some(*send),
            _ => None,
        })
        .collect()
}

fn kinds(outputs: &[Output]) -> Vec<Send> {
    sends(outputs).into_iter().map(|send| send.kind).collect()
}

fn count_clears(outputs: &[Output]) -> usize {
    outputs
        .iter()
        .filter(|output| matches!(output, Output::ClearCalibration))
        .count()
}

fn suppresses(outputs: &[Output], paused: bool) -> bool {
    outputs
        .iter()
        .any(|output| matches!(output, Output::SuppressSync(value) if *value == paused))
}

struct Harness {
    setup: Setup,
    settle_ms: u64,
    at: u64,
    trace: Vec<Output>,
}

impl Harness {
    fn new(config: SetupConfig) -> Self {
        Self {
            setup: Setup::new(config),
            settle_ms: config.settle_ms,
            at: 0,
            trace: Vec::new(),
        }
    }

    fn feed(&mut self, at: u64, input: Input) -> &[Output] {
        assert!(at >= self.at, "test input must be chronological");
        self.at = at;
        let start = self.trace.len();
        self.trace.extend(self.setup.apply(at, input));
        &self.trace[start..]
    }

    fn after(&mut self, delay: u64, input: Input) -> &[Output] {
        self.feed(self.at + delay, input)
    }

    fn tick(&mut self, delay: u64) -> &[Output] {
        self.after(delay, Input::Tick)
    }

    fn ack(&mut self, delay: u64, send: SetupSend, outcome: SendOutcome) -> &[Output] {
        self.after(
            delay,
            Input::SendResult {
                seq: send.seq,
                outcome,
            },
        )
    }

    fn last_send(&self, kind: Send) -> SetupSend {
        sends(&self.trace)
            .into_iter()
            .rfind(|send| send.kind == kind)
            .expect("expected a simulated send")
    }

    fn display(&self) -> (MapView, CalibrationView) {
        // Model the adapter applying the clear signal to the existing calibration file.
        let calibration = if count_clears(&self.trace) == 0 {
            CalibrationView::Done
        } else {
            CalibrationView::Needed
        };
        self.setup.display(MapView::Ready, calibration)
    }

    fn connect(&mut self, target: SetupConnection, status: PoseStatus) {
        self.after(1, Input::Connected(target));
        self.after(1, pose(target, status, Some(FRONT)));
    }

    fn begin(&mut self, host: SetupConnection, status: PoseStatus) -> [SetupSend; 3] {
        self.feed(0, Input::Gate(TRIAL));
        self.connect(host, status);
        self.after(1, Input::Start);
        self.start_host(host)
    }

    fn start_host(&mut self, host: SetupConnection) -> [SetupSend; 3] {
        let start = sends(self.after(1, Input::Button(host)));
        assert_eq!(
            start.iter().map(|send| send.kind).collect::<Vec<_>>(),
            [Send::Fw2, Send::WifiCountry, Send::StartMapping]
        );
        assert!(start.iter().all(|send| send.connection == host));
        start.try_into().expect("three setup requests")
    }

    fn reach_center(&mut self, host: SetupConnection) {
        let burst = self.begin(host, PoseStatus::Lost);
        assert_eq!(count_clears(self.ack(1, burst[0], SendOutcome::Sent)), 1);
        self.ack(1, burst[1], SendOutcome::Sent);
        self.ack(1, burst[2], SendOutcome::Sent);
        self.after(1, pose(host, PoseStatus::Lost, None));
        self.after(10, pose(host, PoseStatus::Ok, Some(FRONT)));
        if self.settle_ms > 0 {
            self.after(self.settle_ms - 1, pose(host, PoseStatus::Ok, Some(FRONT)));
            assert_eq!(self.setup.view().stage, Stage::Starting);
            self.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
        }
        assert_eq!(self.setup.view().stage, Stage::Center);
    }

    fn finish_height(&mut self) {
        for area in 0..4 {
            self.tick(if area == 0 { 1_000 } else { 999 });
            assert!(self.setup.view().area_done);
            if area != 3 {
                self.tick(1);
                assert!(self.setup.view().next_area_started);
            }
        }
    }

    fn reach_refining(&mut self, host: SetupConnection, map_evidence: bool) {
        self.reach_center(host);
        self.after(
            0,
            Input::MapQuality {
                connection: host,
                values: [70; 8],
            },
        );
        if map_evidence {
            self.after(1, map(host, MapReport::Status(2)));
        }
        assert_eq!(kinds(self.after(1, Input::Button(host))), [Send::SetCenter]);
        assert!(kinds(self.tick(4_000)).is_empty());
        self.finish_height();
        assert!(kinds(self.tick(4_000)).is_empty());
        self.finish_height();
        assert_eq!(self.setup.view().stage, Stage::Refining);
    }

    fn reach_saving(&mut self, host: SetupConnection, map_evidence: bool) -> SetupSend {
        self.reach_refining(host, map_evidence);
        self.tick(5_000);
        assert_eq!(self.setup.view().stage, Stage::Result);
        self.tick(2_999);
        assert_eq!(self.setup.view().stage, Stage::Result);
        assert_eq!(kinds(self.tick(1)), [Send::SaveMap]);
        assert_eq!(self.setup.view().stage, Stage::Saving);
        assert!(!self.setup.view().can_cancel);
        self.last_send(Send::SaveMap)
    }

    fn assert_one_save(&self) {
        assert_eq!(
            sends(&self.trace)
                .into_iter()
                .filter(|send| send.kind == Send::SaveMap)
                .count(),
            1
        );
    }
}

fn timer_config() -> SetupConfig {
    SetupConfig {
        // The saved trace predates the immediate post-creation tracking default.
        settle_ms: 3_000,
        scan: ScanConfig::try_from(ScanSettings {
            progress: ProgressMode::Timer,
            area_timer: Duration::from_secs(1),
            ..ScanSettings::default()
        })
        .expect("synthetic timer settings"),
        ..SetupConfig::default()
    }
}

fn replay_trace_through(last_at: u64) -> Harness {
    let (a, b) = demo_connections();
    let target = |label| match label {
        "A" => a,
        "B" => b,
        _ => panic!("invalid synthetic label"),
    };
    let mut run = Harness::new(timer_config());
    for line in TRACE.lines().filter(|line| !line.starts_with('#')) {
        let columns: Vec<_> = line.split_ascii_whitespace().collect();
        let at = columns[0].parse().expect("synthetic time");
        if at > last_at {
            break;
        }
        let input = match &columns[1..] {
            ["gate"] => Input::Gate(TRIAL),
            ["connect", label] => Input::Connected(target(label)),
            ["host", label] => Input::CurrentHost(Some(target(label))),
            ["start"] => Input::Start,
            ["button", label] => Input::Button(target(label)),
            ["pose", label, "lost"] => pose(target(label), PoseStatus::Lost, None),
            ["pose", label, "level"] => pose(target(label), PoseStatus::Ok, Some(FRONT)),
            ["pose", label, "tilt"] => {
                pose(target(label), PoseStatus::Ok, Some(looking(0.0, 60.0)))
            }
            ["tick"] => Input::Tick,
            ["refined", label] => Input::Refined(target(label)),
            ["quality", label] => Input::MapQuality {
                connection: target(label),
                values: [70; 8],
            },
            ["map", label, raw] => map(
                target(label),
                MapReport::Status(raw.parse().expect("synthetic map status")),
            ),
            ["sent", kind] => {
                let kind = match *kind {
                    "fw2" => Send::Fw2,
                    "country" => Send::WifiCountry,
                    "start" => Send::StartMapping,
                    "save" => Send::SaveMap,
                    _ => panic!("invalid synthetic command"),
                };
                Input::SendResult {
                    seq: run.last_send(kind).seq,
                    outcome: SendOutcome::Sent,
                }
            }
            _ => panic!("invalid synthetic event"),
        };
        run.feed(at, input);
        match at {
            6 => {
                let view = run.setup.view();
                assert_eq!(view.stage, Stage::Identify);
                assert_eq!(view.areas, [AreaOutcome::Todo; 8]);
                assert!(view.identify_blinking && view.can_cancel);
            }
            2_805 => assert_eq!(sends(&run.trace).len(), 2),
            3_000 => {
                assert_eq!(run.setup.view().start_sent, StartSent::Pending);
                assert_eq!(
                    run.display(),
                    (MapView::Creating, CalibrationView::NeedsMap)
                );
                assert_eq!(count_clears(&run.trace), 0);
            }
            3_100 => {
                assert_eq!(run.setup.view().start_sent, StartSent::Maybe);
                assert_eq!(count_clears(&run.trace), 1);
            }
            6_299 => assert_eq!(run.setup.view().stage, Stage::Starting),
            6_302 => {
                assert_eq!(run.setup.view().stage, Stage::Center);
                assert!(!run.setup.view().level_ok);
            }
            10_303 => assert_eq!(run.setup.view().stage, Stage::LowIntro),
            10_804 => {
                let view = run.setup.view();
                assert_eq!(view.marks.iter().sum::<u8>(), 4);
                assert!((view.progress - 4.0 / 64.0).abs() < f64::EPSILON);
                assert_eq!(view.elapsed_s, 10);
                assert_eq!(view.areas, [AreaOutcome::Todo; 8]);
            }
            11_304 => {
                let view = run.setup.view();
                assert!(view.area_done);
                assert_eq!(view.areas[0], AreaOutcome::Done);
            }
            11_305 => {
                let view = run.setup.view();
                assert!(view.next_area_started);
                let area = view.area.expect("second area");
                assert_eq!(
                    (area.index, area.height, area.wall),
                    (1, ScanHeight::Low, 1)
                );
            }
            22_500 => assert_eq!(run.setup.view().stage, Stage::Refining),
            22_501 => assert_eq!(run.setup.view().stage, Stage::Result),
            25_500 => assert_eq!(run.setup.view().stage, Stage::Result),
            25_504..=25_507 => assert_eq!(run.setup.view().saving, Some(Saving::Saving)),
            _ => {}
        }
    }
    run
}

#[test]
fn recorded_mapless_setup_routes_only_to_the_chosen_host_and_saves_once() {
    let mut run = replay_trace_through(u64::MAX);
    let (a, b) = demo_connections();
    let sends: Vec<_> = sends(&run.trace)
        .into_iter()
        .map(|send| (send.at_ms, send.kind, send.connection))
        .collect();
    assert_eq!(
        sends,
        [
            (6, Send::Identify, a),
            (6, Send::Identify, b),
            (2_806, Send::Identify, a),
            (2_806, Send::Identify, b),
            (3_000, Send::Fw2, a),
            (3_000, Send::WifiCountry, a),
            (3_000, Send::StartMapping, a),
            (6_304, Send::SetCenter, a),
            (10_804, Send::StartLowScan, a),
            (19_304, Send::StartHighScan, a),
            (22_304, Send::EndScan, a),
            (25_501, Send::SaveMap, a),
        ]
    );
    assert!(
        run.trace
            .iter()
            .any(|output| matches!(output, Output::ChangeHost(connection) if *connection == a))
    );
    assert!(suppresses(&run.trace, true));
    assert!(!suppresses(&run.trace, false));
    let view = run.setup.view();
    assert_eq!(view.stage, Stage::Done);
    assert_eq!(view.step, 6);
    assert_eq!(view.host, Some(a.target.label));
    assert_eq!(view.start_sent, StartSent::Maybe);
    assert_eq!(view.areas, [AreaOutcome::Done; 8]);
    assert_eq!(
        view.result.expect("final results").areas,
        [AreaQuality::Unknown; 8]
    );
    assert_eq!(view.saving, Some(Saving::Saved));
    assert_eq!(run.display(), (MapView::Ready, CalibrationView::Needed));
    assert!(!suppresses(run.tick(179_999), false));
    assert!(suppresses(run.tick(1), false));
    run.assert_one_save();
}

#[test]
fn idle_and_identify_require_a_pose_capable_tracker_and_an_open_trial_gate() {
    let (a, b) = demo_connections();
    let mut run = Harness::new(SetupConfig::default());
    run.connect(a, PoseStatus::Lost);
    assert!(kinds(run.after(1, Input::Start)).is_empty());
    assert_eq!(run.setup.view().stage, Stage::Idle);

    run.after(1, Input::Gate(TRIAL));
    run.after(1, Input::Disconnected(a));
    run.after(1, Input::Connected(b));
    assert!(kinds(run.after(1, Input::Start)).is_empty());
    assert_eq!(run.setup.view().stage, Stage::Idle);

    run.after(1, pose(b, PoseStatus::Lost, None));
    assert_eq!(kinds(run.after(1, Input::Start)), [Send::Identify]);
    assert_eq!(run.setup.view().start_sent, StartSent::NotYet);
    assert_eq!(kinds(run.tick(2_800)), [Send::Identify]);
    assert!(kinds(run.after(1, Input::Cancel)).is_empty());
    assert_eq!(run.setup.view().stage, Stage::Idle);
    assert_eq!(run.setup.view().start_sent, StartSent::NotYet);
    assert_eq!(run.display(), (MapView::Ready, CalibrationView::Done));
    assert!(kinds(run.tick(30_000)).is_empty());
    assert_eq!(count_clears(&run.trace), 0);
}

#[test]
fn cancellation_before_saving_preserves_snapshot_and_never_sends_more() {
    for (at, stage) in [
        (3_000, Stage::Starting),
        (6_300, Stage::Center),
        (6_304, Stage::LowIntro),
        (11_304, Stage::LowScan),
        (14_304, Stage::HighIntro),
        (19_304, Stage::HighScan),
        (22_304, Stage::Refining),
        (22_501, Stage::Result),
    ] {
        let mut run = replay_trace_through(at);
        assert_eq!(run.setup.view().stage, stage);
        let areas = run.setup.view().areas;
        let cancel = run.after(1, Input::Cancel);
        assert!(kinds(cancel).is_empty());
        assert!(suppresses(cancel, false));
        assert!(run.setup.view().cancelled);
        assert_eq!(run.setup.view().areas, areas);
        assert!(kinds(run.tick(60_000)).is_empty());
        assert_eq!(run.setup.view().areas, areas);
        assert_eq!(run.display(), (MapView::Needed, CalibrationView::NeedsMap));
    }
}

#[test]
fn a_stopped_pending_start_can_preserve_the_old_map_or_invalidate_it_once() {
    let (host, _) = demo_connections();
    for (cancel, delivered) in [(true, false), (false, false), (true, true)] {
        let mut run = Harness::new(SetupConfig::default());
        let pending = run.begin(host, PoseStatus::Ok);
        assert_eq!(
            run.display(),
            (MapView::Creating, CalibrationView::NeedsMap)
        );
        if cancel {
            run.after(1, Input::Cancel);
            assert_eq!(run.setup.view().start_sent, StartSent::Pending);
            assert_eq!(
                run.display(),
                (MapView::Unconfirmed, CalibrationView::Unknown)
            );
        }
        if delivered {
            assert_eq!(count_clears(run.ack(1, pending[2], SendOutcome::Sent)), 1);
        } else {
            run.after(1, Input::Disconnected(host));
            for send in pending {
                assert_eq!(
                    count_clears(run.ack(1, send, SendOutcome::Dropped(DropReason::Disconnected))),
                    0
                );
            }
        }

        if delivered {
            assert_eq!(run.setup.view().start_sent, StartSent::Maybe);
            run.after(1, map(host, MapReport::Status(1)));
            assert_eq!(run.display(), (MapView::Needed, CalibrationView::NeedsMap));
            assert_eq!(count_clears(&run.trace), 1);
        } else {
            assert_eq!(run.setup.view().start_sent, StartSent::No);
            let next = connection('A', 0, 3);
            run.connect(next, PoseStatus::Ok);
            run.after(1, map(next, MapReport::Status(1)));
            assert_eq!(run.display(), (MapView::Ready, CalibrationView::Done));
            assert_eq!(count_clears(&run.trace), 0);
        }
    }
}

#[test]
fn restarted_setup_keeps_its_view_when_the_cancelled_attempt_gets_an_old_ack() {
    let (host, _) = demo_connections();
    let mut run = Harness::new(SetupConfig::default());
    let old = run.begin(host, PoseStatus::Lost);
    run.after(1, Input::Cancel);
    assert_eq!(kinds(run.after(1, Input::Start)), [Send::Identify]);
    assert_eq!(run.setup.view().start_sent, StartSent::NotYet);
    assert_eq!(count_clears(run.ack(1, old[2], SendOutcome::Sent)), 1);
    assert_eq!(run.setup.view().start_sent, StartSent::NotYet);
    assert_eq!(run.setup.view().stage, Stage::Identify);

    let new = run.start_host(host);
    assert_ne!(old[2].seq, new[2].seq);
    assert_eq!(count_clears(run.ack(1, old[2], SendOutcome::Sent)), 0);
    assert_eq!(run.setup.view().start_sent, StartSent::Pending);
    run.ack(1, new[2], SendOutcome::Sent);
    run.after(1, pose(host, PoseStatus::Lost, None));
    run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
    run.after(3_000, pose(host, PoseStatus::Ok, Some(FRONT)));
    assert_eq!(run.setup.view().stage, Stage::Center);
    assert_eq!(count_clears(&run.trace), 2);
}

#[test]
fn a_start_timeout_marks_maybe_once_even_if_all_three_drops_arrive_late() {
    let (host, _) = demo_connections();
    let mut run = Harness::new(SetupConfig::default());
    let pending = run.begin(host, PoseStatus::Lost);
    assert_eq!(count_clears(run.tick(29_999)), 0);
    assert_eq!(run.setup.view().start_sent, StartSent::Pending);
    assert_eq!(count_clears(run.tick(1)), 1);
    assert_eq!(run.setup.view().failure, Some(Failure::NotTracking));
    for send in pending {
        run.ack(1, send, SendOutcome::Dropped(DropReason::Disconnected));
    }
    assert_eq!(run.setup.view().start_sent, StartSent::Maybe);
    assert_eq!(count_clears(&run.trace), 1);
}

#[test]
fn a_late_start_ack_requires_fresh_evidence_and_an_unbroken_tracking_interval() {
    let (host, other) = demo_connections();
    for valid_evidence in [false, true] {
        let mut run = Harness::new(SetupConfig {
            settle_ms: 3_000,
            ..SetupConfig::default()
        });
        let [fw, wifi, start] = run.begin(host, PoseStatus::Ok);
        assert_eq!(count_clears(run.ack(100, fw, SendOutcome::Sent)), 1);
        run.ack(100, wifi, SendOutcome::Sent);
        run.after(100, pose(host, PoseStatus::Lost, None));
        run.after(2_900, pose(host, PoseStatus::Ok, Some(FRONT)));
        run.ack(800, start, SendOutcome::Failed);
        run.after(100, map(host, MapReport::Status(0)));
        run.after(100, map(other, MapReport::Status(2)));
        run.after(3_100, pose(host, PoseStatus::Ok, Some(FRONT)));
        assert_eq!(run.setup.view().stage, Stage::Starting);
        if valid_evidence {
            run.after(1, map(host, MapReport::Status(2)));
            run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
            run.after(2_999, pose(host, PoseStatus::Lost, None));
            run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
            run.after(2_999, pose(host, PoseStatus::Ok, Some(FRONT)));
            assert_eq!(run.setup.view().stage, Stage::Starting);
            run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
            assert_eq!(run.setup.view().stage, Stage::Center);
        } else {
            run.tick(30_000);
            assert_eq!(run.setup.view().failure, Some(Failure::NotTracking));
        }
        assert_eq!(run.setup.view().start_sent, StartSent::Maybe);
        assert_eq!(count_clears(&run.trace), 1);
        assert!(!kinds(&run.trace).contains(&Send::SetCenter));
    }
}

#[test]
fn gate_host_and_deadline_interruptions_stop_before_save() {
    let (host, _) = demo_connections();
    for (input, failure) in [
        (Input::Disconnected(host), Failure::HostDisconnected),
        (
            Input::Gate(SetupGate {
                hub_running: true,
                ..TRIAL
            }),
            Failure::HubRunning,
        ),
        (
            Input::Gate(SetupGate {
                dongle_present: false,
                ..TRIAL
            }),
            Failure::DongleRemoved,
        ),
        (
            Input::Gate(SetupGate {
                feature_enabled: false,
                ..TRIAL
            }),
            Failure::SendingDisabled,
        ),
    ] {
        let mut run = replay_trace_through(22_501);
        // A stop arriving at the scheduled send time must win over the timer.
        let stopped = run.after(3_000, input);
        assert!(kinds(stopped).is_empty());
        assert!(suppresses(stopped, false));
        assert_eq!(run.setup.view().failure, Some(failure));
        assert_eq!(run.display(), (MapView::Needed, CalibrationView::NeedsMap));
        assert!(kinds(run.tick(30_000)).is_empty());
    }

    let mut run = replay_trace_through(10_304);
    assert!(kinds(run.feed(903_001, Input::Tick)).is_empty());
    assert_eq!(run.setup.view().failure, Some(Failure::TimedOut));
    assert_eq!(run.display(), (MapView::Needed, CalibrationView::NeedsMap));
}

#[test]
fn dropped_map_start_classifies_the_failure_and_preserves_start_sent() {
    let (host, _) = demo_connections();
    for (reason, expected) in [
        (DropReason::Departing, Failure::HostDisconnected),
        (DropReason::Disconnected, Failure::HostDisconnected),
        (DropReason::HostChanged, Failure::HostDisconnected),
        (DropReason::Stopped, Failure::SendingDisabled),
        (DropReason::CommandNotAllowed, Failure::SendingDisabled),
        (DropReason::GateBroken, Failure::SendingDisabled),
        (DropReason::WifiChanged, Failure::SendingDisabled),
    ] {
        let dropped = SendOutcome::Dropped(reason);
        for (early_outcome, start_sent, clears) in [
            (dropped, StartSent::No, 0),
            (SendOutcome::Sent, StartSent::Maybe, 1),
        ] {
            let mut run = Harness::new(SetupConfig::default());
            let [fw, wifi, start] = run.begin(host, PoseStatus::Ok);
            run.ack(1, fw, early_outcome);
            run.ack(1, wifi, early_outcome);
            run.ack(1, start, dropped);

            let view = run.setup.view();
            assert_eq!(view.stage, Stage::Starting);
            assert_eq!(view.failure, Some(expected), "{reason:?}");
            assert_eq!(view.start_sent, start_sent);
            assert_eq!(count_clears(&run.trace), clears);
        }
    }
}

#[test]
fn dropping_the_map_start_does_not_use_old_tracking_as_confirmation() {
    let (host, _) = demo_connections();
    let mut run = Harness::new(SetupConfig::default());
    let [fw, _, start] = run.begin(host, PoseStatus::Ok);
    assert_eq!(count_clears(run.ack(1, fw, SendOutcome::Sent)), 1);
    run.ack(1, start, SendOutcome::Dropped(DropReason::Disconnected));
    run.after(1, pose(host, PoseStatus::Lost, None));
    run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
    run.tick(3_000);
    assert_eq!(run.setup.view().stage, Stage::Starting);
    assert_eq!(run.setup.view().failure, Some(Failure::HostDisconnected));
    assert_eq!(run.setup.view().start_sent, StartSent::Maybe);
    assert!(!kinds(&run.trace).contains(&Send::SetCenter));
    assert_eq!(count_clears(&run.trace), 1);
}

#[test]
fn save_success_comes_only_from_a_current_report_after_a_matching_outcome() {
    let (host, other) = demo_connections();
    for (outcome, confirmation) in [
        (SendOutcome::Sent, MapReport::Status(1)),
        (SendOutcome::Sent, MapReport::Status(4)),
        (SendOutcome::Failed, MapReport::Status(6)),
        (SendOutcome::Failed, MapReport::HasMap(true)),
    ] {
        let mut run = Harness::new(timer_config());
        let save = run.reach_saving(host, true);
        assert!(kinds(run.after(1, Input::Cancel)).is_empty());
        assert_eq!(run.setup.view().stage, Stage::Saving);
        assert_eq!(
            run.display(),
            (MapView::Creating, CalibrationView::NeedsMap)
        );
        run.ack(1, run.last_send(Send::StartMapping), SendOutcome::Sent);
        run.after(1, map(host, MapReport::Status(2)));
        assert_eq!(run.setup.view().saving, Some(Saving::Saving));
        run.ack(1, save, outcome);

        for ignored in [
            map(other, MapReport::Status(4)),
            map(connection('A', 0, 9), MapReport::Status(6)),
            map(host, MapReport::Status(0)),
            map(host, MapReport::Status(2)),
            map(host, MapReport::Status(3)),
            map(host, MapReport::Status(9)),
            map(host, MapReport::Status(10)),
            map(host, MapReport::HasMap(false)),
            map(host, MapReport::Status(7)),
            map(host, MapReport::Status(8)),
        ] {
            run.after(1, ignored);
            assert_eq!(run.setup.view().stage, Stage::Saving);
        }
        run.after(1, map(host, confirmation));
        assert_eq!(run.setup.view().stage, Stage::Done);
        assert_eq!(run.setup.view().saving, Some(Saving::Saved));
        assert_eq!(run.display(), (MapView::Ready, CalibrationView::Needed));
        run.tick(300_000);
        run.assert_one_save();
    }
}

#[test]
fn reports_before_the_send_outcome_cannot_certify_an_unrelated_map() {
    let (host, _) = demo_connections();
    for status in [1, 4, 6, 5] {
        let mut run = Harness::new(timer_config());
        let save = run.reach_saving(host, true);
        run.after(1, map(host, MapReport::Status(status)));
        assert_eq!(run.setup.view().stage, Stage::Saving);
        assert_eq!(run.setup.view().saving, Some(Saving::Saving));

        run.ack(1, save, SendOutcome::Sent);
        assert_eq!(run.setup.view().stage, Stage::SaveUnconfirmed);
        assert_eq!(run.setup.view().saving, Some(Saving::Unknown));
        for later in [1, 4, 6, 5] {
            run.after(1, map(host, MapReport::Status(later)));
            assert_eq!(run.setup.view().saving, Some(Saving::Unknown));
            assert_eq!(
                run.display(),
                (MapView::Unconfirmed, CalibrationView::Needed)
            );
        }
        run.assert_one_save();
    }

    let mut run = Harness::new(timer_config());
    let save = run.reach_saving(host, true);
    run.after(1, map(host, MapReport::Status(1)));
    run.after(1, map(host, MapReport::Status(2)));
    run.ack(1, save, SendOutcome::Sent);
    run.after(1, map(host, MapReport::Status(4)));
    assert_eq!(run.setup.view().stage, Stage::Done);
    run.assert_one_save();

    let mut run = Harness::new(timer_config());
    let save = run.reach_saving(host, false);
    run.ack(1, save, SendOutcome::Sent);
    run.after(1, map(host, MapReport::Status(1)));
    assert_eq!(run.setup.view().stage, Stage::SaveUnconfirmed);
    assert_eq!(run.setup.view().saving, Some(Saving::Unknown));
    assert_eq!(
        run.display(),
        (MapView::Unconfirmed, CalibrationView::Needed)
    );
    run.assert_one_save();
}

#[test]
fn a_save_timeout_waits_for_late_evidence_on_the_same_connection() {
    let (host, _) = demo_connections();
    for status in [2, 5, 6] {
        let mut run = Harness::new(timer_config());
        let save = run.reach_saving(host, true);
        run.ack(1, save, SendOutcome::Sent);
        run.tick(29_998);
        assert_eq!(run.setup.view().stage, Stage::Saving);
        run.tick(1);
        assert_eq!(run.setup.view().stage, Stage::SaveUnconfirmed);
        assert_eq!(run.setup.view().saving, Some(Saving::Unconfirmed));
        assert_eq!(
            run.display(),
            (MapView::Unconfirmed, CalibrationView::Needed)
        );
        let effects = run.after(1, map(host, MapReport::Status(status)));
        let (expected, expected_display) = match status {
            5 => {
                assert!(suppresses(effects, false));
                (Saving::Failed, (MapView::Needed, CalibrationView::NeedsMap))
            }
            6 => (Saving::Saved, (MapView::Ready, CalibrationView::Needed)),
            _ => (
                Saving::Unconfirmed,
                (MapView::Unconfirmed, CalibrationView::Needed),
            ),
        };
        let view = run.setup.view();
        assert_eq!(view.saving, Some(expected));
        if status == 5 {
            assert_eq!(view.failure, Some(Failure::SaveFailed));
        }
        assert_eq!(run.display(), expected_display);
        run.tick(300_000);
        run.assert_one_save();
    }
}

#[test]
fn save_without_an_outcome_does_not_use_even_a_late_map_report() {
    let (host, _) = demo_connections();
    let mut run = Harness::new(timer_config());
    let _ = run.reach_saving(host, true);
    run.tick(30_000);
    assert_eq!(run.setup.view().stage, Stage::SaveUnconfirmed);
    run.after(1, map(host, MapReport::Status(6)));
    assert_eq!(run.setup.view().stage, Stage::SaveUnconfirmed);
    assert_eq!(
        run.display(),
        (MapView::Unconfirmed, CalibrationView::Needed)
    );
    run.assert_one_save();
}

#[test]
fn dropping_save_while_the_host_departs_reports_disconnection_and_does_not_retry() {
    let mut run = replay_trace_through(25_501);
    assert_eq!(run.setup.view().stage, Stage::Saving);
    let save = run.last_send(Send::SaveMap);
    let outputs = run.ack(1, save, SendOutcome::Dropped(DropReason::Departing));
    assert!(outputs.iter().any(|output| matches!(
        output,
        Output::Log(row) if matches!(
            row.kind,
            SetupLogKind::SaveResult {
                reason: SaveReason::HostChanged,
                ..
            }
        )
    )));
    assert_eq!(run.setup.view().failure, Some(Failure::HostDisconnected));
    assert_eq!(run.display(), (MapView::Needed, CalibrationView::NeedsMap));
    run.tick(30_000);
    run.assert_one_save();
}

#[test]
fn gate_failure_takes_precedence_over_dropping_save_while_the_host_departs() {
    for (gate, expected) in [
        (
            SetupGate {
                hub_running: true,
                ..TRIAL
            },
            Failure::HubRunning,
        ),
        (
            SetupGate {
                dongle_present: false,
                ..TRIAL
            },
            Failure::DongleRemoved,
        ),
        (
            SetupGate {
                feature_enabled: false,
                ..TRIAL
            },
            Failure::SendingDisabled,
        ),
    ] {
        let mut run = replay_trace_through(25_501);
        let save = run.last_send(Send::SaveMap);
        run.after(1, Input::Gate(gate));
        run.ack(1, save, SendOutcome::Dropped(DropReason::Departing));

        assert_eq!(run.setup.view().failure, Some(expected));
        run.assert_one_save();
    }
}

#[test]
fn interruption_during_saving_waits_for_sent_failed_or_dropped() {
    let (host, _) = demo_connections();
    for outcome in [
        SendOutcome::Sent,
        SendOutcome::Failed,
        SendOutcome::Dropped(DropReason::Stopped),
    ] {
        let mut run = Harness::new(timer_config());
        let save = run.reach_saving(host, true);
        run.after(1, map(host, MapReport::Status(1)));
        assert_eq!(run.setup.view().stage, Stage::Saving);
        assert!(
            kinds(run.after(
                1,
                Input::Gate(SetupGate {
                    hub_running: true,
                    ..TRIAL
                })
            ))
            .is_empty()
        );
        assert_eq!(run.setup.view().stage, Stage::Saving);
        run.ack(1, save, outcome);
        if matches!(outcome, SendOutcome::Dropped(_)) {
            assert_eq!(run.setup.view().failure, Some(Failure::HubRunning));
            assert_eq!(run.display(), (MapView::Needed, CalibrationView::NeedsMap));
        } else {
            assert_eq!(run.setup.view().stage, Stage::SaveUnconfirmed);
            assert_eq!(run.setup.view().saving, Some(Saving::Unknown));
            run.after(1, map(host, MapReport::Status(4)));
            assert_eq!(
                run.display(),
                (MapView::Unconfirmed, CalibrationView::Needed)
            );
        }
        run.assert_one_save();
    }
}

#[test]
fn reconnecting_cannot_resolve_the_previous_save_on_a_new_connection() {
    let (host, _) = demo_connections();
    for first_status in [2, 6] {
        let mut run = Harness::new(timer_config());
        let save = run.reach_saving(host, true);
        run.after(
            1,
            Input::Gate(SetupGate {
                dongle_present: false,
                ..TRIAL
            }),
        );
        assert_eq!(run.setup.view().stage, Stage::Saving);
        run.ack(1, save, SendOutcome::Sent);
        assert_eq!(run.setup.view().stage, Stage::SaveUnconfirmed);
        assert_eq!(run.setup.view().saving, Some(Saving::Unknown));

        let next = connection('A', 0, 3);
        run.after(1, Input::Gate(TRIAL));
        run.connect(next, PoseStatus::Ok);
        run.after(1, map(next, MapReport::Status(first_status)));
        run.after(1, map(next, MapReport::Status(6)));
        assert_eq!(run.setup.view().saving, Some(Saving::Unknown));
        assert_eq!(
            run.display(),
            (MapView::Unconfirmed, CalibrationView::Needed)
        );
        run.assert_one_save();
        run.after(1, Input::Start);
        run.start_host(next);
        assert_eq!(
            run.display(),
            (MapView::Creating, CalibrationView::NeedsMap)
        );
    }
}

#[test]
fn pose_scanning_reports_completion_and_timeout_in_the_same_area_snapshot() {
    let (host, _) = demo_connections();
    let mut run = Harness::new(SetupConfig::default());
    run.reach_center(host);
    run.after(1, Input::Button(host));
    run.tick(4_000);
    assert_eq!(run.setup.view().stage, Stage::LowScan);
    assert_eq!(run.setup.view().areas, [AreaOutcome::Todo; 8]);
    let directions = [(0.0, 90.0), (0.0, -90.0), (90.0, 0.0), (-90.0, 0.0)];
    for round in 1..=2 {
        for (direction, (left, up)) in directions.into_iter().enumerate() {
            run.after(2_000, pose(host, PoseStatus::Ok, Some(FRONT)));
            assert!(run.setup.view().armed);
            let target = looking(left, up);
            run.after(2_000, pose(host, PoseStatus::Ok, Some(target)));
            run.after(200, pose(host, PoseStatus::Ok, Some(target)));
            let view = run.setup.view();
            assert_eq!(view.marks[direction], round);
            assert!(!view.armed);
            if round == 2 && direction == 3 {
                assert!(view.area_done);
                assert_eq!(view.areas[0], AreaOutcome::Done);
            } else {
                assert!(!view.area_done);
                assert_eq!(view.areas[0], AreaOutcome::Todo);
            }
        }
    }

    for height in 0_u8..2 {
        if height == 1 {
            run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
            run.tick(4_899);
            assert_eq!(run.setup.view().stage, Stage::HighScan);
        }
        for wall in if height == 0 { 1..4 } else { 0..4 } {
            if wall > 0 {
                let previous = looking(-90.0 * f64::from(wall - 1), 0.0);
                run.after(2_000, pose(host, PoseStatus::Ok, Some(previous)));
                let next = looking(-90.0 * f64::from(wall), 0.0);
                run.after(2_000, pose(host, PoseStatus::Ok, Some(next)));
                assert!(!run.setup.view().next_area_started);
                run.tick(1_500);
                assert!(run.setup.view().next_area_started);
            }
            run.tick(60_000);
            let view = run.setup.view();
            let index = usize::from(4 * height + wall);
            assert!(view.area_done);
            assert_eq!(view.areas[index], AreaOutcome::TimedOut);
        }
    }
    run.tick(5_000);
    let view = run.setup.view();
    assert_eq!(view.stage, Stage::Result);
    let result = view.result.expect("completed synthetic scan");
    assert_eq!(view.areas[0], AreaOutcome::Done);
    for (area, quality) in view.areas.into_iter().zip(result.areas) {
        assert_eq!(area == AreaOutcome::TimedOut, quality == AreaQuality::Poor);
    }
    assert_eq!(result.overall, AreaQuality::Poor);
}

#[test]
fn setup_intents_build_tracker_reports_only_with_the_trial_catalog() {
    use openut_command::{CommandId, TrackerAddress, tracker_builder};

    let run = replay_trace_through(u64::MAX);
    let trial = tracker_builder(CommandId::Tc50).is_some();
    let address = TrackerAddress::from_bytes([0x01, 0x02, 0x03, 0x04, 0x05]);
    let commands = [
        (Send::Identify, CommandId::Tc50, "AHT1,1,1,1"),
        (Send::Fw2, CommandId::Tc09, "FW2"),
        (Send::WifiCountry, CommandId::Tc11, "WcJP"),
        (Send::StartMapping, CommandId::Tc02m, "ATM20"),
        (Send::SetCenter, CommandId::Tc34, "pMS_SC"),
        (Send::StartLowScan, CommandId::Tc34, "pMS_ILA"),
        (Send::StartHighScan, CommandId::Tc34, "pMS_IHA"),
        (Send::EndScan, CommandId::Tc34, "pMS_ES"),
        (Send::SaveMap, CommandId::Tc33, "ALE"),
    ];
    for (kind, id, text) in commands {
        let intent = run.last_send(kind);
        assert_eq!(intent.id(), id);
        let built = intent.build(address, *b"JP");
        assert_eq!(built.is_some(), trial);
        let Some(reports) = built else {
            continue;
        };
        let reports = reports.expect("synthetic trial report");
        assert_eq!(reports.len(), 1);
        assert!(
            reports[0]
                .as_bytes_for_transport()
                .windows(text.len())
                .any(|value| value == text.as_bytes())
        );
    }
}

#[test]
fn a_new_map_marker_requires_tracking_evidence_after_it() {
    let (host, _) = demo_connections();
    for post_marker_pose in [false, true] {
        let mut run = Harness::new(SetupConfig::default());
        let [fw, _, start] = run.begin(host, PoseStatus::Ok);
        run.ack(50, fw, SendOutcome::Sent);
        run.ack(50, start, SendOutcome::Sent);
        run.after(400, map(host, MapReport::Status(2)));
        if post_marker_pose {
            run.after(1_000, pose(host, PoseStatus::Ok, Some(FRONT)));
            run.tick(2_000);
        } else {
            run.tick(3_000);
            assert_eq!(run.setup.view().stage, Stage::Starting);
            run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
        }
        assert_eq!(run.setup.view().stage, Stage::Center);
        assert_eq!(run.setup.view().start_sent, StartSent::Maybe);
    }
}

#[test]
fn zero_settle_admits_the_first_post_marker_pose_and_logs_both_proofs_together() {
    use openut_runtime::setup::{SetupLogKind as Log, StartProgress};

    assert_eq!(SetupConfig::default().settle_ms, 0);
    let (host, _) = demo_connections();
    for outcome in [SendOutcome::Sent, SendOutcome::Failed] {
        for map_marker in [false, true] {
            let mut run = Harness::new(SetupConfig::default());
            let [fw, _, start] = run.begin(host, PoseStatus::Ok);
            run.ack(1, fw, SendOutcome::Sent);
            // Neither old tracking nor a marker before the map-start receipt
            // can establish creation of the current map.
            run.after(1, map(host, MapReport::Status(2)));
            run.after(1, pose(host, PoseStatus::Lost, None));
            run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
            run.ack(1, start, outcome);
            run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
            run.tick(100);
            assert_eq!(run.setup.view().stage, Stage::Starting);

            let marker = if map_marker {
                map(host, MapReport::Status(2))
            } else {
                pose(host, PoseStatus::RecentlyLost, Some(FRONT))
            };
            run.after(1, marker);
            run.tick(100);
            assert_eq!(run.setup.view().stage, Stage::Starting);
            let outputs = run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
            let progress: Vec<_> = outputs
                .iter()
                .filter_map(|output| match output {
                    Output::Log(row) => match row.kind {
                        Log::StartProgress(progress) => Some((row.at_ms, progress)),
                        _ => None,
                    },
                    _ => None,
                })
                .collect();
            assert_eq!(
                progress,
                [
                    (run.at, StartProgress::TrackingStarted),
                    (run.at, StartProgress::Settled),
                ]
            );
            assert_eq!(run.setup.view().stage, Stage::Center);
        }
    }
}

#[test]
fn configured_settle_interval_begins_at_fresh_tracking_and_resets_on_loss() {
    use openut_runtime::setup::{SetupLogKind as Log, StartProgress};

    let (host, _) = demo_connections();
    let mut run = Harness::new(SetupConfig {
        settle_ms: 2_000,
        ..SetupConfig::default()
    });
    let [_, _, start] = run.begin(host, PoseStatus::Ok);
    run.ack(1, start, SendOutcome::Sent);
    run.after(1, map(host, MapReport::Status(2)));
    run.tick(5_000);
    run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
    run.tick(1_999);
    assert_eq!(run.setup.view().stage, Stage::Starting);
    run.after(0, pose(host, PoseStatus::Lost, None));
    run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
    run.tick(1_999);
    assert_eq!(run.setup.view().stage, Stage::Starting);
    run.tick(1);
    assert_eq!(run.setup.view().stage, Stage::Center);
    let progress: Vec<_> = log_rows(&run)
        .into_iter()
        .filter_map(|row| match row.kind {
            Log::StartProgress(
                progress @ (StartProgress::TrackingStarted
                | StartProgress::TrackingReset
                | StartProgress::Settled),
            ) => Some(progress),
            _ => None,
        })
        .collect();
    assert_eq!(
        progress,
        [
            StartProgress::TrackingStarted,
            StartProgress::TrackingReset,
            StartProgress::TrackingStarted,
            StartProgress::Settled,
        ]
    );
}

#[test]
fn low_intro_waits_for_a_level_target_hold_after_its_minimum() {
    let (host, _) = demo_connections();
    let mut run = Harness::new(SetupConfig::default());
    run.reach_center(host);
    run.after(1, Input::Button(host));
    run.after(1, pose(host, PoseStatus::Ok, Some(looking(45.0, 0.0))));
    run.tick(4_000);
    assert_eq!(run.setup.view().stage, Stage::LowIntro);
    assert!(run.setup.view().area.is_none());
    assert_eq!(run.setup.view().marks, [0; 4]);
    assert!(!kinds(&run.trace).contains(&Send::StartLowScan));

    run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
    run.tick(1_499);
    assert_eq!(run.setup.view().stage, Stage::LowIntro);
    // Facing the right heading while tilted beyond the level limit resets
    // the hold, even though the intro's minimum has already elapsed.
    run.after(0, pose(host, PoseStatus::Ok, Some(looking(0.0, 30.0))));
    run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
    run.tick(1_499);
    assert_eq!(run.setup.view().stage, Stage::LowIntro);
    let outputs = run.tick(1);
    assert!(kinds(outputs).is_empty());
    let view = run.setup.view();
    assert_eq!(view.stage, Stage::LowScan);
    assert_eq!(view.area.map(|area| area.index), Some(0));
    assert!(view.next_area_started && view.armed);
    assert_eq!(view.marks, [0; 4]);
}

#[test]
fn a_pending_height_has_no_area_timeout_and_still_honors_cancel_and_overall_timeout() {
    let (host, _) = demo_connections();
    for cancel in [false, true] {
        let mut run = Harness::new(SetupConfig {
            scan: ScanConfig::try_from(ScanSettings {
                area_max: Duration::from_millis(1),
                ..ScanSettings::default()
            })
            .unwrap(),
            max_ms: 10_000,
            ..SetupConfig::default()
        });
        run.reach_center(host);
        run.after(1, Input::Button(host));
        run.after(1, pose(host, PoseStatus::Ok, Some(looking(90.0, 0.0))));
        run.tick(5_000);
        assert_eq!(run.setup.view().stage, Stage::LowIntro);
        assert!(run.setup.view().area.is_none());
        assert!(run.setup.view().failure.is_none());
        if cancel {
            run.after(1, Input::Cancel);
            assert!(run.setup.view().cancelled);
        } else {
            run.tick(5_000);
            assert_eq!(run.setup.view().failure, Some(Failure::TimedOut));
        }
        run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
        run.tick(1_000);
        assert_eq!(run.setup.view().stage, Stage::LowIntro);
        assert!(run.setup.view().area.is_none());
        assert!(!kinds(&run.trace).contains(&Send::StartLowScan));
        assert!(!kinds(&run.trace).contains(&Send::SaveMap));
    }
}

#[test]
fn pose_height_admission_retains_completion_and_all_phases_can_still_save() {
    let (host, _) = demo_connections();
    let mut run = Harness::new(SetupConfig {
        scan: ScanConfig::try_from(ScanSettings {
            area_max: Duration::from_millis(500),
            ..ScanSettings::default()
        })
        .unwrap(),
        ..SetupConfig::default()
    });
    run.reach_center(host);
    run.after(
        0,
        Input::MapQuality {
            connection: host,
            values: [70; 8],
        },
    );
    run.after(1, map(host, MapReport::Status(2)));
    run.after(1, Input::Button(host));
    run.tick(3_999);
    assert_eq!(run.setup.view().stage, Stage::LowIntro);
    run.tick(1);
    assert_eq!(run.setup.view().stage, Stage::LowScan);

    for area in 0..4 {
        run.tick(500);
        assert_eq!(run.setup.view().area.map(|area| area.index), Some(area));
        assert!(run.setup.view().area_done);
        if area < 3 {
            run.after(
                1,
                pose(
                    host,
                    PoseStatus::Ok,
                    Some(looking(-90.0 * f64::from(area + 1), 0.0)),
                ),
            );
            run.tick(4_399);
            assert!(run.setup.view().next_area_started);
        }
    }
    assert_eq!(run.setup.view().stage, Stage::HighIntro);
    run.tick(4_899);
    assert_eq!(run.setup.view().stage, Stage::HighIntro);
    run.tick(1);
    // The previous area's heading never admits the next height by time alone.
    assert_eq!(run.setup.view().stage, Stage::HighIntro);
    assert_eq!(run.setup.view().area.map(|area| area.index), Some(3));
    assert!(run.setup.view().area_done);
    assert!(!kinds(&run.trace).contains(&Send::StartHighScan));
    run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
    run.tick(999);
    // Missing orientation restarts the dwell; a usable lost pose now preserves it.
    run.after(0, pose(host, PoseStatus::RecentlyLost, None));
    run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
    run.tick(1_499);
    assert_eq!(run.setup.view().stage, Stage::HighIntro);
    run.tick(1);
    assert_eq!(run.setup.view().stage, Stage::HighScan);
    assert_eq!(run.setup.view().area.map(|area| area.index), Some(4));

    for area in 4..8 {
        run.tick(500);
        assert_eq!(run.setup.view().area.map(|area| area.index), Some(area));
        if area < 7 {
            run.after(
                1,
                pose(
                    host,
                    PoseStatus::Ok,
                    Some(looking(-90.0 * f64::from(area - 3), 0.0)),
                ),
            );
            run.tick(4_399);
            assert!(run.setup.view().next_area_started);
        }
    }
    assert_eq!(run.setup.view().stage, Stage::Refining);
    assert_eq!(run.setup.view().areas, [AreaOutcome::TimedOut; 8]);
    run.tick(5_000);
    assert_eq!(run.setup.view().stage, Stage::Result);
    run.tick(3_000);
    let save = run.last_send(Send::SaveMap);
    run.ack(1, save, SendOutcome::Sent);
    run.after(1, map(host, MapReport::Status(4)));
    assert_eq!(run.setup.view().stage, Stage::Done);
    assert_eq!(run.setup.view().saving, Some(Saving::Saved));
    run.assert_one_save();
}

#[test]
fn pending_intents_keep_only_their_valid_gate_connection_and_attempt() {
    let (host, _) = demo_connections();
    for stop in [
        Input::Disconnected(host),
        Input::Gate(SetupGate {
            hub_running: true,
            ..TRIAL
        }),
    ] {
        let mut run = Harness::new(SetupConfig::default());
        let pending = run.begin(host, PoseStatus::Lost);
        assert!(!run.setup.is_current(run.last_send(Send::Identify)));
        assert!(pending.iter().all(|send| run.setup.is_current(*send)));

        run.after(1, Input::Cancel);
        assert!(pending.iter().all(|send| run.setup.is_current(*send)));
        run.after(1, stop);
        run.after(1, Input::Gate(TRIAL));
        assert!(pending.iter().all(|send| !run.setup.is_current(*send)));
        assert_eq!(count_clears(run.ack(1, pending[2], SendOutcome::Sent)), 1);
        assert_eq!(run.setup.view().start_sent, StartSent::Maybe);
    }

    let mut run = replay_trace_through(25_501);
    let save = run.last_send(Send::SaveMap);
    assert!(run.setup.is_current(save));
    run.after(
        1,
        Input::Gate(SetupGate {
            hub_running: true,
            ..TRIAL
        }),
    );
    assert_eq!(run.setup.view().stage, Stage::Saving);
    assert!(!run.setup.is_current(save));
    run.after(1, Input::Gate(TRIAL));
    assert!(!run.setup.is_current(save));
    run.ack(1, save, SendOutcome::Dropped(DropReason::Stopped));
    assert_eq!(run.display(), (MapView::Needed, CalibrationView::NeedsMap));
    run.assert_one_save();
}

#[test]
fn stale_connection_snapshots_cannot_change_the_selected_tracker() {
    let (old, _) = demo_connections();
    let active = connection('A', 0, 9);
    let mut run = Harness::new(SetupConfig::default());
    run.feed(0, Input::Gate(TRIAL));
    run.connect(old, PoseStatus::Ok);
    run.connect(active, PoseStatus::Lost);
    run.connect(old, PoseStatus::Ok);
    let identify = sends(run.after(1, Input::Start));
    assert_eq!(identify.len(), 1);
    assert_eq!(identify[0].connection, active);
    assert!(kinds(run.after(1, Input::Button(old))).is_empty());
    assert_eq!(run.setup.view().stage, Stage::Identify);
    run.start_host(active);

    run.after(1, Input::Disconnected(active));
    run.connect(active, PoseStatus::Lost);
    assert!(kinds(run.after(1, Input::Start)).is_empty());
}

#[test]
fn only_the_active_host_can_raise_the_scan_speed_hint() {
    use openut_runtime::setup::SetupHint;

    let (host, other) = demo_connections();
    let mut run = Harness::new(SetupConfig::default());
    run.reach_center(host);
    run.connect(other, PoseStatus::Ok);
    run.after(1, Input::Button(host));
    run.tick(4_000);
    run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
    let front = run.setup.view();
    assert!(front.aim.is_some() && front.orientation.is_some());
    assert_eq!(front.hint, None);
    run.after(1, Input::Overspeed(other));
    assert_eq!(run.setup.view().hint, None);
    run.after(1, Input::Overspeed(host));
    assert_eq!(run.setup.view().hint, Some(SetupHint::MoveSlowly));
    run.tick(1_000);
    assert_eq!(run.setup.view().hint, None);
}

#[test]
fn timer_areas_finish_at_their_timer_instead_of_the_pose_timeout() {
    let (host, _) = demo_connections();
    let mut run = Harness::new(SetupConfig {
        scan: ScanConfig::try_from(ScanSettings {
            progress: ProgressMode::Timer,
            area_timer: Duration::from_secs(1),
            area_max: Duration::from_millis(500),
            ..ScanSettings::default()
        })
        .expect("synthetic timer settings"),
        ..SetupConfig::default()
    });
    run.reach_center(host);
    run.after(1, Input::Button(host));
    run.tick(4_000);
    run.tick(500);
    let view = run.setup.view();
    assert_eq!(view.areas[0], AreaOutcome::Todo);
    assert!(!view.area_done);
    assert_eq!(view.marks.iter().sum::<u8>(), 4);
    run.tick(500);
    let view = run.setup.view();
    assert!(view.area_done);
    assert_eq!(view.areas[0], AreaOutcome::Done);
    assert_eq!(view.marks, [2; 4]);
}

#[test]
fn a_pose_after_the_timer_shows_area_completion_before_the_next_area() {
    let (host, _) = demo_connections();
    let mut run = Harness::new(timer_config());
    run.reach_center(host);
    run.after(1, Input::Button(host));
    run.tick(4_000);
    assert_eq!(run.setup.view().area.map(|area| area.index), Some(0));

    run.after(1_001, pose(host, PoseStatus::Ok, Some(FRONT)));
    let completed = run.setup.view();
    assert_eq!(completed.area.map(|area| area.index), Some(0));
    assert_eq!(completed.areas[0], AreaOutcome::Done);
    assert!(completed.area_done);
    assert!(!completed.next_area_started);

    run.tick(1);
    let next = run.setup.view();
    assert_eq!(next.area.map(|area| area.index), Some(1));
    assert_eq!(next.areas[0], AreaOutcome::Done);
    assert_eq!(next.areas[1], AreaOutcome::Todo);
    assert!(!next.area_done);
    assert!(next.next_area_started);
}

#[test]
fn operation_occupation_follows_the_replayed_setup_stages_through_completion() {
    let idle = Harness::new(timer_config());
    assert_eq!(idle.setup.view().stage, Stage::Idle);
    assert!(!idle.setup.operation_active());
    for (at_ms, stage) in [
        (6, Stage::Identify),
        (3_000, Stage::Starting),
        (6_300, Stage::Center),
        (6_304, Stage::LowIntro),
        (11_304, Stage::LowScan),
        (14_304, Stage::HighIntro),
        (19_304, Stage::HighScan),
        (22_304, Stage::Refining),
        (22_501, Stage::Result),
        (25_501, Stage::Saving),
    ] {
        let run = replay_trace_through(at_ms);
        assert_eq!(run.setup.view().stage, stage);
        assert!(run.setup.operation_active(), "setup must occupy {stage:?}");
    }
    let mut completed = replay_trace_through(u64::MAX);
    assert_eq!(completed.setup.view().stage, Stage::Done);
    assert!(!completed.setup.operation_active());
    completed.after(1, Input::Start);
    assert_eq!(completed.setup.view().stage, Stage::Identify);
    assert!(completed.setup.operation_active());
}

#[test]
fn save_confirmation_wait_releases_occupation_for_both_unconfirmed_and_unknown_outcomes() {
    let (host, _) = demo_connections();
    for confirmed_map in [true, false] {
        let mut run = Harness::new(timer_config());
        let save = run.reach_saving(host, confirmed_map);
        assert!(run.setup.operation_active());
        run.ack(1, save, SendOutcome::Sent);
        if confirmed_map {
            run.tick(30_000);
            assert_eq!(run.setup.view().saving, Some(Saving::Unconfirmed));
        } else {
            run.after(1, map(host, MapReport::Status(1)));
            assert_eq!(run.setup.view().saving, Some(Saving::Unknown));
        }
        assert_eq!(run.setup.view().stage, Stage::SaveUnconfirmed);
        assert!(!run.setup.operation_active());
        assert!(kinds(run.tick(1)).is_empty());
        run.after(1, Input::Start);
        assert_eq!(run.setup.view().stage, Stage::Identify);
        assert!(run.setup.operation_active());
    }
}

#[test]
fn cancelled_and_failed_scans_release_occupation_while_retaining_their_progress_stage() {
    for stopped_by in [
        Input::Cancel,
        Input::Gate(SetupGate {
            hub_running: true,
            ..TRIAL
        }),
    ] {
        let mut run = replay_trace_through(11_304);
        let progress = run.setup.view();
        assert_eq!(progress.stage, Stage::LowScan);
        assert!(run.setup.operation_active());
        assert!(kinds(run.after(1, stopped_by)).is_empty());
        let stopped = run.setup.view();
        assert_eq!(stopped.stage, progress.stage);
        assert_eq!(stopped.areas, progress.areas);
        assert!(stopped.cancelled || stopped.failure == Some(Failure::HubRunning));
        assert!(!run.setup.operation_active());
        assert!(kinds(run.tick(1)).is_empty());
        // Restoring the physical gate does not resume the cancelled/failed attempt.
        run.after(1, Input::Gate(TRIAL));
        assert!(!run.setup.operation_active());
        run.after(1, Input::Start);
        assert_eq!(run.setup.view().stage, Stage::Identify);
        assert!(run.setup.operation_active());
    }
}

fn log_rows(run: &Harness) -> Vec<&openut_runtime::setup::SetupLog> {
    run.trace
        .iter()
        .filter_map(|output| match output {
            Output::Log(row) => Some(row.as_ref()),
            _ => None,
        })
        .collect()
}

#[test]
fn low_notification_requires_each_direction_and_not_four_total_marks() {
    use openut_runtime::setup::{QueueReason, SetupLogKind as Log};
    let (host, _) = demo_connections();
    let mut run = Harness::new(SetupConfig::default());
    run.reach_center(host);
    run.after(1, Input::Button(host));
    assert!(kinds(run.tick(4_000)).is_empty());
    for (left, up) in [(0.0, 90.0), (0.0, 90.0), (0.0, -90.0), (90.0, 0.0)] {
        run.after(2_000, pose(host, PoseStatus::Ok, Some(FRONT)));
        run.after(2_000, pose(host, PoseStatus::Ok, Some(looking(left, up))));
        run.after(200, pose(host, PoseStatus::Ok, Some(looking(left, up))));
    }
    assert_eq!(run.setup.view().marks, [2, 1, 1, 0]);
    assert!(!kinds(&run.trace).contains(&Send::StartLowScan));
    run.after(2_000, pose(host, PoseStatus::Ok, Some(FRONT)));
    run.after(2_000, pose(host, PoseStatus::Ok, Some(looking(-90.0, 0.0))));
    assert_eq!(
        kinds(run.after(200, pose(host, PoseStatus::Ok, Some(looking(-90.0, 0.0))))),
        [Send::StartLowScan]
    );
    assert!(log_rows(&run).iter().any(|row| matches!(
        row.kind,
        Log::Queued {
            command: Send::StartLowScan,
            reason: QueueReason::FirstDirections
        }
    )));
}

#[test]
fn timer_notification_waits_for_half_and_pose_timeout_uses_fallback_reason() {
    use openut_runtime::setup::{QueueReason, SetupLogKind as Log};
    let (host, _) = demo_connections();
    let mut run = Harness::new(timer_config());
    run.reach_center(host);
    run.after(1, Input::Button(host));
    run.tick(4_000);
    assert!(kinds(run.tick(499)).is_empty());
    assert_eq!(kinds(run.tick(1)), [Send::StartLowScan]);
    assert!(kinds(run.tick(500)).is_empty());
    let mut run = Harness::new(SetupConfig::default());
    run.reach_center(host);
    run.after(1, Input::Button(host));
    run.tick(4_000);
    assert_eq!(kinds(run.tick(60_000)), [Send::StartLowScan]);
    assert!(log_rows(&run).iter().any(|row| matches!(
        row.kind,
        Log::Queued {
            command: Send::StartLowScan,
            reason: QueueReason::FirstAreaFinished
        }
    )));
}

#[test]
fn center_loss_hint_countdown_and_negative_status_are_precise() {
    use openut_runtime::setup::{SetupHint, SetupLogKind as Log, SetupLost};
    let (host, _) = demo_connections();
    let mut run = Harness::new(SetupConfig::default());
    run.reach_center(host);
    run.after(1, pose(host, PoseStatus::Other(-1), None));
    assert_eq!(run.setup.view().hint, Some(SetupHint::TrackingLost));
    assert!(run.setup.view().lost.is_none());
    assert!(kinds(run.after(1, Input::Button(host))).is_empty());
    run.tick(498);
    assert!(run.setup.view().lost.is_none());
    run.tick(1);
    assert_eq!(
        run.setup.view().lost,
        Some(SetupLost {
            elapsed_s: 0,
            remaining_s: 20
        })
    );
    assert!(
        log_rows(&run)
            .iter()
            .any(|row| matches!(row.kind, Log::TrackingLost { status: -1, .. }))
    );
    run.tick(19_499);
    assert!(run.setup.view().failure.is_none());
    assert!(kinds(run.tick(1)).is_empty());
    assert_eq!(
        run.setup.view().failure,
        Some(Failure::TrackingNotRecovered)
    );
    assert_eq!(run.setup.view().start_sent, StartSent::Maybe);
    assert_eq!(run.display(), (MapView::Needed, CalibrationView::NeedsMap));
}

#[test]
fn loss_spans_intro_and_scan_ticks_without_waiting_for_another_pose() {
    let (host, _) = demo_connections();
    let mut run = Harness::new(timer_config());
    run.reach_center(host);
    run.after(1, Input::Button(host));
    run.after(
        1,
        pose(host, PoseStatus::RecentlyLost, Some(looking(30.0, 0.0))),
    );
    let cut = run.at;
    assert!(kinds(run.tick(3_999)).is_empty());
    assert_eq!(run.setup.view().stage, Stage::LowScan);
    run.tick(10_000);
    assert_eq!(run.setup.view().marks, [0; 4]);
    assert!(!run.setup.view().area_done);
    run.feed(cut + 19_999, Input::Tick);
    assert!(run.setup.view().failure.is_none());
    assert!(kinds(run.feed(cut + 20_000, Input::Tick)).is_empty());
    assert_eq!(
        run.setup.view().failure,
        Some(Failure::TrackingNotRecovered)
    );
    assert!(!kinds(&run.trace).contains(&Send::StartLowScan));
}

#[test]
fn loss_logs_are_bounded_but_area_summary_keeps_twenty_one_intervals() {
    use openut_runtime::setup::SetupLogKind as Log;
    let (host, _) = demo_connections();
    let mut run = Harness::new(timer_config());
    run.reach_center(host);
    run.after(1, Input::Button(host));
    run.tick(4_000);
    for _ in 0..21 {
        run.after(1, pose(host, PoseStatus::RecentlyLost, Some(FRONT)));
        run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
    }
    run.tick(1_000);
    let rows = log_rows(&run);
    assert_eq!(
        rows.iter()
            .filter(|row| matches!(row.kind, Log::TrackingLost { .. }))
            .count(),
        20
    );
    assert_eq!(
        rows.iter()
            .filter(|row| matches!(row.kind, Log::TrackingRecovered { .. }))
            .count(),
        20
    );
    assert!(rows.iter().any(|row| matches!(
        row.kind,
        Log::AreaFinished {
            area: 0,
            loss_count: 21,
            lost_ms: 21,
            ..
        }
    )));
}

#[test]
fn unknown_notice_kinds_keep_digit_identity_and_never_accept_wrong_contexts() {
    use openut_runtime::setup::SetupLogKind as Log;
    let (host, other) = demo_connections();
    let mut run = Harness::new(SetupConfig::default());
    let _ = run.begin(host, PoseStatus::Lost);
    for (kind, digits) in [(83, 2), (83, 3), (0, 2)] {
        run.after(
            1,
            Input::UnknownNotice {
                connection: host,
                kind,
                digits,
            },
        );
    }
    for (target, kind, digits) in [
        (other, 94, 2),
        (host, 83, 1),
        (host, 999, 2),
        (host, 1000, 3),
    ] {
        run.after(
            1,
            Input::UnknownNotice {
                connection: target,
                kind,
                digits,
            },
        );
    }
    let rows: Vec<_> = log_rows(&run)
        .into_iter()
        .filter(|row| matches!(row.kind, Log::UnknownNotice { .. }))
        .collect();
    assert_eq!(rows.len(), 3);
    for (row, expected) in rows.into_iter().zip(["p83", "p083", "p00"]) {
        assert!(row.to_string().ends_with(expected));
        assert!(!row.to_string().contains("p83:9:8"));
    }
    run.after(1, Input::Cancel);
    assert!(
        !run.after(
            1,
            Input::UnknownNotice {
                connection: host,
                kind: 94,
                digits: 2
            }
        )
        .iter()
        .any(
            |row| matches!(row, Output::Log(log) if matches!(log.kind, Log::UnknownNotice { .. }))
        )
    );
}

#[test]
fn tracker_status_diagnostics_keep_only_researched_codes_and_current_host_context() {
    use openut_runtime::TrackerStatusCode;
    use openut_runtime::setup::SetupLogKind as Log;
    let (host, other) = demo_connections();
    let stale = SetupConnection {
        conn: ConnId(host.conn.0 + 20),
        ..host
    };
    let mut run = Harness::new(SetupConfig::default());
    let _ = run.begin(host, PoseStatus::Lost);
    for (own, code) in [(true, 0), (true, 8), (true, 11), (false, 11), (false, 987)] {
        let input = Input::TrackerStatus {
            connection: host,
            own,
            code,
        };
        assert!(!format!("{input:?}").contains("987"));
        let output = run.after(1, input);
        assert!(sends(output).is_empty());
        assert!(output.iter().any(|row| matches!(row,
            Output::Log(log) if log.kind == Log::TrackerStatus {
                own,
                code: TrackerStatusCode::from_raw(code),
            }
        )));
        assert!(!format!("{output:?}").contains("987"));
    }
    for connection in [other, stale] {
        assert!(
            !run.after(
                1,
                Input::TrackerStatus {
                    connection,
                    own: true,
                    code: 11,
                },
            )
            .iter()
            .any(|row| matches!(row, Output::Log(log) if matches!(log.kind, Log::TrackerStatus { .. })))
        );
    }
    let rows: Vec<_> = log_rows(&run)
        .into_iter()
        .filter(|row| matches!(row.kind, Log::TrackerStatus { .. }))
        .collect();
    assert_eq!(rows.len(), 5);
    for (row, suffix) in rows.into_iter().zip([
        "tracker_status=p83 subject=self code=0",
        "tracker_status=p83 subject=self code=8",
        "tracker_status=p83 subject=self code=11",
        "tracker_status=p83 subject=other code=11",
        "tracker_status=p83 subject=other code=不明",
    ]) {
        assert!(row.to_string().ends_with(suffix));
        assert!(!row.to_string().contains("987"));
    }
    run.after(1, Input::Cancel);
    assert!(
        !run.after(
            1,
            Input::TrackerStatus {
                connection: host,
                own: true,
                code: 11,
            },
        )
        .iter()
        .any(
            |row| matches!(row, Output::Log(log) if matches!(log.kind, Log::TrackerStatus { .. }))
        )
    );
}

#[test]
fn starting_stop_reports_missing_proofs_and_center_buttons_log_rejections() {
    use openut_runtime::setup::{SetupLogKind as Log, StartProgress};
    let (host, _) = demo_connections();
    let mut run = Harness::new(SetupConfig::default());
    run.begin(host, PoseStatus::Lost);
    run.tick(30_000);
    assert!(log_rows(&run).iter().any(|row| matches!(
        row.kind,
        Log::StartProgress(StartProgress::Missing {
            mapping_result: true,
            marker: true,
            settled: true
        })
    )));
    let mut run = Harness::new(SetupConfig::default());
    run.reach_center(host);
    run.after(1, pose(host, PoseStatus::Ok, Some(looking(0.0, 60.0))));
    run.after(1, Input::Button(host));
    assert!(log_rows(&run).iter().any(|row| matches!(
        row.kind,
        Log::CenterButton {
            accepted: false,
            tracked: true,
            angle_tenths: Some(600)
        }
    )));
}

#[test]
fn disarming_is_logged_on_the_actual_transition_without_pose_spam() {
    use openut_runtime::setup::SetupLogKind as Log;
    let (host, _) = demo_connections();
    for show_ms in [0, 500] {
        let mut run = Harness::new(SetupConfig {
            lost_show_ms: show_ms,
            ..SetupConfig::default()
        });
        run.reach_center(host);
        run.after(1, Input::Button(host));
        run.tick(4_000);
        run.after(1, pose(host, PoseStatus::Ok, Some(FRONT)));
        assert!(run.setup.view().armed);
        run.after(1, pose(host, PoseStatus::RecentlyLost, Some(FRONT)));
        if show_ms == 0 {
            assert!(
                log_rows(&run)
                    .iter()
                    .any(|row| matches!(row.kind, Log::TrackingLost { disarmed: true, .. }))
            );
        } else {
            assert!(run.setup.view().armed);
            run.tick(500);
            assert!(!run.setup.view().armed);
            assert_eq!(
                log_rows(&run)
                    .iter()
                    .filter(|row| matches!(row.kind, Log::TrackingDisarmed { .. }))
                    .count(),
                1
            );
            let before = log_rows(&run).len();
            run.tick(100);
            run.after(
                100,
                pose(host, PoseStatus::RecentlyLost, Some(looking(30.0, 0.0))),
            );
            assert_eq!(log_rows(&run).len(), before);
        }
    }
}

#[test]
fn center_loss_counters_do_not_leak_into_refining_or_save_stage_summaries() {
    use openut_runtime::setup::SetupLogKind as Log;
    let (host, _) = demo_connections();
    let mut run = Harness::new(timer_config());
    run.reach_center(host);
    run.after(
        0,
        Input::MapQuality {
            connection: host,
            values: [70; 8],
        },
    );
    run.after(1, pose(host, PoseStatus::RecentlyLost, Some(FRONT)));
    run.after(10, pose(host, PoseStatus::Ok, Some(FRONT)));
    run.after(1, map(host, MapReport::Status(2)));
    run.after(1, Input::Button(host));
    run.tick(4_000);
    run.finish_height();
    run.tick(4_000);
    run.finish_height();
    assert_eq!(run.setup.view().stage, Stage::Refining);
    run.after(1, pose(host, PoseStatus::Lost, None));
    run.tick(20_000);
    assert!(run.setup.view().failure.is_none());
    assert!(run.setup.view().lost.is_none());
    run.tick(3_000);
    let save = run.last_send(Send::SaveMap);
    run.ack(1, save, SendOutcome::Sent);
    run.after(1, map(host, MapReport::Status(4)));
    assert!(log_rows(&run).iter().any(|row| matches!(
        row.kind,
        Log::StageChanged {
            from: Stage::Center,
            losses: 1,
            recoveries: 1,
            lost_ms: 10,
            ..
        }
    )));
    for row in log_rows(&run) {
        if let Log::StageChanged {
            from: Stage::Refining | Stage::Result | Stage::Saving,
            losses,
            recoveries,
            lost_ms,
            ..
        } = row.kind
        {
            assert_eq!((losses, recoveries, lost_ms), (0, 0, 0));
        }
    }
}

#[test]
fn restarting_after_done_logs_the_actual_previous_stage() {
    use openut_runtime::setup::SetupLogKind as Log;
    let (host, _) = demo_connections();
    let mut run = Harness::new(timer_config());
    let save = run.reach_saving(host, true);
    run.ack(1, save, SendOutcome::Sent);
    run.after(1, map(host, MapReport::Status(4)));
    assert_eq!(run.setup.view().stage, Stage::Done);
    let output = run.after(1, Input::Start);
    assert!(output.iter().any(|row| matches!(row, Output::Log(log) if matches!(log.kind, Log::StageChanged { from: Stage::Done, to: Stage::Identify, .. }))));
    assert_eq!(run.setup.view().stage, Stage::Identify);
    assert_eq!(run.setup.view().start_sent, StartSent::NotYet);
}
