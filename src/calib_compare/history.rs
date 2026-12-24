//! Folder-local scalar history, independent of AFTER evaluation and selected methods.
use crate::calib_attempt::{AttemptEnd, AttemptTrace};
use crate::calib_flow::CalibrationFlowConfig;
use openut_space::calib::{
    FigureEightDiagnostics, ScaleHistory, ScaleHistoryEntry, ScaleHistoryMapCheck,
    ScaleHistoryUpdate, ScalePrior, ScalePriorSource, scale_history_candidate,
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
    update_using(
        history,
        trace,
        file_name,
        canonical,
        diagnostics,
        ScaleHistory::add_legacy,
    )
}

pub(super) fn update_adaptive(
    history: &mut ScaleHistory,
    trace: &AttemptTrace,
    file_name: &str,
    canonical: &CalibrationFlowConfig,
    diagnostics: Option<&FigureEightDiagnostics>,
) -> (Option<ScaleHistoryUpdate>, Option<String>) {
    update_using(
        history,
        trace,
        file_name,
        canonical,
        diagnostics,
        ScaleHistory::add,
    )
}

fn update_using(
    history: &mut ScaleHistory,
    trace: &AttemptTrace,
    file_name: &str,
    canonical: &CalibrationFlowConfig,
    diagnostics: Option<&FigureEightDiagnostics>,
    add: fn(&mut ScaleHistory, ScaleHistoryEntry) -> ScaleHistoryUpdate,
) -> (Option<ScaleHistoryUpdate>, Option<String>) {
    if trace.end != AttemptEnd::Completed {
        return (None, Some("not_completed".into()));
    }
    let Some(diagnostics) = diagnostics else {
        return (None, Some("replay_failed".into()));
    };
    match scale_history_candidate(&canonical.fit, diagnostics) {
        Ok((scale, se)) => (
            Some(add(
                history,
                ScaleHistoryEntry {
                    completed_at: trace.started_at_unix_ms.to_string(),
                    attempt: file_name.to_owned(),
                    scale,
                    se,
                    deviation: 0,
                },
            )),
            None,
        ),
        Err(reason) => (Some(ScaleHistoryUpdate::skipped(reason)), None),
    }
}
