//! Read-only comparisons using the same replay and overlap calculations as calib-replay.

use std::fs;
use std::io;
use std::path::Path;

use openut_space::calib::{
    FigureEightConfig, FigureEightDiagnostics, OverlapTransform, TimedSample,
    evaluate_overlap_batch_on_interval, select_overlap_interval,
};
use serde::Deserialize;

use crate::calib_attempt::{self, AttemptEnd, AttemptTrace};
use crate::calib_attempt_report::overlap::{streams, successful_fit, transform};
use crate::calib_flow::{CalibrationFlowConfig, replay_attempt};

mod report;
mod types;
pub use types::{
    ComparisonReport, EvaluationCell, Method, MethodOutcome, RecordReport, SyntheticTruth,
};

struct RecordInput {
    after: Option<(Vec<TimedSample>, Vec<TimedSample>)>,
}

/// Reads each JSON file once, then replays without hardware, UI, or output-file writes.
/// Public values retain full precision; rounding is confined to write_markdown.
pub fn compare_directory(
    directory: &Path,
    methods: &[Method],
    common_overrides: impl Fn(&mut CalibrationFlowConfig),
) -> io::Result<ComparisonReport> {
    if methods.is_empty()
        || methods
            .iter()
            .enumerate()
            .any(|(i, method)| methods[..i].contains(method))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut paths = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_file() && entry.path().extension().is_some_and(|ext| ext == "json")
        {
            paths.push(entry.path());
        }
    }
    paths.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    let diagnostics_replayed = methods.iter().any(|method| *method != Method::Saved);
    let mut report = ComparisonReport {
        methods: methods.to_vec(),
        records: Vec::new(),
        cells: Vec::new(),
        diagnostics_replayed,
    };
    let mut inputs = Vec::new();
    for path in paths {
        let file_name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let loaded = calib_attempt::read_bytes(&path).and_then(|bytes| {
            let (trace, _) = calib_attempt::decode_with_refinement_defaults(&bytes)?;
            #[derive(Deserialize)]
            struct TruthField {
                synthetic_truth: Option<serde_json::Value>,
            }
            let truth = serde_json::from_slice::<TruthField>(&bytes)
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?
                .synthetic_truth
                .map(serde_json::from_value::<SyntheticTruth>)
                .transpose()
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
            if truth.as_ref().is_some_and(|truth| !truth.valid()) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok((trace, truth))
        });
        let (record, input) = match loaded {
            Ok((trace, truth)) => {
                compare_record(file_name, trace, truth, methods, &common_overrides)
            }
            Err(error) => (
                RecordReport {
                    file_name,
                    exclusion: Some(format!("読み込み失敗（{}）", error.kind())),
                    diagnostics: None,
                    diagnostic_failure: None,
                    interval: None,
                    methods: methods
                        .iter()
                        .map(|_| MethodOutcome {
                            transform: None,
                            failure: None,
                        })
                        .collect(),
                    synthetic_truth: None,
                    completed: false,
                },
                RecordInput { after: None },
            ),
        };
        report.records.push(record);
        inputs.push(input);
    }
    for (source, record) in report.records.iter().enumerate() {
        if !record.completed {
            continue;
        }
        let available: Vec<_> = record
            .methods
            .iter()
            .enumerate()
            .filter_map(|(m, outcome)| outcome.transform.map(|t| (m, t)))
            .collect();
        if available.is_empty() {
            continue;
        }
        let transforms: Vec<_> = available.iter().map(|(_, t)| *t).collect();
        for (target, other) in report.records.iter().enumerate() {
            if !other.completed
                || (source != target
                    && record.synthetic_truth.is_some()
                    && other.synthetic_truth.is_some())
            {
                continue;
            }
            let Some(interval) = &other.interval else {
                continue;
            };
            let Some((tracker, controller)) = &inputs[target].after else {
                continue;
            };
            let mut cell = EvaluationCell {
                source,
                target,
                controller_times: Vec::new(),
                statistics: vec![None; methods.len()],
                failure: None,
            };
            match evaluate_overlap_batch_on_interval(tracker, controller, interval, &transforms) {
                Ok(batch) => {
                    cell.controller_times = batch.controller_times;
                    for ((method, _), statistics) in available.iter().zip(batch.statistics) {
                        cell.statistics[*method] = Some(statistics);
                    }
                }
                Err(error) => cell.failure = Some(format!("{error:?}")),
            }
            report.cells.push(cell);
        }
    }
    Ok(report)
}

fn compare_record(
    file_name: String,
    trace: AttemptTrace,
    truth: Option<SyntheticTruth>,
    methods: &[Method],
    common: &impl Fn(&mut CalibrationFlowConfig),
) -> (RecordReport, RecordInput) {
    let completed = trace.end == AttemptEnd::Completed;
    let mut record = RecordReport {
        file_name,
        exclusion: None,
        diagnostics: None,
        diagnostic_failure: None,
        interval: None,
        methods: Vec::new(),
        synthetic_truth: truth,
        completed,
    };
    let mut input = RecordInput { after: None };
    if !completed {
        record.exclusion = Some(format!("未完了（{}）", end_reason(trace.end)));
        record.methods = methods
            .iter()
            .map(|_| MethodOutcome {
                transform: None,
                failure: None,
            })
            .collect();
        return (record, input);
    }
    let saved = successful_fit(&trace).map(transform);
    let mut metadata = None;
    for method in methods {
        if *method == Method::Saved {
            record.methods.push(MethodOutcome {
                transform: saved,
                failure: None,
            });
            continue;
        }
        let (outcome, diagnostics) = replay_method(&trace, *method, common);
        if *method == Method::Accel5 {
            metadata = Some((outcome.clone(), diagnostics));
        }
        record.methods.push(outcome);
    }
    record.diagnostics = if methods.iter().any(|m| *m != Method::Saved) {
        let (outcome, diagnostics) =
            metadata.unwrap_or_else(|| replay_method(&trace, Method::Accel5, common));
        record.diagnostic_failure = outcome.failure;
        outcome.transform.and(diagnostics)
    } else {
        trace.diagnostics.as_ref().and_then(|d| d.fit.clone())
    };
    if let Some(after) = &trace.after {
        let (tracker, controller) = streams(&after.events, after.tracker, after.controller);
        if let Some(anchor) = saved.or_else(|| {
            record
                .synthetic_truth
                .as_ref()
                .map(SyntheticTruth::transform)
        }) {
            match select_overlap_interval(&tracker, &controller, anchor) {
                Ok(interval) => record.interval = Some(interval),
                Err(error) => record.exclusion = Some(format!("区間を決められません（{error:?}）")),
            }
        } else {
            record.exclusion = Some("保存された変換とsynthetic_truthがありません".to_owned());
        }
        input.after = Some((tracker, controller));
    } else {
        record.exclusion = Some("afterがありません（変換は別の試行に使います）".to_owned());
    }
    (record, input)
}

fn replay_method(
    trace: &AttemptTrace,
    method: Method,
    common: &impl Fn(&mut CalibrationFlowConfig),
) -> (MethodOutcome, Option<FigureEightDiagnostics>) {
    let mut config = trace.config.clone();
    common(&mut config);
    method.configure(&mut config);
    if !config.fit.valid_acceleration_settings() {
        return (
            MethodOutcome {
                transform: None,
                failure: Some("再生の設定が不正です".to_owned()),
            },
            None,
        );
    }
    if config.fit.scale_jackknife_blocks < 2 {
        config.fit.scale_jackknife_blocks = FigureEightConfig::default().scale_jackknife_blocks;
    }
    let Some(attempt) = replay_attempt(trace, config) else {
        return (
            MethodOutcome {
                transform: None,
                failure: Some("再生できません".to_owned()),
            },
            None,
        );
    };
    let diagnostics = attempt
        .trace
        .diagnostics
        .as_ref()
        .and_then(|d| d.fit.clone());
    let fitted = if method == Method::Scale1 {
        stage1_transform(&attempt.trace)
    } else {
        successful_fit(&attempt.trace).map(transform)
    };
    let failure = fitted.is_none().then(|| end_reason(attempt.trace.end));
    (
        MethodOutcome {
            transform: fitted,
            failure,
        },
        diagnostics,
    )
}

fn stage1_transform(trace: &AttemptTrace) -> Option<OverlapTransform> {
    let diagnostics = trace.diagnostics.as_ref()?;
    // A rejected first-stage fit also has stage1 diagnostics. Only a completed
    // attempt or an actually applied T1 proves that its quality check passed.
    if diagnostics.stage1_applied_at.is_none()
        && (trace.end != AttemptEnd::Completed || diagnostics.fit_error.is_some())
    {
        return None;
    }
    diagnostics
        .fit
        .as_ref()?
        .stage1
        .map(|first| transform(first.fit))
}

fn end_reason(end: AttemptEnd) -> String {
    match end {
        AttemptEnd::Completed => "変換がありません".to_owned(),
        AttemptEnd::Incomplete => "Incomplete".to_owned(),
        AttemptEnd::Cancelled => "Cancelled".to_owned(),
        AttemptEnd::Failed(failure) => format!("{failure:?}"),
    }
}

#[cfg(test)]
mod tests;
