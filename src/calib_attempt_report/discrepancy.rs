//! Replay-only measurements of independent sources of held-pose disagreement.

use std::collections::BTreeMap;
use std::io::{self, Write};

use openut_space::calib::{
    OverlapTransform, PredictionDiagnostics, PredictionSample, ResidualDiagnostics, TimeSearch,
    TimeSearchReason, TimedSample, estimate_grip_timing, estimate_vr_timing, evaluate_overlap,
    prediction_errors, residual_diagnostics, select_overlap_interval,
};
use openut_space::{AxisMap, Calibration};

use crate::calib_attempt::{AttemptEvent, AttemptTrace};
use crate::calib_flow::CalibrationAttempt;

use super::overlap::{streams, successful_fit, transform};

const SPEED_BINS: [&str; 5] = ["0..0.1", "0.1..0.3", "0.3..0.6", "0.6..1.0", "1.0.."];
const ANGULAR_BINS: [&str; 5] = ["0..30", "30..90", "90..180", "180..360", "360.."];
const ANGLE_BINS: [&str; 4] = ["0..30", "30..60", "60..90", "90.."];
const MISSING_STEAMVR: &str = "記録に SteamVR の中の姿勢がない";
const IDENTITY: OverlapTransform = OverlapTransform {
    axis_map: AxisMap::IDENTITY,
    calibration: Calibration::IDENTITY,
    position_offset_ms: 0,
};

pub(super) fn write_discrepancy_report(
    out: &mut impl Write,
    source: &AttemptTrace,
    source_replayed: &CalibrationAttempt,
    reference: &AttemptTrace,
    reference_replayed: &CalibrationAttempt,
) -> io::Result<()> {
    let Some(after) = &source.after else {
        // Old fixtures and explicit transform comparisons retain their exact output.
        return Ok(());
    };
    writeln!(out, "ずれの切り分け")?;
    let (raw_tracker, raw_controller) = streams(&after.events, after.tracker, after.controller);
    let steamvr = steamvr_streams(&after.events, after.tracker, after.controller);
    let attempt_pair = source_replayed
        .trace
        .diagnostics
        .as_ref()
        .and_then(|value| value.pair);
    let attempt_streams =
        attempt_pair.map(|pair| streams(&source.events, pair.tracker, pair.controller));
    for (name, trace) in [
        ("保存された変換", reference),
        ("再生した変換", &reference_replayed.trace),
    ] {
        writeln!(out, "{name}")?;
        let Some(fit) = successful_fit(trace) else {
            writeln!(out, "評価できません：評価できる変換がありません。")?;
            continue;
        };
        let applied = transform(fit);
        let fit_diagnostics = trace
            .diagnostics
            .as_ref()
            .and_then(|value| value.fit.as_ref());
        let orientation_offset_ms = fit_diagnostics
            .and_then(|value| value.refinement)
            .map(|value| value.orientation_offset_ms);
        if let Some((tracker, controller)) = &attempt_streams {
            let times = source_replayed
                .trace
                .diagnostics
                .as_ref()
                .map(|value| {
                    value
                        .samples
                        .iter()
                        .filter(|sample| sample.conditions.counted)
                        .map(|sample| sample.at)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let result = estimate_grip_timing(tracker, controller, applied, &times);
            write_grip_timing(
                out,
                "figure_eight",
                &result,
                fit.offset_ms,
                orientation_offset_ms,
            )?;
        } else {
            writeln!(out, "grip_timing figure_eight 決まらない（見本がない）")?;
        }
        let interval = match select_overlap_interval(&raw_tracker, &raw_controller, applied) {
            Ok(value) => value,
            Err(_) => {
                writeln!(out, "完了後の評価に使える区間がありません。")?;
                continue;
            }
        };
        let times = &interval.controller_times;
        let grip = estimate_grip_timing(&raw_tracker, &raw_controller, applied, times);
        write_grip_timing(out, "after", &grip, fit.offset_ms, orientation_offset_ms)?;
        if let Some(residuals) = residual_diagnostics(&raw_tracker, &raw_controller, applied, times)
        {
            write_residuals(out, "raw", &residuals, true)?;
        }
        let tilt = fit_diagnostics.and_then(|value| value.tilt_deg);
        let correction = evaluate_overlap(&raw_tracker, &raw_controller, applied)
            .ok()
            .and_then(|value| value.translation_correction.ok());
        if let Some(value) = correction {
            writeln!(
                out,
                "slow_transform correction_add_to_t_mm x {:.6} y {:.6} z {:.6} tilt_deg {}",
                value.correction_m.x * 1000.0,
                value.correction_m.y * 1000.0,
                value.correction_m.z * 1000.0,
                number(tilt)
            )?;
        } else {
            writeln!(
                out,
                "slow_transform correction_add_to_t_mm − tilt_deg {}",
                number(tilt)
            )?;
        }
        if steamvr.zero_tracker.is_empty() || raw_controller.is_empty() {
            writeln!(out, "vr_timing {MISSING_STEAMVR}")?;
            writeln!(out, "prediction_error {MISSING_STEAMVR}")?;
            continue;
        }
        let zero = estimate_vr_timing(&steamvr.zero_tracker, &raw_controller, times, None);
        write_time_search(out, "vr_timing zero position", &zero.position)?;
        write_time_search(out, "vr_timing zero orientation", &zero.orientation)?;
        if let Some(residuals) =
            residual_diagnostics(&steamvr.zero_tracker, &raw_controller, IDENTITY, times)
        {
            write_residuals(out, "steamvr_zero", &residuals, false)?;
        }
        let display_tracker: Vec<_> = steamvr
            .display_tracker
            .iter()
            .map(|value| value.sample)
            .collect();
        let display_controller: Vec<_> = steamvr
            .display_controller
            .iter()
            .map(|value| value.sample)
            .collect();
        if display_tracker.is_empty() || display_controller.is_empty() {
            writeln!(out, "vr_timing display {MISSING_STEAMVR}")?;
        } else {
            let mut display =
                estimate_vr_timing(&display_tracker, &display_controller, times, zero.grip_m);
            if zero.grip_m.is_none() {
                // Display poses must use the grip from the zero-prediction stream.
                display.position = zero.position;
            }
            write_time_search(out, "vr_timing display position", &display.position)?;
            write_time_search(out, "vr_timing display orientation", &display.orientation)?;
            if let Some(residuals) =
                residual_diagnostics(&display_tracker, &display_controller, IDENTITY, times)
            {
                write_residuals(out, "display", &residuals, false)?;
            }
        }
        let tracker_prediction: Vec<_> = steamvr
            .display_tracker
            .iter()
            .copied()
            .filter(|value| value.sample.at >= interval.start && value.sample.at <= interval.end)
            .collect();
        let controller_prediction: Vec<_> = steamvr
            .display_controller
            .iter()
            .copied()
            .filter(|value| value.sample.at >= interval.start && value.sample.at <= interval.end)
            .collect();
        if tracker_prediction.is_empty() && controller_prediction.is_empty() {
            writeln!(out, "prediction_error {MISSING_STEAMVR}")?;
        } else {
            write_prediction(
                out,
                "tracker",
                &prediction_errors(&steamvr.zero_tracker, &tracker_prediction),
            )?;
            write_prediction(
                out,
                "controller",
                &prediction_errors(&raw_controller, &controller_prediction),
            )?;
        }
    }
    Ok(())
}

fn write_grip_timing(
    out: &mut impl Write,
    phase: &str,
    search: &TimeSearch,
    position_offset_ms: i32,
    orientation_offset_ms: Option<i32>,
) -> io::Result<()> {
    let Some(value) = search.estimate else {
        return writeln!(
            out,
            "grip_timing {phase} 決まらない（{}）",
            reason(search.reason)
        );
    };
    write!(
        out,
        "grip_timing {phase} delta_p_ms {position_offset_ms} delta_o_ms {} delta_l_ms {} tracker_orientation_minus_position_ms {} controller_position_minus_orientation_ms {} se_ms {:.6} eta {:.6}",
        orientation_offset_ms.map_or_else(|| "−".to_owned(), |value| value.to_string()),
        value.offset_ms,
        i64::from(position_offset_ms) - i64::from(value.offset_ms),
        orientation_offset_ms.map_or_else(
            || "−".to_owned(),
            |orientation| (i64::from(value.offset_ms) - i64::from(orientation)).to_string()
        ),
        value.standard_error_ms,
        value.eta
    )?;
    writeln!(out)
}

fn write_time_search(out: &mut impl Write, label: &str, search: &TimeSearch) -> io::Result<()> {
    match search.estimate {
        Some(value) => writeln!(
            out,
            "{label} delay_ms {} se_ms {:.6} eta {:.6}",
            value.offset_ms, value.standard_error_ms, value.eta
        ),
        None => writeln!(out, "{label} 決まらない（{}）", reason(search.reason)),
    }
}

fn write_residuals(
    out: &mut impl Write,
    form: &str,
    value: &ResidualDiagnostics,
    include_slow: bool,
) -> io::Result<()> {
    for (label, bin) in SPEED_BINS.iter().zip(&value.speed_bins) {
        writeln!(
            out,
            "residual_bin {form} speed_m_s {label} samples {} median_mm {}",
            bin.sample_count,
            millimetres(bin.median_m)
        )?;
    }
    for (label, bin) in ANGULAR_BINS.iter().zip(&value.angular_speed_bins) {
        writeln!(
            out,
            "residual_bin {form} angular_speed_deg_s {label} samples {} median_mm {}",
            bin.sample_count,
            millimetres(bin.median_m)
        )?;
    }
    if include_slow {
        for (label, bin) in ANGLE_BINS.iter().zip(&value.slow_angle_bins) {
            writeln!(
                out,
                "slow_angle_bin angle_deg {label} samples {} median_mm {} orientation_median_deg {}",
                bin.sample_count,
                millimetres(bin.median_m),
                number(bin.orientation_median_rad.map(f64::to_degrees))
            )?;
        }
        writeln!(
            out,
            "stationary_jitter rms_mm {}（コントローラーのゆれを含む上限のめやす）",
            millimetres(value.stationary_jitter_rms_m)
        )?;
    }
    Ok(())
}

fn write_prediction(
    out: &mut impl Write,
    device: &str,
    value: &PredictionDiagnostics,
) -> io::Result<()> {
    for (label, bin) in SPEED_BINS[2..].iter().zip(&value.speed_bins) {
        writeln!(
            out,
            "prediction_error {device} speed_m_s {label} samples {} median_mm {} baseline_ratio {}",
            bin.sample_count,
            millimetres(bin.median_error),
            number(bin.baseline_ratio)
        )?;
    }
    for (label, bin) in ANGULAR_BINS[2..].iter().zip(&value.angular_speed_bins) {
        writeln!(
            out,
            "prediction_error {device} angular_speed_deg_s {label} samples {} median_deg {} baseline_ratio {}",
            bin.sample_count,
            number(bin.median_error.map(f64::to_degrees)),
            number(bin.baseline_ratio)
        )?;
    }
    Ok(())
}

fn reason(reason: Option<TimeSearchReason>) -> &'static str {
    match reason {
        Some(TimeSearchReason::InsufficientRotation) => "回す動きが足りない",
        Some(TimeSearchReason::InsufficientStationary) => "静止した見本が足りない",
        Some(TimeSearchReason::InsufficientTranslation) => "向きを変えずに動かす動きが足りない",
        Some(TimeSearchReason::Edge) => "範囲の端",
        Some(TimeSearchReason::AbsorbedByGrip) => "時刻のずれが握りのずれに吸収される",
        Some(TimeSearchReason::AbsorbedByConstant) => "時刻のずれが一定のずれに吸収される",
        Some(TimeSearchReason::NoMotion) => "時刻をずらしても差が変わらない",
        Some(TimeSearchReason::Unstable) => "標準誤差が大きいか一部の見本では決まらない",
        Some(TimeSearchReason::NoSamples) | None => "見本がない",
    }
}

fn number(value: Option<f64>) -> String {
    value.map_or_else(|| "−".to_owned(), |value| format!("{value:.6}"))
}

fn millimetres(value: Option<f64>) -> String {
    number(value.map(|value| value * 1000.0))
}

#[derive(Default)]
struct SteamvrStreams {
    zero_tracker: Vec<TimedSample>,
    display_tracker: Vec<PredictionSample>,
    display_controller: Vec<PredictionSample>,
}

fn steamvr_streams(events: &[AttemptEvent], tracker: u32, controller: u32) -> SteamvrStreams {
    let mut zero = BTreeMap::new();
    let mut display_tracker = BTreeMap::new();
    let mut display_controller = BTreeMap::new();
    for event in events {
        match *event {
            AttemptEvent::SteamvrTracker { device, sample, .. } if device == tracker => {
                zero.insert(sample.at, sample);
            }
            AttemptEvent::SteamvrTrackerDisplay {
                device,
                sample,
                horizon_s,
            } if device == tracker => {
                display_tracker.insert(sample.at, PredictionSample { sample, horizon_s });
            }
            AttemptEvent::ControllerDisplay {
                device,
                sample,
                horizon_s,
            } if device == controller => {
                display_controller.insert(sample.at, PredictionSample { sample, horizon_s });
            }
            _ => {}
        }
    }
    SteamvrStreams {
        zero_tracker: zero.into_values().collect(),
        display_tracker: display_tracker.into_values().collect(),
        display_controller: display_controller.into_values().collect(),
    }
}
