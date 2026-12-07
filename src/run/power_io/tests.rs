//! Adapter-to-engine acceptance replays for the power-off result/disconnect order.

use std::collections::{BTreeSet, VecDeque};

use openut_command::CommandId;
use openut_core::event::{Event, PoseStatus};
use openut_core::rules::RuleId;
use openut_core::tracker::{Serial, TrackerKey};
use openut_dongle::record::TrackerLabel;
use openut_runtime::power::{PowerOffMark, PowerState};
use openut_runtime::{ConnId, DropReason, Output, Target};

use super::*;
use crate::run::display::TrackingDisplay;
use crate::run::k4::PowerSender;

const CONNECTION: ConnId = ConnId(10);
const KEY: TrackerKey = TrackerKey(2);
const SERIAL: &str = "SYNTHETIC_POWER_0002";

#[test]
fn same_connection_requires_nazz_before_power_and_rejects_departure() {
    let pair = openut_dongle::record::RawReport {
        mono_us: 1_000,
        wall_ms: 0,
        bytes: vec![0x18, 12, 0, 0, 0, 0, 0, 0xa2, 0, 0, 0, 1],
    };
    let text = |at_ms: u64, payload: &[u8]| {
        let mut bytes = vec![0x28, 0, 0, 0, 0xa2, 0, 0, 0, 1, 1, 1, payload.len() as u8];
        bytes.extend_from_slice(payload);
        openut_dongle::record::RawReport {
            mono_us: at_ms * 1000,
            wall_ms: 0,
            bytes,
        }
    };
    for completion in ["end-marker", "quiet", "depart"] {
        let mut tracking = TrackerEvents::trial();
        tracking.start(0);
        tracking.report(&pair);
        let mut power = PowerRuntime::new(PowerConfig::default());
        power.set_allowed(0, Ok(()));
        power.update_connections(1, &tracking);
        let connection = power.connections[2].unwrap();
        let action = PowerAction::Off {
            slot: slot(),
            conn: connection.conn,
        };
        assert!(power.view().identifying[2]);
        assert!(!power.view().all_off_enabled);
        power.action_checked(
            2,
            action,
            openut_runtime::operations::Operations {
                setup: true,
                ..Default::default()
            },
            admission_gate(),
        );
        assert!(power.take_sends().is_empty());
        let effects = power.take_effects();
        assert_eq!(effects.len(), 1);
        assert!(
            matches!(effects[0], PowerOutput::Log(log) if log.kind == openut_runtime::power::PowerLogKind::IgnoredIdentifying)
        );
        match completion {
            "end-marker" => {
                tracking.report(&text(10, b"NAZZ"));
            }
            "quiet" => {
                tracking.report(&text(10, b"NADSsynthetic-power"));
                tracking.report(&text(20, b"NAV11.2.3"));
                tracking.advance_to(2021);
            }
            _ => {
                tracking.report(&text(10, b"APF"));
            }
        }
        power.update_connections(2022, &tracking);
        assert_eq!(power.connections[2], Some(connection));
        let ready = completion == "end-marker";
        assert_eq!(power.view().identifying[2], !ready);
        assert_eq!(power.view().all_off_enabled, ready);
        power.action(2023, action);
        let sends = power.take_sends();
        assert_eq!(sends.len(), usize::from(ready), "{completion}");
        if ready {
            assert_eq!(sends[0].conn, connection.conn);
            assert_eq!(sends[0].id(), CommandId::Tc41);
        }
        assert!(
            !power
                .take_effects()
                .iter()
                .any(|output| matches!(output, PowerOutput::Blocked(_)))
        );
        if completion == "quiet" {
            tracking.report(&text(2_030, b"NAZZ"));
            power.update_connections(2_030, &tracking);
            assert!(!power.view().identifying[2]);
            assert!(power.view().all_off_enabled);
            power.action(2_031, action);
            let sends = power.take_sends();
            assert_eq!(sends.len(), 1);
            assert_eq!(sends[0].conn, connection.conn);
            assert_eq!(sends[0].id(), CommandId::Tc41);
        }
    }
}

fn slot() -> Slot {
    Slot::new(2).expect("synthetic slot")
}

fn target() -> Target {
    Target {
        slot: slot(),
        label: TrackerLabel('C'),
    }
}

/// The transport retains each actual adapter request until the replay supplies its receipt.
#[derive(Default)]
struct FakeSender {
    pending: VecDeque<PowerSend>,
    sent: Vec<PowerSend>,
}

impl FakeSender {
    fn enqueue(&mut self, power: &mut impl PowerSender) {
        for send in power.take_sends() {
            assert_eq!(send.id(), CommandId::Tc41);
            assert_eq!(send.target, target());
            assert_eq!(send.conn, CONNECTION);
            self.pending.push_back(send);
            self.sent.push(send);
        }
    }

    fn receipt(&mut self, power: &mut impl PowerSender, at_ms: u64, outcome: SendOutcome) {
        let send = self.pending.pop_front().expect("an enqueued power request");
        power.outcome(at_ms, send, outcome);
    }
}

struct Replay {
    runtime: PowerRuntime,
    display: TrackingDisplay,
    sender: FakeSender,
    marks: Vec<PowerOffMark>,
    advice: Vec<String>,
}

impl Replay {
    fn connected() -> Self {
        let mut replay = Self {
            runtime: PowerRuntime::new(PowerConfig::default()),
            display: TrackingDisplay::new(),
            sender: FakeSender::default(),
            marks: Vec::new(),
            advice: Vec::new(),
        };
        replay.runtime.set_allowed(0, Ok(()));
        replay.runtime.apply(
            0,
            PowerInput::Connected {
                target: target(),
                conn: CONNECTION,
                host: false,
                usb: false,
                identified: true,
            },
        );
        replay.events(
            0,
            [
                Event::ServerStarted,
                Event::DongleAdded,
                Event::TrackerAdded {
                    tracker: KEY,
                    usb: false,
                },
                Event::SerialKnown {
                    tracker: KEY,
                    serial: Serial(SERIAL.to_owned()),
                    hub_number: None,
                    firmware: None,
                },
                Event::Pose {
                    tracker: KEY,
                    status: PoseStatus::Ok,
                },
            ],
        );
        replay.effects(0);
        replay
    }

    fn events(&mut self, at_ms: u64, events: impl IntoIterator<Item = Event>) {
        self.advice.extend(
            self.display
                .apply(at_ms, events.into_iter().map(Output::Event)),
        );
    }

    fn effects(&mut self, at_ms: u64) {
        self.sender.enqueue(&mut self.runtime);
        for effect in self.runtime.take_effects() {
            match effect {
                PowerOutput::UserPowerOff(mark) => {
                    assert_eq!(mark.conn, CONNECTION);
                    assert_eq!(mark.event(), Event::UserPowerOff { tracker: KEY });
                    self.display.apply_power_mark(mark);
                    self.marks.push(mark);
                }
                PowerOutput::Blocked(reason) => panic!("unexpected gate failure: {reason:?}"),
                PowerOutput::Log(_) | PowerOutput::ExitLog(_) => {}
                PowerOutput::Send(_) => panic!("the adapter must split sends from effects"),
            }
        }
        self.advice.extend(self.display.apply(at_ms, []));
    }

    fn press(&mut self, at_ms: u64) {
        self.runtime.action(
            at_ms,
            PowerAction::Off {
                slot: slot(),
                conn: CONNECTION,
            },
        );
        self.effects(at_ms);
    }

    fn outcome(&mut self, at_ms: u64, outcome: SendOutcome) {
        self.sender.receipt(&mut self.runtime, at_ms, outcome);
        self.effects(at_ms);
    }

    fn disconnect(&mut self, at_ms: u64, notice: bool) {
        self.runtime.apply(
            at_ms,
            PowerInput::Disconnected {
                slot: slot(),
                conn: CONNECTION,
            },
        );
        // Store the TrackerRemoved event before applying a mark for its exact content time.
        let mut events = Vec::new();
        if notice {
            events.push(Event::PowerOffNotice { tracker: KEY });
        }
        events.push(Event::TrackerRemoved {
            tracker: KEY,
            usb: false,
        });
        self.events(at_ms, events);
        self.effects(at_ms);
    }

    fn tick(&mut self, at_ms: u64) {
        self.runtime.apply(at_ms, PowerInput::Tick);
        self.effects(at_ms);
    }

    fn counts(&self) -> (u64, u64, u64) {
        let summaries = self.display.summaries();
        (
            summaries.iter().map(|summary| summary.detections.r4).sum(),
            summaries
                .iter()
                .map(|summary| summary.faults.unexpected_disconnects)
                .sum(),
            summaries
                .iter()
                .flat_map(|summary| &summary.trackers)
                .map(|tracker| tracker.power_offs)
                .sum(),
        )
    }
}

#[derive(Clone, Copy)]
enum Step {
    Result(SendOutcome),
    Cut { notice: bool },
    Tick,
    Retry,
}

struct Case {
    row: u8,
    steps: Vec<(u64, Step)>,
    mark: Option<(u64, u64)>,
    r4: u64,
    power_offs: u64,
    sends: usize,
}

#[test]
fn latched_reasons_reject_individual_and_all_power_actions_after_fresh_observations() {
    for reason in [PowerBlock::HubAppeared, PowerBlock::CaptureOverflow] {
        let mut replay = Replay::connected();
        replay.runtime.set_allowed(1, Err(reason));
        replay.runtime.take_effects();
        for (at_ms, action) in [
            (
                2,
                PowerAction::Off {
                    slot: slot(),
                    conn: CONNECTION,
                },
            ),
            (10_000, PowerAction::AllOff),
        ] {
            replay.runtime.apply(
                at_ms,
                PowerInput::Connected {
                    target: target(),
                    conn: CONNECTION,
                    host: false,
                    usb: false,
                    identified: true,
                },
            );
            replay.runtime.action(at_ms, action);
            assert!(replay.runtime.take_sends().is_empty());
            let effects = replay.runtime.take_effects();
            assert_eq!(effects, [PowerOutput::Blocked(reason)]);
            assert_eq!(replay.runtime.view().blocked, Some(reason));
            assert!(replay.marks.is_empty());
        }
    }
}

#[test]
fn thirteen_design_rows_flow_from_transport_receipts_through_the_adapter_into_engine_counts() {
    use SendOutcome::{Failed, Sent};
    use Step::{Cut, Result as Receipt, Retry, Tick};
    let dropped = SendOutcome::Dropped(DropReason::Disconnected);
    let cases = vec![
        Case {
            row: 1,
            steps: vec![(120_010, Receipt(Sent)), (120_045, Cut { notice: true })],
            mark: Some((120_045, 120_045)),
            r4: 0,
            power_offs: 1,
            sends: 1,
        },
        Case {
            row: 2,
            steps: vec![(120_045, Cut { notice: false }), (120_060, Receipt(Sent))],
            mark: Some((120_045, 120_060)),
            r4: 0,
            power_offs: 1,
            sends: 1,
        },
        Case {
            row: 3,
            steps: vec![(120_045, Cut { notice: true }), (120_060, Receipt(Sent))],
            mark: Some((120_045, 120_060)),
            r4: 0,
            power_offs: 1,
            sends: 1,
        },
        Case {
            row: 4,
            steps: vec![(120_010, Receipt(Failed)), (120_045, Cut { notice: false })],
            mark: Some((120_045, 120_045)),
            r4: 0,
            power_offs: 1,
            sends: 1,
        },
        Case {
            row: 5,
            steps: vec![
                (120_045, Cut { notice: false }),
                (120_060, Receipt(dropped)),
            ],
            mark: None,
            r4: 1,
            power_offs: 0,
            sends: 1,
        },
        Case {
            row: 6,
            steps: vec![(120_045, Cut { notice: false }), (123_046, Tick)],
            mark: None,
            r4: 1,
            power_offs: 0,
            sends: 1,
        },
        Case {
            row: 7,
            steps: vec![
                (120_010, Receipt(Sent)),
                (123_011, Tick),
                (130_000, Cut { notice: false }),
            ],
            mark: None,
            r4: 1,
            power_offs: 0,
            sends: 1,
        },
        Case {
            row: 8,
            steps: vec![
                (120_010, Receipt(Failed)),
                (123_011, Tick),
                (130_000, Cut { notice: false }),
            ],
            mark: None,
            r4: 1,
            power_offs: 0,
            sends: 1,
        },
        Case {
            row: 9,
            steps: vec![
                (120_010, Receipt(Sent)),
                (123_011, Tick),
                (130_000, Cut { notice: true }),
            ],
            mark: None,
            r4: 0,
            power_offs: 1,
            sends: 1,
        },
        Case {
            row: 9,
            steps: vec![
                (120_010, Receipt(Failed)),
                (123_011, Tick),
                (130_000, Cut { notice: true }),
            ],
            mark: None,
            r4: 0,
            power_offs: 1,
            sends: 1,
        },
        Case {
            row: 10,
            steps: vec![
                (120_010, Receipt(Sent)),
                (123_011, Tick),
                (130_000, Retry),
                (130_020, Cut { notice: false }),
                (130_030, Receipt(dropped)),
            ],
            mark: None,
            r4: 1,
            power_offs: 0,
            sends: 2,
        },
        Case {
            row: 11,
            steps: vec![
                (120_010, Receipt(Sent)),
                (123_011, Tick),
                (130_000, Retry),
                (130_010, Receipt(Sent)),
                (130_045, Cut { notice: false }),
            ],
            mark: Some((130_045, 130_045)),
            r4: 0,
            power_offs: 1,
            sends: 2,
        },
        Case {
            row: 12,
            steps: vec![(120_010, Receipt(Sent)), (123_010, Cut { notice: false })],
            mark: Some((123_010, 123_010)),
            r4: 0,
            power_offs: 1,
            sends: 1,
        },
        Case {
            row: 13,
            steps: vec![(120_010, Receipt(Sent)), (123_011, Cut { notice: false })],
            mark: None,
            r4: 1,
            power_offs: 0,
            sends: 1,
        },
    ];
    assert_eq!(
        cases.iter().map(|case| case.row).collect::<BTreeSet<_>>(),
        (1..=13).collect()
    );
    for case in cases {
        let mut replay = Replay::connected();
        replay.press(120_000);
        assert_eq!(replay.runtime.view().slots[2], PowerState::Busy);
        let mut cut_at = 0;
        for (at, step) in case.steps {
            match step {
                Receipt(result) => replay.outcome(at, result),
                Cut { notice } => {
                    replay.disconnect(at, notice);
                    cut_at = at;
                }
                Tick => replay.tick(at),
                Retry => replay.press(at),
            }
        }
        replay.tick(cut_at + 5_001);
        let marks = replay
            .marks
            .iter()
            .map(|mark| (mark.at_ms, mark.ordered_at_ms))
            .collect::<Vec<_>>();
        assert_eq!(
            marks,
            case.mark.into_iter().collect::<Vec<_>>(),
            "design row {}",
            case.row
        );
        assert_eq!(
            replay.counts(),
            (case.r4, case.r4, case.power_offs),
            "design row {}",
            case.row
        );
        assert_eq!(
            replay.display.stats().power_offs,
            case.power_offs,
            "design row {}",
            case.row
        );
        assert_eq!(
            replay.sender.sent.len(),
            case.sends,
            "no automatic retry in design row {}",
            case.row
        );
        assert_eq!(
            replay.runtime.view().slots[2],
            PowerState::Idle,
            "design row {}",
            case.row
        );
        assert_eq!(
            replay
                .display
                .model()
                .faults
                .iter()
                .filter(|fault| fault.rule == RuleId::R4)
                .count() as u64,
            case.r4,
            "design row {}",
            case.row
        );
        assert_eq!(
            replay
                .advice
                .iter()
                .filter(|line| line.contains("接続が切れました"))
                .count() as u64,
            case.r4,
            "design row {}",
            case.row
        );
        assert!(
            replay
                .display
                .model()
                .devices
                .iter()
                .all(|row| row.connection == openut_core::state::Connection::Disconnected)
        );
    }
}

#[test]
fn a_power_failure_stays_out_of_notifications_and_the_overall_model_without_retrying() {
    let mut replay = Replay::connected();
    replay.tick(119_999);
    let before = replay.display.model();
    let pushes = replay.display.stats().pushes;
    replay.press(120_000);
    replay.outcome(120_010, SendOutcome::Failed);
    replay.tick(123_011);
    assert_eq!(replay.runtime.view().slots[2], PowerState::Failed);
    assert!(replay.runtime.view().failures[2]);
    let after = replay.display.model();
    assert_eq!(after.overall, before.overall);
    assert_eq!(after.faults, before.faults);
    assert_eq!(replay.display.stats().pushes, pushes);
    assert_eq!(replay.sender.sent.len(), 1);
    replay.tick(180_000);
    assert_eq!(replay.sender.sent.len(), 1);
    assert!(replay.marks.is_empty());
}

#[test]
fn stopping_the_app_does_not_create_a_power_request() {
    let mut replay = Replay::connected();
    replay.runtime.stop(120_000, None);
    replay.effects(120_000);
    assert!(replay.sender.sent.is_empty());
    assert!(replay.marks.is_empty());
    assert_eq!(replay.counts(), (0, 0, 0));
}

#[test]
fn a_terminal_dongle_loss_reports_the_pending_operation_once_before_stopping() {
    let mut replay = Replay::connected();
    replay.press(120_000);
    assert_eq!(replay.sender.sent.len(), 1);
    replay
        .runtime
        .stop(120_005, Some(PowerBlock::DongleMissing));
    let effects = replay.runtime.take_effects();
    assert_eq!(
        effects
            .iter()
            .filter_map(|effect| match effect {
                PowerOutput::Blocked(reason) => Some(*reason),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [PowerBlock::DongleMissing]
    );
    assert!(
        effects
            .iter()
            .all(|effect| !matches!(effect, PowerOutput::Send(_) | PowerOutput::UserPowerOff(_)))
    );
    // The already dispatched request can still return after the read handle closes.
    // It cannot produce another dialog, another request, or a successful power mark.
    replay.outcome(120_010, SendOutcome::Dropped(DropReason::Disconnected));
    replay
        .runtime
        .stop(120_011, Some(PowerBlock::DongleMissing));
    replay.effects(120_011);
    assert_eq!(replay.runtime.view().slots[2], PowerState::Idle);
    assert_eq!(replay.sender.sent.len(), 1);
    assert!(replay.marks.is_empty());
    assert_eq!(replay.counts(), (0, 0, 0));
}

#[test]
fn buffered_cut_uses_the_same_monotonic_time_for_the_power_mark_and_engine_connection() {
    for (clock_at, raw_cut_at, effective_cut_at, marked) in [
        (120_060, 120_045, 120_060, true),
        (120_060, 120_075, 120_075, true),
        // An old capture timestamp cannot revive the command's expired wait.
        (123_011, 120_045, 123_011, false),
    ] {
        let mut replay = Replay::connected();
        replay.press(120_000);
        replay.outcome(120_010, SendOutcome::Sent);
        // A UI/worker tick can overtake the capture timestamp of the next buffered report.
        replay.tick(clock_at);
        let cut_at = replay.runtime.effective_at(raw_cut_at);
        assert_eq!(cut_at, effective_cut_at);
        replay.disconnect(cut_at, false);
        replay.tick(cut_at + 5_001);
        let expected_mark = marked.then_some(PowerOffMark {
            slot: slot(),
            conn: CONNECTION,
            at_ms: cut_at,
            ordered_at_ms: cut_at,
        });
        assert_eq!(replay.marks, expected_mark.into_iter().collect::<Vec<_>>());
        let unexpected = u64::from(!marked);
        assert_eq!(replay.counts(), (unexpected, unexpected, u64::from(marked)));
        assert_eq!(replay.display.stats().power_offs, u64::from(marked));
        assert_eq!(
            replay
                .display
                .model()
                .faults
                .iter()
                .filter(|fault| fault.rule == RuleId::R4)
                .count() as u64,
            unexpected
        );
    }
}

fn admission_gate() -> openut_runtime::operations::Gate {
    use openut_runtime::operations::{Gate, Scope};
    Gate {
        scope: Scope {
            power: true,
            ..Scope::default()
        },
        dongle_present: true,
        ..Gate::default()
    }
}

#[test]
fn conflicting_press_does_not_revoke_the_accepted_power_request() {
    use openut_runtime::operations::{Conflict, Operations};
    let mut replay = Replay::connected();
    replay.runtime.connections[slot().index()] = Some(SetupConnection {
        target: target(),
        conn: CONNECTION,
    });
    let action = PowerAction::Off {
        slot: slot(),
        conn: CONNECTION,
    };
    replay
        .runtime
        .action_checked(1, action, Operations::default(), admission_gate());
    replay.effects(1);
    assert_eq!(replay.sender.sent.len(), 1);
    let view = replay.runtime.view();
    let operations = Operations {
        power: replay.runtime.busy_slots(),
        ..Operations::default()
    };
    replay
        .runtime
        .action_checked(2, action, operations, admission_gate());
    assert_eq!(replay.runtime.view(), view);
    assert!(replay.runtime.take_sends().is_empty());
    assert!(replay.runtime.take_effects().is_empty());

    replay.runtime.action_checked(
        3,
        action,
        Operations {
            setup: true,
            ..Operations::default()
        },
        admission_gate(),
    );
    assert_eq!(
        replay.runtime.take_effects(),
        [PowerOutput::Blocked(PowerBlock::Conflict(Conflict::Setup))]
    );
    assert_eq!(replay.runtime.view(), view);
    // The first send remains current and accepts its real receipt after rejection.
    assert!(replay.runtime.is_current(replay.sender.sent[0]));
    replay.outcome(4, SendOutcome::Sent);
    replay.disconnect(5, true);
    assert_eq!(replay.marks.len(), 1);
}

#[test]
fn all_off_excludes_unpair_slots_and_keeps_the_remaining_host_last_gap() {
    use openut_runtime::operations::Operations;
    let mut power = PowerRuntime::new(PowerConfig::default());
    power.set_allowed(0, Ok(()));
    for index in 0..3 {
        power.apply(
            0,
            PowerInput::Connected {
                target: Target {
                    slot: Slot::new(index).unwrap(),
                    label: TrackerLabel(char::from(b'A' + index)),
                },
                conn: ConnId(u64::from(index) + 1),
                host: index == 0,
                usb: false,
                identified: true,
            },
        );
    }
    let mut operations = Operations::default();
    operations.unpair[1] = true;
    power.action_checked(1, PowerAction::AllOff, operations, admission_gate());
    let first = power.take_sends();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].target.slot.number(), 2);
    assert!(!power.busy_slots()[1]);
    power.apply(100, PowerInput::Tick);
    assert!(power.take_sends().is_empty());
    power.apply(101, PowerInput::Tick);
    let host = power.take_sends();
    assert_eq!(host.len(), 1);
    assert_eq!(host[0].target.slot.number(), 0);
    assert!(
        power
            .take_effects()
            .iter()
            .all(|effect| !matches!(effect, PowerOutput::Blocked(_)))
    );
}

#[test]
fn saved_notice_trace_keeps_busy_until_actual_cut_and_counts_only_one_user_power_off() {
    let mut replay = Replay::connected();
    replay.runtime.connections[slot().index()] = Some(SetupConnection {
        target: target(),
        conn: CONNECTION,
    });
    let fixture = include_str!("../../../tests/replay/synthetic-exit/power-notice.trace");
    let mut prior_at = 0;
    for line in fixture
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
    {
        let (time, input) = line.split_once(' ').unwrap();
        let at_ms: u64 = time.parse().unwrap();
        assert!(at_ms >= prior_at);
        prior_at = at_ms;
        match input {
            "press" => replay.press(at_ms),
            "sent" => replay.outcome(at_ms, SendOutcome::Sent),
            "notice" => {
                let events = [Output::Event(Event::PowerOffNotice { tracker: KEY })];
                replay.runtime.observe_events(at_ms, &events);
                replay.display.apply(at_ms, events);
                replay.effects(at_ms);
                assert_eq!(
                    replay.runtime.view().slots[slot().index()],
                    PowerState::Busy
                );
                assert!(replay.marks.is_empty());
            }
            "cut" => replay.disconnect(at_ms, false),
            "tick" => {
                replay.tick(at_ms);
                if at_ms < 124_160 {
                    assert_eq!(
                        replay.runtime.view().slots[slot().index()],
                        PowerState::Busy
                    );
                    assert!(!replay.runtime.view().failures[slot().index()]);
                }
            }
            _ => panic!("unknown synthetic operation"),
        }
    }
    assert_eq!(replay.sender.sent.len(), 1);
    assert_eq!(replay.marks.len(), 1);
    assert_eq!(
        (replay.marks[0].at_ms, replay.marks[0].ordered_at_ms),
        (124_160, 124_160)
    );
    assert_eq!(replay.counts(), (0, 0, 1));
}

#[test]
fn only_live_bound_adapter_notice_can_confirm_a_power_request() {
    let mut tracking = TrackerEvents::trial();
    tracking.start(0);
    let pose = openut_dongle::record::RawReport {
        mono_us: 1_000,
        wall_ms: 0,
        bytes: {
            let mut bytes = vec![0x28, 0, 0, 0, 0xa2, 0, 0, 0, 1, 0x10, 1, 37];
            let mut payload = [0; 37];
            payload[36] = 2;
            bytes.extend_from_slice(&payload);
            bytes
        },
    };
    tracking.report(&pose);
    let mut power = PowerRuntime::new(PowerConfig::default());
    power.set_allowed(0, Ok(()));
    power.update_connections(1, &tracking);
    let connection = power.connections[2].unwrap();
    power.action(
        120_000,
        PowerAction::Off {
            slot: slot(),
            conn: connection.conn,
        },
    );
    let send = power.take_sends()[0];
    power.outcome(120_010, send, SendOutcome::Sent);
    let text = |identity: u8, at_ms: u64| openut_dongle::record::RawReport {
        mono_us: at_ms * 1_000,
        wall_ms: 0,
        bytes: vec![
            0x28, 0, 0, 0, 0xa2, 0, 0, 0, identity, 1, 1, 3, b'A', b'P', b'F',
        ],
    };
    // A different synthetic identity has no authority over the bound tracker.
    let events = tracking.report(&text(2, 120_030));
    power.observe_events(120_030, &events);
    assert!(!power.take_effects().iter().any(|output| matches!(output, PowerOutput::Log(log) if log.kind == openut_runtime::power::PowerLogKind::Confirmed)));
    let events = tracking.report(&text(1, 120_050));
    power.observe_events(120_050, &events);
    power.update_connections(120_050, &tracking);
    assert!(power.take_effects().iter().any(|output| matches!(output, PowerOutput::Log(log) if log.kind == openut_runtime::power::PowerLogKind::Confirmed)));
    assert_eq!(power.view().slots[2], PowerState::Busy);
}
