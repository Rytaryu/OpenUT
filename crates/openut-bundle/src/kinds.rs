//! Ordered loss-kind checks, using only aggregate values and distances.

use std::collections::BTreeMap;
use std::f64::consts::{PI, TAU};

use crate::Column;
use crate::loss::{LossConfig, OtherTrackers};
use crate::report::{Kind, Loss, Runaway, RunawayNearest, WindowValues};
use crate::window::{Sample, distance, median, micros};

pub(crate) struct RunawayCheck {
    pub check: Option<bool>,
    pub reason: Option<&'static str>,
    pub runaway: Option<Runaway>,
    pub nearest: Option<RunawayNearest>,
}

struct Bin<'a> {
    index: i128,
    first: &'a Sample,
    last: &'a Sample,
    displacement: [f64; 3],
    length: f64,
    inlier: Option<f64>,
}

fn norm(value: [f64; 3]) -> f64 {
    value[0].hypot(value[1]).hypot(value[2])
}

fn turn(first: [f64; 3], last: [f64; 3]) -> f64 {
    norm(std::array::from_fn(|axis| {
        let first = first[axis].rem_euclid(TAU);
        let last = last[axis].rem_euclid(TAU);
        (last - first + PI).rem_euclid(TAU) - PI
    }))
    .to_degrees()
}

pub(crate) fn find_runaway(
    samples: &[Sample],
    start_us: i64,
    end_us: i64,
    config: &LossConfig,
    others: &mut Option<&mut dyn OtherTrackers>,
    require_recent: bool,
) -> RunawayCheck {
    let mut groups: BTreeMap<i128, Vec<&Sample>> = BTreeMap::new();
    let bin_us = i128::from(micros(config.runaway_bin_s).max(1));
    let mut missing_position = false;
    let mut has_rotation = false;
    for row in samples
        .iter()
        .filter(|row| row.status == 200 && (start_us..=end_us).contains(&row.time.micros))
    {
        missing_position |= row.position(config.runaway_pose).is_none();
        has_rotation |= row.imu_rot.is_some();
        let relative = i128::from(row.time.micros) - i128::from(start_us);
        let index = relative / bin_us;
        groups.entry(index).or_default().push(row);
        // A row exactly on a boundary is both the previous bin's endpoint
        // and the next bin's starting point; never interpolate over losses.
        if relative > 0 && relative % bin_us == 0 {
            groups.entry(index - 1).or_default().push(row);
        }
    }
    if groups.is_empty() {
        return RunawayCheck {
            check: None,
            reason: Some("tracked rows unavailable"),
            runaway: None,
            nearest: None,
        };
    }
    let bins: Vec<_> = groups
        .into_iter()
        .filter_map(|(index, rows)| {
            let positioned: Vec<_> = rows
                .iter()
                .copied()
                .filter(|row| row.position(config.runaway_pose).is_some())
                .collect();
            let first = *positioned.first()?;
            let last = *positioned.last()?;
            let begin = first.position(config.runaway_pose)?;
            let end = last.position(config.runaway_pose)?;
            let displacement = std::array::from_fn(|axis| end[axis] - begin[axis]);
            let length = norm(displacement);
            if !length.is_finite() || length < config.runaway_min_bin_m {
                return None;
            }
            let inliers: Vec<_> = rows
                .iter()
                .filter_map(|row| row.number(Column::Inlier))
                .collect();
            Some(Bin {
                index,
                first,
                last,
                displacement,
                length,
                inlier: median(&inliers),
            })
        })
        .collect();
    let mut best: Option<Runaway> = None;
    let mut nearest: Option<RunawayNearest> = None;
    let mut unavailable = if missing_position {
        Some("requested pose unavailable")
    } else {
        None
    };
    for (begin, first) in bins.iter().enumerate() {
        if first.inlier.is_none() {
            unavailable = Some("first-bin inlier unavailable");
        }
        let mut path = 0.0;
        let mut min_cos: Option<f64> = None;
        for (offset, last) in bins[begin..].iter().enumerate() {
            if offset > 0 {
                let previous = &bins[begin + offset - 1];
                let cosine = previous
                    .displacement
                    .iter()
                    .zip(last.displacement)
                    .map(|(left, right)| (left / previous.length) * (right / last.length))
                    .sum::<f64>();
                if last.index != previous.index + 1 || cosine < config.runaway_cos {
                    break;
                }
                min_cos = Some(min_cos.map_or(cosine, |value| value.min(cosine)));
            }
            path += last.length;
            if !path.is_finite() {
                break;
            }
            if require_recent && last.last.time.micros <= end_us.saturating_sub(1_000_000) {
                continue;
            }
            let turn_deg = match (first.first.imu_rot, last.last.imu_rot) {
                (Some(first), Some(last)) => Some(turn(first, last)),
                _ => None,
            };
            let net_m = first
                .first
                .position(config.runaway_pose)
                .zip(last.last.position(config.runaway_pose))
                .and_then(|(first, last)| distance(first, last));
            if nearest.as_ref().is_none_or(|previous| {
                path > previous.path_m
                    || (path == previous.path_m && first.first.time.micros < previous.start.micros)
            }) {
                nearest = Some(RunawayNearest {
                    start: first.first.time,
                    end: last.last.time,
                    path_m: path,
                    net_m,
                    first_bin_m: first.length,
                    last_bin_m: last.length,
                    turn_deg,
                    inlier_first: first.inlier,
                    others_checked: others.is_some(),
                    others_max_m: None,
                    bins: offset + 1,
                    min_cos,
                    failed: Vec::new(),
                    unchecked: Vec::new(),
                });
            }
            let Some(inlier_first) = first.inlier.filter(|value| *value >= config.inlier_ok) else {
                continue;
            };
            if path < config.runaway_min_m || last.length < first.length * config.runaway_accel {
                continue;
            }
            if let Some(max_turn) = config.runaway_max_turn_deg {
                if turn_deg.is_some_and(|value| value > max_turn) {
                    continue;
                }
                if has_rotation && turn_deg.is_none() {
                    unavailable = Some("orientation endpoints unavailable");
                    continue;
                }
            }
            let others_max_m = if let Some(source) = others.as_deref_mut() {
                match source.max_displacement(first.first.time, last.last.time, config.runaway_pose)
                {
                    Some(value) if value.is_finite() && value <= config.runaway_others_max_m => {
                        Some(value)
                    }
                    Some(value) if value.is_finite() => continue,
                    _ => {
                        unavailable = Some("other-tracker motion unavailable");
                        continue;
                    }
                }
            } else {
                None
            };
            let Some(net_m) = net_m else {
                unavailable = Some("requested pose unavailable");
                continue;
            };
            let candidate = Runaway {
                start: first.first.time,
                end: last.last.time,
                path_m: path,
                net_m,
                first_bin_m: first.length,
                last_bin_m: last.length,
                turn_deg,
                inlier_first,
                others_checked: others.is_some(),
                others_max_m,
            };
            if best.as_ref().is_none_or(|previous| {
                candidate.path_m > previous.path_m
                    || (candidate.path_m == previous.path_m
                        && candidate.start.micros < previous.start.micros)
            }) {
                best = Some(candidate);
            }
        }
    }
    if let Some(runaway) = best {
        RunawayCheck {
            check: Some(true),
            reason: None,
            runaway: Some(runaway),
            nearest: None,
        }
    } else {
        if let Some(nearest) = &mut nearest {
            if nearest.path_m < config.runaway_min_m {
                nearest.failed.push("b");
            }
            if nearest.last_bin_m < nearest.first_bin_m * config.runaway_accel {
                nearest.failed.push("c");
            }
            if config
                .runaway_max_turn_deg
                .is_some_and(|limit| nearest.turn_deg.is_some_and(|value| value > limit))
            {
                nearest.failed.push("d");
            }
            match nearest.inlier_first {
                Some(value) if value < config.inlier_ok => nearest.failed.push("e"),
                None => nearest.unchecked.push("e"),
                _ => {}
            }
            if let Some(source) = others.as_deref_mut() {
                match source.max_displacement(nearest.start, nearest.end, config.runaway_pose) {
                    Some(value) if value.is_finite() => {
                        nearest.others_max_m = Some(value);
                        if value > config.runaway_others_max_m {
                            nearest.failed.push("f");
                        }
                    }
                    _ => nearest.unchecked.push("f"),
                }
            }
        }
        RunawayCheck {
            check: if unavailable.is_some() {
                None
            } else {
                Some(false)
            },
            reason: unavailable,
            runaway: None,
            nearest,
        }
    }
}

fn value(window: &Option<WindowValues>, column: Column) -> Option<f64> {
    window.as_ref()?.get(column)
}

fn both(values: [Option<bool>; 2]) -> Option<bool> {
    match values {
        [Some(left), Some(right)] => Some(left && right),
        [Some(false), _] | [_, Some(false)] => Some(false),
        _ => None,
    }
}

fn either(left: Option<bool>, right: Option<bool>) -> Option<bool> {
    match (left, right) {
        (Some(true), _) | (_, Some(true)) => Some(true),
        (Some(false), Some(false)) => Some(false),
        _ => None,
    }
}

fn saturation(
    loss: &Loss,
    maxima: &BTreeMap<Column, f64>,
    columns: [Column; 2],
    configured: Option<f64>,
    ratio: f64,
) -> Option<bool> {
    both(columns.map(|column| {
        let maximum = configured.or_else(|| maxima.get(&column).copied())?;
        Some(value(&loss.values.pre, column)? >= maximum * ratio)
    }))
}

fn set_check(loss: &mut Loss, name: &'static str, check: Option<bool>, reason: &'static str) {
    loss.checks.insert(name, check);
    if check.is_none() {
        loss.unchecked.insert(name, reason);
    } else {
        loss.unchecked.remove(name);
    }
}

pub(crate) fn classify(
    loss: &mut Loss,
    maxima: &BTreeMap<Column, f64>,
    config: &LossConfig,
    runaway: RunawayCheck,
    crash_check: Result<bool, &'static str>,
) {
    loss.reason.base_inlier = value(&loss.values.base, Column::Inlier);
    loss.reason.pre_inlier = value(&loss.values.pre, Column::Inlier);
    loss.reason.base_luma =
        [Column::Luma0, Column::Luma1].map(|column| value(&loss.values.base, column));
    loss.reason.pre_luma =
        [Column::Luma0, Column::Luma1].map(|column| value(&loss.values.pre, column));
    let dim = both(std::array::from_fn(|index| {
        Some(loss.reason.pre_luma[index]? <= loss.reason.base_luma[index]? * config.dark_luma_ratio)
    }));
    let saturated = either(
        saturation(
            loss,
            maxima,
            [Column::Gain0, Column::Gain1],
            config.dark_gain_max,
            config.dark_sat_ratio,
        ),
        saturation(
            loss,
            maxima,
            [Column::Exp0, Column::Exp1],
            config.dark_exp_max,
            config.dark_sat_ratio,
        ),
    );
    let dark = match dim {
        Some(false) => Some(false),
        Some(true) => saturated,
        None => None,
    };
    let inliers = both([
        loss.reason
            .base_inlier
            .map(|value| value >= config.inlier_ok),
        loss.reason
            .pre_inlier
            .map(|value| value <= config.inlier_low),
    ]);
    let luma_available = maxima.contains_key(&Column::Luma0) && maxima.contains_key(&Column::Luma1);
    loss.reason.dark_checked = luma_available
        && loss
            .reason
            .base_luma
            .into_iter()
            .chain(loss.reason.pre_luma)
            .all(|value| value.is_some());
    let bright = if luma_available {
        both(std::array::from_fn(|index| {
            Some(
                loss.reason.pre_luma[index]?
                    > loss.reason.base_luma[index]? * config.dark_luma_ratio,
            )
        }))
    } else {
        Some(true)
    };
    let features = both([inliers, bright]);
    let frame_gap = loss
        .reason
        .gap_s
        .map(|gap| gap > config.frame_gap_s)
        .unwrap_or(false);
    let (crash, unchecked) = match crash_check {
        Ok(value) => (Some(value), ""),
        Err(reason) => (None, reason),
    };
    set_check(loss, "crash", crash, unchecked);
    set_check(
        loss,
        "frame_gap",
        Some(frame_gap),
        "timestamp gap unavailable",
    );
    set_check(
        loss,
        "runaway",
        runaway.check,
        runaway.reason.unwrap_or("runaway evidence unavailable"),
    );
    set_check(
        loss,
        "visual_dark",
        dark,
        "luma or camera saturation window unavailable",
    );
    set_check(
        loss,
        "visual_features",
        features,
        "inlier or luma window unavailable",
    );
    loss.kind = if loss.crash.is_some() {
        Kind::Crash
    } else if frame_gap {
        Kind::FrameGap
    } else if runaway.check == Some(true) {
        Kind::Runaway
    } else if dark == Some(true) {
        Kind::VisualDark
    } else if features == Some(true) {
        Kind::VisualFeatures
    } else {
        Kind::Unknown
    };
    loss.runaway = runaway.runaway;
    loss.runaway_nearest = runaway.nearest;
    if loss.kind == Kind::VisualFeatures && config.visual_split {
        let fov = [Column::Fov0, Column::Fov1]
            .map(|column| value(&loss.values.base, column).zip(value(&loss.values.pre, column)));
        let kept =
            both(fov.map(|pair| pair.map(|(base, pre)| pre >= base * config.fov_keep_ratio)));
        let dropped =
            both(fov.map(|pair| pair.map(|(base, pre)| pre <= base * config.fov_drop_ratio)));
        if kept == Some(true) {
            loss.kind = Kind::VisualBlocked;
        } else if dropped == Some(true) {
            loss.kind = Kind::VisualUnmapped;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TimeBase, Timestamp};

    #[test]
    fn nearest_distinguishes_missing_inlier_from_a_failed_threshold() {
        let samples = [(0, 0.0), (500_000, 0.5), (1_000_000, 1.5)].map(|(micros, x)| Sample {
            time: Timestamp {
                base: TimeBase::Relative,
                micros,
            },
            file: 0,
            status: 200,
            numbers: BTreeMap::new(),
            imu_pos: Some([x, 0.0, 0.0]),
            cv_pos: None,
            imu_rot: None,
        });
        let check = find_runaway(
            &samples,
            0,
            1_000_001,
            &LossConfig::default(),
            &mut None,
            true,
        );
        assert_eq!(check.check, None);
        let nearest = check.nearest.unwrap();
        assert_eq!(nearest.unchecked, ["e"]);
        assert!(nearest.failed.is_empty());
        assert_eq!(nearest.inlier_first, None);
        assert!(!nearest.others_checked);
    }
}
