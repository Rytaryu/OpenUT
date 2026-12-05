use openut_core::event::PoseStatus;
use openut_dongle::record::TrackerLabel;
use openut_runtime::setup::scan::{ProgressMode, ScanConfig, ScanSettings};
use openut_runtime::setup::{
    Setup, SetupConfig, SetupConnection, SetupGate, SetupInput, SetupOutput, SetupSend,
    SetupSendKind, Stage,
};
use openut_runtime::{ConnId, SendOutcome, Slot, Target};
use openut_space::Quat;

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

fn connection(slot: u8, label: char, revision: u64) -> SetupConnection {
    SetupConnection {
        target: Target {
            slot: Slot::new(slot).unwrap(),
            label: TrackerLabel(label),
        },
        conn: ConnId(revision),
    }
}

fn button(connection: SetupConnection, pressed: bool) -> SetupInput {
    SetupInput::ButtonState {
        connection,
        pressed,
    }
}

fn pose(connection: SetupConnection, status: PoseStatus, orientation: Quat) -> SetupInput {
    SetupInput::Pose {
        connection,
        status,
        orientation: Some(orientation),
    }
}

fn sends(outputs: &[SetupOutput]) -> Vec<SetupSend> {
    outputs
        .iter()
        .filter_map(|output| match output {
            SetupOutput::Send(send) if send.kind != SetupSendKind::Identify => Some(*send),
            _ => None,
        })
        .collect()
}

struct Trace {
    setup: Setup,
    at: u64,
    history: Vec<(u64, SetupSend)>,
    a: SetupConnection,
    b: SetupConnection,
}

impl Trace {
    fn new(progress: ProgressMode) -> Self {
        let config = SetupConfig {
            scan: ScanConfig::try_from(ScanSettings {
                progress,
                ..ScanSettings::default()
            })
            .unwrap(),
            settle_ms: 1,
            intro_ms: 1_000,
            ..SetupConfig::default()
        };
        let a = connection(0, 'A', 1);
        let b = connection(1, 'B', 2);
        let mut trace = Self {
            setup: Setup::new(config),
            at: 0,
            history: Vec::new(),
            a,
            b,
        };
        trace.feed(0, SetupInput::Gate(TRIAL));
        for tracker in [a, b] {
            trace.feed(1, SetupInput::Connected(tracker));
        }
        for tracker in [a, b] {
            trace.feed(2, pose(tracker, PoseStatus::Ok, FRONT));
        }
        trace
    }

    fn identify() -> Self {
        let mut trace = Self::new(ProgressMode::Pose);
        trace.feed(10, SetupInput::Start);
        assert_eq!(trace.setup.view().stage, Stage::Identify);
        trace
    }

    fn feed(&mut self, at: u64, input: SetupInput) -> Vec<SetupSend> {
        assert!(at >= self.at, "synthetic inputs must be chronological");
        self.at = at;
        let sends = sends(&self.setup.apply(at, input));
        self.history.extend(sends.iter().map(|send| (at, *send)));
        sends
    }

    fn center(&mut self) {
        self.feed(10, SetupInput::Start);
        let start = self.feed(20, SetupInput::Button(self.b));
        assert_eq!(start.len(), 3);
        for send in start {
            self.feed(
                21,
                SetupInput::SendResult {
                    seq: send.seq,
                    outcome: SendOutcome::Sent,
                },
            );
        }
        self.feed(22, pose(self.b, PoseStatus::Lost, FRONT));
        self.feed(23, pose(self.b, PoseStatus::Ok, FRONT));
        self.feed(24, pose(self.b, PoseStatus::Ok, FRONT));
        assert_eq!(self.setup.view().stage, Stage::Center);
    }
}

#[test]
fn chronological_short_press_replay_selects_the_pressed_tracker_only_on_release() {
    let mut trace = Trace::identify();
    assert!(trace.feed(20, button(trace.b, true)).is_empty());
    assert_eq!(trace.setup.view().stage, Stage::Identify);
    // Repeated held values must not move the start of the press.
    assert!(trace.feed(80, button(trace.b, true)).is_empty());
    let start = trace.feed(140, button(trace.b, false));
    assert_eq!(
        start.iter().map(|send| send.kind).collect::<Vec<_>>(),
        [
            SetupSendKind::Fw2,
            SetupSendKind::WifiCountry,
            SetupSendKind::StartMapping,
        ]
    );
    assert!(start.iter().all(|send| send.connection == trace.b));
    assert_eq!(trace.setup.view().host, Some(TrackerLabel('B')));
    assert_eq!(trace.setup.view().stage, Stage::Starting);
    assert!(trace.history.iter().all(|(at, _)| *at == 140));
}

#[test]
fn one_second_or_longer_is_not_short_even_with_repeated_held_reports() {
    for duration in [1_000, 1_001, 5_000] {
        let mut trace = Trace::identify();
        trace.feed(20, button(trace.b, true));
        trace.feed(520, button(trace.b, true));
        assert!(trace.feed(20 + duration, button(trace.b, false)).is_empty());
        assert_eq!(trace.setup.view().stage, Stage::Identify);
        assert!(trace.history.is_empty());
    }
}

#[test]
fn a_power_off_without_a_release_never_selects_a_setup_host() {
    let mut trace = Trace::identify();
    trace.feed(20, button(trace.b, true));
    for at in [1_020, 2_020, 3_020, 4_020] {
        trace.feed(at, button(trace.b, true));
    }
    // The departure notification is represented by removal of this connection.
    assert!(
        trace
            .feed(5_020, SetupInput::Disconnected(trace.b))
            .is_empty()
    );
    assert!(trace.feed(6_020, SetupInput::Tick).is_empty());
    assert_eq!(trace.setup.view().stage, Stage::Identify);
    assert!(trace.history.is_empty());
}

#[test]
fn orphan_releases_and_presses_started_before_or_at_identify_are_ignored() {
    for press_at in [None, Some(5), Some(10)] {
        let mut trace = Trace::new(ProgressMode::Pose);
        if let Some(at) = press_at.filter(|at| *at < 10) {
            trace.feed(at, button(trace.b, true));
        }
        trace.feed(10, SetupInput::Start);
        if press_at == Some(10) {
            trace.feed(10, button(trace.b, true));
        }
        assert!(trace.feed(130, button(trace.b, false)).is_empty());
        assert_eq!(trace.setup.view().stage, Stage::Identify);
        assert!(trace.history.is_empty());
    }
}

#[test]
fn a_press_from_an_old_connection_cannot_be_completed_by_the_new_connection() {
    let mut trace = Trace::identify();
    let old = trace.b;
    trace.feed(20, button(old, true));
    trace.feed(21, SetupInput::Disconnected(old));
    let replacement = connection(1, 'B', 3);
    trace.feed(22, SetupInput::Connected(replacement));
    trace.feed(23, pose(replacement, PoseStatus::Ok, FRONT));
    assert!(trace.feed(140, button(replacement, false)).is_empty());
    assert!(trace.feed(141, button(old, false)).is_empty());
    assert_eq!(trace.setup.view().stage, Stage::Identify);
    assert!(trace.history.is_empty());
}

#[test]
fn a_lost_tracker_can_select_the_setup_host_with_a_short_press() {
    let mut trace = Trace::identify();
    trace.feed(11, pose(trace.b, PoseStatus::Lost, FRONT));
    trace.feed(20, button(trace.b, true));
    let start = trace.feed(140, button(trace.b, false));
    assert_eq!(start.len(), 3);
    assert!(start.iter().all(|send| send.connection == trace.b));
    assert_eq!(trace.setup.view().stage, Stage::Starting);
}

#[test]
fn center_uses_only_the_creation_hosts_short_press_and_current_level_pose() {
    let mut trace = Trace::new(ProgressMode::Pose);
    trace.center();
    trace.feed(30, button(trace.a, true));
    assert!(trace.feed(150, button(trace.a, false)).is_empty());
    assert_eq!(trace.setup.view().stage, Stage::Center);

    // Identity points the default -Y camera downward, so the host is not level.
    trace.feed(151, pose(trace.b, PoseStatus::Ok, Quat::IDENTITY));
    trace.feed(160, button(trace.b, true));
    assert!(trace.feed(280, button(trace.b, false)).is_empty());
    assert_eq!(trace.setup.view().stage, Stage::Center);

    trace.feed(281, pose(trace.b, PoseStatus::Ok, FRONT));
    trace.feed(290, button(trace.b, true));
    let center = trace.feed(410, button(trace.b, false));
    assert_eq!(center.len(), 1);
    assert_eq!(center[0].kind, SetupSendKind::SetCenter);
    assert_eq!(center[0].connection, trace.b);
    assert_eq!(trace.setup.view().stage, Stage::LowIntro);
}

#[test]
fn a_press_started_during_starting_cannot_center_after_entering_center() {
    let mut trace = Trace::new(ProgressMode::Pose);
    trace.feed(10, SetupInput::Start);
    let start = trace.feed(20, SetupInput::Button(trace.b));
    for send in start {
        trace.feed(
            21,
            SetupInput::SendResult {
                seq: send.seq,
                outcome: SendOutcome::Sent,
            },
        );
    }
    trace.feed(22, pose(trace.b, PoseStatus::Lost, FRONT));
    trace.feed(23, button(trace.b, true));
    trace.feed(24, pose(trace.b, PoseStatus::Ok, FRONT));
    trace.feed(25, pose(trace.b, PoseStatus::Ok, FRONT));
    assert_eq!(trace.setup.view().stage, Stage::Center);
    assert!(trace.feed(143, button(trace.b, false)).is_empty());
    assert_eq!(trace.setup.view().stage, Stage::Center);
}

#[test]
fn raw_presses_do_not_start_setup_or_advance_button_progress_scans() {
    let mut trace = Trace::new(ProgressMode::Button);
    trace.feed(3, button(trace.b, true));
    assert!(trace.feed(123, button(trace.b, false)).is_empty());
    assert_eq!(trace.setup.view().stage, Stage::Idle);
    trace.feed(124, SetupInput::Gate(SetupGate::default()));
    trace.feed(125, SetupInput::Start);
    trace.feed(126, button(trace.b, true));
    assert!(trace.feed(246, button(trace.b, false)).is_empty());
    assert_eq!(trace.setup.view().stage, Stage::Idle);

    let mut trace = Trace::new(ProgressMode::Button);
    trace.center();
    // The explicit fallback remains available for center and finish-area.
    let center = trace.feed(30, SetupInput::Button(trace.b));
    assert_eq!(center[0].kind, SetupSendKind::SetCenter);
    trace.feed(40, button(trace.b, true));
    assert!(trace.feed(160, button(trace.b, false)).is_empty());
    assert_eq!(trace.setup.view().stage, Stage::LowIntro);
    trace.feed(1_030, SetupInput::Tick);
    assert_eq!(trace.setup.view().stage, Stage::LowScan);
    trace.feed(1_160, button(trace.b, true));
    assert!(trace.feed(1_280, button(trace.b, false)).is_empty());
    assert_eq!(trace.setup.view().marks, [0; 4]);
    trace.feed(1_281, SetupInput::Button(trace.b));
    assert_eq!(trace.setup.view().marks, [2; 4]);
}

#[test]
fn delayed_button_reports_use_their_original_timestamps_for_the_short_press() {
    for (released_at, accepted) in [(140, true), (1_020, false)] {
        let mut trace = Trace::identify();
        trace.feed(10_000, SetupInput::Tick);
        assert!(sends(&trace.setup.apply(20, button(trace.b, true))).is_empty());
        let start = sends(&trace.setup.apply(released_at, button(trace.b, false)));
        assert_eq!(start.len(), if accepted { 3 } else { 0 });
        assert_eq!(
            trace.setup.view().stage,
            if accepted {
                Stage::Starting
            } else {
                Stage::Identify
            }
        );
    }
}

#[test]
fn the_configured_short_press_limit_is_exclusive() {
    for (released_at, accepted) in [(519, true), (520, false)] {
        let connection = connection(0, 'A', 1);
        let mut setup = Setup::new(SetupConfig {
            button_short_ms: 500,
            ..SetupConfig::default()
        });
        setup.apply(0, SetupInput::Gate(TRIAL));
        setup.apply(1, SetupInput::Connected(connection));
        setup.apply(2, pose(connection, PoseStatus::Lost, FRONT));
        setup.apply(10, SetupInput::Start);
        setup.apply(20, button(connection, true));
        let start = sends(&setup.apply(released_at, button(connection, false)));
        assert_eq!(start.len(), if accepted { 3 } else { 0 });
    }
}

#[test]
fn an_out_of_order_release_cannot_shorten_an_observed_long_hold() {
    let mut trace = Trace::identify();
    trace.feed(20, button(trace.b, true));
    trace.feed(2_020, button(trace.b, true));
    assert!(sends(&trace.setup.apply(140, button(trace.b, false))).is_empty());
    assert!(trace.feed(2_140, button(trace.b, false)).is_empty());
    assert_eq!(trace.setup.view().stage, Stage::Identify);
    assert!(trace.history.is_empty());
}
