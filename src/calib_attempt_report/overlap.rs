//! Replay-only overlap diagnostics. These reports never change a live calibration.

use std::collections::BTreeMap;
use std::io::{self, Write};

use openut_space::calib::{
    FigureEightFit, OverlapError, OverlapMotion, OverlapTransform, TimedSample, compare_transforms,
    evaluate_overlap_with_grip, mean_tracker_position,
};

use crate::calib_attempt::{AttemptEnd, AttemptEvent, AttemptTrace};
use crate::calib_flow::CalibrationAttempt;

/// Evaluates one source stream using both the recorded and replayed transforms.
/// With no `after`, only an explicitly selected reference transform uses attempt samples.
pub fn write_overlap_report(
    out: &mut impl Write,
    source: &AttemptTrace,
    source_replayed: &CalibrationAttempt,
    reference: &AttemptTrace,
    reference_replayed: &CalibrationAttempt,
) -> io::Result<()> {
    writeln!(out, "完了後の重なり（位置のずれ、mm）")?;
    let Some((tracker, controller)) = source_streams(source, source_replayed) else {
        return writeln!(out, "評価できません：使用する組がありません。");
    };
    for (name, trace) in [
        ("保存された変換", reference),
        ("再生した変換", &reference_replayed.trace),
    ] {
        writeln!(out, "{name}")?;
        let Some(fit) = successful_fit(trace) else {
            writeln!(out, "評価できません：評価できる変換がありません。")?;
            continue;
        };
        // An incomplete straight-motion recording has no post-calibration grip
        // evidence; use the reference attempt's recorded lever as specified.
        let grip = source.after.is_none().then_some(fit.lever_arm_m);
        let result = evaluate_overlap_with_grip(&tracker, &controller, transform(fit), grip);
        let evaluation = match result {
            Ok(value) => value,
            Err(error) => {
                writeln!(out, "評価できません：{}。", reason(error))?;
                continue;
            }
        };
        writeln!(
            out,
            "overlap duration_s {:.6} grip_norm_mm {:.6}",
            evaluation.duration.as_secs_f64(),
            evaluation.grip_m.norm() * 1000.0,
        )?;
        for motion in &evaluation.motions {
            let label = match motion.kind {
                OverlapMotion::Stationary => "静止",
                OverlapMotion::Rotation => "回転",
                OverlapMotion::Translation => "移動",
                OverlapMotion::Stopping => "止める",
                OverlapMotion::Other => "その他",
            };
            writeln!(
                out,
                "overlap_motion {label} samples {} duration_s {:.6} median_mm {} p95_mm {} max_mm {}{}",
                motion.count,
                motion.duration.as_secs_f64(),
                millimetres(motion.median_m),
                millimetres(motion.p95_m),
                millimetres(motion.max_m),
                if motion.count == 0 {
                    " reason 見本なし"
                } else {
                    ""
                },
            )?;
        }
        writeln!(
            out,
            "overlap_stops count {} median_max_mm {} max_mm {}{}",
            evaluation.stops.count,
            millimetres(evaluation.stops.median_max_m),
            millimetres(evaluation.stops.max_m),
            if evaluation.stops.count == 0 {
                " reason 停止なし"
            } else {
                ""
            },
        )?;
        match evaluation.translation_correction {
            Ok(value) => writeln!(
                out,
                "translation_correction_add_to_t_steamvr_mm x {:.6} y {:.6} z {:.6} norm {:.6} se_x {:.6} se_y {:.6} se_z {:.6}",
                value.correction_m.x * 1000.0,
                value.correction_m.y * 1000.0,
                value.correction_m.z * 1000.0,
                value.correction_m.norm() * 1000.0,
                value.standard_error_m.x * 1000.0,
                value.standard_error_m.y * 1000.0,
                value.standard_error_m.z * 1000.0,
            )?,
            Err(error) => writeln!(out, "位置の補正 b を算出できません：{}。", reason(error))?,
        }
        match evaluation.static_scale {
            Ok(value) => writeln!(
                out,
                "static_scale rho {:.9} corrected_scale {:.9} u_line {:.9} J {} L_m {:.6} delta_phi_deg {:.6}",
                value.rho,
                value.scale,
                value.uncertainty,
                value.interval_count,
                value.span_m,
                value.orientation_span_rad.to_degrees(),
            )?,
            Err(error) => writeln!(out, "静止点の倍率を算出できません：{}。", reason(error))?,
        }
    }
    Ok(())
}

/// Compares replayed transforms at the second attempt's counted raw-map hand point.
pub fn write_comparison_report(
    out: &mut impl Write,
    first: &CalibrationAttempt,
    second_source: &AttemptTrace,
    second: &CalibrationAttempt,
) -> io::Result<()> {
    writeln!(out, "再生した2つの変換の差")?;
    let Some((first_fit, second_fit)) =
        successful_fit(&first.trace).zip(successful_fit(&second.trace))
    else {
        return writeln!(out, "比較できません：評価できる変換がありません。");
    };
    let Some(diagnostics) = &second.trace.diagnostics else {
        return writeln!(out, "比較できません：八の字の見本がありません。");
    };
    let Some(pair) = diagnostics.pair else {
        return writeln!(out, "比較できません：使用する組がありません。");
    };
    let (tracker, _) = streams(&second_source.events, pair.tracker, pair.controller);
    let times: Vec<_> = diagnostics
        .samples
        .iter()
        .filter(|sample| sample.conditions.counted)
        .map(|sample| sample.at)
        .collect();
    let Some(hand) = mean_tracker_position(&tracker, &times, second_fit.offset_ms) else {
        return writeln!(out, "比較できません：八の字の見本がありません。");
    };
    let Some(difference) = compare_transforms(transform(first_fit), transform(second_fit), hand)
    else {
        return writeln!(out, "比較できません：変換の値が不正です。");
    };
    writeln!(
        out,
        "transform_difference theta_deg {:.9} translation_m x {:.9} y {:.9} z {:.9} delta_scale {:.9} hand_mm {:.9} below_1m_mm {:.9}",
        difference.yaw_rad.to_degrees(),
        difference.translation_m.x,
        difference.translation_m.y,
        difference.translation_m.z,
        difference.scale,
        difference.hand_distance_m * 1000.0,
        difference.below_distance_m * 1000.0,
    )
}

pub(crate) fn successful_fit(trace: &AttemptTrace) -> Option<FigureEightFit> {
    if trace.end != AttemptEnd::Completed {
        return None;
    }
    let diagnostics = trace.diagnostics.as_ref()?;
    if diagnostics.fit_error.is_some() {
        return None;
    }
    diagnostics.fit.as_ref()?.fit
}

fn millimetres(value: Option<f64>) -> String {
    value.map_or_else(
        || "なし".to_owned(),
        |value| format!("{:.6}", value * 1000.0),
    )
}

pub(crate) fn transform(fit: FigureEightFit) -> OverlapTransform {
    OverlapTransform {
        axis_map: fit.axis_map,
        calibration: fit.calibration,
        position_offset_ms: fit.offset_ms,
    }
}

fn source_streams(
    source: &AttemptTrace,
    replayed: &CalibrationAttempt,
) -> Option<(Vec<TimedSample>, Vec<TimedSample>)> {
    if let Some(after) = &source.after {
        return Some(streams(&after.events, after.tracker, after.controller));
    }
    let pair = replayed.trace.diagnostics.as_ref()?.pair?;
    Some(streams(&source.events, pair.tracker, pair.controller))
}

pub(crate) fn streams(
    events: &[AttemptEvent],
    tracker: u32,
    controller: u32,
) -> (Vec<TimedSample>, Vec<TimedSample>) {
    let mut trackers = BTreeMap::new();
    let mut controllers = BTreeMap::new();
    for event in events {
        match *event {
            AttemptEvent::Tracker { device, sample }
            | AttemptEvent::TrackerMotion { device, sample, .. }
                if device == tracker =>
            {
                trackers.insert(sample.at, sample);
            }
            AttemptEvent::Controller { device, sample } if device == controller => {
                controllers.insert(sample.at, sample);
            }
            _ => {}
        }
    }
    (
        trackers.into_values().collect(),
        controllers.into_values().collect(),
    )
}

fn reason(error: OverlapError) -> &'static str {
    match error {
        OverlapError::NoSamples => "対応する見本がありません",
        OverlapError::TooShort => "重ねて持った区間が1秒未満です",
        OverlapError::InvalidTransform => "変換の値が不正です",
        OverlapError::UnobservableTranslation => "向きの変化が不足するか標準誤差が3mmを超えます",
        OverlapError::InsufficientStopIntervals => "静止区間が4つ未満です",
        OverlapError::StopSpanTooSmall => "静止点の間隔が0.3m未満です",
        OverlapError::StopOrientationsTooDifferent => "静止区間の向きの違いが10度を超えます",
        OverlapError::Unsolved => "計算に必要な見本が不足しています",
    }
}
