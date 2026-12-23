//! Folder-local scalar history, independent of AFTER evaluation and selected methods.
use crate::calib_attempt::{AttemptEnd, AttemptTrace};
use crate::calib_flow::CalibrationFlowConfig;
use openut_space::calib::{
    FigureEightDiagnostics, ScaleHistory, ScaleHistoryEntry, ScaleHistoryUpdate, ScalePrior,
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
}

pub(super) fn update(
    history: &mut ScaleHistory,
    trace: &AttemptTrace,
    file_name: &str,
    canonical: &CalibrationFlowConfig,
    diagnostics: Option<&FigureEightDiagnostics>,
) -> (Option<ScaleHistoryUpdate>, Option<String>) {
    if trace.end != AttemptEnd::Completed {
        return (None, Some("not_completed".into()));
    }
    let Some(diagnostics) = diagnostics else {
        return (None, Some("replay_failed".into()));
    };
    match scale_history_candidate(&canonical.fit, diagnostics) {
        Ok((scale, se)) => (
            Some(history.add_legacy(ScaleHistoryEntry {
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
