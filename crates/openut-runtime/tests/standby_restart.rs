//! SB-3 acceptance traces: a long loss repeats the start commands of the lost
//! tracker's current role shortly before the tracker would enter standby.

use openut_core::event::{Event, PoseStatus};
use openut_dongle::record::TrackerLabel;
use openut_runtime::pairing::{PairingAction, PairingInput};
use openut_runtime::{
    Config, DropReason, Input, LogKind, Output, Runtime, Send, SendKind, SendOutcome, SendReason,
    Slot, SlotPhase, StandbyRestartEnd, Target,
};

const H: u8 = 1;
const A: u8 = 2;
const B: u8 = 3;
const AFTER_MS: u64 = 870_000;
/// Every tracker is lost from here on unless a test says otherwise.
const LOST_MS: u64 = 10_000;
const DUE_MS: u64 = LOST_MS + AFTER_MS;

const CLIENT: [SendKind; 3] = [
    SendKind::Fw2,
    SendKind::StartClient,
    SendKind::DisableAutoSleep,
];
const HOST: [SendKind; 3] = [
    SendKind::Fw2,
    SendKind::StartHost,
    SendKind::DisableAutoSleep,
];
const HANDOVER: [SendKind; 5] = [
    SendKind::Fw2,
    SendKind::WifiHandover,
    SendKind::WifiCountry,
    SendKind::ShareWifi,
    SendKind::Fw1,
];
const REPLY: [SendKind; 2] = [SendKind::ShareWifi, SendKind::Fw1];

fn slot(number: u8) -> Slot {
    Slot::new(number).expect("synthetic slot is in range")
}

fn target(number: u8) -> Target {
    Target {
        slot: slot(number),
        label: TrackerLabel(char::from(b'A' + number)),
    }
}

fn sends(output: &[Output]) -> Vec<Send> {
    output
        .iter()
        .filter_map(|item| match item {
            Output::Send(send) => Some(*send),
            _ => None,
        })
        .collect()
}

fn commands(output: &[Output]) -> Vec<(u8, SendKind)> {
    sends(output)
        .iter()
        .map(|send| (send.target.slot.number(), send.kind))
        .collect()
}

fn to(number: u8, kinds: &[SendKind]) -> Vec<(u8, SendKind)> {
    kinds.iter().map(|kind| (number, *kind)).collect()
}

fn logs(output: &[Output]) -> Vec<LogKind> {
    output
        .iter()
        .filter_map(|item| match item {
            Output::Log(row) => Some(row.kind),
            _ => None,
        })
        .collect()
}

fn on() -> Config {
    Config {
        host_pick_ms: 0,
        standby_restart_ms: AFTER_MS,
        ..Config::default()
    }
}

struct Session {
    runtime: Runtime,
    /// Everything since the trackers were set up.
    trace: Vec<Output>,
}

impl Session {
    /// The host and two joined clients are tracked.
    fn new(config: Config) -> Self {
        let mut session = Self {
            runtime: Runtime::new(config),
            trace: Vec::new(),
        };
        session.runtime.start(0);
        session.connect(0, H);
        session.runtime.advance_to(1);
        session.connect(1, A);
        session.connect(1, B);
        session.apply(100, Input::HostWifi(slot(H), ()));
        for number in [A, B] {
            session.wifi(200, number, true);
        }
        for number in [H, A, B] {
            session.pose(200, number, PoseStatus::Ok);
        }
        session.trace.clear();
        session
    }

    fn apply(&mut self, at_ms: u64, input: Input) -> Vec<Output> {
        let output = self.runtime.apply(at_ms, input);
        self.trace.extend(output.iter().cloned());
        output
    }

    fn advance(&mut self, at_ms: u64) -> Vec<Output> {
        let output = self.runtime.advance_to(at_ms);
        self.trace.extend(output.iter().cloned());
        output
    }

    fn connect(&mut self, at_ms: u64, number: u8) {
        self.apply(at_ms, Input::Connected(target(number)));
        self.apply(at_ms, Input::IdentityComplete(slot(number)));
    }

    fn wifi(&mut self, at_ms: u64, number: u8, connected: bool) -> Vec<Output> {
        let slot = slot(number);
        self.apply(at_ms, Input::WifiConnected { slot, connected })
    }

    fn pose(&mut self, at_ms: u64, number: u8, status: PoseStatus) -> Vec<Output> {
        let slot = slot(number);
        self.apply(at_ms, Input::Pose { slot, status })
    }

    fn status(&mut self, at_ms: u64, number: u8, own: bool, code: u16) -> Vec<Output> {
        let slot = slot(number);
        self.apply(at_ms, Input::TrackerStatus { slot, own, code })
    }

    /// Reports every send as completed one millisecond after it was decided.
    fn sent(&mut self, output: &[Output]) {
        for send in sends(output) {
            assert!(self.runtime.is_current(&send), "{send:?}");
            assert_eq!(self.runtime.check_standby_restart(&send), Ok(()));
            let output = self
                .runtime
                .outcome(send.at_ms + 1, &send, SendOutcome::Sent);
            assert_eq!(sends(&output), []);
        }
    }

    /// One tracker is lost at `LOST_MS`, and its repeat reaches it.
    fn restarted(number: u8) -> Self {
        let mut session = Self::new(on());
        session.pose(LOST_MS, number, PoseStatus::RecentlyLost);
        session.pose(DUE_MS, number, PoseStatus::RecentlyLost);
        let output = session.advance(DUE_MS + 1);
        session.sent(&output);
        session.trace.clear();
        session
    }

    fn restarts(&self) -> Vec<(u8, u64)> {
        sends(&self.trace)
            .iter()
            .filter(|send| send.reason == SendReason::StandbyRestart)
            .filter(|send| matches!(send.kind, SendKind::StartHost | SendKind::StartClient))
            .map(|send| (send.target.slot.number(), send.at_ms))
            .collect()
    }

    fn results(&self) -> Vec<LogKind> {
        logs(&self.trace)
            .into_iter()
            .filter(|kind| matches!(kind, LogKind::StandbyRestartResult { .. }))
            .collect()
    }
}

#[test]
fn without_the_setting_a_loss_reaches_standby_without_a_command() {
    assert_eq!(Config::default().standby_restart_ms, 0);
    let mut session = Session::new(Config {
        standby_restart_ms: 0,
        ..on()
    });
    for number in [H, A, B] {
        session.pose(LOST_MS, number, PoseStatus::RecentlyLost);
    }
    assert_eq!(session.runtime.next_deadline_ms(), None);
    session.advance(LOST_MS + 900_600);
    session.status(LOST_MS + 900_600, A, true, 11);
    session.advance(5_000_000);
    assert_eq!(sends(&session.trace), []);
    assert_eq!(logs(&session.trace), [LogKind::Standby]);
}

#[test]
fn a_lost_client_gets_its_own_role_once_and_nobody_else_gets_a_command() {
    let mut session = Session::new(on());
    // States 3 and 4 alternate within the same loss.
    for (at_ms, status) in [
        (LOST_MS, PoseStatus::RecentlyLost),
        (LOST_MS + 5_000, PoseStatus::Lost),
        (LOST_MS + 6_000, PoseStatus::RecentlyLost),
    ] {
        session.pose(at_ms, A, status);
    }
    let before = session.runtime.snapshot();
    assert_eq!(session.runtime.next_deadline_ms(), Some(DUE_MS));
    session.pose(DUE_MS, A, PoseStatus::RecentlyLost);
    assert_eq!(sends(&session.trace), []);

    let output = session.advance(DUE_MS + 1);
    assert_eq!(commands(&output), to(A, &CLIENT));
    for send in sends(&output) {
        assert_eq!(send.reason, SendReason::StandbyRestart);
        assert_eq!(send.at_ms, DUE_MS);
    }
    assert_eq!(
        logs(&output),
        [LogKind::StandbyRestarted {
            host: false,
            attempt: 1
        }]
    );
    session.sent(&output);
    session.advance(DUE_MS + 100_000);
    assert_eq!(sends(&session.trace).len(), CLIENT.len());
    assert_eq!(session.runtime.snapshot(), before);
}

#[test]
fn a_restarted_client_gets_wifi_when_it_asks_and_no_retry_when_it_stays_away() {
    // The second client is tracked, but has never reported WC1.
    for joined in [true, false] {
        let mut session = Session::new(on());
        if !joined {
            session.apply(300, Input::Disconnected(slot(A)));
            session.connect(400, A);
            session.pose(500, A, PoseStatus::Ok);
            // Its ordinary retries are over long before the loss.
            session.advance(19_000);
            assert_eq!(sends(&session.trace).len(), 8 + 2 * CLIENT.len());
        }
        session.pose(20_000, A, PoseStatus::RecentlyLost);
        let output = session.advance(20_000 + AFTER_MS + 1);
        assert_eq!(commands(&output), to(A, &CLIENT));
        session.sent(&output);
        session.trace.clear();

        let at_ms = 20_000 + AFTER_MS + 8_000;
        let reply = session.apply(at_ms, Input::WifiRequest(slot(A)));
        assert_eq!(commands(&reply), to(A, &REPLY));
        session.wifi(at_ms + 100, A, false);
        session.advance(at_ms + 80_000);
        assert_eq!(commands(&session.trace), to(A, &REPLY), "{joined}");
        assert!(!session.trace.iter().any(|item| matches!(
            item,
            Output::Event(Event::ClientWifiFailed { .. } | Event::WifiRequestUnanswered { .. })
        )));
    }
}

#[test]
fn a_verified_client_of_an_earlier_process_is_not_retried_after_its_repeat() {
    let mut session = Session {
        runtime: Runtime::new(on()),
        trace: Vec::new(),
    };
    session.runtime.start(0);
    for (number, host) in [(H, true), (A, false)] {
        session.apply(10, Input::Attached(target(number)));
        let conn = session.runtime.current().connections[usize::from(number)].unwrap();
        let output = session
            .runtime
            .inherit_connection(20, slot(number), conn, host, false);
        assert_eq!(output, []);
    }
    session.apply(100, Input::HostWifi(slot(H), ()));
    session.pose(200, A, PoseStatus::Ok);
    session.pose(LOST_MS, A, PoseStatus::RecentlyLost);
    let output = session.advance(DUE_MS + 1);
    assert_eq!(commands(&output), to(A, &CLIENT));
    session.sent(&output);
    session.trace.clear();
    // It has never reported WC1, so its request would start the usual retries.
    session.apply(DUE_MS + 8_000, Input::WifiRequest(slot(A)));
    session.advance(DUE_MS + 80_000);
    assert_eq!(commands(&session.trace), to(A, &REPLY));
}

#[test]
fn a_restarted_host_keeps_its_wifi_until_the_next_one_and_hands_that_over_once() {
    let mut session = Session::new(on());
    session.pose(LOST_MS, H, PoseStatus::RecentlyLost);
    let output = session.advance(DUE_MS + 1);
    assert_eq!(commands(&output), to(H, &HOST));
    assert_eq!(
        logs(&output),
        [LogKind::StandbyRestarted {
            host: true,
            attempt: 1
        }]
    );
    session.sent(&output);
    session.trace.clear();
    let view = session.runtime.snapshot();
    assert_eq!(view.host, Some(slot(H)));
    assert!(view.host_wifi_available);

    // Until the new information arrives, a request is answered with the old.
    let reply = session.apply(DUE_MS + 1_000, Input::WifiRequest(slot(B)));
    assert_eq!(commands(&reply), to(B, &REPLY));
    let wifi = session.apply(DUE_MS + 5_000, Input::HostWifi(slot(H), ()));
    assert_eq!(
        commands(&wifi),
        [to(A, &HANDOVER), to(B, &HANDOVER)].concat()
    );
    let again = session.apply(DUE_MS + 6_000, Input::HostWifi(slot(H), ()));
    assert_eq!(sends(&again), []);
}

#[test]
fn a_restarted_host_which_sends_no_wifi_is_neither_restarted_nor_reported() {
    let mut session = Session::restarted(H);
    session.advance(DUE_MS + 80_000);
    assert_eq!(sends(&session.trace), []);
    assert!(!session.trace.iter().any(|item| matches!(
        item,
        Output::Event(Event::HostWifiTimedOut { .. } | Event::HostWifiQueried { .. })
            | Output::Log(openut_runtime::RuntimeLog {
                kind: LogKind::HostRestarted | LogKind::HostWifiUnavailable,
                ..
            })
    )));
    assert!(session.runtime.snapshot().host_wifi_available);
}

#[test]
fn a_host_whose_repeat_was_never_sent_hands_nothing_over() {
    let mut session = Session::new(on());
    session.pose(LOST_MS, H, PoseStatus::RecentlyLost);
    let output = session.advance(DUE_MS + 1);
    session.pose(DUE_MS + 1, H, PoseStatus::Ok);
    for send in sends(&output) {
        let dropped = SendOutcome::Dropped(DropReason::LossEnded);
        let output = session.runtime.outcome(DUE_MS + 2, &send, dropped);
        assert_eq!(output, []);
    }
    let wifi = session.apply(DUE_MS + 5_000, Input::HostWifi(slot(H), ()));
    assert_eq!(sends(&wifi), []);
}

#[test]
fn a_former_client_which_is_the_host_never_hands_over_to_itself() {
    let mut session = Session::new(on());
    session.apply(1_000, Input::Disconnected(slot(H)));
    assert_eq!(session.runtime.snapshot().host, Some(slot(A)));
    session.apply(2_000, Input::HostWifi(slot(A), ()));
    session.wifi(2_500, B, true);
    session.pose(3_000, A, PoseStatus::Ok);
    assert_eq!(
        session.runtime.snapshot().slots[slot(A).index()],
        SlotPhase::Tracking
    );
    session.pose(LOST_MS, A, PoseStatus::RecentlyLost);
    let output = session.advance(DUE_MS + 1);
    assert_eq!(commands(&output), to(A, &HOST));
    session.sent(&output);
    let wifi = session.apply(DUE_MS + 5_000, Input::HostWifi(slot(A), ()));
    assert_eq!(commands(&wifi), to(B, &HANDOVER));
}

#[test]
fn only_an_unbroken_loss_after_tracking_counts() {
    // Tracked again after 869 seconds, or in the very last millisecond.
    for recovered in [LOST_MS + 869_000, DUE_MS] {
        let mut session = Session::new(on());
        session.pose(LOST_MS, A, PoseStatus::RecentlyLost);
        session.pose(recovered, A, PoseStatus::Ok);
        session.advance(recovered + 5_000_000);
        assert_eq!(session.restarts(), []);
    }
    // Any other state starts the count again, without having recovered.
    for other in [1, 0, -1, 5] {
        let mut session = Session::new(on());
        session.pose(LOST_MS, A, PoseStatus::Lost);
        session.pose(LOST_MS + 100_000, A, PoseStatus::Other(other));
        session.advance(DUE_MS + 1);
        assert_eq!(session.restarts(), []);
        session.pose(DUE_MS + 1, A, PoseStatus::Lost);
        session.advance(DUE_MS + AFTER_MS + 2);
        assert_eq!(session.restarts(), [(A, DUE_MS + AFTER_MS + 1)]);
    }
}

#[test]
fn a_loss_gets_three_repeats_each_counted_from_the_one_before() {
    let mut session = Session::new(on());
    session.pose(LOST_MS, A, PoseStatus::RecentlyLost);
    // After a repeat the tracker passes through states which are not a loss.
    let first = session.advance(DUE_MS + 1);
    session.sent(&first);
    session.pose(DUE_MS + 6_000, A, PoseStatus::Other(1));
    session.pose(DUE_MS + 7_000, A, PoseStatus::Lost);
    session.advance(DUE_MS + 7_000 + 5 * AFTER_MS);
    let second = DUE_MS + 7_000 + AFTER_MS;
    assert_eq!(
        session.restarts(),
        [(A, DUE_MS), (A, second), (A, second + AFTER_MS)]
    );
    let attempts: Vec<_> = logs(&session.trace)
        .into_iter()
        .filter_map(|kind| match kind {
            LogKind::StandbyRestarted { attempt, .. } => Some(attempt),
            _ => None,
        })
        .collect();
    assert_eq!(attempts, [1, 2, 3]);

    // Tracking again makes the next loss a new one.
    let at_ms = 6_000_000;
    session.trace.clear();
    session.pose(at_ms, A, PoseStatus::Ok);
    session.pose(at_ms + 1, A, PoseStatus::RecentlyLost);
    session.advance(at_ms + 5 * AFTER_MS);
    assert_eq!(session.restarts().len(), 3);
}

#[test]
fn becoming_the_host_during_the_loss_starts_the_count_again() {
    let mut session = Session::new(on());
    for number in [A, B] {
        session.pose(LOST_MS, number, PoseStatus::RecentlyLost);
    }
    let changed = DUE_MS - 5_000;
    let output = session.apply(changed, Input::Disconnected(slot(H)));
    assert_eq!(commands(&output), to(A, &HOST));
    session.apply(changed + 5_000, Input::HostWifi(slot(A), ()));
    session.advance(changed + AFTER_MS + 1);
    assert_eq!(
        session.restarts(),
        [(B, DUE_MS), (A, changed + AFTER_MS)],
        "the new host has just been started"
    );
}

#[test]
fn trackers_which_must_not_be_started_get_nothing() {
    // Never tracked on this connection.
    let mut session = Session::new(on());
    session.apply(300, Input::Disconnected(slot(A)));
    session.connect(400, A);
    session.wifi(500, A, true);
    session.pose(600, A, PoseStatus::Lost);
    session.advance(3_000_000);
    assert_eq!(session.restarts(), []);

    // Adopted from an earlier process, without a verified role.
    let mut runtime = Runtime::<()>::new(on());
    runtime.start(0);
    runtime.apply(10, Input::Attached(target(A)));
    let pose = |status| Input::Pose {
        slot: slot(A),
        status,
    };
    runtime.apply(20, pose(PoseStatus::Ok));
    runtime.apply(30, pose(PoseStatus::RecentlyLost));
    assert_eq!(runtime.advance_to(3_000_000), []);

    // Its identity is not complete yet.
    let mut runtime = Runtime::<()>::new(on());
    runtime.start(0);
    runtime.apply(10, Input::Connected(target(A)));
    runtime.apply(20, pose(PoseStatus::Ok));
    runtime.apply(30, pose(PoseStatus::RecentlyLost));
    assert_eq!(sends(&runtime.advance_to(3_000_000)), []);

    // Leaving, or already in standby.
    for input in [
        Input::PowerOff(slot(A)),
        Input::Reset(slot(A)),
        Input::TrackerStatus {
            slot: slot(A),
            own: true,
            code: 11,
        },
    ] {
        let mut session = Session::new(on());
        session.pose(LOST_MS, A, PoseStatus::RecentlyLost);
        session.apply(DUE_MS - 1, input);
        session.pose(DUE_MS, A, PoseStatus::RecentlyLost);
        session.advance(3_000_000);
        assert_eq!(session.restarts(), []);
    }

    // The dongle was removed, or the adapter stopped sending.
    let mut session = Session::new(on());
    session.pose(LOST_MS, A, PoseStatus::RecentlyLost);
    session.apply(DUE_MS, Input::DongleRemoved);
    session.advance(3_000_000);
    assert_eq!(session.restarts(), []);
    let mut session = Session::new(on());
    session.pose(LOST_MS, A, PoseStatus::RecentlyLost);
    session.runtime.disable_standby_restart();
    session.advance(3_000_000);
    assert_eq!(session.restarts(), []);
}

#[test]
fn setup_holds_every_repeat_and_its_losses_are_not_counted() {
    // Setup is about to start, or has started, with any tracker as its host.
    for (number, prepared) in [(H, true), (B, true), (H, false)] {
        let mut session = Session::new(on());
        session.pose(LOST_MS, A, PoseStatus::RecentlyLost);
        let connection = session.runtime.setup_connection(slot(number)).unwrap();
        if prepared {
            session.runtime.prepare_setup_host(DUE_MS - 1, connection);
        } else {
            session
                .runtime
                .set_setup_control(DUE_MS - 1, Some(connection));
        }
        session.advance(DUE_MS + 10_000);
        assert_eq!(session.restarts(), []);
        // The start was cancelled, so the old map and the old loss remain.
        if prepared {
            session.runtime.release_setup_host(DUE_MS + 10_000);
        } else {
            session.runtime.set_setup_control(DUE_MS + 10_000, None);
        }
        session.advance(DUE_MS + 10_001);
        assert_eq!(session.restarts(), [(A, DUE_MS + 10_000)]);
    }

    let mut session = Session::new(on());
    session.pose(LOST_MS, A, PoseStatus::RecentlyLost);
    session.runtime.set_losses_excluded(true);
    session.pose(LOST_MS + 1_000, A, PoseStatus::RecentlyLost);
    session.advance(2_000_000);
    assert_eq!(session.restarts(), []);
    session.runtime.set_losses_excluded(false);
    session.advance(2_500_000);
    session.pose(2_500_000, A, PoseStatus::RecentlyLost);
    session.advance(2_500_000 + AFTER_MS + 1);
    assert_eq!(session.restarts(), [(A, 2_500_000 + AFTER_MS)]);
}

#[test]
fn an_open_pairing_dialog_holds_a_repeat_until_it_is_closed() {
    let mut session = Session::new(on());
    session.pose(LOST_MS, A, PoseStatus::RecentlyLost);
    let opened = PairingInput::Action(PairingAction::Open);
    let pairing = session.runtime.pairing_mut();
    pairing.apply(DUE_MS - 1_000, opened, Ok(()));
    assert!(pairing.admission_active());
    session.advance(DUE_MS + 10_000);
    assert_eq!(session.restarts(), []);
    session
        .runtime
        .pairing_mut()
        .apply(DUE_MS + 10_000, PairingInput::DongleRemoved, Ok(()));
    assert!(!session.runtime.pairing().admission_active());
    session.advance(DUE_MS + 10_001);
    assert_eq!(session.restarts(), [(A, DUE_MS + 10_000)]);
}

#[test]
fn a_queued_repeat_is_dropped_when_its_reason_is_gone() {
    let queued = || {
        let mut session = Session::new(on());
        session.pose(LOST_MS, A, PoseStatus::RecentlyLost);
        let output = session.advance(DUE_MS + 1);
        (session, sends(&output))
    };
    type Change = fn(&mut Session);
    let changes: [(Change, DropReason); 6] = [
        (
            |session| {
                session.pose(DUE_MS + 2, A, PoseStatus::Ok);
            },
            DropReason::LossEnded,
        ),
        (
            // Lost again at once, which is another loss.
            |session| {
                session.pose(DUE_MS + 2, A, PoseStatus::Ok);
                session.pose(DUE_MS + 3, A, PoseStatus::RecentlyLost);
            },
            DropReason::LossEnded,
        ),
        (
            |session| session.runtime.set_losses_excluded(true),
            DropReason::LossEnded,
        ),
        (
            |session| {
                session.apply(DUE_MS + 2, Input::Disconnected(slot(A)));
            },
            DropReason::Disconnected,
        ),
        (
            |session| {
                session.apply(DUE_MS + 2, Input::PowerOff(slot(A)));
            },
            DropReason::Departing,
        ),
        (
            |session| {
                session.apply(DUE_MS + 2, Input::Disconnected(slot(H)));
            },
            DropReason::HostChanged,
        ),
    ];
    for (change, reason) in changes {
        let (mut session, sends_before) = queued();
        change(&mut session);
        session.trace.clear();
        for send in &sends_before {
            assert_eq!(session.runtime.check_standby_restart(send), Err(reason));
            assert!(!session.runtime.is_current(send));
            let dropped = SendOutcome::Dropped(reason);
            let output = session.runtime.outcome(DUE_MS + 4, send, dropped);
            assert_eq!(output, [], "a dropped repeat is not queued again");
        }
        session.advance(DUE_MS + 100_000);
        assert_eq!(session.restarts(), []);
        assert_eq!(session.results(), []);
    }

    // Not even for a client which has not joined the Wi-Fi, and whose first
    // start commands would be queued again after a change of host.
    let mut session = Session::new(on());
    session.apply(300, Input::Disconnected(slot(A)));
    session.connect(400, A);
    session.pose(500, A, PoseStatus::Ok);
    session.pose(LOST_MS, A, PoseStatus::RecentlyLost);
    let output = session.advance(LOST_MS + 2 * AFTER_MS);
    let repeat = sends(&output)
        .into_iter()
        .rfind(|send| send.reason == SendReason::StandbyRestart)
        .unwrap();
    session.apply(LOST_MS + 2 * AFTER_MS, Input::Disconnected(slot(H)));
    assert_eq!(session.runtime.snapshot().host, Some(slot(B)));
    let dropped = SendOutcome::Dropped(DropReason::HostChanged);
    let at_ms = LOST_MS + 2 * AFTER_MS + 1;
    assert_eq!(session.runtime.outcome(at_ms, &repeat, dropped), []);

    // Once the role command is out, the rest of the start still follows.
    let (mut session, queued) = queued();
    session
        .runtime
        .outcome(DUE_MS + 2, &queued[1], SendOutcome::Sent);
    session.pose(DUE_MS + 3, A, PoseStatus::Ok);
    let checks: Vec<_> = queued
        .iter()
        .map(|send| session.runtime.check_standby_restart(send))
        .collect();
    let ended = Err(DropReason::LossEnded);
    assert_eq!(checks, [ended, ended, Ok(())]);
}

/// Poses every 100 ms with a pause after the repeat, up to `until_ms`.
fn paused(session: &mut Session, pause_ms: u64, after: PoseStatus, until_ms: u64) {
    let resumed = DUE_MS + pause_ms;
    for at_ms in (resumed..until_ms).step_by(100) {
        session.pose(at_ms, A, after);
    }
}

#[test]
fn the_result_tells_the_four_possible_outcomes_apart() {
    let result = |end, elapsed_ms, longest_pause_ms, status, lost_notice| {
        [LogKind::StandbyRestartResult {
            end,
            elapsed_ms,
            longest_pause_ms,
            status_after_pause: Some(status),
            lost_notice,
        }]
    };

    // (A) The tracker restarted, and standby did not follow.
    let mut session = Session::restarted(A);
    paused(&mut session, 6_300, PoseStatus::Lost, DUE_MS + 95_000);
    assert_eq!(
        session.results(),
        result(
            StandbyRestartEnd::Connected,
            90_000,
            6_300,
            PoseStatus::Lost,
            false
        )
    );

    // (B) Nothing changed, and (C) the tracker restarted without a new count.
    for (pause_ms, status, notice) in [
        (100, PoseStatus::RecentlyLost, false),
        (6_300, PoseStatus::Lost, true),
    ] {
        let mut session = Session::restarted(A);
        let standby = LOST_MS + 900_600;
        paused(&mut session, pause_ms, status, standby);
        if notice {
            session.status(standby - 5_000, A, true, 0);
        }
        // Another tracker's notice says nothing about this one.
        session.status(standby - 1, A, false, 0);
        session.status(standby, A, true, 11);
        assert_eq!(
            session.results(),
            result(StandbyRestartEnd::Standby, 30_599, pause_ms, status, notice)
        );
    }

    // (D) The tracker left and came back.
    for input in [Input::Reset(slot(A)), Input::Disconnected(slot(A))] {
        let mut session = Session::restarted(A);
        session.apply(DUE_MS + 4_001, input);
        session.apply(DUE_MS + 4_500, Input::Disconnected(slot(A)));
        session.connect(DUE_MS + 9_000, A);
        session.advance(DUE_MS + 200_000);
        assert_eq!(
            session.results(),
            [LogKind::StandbyRestartResult {
                end: StandbyRestartEnd::Disconnected,
                elapsed_ms: 4_000,
                longest_pause_ms: 4_001,
                status_after_pause: None,
                lost_notice: false,
            }]
        );
    }

    // Tracking came back, which is the best of all.
    let mut session = Session::restarted(A);
    paused(&mut session, 6_300, PoseStatus::Lost, DUE_MS + 8_000);
    session.pose(DUE_MS + 8_001, A, PoseStatus::Ok);
    session.advance(DUE_MS + 200_000);
    assert_eq!(
        session.results(),
        result(
            StandbyRestartEnd::Recovered,
            8_000,
            6_300,
            PoseStatus::Lost,
            false
        )
    );
}

#[test]
fn an_open_result_is_written_when_the_session_ends() {
    let mut session = Session::restarted(A);
    let end = StandbyRestartEnd::Shutdown;
    let output = session.runtime.finish_standby_restarts(DUE_MS + 2_001, end);
    assert_eq!(logs(&output).len(), 1);
    assert_eq!(
        session.runtime.finish_standby_restarts(DUE_MS + 3_000, end),
        []
    );
    for (input, end) in [
        (Input::Stopped, StandbyRestartEnd::Shutdown),
        (Input::DongleRemoved, StandbyRestartEnd::Disconnected),
    ] {
        let mut session = Session::restarted(A);
        session.apply(DUE_MS + 2_001, input);
        assert!(matches!(
            session.results()[..],
            [LogKind::StandbyRestartResult {
                end: found,
                elapsed_ms: 2_000,
                ..
            }] if found == end
        ));
    }
}

#[test]
fn the_earliest_setting_still_covers_standby_after_the_whole_loss() {
    let mut session = Session::new(Config {
        standby_restart_ms: 600_000,
        ..on()
    });
    session.pose(LOST_MS, A, PoseStatus::RecentlyLost);
    let output = session.advance(LOST_MS + 600_001);
    session.sent(&output);
    session.trace.clear();
    session.advance(LOST_MS + 960_001);
    assert_eq!(session.results(), []);
    session.advance(LOST_MS + 960_002);
    assert_eq!(session.results().len(), 1);
}

#[test]
fn the_log_names_the_role_the_attempt_and_every_measured_value() {
    let mut session = Session::new(on());
    session.pose(LOST_MS, A, PoseStatus::RecentlyLost);
    session.pose(DUE_MS, A, PoseStatus::RecentlyLost);
    let output = session.advance(DUE_MS + 1);
    session.sent(&output);
    paused(&mut session, 6_300, PoseStatus::Lost, LOST_MS + 900_600);
    session.status(LOST_MS + 900_600, A, true, 11);
    let lines: Vec<_> = session
        .trace
        .iter()
        .filter_map(|item| match item {
            Output::Log(row) => Some(row.to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(
        lines[..2],
        [
            "880000 ms 枠 2（C） トラッキングの喪失が続いているため、開始の命令を送り直します（クライアント、1 回目）",
            "910600 ms 枠 2（C） 開始の命令を送り直した結果です（スタンバイに移行、送信から 30.6 秒、姿勢の最長の途切れ 6.30 秒、途切れた直後の状態 3、自身の p83:0:0 なし、p83:0:11 あり）",
        ]
    );
}
