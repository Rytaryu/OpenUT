//! Deterministic, user-initiated tracker map setup. The caller owns all I/O.

mod log;
pub mod scan;
mod send;
mod transaction;
mod view;

use std::{fmt, time::Duration};

use openut_core::event::PoseStatus;
use openut_space::Quat;

use crate::{ConnId, DropReason, SendOutcome, SendSeq, Slot, Target};

pub use log::{QueueReason, SaveReason, SetupLog, SetupLogKind, StartProgress, TimeoutKind};
use scan::{ProgressMode, ScanConfig, ScanHeight, ScanUpdate, Scanner};
pub use send::{SetupSend, SetupSendKind};
use transaction::{MapEvidence, SaveAttempt, SaveDecision, StartAttempt};
pub use transaction::{MapReport, StartSent};
pub use view::{
    AreaOutcome, MapQuality, Saving, SetupArea, SetupHint, SetupLost, SetupResult, SetupView,
};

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
    pub lost_show_ms: u64,
    pub lost_max_ms: u64,
}

impl Default for SetupConfig {
    fn default() -> Self {
        Self {
            scan: ScanConfig::default(),
            button_short_ms: 1_000,
            identify_every_ms: 2_800,
            settle_ms: 0,
            start_wait_ms: 30_000,
            intro_ms: 4_000,
            refine_wait_ms: 5_000,
            save_delay_ms: 3_000,
            save_wait_ms: 30_000,
            sync_grace_ms: 180_000,
            max_ms: 900_000,
            lost_show_ms: 500,
            lost_max_ms: 20_000,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SetupGate {
    pub feature_enabled: bool,
    pub dongle_present: bool,
    pub hub_running: bool,
}

impl SetupGate {
    fn failure(self) -> Option<Failure> {
        if self.hub_running {
            Some(Failure::HubRunning)
        } else if !self.dongle_present {
            Some(Failure::DongleRemoved)
        } else if !self.feature_enabled {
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

#[derive(Clone, Copy, PartialEq)]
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
    MapQuality {
        connection: SetupConnection,
        values: [u8; 8],
    },
    Overspeed(SetupConnection),
    Refined(SetupConnection),
    /// A validated pNN/pNNN kind, never its raw payload.
    UnknownNotice {
        connection: SetupConnection,
        kind: u16,
        digits: u8,
    },
    /// Status subject identifiers have already been discarded by the decoder.
    TrackerStatus {
        connection: SetupConnection,
        own: bool,
        code: u16,
    },
    SendResult {
        seq: SendSeq,
        outcome: SendOutcome,
    },
}

impl fmt::Debug for SetupInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SetupInput")
            .field(&std::mem::discriminant(self))
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SetupOutput {
    Send(SetupSend),
    ClearCalibration,
    SuppressSync(bool),
    ChangeHost(SetupConnection),
    Log(Box<SetupLog>),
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
    TrackingNotRecovered,
    TimedOut,
    SaveFailed,
    MapQualityLow,
    MapQualityMissing,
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
    lost_since_ms: Option<u64>,
    height_sent: [bool; 2],
    loss_counts: [u32; 11],
    recovery_counts: [u32; 11],
    lost_totals_ms: [u64; 11],
    logged_marks: [u8; 4],
    last_save_report: Option<MapReport>,
    save_interruption: Option<SaveReason>,
    map_quality: Option<([u8; 8], u64)>,
    map_quality_result: Option<MapQuality>,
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
            lost_since_ms: None,
            height_sent: [false; 2],
            loss_counts: [0; 11],
            recovery_counts: [0; 11],
            lost_totals_ms: [0; 11],
            logged_marks: [0; 4],
            last_save_report: None,
            save_interruption: None,
            map_quality: None,
            map_quality_result: None,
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
    logs: Vec<SetupLog>,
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

    pub fn new(mut config: SetupConfig) -> Self {
        config.scan = config
            .scan
            .with_lost_show(Duration::from_millis(config.lost_show_ms));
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
            logs: Vec::new(),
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
        self.expire_lost(&mut out);
        let start_before = self.attempt.start.as_ref().map(StartAttempt::progress);
        let armed_before = self
            .attempt
            .scanner
            .as_ref()
            .and_then(Scanner::view)
            .is_some_and(|scan| scan.armed);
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
            SetupInput::MapQuality { connection, values }
                if self.is_host(connection)
                    && (!self.attempt.stopped()
                        || matches!(
                            self.attempt.failure,
                            Some(Failure::MapQualityLow | Failure::MapQualityMissing)
                        ))
                    && (self.attempt.stage.creating() || self.attempt.stage == Stage::Saving) =>
            {
                let used = !self.attempt.stopped()
                    && !matches!(
                        self.attempt.stage,
                        Stage::Starting | Stage::Result | Stage::Saving
                    );
                if used {
                    self.attempt.map_quality = Some((values, self.now_ms));
                }
                self.log(SetupLogKind::MapQuality { values, used });
            }
            SetupInput::MapQuality { .. } => {}
            SetupInput::UnknownNotice {
                connection,
                kind,
                digits,
            } if ((digits == 2 && kind <= 99) || (digits == 3 && kind <= 999))
                && self.is_host(connection)
                && !self.attempt.stopped()
                && self.attempt.stage != Stage::Identify
                && (self.attempt.stage.creating() || self.attempt.stage == Stage::Saving) =>
            {
                self.log(SetupLogKind::UnknownNotice { kind, digits });
            }
            SetupInput::UnknownNotice { .. } => {}
            SetupInput::TrackerStatus {
                connection,
                own,
                code,
            } if self.is_host(connection)
                && !self.attempt.stopped()
                && self.attempt.stage != Stage::Identify
                && (self.attempt.stage.creating() || self.attempt.stage == Stage::Saving) =>
            {
                self.log(SetupLogKind::TrackerStatus {
                    own,
                    code: crate::TrackerStatusCode::from_raw(code),
                });
            }
            SetupInput::TrackerStatus { .. } => {}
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
                self.finish_refining(&mut out);
            }
            SetupInput::SendResult { seq, outcome } => self.send_result(seq, outcome, &mut out),
            SetupInput::Overspeed(_) | SetupInput::Refined(_) => {}
        }

        self.log_start_progress(start_before, input);
        self.advance(&mut out);
        let scan = self.attempt.scanner.as_ref().and_then(Scanner::view);
        if armed_before
            && scan.is_some_and(|scan| !scan.armed)
            && self.attempt.lost_since_ms.is_some()
            && self.loss_stage()
        {
            if let Some(row) = self
                .logs
                .iter_mut()
                .find(|row| matches!(row.kind, SetupLogKind::TrackingLost { .. }))
            {
                if let SetupLogKind::TrackingLost { disarmed, .. } = &mut row.kind {
                    *disarmed = true;
                }
            } else if self.attempt.loss_counts[self.scope()] <= 20 {
                self.log(SetupLogKind::TrackingDisarmed {
                    stage: self.attempt.stage,
                    area: scan.map(|scan| scan.area),
                });
            }
        }
        out.extend(
            self.logs
                .drain(..)
                .map(|row| SetupOutput::Log(Box::new(row))),
        );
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

    fn log(&mut self, kind: SetupLogKind) {
        self.logs.push(SetupLog {
            at_ms: self.now_ms,
            elapsed_ms: self.now_ms.saturating_sub(self.attempt.begun_ms),
            host: self.attempt.host.map(|host| host.target),
            kind,
        });
    }

    fn scope(&self) -> usize {
        if matches!(self.attempt.stage, Stage::LowScan | Stage::HighScan) {
            self.attempt
                .scanner
                .as_ref()
                .and_then(Scanner::view)
                .map_or(0, |scan| usize::from(scan.area) + 3)
        } else {
            match self.attempt.stage {
                Stage::LowIntro => 1,
                Stage::HighIntro => 2,
                _ => 0,
            }
        }
    }

    fn log_stage(&mut self, stage: Stage, cancelled: bool) {
        let scope = self.scope();
        let ongoing = self
            .attempt
            .lost_since_ms
            .filter(|_| self.loss_stage())
            .map_or(0, |since| {
                self.now_ms
                    .saturating_sub(since.max(self.attempt.stage_since_ms))
            });
        self.log(SetupLogKind::StageChanged {
            from: self.attempt.stage,
            to: stage,
            failure: self.attempt.failure,
            cancelled,
            start_sent: self.attempt.start_sent(),
            losses: if self.loss_stage() {
                self.attempt.loss_counts[scope]
            } else {
                0
            },
            recoveries: if self.loss_stage() {
                self.attempt.recovery_counts[scope]
            } else {
                0
            },
            lost_ms: if self.loss_stage() {
                self.attempt.lost_totals_ms[scope].saturating_add(ongoing)
            } else {
                0
            },
        });
    }

    fn enter(&mut self, stage: Stage) {
        self.log_stage(stage, self.attempt.cancelled);
        self.attempt.stage = stage;
        self.attempt.stage_since_ms = self.now_ms;
    }

    fn loss_stage(&self) -> bool {
        matches!(
            self.attempt.stage,
            Stage::Center | Stage::LowIntro | Stage::LowScan | Stage::HighIntro | Stage::HighScan
        )
    }

    fn expire_lost(&mut self, out: &mut Vec<SetupOutput>) {
        if !self.attempt.stopped()
            && self.loss_stage()
            && self
                .attempt
                .lost_since_ms
                .is_some_and(|since| self.now_ms.saturating_sub(since) >= self.config.lost_max_ms)
        {
            self.log(SetupLogKind::Timeout {
                kind: TimeoutKind::TrackingLost,
                limit_ms: self.config.lost_max_ms,
                stage: self.attempt.stage,
                area: self
                    .attempt
                    .scanner
                    .as_ref()
                    .and_then(Scanner::view)
                    .map(|scan| scan.area),
            });
            self.stop(Failure::TrackingNotRecovered, out);
        }
    }

    fn observe_loss(&mut self, status: PoseStatus) {
        if !self.loss_stage() {
            return;
        }
        let scope = self.scope();
        if status == PoseStatus::Ok {
            if let Some(since) = self.attempt.lost_since_ms.take() {
                let lost_ms = self.now_ms.saturating_sub(since);
                self.attempt.recovery_counts[scope] =
                    self.attempt.recovery_counts[scope].saturating_add(1);
                self.attempt.lost_totals_ms[scope] += self
                    .now_ms
                    .saturating_sub(since.max(self.attempt.stage_since_ms));
                if self.attempt.recovery_counts[scope] <= 20 {
                    self.log(SetupLogKind::TrackingRecovered { lost_ms });
                }
            }
        } else if self.attempt.lost_since_ms.is_none() {
            self.attempt.lost_since_ms = Some(self.now_ms);
            self.attempt.loss_counts[scope] = self.attempt.loss_counts[scope].saturating_add(1);
            if self.attempt.loss_counts[scope] <= 20 {
                self.log(SetupLogKind::TrackingLost {
                    status: pose_code(status),
                    stage: self.attempt.stage,
                    area: self
                        .attempt
                        .scanner
                        .as_ref()
                        .and_then(Scanner::view)
                        .map(|scan| scan.area),
                    disarmed: false,
                });
            }
        }
    }

    fn log_start_progress(
        &mut self,
        before: Option<transaction::StartProgressView>,
        input: SetupInput,
    ) {
        let Some(after) = self.attempt.start.as_ref().map(StartAttempt::progress) else {
            return;
        };
        let Some(before) = before else {
            return;
        };
        if !before.marker && after.marker {
            let marker = match input {
                SetupInput::Pose { status, .. } => StartProgress::PoseMarker(pose_code(status)),
                SetupInput::Map { report, .. } => StartProgress::MapMarker(report),
                _ => return,
            };
            self.log(SetupLogKind::StartProgress(marker));
        }
        if !before.tracked && after.tracked {
            self.log(SetupLogKind::StartProgress(StartProgress::TrackingStarted));
        }
        if before.tracked && !after.tracked {
            self.log(SetupLogKind::StartProgress(StartProgress::TrackingReset));
        }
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
                self.attempt.save_interruption = Some(if reason == Failure::HostDisconnected {
                    SaveReason::HostChanged
                } else {
                    SaveReason::AccessLost
                });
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
        let previous_stage = self.attempt.stage;
        self.attempt = Attempt::new(self.now_ms, self.next_seq);
        self.attempt.stage = previous_stage;
        self.next_identify_ms = self.now_ms;
        self.set_suppression(false, out);
        self.log(SetupLogKind::Started(Box::new(self.config)));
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
        if let Some(scanner) = &mut self.attempt.scanner {
            scanner.forget_heading();
        }
        if self.attempt.stage == Stage::Identify {
            self.log_stage(Stage::Idle, true);
            self.attempt.stage = Stage::Idle;
            self.attempt.stage_since_ms = self.now_ms;
        } else if self.attempt.stage.creating() {
            self.log_missing_start();
            self.attempt.cancelled = true;
            self.log_stage(self.attempt.stage, true);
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
        let accepted = orientation.is_some_and(|pose| self.config.scan.level_ok(pose));
        self.log(SetupLogKind::CenterButton {
            accepted,
            tracked: self
                .tracker(connection)
                .is_some_and(|tracker| tracker.pose == Some(PoseStatus::Ok)),
            angle_tenths: orientation
                .and_then(|pose| self.config.scan.level_angle(pose))
                .map(|degrees| (degrees * 10.0).round() as i32),
        });
        if !accepted {
            return;
        }
        if let Ok(scanner) = Scanner::new(
            self.config
                .scan
                .with_lost_show(Duration::from_millis(self.config.lost_show_ms)),
            orientation,
        ) {
            self.attempt.scanner = Some(scanner);
            self.request(connection, SetupSendKind::SetCenter, out);
            self.enter(Stage::LowIntro);
            self.queue_scan_height(ScanHeight::Low);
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
        self.observe_loss(status);
        let intro = matches!(self.attempt.stage, Stage::LowIntro | Stage::HighIntro);
        if self.loss_stage() && !intro && !self.active_scan(connection) {
            let now = self.time();
            if let Some(scanner) = &mut self.attempt.scanner {
                scanner.tracking(now, status);
            }
        }
        if intro || self.active_scan(connection) {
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
        if self.attempt.stage == Stage::Starting
            && let Some(start) = &mut self.attempt.start
        {
            start.note_map(report);
        }
        if matches!(self.attempt.stage, Stage::Saving | Stage::SaveUnconfirmed)
            && let Some(save) = &mut self.attempt.save
        {
            self.attempt.last_save_report = Some(report);
            save.note_map(report);
        }
    }

    fn send_result(&mut self, seq: SendSeq, outcome: SendOutcome, out: &mut Vec<SetupOutput>) {
        let mapping_result = self
            .attempt
            .start
            .as_ref()
            .is_some_and(|start| start.mapping_sequence(seq));
        if let Some(update) = self
            .attempt
            .start
            .as_mut()
            .and_then(|start| start.note_result(seq, outcome))
        {
            if mapping_result {
                self.log(SetupLogKind::StartProgress(StartProgress::MappingResult(
                    outcome,
                )));
            }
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
            self.log(SetupLogKind::Timeout {
                kind: TimeoutKind::Overall,
                limit_ms: self.config.max_ms,
                stage: self.attempt.stage,
                area: self
                    .attempt
                    .scanner
                    .as_ref()
                    .and_then(Scanner::view)
                    .map(|scan| scan.area),
            });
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
                        self.log(SetupLogKind::StartProgress(StartProgress::Settled));
                        self.enter(Stage::Center);
                    }
                }
            }
            Stage::LowIntro | Stage::HighIntro | Stage::LowScan | Stage::HighScan => {
                let now = self.time();
                if let Some(scanner) = &mut self.attempt.scanner {
                    let update = scanner.tick(now);
                    self.scan_update(update, out);
                }
            }
            Stage::Refining if self.elapsed_on_stage(self.config.refine_wait_ms) => {
                self.finish_refining(out);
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

    fn queue_scan_height(&mut self, height: ScanHeight) {
        let minimum = if height == ScanHeight::High
            && self.config.scan.progress_mode() == ProgressMode::Pose
        {
            self.config.scan.high_next_delay()
        } else {
            Duration::from_millis(self.config.intro_ms)
        };
        let now = self.time();
        if let Some(scanner) = &mut self.attempt.scanner {
            scanner.start_height_after(height, now, minimum);
        }
    }

    fn scan_update(&mut self, update: ScanUpdate, out: &mut Vec<SetupOutput>) {
        for kept in update.turns_kept.into_iter().flatten() {
            self.log(SetupLogKind::TurnKept {
                area: kept.area,
                candidate: kept.candidate,
                dwell_ms: kept.dwell_ms,
                lost_ms: kept.lost_ms,
            });
        }
        self.attempt.next_area_started |= update.next_area_started;
        if update.next_area_started {
            match self.attempt.stage {
                Stage::LowIntro => self.enter(Stage::LowScan),
                Stage::HighIntro => self.enter(Stage::HighScan),
                _ => {}
            }
            self.log_area_started(update.entry_trigger);
        }
        self.log_scan_marks(update);
        if update.height_ready
            && !self.attempt.stopped()
            && let Some(scan) = self.attempt.scanner.as_ref().and_then(Scanner::view)
        {
            let height = usize::from(scan.area >= 4);
            if !self.attempt.height_sent[height]
                && let Some(host) = self.check_host(out)
            {
                self.attempt.height_sent[height] = true;
                self.request(
                    host,
                    if height == 0 {
                        SetupSendKind::StartLowScan
                    } else {
                        SetupSendKind::StartHighScan
                    },
                    out,
                );
            }
        }
        if update.area_finished.is_none() {
            return;
        }
        let Some(scan) = self.attempt.scanner.as_ref().and_then(Scanner::view) else {
            return;
        };
        self.log_area_finished(scan, update);
        self.attempt.area_finished_on_input = true;
        self.attempt.marks_by_finished_area[usize::from(scan.area)] = scan.marks.iter().sum();
        match scan.area {
            3 => {
                self.enter(Stage::HighIntro);
                self.queue_scan_height(ScanHeight::High);
            }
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

    fn finish_refining(&mut self, out: &mut Vec<SetupOutput>) {
        let values = self.attempt.map_quality.map(|(values, _)| values);
        let below_threshold =
            values.map(|values| values.iter().filter(|value| **value < 70).count() as u8);
        let result = match below_threshold {
            Some(0) => MapQuality::Pass,
            Some(_) => MapQuality::Low,
            None => MapQuality::Missing,
        };
        self.attempt.map_quality_result = Some(result);
        self.enter(Stage::Result);
        self.log(SetupLogKind::MapQualityJudged {
            result,
            values,
            below_threshold,
            age_ms: self
                .attempt
                .map_quality
                .map(|(_, at)| self.now_ms.saturating_sub(at)),
        });
        match result {
            MapQuality::Pass => {}
            MapQuality::Low => self.stop(Failure::MapQualityLow, out),
            MapQuality::Missing => self.stop(Failure::MapQualityMissing, out),
        }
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
            SaveDecision::Unconfirmed => {
                if self.attempt.stage != Stage::SaveUnconfirmed {
                    self.log_save(SaveReason::WaitExpired);
                }
                self.unconfirmed(Saving::Unconfirmed);
            }
            SaveDecision::Unknown => {
                self.log_save(
                    self.attempt
                        .save_interruption
                        .unwrap_or(SaveReason::MissingStartEvidence),
                );
                self.unconfirmed(Saving::Unknown);
            }
            SaveDecision::Dropped(reason) => {
                self.log_save(self.attempt.save_interruption.unwrap_or(
                    if is_host_disconnect(reason) {
                        SaveReason::HostChanged
                    } else {
                        SaveReason::AccessLost
                    },
                ));
                self.attempt.saving = None;
                self.stop(self.drop_failure(reason), out);
            }
            SaveDecision::Saved => {
                self.log_save(SaveReason::MapReport);
                self.attempt.saving = Some(Saving::Saved);
                self.enter(Stage::Done);
                self.release_after_grace();
            }
            SaveDecision::Failed => {
                self.log_save(SaveReason::MapReport);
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
        if let Some(reason) = match kind {
            SetupSendKind::SetCenter => Some(QueueReason::CenterAccepted),
            SetupSendKind::StartLowScan | SetupSendKind::StartHighScan => Some(
                if self
                    .attempt
                    .scanner
                    .as_ref()
                    .and_then(Scanner::view)
                    .is_some_and(|scan| !scan.marks.iter().all(|count| *count >= 1))
                {
                    QueueReason::FirstAreaFinished
                } else {
                    QueueReason::FirstDirections
                },
            ),
            SetupSendKind::EndScan => Some(QueueReason::AllAreasFinished),
            SetupSendKind::SaveMap => Some(QueueReason::SaveDelay),
            _ => None,
        } {
            self.log(SetupLogKind::Queued {
                command: kind,
                reason,
            });
        }
        out.push(SetupOutput::Send(SetupSend {
            seq,
            connection,
            kind,
            at_ms: self.now_ms,
        }));
        seq
    }

    fn drop_failure(&self, reason: DropReason) -> Failure {
        self.gate
            .failure()
            .unwrap_or(if is_host_disconnect(reason) {
                Failure::HostDisconnected
            } else {
                Failure::SendingDisabled
            })
    }

    fn log_missing_start(&mut self) {
        if self.attempt.stage == Stage::Starting
            && let Some(start) = &self.attempt.start
        {
            let progress = start.progress();
            self.log(SetupLogKind::StartProgress(StartProgress::Missing {
                mapping_result: !progress.mapping_result,
                marker: !progress.marker,
                settled: !start.settled(self.now_ms, self.config.settle_ms),
            }));
        }
    }

    fn stop(&mut self, reason: Failure, out: &mut Vec<SetupOutput>) {
        self.log_missing_start();
        if let Some(scanner) = &mut self.attempt.scanner {
            scanner.forget_heading();
        }
        self.attempt.failure = Some(reason);
        self.log_stage(self.attempt.stage, false);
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

fn is_host_disconnect(reason: DropReason) -> bool {
    matches!(
        reason,
        DropReason::Disconnected | DropReason::Departing | DropReason::HostChanged
    )
}

fn pose_code(status: PoseStatus) -> i64 {
    match status {
        PoseStatus::Ok => 2,
        PoseStatus::Lost => 3,
        PoseStatus::RecentlyLost => 4,
        PoseStatus::Other(code) => {
            if code < 0 {
                code
            } else {
                code & 0xf
            }
        }
    }
}
