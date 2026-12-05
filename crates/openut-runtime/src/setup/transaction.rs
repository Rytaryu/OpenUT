//! Correlate setup commands with their send results and subsequent tracker reports.

use openut_core::event::PoseStatus;

use crate::{DropReason, SendOutcome, SendSeq};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MapReport {
    Status(u8),
    HasMap(bool),
}

impl MapReport {
    fn marks_start(self) -> bool {
        matches!(self, Self::Status(2 | 3 | 9 | 10) | Self::HasMap(false))
    }

    fn indicates_incomplete_map(self) -> bool {
        self.marks_start() || self == Self::Status(0)
    }

    fn confirms_save(self) -> bool {
        matches!(self, Self::Status(1 | 4 | 6) | Self::HasMap(true))
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum StartSent {
    #[default]
    NotYet,
    Pending,
    No,
    Maybe,
}

pub(super) struct StartUpdate {
    pub(super) clear_calibration: bool,
    pub(super) stop_reason: Option<DropReason>,
}

#[derive(Clone, Copy)]
pub(super) struct StartProgressView {
    pub(super) mapping_result: bool,
    pub(super) marker: bool,
    pub(super) tracked: bool,
}

pub(super) struct StartAttempt {
    sequences: [SendSeq; 3],
    outcomes: [Option<SendOutcome>; 3],
    deadline_ms: u64,
    sent: StartSent,
    saw_start_marker: bool,
    tracked_since_ms: Option<u64>,
    tracked_after_marker: bool,
}

impl StartAttempt {
    /// Sequences are in command order, with the map-start command last.
    pub(super) fn new(sequences: [SendSeq; 3], deadline_ms: u64) -> Self {
        Self {
            sequences,
            outcomes: [None; 3],
            deadline_ms,
            sent: StartSent::Pending,
            saw_start_marker: false,
            tracked_since_ms: None,
            tracked_after_marker: false,
        }
    }

    pub(super) fn progress(&self) -> StartProgressView {
        StartProgressView {
            mapping_result: self.map_start_may_have_sent(),
            marker: self.saw_start_marker,
            tracked: self.tracked_after_marker,
        }
    }

    pub(super) fn mapping_sequence(&self, seq: SendSeq) -> bool {
        self.sequences[2] == seq
    }

    pub(super) fn sent(&self) -> StartSent {
        self.sent
    }

    pub(super) fn timed_out(&self, at_ms: u64) -> bool {
        at_ms >= self.deadline_ms
    }

    pub(super) fn awaits(&self, seq: SendSeq) -> bool {
        self.sequences
            .iter()
            .zip(self.outcomes)
            .any(|(expected, outcome)| *expected == seq && outcome.is_none())
    }

    /// Return the one-shot calibration invalidation signal for an unresolved start.
    pub(super) fn expire(&mut self, at_ms: u64) -> bool {
        if self.timed_out(at_ms) && self.sent == StartSent::Pending {
            self.sent = StartSent::Maybe;
            return true;
        }
        false
    }

    pub(super) fn note_result(
        &mut self,
        seq: SendSeq,
        outcome: SendOutcome,
    ) -> Option<StartUpdate> {
        let index = self
            .sequences
            .iter()
            .position(|expected| *expected == seq)?;
        if self.outcomes[index].is_some() {
            return None;
        }
        self.outcomes[index] = Some(outcome);

        let clear_calibration = self.sent == StartSent::Pending && may_have_sent(outcome);
        if clear_calibration {
            self.sent = StartSent::Maybe;
        } else if self.sent == StartSent::Pending && self.outcomes.iter().all(Option::is_some) {
            self.sent = StartSent::No;
        }

        let stop_reason = match self.outcomes[2] {
            Some(SendOutcome::Dropped(reason)) => Some(reason),
            _ => None,
        };
        Some(StartUpdate {
            clear_calibration,
            stop_reason,
        })
    }

    pub(super) fn note_pose(&mut self, at_ms: u64, status: PoseStatus) {
        if !self.map_start_may_have_sent() {
            return;
        }
        if status != PoseStatus::Ok {
            self.saw_start_marker = true;
            self.tracked_since_ms = None;
            self.tracked_after_marker = false;
        } else if self.saw_start_marker {
            self.tracked_since_ms.get_or_insert(at_ms);
            self.tracked_after_marker = true;
        }
    }

    pub(super) fn note_map(&mut self, at_ms: u64, report: MapReport, last_pose_tracked: bool) {
        if self.map_start_may_have_sent() && !self.saw_start_marker && report.marks_start() {
            self.saw_start_marker = true;
            self.tracked_since_ms = last_pose_tracked.then_some(at_ms);
        }
    }

    pub(super) fn settled(&self, at_ms: u64, settle_ms: u64) -> bool {
        // A map marker can start the clock from an already tracked pose. The
        // tracked status still has to be confirmed by a pose after that marker.
        self.tracked_after_marker
            && self
                .tracked_since_ms
                .and_then(|since| at_ms.checked_sub(since))
                .is_some_and(|elapsed| elapsed >= settle_ms)
    }

    fn map_start_may_have_sent(&self) -> bool {
        self.outcomes[2].is_some_and(may_have_sent)
    }
}

fn may_have_sent(outcome: SendOutcome) -> bool {
    matches!(outcome, SendOutcome::Sent | SendOutcome::Failed)
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct MapEvidence {
    latest: Option<MapReport>,
}

impl MapEvidence {
    pub(super) fn note(&mut self, report: MapReport) {
        self.latest = Some(report);
    }

    fn can_attribute_save(self) -> bool {
        self.latest.is_some_and(MapReport::indicates_incomplete_map)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SaveDecision {
    AwaitOutcome,
    AwaitReport,
    Unconfirmed,
    Unknown,
    Dropped(DropReason),
    Saved,
    Failed,
}

pub(super) struct SaveAttempt {
    seq: SendSeq,
    deadline_ms: u64,
    evidence: MapEvidence,
    interrupted: bool,
    resolution: SaveDecision,
}

impl SaveAttempt {
    pub(super) fn new(seq: SendSeq, deadline_ms: u64, evidence: MapEvidence) -> Self {
        Self {
            seq,
            deadline_ms,
            evidence,
            interrupted: false,
            resolution: SaveDecision::AwaitOutcome,
        }
    }

    pub(super) fn log_evidence(&self) -> (bool, bool) {
        (
            self.resolution != SaveDecision::AwaitOutcome,
            self.evidence.can_attribute_save(),
        )
    }

    /// The original connection or exclusive access has been lost for this attempt.
    pub(super) fn interrupt(&mut self) {
        self.interrupted = true;
        if self.resolution == SaveDecision::AwaitReport {
            self.resolution = SaveDecision::Unknown;
        }
    }

    pub(super) fn awaits(&self, seq: SendSeq) -> bool {
        seq == self.seq && self.allows_pending()
    }

    pub(super) fn allows_pending(&self) -> bool {
        !self.interrupted && self.resolution == SaveDecision::AwaitOutcome
    }

    pub(super) fn note_result(&mut self, seq: SendSeq, outcome: SendOutcome) -> bool {
        if seq != self.seq || self.resolution != SaveDecision::AwaitOutcome {
            return false;
        }

        self.resolution = match outcome {
            SendOutcome::Dropped(reason) => SaveDecision::Dropped(reason),
            SendOutcome::Sent | SendOutcome::Failed => {
                if !self.interrupted && self.evidence.can_attribute_save() {
                    SaveDecision::AwaitReport
                } else {
                    SaveDecision::Unknown
                }
            }
        };
        true
    }

    pub(super) fn note_map(&mut self, report: MapReport) {
        match self.resolution {
            SaveDecision::AwaitOutcome => self.evidence.note(report),
            SaveDecision::AwaitReport if report.confirms_save() => {
                self.resolution = SaveDecision::Saved;
            }
            SaveDecision::AwaitReport if report == MapReport::Status(5) => {
                self.resolution = SaveDecision::Failed;
            }
            _ => {}
        }
    }

    pub(super) fn decision(&self, at_ms: u64) -> SaveDecision {
        if at_ms >= self.deadline_ms {
            match self.resolution {
                SaveDecision::AwaitOutcome if self.interrupted => return SaveDecision::Unknown,
                SaveDecision::AwaitOutcome | SaveDecision::AwaitReport => {
                    return SaveDecision::Unconfirmed;
                }
                _ => {}
            }
        }
        self.resolution
    }
}
