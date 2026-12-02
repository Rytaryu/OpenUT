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

#[cfg(all(windows, feature = "unverified-commands"))]
mod windows {
    use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use openut_core::display::DisplayModel;
    use openut_core::state::Connection;
    use openut_dongle::run::{ReadOutcome, ReportSource};
    use openut_runtime::pairing::{PairingNotice, PairingView, UnpairKind};

    use crate::run::send_safety::{SafetyReason, SendSafety};

    use super::{Exit, ExitStep, PairingAction, PairingState};
    use crate::run::frequency::FrequencySettings;
    use crate::run::{RunOptions, Trial};

    #[derive(Clone)]
    pub struct PairingSnapshot {
        pub display: DisplayModel,
        pub pairing: PairingView,
    }

    enum Request {
        Action(PairingAction),
        Quit { user_quit: bool },
    }

    type Latest = Arc<Mutex<Option<PairingSnapshot>>>;

    pub struct PairingUiSession {
        requests: Sender<Request>,
        frequency: FrequencySettings,
        latest: Latest,
        worker: JoinHandle<Result<(), String>>,
    }

    impl PairingUiSession {
        pub fn spawn(options: RunOptions) -> Result<Self, String> {
            if options.trial != Some(Trial::K5) {
                return Err("ペアリングの試験には --try K5 が必要です。".to_owned());
            }
            let (requests, incoming) = mpsc::channel();
            let frequency = FrequencySettings::open(options.config_path.as_deref());
            let latest = Latest::default();
            let runtime = PairingRuntime {
                incoming,
                frequency: frequency.clone(),
                latest: Arc::clone(&latest),
                exit: Exit::default(),
                halted: false,
            };
            let worker = thread::Builder::new()
                .name("openut-pairing-runtime".to_owned())
                .spawn(move || crate::run::windows::start_pairing(options, runtime))
                .map_err(|_| "ペアリングの試験を開始できませんでした。".to_owned())?;
            Ok(Self {
                requests,
                frequency,
                latest,
                worker,
            })
        }

        pub fn snapshot(&self) -> Option<PairingSnapshot> {
            self.latest.lock().ok()?.clone()
        }

        pub fn frequency(&self) -> FrequencySettings {
            self.frequency.clone()
        }

        pub fn action(&self, action: PairingAction) -> Result<(), String> {
            self.requests
                .send(Request::Action(action))
                .map_err(|_| "ペアリングの試験は終了しました。".to_owned())
        }

        pub fn finished(&self) -> bool {
            self.worker.is_finished()
        }

        pub fn finish(self, user_quit: bool) -> Result<(), String> {
            let _ = self.requests.send(Request::Quit { user_quit });
            self.worker
                .join()
                .map_err(|_| "ペアリングの試験が中断されました。".to_owned())?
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
        pub(in crate::run) fn frequency(&self) -> FrequencySettings {
            self.frequency.clone()
        }

        pub(in crate::run) fn publish(&self, display: DisplayModel, pairing: PairingView) {
            if let Ok(mut latest) = self.latest.lock() {
                *latest = Some(PairingSnapshot { display, pairing });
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
    ) {
        display.devices.retain(|row| {
            row.connection != Connection::Disconnected
                || row.serial.as_ref().is_some_and(|serial| {
                    pairing.slots.iter().any(|slot| {
                        matches!(
                            slot.unpair_action(),
                            Some(PairingAction::Unpair { kind: UnpairKind::Named(known), .. })
                                if known == *serial
                        )
                    })
                })
        });
        runtime.publish(display, pairing);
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

#[cfg(all(windows, feature = "unverified-commands"))]
pub(in crate::run) use windows::{PairingRuntime, PairingSource, Tick, publish_display};
#[cfg(all(windows, feature = "unverified-commands"))]
pub use windows::{PairingSnapshot, PairingUiSession};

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
