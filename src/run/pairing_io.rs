//! Exchanges explicit UI actions and in-memory pairing snapshots with the run thread.

use openut_runtime::pairing::{PairingAction, PairingState};

const CLOSE_LIMIT_MS: u64 = 4_000;

#[derive(Default)]
struct Exit {
    deadline: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExitStep {
    Continue,
    Close,
    Stop,
    TimedOut,
}

impl Exit {
    fn request(&mut self, user_quit: bool, at_ms: u64, state: PairingState) -> ExitStep {
        if !user_quit {
            return ExitStep::Stop;
        }
        if self.deadline.is_some() {
            return self.advance(at_ms, state);
        }
        match state {
            PairingState::Opening | PairingState::Open | PairingState::Closing => {
                self.deadline = Some(at_ms.saturating_add(CLOSE_LIMIT_MS));
                if state == PairingState::Closing {
                    ExitStep::Continue
                } else {
                    ExitStep::Close
                }
            }
            PairingState::Closed | PairingState::Full | PairingState::Stopped => ExitStep::Stop,
        }
    }

    fn advance(&self, at_ms: u64, state: PairingState) -> ExitStep {
        let Some(deadline) = self.deadline else {
            return ExitStep::Continue;
        };
        match state {
            PairingState::Closed | PairingState::Stopped => ExitStep::Stop,
            _ if at_ms >= deadline => ExitStep::TimedOut,
            _ => ExitStep::Continue,
        }
    }
}

#[cfg(any(windows, test))]
pub(in crate::run) fn open_available(
    operations: openut_runtime::operations::Operations,
    gate: openut_runtime::operations::Gate,
    exiting: bool,
) -> bool {
    !exiting
        && operations.decide(openut_runtime::operations::Operation::Pair, gate)
            == openut_runtime::operations::Decision::Allow
}

#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod windows {
    use std::collections::VecDeque;
    use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use openut_core::display::DisplayModel;
    use openut_dongle::run::{ReadOutcome, ReportSource};
    use openut_runtime::pairing::{PairingNotice, PairingView};

    use crate::run::send_safety::{SafetyReason, SendSafety};

    use super::{Exit, ExitStep, PairingAction, PairingState};
    use crate::run::ActionRejected;
    use crate::run::display::pairing_row_visible;
    use crate::run::frequency::FrequencySettings;

    #[derive(Clone)]
    pub struct PairingSnapshot {
        pub display: DisplayModel,
        pub pairing: PairingView,
        pub open_available: bool,
    }

    enum Request {
        Action(PairingAction),
        Quit { user_quit: bool },
    }

    #[derive(Default)]
    struct PairingLatest {
        snapshot: Option<PairingSnapshot>,
        open_replies: VecDeque<Result<bool, openut_runtime::pairing::PairingBlock>>,
    }

    type Latest = Arc<Mutex<PairingLatest>>;

    pub(in crate::run) struct PairingUiControl {
        requests: Sender<Request>,
        latest: Latest,
    }

    pub(in crate::run) fn channel(
        frequency: FrequencySettings,
    ) -> (PairingUiControl, PairingRuntime) {
        let (requests, incoming) = mpsc::channel();
        let latest = Latest::default();
        let runtime = PairingRuntime {
            incoming,
            frequency,
            latest: Arc::clone(&latest),
            exit: Exit::default(),
            halted: false,
        };
        (PairingUiControl { requests, latest }, runtime)
    }

    impl PairingUiControl {
        pub(in crate::run) fn snapshot(&self) -> Option<PairingSnapshot> {
            self.latest.lock().ok()?.snapshot.clone()
        }

        pub(in crate::run) fn take_open_reply(
            &self,
        ) -> Option<Result<bool, openut_runtime::pairing::PairingBlock>> {
            self.latest.lock().ok()?.open_replies.pop_front()
        }

        pub(in crate::run) fn action(&self, action: PairingAction) -> Result<(), ActionRejected> {
            self.requests
                .send(Request::Action(action))
                .map_err(|_| ActionRejected)
        }

        pub(in crate::run) fn quit(&self, user_quit: bool) {
            let _ = self.requests.send(Request::Quit { user_quit });
        }
    }

    pub(in crate::run) struct PairingRuntime {
        incoming: Receiver<Request>,
        frequency: FrequencySettings,
        latest: Latest,
        exit: Exit,
        halted: bool,
    }

    pub(in crate::run) enum Tick {
        Actions(Vec<PairingAction>),
        Stop,
        CloseUnconfirmed,
    }

    impl PairingRuntime {
        pub(in crate::run) fn exiting(&self) -> bool {
            self.exit.deadline.is_some()
        }

        pub(in crate::run) fn frequency(&self) -> FrequencySettings {
            self.frequency.clone()
        }

        fn reply_to_open(&self, decision: openut_runtime::operations::Decision) {
            use openut_runtime::operations::Decision;
            let reply = match decision {
                Decision::Allow => Ok(true),
                Decision::Ignore => Ok(false),
                Decision::Block(reason) => Err(crate::run::send_safety::pairing_block(reason)),
            };
            if let Ok(mut latest) = self.latest.lock() {
                latest.open_replies.push_back(reply);
            }
        }

        /// Deliver this admission decision without changing continuation safety.
        pub(in crate::run) fn apply_action(
            &self,
            at_ms: u64,
            action: PairingAction,
            decision: openut_runtime::operations::Decision,
            tracking: &mut crate::run::display::input::TrackerEvents,
        ) -> Vec<openut_runtime::Output> {
            use openut_runtime::operations::Decision;
            if matches!(&action, PairingAction::Open) {
                self.reply_to_open(decision);
            }
            let allowed = match decision {
                Decision::Allow => Ok(()),
                Decision::Ignore => return Vec::new(),
                Decision::Block(reason) => Err(crate::run::send_safety::pairing_block(reason)),
            };
            tracking.pairing_action(at_ms, action, allowed)
        }

        pub(in crate::run) fn publish(
            &self,
            display: DisplayModel,
            pairing: PairingView,
            open_available: bool,
        ) {
            if let Ok(mut latest) = self.latest.lock() {
                latest.snapshot = Some(PairingSnapshot {
                    display,
                    pairing,
                    open_available,
                });
            }
        }

        pub(in crate::run) fn tick(
            &mut self,
            at_ms: u64,
            view: &PairingView,
            console_quit: bool,
        ) -> Tick {
            if self.halted {
                return Tick::Stop;
            }
            let next = if self.exit.deadline.is_some()
                && view.notice == Some(PairingNotice::CloseFailed)
            {
                Tick::CloseUnconfirmed
            } else {
                self.next(at_ms, view.state, console_quit)
            };
            self.halted = matches!(next, Tick::Stop | Tick::CloseUnconfirmed);
            next
        }

        fn next(&mut self, at_ms: u64, state: PairingState, console_quit: bool) -> Tick {
            let mut actions = Vec::new();
            loop {
                match self.incoming.try_recv() {
                    Ok(Request::Action(action)) if self.exit.deadline.is_none() => {
                        actions.push(action);
                    }
                    Ok(Request::Action(_)) => {}
                    Ok(Request::Quit { user_quit }) => {
                        return self.quit(user_quit, at_ms, state);
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return Tick::Stop,
                }
            }
            if console_quit {
                return self.quit(true, at_ms, state);
            }
            match self.exit.advance(at_ms, state) {
                ExitStep::Stop => Tick::Stop,
                ExitStep::TimedOut => Tick::CloseUnconfirmed,
                ExitStep::Continue | ExitStep::Close => Tick::Actions(actions),
            }
        }

        fn quit(&mut self, user_quit: bool, at_ms: u64, state: PairingState) -> Tick {
            match self.exit.request(user_quit, at_ms, state) {
                ExitStep::Close => Tick::Actions(vec![PairingAction::Close]),
                ExitStep::Continue => Tick::Actions(Vec::new()),
                ExitStep::Stop => Tick::Stop,
                ExitStep::TimedOut => Tick::CloseUnconfirmed,
            }
        }
    }

    pub(in crate::run) fn publish_display(
        runtime: &PairingRuntime,
        mut display: DisplayModel,
        pairing: PairingView,
        open_available: bool,
    ) {
        display
            .devices
            .retain(|row| pairing_row_visible(row, &pairing));
        runtime.publish(display, pairing, open_available);
    }

    pub(in crate::run) struct PairingSource<S, F> {
        inner: S,
        safety: Option<Arc<SendSafety>>,
        now_ms: F,
    }

    impl<S, F> PairingSource<S, F> {
        pub(in crate::run) fn new(inner: S, safety: Option<Arc<SendSafety>>, now_ms: F) -> Self {
            Self {
                inner,
                safety,
                now_ms,
            }
        }
    }

    impl<S: ReportSource, F: Fn() -> u64> ReportSource for PairingSource<S, F> {
        fn read_timeout(&mut self, timeout: Duration) -> ReadOutcome {
            let outcome = self.inner.read_timeout(timeout);
            if matches!(outcome, ReadOutcome::Removed | ReadOutcome::ReadError(_))
                && let Some(safety) = &self.safety
            {
                // Stop the gate even if the consumer has a backlog of input reports.
                safety.trip((self.now_ms)(), SafetyReason::DongleRemoved);
            }
            outcome
        }
    }
}

#[cfg(any(windows, test))]
pub use windows::PairingSnapshot;
#[cfg(windows)]
pub(in crate::run) use windows::{PairingRuntime, PairingSource};
#[cfg(any(windows, test))]
pub(in crate::run) use windows::{PairingUiControl, Tick, channel, publish_display};

#[cfg(test)]
mod tests {
    use openut_command::CommandId;
    use openut_dongle::decode::SlotStatus;
    use openut_runtime::pairing::{
        Pairing, PairingConfig, PairingInput, PairingOutput, PairingSend,
    };
    use openut_runtime::{ConnId, DropReason, SendOutcome, Slot};

    use super::*;

    fn send(outputs: Vec<PairingOutput>, id: CommandId) -> PairingSend {
        outputs
            .into_iter()
            .find_map(|output| match output {
                PairingOutput::Send(send) if send.id == id => Some(send),
                _ => None,
            })
            .expect("pairing send")
    }

    fn empty_slots() -> [SlotStatus; 5] {
        std::array::from_fn(|_| SlotStatus {
            status: 3,
            timeout_ms: 0,
            flags: 0,
        })
    }

    fn answer(flow: &mut Pairing, time: u64, query: PairingSend) -> Vec<PairingOutput> {
        flow.apply(
            time,
            PairingInput::SendOutcome {
                send: query,
                outcome: SendOutcome::Sent,
            },
            Ok(()),
        );
        flow.apply(
            time,
            PairingInput::QueryReply {
                seq: query.seq,
                slots: empty_slots(),
            },
            Ok(()),
        )
    }

    #[test]
    fn disconnected_rows_survive_accepted_unpair_until_success_and_remain_after_failure() {
        use openut_core::event::Event;
        use openut_core::tracker::{Serial, TrackerKey};
        use openut_runtime::Output;

        let frequency = crate::run::frequency::FrequencySettings::new(
            None,
            crate::hub_camera_rate::CameraRate::Hz60,
            crate::hub_camera_rate::Source::Default,
        );
        let (control, runtime) = channel(frequency);
        let serial = Serial("synthetic-disconnected-unpair-0001".to_owned());
        let mut tracking = crate::run::display::TrackingDisplay::new();
        tracking.apply(0, [Output::Event(Event::ServerStarted)]);
        tracking.apply(
            1,
            [
                Event::TrackerAdded {
                    tracker: TrackerKey(2),
                    usb: false,
                },
                Event::SerialKnown {
                    tracker: TrackerKey(2),
                    serial: serial.clone(),
                    hub_number: None,
                    firmware: None,
                },
            ]
            .into_iter()
            .map(Output::Event),
        );
        tracking.apply(
            31_001,
            [Output::Event(Event::TrackerRemoved {
                tracker: TrackerKey(2),
                usb: false,
            })],
        );
        tracking.apply(36_002, []);
        let display = tracking.model();
        assert_eq!(
            display.devices[0].state,
            Some(openut_core::display::UserState::Fault)
        );
        let assert_projection = |view: openut_runtime::pairing::PairingView, expected| {
            let rows = tracking.calibration_rows(&view);
            if expected > 0 {
                assert_eq!(rows[0].state, Some(openut_core::display::UserState::Fault));
            }
            publish_display(&runtime, display.clone(), view, true);
            let published = control.snapshot().unwrap().display;
            assert_eq!(published.devices.len(), expected);
            assert_eq!(
                rows.iter()
                    .map(|row| row.serial.clone())
                    .collect::<Vec<_>>(),
                published
                    .devices
                    .iter()
                    .map(|row| row.serial.clone())
                    .collect::<Vec<_>>()
            );
        };
        for success in [false, true] {
            let mut pairing = Pairing::new(PairingConfig::default());
            let slot = Slot::new(2).unwrap();
            let conn = ConnId(1);
            for (at, input) in [
                (0, PairingInput::Connected { slot, conn }),
                (
                    1,
                    PairingInput::Serial {
                        slot,
                        conn,
                        serial: serial.clone(),
                    },
                ),
                (2, PairingInput::Disconnected { slot, conn }),
            ] {
                assert!(pairing.apply(at, input, Ok(())).is_empty());
            }
            assert_projection(pairing.view(), 1);
            let action = pairing.view().row_unpair_action(&serial).unwrap();
            let unpair = send(
                pairing.apply(3, PairingInput::Action(action), Ok(())),
                CommandId::Dc03e,
            );
            let busy = pairing.view();
            assert_eq!(busy.row_unpair_action(&serial), None);
            assert!(busy.row_unpair_busy(&serial));
            assert!(
                busy.offline.is_empty(),
                "row retention also works while free space hides offline records"
            );
            assert_projection(busy, 1);
            pairing.apply(
                4,
                PairingInput::SendOutcome {
                    send: unpair,
                    outcome: if success {
                        SendOutcome::Sent
                    } else {
                        SendOutcome::Failed
                    },
                },
                Ok(()),
            );
            if success {
                assert_projection(pairing.view(), 1);
                pairing.apply(5, PairingInput::Unpaired(slot), Ok(()));
            }
            let finished = pairing.view();
            assert!(!finished.row_unpair_busy(&serial));
            assert_eq!(finished.row_unpair_action(&serial).is_some(), !success);
            assert_projection(finished, usize::from(!success));
        }
    }

    #[test]
    fn explicit_quit_waits_for_close_send_and_system_exit_does_not_generate_it() {
        let mut flow = Pairing::new(PairingConfig::default());
        let query = send(
            flow.apply(1, PairingInput::Action(PairingAction::Open), Ok(())),
            CommandId::Dc04,
        );
        let open = send(answer(&mut flow, 2, query), CommandId::Dc03a);
        flow.apply(
            3,
            PairingInput::SendOutcome {
                send: open,
                outcome: SendOutcome::Sent,
            },
            Ok(()),
        );
        assert_eq!(flow.view().state, PairingState::Open);
        let mut system = Exit::default();
        assert_eq!(system.request(false, 4, flow.view().state), ExitStep::Stop);

        let mut user = Exit::default();
        assert_eq!(user.request(true, 4, flow.view().state), ExitStep::Close);
        let query = send(
            flow.apply(4, PairingInput::Action(PairingAction::Close), Ok(())),
            CommandId::Dc04,
        );
        let close = send(answer(&mut flow, 5, query), CommandId::Dc03c);
        assert_eq!(user.advance(5, flow.view().state), ExitStep::Continue);
        flow.apply(
            6,
            PairingInput::Connected {
                slot: Slot::new(0).unwrap(),
                conn: ConnId(1),
            },
            Ok(()),
        );
        let retry = send(
            flow.apply(
                7,
                PairingInput::SendOutcome {
                    send: close,
                    outcome: SendOutcome::Dropped(DropReason::SlotChanged),
                },
                Ok(()),
            ),
            CommandId::Dc03c,
        );
        assert_eq!(retry.slots, [false, true, true, true, true]);
        assert_eq!(user.advance(7, flow.view().state), ExitStep::Continue);
        flow.apply(
            8,
            PairingInput::SendOutcome {
                send: retry,
                outcome: SendOutcome::Sent,
            },
            Ok(()),
        );
        assert_eq!(user.advance(8, flow.view().state), ExitStep::Stop);
    }

    #[test]
    fn quit_without_active_admission_needs_no_send_and_stalled_close_is_bounded() {
        let mut exit = Exit::default();
        assert_eq!(exit.request(true, 0, PairingState::Full), ExitStep::Stop);
        assert_eq!(
            exit.request(true, 10, PairingState::Closing),
            ExitStep::Continue
        );
        assert_eq!(
            exit.advance(4_009, PairingState::Closing),
            ExitStep::Continue
        );
        assert_eq!(
            exit.advance(4_010, PairingState::Closing),
            ExitStep::TimedOut
        );
        assert_eq!(
            exit.request(false, 11, PairingState::Closing),
            ExitStep::Stop
        );
    }
}

#[cfg(test)]
#[test]
fn open_replies_preserve_allow_ignore_and_typed_blocks_without_snapshot_races() {
    use crate::hub_camera_rate::{CameraRate, Source};
    use crate::run::display::input::TrackerEvents;
    use openut_runtime::operations::{BlockReason, Decision, StopReason};
    use openut_runtime::pairing::PairingBlock;
    let frequency =
        crate::run::frequency::FrequencySettings::new(None, CameraRate::Hz60, Source::Default);
    let (control, runtime) = channel(frequency);
    let mut tracking = TrackerEvents::trial();
    tracking.enable_pairing();
    tracking.start(0);
    tracking.set_pairing_allowed(0, Ok(()));
    assert!(
        !runtime
            .apply_action(1, PairingAction::Open, Decision::Allow, &mut tracking)
            .is_empty()
    );
    let accepted = tracking.pairing_view();
    assert!(
        runtime
            .apply_action(2, PairingAction::Open, Decision::Ignore, &mut tracking)
            .is_empty()
    );
    assert_eq!(tracking.pairing_view(), accepted);
    for (reason, blocked) in [
        (BlockReason::OutsideScope, PairingBlock::FeatureUnavailable),
        (
            BlockReason::Stopped(StopReason::CaptureOverflow),
            PairingBlock::CaptureOverflow,
        ),
        (
            BlockReason::Stopped(StopReason::DongleRemoved),
            PairingBlock::DongleStopped,
        ),
        (BlockReason::HubRunning, PairingBlock::HubRunning),
    ] {
        if matches!(reason, BlockReason::Stopped(_)) {
            tracking.set_pairing_allowed(3, Err(blocked));
            assert_eq!(tracking.pairing_view().state, PairingState::Stopped);
        }
        assert!(
            runtime
                .apply_action(
                    3,
                    PairingAction::Open,
                    Decision::Block(reason),
                    &mut tracking
                )
                .is_empty()
        );
        assert_eq!(tracking.pairing_view().blocked, Some(blocked));
    }
    assert_eq!(control.take_open_reply(), Some(Ok(true)));
    assert_eq!(control.take_open_reply(), Some(Ok(false)));
    for reason in [
        PairingBlock::FeatureUnavailable,
        PairingBlock::CaptureOverflow,
        PairingBlock::DongleStopped,
        PairingBlock::HubRunning,
    ] {
        assert_eq!(control.take_open_reply(), Some(Err(reason)));
    }
    assert_eq!(control.take_open_reply(), None);
}

#[cfg(test)]
mod availability_tests {
    use super::open_available;
    use openut_runtime::operations::{Gate, Operations, Scope, StopReason};

    #[test]
    fn recovery_admission_follows_live_hub_dongle_stop_and_operation_gates() {
        let available = Gate {
            scope: Scope {
                pairing: true,
                ..Default::default()
            },
            dongle_present: true,
            ..Default::default()
        };
        assert!(open_available(Operations::default(), available, false));
        for blocked in [
            Gate {
                hub_running: true,
                ..available
            },
            Gate {
                dongle_present: false,
                ..available
            },
            Gate {
                stopped: Some(StopReason::HubAppeared),
                ..available
            },
            Gate {
                stopped: Some(StopReason::CaptureOverflow),
                ..available
            },
            Gate {
                stopped: Some(StopReason::DongleRemoved),
                ..available
            },
        ] {
            assert!(!open_available(Operations::default(), blocked, false));
            assert!(open_available(Operations::default(), available, false));
        }
        assert!(!open_available(
            Operations {
                setup: true,
                ..Default::default()
            },
            available,
            false
        ));
        assert!(!open_available(
            Operations {
                unpair: [true; openut_runtime::Slot::COUNT],
                ..Default::default()
            },
            available,
            false
        ));
        assert!(!open_available(Operations::default(), available, true));
    }
}
