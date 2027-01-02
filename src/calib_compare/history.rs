//! Folder-local scalar history, independent of AFTER evaluation and selected methods.
use crate::calib_attempt::{AttemptEnd, AttemptTrace};
use crate::calib_flow::CalibrationFlowConfig;
use openut_space::calib::{
    CarryScaleHistory, FigureEightDiagnostics, ScaleHistory, ScaleHistoryCarry, ScaleHistoryEntry,
    ScaleHistoryMapCheck, ScaleHistoryMaps, ScaleHistoryUpdate, ScalePrior, ScalePriorSource,
    scale_history_candidate,
};

#[derive(Clone, Debug)]
pub struct HistoryReport {
    /// Snapshot before this record is inserted, always using the hist-3 rules.
    pub prior: ScalePrior,
    pub update: Option<ScaleHistoryUpdate>,
    pub failure: Option<String>,
    pub recorded_center: Option<f64>,
    pub cleared_before: bool,
    pub scale: Option<f64>,
    pub se: Option<f64>,
    pub adaptive: AdaptiveHistoryReport,
    pub carry: Option<CarryHistoryReport>,
}

#[derive(Clone, Debug)]
pub struct AdaptiveHistoryReport {
    /// CA-16 snapshot before this record is inserted.
    pub prior: ScalePrior,
    pub update: Option<ScaleHistoryUpdate>,
    pub failure: Option<String>,
    pub map_changed: bool,
    /// Recorded evidence only; comparisons never repeat the map-change decision.
    pub map_check: Option<ScaleHistoryMapCheck>,
    /// A recorded return whose earlier history was available in this input folder.
    pub restored_history: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct CarryHistoryReport {
    /// Prior and inherited value before inserting this record.
    pub prior: ScalePrior,
    pub carried: Option<ScaleHistoryCarry>,
}

/// The two comparison methods share the recorded map order but each keeps its own prior.
pub(super) struct MapHistories {
    pub adaptive: ScaleHistory,
    pub carry: Option<CarryScaleHistory>,
    archive: ScaleHistoryMaps<(), (ScaleHistory, Option<CarryScaleHistory>)>,
}

impl MapHistories {
    pub fn new(with_carry: bool) -> Self {
        Self {
            adaptive: ScaleHistory::default(),
            carry: with_carry.then(CarryScaleHistory::default),
            archive: ScaleHistoryMaps::default(),
        }
    }

    pub fn clear_for_setup(&mut self) {
        self.adaptive.clear_for_setup(String::new());
        if let Some(carry) = &mut self.carry {
            carry.clear();
        }
        self.archive.clear();
    }

    pub fn prepare_map_change(
        &mut self,
        trace: &AttemptTrace,
        check: Option<ScaleHistoryMapCheck>,
        cleared_before: bool,
    ) -> bool {
        if let Some(check) = check.filter(|check| check.returned.is_some()) {
            // A recorded map change is only committed on successful completion.
            if trace.end != AttemptEnd::Completed || cleared_before {
                return false;
            }
            let slot = if check.returned == Some(true) {
                check.returned_history_slot.or_else(|| {
                    // A slot-less record can be replayed unambiguously with one archive.
                    (self.archive.entries().len() == 1).then_some(0)
                })
            } else {
                None
            };
            if let Some((adaptive, carry)) =
                self.archive
                    .switch((), (self.adaptive.clone(), self.carry.clone()), slot)
            {
                self.adaptive = adaptive;
                self.carry = carry;
                return true;
            }
        }
        // Older traces keep their original clear behavior, including failed attempts.
        self.adaptive
            .clear_for_map_change(trace.started_at_unix_ms.to_string());
        if !cleared_before && let Some(carry) = &mut self.carry {
            carry.clear();
        }
        false
    }
}

pub(super) fn recorded_map_change(trace: &AttemptTrace) -> (bool, Option<ScaleHistoryMapCheck>) {
    let fit = trace.diagnostics.as_ref().and_then(|d| d.fit.as_ref());
    let check = fit.and_then(|d| d.scale_history_map_check);
    let changed = fit.is_some_and(|d| d.scale_prior_source == Some(ScalePriorSource::MapChanged))
        || check.is_some_and(|check| check.changed);
    (changed, check)
}

pub(super) fn update(
    history: &mut ScaleHistory,
    trace: &AttemptTrace,
    file_name: &str,
    canonical: &CalibrationFlowConfig,
    diagnostics: Option<&FigureEightDiagnostics>,
) -> (Option<ScaleHistoryUpdate>, Option<String>) {
    update_using(trace, file_name, canonical, diagnostics, |entry| {
        history.add_legacy(entry)
    })
}

pub(super) fn update_adaptive(
    history: &mut ScaleHistory,
    trace: &AttemptTrace,
    file_name: &str,
    canonical: &CalibrationFlowConfig,
    diagnostics: Option<&FigureEightDiagnostics>,
) -> (Option<ScaleHistoryUpdate>, Option<String>) {
    update_using(trace, file_name, canonical, diagnostics, |entry| {
        history.add(entry)
    })
}

pub(super) fn update_carry(
    history: &mut CarryScaleHistory,
    trace: &AttemptTrace,
    file_name: &str,
    canonical: &CalibrationFlowConfig,
    diagnostics: Option<&FigureEightDiagnostics>,
) {
    update_using(trace, file_name, canonical, diagnostics, |entry| {
        history.add(entry)
    });
}

fn update_using(
    trace: &AttemptTrace,
    file_name: &str,
    canonical: &CalibrationFlowConfig,
    diagnostics: Option<&FigureEightDiagnostics>,
    add: impl FnOnce(ScaleHistoryEntry) -> ScaleHistoryUpdate,
) -> (Option<ScaleHistoryUpdate>, Option<String>) {
    if trace.end != AttemptEnd::Completed {
        return (None, Some("not_completed".into()));
    }
    let Some(diagnostics) = diagnostics else {
        return (None, Some("replay_failed".into()));
    };
    match scale_history_candidate(&canonical.fit, diagnostics) {
        Ok((scale, se)) => (
            Some(add(ScaleHistoryEntry {
                completed_at: trace.started_at_unix_ms.to_string(),
                attempt: file_name.to_owned(),
                scale,
                se,
                deviation: 0,
            })),
            None,
        ),
        Err(reason) => (Some(ScaleHistoryUpdate::skipped(reason)), None),
    }
}
