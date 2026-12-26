//! Pre-LE-27 plain report processing from 5485bc64adaadcfb7aac48f843be64f30b36dac8.
//! This test-only reference retains the original passes and aggregation order.
//! Original numerical fields, per-interval arithmetic, and writers are shared.
//! Later optional diagnostics are explicitly absent.

use super::*;
use crate::motion_eval::report::ReadCounts;
use crate::motion_record::Reader;

fn artificial(
    path: &Path,
    length: u64,
    options: &Options,
) -> Result<(BTreeMap<Key, Artificial>, crate::motion_record::ReadStats), ReadError> {
    artificial_replay(path, length, options, None, false, None)
}

fn artificial_replay(
    path: &Path,
    length: u64,
    options: &Options,
    variant: Option<&Variant>,
    together: bool,
    prior: Option<&PriorSnapshot>,
) -> Result<(BTreeMap<Key, Artificial>, crate::motion_record::ReadStats), ReadError> {
    artificial_replay_observed(
        path,
        length,
        options,
        variant,
        together,
        prior,
        &mut |_, _, _, _| {},
    )
}

fn actual(path: &Path, options: &Options) -> Result<BTreeMap<Key, ActualTracker>, ReadError> {
    actual_replay(path, options, None, None).map(|replay| replay.trackers)
}

fn actual_replay(
    path: &Path,
    options: &Options,
    variant: Option<&Variant>,
    prior: Option<&PriorSnapshot>,
) -> Result<ActualReplay, ReadError> {
    actual_replay_observed(path, options, variant, prior, &mut |_| {})
}

fn actual_replay_observed(
    path: &Path,
    options: &Options,
    variant: Option<&Variant>,
    prior: Option<&PriorSnapshot>,
    observe: &mut impl FnMut(Observed<'_>),
) -> Result<ActualReplay, ReadError> {
    let mut context = Context::default();
    let mut estimator = new_estimator(options, variant, prior)?;
    let mut learning = Learning::default();
    let mut parts = options.prior.map(|_| {
        Collector::new(variant.is_some_and(|v| v.method == openut_space::estimate::Method::Ridge))
    });
    let mut reader = Reader::open(path)?;
    let mut trackers: BTreeMap<Key, ActualTracker> = BTreeMap::new();
    for record in reader.by_ref() {
        let record = match record {
            Ok(record) => record,
            Err(ReadError::HeaderMismatch) => break,
            Err(error) => return Err(error),
        };
        learning.origin(record.row.t());
        if let Some(parts) = &mut parts {
            parts.origin(record.row.t());
        }
        let (reset, discarded) = context.before_row_resets(&record, &mut estimator);
        if variant.is_some() {
            learning.before_row(&record.row, reset, &mut estimator);
            if !reset {
                learning.models_discarded(&discarded, record.row.t().unwrap_or(0));
            }
        }
        if let Some(parts) = &mut parts {
            parts.observe(&mut estimator);
        }
        let Row::Pose(pose) = &record.row else {
            observe(Observed {
                record: &record,
                reset,
                context: &context,
                estimator: &estimator,
                pose: None,
            });
            continue;
        };
        let Some(dev) = pose.dev else { continue };
        let key = Key(pose.slot, dev);
        if let Some(parts) = &mut parts {
            parts.tracker(u32::from(dev), key.name());
        }
        let Some(value) = context.convert(pose, record.space.as_deref(), false) else {
            trackers.entry(key).or_default().unusable(pose.t, pose.st);
            observe(Observed {
                record: &record,
                reset,
                context: &context,
                estimator: &estimator,
                pose: None,
            });
            continue;
        };
        let before = estimator.learning_guard_statistics(value.sample.dev);
        let rules_before = estimator.learning_rule_statistics(value.sample.dev);
        let teach = variant.is_none_or(|v| options.long_settings.teaches(v, context.hmd(pose.t)));
        let output = estimator.step_if(value.sample, &context.refs(), teach);
        if let Some(parts) = &mut parts {
            parts.observe(&mut estimator);
        }
        let guarded = LearningGuard::between(
            before,
            estimator.learning_guard_statistics(value.sample.dev),
        );
        if variant.is_some() {
            learning.after_pose(key, &value.sample, &output, &estimator, &context.refs());
        }
        trackers
            .entry(key)
            .or_default()
            .add(&value, &output, &estimator);
        trackers
            .entry(key)
            .or_default()
            .learning_guard
            .add(&guarded);
        if estimator.params().uses_learning_rules() {
            let rules = estimator
                .learning_rule_statistics(value.sample.dev)
                .since(rules_before);
            add_rules(
                &mut trackers.entry(key).or_default().learning_rules,
                Some(rules),
            );
        }
        context.remember(key, value.sample, &output);
        observe(Observed {
            record: &record,
            reset,
            context: &context,
            estimator: &estimator,
            pose: Some((&value, &output)),
        });
    }
    for tracker in trackers.values_mut() {
        tracker.complete();
    }
    Ok(ActualReplay {
        trackers,
        readiness: learning.finish(),
        snapshot: estimator.prior_snapshot(),
        parts: parts.map(|parts| parts.finish(&estimator)),
        stats: reader.stats().clone(),
        fit: None,
    })
}

pub(super) fn evaluate(options: &Options) -> Result<Report, ReadError> {
    evaluate_configured(options, None, false, None).map(|replay| replay.report)
}

fn evaluate_configured(
    options: &Options,
    variant: Option<&Variant>,
    together: bool,
    prior: Option<&PriorSnapshot>,
) -> Result<ConfiguredReplay, ReadError> {
    let mut report = Report {
        recordings: options.paths.len() as u64,
        overrides: options.overrides.clone(),
        selection_recordings_required: 3,
        validation_recordings_required: 2,
        fit: None,
        ..Report::default()
    };
    let mut artificial_all: BTreeMap<(Key, u64), Artificial> = BTreeMap::new();
    let mut actual_all: BTreeMap<Key, ActualTracker> = BTreeMap::new();
    let mut intervals = Vec::new();
    let mut readiness = Vec::new();
    let mut parts = None;
    for path in &options.paths {
        for (index, length) in LENGTHS.into_iter().enumerate() {
            let (trackers, stats) = if variant.is_some() {
                artificial_replay(path, length, options, variant, together, prior)?
            } else {
                artificial(path, length, options)?
            };
            if index == 0 {
                let count: &mut ReadCounts = &mut report.skipped;
                count.malformed_lines += stats.malformed_lines;
                count.unknown_types += stats.unknown_types;
                count.unknown_fields += stats.unknown_fields;
                count.order_late += stats.order_late;
                count.unjoined_segments += stats.unjoined_segments;
                count.unknown_transform_poses += stats.unknown_transform_poses;
            }
            for (key, tracker) in trackers {
                let target = artificial_all
                    .entry((key, length))
                    .or_insert_with(|| Artificial {
                        length,
                        ..Artificial::default()
                    });
                target.rejected.add(&tracker.rejected);
                target.intervals.extend(tracker.intervals);
            }
        }
        let actual = if variant.is_some() {
            let replay = actual_replay(path, options, variant, prior)?;
            readiness.extend(replay.readiness);
            parts = replay.parts;
            replay.trackers
        } else {
            actual(path, options)?
        };
        for (key, tracker) in actual {
            merge_actual(actual_all.entry(key).or_default(), tracker);
        }
    }
    let mut combined_actual = ActualTracker::default();
    for (key, mut tracker) in actual_all {
        tracker.complete();
        report.trackers.insert(key.name(), tracker.report());
        merge_actual(&mut combined_actual, tracker);
    }
    combined_actual.complete();
    report.combined = combined_actual.report();
    let mut combined: BTreeMap<u64, Artificial> = BTreeMap::new();
    for ((key, length), value) in artificial_all {
        for interval in &value.intervals {
            if let Some(details) = &interval.details
                && interval.estimate.count > 0
            {
                intervals.push(details.report(key, interval));
            }
        }
        let name = format!("{:.1}", length as f64 / SECOND as f64);
        report
            .trackers
            .entry(key.name())
            .or_default()
            .artificial
            .insert(name, value.report());
        let target = combined.entry(length).or_insert_with(|| Artificial {
            length,
            ..Artificial::default()
        });
        target.rejected.add(&value.rejected);
        target.intervals.extend(value.intervals);
    }
    for (length, value) in combined {
        report.combined.artificial.insert(
            format!("{:.1}", length as f64 / SECOND as f64),
            value.report(),
        );
    }
    intervals.sort_by(|a, b| {
        (&a.tracker, a.length_us, a.start_us).cmp(&(&b.tracker, b.length_us, b.start_us))
    });
    Ok(ConfiguredReplay {
        report,
        intervals,
        readiness,
        parts,
    })
}
