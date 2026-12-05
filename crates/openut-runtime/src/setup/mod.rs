//! Deterministic, user-initiated tracker map setup. The caller owns all I/O.

pub mod scan;
mod send;
mod transaction;
mod view;

use std::time::Duration;

use openut_core::event::PoseStatus;
use openut_space::Quat;

use crate::{ConnId, DropReason, SendOutcome, SendSeq, Slot, Target};

use scan::{ScanConfig, ScanHeight, ScanUpdate, Scanner};
pub use send::{SetupSend, SetupSendKind};
use transaction::{MapEvidence, SaveAttempt, SaveDecision, StartAttempt};
pub use transaction::{MapReport, StartSent};
pub use view::{AreaOutcome, Saving, SetupArea, SetupHint, SetupResult, SetupView};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SetupConfig {
    pub scan: ScanConfig,
    pub button_short_ms: u64,
    pub identify_every_ms: u64,
    pub settle_ms: u64,
    pub start_wait_ms: u64,
    pub intro_ms: u64,
    pub refine_wait_ms: u64,
    pub save_delay_ms: u64,
    pub save_wait_ms: u64,
    pub sync_grace_ms: u64,
    pub max_ms: u64,
}

impl Default for SetupConfig {
    fn default() -> Self {
        Self {
            scan: ScanConfig::default(),
            button_short_ms: 1_000,
            identify_every_ms: 2_800,
            settle_ms: 3_000,
            start_wait_ms: 30_000,
            intro_ms: 4_000,
            refine_wait_ms: 5_000,
            save_delay_ms: 3_000,
            save_wait_ms: 30_000,
            sync_grace_ms: 180_000,
            max_ms: 900_000,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SetupGate {
    pub trial_enabled: bool,
    pub dongle_present: bool,
    pub hub_running: bool,
}

impl SetupGate {
    fn failure(self) -> Option<Failure> {
        if self.hub_running {
            Some(Failure::HubRunning)
        } else if !self.dongle_present {
            Some(Failure::DongleRemoved)
        } else if !self.trial_enabled {
            Some(Failure::SendingDisabled)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SetupConnection {
    pub target: Target,
    pub conn: ConnId,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SetupInput {
    Gate(SetupGate),
    AttachedTrackers(bool),
    Connected(SetupConnection),
    Disconnected(SetupConnection),
    CurrentHost(Option<SetupConnection>),
    Start,
    Cancel,
    Tick,
    Button(SetupConnection),
    /// A decoded state, stamped by `apply` with the report's original monotonic time.
    ButtonState {
        connection: SetupConnection,
        pressed: bool,
    },
    Pose {
        connection: SetupConnection,
        status: PoseStatus,
        orientation: Option<Quat>,
    },
    Map {
        connection: SetupConnection,
        report: MapReport,
    },
    Overspeed(SetupConnection),
    Refined(SetupConnection),
    SendResult {
        seq: SendSeq,
        outcome: SendOutcome,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetupOutput {
    Send(SetupSend),
    ClearCalibration,
    SuppressSync(bool),
    ChangeHost(SetupConnection),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Stage {
    #[default]
    Idle,
    Identify,
    Starting,
    Center,
    LowIntro,
    LowScan,
    HighIntro,
    HighScan,
    Refining,
    Result,
    Saving,
    Done,
    SaveUnconfirmed,
}

impl Stage {
    fn step(self) -> u8 {
        match self {
            Self::Idle => 0,
            Self::Identify => 1,
            Self::Starting => 2,
            Self::Center => 3,
            Self::LowIntro | Self::LowScan => 4,
            Self::HighIntro | Self::HighScan => 5,
            Self::Refining | Self::Result | Self::Saving | Self::Done | Self::SaveUnconfirmed => 6,
        }
    }

    fn creating(self) -> bool {
        matches!(
            self,
            Self::Starting
                | Self::Center
                | Self::LowIntro
                | Self::LowScan
                | Self::HighIntro
                | Self::HighScan
                | Self::Refining
                | Self::Result
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    HubRunning,
    HubAppeared,
    CaptureOverflow,
    DongleRemoved,
    HostDisconnected,
    NotTracking,
    TimedOut,
    SaveFailed,
    SendingDisabled,
    NoTrackers,
    DongleStopped,
    AttachedTrackers,
    Conflict(crate::operations::Conflict),
}

#[derive(Clone, Copy)]
struct ButtonObservation {
    pressed: bool,
    changed_ms: u64,
    observed_ms: u64,
}

#[derive(Clone, Copy)]
struct Tracker {
    connection: SetupConnection,
    pose: Option<PoseStatus>,
    orientation: Option<Quat>,
    button: Option<ButtonObservation>,
}

struct Attempt {
    stage: Stage,
    stage_since_ms: u64,
    begun_ms: u64,
    after_seq: u64,
    host: Option<SetupConnection>,
    start: Option<StartAttempt>,
    start_revoked: bool,
    mapping_since_ms: Option<u64>,
    evidence: MapEvidence,
    save: Option<SaveAttempt>,
    saving: Option<Saving>,
    scanner: Option<Scanner>,
    marks_by_finished_area: [u8; 8],
    next_area_started: bool,
    area_finished_on_input: bool,
    failure: Option<Failure>,
    cancelled: bool,
}

impl Attempt {
    fn new(now_ms: u64, after_seq: u64) -> Self {
        Self {
            stage: Stage::Idle,
            stage_since_ms: now_ms,
            begun_ms: now_ms,
            after_seq,
            host: None,
            start: None,
            start_revoked: false,
            mapping_since_ms: None,
            evidence: MapEvidence::default(),
            save: None,
            saving: None,
            scanner: None,
            marks_by_finished_area: [0; 8],
            next_area_started: false,
            area_finished_on_input: false,
            failure: None,
            cancelled: false,
        }
    }

    fn stopped(&self) -> bool {
        self.cancelled || self.failure.is_some()
    }

    fn start_sent(&self) -> StartSent {
        self.start
            .as_ref()
            .map_or(StartSent::NotYet, StartAttempt::sent)
    }
}

/// State machine with caller-provided monotonic time and connection observations.
pub struct Setup {
    config: SetupConfig,
    now_ms: u64,
    gate: SetupGate,
    attached_trackers: bool,
    trackers: [Option<Tracker>; Slot::COUNT],
    last_connections: [Option<ConnId>; Slot::COUNT],
    current_host: Option<SetupConnection>,
    next_seq: u64,
    attempt: Attempt,
    pending_starts: Vec<StartAttempt>,
    next_identify_ms: u64,
    suppressed: bool,
    sync_release_ms: Option<u64>,
}

impl Setup {
    /// Setup occupies the operation arbiter only during stages 1 through 10.
    pub fn operation_active(&self) -> bool {
        !self.attempt.stopped()
            && !matches!(
                self.attempt.stage,
                Stage::Idle | Stage::Done | Stage::SaveUnconfirmed
            )
    }

    pub fn has_trackers(&self) -> bool {
        self.trackers
            .iter()
            .flatten()
            .any(|tracker| tracker.pose.is_some())
    }

    pub fn new(config: SetupConfig) -> Self {
        Self {
            config,
            now_ms: 0,
            gate: SetupGate::default(),
            attached_trackers: false,
            trackers: [None; Slot::COUNT],
            last_connections: [None; Slot::COUNT],
            current_host: None,
            next_seq: 0,
            attempt: Attempt::new(0, 0),
            pending_starts: Vec::new(),
            next_identify_ms: 0,
            suppressed: false,
            sync_release_ms: None,
        }
    }

    /// Whether the connection and caller's physical gates currently permit sending.
    pub fn can_send(&self, connection: SetupConnection) -> bool {
        self.gate.failure().is_none() && self.tracker(connection).is_some()
    }

    /// Rechecks an already scheduled intent. The transport still owns its final gate.
    pub fn is_current(&self, send: SetupSend) -> bool {
        if !self.can_send(send.connection) {
            return false;
        }
        let attempt = &self.attempt;
        if matches!(
            send.kind,
            SetupSendKind::Fw2 | SetupSendKind::WifiCountry | SetupSendKind::StartMapping
        ) {
            // The three start intents remain eligible after cancelling stage 2.
            return attempt.failure.is_none()
                && !attempt.start_revoked
                && attempt.host == Some(send.connection)
                && attempt
                    .start
                    .as_ref()
                    .is_some_and(|start| !start.timed_out(self.now_ms) && start.awaits(send.seq));
        }
        let seq_in_attempt = send.seq.0.wrapping_sub(attempt.after_seq);
        if attempt.stopped()
            || seq_in_attempt == 0
            || seq_in_attempt > self.next_seq.wrapping_sub(attempt.after_seq)
        {
            return false;
        }
        match send.kind {
            SetupSendKind::Identify => attempt.stage == Stage::Identify,
            SetupSendKind::SaveMap => {
                attempt.stage == Stage::Saving
                    && attempt.host == Some(send.connection)
                    && attempt
                        .save
                        .as_ref()
                        .is_some_and(|save| save.awaits(send.seq))
            }
            _ => {
                // Earlier scan intents remain eligible ahead of a queued save in the FIFO.
                attempt.host == Some(send.connection)
                    && (attempt.stage.creating()
                        || (attempt.stage == Stage::Saving
                            && attempt
                                .save
                                .as_ref()
                                .is_some_and(SaveAttempt::allows_pending)))
            }
        }
    }

    pub fn apply(&mut self, at_ms: u64, input: SetupInput) -> Vec<SetupOutput> {
        self.now_ms = self.now_ms.max(at_ms);
        self.attempt.next_area_started = false;
        self.attempt.area_finished_on_input = false;
        let mut out = Vec::new();

        self.expire_starts(&mut out);
        self.expire_mapping(&mut out);
        match input {
            SetupInput::Gate(gate) => self.apply_gate(gate, &mut out),
            SetupInput::AttachedTrackers(present) => self.attached_trackers = present,
            SetupInput::Connected(connection) => self.connect(connection, &mut out),
            SetupInput::Disconnected(connection) => self.disconnect(connection, &mut out),
            SetupInput::CurrentHost(host) => {
                self.current_host = host.filter(|connection| self.tracker(*connection).is_some());
            }
            SetupInput::Start => self.start(&mut out),
            SetupInput::Cancel => self.cancel(&mut out),
            SetupInput::Tick => {}
            SetupInput::Button(connection) => self.button(connection, &mut out),
            SetupInput::ButtonState {
                connection,
                pressed,
            } => self.button_state(at_ms, connection, pressed, &mut out),
            SetupInput::Pose {
                connection,
                status,
                orientation,
            } => self.pose(connection, status, orientation, &mut out),
            SetupInput::Map { connection, report } => self.map(connection, report),
            SetupInput::Overspeed(connection) if self.active_scan(connection) => {
                let now = self.time();
                if let Some(scanner) = &mut self.attempt.scanner {
                    let update = scanner.note_overspeed(now);
                    self.scan_update(update, &mut out);
                }
            }
            SetupInput::Refined(connection)
                if self.is_host(connection)
                    && !self.attempt.stopped()
                    && self.attempt.stage == Stage::Refining =>
            {
                self.enter(Stage::Result);
            }
            SetupInput::SendResult { seq, outcome } => self.send_result(seq, outcome, &mut out),
            SetupInput::Overspeed(_) | SetupInput::Refined(_) => {}
        }

        self.advance(&mut out);
        out
    }

    fn time(&self) -> Duration {
        Duration::from_millis(self.now_ms)
    }

    fn tracker(&self, connection: SetupConnection) -> Option<&Tracker> {
        self.trackers[connection.target.slot.index()]
            .as_ref()
            .filter(|tracker| tracker.connection == connection)
    }

    fn is_host(&self, connection: SetupConnection) -> bool {
        self.attempt.host == Some(connection) && self.tracker(connection).is_some()
    }

    fn active_scan(&self, connection: SetupConnection) -> bool {
        self.is_host(connection)
            && !self.attempt.stopped()
            && matches!(self.attempt.stage, Stage::LowScan | Stage::HighScan)
    }

    fn host_orientation(&self) -> Option<Quat> {
        self.attempt
            .host
            .and_then(|connection| self.tracker(connection))
            .filter(|tracker| tracker.pose == Some(PoseStatus::Ok))
            .and_then(|tracker| tracker.orientation)
    }

    fn enter(&mut self, stage: Stage) {
        self.attempt.stage = stage;
        self.attempt.stage_since_ms = self.now_ms;
    }

    fn elapsed_on_stage(&self, duration_ms: u64) -> bool {
        self.now_ms.saturating_sub(self.attempt.stage_since_ms) >= duration_ms
    }

    fn apply_gate(&mut self, gate: SetupGate, out: &mut Vec<SetupOutput>) {
        self.gate = gate;
        if !gate.dongle_present {
            self.trackers = [None; Slot::COUNT];
            self.current_host = None;
        }
        if let Some(reason) = gate.failure() {
            self.interrupt(reason, out);
        }
    }

    fn connect(&mut self, connection: SetupConnection, out: &mut Vec<SetupOutput>) {
        let index = connection.target.slot.index();
        if self.last_connections[index].is_some_and(|last| last.0 >= connection.conn.0) {
            return;
        }
        self.last_connections[index] = Some(connection.conn);
        if let Some(existing) = self.trackers[index] {
            self.disconnect(existing.connection, out);
        }
        self.trackers[index] = Some(Tracker {
            connection,
            pose: None,
            orientation: None,
            button: None,
        });
    }

    fn disconnect(&mut self, connection: SetupConnection, out: &mut Vec<SetupOutput>) {
        if self.tracker(connection).is_none() {
            return;
        }
        self.trackers[connection.target.slot.index()] = None;
        if self.current_host == Some(connection) {
            self.current_host = None;
        }
        if self.attempt.host == Some(connection) {
            self.interrupt(Failure::HostDisconnected, out);
        }
    }

    fn interrupt(&mut self, reason: Failure, out: &mut Vec<SetupOutput>) {
        if self.attempt.stage == Stage::Starting {
            self.attempt.start_revoked = true;
        }
        if self.attempt.stopped() {
            return;
        }
        match self.attempt.stage {
            Stage::Saving | Stage::SaveUnconfirmed => {
                if let Some(save) = &mut self.attempt.save {
                    save.interrupt();
                }
            }
            Stage::Identify => {
                if reason != Failure::HostDisconnected {
                    self.stop(reason, out);
                }
            }
            stage if stage.creating() => self.stop(reason, out),
            _ => {}
        }
    }

    fn start(&mut self, out: &mut Vec<SetupOutput>) {
        if !self.attempt.stopped()
            && (self.attempt.stage.creating()
                || matches!(self.attempt.stage, Stage::Identify | Stage::Saving))
        {
            return;
        }
        if let Some(reason) = self.start_block() {
            if self.attempt.stage == Stage::Idle {
                self.attempt.failure = Some(reason);
            }
            return;
        }
        if let Some(start) = self.attempt.start.take()
            && start.sent() == StartSent::Pending
        {
            self.pending_starts.push(start);
        }
        self.attempt = Attempt::new(self.now_ms, self.next_seq);
        self.next_identify_ms = self.now_ms;
        self.set_suppression(false, out);
        self.enter(Stage::Identify);
    }

    /// Why the current connection and send gate cannot admit a new setup.
    pub fn start_block(&self) -> Option<Failure> {
        self.gate.failure().or_else(|| {
            if self.attached_trackers {
                return Some(Failure::AttachedTrackers);
            }
            (!self
                .trackers
                .iter()
                .flatten()
                .any(|tracker| tracker.pose.is_some()))
            .then_some(Failure::NoTrackers)
        })
    }

    fn cancel(&mut self, out: &mut Vec<SetupOutput>) {
        if self.attempt.stopped() {
            return;
        }
        if self.attempt.stage == Stage::Identify {
            self.enter(Stage::Idle);
        } else if self.attempt.stage.creating() {
            self.attempt.cancelled = true;
            self.set_suppression(false, out);
        }
    }

    fn button_state(
        &mut self,
        at_ms: u64,
        connection: SetupConnection,
        pressed: bool,
        out: &mut Vec<SetupOutput>,
    ) {
        let Some(tracker) = self.trackers[connection.target.slot.index()]
            .as_mut()
            .filter(|tracker| tracker.connection == connection)
        else {
            return;
        };
        let previous = tracker.button;
        if previous.is_some_and(|previous| at_ms < previous.observed_ms) {
            return;
        }
        if let Some(previous) = tracker
            .button
            .as_mut()
            .filter(|previous| previous.pressed == pressed)
        {
            previous.observed_ms = at_ms;
            return;
        }
        tracker.button = Some(ButtonObservation {
            pressed,
            changed_ms: at_ms,
            observed_ms: at_ms,
        });
        if !pressed
            && let Some(started) = previous
                .filter(|previous| previous.pressed)
                .map(|previous| previous.changed_ms)
            && started > self.attempt.stage_since_ms
            && at_ms.saturating_sub(started) < self.config.button_short_ms
            && matches!(self.attempt.stage, Stage::Identify | Stage::Center)
        {
            self.button(connection, out);
        }
    }

    fn button(&mut self, connection: SetupConnection, out: &mut Vec<SetupOutput>) {
        if self.attempt.stopped() || !self.can_send(connection) {
            return;
        }
        if self.attempt.stage == Stage::Identify && self.attached_trackers {
            return;
        }
        match self.attempt.stage {
            Stage::Identify => {
                if self
                    .tracker(connection)
                    .is_some_and(|tracker| tracker.pose.is_some())
                {
                    self.begin_mapping(connection, out);
                }
            }
            Stage::Center if self.is_host(connection) => self.center(connection, out),
            Stage::LowScan | Stage::HighScan if self.is_host(connection) => {
                let now = self.time();
                if let Some(scanner) = &mut self.attempt.scanner {
                    let update = scanner.press(now);
                    self.scan_update(update, out);
                }
            }
            _ => {}
        }
    }

    fn begin_mapping(&mut self, connection: SetupConnection, out: &mut Vec<SetupOutput>) {
        use SetupSendKind::{Fw2, StartMapping, WifiCountry};
        self.attempt.host = Some(connection);
        self.attempt.mapping_since_ms = Some(self.now_ms);
        self.enter(Stage::Starting);
        self.set_suppression(true, out);
        if self
            .current_host
            .is_some_and(|current| current != connection)
        {
            out.push(SetupOutput::ChangeHost(connection));
        }
        self.current_host = Some(connection);
        let seqs = [Fw2, WifiCountry, StartMapping].map(|kind| self.request(connection, kind, out));
        let deadline = self.now_ms.saturating_add(self.config.start_wait_ms);
        self.attempt.start = Some(StartAttempt::new(seqs, deadline));
    }

    fn center(&mut self, connection: SetupConnection, out: &mut Vec<SetupOutput>) {
        let orientation = self.host_orientation();
        if !orientation.is_some_and(|pose| self.config.scan.level_ok(pose)) {
            return;
        }
        if let Ok(scanner) = Scanner::new(self.config.scan, orientation) {
            self.attempt.scanner = Some(scanner);
            self.request(connection, SetupSendKind::SetCenter, out);
            self.enter(Stage::LowIntro);
        }
    }

    fn pose(
        &mut self,
        connection: SetupConnection,
        status: PoseStatus,
        orientation: Option<Quat>,
        out: &mut Vec<SetupOutput>,
    ) {
        let Some(tracker) = self.trackers[connection.target.slot.index()]
            .as_mut()
            .filter(|tracker| tracker.connection == connection)
        else {
            return;
        };
        tracker.pose = Some(status);
        tracker.orientation = orientation;
        if !self.is_host(connection) || self.attempt.stopped() {
            return;
        }
        if self.attempt.stage == Stage::Starting
            && let Some(start) = &mut self.attempt.start
        {
            start.note_pose(self.now_ms, status);
        }
        if self.active_scan(connection) {
            let now = self.time();
            if let Some(scanner) = &mut self.attempt.scanner {
                let update = scanner.observe(now, orientation, status);
                self.scan_update(update, out);
            }
        }
    }

    fn map(&mut self, connection: SetupConnection, report: MapReport) {
        if !self.is_host(connection) || self.attempt.stopped() {
            return;
        }
        if self.attempt.stage.creating() {
            self.attempt.evidence.note(report);
        }
        if self.attempt.stage == Stage::Starting {
            let tracking = self
                .tracker(connection)
                .is_some_and(|tracker| tracker.pose == Some(PoseStatus::Ok));
            if let Some(start) = &mut self.attempt.start {
                start.note_map(self.now_ms, report, tracking);
            }
        }
        if matches!(self.attempt.stage, Stage::Saving | Stage::SaveUnconfirmed)
            && let Some(save) = &mut self.attempt.save
        {
            save.note_map(report);
        }
    }

    fn send_result(&mut self, seq: SendSeq, outcome: SendOutcome, out: &mut Vec<SetupOutput>) {
        if let Some(update) = self
            .attempt
            .start
            .as_mut()
            .and_then(|start| start.note_result(seq, outcome))
        {
            if update.clear_calibration {
                out.push(SetupOutput::ClearCalibration);
            }
            if !self.attempt.stopped()
                && self.attempt.stage == Stage::Starting
                && let Some(reason) = update.stop_reason
            {
                self.stop(self.drop_failure(reason), out);
            }
            return;
        }
        for start in &mut self.pending_starts {
            if let Some(update) = start.note_result(seq, outcome) {
                if update.clear_calibration {
                    out.push(SetupOutput::ClearCalibration);
                }
                return;
            }
        }
        if let Some(save) = &mut self.attempt.save {
            save.note_result(seq, outcome);
        }
    }

    fn expire_starts(&mut self, out: &mut Vec<SetupOutput>) {
        self.pending_starts.retain_mut(|start| {
            if start.expire(self.now_ms) {
                out.push(SetupOutput::ClearCalibration);
            }
            start.sent() == StartSent::Pending
        });
        if self
            .attempt
            .start
            .as_mut()
            .is_some_and(|start| start.expire(self.now_ms))
        {
            out.push(SetupOutput::ClearCalibration);
        }
    }

    fn expire_mapping(&mut self, out: &mut Vec<SetupOutput>) {
        if !self.attempt.stopped()
            && self.attempt.stage.creating()
            && self
                .attempt
                .mapping_since_ms
                .is_some_and(|started| self.now_ms.saturating_sub(started) >= self.config.max_ms)
        {
            self.stop(Failure::TimedOut, out);
        }
    }

    fn advance(&mut self, out: &mut Vec<SetupOutput>) {
        if self
            .sync_release_ms
            .is_some_and(|deadline| self.now_ms >= deadline)
        {
            self.set_suppression(false, out);
        }
        // Leave the finished area visible until the next input.
        if self.attempt.stopped() || self.attempt.area_finished_on_input {
            return;
        }
        match self.attempt.stage {
            Stage::Identify => self.identify(out),
            Stage::Starting => {
                if let Some(start) = &self.attempt.start {
                    if start.timed_out(self.now_ms) {
                        self.stop(Failure::NotTracking, out);
                    } else if start.settled(self.now_ms, self.config.settle_ms) {
                        self.enter(Stage::Center);
                    }
                }
            }
            Stage::LowIntro | Stage::HighIntro if self.elapsed_on_stage(self.config.intro_ms) => {
                self.start_scan(out);
            }
            Stage::LowScan | Stage::HighScan => {
                let now = self.time();
                if let Some(scanner) = &mut self.attempt.scanner {
                    let update = scanner.tick(now);
                    self.scan_update(update, out);
                }
            }
            Stage::Refining if self.elapsed_on_stage(self.config.refine_wait_ms) => {
                self.enter(Stage::Result);
            }
            Stage::Result if self.elapsed_on_stage(self.config.save_delay_ms) => {
                self.queue_save(out);
            }
            Stage::Saving | Stage::SaveUnconfirmed => self.apply_save(out),
            _ => {}
        }
    }

    fn identify(&mut self, out: &mut Vec<SetupOutput>) {
        if self.now_ms < self.next_identify_ms || self.gate.failure().is_some() {
            return;
        }
        self.next_identify_ms = self
            .now_ms
            .saturating_add(self.config.identify_every_ms.max(1));
        let trackers = self.trackers;
        for tracker in trackers.into_iter().flatten() {
            self.request(tracker.connection, SetupSendKind::Identify, out);
        }
    }

    fn start_scan(&mut self, out: &mut Vec<SetupOutput>) {
        let Some(host) = self.check_host(out) else {
            return;
        };
        let (height, kind, stage) = if self.attempt.stage == Stage::LowIntro {
            (ScanHeight::Low, SetupSendKind::StartLowScan, Stage::LowScan)
        } else {
            (
                ScanHeight::High,
                SetupSendKind::StartHighScan,
                Stage::HighScan,
            )
        };
        let now = self.time();
        if let Some(scanner) = &mut self.attempt.scanner
            && scanner.start_height(height, now)
        {
            self.request(host, kind, out);
            self.attempt.next_area_started = true;
            self.enter(stage);
        }
    }

    fn scan_update(&mut self, update: ScanUpdate, out: &mut Vec<SetupOutput>) {
        self.attempt.next_area_started |= update.next_area_started;
        if update.area_finished.is_none() {
            return;
        }
        let Some(scan) = self.attempt.scanner.as_ref().and_then(Scanner::view) else {
            return;
        };
        self.attempt.area_finished_on_input = true;
        self.attempt.marks_by_finished_area[usize::from(scan.area)] = scan.marks.iter().sum();
        match scan.area {
            3 => self.enter(Stage::HighIntro),
            7 => {
                if let Some(host) = self.check_host(out) {
                    self.request(host, SetupSendKind::EndScan, out);
                    self.enter(Stage::Refining);
                }
            }
            _ => {}
        }
    }

    fn check_host(&mut self, out: &mut Vec<SetupOutput>) -> Option<SetupConnection> {
        let host = self.attempt.host;
        if let Some(host) = host
            && self.can_send(host)
        {
            Some(host)
        } else {
            let reason = self.gate.failure().unwrap_or(Failure::HostDisconnected);
            self.stop(reason, out);
            None
        }
    }

    fn queue_save(&mut self, out: &mut Vec<SetupOutput>) {
        let Some(host) = self.check_host(out) else {
            return;
        };
        let seq = self.request(host, SetupSendKind::SaveMap, out);
        let deadline = self.now_ms.saturating_add(self.config.save_wait_ms);
        self.attempt.save = Some(SaveAttempt::new(seq, deadline, self.attempt.evidence));
        self.attempt.saving = Some(Saving::Saving);
        self.enter(Stage::Saving);
    }

    fn apply_save(&mut self, out: &mut Vec<SetupOutput>) {
        if self.attempt.saving == Some(Saving::Unknown) {
            return;
        }
        let Some(save) = &self.attempt.save else {
            return;
        };
        match save.decision(self.now_ms) {
            SaveDecision::AwaitOutcome | SaveDecision::AwaitReport => {}
            SaveDecision::Unconfirmed => self.unconfirmed(Saving::Unconfirmed),
            SaveDecision::Unknown => self.unconfirmed(Saving::Unknown),
            SaveDecision::Dropped(reason) => {
                self.attempt.saving = None;
                self.stop(self.drop_failure(reason), out);
            }
            SaveDecision::Saved => {
                self.attempt.saving = Some(Saving::Saved);
                self.enter(Stage::Done);
                self.release_after_grace();
            }
            SaveDecision::Failed => {
                self.attempt.saving = Some(Saving::Failed);
                self.stop(Failure::SaveFailed, out);
            }
        }
    }

    fn unconfirmed(&mut self, saving: Saving) {
        if self.attempt.stage != Stage::SaveUnconfirmed {
            self.enter(Stage::SaveUnconfirmed);
            self.release_after_grace();
        }
        self.attempt.saving = Some(saving);
    }

    fn request(
        &mut self,
        connection: SetupConnection,
        kind: SetupSendKind,
        out: &mut Vec<SetupOutput>,
    ) -> SendSeq {
        self.next_seq = self.next_seq.wrapping_add(1);
        let seq = SendSeq(self.next_seq);
        out.push(SetupOutput::Send(SetupSend {
            seq,
            connection,
            kind,
            at_ms: self.now_ms,
        }));
        seq
    }

    fn drop_failure(&self, reason: DropReason) -> Failure {
        self.gate.failure().unwrap_or(match reason {
            DropReason::Disconnected | DropReason::HostChanged => Failure::HostDisconnected,
            _ => Failure::SendingDisabled,
        })
    }

    fn stop(&mut self, reason: Failure, out: &mut Vec<SetupOutput>) {
        self.attempt.failure = Some(reason);
        self.set_suppression(false, out);
    }

    fn set_suppression(&mut self, suppress: bool, out: &mut Vec<SetupOutput>) {
        if self.suppressed != suppress {
            self.suppressed = suppress;
            out.push(SetupOutput::SuppressSync(suppress));
        }
        self.sync_release_ms = None;
    }

    fn release_after_grace(&mut self) {
        if self.suppressed {
            self.sync_release_ms = Some(self.now_ms.saturating_add(self.config.sync_grace_ms));
        }
    }
}
