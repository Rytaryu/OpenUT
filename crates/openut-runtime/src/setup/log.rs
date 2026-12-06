//! Privacy-bounded setup diagnostics. Callers provide the only I/O.

use std::fmt;

use super::scan::{AreaQuality, AreaStartTrigger, ScanHeight, TurnDirection};
use super::{
    AreaOutcome, Failure, MapQuality, MapReport, SetupConfig, SetupSendKind, Stage, StartSent,
};
use crate::{SendOutcome, Target};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartProgress {
    MappingResult(SendOutcome),
    PoseMarker(i64),
    MapMarker(MapReport),
    TrackingStarted,
    TrackingReset,
    Settled,
    Missing {
        mapping_result: bool,
        marker: bool,
        settled: bool,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueReason {
    CenterAccepted,
    FirstDirections,
    FirstAreaFinished,
    AllAreasFinished,
    SaveDelay,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TimeoutKind {
    TrackingLost,
    Overall,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveReason {
    MapReport,
    WaitExpired,
    HostChanged,
    AccessLost,
    MissingStartEvidence,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SetupLogKind {
    MapQuality {
        values: [u8; 8],
        used: bool,
    },
    MapQualityJudged {
        result: MapQuality,
        values: Option<[u8; 8]>,
        below_threshold: Option<u8>,
        age_ms: Option<u64>,
    },
    Started(Box<SetupConfig>),
    StageChanged {
        from: Stage,
        to: Stage,
        failure: Option<Failure>,
        cancelled: bool,
        start_sent: StartSent,
        losses: u32,
        recoveries: u32,
        lost_ms: u64,
    },
    StartProgress(StartProgress),
    CenterButton {
        accepted: bool,
        tracked: bool,
        angle_tenths: Option<i32>,
    },
    Queued {
        command: SetupSendKind,
        reason: QueueReason,
    },
    AreaStarted {
        area: u8,
        height: ScanHeight,
        wall: u8,
        turn: Option<TurnDirection>,
        trigger: Option<AreaStartTrigger>,
    },
    TurnKept {
        area: u8,
        candidate: Option<TurnDirection>,
        dwell_ms: u64,
        lost_ms: u64,
    },
    Mark {
        area: u8,
        direction: u8,
        count: u8,
        total: u8,
        elapsed_ms: u64,
    },
    AreaFinished {
        area: u8,
        outcome: AreaOutcome,
        marks: [u8; 4],
        quality: AreaQuality,
        elapsed_ms: u64,
        lost_ms: u64,
        loss_count: u32,
        overspeed_count: u32,
        overspeed_notice_count: u32,
    },
    TrackingLost {
        status: i64,
        stage: Stage,
        area: Option<u8>,
        disarmed: bool,
    },
    TrackingRecovered {
        lost_ms: u64,
    },
    TrackingDisarmed {
        stage: Stage,
        area: Option<u8>,
    },
    Timeout {
        kind: TimeoutKind,
        limit_ms: u64,
        stage: Stage,
        area: Option<u8>,
    },
    UnknownNotice {
        kind: u16,
        digits: u8,
    },
    TrackerStatus {
        own: bool,
        code: crate::TrackerStatusCode,
    },
    SaveResult {
        report: Option<MapReport>,
        reason: SaveReason,
        missing_criteria: [bool; 4],
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct SetupLog {
    pub at_ms: u64,
    pub elapsed_ms: u64,
    pub host: Option<Target>,
    pub kind: SetupLogKind,
}

impl fmt::Display for SetupLog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "setup: at_ms={} elapsed_ms={}",
            self.at_ms, self.elapsed_ms
        )?;
        if let Some(host) = self.host {
            write!(f, " host={} slot={}", host.label.0, host.slot.number())?;
        }
        match &self.kind {
            SetupLogKind::MapQuality { values, used } => {
                write!(f, " map_quality_values={values:?} used={used}")
            }
            SetupLogKind::MapQualityJudged {
                result,
                values,
                below_threshold,
                age_ms,
            } => {
                write!(
                    f,
                    " map_quality={result:?} values={values:?} below_70={below_threshold:?} age_ms={age_ms:?}"
                )
            }
            SetupLogKind::TrackerStatus { own, code } => write!(
                f,
                " tracker_status=p83 subject={} code={}",
                if *own { "self" } else { "other" },
                code.diagnostic(),
            ),
            SetupLogKind::UnknownNotice { kind, digits } => write!(
                f,
                " unknown_notice=p{kind:0width$}",
                width = usize::from((*digits).clamp(2, 3))
            ),
            SetupLogKind::Queued { command, reason } => {
                let command = match command {
                    SetupSendKind::SetCenter => "pMS_SC",
                    SetupSendKind::StartLowScan => "pMS_ILA",
                    SetupSendKind::StartHighScan => "pMS_IHA",
                    SetupSendKind::EndScan => "pMS_ES",
                    SetupSendKind::SaveMap => "ALE",
                    _ => "other",
                };
                write!(f, " queued={command} reason={reason:?}")
            }
            SetupLogKind::AreaStarted {
                area,
                height,
                wall,
                turn,
                trigger,
            } => write!(
                f,
                " AreaStarted area={area} height={height:?} wall={wall} turn={turn:?} trigger={}",
                match trigger {
                    Some(AreaStartTrigger::Facing) => "facing",
                    Some(AreaStartTrigger::Kept) => "kept",
                    None => "other",
                }
            ),
            kind => write!(f, " {kind:?}"),
        }
    }
}

impl super::Setup {
    pub(super) fn log_area_started(&mut self, trigger: Option<AreaStartTrigger>) {
        self.attempt.logged_marks = [0; 4];
        if let Some(scanner) = &self.attempt.scanner
            && let Some(view) = scanner.view()
        {
            self.log(SetupLogKind::AreaStarted {
                area: view.area,
                height: if view.area < 4 {
                    ScanHeight::Low
                } else {
                    ScanHeight::High
                },
                wall: view.area % 4,
                turn: scanner.turn_direction(),
                trigger,
            });
        }
    }

    pub(super) fn log_scan_marks(&mut self, update: super::ScanUpdate) {
        if update.marks_added == 0 {
            return;
        }
        let Some(scanner) = &self.attempt.scanner else {
            return;
        };
        let Some(scan) = scanner.view() else {
            return;
        };
        let elapsed_ms = scanner.metrics().map_or(0, |metrics| metrics.elapsed_ms);
        let mut counts = self.attempt.logged_marks;
        let mut total: u8 = counts.iter().sum();
        let target: u8 = scan.marks.iter().sum();
        while total < target {
            let next = if self.config.scan.progress_mode() == super::scan::ProgressMode::Pose {
                (0..4).find(|&index| counts[index] < scan.marks[index])
            } else {
                let index = usize::from(total % 4);
                (counts[index] < scan.marks[index])
                    .then_some(index)
                    .or_else(|| (0..4).find(|&index| counts[index] < scan.marks[index]))
            };
            let Some(direction) = next else {
                break;
            };
            counts[direction] += 1;
            total += 1;
            self.log(SetupLogKind::Mark {
                area: scan.area,
                direction: direction as u8,
                count: counts[direction],
                total,
                elapsed_ms,
            });
        }
        self.attempt.logged_marks = counts;
    }

    pub(super) fn log_area_finished(
        &mut self,
        scan: super::scan::ScanView,
        update: super::ScanUpdate,
    ) {
        let Some(scanner) = &self.attempt.scanner else {
            return;
        };
        let Some(metrics) = scanner.metrics() else {
            return;
        };
        self.log(SetupLogKind::AreaFinished {
            area: scan.area,
            outcome: scanner.outcomes()[usize::from(scan.area)],
            marks: scan.marks,
            quality: update.area_finished.unwrap_or(AreaQuality::Unknown),
            elapsed_ms: metrics.elapsed_ms,
            lost_ms: metrics.lost_ms,
            loss_count: metrics.loss_count,
            overspeed_count: metrics.overspeed_count,
            overspeed_notice_count: metrics.overspeed_notice_count,
        });
    }

    pub(super) fn log_save(&mut self, reason: SaveReason) {
        let (received, evidence) = self
            .attempt
            .save
            .as_ref()
            .map_or((false, false), |save| save.log_evidence());
        self.log(SetupLogKind::SaveResult {
            report: (reason == SaveReason::MapReport)
                .then_some(self.attempt.last_save_report)
                .flatten(),
            reason,
            missing_criteria: [
                reason == SaveReason::HostChanged,
                reason == SaveReason::AccessLost,
                !received,
                !evidence,
            ],
        });
    }
}
