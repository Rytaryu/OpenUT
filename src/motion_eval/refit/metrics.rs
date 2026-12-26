use std::collections::{BTreeMap, BTreeSet};

use super::{audit::Captured, data};
use crate::motion_eval::comparison::IntervalSample;
use crate::motion_eval::report::Distribution;

pub(crate) struct ScopedInterval {
    pub set: &'static str,
    pub sample: IntervalSample,
}

/// Use complete intervals within each period; after_5m and after_20m are
/// cumulative, capped by the recording's actual end. No coordinates survive.
pub(crate) fn attach(
    mut captured: Captured,
    intervals: &[ScopedInterval],
    skipped: u64,
) -> data::Night {
    captured.night.skipped_intervals = skipped;
    let end = captured.end_us.saturating_sub(captured.origin_us);
    for result in &mut captured.night.refits {
        let Some((_, at, detected)) = captured.requests.iter().find(|(id, _, _)| *id == result.id)
        else {
            continue;
        };
        let at = at.saturating_sub(captured.origin_us);
        let detected = detected.map(|t| t.saturating_sub(captured.origin_us));
        let mut periods = vec![("before", at, detected.unwrap_or(end))];
        if let Some(detected) = detected {
            periods.push((
                "after_5m",
                detected,
                detected.saturating_add(300_000_000).min(end),
            ));
            periods.push((
                "after_20m",
                detected,
                detected.saturating_add(1_200_000_000).min(end),
            ));
        }
        for (period, from, to) in periods {
            let dimensions: BTreeSet<_> = intervals
                .iter()
                .map(|i| (i.set, i.sample.tracker.as_str(), i.sample.length_us))
                .collect();
            let mut grouped: BTreeMap<(&str, &str, u64), Vec<&IntervalSample>> = dimensions
                .into_iter()
                .map(|key| (key, Vec::new()))
                .collect();
            for interval in intervals.iter().filter(|i| {
                i.sample.start_us >= from
                    && i.sample.start_us.saturating_add(i.sample.length_us) <= to
            }) {
                grouped
                    .entry((
                        interval.set,
                        &interval.sample.tracker,
                        interval.sample.length_us,
                    ))
                    .or_default()
                    .push(&interval.sample);
            }
            for ((set, tracker, length), values) in grouped {
                let dist = |f: fn(&IntervalSample) -> f64| {
                    Distribution::from_values(values.iter().map(|v| f(v))).into()
                };
                result.windows.push(data::Window {
                    set: set.into(),
                    period: period.into(),
                    tracker: tracker.into(),
                    from_s: from as f64 / 1e6,
                    to_s: to as f64 / 1e6,
                    length_s: length as f64 / 1e6,
                    intervals: values.len() as u64,
                    estimate_mean_cm: dist(|v| v.estimate.mean_m),
                    estimate_end_cm: dist(|v| v.estimate.end_m),
                    estimate_max_cm: dist(|v| v.estimate.max_m),
                    hold_mean_cm: dist(|v| v.hold.mean_m),
                    hold_end_cm: dist(|v| v.hold.end_m),
                    hold_max_cm: dist(|v| v.hold.max_m),
                });
            }
        }
    }
    captured.night
}

pub(crate) fn append(target: &mut Option<data::Report>, night: data::Night) {
    target
        .get_or_insert_with(data::Report::default)
        .nights
        .push(night);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion_eval::comparison::{Measures, VariantInterval};

    #[test]
    fn cumulative_windows_keep_sets_separate_and_only_take_complete_intervals() {
        let captured = Captured {
            origin_us: 7_000_000,
            end_us: 1_407_000_000,
            requests: vec![(1, 17_000_000, Some(27_000_000))],
            night: data::Night {
                refits: vec![data::Refit {
                    id: 1,
                    ..Default::default()
                }],
                ..Default::default()
            },
        };
        let interval = |set, start_s: u64, error| ScopedInterval {
            set,
            sample: IntervalSample {
                tracker: "B / 2".into(),
                start_us: start_s * 1_000_000,
                length_us: 3_000_000,
                estimate: VariantInterval {
                    mean_m: error,
                    end_m: error * 2.0,
                    max_m: error * 3.0,
                    ..Default::default()
                },
                hold: Measures {
                    mean_m: 0.1,
                    end_m: 0.2,
                    max_m: 0.3,
                },
                ..Default::default()
            },
        };
        let inputs = [
            interval("one", 10, 0.01),
            interval("one", 18, 999.0),
            interval("one", 20, 0.02),
            interval("one", 317, 0.03),
            interval("one", 318, 888.0),
            interval("one", 1217, 0.04),
            interval("one", 1218, 777.0),
            interval("feet", 20, 0.05),
        ];
        let night = attach(captured, &inputs, 7);
        assert_eq!(night.skipped_intervals, 7);
        let window = |period, set| {
            night.refits[0]
                .windows
                .iter()
                .find(|w| w.period == period && w.set == set)
                .unwrap()
        };
        let before = window("before", "one");
        assert_eq!(
            (before.from_s, before.to_s, before.intervals),
            (10.0, 20.0, 1)
        );
        assert_eq!(before.estimate_end_cm.median.0, Some(0.02));
        let five = window("after_5m", "one");
        assert_eq!((five.from_s, five.to_s, five.intervals), (20.0, 320.0, 2));
        assert_eq!(five.estimate_max_cm.max.0, Some(0.09));
        let twenty = window("after_20m", "one");
        assert_eq!(
            (twenty.from_s, twenty.to_s, twenty.intervals),
            (20.0, 1220.0, 4)
        );
        assert_eq!(twenty.estimate_end_cm.max.0, Some(1776.0));
        // 318..321 is outside five minutes but inside the cumulative twenty.
        // 1218..1221 is outside twenty minutes and must never contribute.
        assert_eq!(window("after_5m", "feet").intervals, 1);
        assert_eq!(window("before", "feet").intervals, 0);
        assert_eq!(window("before", "feet").estimate_end_cm.median.0, None);
    }
}
