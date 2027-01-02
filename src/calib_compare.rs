//! Read-only comparisons using the same replay and overlap calculations as calib-replay.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use openut_space::calib::{
    FigureEightConfig, FigureEightDiagnostics, OverlapTransform, ScaleHistory, ScalePrior,
    ScalePriorSource, TimedSample, evaluate_overlap_batch_on_interval, fit_after_reference,
    select_overlap_interval,
};
use serde::Deserialize;

use crate::calib_attempt::{self, AttemptEnd, AttemptTrace};
use crate::calib_attempt_report::overlap::{streams, successful_fit, transform};
use crate::calib_flow::{CalibrationFlowConfig, replay_attempt};

mod history;
mod report;
mod types;
pub use history::{AdaptiveHistoryReport, CarryHistoryReport, HistoryReport};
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
    compare_directory_with_history_clears(directory, methods, &[], common_overrides)
}

/// Explicit clear points are input record names (or paths to those same files).
pub fn compare_directory_with_history_clears(
    directory: &Path,
    methods: &[Method],
    history_clear_before: &[PathBuf],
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
    let mut clear_names = std::collections::BTreeSet::new();
    for requested in history_clear_before {
        let requested_absolute = fs::canonicalize(requested).ok();
        let Some(path) = paths.iter().find(|path| {
            path.file_name() == Some(requested.as_os_str())
                || *path == requested
                || requested_absolute.as_ref().is_some_and(|requested| {
                    fs::canonicalize(path).ok().as_ref() == Some(requested)
                })
        }) else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        clear_names.insert(path.file_name().unwrap_or_default().to_owned());
    }
    let mut loaded = Vec::new();
    for path in paths {
        let result = calib_attempt::read_bytes(&path).and_then(|bytes| {
            let (trace, _) = calib_attempt::decode_with_refinement_defaults(&bytes)?;
            #[derive(Deserialize, Default)]
            struct RawFit {
                scale_prior_center: Option<f64>,
            }
            #[derive(Deserialize, Default)]
            struct RawConfig {
                #[serde(default)]
                fit: RawFit,
            }
            #[derive(Deserialize)]
            struct Fields {
                synthetic_truth: Option<serde_json::Value>,
                #[serde(default)]
                config: RawConfig,
            }
            let fields = serde_json::from_slice::<Fields>(&bytes)
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
            let truth = fields
                .synthetic_truth
                .map(serde_json::from_value::<SyntheticTruth>)
                .transpose()
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
            if truth.as_ref().is_some_and(|truth| !truth.valid()) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok((trace, truth, fields.config.fit.scale_prior_center))
        });
        loaded.push((path, result));
    }
    // Unreadable records have no start time and follow the valid chronological series.
    loaded.sort_by(|(a, left), (b, right)| {
        left.as_ref()
            .map(|(t, _, _)| t.started_at_unix_ms)
            .unwrap_or(u64::MAX)
            .cmp(
                &right
                    .as_ref()
                    .map(|(t, _, _)| t.started_at_unix_ms)
                    .unwrap_or(u64::MAX),
            )
            .then_with(|| a.file_name().cmp(&b.file_name()))
    });
    let diagnostics_replayed = methods.iter().any(|method| *method != Method::Saved);
    let mut report = ComparisonReport {
        methods: methods.to_vec(),
        records: Vec::new(),
        cells: Vec::new(),
        diagnostics_replayed,
    };
    let mut inputs = Vec::new();
    let mut history = ScaleHistory::default();
    let mut maps = history::MapHistories::new(methods.contains(&Method::HistCarry));
    for (path, result) in loaded {
        let file_name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let cleared_before = clear_names.contains(path.file_name().unwrap_or_default());
        if cleared_before {
            history.clear_for_setup(String::new());
            maps.clear_for_setup();
        }
        let (record, input) = match result {
            Ok((trace, truth, recorded_center)) => {
                let canonical = method_config(&trace, Method::Accel5, &common_overrides, None);
                // Only suspension and count select the prior here, independently of saved settings.
                let prior_config = FigureEightConfig {
                    scale_method: openut_space::calib::ScaleMethod::Staged,
                    fix_scale: false,
                    scale_prior_sd: 0.05,
                    ..FigureEightConfig::default()
                };
                let prior = history.legacy_prior(true, &prior_config);
                let (map_changed, map_check) = history::recorded_map_change(&trace);
                let restored_history =
                    map_changed && maps.prepare_map_change(&trace, map_check, cleared_before);
                let adaptive_prior = maps.adaptive.prior(true, &prior_config);
                let metadata = replay_method(&trace, Method::Accel5, &common_overrides, None);
                let carry = maps.carry.as_mut().map(|history| {
                    let report = CarryHistoryReport {
                        prior: history.prior(true, &prior_config),
                        carried: history.carried(),
                    };
                    history::update_carry(
                        history,
                        &trace,
                        &file_name,
                        &canonical,
                        metadata.1.as_ref(),
                    );
                    report
                });
                let (update, failure) = history::update(
                    &mut history,
                    &trace,
                    &file_name,
                    &canonical,
                    metadata.1.as_ref(),
                );
                let (mut adaptive_update, adaptive_failure) = history::update_adaptive(
                    &mut maps.adaptive,
                    &trace,
                    &file_name,
                    &canonical,
                    metadata.1.as_ref(),
                );
                if let Some(update) = &mut adaptive_update {
                    update.cleared_map_change = map_changed && !restored_history;
                }
                let history_report = HistoryReport {
                    prior,
                    update,
                    failure,
                    recorded_center,
                    cleared_before,
                    scale: metadata.1.as_ref().and_then(|d| d.accel_scale),
                    se: metadata.1.as_ref().and_then(|d| d.scale_se_used),
                    adaptive: AdaptiveHistoryReport {
                        prior: adaptive_prior,
                        update: adaptive_update,
                        failure: adaptive_failure,
                        map_changed,
                        map_check,
                        restored_history,
                    },
                    carry,
                };
                compare_record(
                    file_name,
                    trace,
                    truth,
                    methods,
                    &common_overrides,
                    history_report,
                    metadata,
                )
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
                    history: None,
                    after_reference: None,
                    after_reference_failure: Some("読み込み失敗".into()),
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
    history_report: HistoryReport,
    metadata: (MethodOutcome, Option<FigureEightDiagnostics>),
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
        history: Some(history_report),
        after_reference: None,
        after_reference_failure: None,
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
        record.after_reference_failure = Some("not_completed".into());
        return (record, input);
    }
    let saved = successful_fit(&trace).map(transform);
    for method in methods {
        if *method == Method::Saved {
            record.methods.push(MethodOutcome {
                transform: saved,
                failure: None,
            });
            continue;
        }
        let outcome = if *method == Method::Accel5 {
            metadata.0.clone()
        } else {
            replay_method(
                &trace,
                *method,
                common,
                record.history.as_ref().and_then(|h| match method {
                    Method::Hist => Some(h.adaptive.prior),
                    Method::HistCarry => h.carry.map(|carry| carry.prior),
                    _ => Some(h.prior),
                }),
            )
            .0
        };
        record.methods.push(outcome);
    }
    record.diagnostics = if methods.iter().any(|m| *m != Method::Saved) {
        let (outcome, diagnostics) = metadata;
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
                Ok(interval) => {
                    record.after_reference = Some(fit_after_reference(
                        &tracker,
                        &controller,
                        anchor,
                        &interval,
                    ));
                    record.interval = Some(interval);
                }
                Err(error) => record.exclusion = Some(format!("区間を決められません（{error:?}）")),
            }
        } else {
            record.exclusion = Some("保存された変換とsynthetic_truthがありません".to_owned());
        }
        input.after = Some((tracker, controller));
    } else {
        record.exclusion = Some("afterがありません（変換は別の試行に使います）".to_owned());
    }
    if record.after_reference.is_none() {
        record.after_reference_failure = record.exclusion.clone();
    }
    (record, input)
}

fn method_config(
    trace: &AttemptTrace,
    method: Method,
    common: &impl Fn(&mut CalibrationFlowConfig),
    prior: Option<ScalePrior>,
) -> CalibrationFlowConfig {
    let mut config = trace.config.clone();
    common(&mut config);
    method.configure(&mut config);
    if matches!(method, Method::Hist | Method::HistCarry)
        && let Some(prior) = prior
    {
        config.fit.scale_prior_center = prior.center;
        config.fit.scale_prior_sd = prior.sd;
    }
    if let (Some(width), Some(prior)) = (method.history_sd(), prior) {
        config.fit.scale_prior_center = prior.center;
        config.fit.scale_prior_sd = if prior.source == ScalePriorSource::History {
            width
        } else {
            0.05
        };
    }
    config
}

fn replay_method(
    trace: &AttemptTrace,
    method: Method,
    common: &impl Fn(&mut CalibrationFlowConfig),
    prior: Option<ScalePrior>,
) -> (MethodOutcome, Option<FigureEightDiagnostics>) {
    let mut config = method_config(trace, method, common, prior);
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
