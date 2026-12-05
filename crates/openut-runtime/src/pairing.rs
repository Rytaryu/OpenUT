//! Deterministic, user-initiated pairing. The caller handles the clock and transport.

use std::fmt;

use openut_command::CommandId;
#[cfg(feature = "unverified-commands")]
use openut_command::{
    EmptyPairingSlots, PairingSlot, Report, close_pairing, open_pairing, query_pairing_slots,
    unpair_slot,
};
use openut_core::tracker::Serial;
use openut_dongle::decode::SlotStatus;
use openut_dongle::record::TrackerLabel;

use crate::{
    ConnId, DropReason, Send, SendKind, SendOutcome, SendReason, SendSeq, Slot, SlotRev, Target,
    Validity,
};

type SlotMask = [bool; Slot::COUNT];
type SlotObservations = [Option<SlotStatus>; Slot::COUNT];
const PAIRED_FLAG: u8 = 1 << 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PairingConfig {
    pub reply_ms: u64,
    pub unpair_wait_ms: u64,
    pub open_max_s: u64,
}

/// The latest dialog change which can authorize a bounded DC-04w refresh.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PairingRefreshChange {
    pub generation: u64,
    pub at_ms: u64,
}

/// Pairing facts consumed by the independent slot-status refresh coordinator.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PairingRefreshContext {
    pub active: bool,
    /// K5 still owns a DC-04 reply or a DC-03 transport outcome.
    pub busy: bool,
    pub change: Option<PairingRefreshChange>,
}

impl Default for PairingConfig {
    fn default() -> Self {
        Self {
            reply_ms: 1_000,
            unpair_wait_ms: 1_000,
            open_max_s: 600,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PairingState {
    Closed,
    Opening,
    Open,
    Full,
    Closing,
    Stopped,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PairingBlock {
    HubRunning,
    HubAppeared,
    CaptureOverflow,
    DongleMissing,
    TrialDisabled,
    DongleStopped,
    Conflict(crate::operations::Conflict),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PairingNotice {
    OpenFailed,
    OpenExpired,
    CloseFailed,
    TrackerChanged,
    UnpairFailed,
    Unpaired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PairingSlotState {
    Empty,
    Waiting,
    PairedConnected,
    PairedDisconnected,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnpairEntry {
    None,
    Named,
    Unnamed,
}

#[derive(Clone, Eq, PartialEq)]
pub enum UnpairKind {
    Named(Serial),
    Unnamed,
}

impl fmt::Debug for UnpairKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Named(_) => "Named",
            Self::Unnamed => "Unnamed",
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PairingAction {
    Open,
    Close,
    Unpair {
        slot: Slot,
        rev: SlotRev,
        kind: UnpairKind,
    },
}

#[derive(Clone, Eq, PartialEq)]
pub enum PairingInput {
    Action(PairingAction),
    /// A fresh slot observation independent of a DC-04 request.
    Slots([SlotStatus; Slot::COUNT]),
    /// A DC-04 response correlated by the caller with its original request.
    /// Do not tag an unidentified or late response with a newer request's sequence.
    QueryReply {
        seq: SendSeq,
        slots: [SlotStatus; Slot::COUNT],
    },
    Connected {
        slot: Slot,
        conn: ConnId,
    },
    Pose {
        slot: Slot,
        conn: ConnId,
    },
    Disconnected {
        slot: Slot,
        conn: ConnId,
    },
    Serial {
        slot: Slot,
        conn: ConnId,
        serial: Serial,
    },
    IdentityComplete {
        slot: Slot,
        conn: ConnId,
    },
    /// The dongle's 0x18 event with the unpaired flag set.
    Unpaired(Slot),
    HubAppeared,
    DongleRemoved,
    SendOutcome {
        send: PairingSend,
        outcome: SendOutcome,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PairingSend {
    pub seq: SendSeq,
    pub at_ms: u64,
    pub id: CommandId,
    /// Admission and unpair masks. A status query carries an empty mask.
    pub slots: SlotMask,
    /// All intents address the dongle. Unpair also addresses exactly one of its slots.
    pub slot: Option<Slot>,
    pub validity: Option<Validity>,
    /// Decoded empty-slot evidence, reduced by newer observations before issuance.
    admission: SlotObservations,
}

#[cfg(feature = "unverified-commands")]
impl PairingSend {
    /// Assemble a single pairing report from a live intent. Check the operation
    /// and transport gate at the call site before sending the result.
    pub fn build(self) -> Option<Report> {
        match self.id {
            CommandId::Dc04 => Some(query_pairing_slots()),
            CommandId::Dc03a => open_pairing(&EmptyPairingSlots::from_statuses(self.admission)),
            CommandId::Dc03c => close_pairing(&EmptyPairingSlots::from_statuses(self.admission)),
            CommandId::Dc03e => Some(unpair_slot(PairingSlot::new(self.slot?.number())?)),
            _ => None,
        }
    }
}

impl From<PairingSend> for Send {
    fn from(send: PairingSend) -> Self {
        Self {
            seq: send.seq,
            kind: SendKind::Pairing(send),
            reason: SendReason::UserPairing,
            target: Target {
                slot: send.slot.unwrap_or(Slot::FIRST),
                label: TrackerLabel('?'),
            },
            valid: send.validity.unwrap_or(Validity::Dongle),
            at_ms: send.at_ms,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PairingOutput {
    Send(PairingSend),
    /// Forward before reporting the matching disconnect to the tracker coordinator.
    UserUnpaired {
        slot: Slot,
        conn: Option<ConnId>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PairingSlotView {
    pub state: PairingSlotState,
    pub first_waiting: bool,
    pub just_paired: bool,
    pub rev: SlotRev,
    /// Full identity for the local screen; Serial redacts its Debug output.
    pub serial: Option<Serial>,
    pub unpair: UnpairEntry,
    action: Option<PairingAction>,
}

impl PairingSlotView {
    /// Capture this view's slot, revision and identity when the user clicks.
    pub fn unpair_action(&self) -> Option<PairingAction> {
        self.action.clone()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PairingView {
    pub state: PairingState,
    pub slots: [PairingSlotView; Slot::COUNT],
    pub blocked: Option<PairingBlock>,
    pub notice: Option<PairingNotice>,
}

#[derive(Eq, PartialEq)]
enum SlotIdentity {
    Known { conn: ConnId, serial: Serial },
    Pending { conn: ConnId },
    Unknown,
}

struct PairingSlotData {
    identity: SlotIdentity,
    rev: SlotRev,
    latest_conn: Option<ConnId>,
    connected_conn: Option<ConnId>,
    // Repeated RF hints do not invalidate the same slot revision more than once.
    last_rf_status: Option<(u8, bool)>,
    recorded: bool,
    state: PairingSlotState,
}

impl PairingSlotData {
    fn new() -> Self {
        Self {
            identity: SlotIdentity::Unknown,
            rev: SlotRev(0),
            latest_conn: None,
            connected_conn: None,
            last_rf_status: None,
            recorded: false,
            state: PairingSlotState::Empty,
        }
    }

    fn bump(&mut self) {
        self.rev.0 += 1;
    }

    fn invalidate(&mut self) {
        self.identity = SlotIdentity::Unknown;
        self.bump();
    }

    fn connected(&mut self, conn: ConnId) -> bool {
        // The coordinator issues fresh, increasing connection IDs even after a dongle change.
        if self.latest_conn.is_some_and(|latest| latest.0 >= conn.0) {
            return false;
        }
        self.latest_conn = Some(conn);
        self.connected_conn = Some(conn);
        self.last_rf_status = None;
        self.identity = SlotIdentity::Pending { conn };
        self.recorded = true;
        self.state = PairingSlotState::PairedConnected;
        self.bump();
        true
    }

    fn pose(&mut self, conn: ConnId) -> bool {
        if self.latest_conn != Some(conn) {
            return self.connected(conn);
        }
        // RF hints cannot end a connection. If this epoch is no longer live,
        // an explicit departure ended it; an old pose must not reopen it.
        if self.connected_conn != Some(conn) {
            return false;
        }
        self.state = PairingSlotState::PairedConnected;
        true
    }

    fn disconnected(&mut self, conn: ConnId) {
        if self.connected_conn == Some(conn) {
            self.identification_complete(conn);
            self.connected_conn = None;
            self.last_rf_status = None;
            self.state = PairingSlotState::PairedDisconnected;
        }
    }

    fn serial(&mut self, conn: ConnId, serial: Serial) {
        if self.connected_conn != Some(conn) || serial.0.is_empty() {
            return;
        }
        let identity = SlotIdentity::Known { conn, serial };
        if self.identity != identity {
            self.identity = identity;
            self.bump();
        }
    }

    fn identification_complete(&mut self, conn: ConnId) {
        if self.identity == (SlotIdentity::Pending { conn }) {
            self.invalidate();
        }
    }

    fn status(&mut self, status: SlotStatus) {
        const WAITING: u8 = 1 << 2;
        let rf_recorded = status.flags & PAIRED_FLAG != 0;
        let hint = (status.status, rf_recorded);
        let changed_hint = self.last_rf_status != Some(hint);
        let connected = self.connected_conn.is_some();
        // RF hints describe registration and admission, never a live connection.
        // A current coordinator connection also keeps this slot occupied.
        let recorded = rf_recorded || connected;
        let missed_connection = self.connected_conn.is_none()
            && changed_hint
            && (status.status == 8
                || (status.status == 6 && self.state != PairingSlotState::Waiting));
        let disconnected = status.status == 5;
        let lost_pending = disconnected && matches!(self.identity, SlotIdentity::Pending { .. });
        let cleared = !rf_recorded && self.recorded && changed_hint;

        if cleared || missed_connection || lost_pending {
            self.identity = SlotIdentity::Unknown;
        }
        if self.recorded != recorded || missed_connection || lost_pending || cleared {
            self.bump();
        }

        self.recorded = recorded;
        self.last_rf_status = Some(hint);
        self.state = if connected {
            PairingSlotState::PairedConnected
        } else {
            match status.status {
                6 => PairingSlotState::Waiting,
                _ if recorded => PairingSlotState::PairedDisconnected,
                _ if status.flags & WAITING != 0 => PairingSlotState::Waiting,
                _ => PairingSlotState::Empty,
            }
        };
    }

    fn unpaired(&mut self) {
        self.invalidate();
        self.connected_conn = None;
        self.last_rf_status = None;
        self.recorded = false;
        self.state = PairingSlotState::Empty;
    }

    fn unpair_kind(&self) -> Option<UnpairKind> {
        if !self.recorded {
            return None;
        }
        match &self.identity {
            SlotIdentity::Known { serial, .. } => Some(UnpairKind::Named(serial.clone())),
            SlotIdentity::Pending { .. } => None,
            SlotIdentity::Unknown => Some(UnpairKind::Unnamed),
        }
    }

    fn known_serial(&self) -> Option<&Serial> {
        match &self.identity {
            SlotIdentity::Known { serial, .. } => Some(serial),
            SlotIdentity::Pending { .. } | SlotIdentity::Unknown => None,
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum QueryPurpose {
    Open,
    Close,
    Refresh,
    VerifyUnpair { slot: Slot, seq: SendSeq },
    Discard,
}

struct Query {
    purpose: QueryPurpose,
    send: PairingSend,
    deadline: u64,
    sent: bool,
    early_reply: Option<[SlotStatus; Slot::COUNT]>,
    latest_slots: Option<[SlotStatus; Slot::COUNT]>,
    observed: SlotMask,
}

struct AdmissionSend {
    send: PairingSend,
    revisions: [SlotRev; Slot::COUNT],
}

enum UnpairStage {
    Queued { detached: bool },
    WaitForDetach { deadline: u64 },
    Verify,
    Cancelled,
}

struct UnpairAttempt {
    stage: UnpairStage,
    send: PairingSend,
    slot: Slot,
    conn: Option<ConnId>,
}

/// Device state and the volatile slot identities for one run of OpenUT.
///
/// Supply the current send gate on every call. K4-3 checks slot revisions again
/// when a queued unpair intent is about to start.
pub struct Pairing {
    config: PairingConfig,
    now_ms: u64,
    next_send: u64,
    state: PairingState,
    slots: [PairingSlotData; Slot::COUNT],
    open_deadline: Option<u64>,
    open_slots: SlotObservations,
    just_paired: SlotMask,
    query: Option<Query>,
    admission_send: Option<AdmissionSend>,
    refresh: bool,
    unpair: [Option<UnpairAttempt>; Slot::COUNT],
    unpair_notices: [Option<PairingNotice>; Slot::COUNT],
    unpair_enabled: bool,
    blocked: Option<PairingBlock>,
    notice: Option<PairingNotice>,
    refresh_generation: u64,
    refresh_change: Option<PairingRefreshChange>,
}

impl Pairing {
    pub fn new(config: PairingConfig) -> Self {
        Self {
            config,
            now_ms: 0,
            next_send: 0,
            state: PairingState::Closed,
            slots: std::array::from_fn(|_| PairingSlotData::new()),
            open_deadline: None,
            open_slots: [None; Slot::COUNT],
            just_paired: [false; Slot::COUNT],
            query: None,
            admission_send: None,
            refresh: false,
            unpair: std::array::from_fn(|_| None),
            unpair_notices: [None; Slot::COUNT],
            unpair_enabled: false,
            blocked: None,
            notice: None,
            refresh_generation: 0,
            refresh_change: None,
        }
    }

    pub fn slot_revisions(&self) -> [SlotRev; Slot::COUNT] {
        self.slots.each_ref().map(|slot| slot.rev)
    }

    pub fn notice(&self) -> Option<PairingNotice> {
        self.notice
    }

    pub fn unpair_notice(&self, slot: Slot) -> Option<PairingNotice> {
        self.unpair_notices[slot.index()]
    }

    pub fn admission_active(&self) -> bool {
        matches!(
            self.state,
            PairingState::Opening | PairingState::Open | PairingState::Full | PairingState::Closing
        )
    }

    /// Observing these facts does not consume an event or authorize a K5 command.
    pub fn refresh_context(&self) -> PairingRefreshContext {
        PairingRefreshContext {
            active: self.admission_active(),
            busy: self.query.is_some()
                || self.admission_send.is_some()
                || self
                    .unpair
                    .iter()
                    .flatten()
                    .any(|attempt| matches!(attempt.stage, UnpairStage::Queued { .. })),
            change: self.refresh_change,
        }
    }

    pub fn unpairing_slots(&self) -> SlotMask {
        self.unpair.each_ref().map(|attempt| {
            attempt
                .as_ref()
                .is_some_and(|attempt| !matches!(attempt.stage, UnpairStage::Cancelled))
        })
    }

    /// Reject a new user action without cancelling another in-flight operation.
    pub fn reject_action(&mut self, reason: PairingBlock) {
        self.blocked = Some(reason);
        self.notice = None;
    }

    /// Check that a queued intent still belongs to the active operation.
    ///
    /// The transport separately checks the send gate and any slot validity.
    pub fn is_current(&self, send: &PairingSend) -> bool {
        self.query.as_ref().is_some_and(|query| {
            query.send == *send && !query.sent && query.purpose != QueryPurpose::Discard
        }) || self.admission_send.as_ref().is_some_and(|admission| {
            admission.send == *send
                && !(self.state == PairingState::Closing && send.id == CommandId::Dc03a)
                && send.slots.iter().enumerate().all(|(index, &selected)| {
                    !selected
                        || (!self.slots[index].recorded
                            && self.slots[index].rev == admission.revisions[index])
                })
        }) || self.unpair.iter().flatten().any(|attempt| {
            attempt.send == *send && matches!(attempt.stage, UnpairStage::Queued { .. })
        })
    }

    pub fn view(&self) -> PairingView {
        let mut first_waiting = true;
        let slots = std::array::from_fn(|index| {
            let slot = &self.slots[index];
            let state = if !slot.recorded && self.open_slots[index].is_some() {
                PairingSlotState::Waiting
            } else {
                slot.state
            };
            let is_first_waiting = state == PairingSlotState::Waiting && first_waiting;
            first_waiting &= state != PairingSlotState::Waiting;

            let busy = self.unpair[index]
                .as_ref()
                .is_some_and(|attempt| !matches!(attempt.stage, UnpairStage::Cancelled));
            let kind = (self.unpair_enabled && !busy)
                .then(|| slot.unpair_kind())
                .flatten();
            let unpair = match &kind {
                Some(UnpairKind::Named(_)) => UnpairEntry::Named,
                Some(UnpairKind::Unnamed) => UnpairEntry::Unnamed,
                None => UnpairEntry::None,
            };
            let action = kind.and_then(|kind| {
                Slot::new(index as u8).map(|slot_number| PairingAction::Unpair {
                    slot: slot_number,
                    rev: slot.rev,
                    kind,
                })
            });
            PairingSlotView {
                state,
                first_waiting: is_first_waiting,
                just_paired: self.just_paired[index],
                rev: slot.rev,
                serial: slot.known_serial().cloned(),
                unpair,
                action,
            }
        });
        PairingView {
            state: self.state,
            slots,
            blocked: self.blocked,
            notice: self.notice,
        }
    }

    pub fn apply(
        &mut self,
        at_ms: u64,
        input: PairingInput,
        allowed: Result<(), PairingBlock>,
    ) -> Vec<PairingOutput> {
        self.now_ms = self.now_ms.max(at_ms);
        let unpair_notices = self.unpair_notices;
        // Ownership loss takes priority over timers that could request a send.
        match input {
            PairingInput::HubAppeared => {
                for slot in &mut self.slots {
                    if slot.state != PairingSlotState::PairedConnected
                        && slot.connected_conn.is_none()
                    {
                        slot.invalidate();
                    }
                }
                let reason = if allowed == Err(PairingBlock::HubAppeared) {
                    PairingBlock::HubAppeared
                } else {
                    PairingBlock::HubRunning
                };
                self.stop_if_active(reason);
                return Vec::new();
            }
            PairingInput::DongleRemoved => {
                for slot in &mut self.slots {
                    slot.unpaired();
                }
                let reason = if allowed == Err(PairingBlock::DongleStopped) {
                    PairingBlock::DongleStopped
                } else {
                    PairingBlock::DongleMissing
                };
                self.stop_if_active(reason);
                return Vec::new();
            }
            _ => {}
        }

        // Bookkeep arrivals before considering the close timeout's fallback mask.
        match &input {
            PairingInput::Slots(status) => {
                if let Some(query) = &mut self.query {
                    query.latest_slots = Some(*status);
                }
                self.update_slots(status.map(Some));
            }
            PairingInput::Connected { slot, conn } => {
                let index = slot.index();
                if self.slots[index].connected(*conn) {
                    self.note_refresh_change();
                    self.observe_query_slot(index);
                    if self.open_slots[index].take().is_some() {
                        self.just_paired[index] = true;
                    }
                }
            }
            PairingInput::Pose { slot, conn } => {
                let index = slot.index();
                if self.slots[index].pose(*conn) {
                    self.observe_query_slot(index);
                    if self.open_slots[index].take().is_some() {
                        self.just_paired[index] = true;
                    }
                }
            }
            _ => {}
        }
        let mut output = Vec::new();
        self.advance_due(allowed, &mut output);
        match input {
            PairingInput::Action(action) => self.action(action, allowed, &mut output),
            PairingInput::QueryReply { seq, slots } if allowed.is_ok() => {
                self.receive_query_reply(seq, slots, &mut output);
            }
            PairingInput::Disconnected { slot, conn } => {
                let index = slot.index();
                if self.slots[index].connected_conn == Some(conn) {
                    self.note_refresh_change();
                    self.observe_query_slot(index);
                    self.slots[index].disconnected(conn);
                }
            }
            PairingInput::Serial { slot, conn, serial } => {
                self.slots[slot.index()].serial(conn, serial);
            }
            PairingInput::IdentityComplete { slot, conn } => {
                self.slots[slot.index()].identification_complete(conn);
            }
            PairingInput::Unpaired(slot) => self.receive_detach(slot),
            PairingInput::SendOutcome { send, outcome } => {
                self.send_outcome(send, outcome, &mut output);
            }
            PairingInput::Slots(_)
            | PairingInput::QueryReply { .. }
            | PairingInput::Connected { .. }
            | PairingInput::Pose { .. }
            | PairingInput::HubAppeared
            | PairingInput::DongleRemoved => {}
        }
        if allowed.is_ok() {
            self.start_query(&mut output);
        }
        self.note_unpair_refresh_change(unpair_notices);
        output
    }

    pub fn advance_to(
        &mut self,
        at_ms: u64,
        allowed: Result<(), PairingBlock>,
    ) -> Vec<PairingOutput> {
        self.now_ms = self.now_ms.max(at_ms);
        let unpair_notices = self.unpair_notices;
        let mut output = Vec::new();
        self.advance_due(allowed, &mut output);
        if allowed.is_ok() {
            self.start_query(&mut output);
        }
        self.note_unpair_refresh_change(unpair_notices);
        output
    }

    fn note_refresh_change(&mut self) {
        if self.admission_active() {
            self.refresh_generation = self.refresh_generation.saturating_add(1);
            self.refresh_change = Some(PairingRefreshChange {
                generation: self.refresh_generation,
                at_ms: self.now_ms,
            });
        }
    }

    fn note_unpair_refresh_change(&mut self, previous: [Option<PairingNotice>; Slot::COUNT]) {
        if previous
            .into_iter()
            .zip(self.unpair_notices)
            .any(|(before, after)| before != after && after.is_some())
        {
            self.note_refresh_change();
        }
    }

    fn advance_due(&mut self, allowed: Result<(), PairingBlock>, output: &mut Vec<PairingOutput>) {
        match allowed {
            Ok(()) => self.unpair_enabled = true,
            Err(reason) => {
                // Keep existing row actions visible after a latched stop so a click
                // can explain it. The action gate still rejects every command.
                if reason == PairingBlock::TrialDisabled {
                    self.unpair_enabled = false;
                }
                self.stop_if_active(reason);
                return;
            }
        }
        if self
            .query
            .as_ref()
            .is_some_and(|query| query.deadline < self.now_ms)
        {
            self.finish_query(None, output);
        }
        if self.state == PairingState::Open
            && self
                .open_deadline
                .is_some_and(|deadline| deadline <= self.now_ms)
        {
            self.notice = Some(PairingNotice::OpenExpired);
            self.state = PairingState::Closing;
        }
    }

    fn stop_if_active(&mut self, reason: PairingBlock) {
        if matches!(
            self.state,
            PairingState::Opening | PairingState::Open | PairingState::Full | PairingState::Closing
        ) {
            self.finish_admission(PairingState::Stopped);
            self.blocked = Some(reason);
        }
        for pending in &mut self.unpair {
            let Some(attempt) = pending else {
                continue;
            };
            match attempt.stage {
                UnpairStage::Queued { .. } => {
                    attempt.stage = UnpairStage::Cancelled;
                    self.blocked = Some(reason);
                }
                UnpairStage::WaitForDetach { .. } | UnpairStage::Verify => {
                    *pending = None;
                    self.blocked = Some(reason);
                }
                UnpairStage::Cancelled => {}
            }
        }
        self.query = None;
        self.admission_send = None;
    }

    fn action(
        &mut self,
        action: PairingAction,
        allowed: Result<(), PairingBlock>,
        output: &mut Vec<PairingOutput>,
    ) {
        if matches!(&action, PairingAction::Unpair { slot, .. } if self.unpair[slot.index()].is_some())
        {
            return;
        }
        if !matches!((&action, allowed), (PairingAction::Close, Err(_))) {
            self.notice = None;
            self.blocked = None;
        }
        match action {
            PairingAction::Open
                if matches!(self.state, PairingState::Closed | PairingState::Stopped) =>
            {
                if let Err(reason) = allowed {
                    self.state = PairingState::Stopped;
                    self.blocked = Some(reason);
                } else {
                    self.state = PairingState::Opening;
                }
            }
            PairingAction::Close if allowed.is_ok() => match self.state {
                PairingState::Open => self.state = PairingState::Closing,
                PairingState::Opening if self.admission_send.is_some() => {
                    self.state = PairingState::Closing;
                }
                PairingState::Opening => {
                    if let Some(query) = self
                        .query
                        .as_mut()
                        .filter(|query| query.purpose == QueryPurpose::Open)
                    {
                        query.purpose = QueryPurpose::Discard;
                    }
                    self.finish_admission(PairingState::Closed);
                }
                PairingState::Full | PairingState::Stopped => {
                    self.finish_admission(PairingState::Closed);
                }
                _ => {}
            },
            PairingAction::Unpair { slot, rev, kind } => {
                if let Err(reason) = allowed {
                    self.blocked = Some(reason);
                    return;
                }
                let data = &self.slots[slot.index()];
                if data.rev != rev || data.unpair_kind() != Some(kind) {
                    self.notice = Some(PairingNotice::TrackerChanged);
                    return;
                }
                let conn = data.connected_conn;
                let send = self.emit(
                    CommandId::Dc03e,
                    [None; Slot::COUNT],
                    Some((slot, rev)),
                    output,
                );
                self.unpair_notices[slot.index()] = None;
                self.unpair[slot.index()] = Some(UnpairAttempt {
                    stage: UnpairStage::Queued { detached: false },
                    send,
                    slot,
                    conn,
                });
            }
            _ => {}
        }
    }

    fn start_query(&mut self, output: &mut Vec<PairingOutput>) {
        if self.query.is_some() || self.admission_send.is_some() {
            return;
        }
        let purpose = match self.state {
            PairingState::Opening => QueryPurpose::Open,
            PairingState::Closing => QueryPurpose::Close,
            PairingState::Open if self.refresh => {
                self.refresh = false;
                QueryPurpose::Refresh
            }
            _ => {
                let Some(attempt) = self.unpair.iter_mut().flatten().find(|attempt| matches!(attempt.stage, UnpairStage::WaitForDetach { deadline } if deadline < self.now_ms)) else { return; };
                attempt.stage = UnpairStage::Verify;
                QueryPurpose::VerifyUnpair {
                    slot: attempt.slot,
                    seq: attempt.send.seq,
                }
            }
        };
        let send = self.emit(CommandId::Dc04, [None; Slot::COUNT], None, output);
        self.query = Some(Query {
            purpose,
            send,
            deadline: self.now_ms.saturating_add(self.config.reply_ms),
            sent: false,
            early_reply: None,
            latest_slots: None,
            observed: [false; Slot::COUNT],
        });
    }

    fn receive_query_reply(
        &mut self,
        seq: SendSeq,
        slots: [SlotStatus; Slot::COUNT],
        output: &mut Vec<PairingOutput>,
    ) {
        let Some(query) = self.query.as_mut().filter(|query| query.send.seq == seq) else {
            return;
        };
        if query.sent {
            self.finish_query(Some(slots), output);
        } else {
            // The report and the write completion may arrive on separate channels.
            query.early_reply.get_or_insert(slots);
        }
    }

    fn observe_query_slot(&mut self, index: usize) {
        if let Some(query) = &mut self.query {
            query.observed[index] = true;
        }
    }

    fn update_slots(&mut self, status: SlotObservations) {
        for (index, status) in status.into_iter().enumerate() {
            if let Some(status) = status {
                self.slots[index].status(status);
                if self.slots[index].recorded {
                    self.open_slots[index] = None;
                }
            }
        }
    }

    fn finish_query(
        &mut self,
        status: Option<[SlotStatus; Slot::COUNT]>,
        output: &mut Vec<PairingOutput>,
    ) {
        let Some(query) = self.query.take() else {
            return;
        };
        if query.purpose == QueryPurpose::Discard {
            return;
        }
        // A confirmed reply completes the query. Independent snapshots seen
        // after issuance take precedence over its data and were already applied.
        // Connection events since issuance still exclude their affected slots.
        let status = status.map(|slots| {
            let slots = query.latest_slots.unwrap_or(slots);
            std::array::from_fn(|index| (!query.observed[index]).then_some(slots[index]))
        });
        let empty = status.map(|status| {
            if query.latest_slots.is_none() {
                self.update_slots(status);
            }
            status.map(|slot| slot.filter(|slot| slot.flags & PAIRED_FLAG == 0))
        });
        match (query.purpose, self.state) {
            (QueryPurpose::Open, PairingState::Opening) => match empty {
                Some(slots) if slots.iter().any(Option::is_some) => {
                    self.emit_admission(CommandId::Dc03a, slots, output);
                }
                Some(_) => self.state = PairingState::Full,
                None => {
                    self.notice = Some(PairingNotice::OpenFailed);
                    self.finish_admission(PairingState::Closed);
                }
            },
            (QueryPurpose::Close, PairingState::Closing) => {
                let slots = empty.unwrap_or(self.open_slots);
                if slots.iter().any(Option::is_some) {
                    self.emit_admission(CommandId::Dc03c, slots, output);
                } else {
                    self.finish_admission(PairingState::Closed);
                }
            }
            (QueryPurpose::Refresh, PairingState::Open) => {
                if let Some(slots) = empty.filter(|slots| slots.iter().any(Option::is_some)) {
                    self.emit_admission(CommandId::Dc03a, slots, output);
                }
            }
            (QueryPurpose::VerifyUnpair { slot, seq }, _) => {
                if let Some(attempt) = self.unpair[slot.index()]
                    .as_ref()
                    .filter(|attempt| attempt.send.seq == seq)
                {
                    let index = attempt.slot.index();
                    self.unpair[index] = None;
                    if status
                        .and_then(|slots| slots[index])
                        .is_some_and(|slot| slot.status == 3 && slot.flags & PAIRED_FLAG == 0)
                    {
                        // Only this matched user-unpair confirmation may end live presence.
                        // Unsolicited RF hints leave the coordinator's connection intact.
                        if self.slots[index].connected_conn.is_some() {
                            self.slots[index].unpaired();
                        }
                        self.unpair_notices[index] = Some(PairingNotice::Unpaired);
                        self.unpair_succeeded();
                    } else {
                        self.unpair_notices[index] = Some(PairingNotice::UnpairFailed);
                        self.notice = Some(PairingNotice::UnpairFailed);
                    }
                }
            }
            _ => {}
        }
    }

    fn finish_admission(&mut self, state: PairingState) {
        self.state = state;
        self.open_deadline = None;
        self.open_slots = [None; Slot::COUNT];
        self.just_paired = [false; Slot::COUNT];
        self.refresh = false;
        self.refresh_change = None;
    }

    fn receive_detach(&mut self, slot: Slot) {
        let index = slot.index();
        self.observe_query_slot(index);
        self.slots[index].unpaired();
        let Some(attempt) = self.unpair[index].as_mut() else {
            return;
        };
        match &mut attempt.stage {
            UnpairStage::Queued { detached } => *detached = true,
            UnpairStage::WaitForDetach { .. } | UnpairStage::Verify => {
                if let Some(query) = self.query.as_mut().filter(|query| {
                    query.purpose
                        == (QueryPurpose::VerifyUnpair {
                            slot,
                            seq: attempt.send.seq,
                        })
                }) {
                    query.purpose = QueryPurpose::Discard;
                }
                self.unpair[index] = None;
                self.unpair_notices[index] = Some(PairingNotice::Unpaired);
                self.unpair_succeeded();
            }
            UnpairStage::Cancelled => {}
        }
    }

    fn unpair_succeeded(&mut self) {
        self.notice = Some(PairingNotice::Unpaired);
        match self.state {
            PairingState::Full => self.state = PairingState::Opening,
            PairingState::Open => self.refresh = true,
            _ => {}
        }
    }

    fn send_outcome(
        &mut self,
        send: PairingSend,
        outcome: SendOutcome,
        output: &mut Vec<PairingOutput>,
    ) {
        if let Some(query) = self.query.as_mut().filter(|query| query.send == send) {
            if query.sent {
                return;
            }
            if outcome != SendOutcome::Sent {
                self.finish_query(None, output);
            } else {
                query.sent = true;
                query.deadline = self.now_ms.saturating_add(self.config.reply_ms);
                if let Some(status) = query.early_reply.take() {
                    self.finish_query(Some(status), output);
                }
            }
            return;
        }
        if let Some(admission) = self.admission_send.take_if(|pending| pending.send == send) {
            if send.id == CommandId::Dc03a && outcome == SendOutcome::Sent {
                for (index, selected) in send.slots.into_iter().enumerate() {
                    if selected {
                        let slot = &self.slots[index];
                        if slot.rev == admission.revisions[index] && !slot.recorded {
                            self.open_slots[index] = send.admission[index];
                        } else if slot.connected_conn.is_some() {
                            self.just_paired[index] = true;
                        }
                    }
                }
            }
            match (send.id, self.state, outcome) {
                (CommandId::Dc03a, PairingState::Opening, SendOutcome::Sent) => {
                    self.open_deadline = Some(
                        self.now_ms
                            .saturating_add(self.config.open_max_s.saturating_mul(1_000)),
                    );
                    self.state = PairingState::Open;
                }
                (CommandId::Dc03a, PairingState::Opening, _) => {
                    self.notice = Some(PairingNotice::OpenFailed);
                    self.finish_admission(PairingState::Closed);
                }
                (CommandId::Dc03a, PairingState::Closing, SendOutcome::Sent) => {}
                (CommandId::Dc03a, PairingState::Closing, _) if self.open_deadline.is_none() => {
                    self.finish_admission(PairingState::Closed);
                }
                (CommandId::Dc03c, PairingState::Closing, _) => {
                    if outcome == SendOutcome::Dropped(DropReason::SlotChanged)
                        && self.close_remaining_slots(&admission, output)
                    {
                        return;
                    }
                    if outcome != SendOutcome::Sent {
                        self.notice = Some(PairingNotice::CloseFailed);
                    }
                    self.finish_admission(PairingState::Closed);
                }
                _ => {}
            }
            return;
        }
        let Some(index) = send.slot.map(Slot::index) else {
            return;
        };
        let Some(attempt) = self.unpair[index]
            .as_mut()
            .filter(|attempt| attempt.send == send)
        else {
            return;
        };
        let detached = match attempt.stage {
            UnpairStage::Queued { detached } => detached,
            UnpairStage::Cancelled => {
                if outcome == SendOutcome::Sent {
                    output.push(PairingOutput::UserUnpaired {
                        slot: attempt.slot,
                        conn: attempt.conn,
                    });
                }
                self.unpair[index] = None;
                return;
            }
            _ => return,
        };
        match outcome {
            SendOutcome::Sent => {
                output.push(PairingOutput::UserUnpaired {
                    slot: attempt.slot,
                    conn: attempt.conn,
                });
                if detached {
                    self.unpair[index] = None;
                    self.unpair_notices[index] = Some(PairingNotice::Unpaired);
                    self.unpair_succeeded();
                } else {
                    attempt.stage = UnpairStage::WaitForDetach {
                        deadline: self.now_ms.saturating_add(self.config.unpair_wait_ms),
                    };
                }
            }
            SendOutcome::Dropped(DropReason::SlotChanged) => {
                self.unpair[index] = None;
                self.unpair_notices[index] = Some(PairingNotice::TrackerChanged);
                self.notice = Some(PairingNotice::TrackerChanged);
            }
            _ => {
                self.unpair[index] = None;
                self.unpair_notices[index] = Some(PairingNotice::UnpairFailed);
                self.notice = Some(PairingNotice::UnpairFailed);
            }
        }
    }

    fn close_remaining_slots(
        &mut self,
        admission: &AdmissionSend,
        output: &mut Vec<PairingOutput>,
    ) -> bool {
        let mut remaining = admission.send.admission;
        for (index, evidence) in remaining.iter_mut().enumerate() {
            if evidence.is_none() {
                continue;
            }
            let slot = &self.slots[index];
            if slot.recorded {
                *evidence = None;
            } else if slot.rev != admission.revisions[index] {
                // New revision, but no occupied record to explain the change.
                return false;
            }
        }
        // Every retry removes at least one now-occupied slot and preserves the
        // verified empty evidence of the unchanged slots.
        if remaining == admission.send.admission {
            return false;
        }
        if remaining.iter().any(Option::is_some) {
            self.emit_admission(CommandId::Dc03c, remaining, output);
        } else {
            self.finish_admission(PairingState::Closed);
        }
        true
    }

    fn emit_admission(
        &mut self,
        id: CommandId,
        slots: SlotObservations,
        output: &mut Vec<PairingOutput>,
    ) {
        let send = self.emit(id, slots, None, output);
        self.admission_send = Some(AdmissionSend {
            send,
            revisions: self.slot_revisions(),
        });
    }

    fn emit(
        &mut self,
        id: CommandId,
        admission: SlotObservations,
        target: Option<(Slot, SlotRev)>,
        output: &mut Vec<PairingOutput>,
    ) -> PairingSend {
        self.next_send += 1;
        let slots = target.map_or_else(
            || admission.map(|entry| entry.is_some()),
            |(slot, _)| std::array::from_fn(|index| index == slot.index()),
        );
        let validity = if let Some((_, revision)) = target {
            Some(Validity::Slot(revision))
        } else if matches!(id, CommandId::Dc03a | CommandId::Dc03c) {
            Some(Validity::Slots(std::array::from_fn(|index| {
                slots[index].then_some(self.slots[index].rev)
            })))
        } else {
            None
        };
        let send = PairingSend {
            seq: SendSeq(self.next_send),
            at_ms: self.now_ms,
            id,
            slots,
            slot: target.map(|(slot, _)| slot),
            validity,
            admission,
        };
        output.push(PairingOutput::Send(send));
        send
    }
}
