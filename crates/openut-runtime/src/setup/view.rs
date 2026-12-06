//! Snapshot of setup progress and tracker-map status.

use openut_core::display::{CalibrationView, MapView};
use openut_dongle::record::TrackerLabel;
use openut_space::Quat;

use super::scan::{Aim, AreaQuality, ScanHeight, ScanHint, Scanner};
use super::{Failure, Setup, Stage, StartSent};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Saving {
    Saving,
    Saved,
    Unconfirmed,
    Unknown,
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetupHint {
    TrackingLost,
    MoveSlowly,
    HoldLevel,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AreaOutcome {
    #[default]
    Todo,
    Done,
    TimedOut,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SetupArea {
    pub index: u8,
    pub height: ScanHeight,
    pub wall: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MapQuality {
    Pass,
    Low,
    Missing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SetupResult {
    pub areas: [AreaQuality; 8],
    pub overall: AreaQuality,
    pub map_quality: MapQuality,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SetupLost {
    pub elapsed_s: u64,
    pub remaining_s: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SetupView {
    pub stage: Stage,
    pub step: u8,
    pub host: Option<TrackerLabel>,
    pub identify_blinking: bool,
    pub level_ok: bool,
    pub area: Option<SetupArea>,
    pub areas: [AreaOutcome; 8],
    pub marks: [u8; 4],
    pub armed: bool,
    pub area_done: bool,
    pub next_area_started: bool,
    pub aim: Option<Aim>,
    pub orientation: Option<Quat>,
    pub hint: Option<SetupHint>,
    pub lost: Option<SetupLost>,
    pub progress: f64,
    pub elapsed_s: u64,
    pub result: Option<SetupResult>,
    pub saving: Option<Saving>,
    pub failure: Option<Failure>,
    pub start_sent: StartSent,
    pub can_cancel: bool,
    pub cancelled: bool,
}

impl Setup {
    pub fn view(&self) -> SetupView {
        let attempt = &self.attempt;
        let scan = attempt.scanner.as_ref().and_then(Scanner::view);
        let results = attempt.scanner.as_ref().map_or([None; 8], Scanner::results);
        let areas = attempt
            .scanner
            .as_ref()
            .map_or([AreaOutcome::Todo; 8], Scanner::outcomes);
        let area = scan.map(|view| SetupArea {
            index: view.area,
            height: if view.area < 4 {
                ScanHeight::Low
            } else {
                ScanHeight::High
            },
            wall: view.area % 4,
        });
        let marks = scan.map_or([0; 4], |view| view.marks);
        let completed_marks: u64 = attempt
            .marks_by_finished_area
            .iter()
            .map(|count| u64::from(*count))
            .sum();
        let current_marks = scan
            .filter(|view| !view.area_done)
            .map_or(0, |_| marks.iter().map(|count| u64::from(*count)).sum());
        let level_ok = self
            .host_orientation()
            .is_some_and(|orientation| self.config.scan.level_ok(orientation));
        let tracking_lost = self.loss_stage() && attempt.lost_since_ms.is_some();
        let hint = if tracking_lost {
            Some(SetupHint::TrackingLost)
        } else {
            match scan.and_then(|view| view.hint) {
                Some(ScanHint::TrackingLost) => Some(SetupHint::TrackingLost),
                Some(ScanHint::MoveSlowly) => Some(SetupHint::MoveSlowly),
                None if attempt.stage == Stage::Center && !level_ok => Some(SetupHint::HoldLevel),
                None => None,
            }
        };
        let result = if attempt.stage.step() == 6 && attempt.stage != Stage::Refining {
            let quality = std::array::from_fn(|index| {
                if areas[index] == AreaOutcome::TimedOut {
                    AreaQuality::Poor
                } else {
                    results[index].unwrap_or(AreaQuality::Unknown)
                }
            });
            quality.into_iter().max().map(|overall| SetupResult {
                areas: quality,
                overall,
                map_quality: attempt.map_quality_result.unwrap_or(MapQuality::Missing),
            })
        } else {
            None
        };
        SetupView {
            stage: attempt.stage,
            step: attempt.stage.step(),
            host: attempt.host.map(|host| host.target.label),
            identify_blinking: !attempt.stopped() && attempt.stage == Stage::Identify,
            level_ok,
            area,
            areas,
            marks,
            armed: scan.is_some_and(|view| view.armed),
            area_done: scan.is_some_and(|view| view.area_done),
            next_area_started: attempt.next_area_started,
            aim: scan.and_then(|view| view.aim),
            orientation: scan.and_then(|view| view.orientation),
            hint,
            lost: if !attempt.stopped() && self.loss_stage() {
                attempt.lost_since_ms.and_then(|since| {
                    let elapsed = self.now_ms.saturating_sub(since);
                    (elapsed >= self.config.lost_show_ms).then_some(SetupLost {
                        elapsed_s: elapsed / 1_000,
                        remaining_s: self
                            .config
                            .lost_max_ms
                            .saturating_sub(elapsed)
                            .div_ceil(1_000),
                    })
                })
            } else {
                None
            },
            progress: if attempt.stage.step() == 6 {
                1.0
            } else {
                (completed_marks + current_marks) as f64 / 64.0
            },
            elapsed_s: if attempt.stage == Stage::Idle {
                0
            } else {
                self.now_ms.saturating_sub(attempt.begun_ms) / 1_000
            },
            result,
            saving: attempt.saving,
            failure: attempt.failure,
            start_sent: attempt.start_sent(),
            can_cancel: !attempt.stopped()
                && (attempt.stage.creating()
                    || matches!(attempt.stage, Stage::Identify | Stage::SaveUnconfirmed)),
            cancelled: attempt.cancelled,
        }
    }

    /// Applies setup-owned statuses on top of the caller's current host map and file status.
    pub fn display(
        &self,
        map: MapView,
        calibration: CalibrationView,
    ) -> (MapView, CalibrationView) {
        let attempt = &self.attempt;
        if !attempt.stopped() && (attempt.stage.creating() || attempt.stage == Stage::Saving) {
            return (MapView::Creating, CalibrationView::NeedsMap);
        }
        if attempt.stage == Stage::SaveUnconfirmed && !attempt.stopped() {
            return (MapView::Unconfirmed, CalibrationView::Needed);
        }
        if attempt.stopped() {
            match attempt.start_sent() {
                StartSent::Maybe => return (MapView::Needed, CalibrationView::NeedsMap),
                StartSent::Pending => return (MapView::Unconfirmed, CalibrationView::Unknown),
                StartSent::NotYet | StartSent::No => {}
            }
        }
        if map == MapView::Needed {
            (map, CalibrationView::NeedsMap)
        } else {
            (map, calibration)
        }
    }
}
