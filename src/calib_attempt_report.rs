//! Shared text for live and replayed calibration attempts.

use std::io::{self, Write};
use std::time::Duration;

use openut_space::calib::{
    AccelFallback, FitError, MotionComparison, MotionDiagnostics, MotionFit, ScaleEstimator,
    ScaleHistorySkip, ScaleMethod, ScaleMode, ScalePriorSource, Stage2Reference,
    scale_history_candidate,
};

use crate::calib_attempt::AttemptEnd;
use crate::calib_flow::{CalibrationAttempt, CalibrationFailure};
use crate::steamvr::client::{PoseDiagnostics, TrackedDeviceClass};

mod discrepancy;
pub(crate) mod overlap;
pub use overlap::write_comparison_report;

/// Adds replay-only cause separation after the unchanged overlap report.
pub fn write_overlap_report(
    out: &mut impl Write,
    source: &crate::calib_attempt::AttemptTrace,
    source_replayed: &CalibrationAttempt,
    reference: &crate::calib_attempt::AttemptTrace,
    reference_replayed: &CalibrationAttempt,
) -> io::Result<()> {
    overlap::write_overlap_report(out, source, source_replayed, reference, reference_replayed)?;
    discrepancy::write_discrepancy_report(
        out,
        source,
        source_replayed,
        reference,
        reference_replayed,
    )
}

/// Writes only the attempt outcome, device indices, and numeric diagnostics.
pub fn write_report(out: &mut impl Write, attempt: &CalibrationAttempt) -> io::Result<()> {
    write_summary_inner(out, attempt, true)?;
    write_scale_history_report(out, attempt)?;
    if attempt.trace.after.is_none() {
        writeln!(out, "完了後の記録がありません。")?;
    }
    let Some(diagnostics) = &attempt.trace.diagnostics else {
        return Ok(());
    };
    for sample in &diagnostics.samples {
        let conditions = sample.conditions;
        writeln!(
            out,
            "見本 {:.6} 秒　C1={} C2={} C3={} C4={}　数に入れた={}",
            sample.at.as_secs_f64(),
            u8::from(conditions.c1),
            u8::from(conditions.c2),
            u8::from(conditions.c3),
            u8::from(conditions.c4),
            u8::from(conditions.counted),
        )?;
    }
    Ok(())
}

fn write_scale_history_report(
    out: &mut impl Write,
    attempt: &CalibrationAttempt,
) -> io::Result<()> {
    let config = &attempt.trace.config.fit;
    let Some(diagnostics) = attempt
        .trace
        .diagnostics
        .as_ref()
        .and_then(|diagnostics| diagnostics.fit.as_ref())
    else {
        return Ok(());
    };
    writeln!(
        out,
        "scale_prior center {:.6} sd {:.6} source {} history_count {}",
        config.scale_prior_center,
        config.scale_prior_sd,
        diagnostics
            .scale_prior_source
            .map_or("disabled", scale_prior_source_name),
        diagnostics.scale_history_count.unwrap_or(0),
    )?;
    if let Some(check) = diagnostics.scale_history_map_check {
        let reason = match check.reason {
            Some(openut_space::calib::ScaleHistoryMapReason::AxisMap) => "axis_map",
            Some(openut_space::calib::ScaleHistoryMapReason::Distance) => "distance",
            None => "null",
        };
        let distance = check
            .hand_distance_m
            .map_or_else(|| "null".to_owned(), |v| format!("{v:.6}"));
        write!(
            out,
            "scale_history_map_check changed {} reason {} hand_distance_m {}",
            check.changed, reason, distance
        )?;
        if let Some(returned) = check.returned {
            let distance = check
                .returned_distance_m
                .map_or_else(|| "null".to_owned(), |v| format!("{v:.6}"));
            write!(out, " returned {returned} returned_distance_m {distance}")?;
        }
        writeln!(out)?;
    }
    match scale_history_candidate(config, diagnostics) {
        Ok((scale, se)) => writeln!(
            out,
            "scale_history_candidate eligible true scale {scale:.6} se {se:.6}"
        )?,
        Err(reason) => writeln!(
            out,
            "scale_history_candidate eligible false reason {}",
            scale_history_skip_name(reason)
        )?,
    }
    Ok(())
}

/// Writes experimental motion diagnostics only when explicitly requested by pose replay.
pub fn write_motion_report(
    out: &mut impl Write,
    diagnostics: Option<&MotionDiagnostics>,
) -> io::Result<()> {
    writeln!(out, "速さの診断（再生のみ。推定の結果には使いません）")?;
    let Some(diagnostics) = diagnostics else {
        return writeln!(out, "速さの診断に使える見本がありません。");
    };
    writeln!(
        out,
        "residual_velocity_matrix_axes rows=SteamVR_position_residual_xyz columns=SteamVR_controller_velocity_xyz",
    )?;
    writeln!(
        out,
        "joint_velocity_matrix_axes rows=SteamVR_position_xyz columns=SteamVR_controller_velocity_xyz",
    )?;
    if let Some(matrix) = diagnostics.residual_velocity_matrix_s {
        for (name, row) in ["row_x", "row_y", "row_z"].into_iter().zip(matrix.rows) {
            writeln!(
                out,
                "residual_velocity_matrix_mm_per_m_s {name} {:.6} {:.6} {:.6}",
                row[0] * 1000.0,
                row[1] * 1000.0,
                row[2] * 1000.0,
            )?;
        }
    } else {
        writeln!(out, "residual_velocity_matrix_mm_per_m_s 算出できず")?;
    }
    if let Some(value) = diagnostics.held_out_r_squared {
        writeln!(out, "held_out_r_squared {value:.6}")?;
    } else {
        writeln!(out, "held_out_r_squared 算出できず")?;
    }
    if let Some(value) = diagnostics.controller_rms_velocity_m_s {
        writeln!(
            out,
            "controller_rms_velocity_m_s x {:.6} y {:.6} z {:.6}",
            value.x, value.y, value.z,
        )?;
        writeln!(out, "controller_rms_speed_m_s {:.6}", value.norm())?;
    } else {
        writeln!(out, "controller_rms_velocity_m_s 算出できず")?;
        writeln!(out, "controller_rms_speed_m_s 算出できず")?;
    }
    for (name, comparison) in [
        ("full", &diagnostics.full),
        ("first_four_seconds", &diagnostics.first_four_seconds),
        ("first_six_seconds", &diagnostics.first_six_seconds),
    ] {
        write_motion_comparison(out, name, comparison)?;
    }
    for (name, comparison) in [
        ("first_four_seconds", &diagnostics.first_four_seconds),
        ("first_six_seconds", &diagnostics.first_six_seconds),
    ] {
        for (model, short, full) in [
            (
                "without_velocity",
                comparison.without_velocity.as_ref(),
                diagnostics.full.without_velocity.as_ref(),
            ),
            (
                "with_velocity",
                comparison.with_velocity.as_ref(),
                diagnostics.full.with_velocity.as_ref(),
            ),
        ] {
            write_motion_delta(out, name, model, short, full)?;
        }
    }
    Ok(())
}

fn write_motion_delta(
    out: &mut impl Write,
    name: &str,
    model: &str,
    short: Option<&MotionFit>,
    full: Option<&MotionFit>,
) -> io::Result<()> {
    let delta = short.zip(full).and_then(|(short, full)| {
        let short = short.calibration;
        let full = full.calibration;
        if short.scale <= 0.0 || full.scale <= 0.0 {
            return None;
        }
        let values = [
            (short.yaw_rad - full.yaw_rad).to_degrees(),
            (short.scale / full.scale - 1.0) * 100.0,
            (short.translation - full.translation).norm() * 1000.0,
        ];
        values
            .iter()
            .all(|value| value.is_finite())
            .then_some(values)
    });
    if let Some([theta, scale, translation]) = delta {
        writeln!(
            out,
            "motion_delta {name} {model} theta_deg {theta:.6} scale_percent {scale:.6} translation_norm_mm {translation:.6}",
        )
    } else {
        writeln!(out, "motion_delta {name} {model} 算出できず")
    }
}

fn write_motion_comparison(
    out: &mut impl Write,
    name: &str,
    comparison: &MotionComparison,
) -> io::Result<()> {
    writeln!(
        out,
        "motion_comparison {name} counted_seconds {:.6} admitted_sample_count {} velocity_sample_count {}",
        comparison.counted_seconds,
        comparison.admitted_sample_count,
        comparison.velocity_sample_count,
    )?;
    for (model, fit) in [
        ("without_velocity", &comparison.without_velocity),
        ("with_velocity", &comparison.with_velocity),
    ] {
        if let Some(fit) = fit {
            let calibration = fit.calibration;
            writeln!(
                out,
                "motion_fit {name} {model} theta_deg {:.6} translation_m {:.6} {:.6} {:.6} scale {:.6} position_rms_m {:.6} sample_count {}",
                calibration.yaw_rad.to_degrees(),
                calibration.translation.x,
                calibration.translation.y,
                calibration.translation.z,
                calibration.scale,
                fit.position_rms_m,
                fit.sample_count,
            )?;
        } else {
            writeln!(out, "motion_fit {name} {model} 算出できず")?;
        }
    }
    if let Some(matrix) = comparison
        .with_velocity
        .as_ref()
        .and_then(|fit| fit.velocity_matrix_s)
    {
        for (row_name, row) in ["row_x", "row_y", "row_z"].into_iter().zip(matrix.rows) {
            writeln!(
                out,
                "joint_velocity_matrix_mm_per_m_s {name} {row_name} {:.6} {:.6} {:.6}",
                row[0] * 1000.0,
                row[1] * 1000.0,
                row[2] * 1000.0,
            )?;
        }
    } else {
        writeln!(out, "joint_velocity_matrix_mm_per_m_s {name} 算出できず")?;
    }
    Ok(())
}

/// Writes the live summary without repeating every sample in the application log.
pub fn write_summary(out: &mut impl Write, attempt: &CalibrationAttempt) -> io::Result<()> {
    write_summary_inner(out, attempt, false)
}

fn write_summary_inner(
    out: &mut impl Write,
    attempt: &CalibrationAttempt,
    include_translation: bool,
) -> io::Result<()> {
    let outcome = match attempt.trace.end {
        AttemptEnd::Completed => "完了",
        AttemptEnd::Cancelled => "中止",
        AttemptEnd::Incomplete => "記録の範囲では判定未完了",
        AttemptEnd::Failed(failure) => failure_name(failure),
    };
    writeln!(
        out,
        "キャリブレーションの試行　終了 {}　開始から {:.3} 秒",
        outcome,
        attempt.trace.elapsed.as_secs_f64(),
    )?;
    let config = &attempt.trace.config.fit;
    // These new replay diagnostics must not change the application log format.
    if include_translation {
        let method = match config.scale_method {
            ScaleMethod::Staged => "staged",
            ScaleMethod::Joint => "joint",
        };
        let reference = match config.stage2_reference {
            Stage2Reference::Pivot => "pivot",
            Stage2Reference::Grip => "grip",
        };
        writeln!(out, "scale_method {method}　stage2_reference {reference}")?;
    }
    writeln!(
        out,
        "scale_prior_sd {:.6}　scale_se_inflation {:.6}　scale_se_floor {:.6}　scale_hac_lag {}",
        config.scale_prior_sd,
        config.scale_se_inflation,
        config.scale_se_floor,
        config.scale_hac_lag,
    )?;
    if let Some(steamvr) = &attempt.trace.steamvr {
        write_steamvr_diagnostics(out, steamvr)?;
    }
    if let Some(dashboard) = &attempt.trace.dashboard {
        write_dashboard_summary(out, dashboard)?;
    }
    let Some(diagnostics) = &attempt.trace.diagnostics else {
        return Ok(());
    };
    writeln!(out, "保存の書き直し {} 回", diagnostics.save_retries)?;
    let progress = &diagnostics.progress;
    writeln!(
        out,
        "八の字の見本　初回 {}　割合 {:.2}%　T {:.3} 秒　σh {:.6} m　σ2 {:.6} m",
        time(diagnostics.first_figure_eight_at),
        100.0 * diagnostics.figure_eight_fraction,
        progress.duration.as_secs_f64(),
        progress.horizontal_std_m,
        progress.second_std_m,
    )?;
    if let Some(pair) = diagnostics.pair {
        writeln!(
            out,
            "使用した組（試行内の番号）　トラッカー {}　コントローラー {}　相関 {:.6}　時刻差 {} ms",
            pair.tracker, pair.controller, pair.correlation, pair.offset_ms,
        )?;
    }
    let fit_result = match (diagnostics.fit_error, &diagnostics.fit) {
        (Some(error), _) => fit_error_name(error),
        (None, Some(_)) => "成功",
        (None, None) => "未実施",
    };
    writeln!(
        out,
        "計算の開始 {}　計算の結果 {fit_result}",
        time(diagnostics.fit_started_at),
    )?;
    if include_translation {
        for (name, at) in [
            ("stage1_applied_at_seconds", diagnostics.stage1_applied_at),
            ("stage2_applied_at_seconds", diagnostics.stage2_applied_at),
        ] {
            if let Some(at) = at {
                writeln!(out, "{name} {:.6}", at.as_secs_f64())?;
            }
        }
    }
    if let Some(diagnostics) = &diagnostics.fit {
        if include_translation {
            if let Some(requested) = diagnostics.scale_estimator {
                writeln!(
                    out,
                    "scale_estimator requested {} used {} accel_fallback {}",
                    estimator_name(requested),
                    diagnostics.scale_estimator_used.map_or("-", estimator_name),
                    diagnostics.accel_fallback.map_or("-", accel_fallback_name),
                )?;
                writeln!(
                    out,
                    "scale_static scale {} scale_se {} scale_se_hac {} sample_count {}",
                    optional_metric(diagnostics.static_scale),
                    optional_metric(diagnostics.static_scale_se),
                    optional_metric(diagnostics.static_scale_se_hac),
                    diagnostics
                        .static_sample_count
                        .map_or_else(|| "-".to_owned(), |n| n.to_string()),
                )?;
                writeln!(
                    out,
                    "scale_accel scale {} beta_s2 {} scale_se {} scale_se_hac {} sample_count {} accel_rms_m_s2 {} position_rms_m {}",
                    optional_metric(diagnostics.accel_scale),
                    optional_metric(diagnostics.accel_beta_s2),
                    optional_metric(diagnostics.accel_scale_se),
                    optional_metric(diagnostics.accel_scale_se_hac),
                    diagnostics
                        .accel_sample_count
                        .map_or_else(|| "-".to_owned(), |n| n.to_string()),
                    optional_metric(diagnostics.accel_rms_m_s2),
                    optional_metric(diagnostics.accel_position_rms_m),
                )?;
            }
            if let Some(stage) = diagnostics.stage1 {
                let fit = stage.fit;
                let t = fit.calibration.translation;
                writeln!(
                    out,
                    "stage1 theta_deg {:.6} t_m x {:.6} y {:.6} z {:.6} position_offset_ms {} orientation_offset_ms {} position_rms_m {:.6} orientation_spread_deg {:.6}",
                    fit.calibration.yaw_rad.to_degrees(),
                    t.x,
                    t.y,
                    t.z,
                    stage.refinement.position_offset_ms,
                    stage.refinement.orientation_offset_ms,
                    fit.position_rms_m,
                    fit.orientation_spread_rad.to_degrees()
                )?;
                let e = fit.lever_arm_m;
                writeln!(
                    out,
                    "stage1 grip_e_m x {:.6} y {:.6} z {:.6}",
                    e.x, e.y, e.z
                )?;
            }
            for (name, value) in [
                ("stage1_position_rms_m", diagnostics.stage1_position_rms_m),
                (
                    "stage1_free_position_rms_m",
                    diagnostics.stage1_free_position_rms_m,
                ),
            ] {
                if let Some(value) = value {
                    writeln!(out, "{name} {value:.6}")?;
                }
            }
            if let Some(point) = diagnostics.stationary_point_m {
                writeln!(
                    out,
                    "stage2 stationary_point_m x {:.6} y {:.6} z {:.6}",
                    point.x, point.y, point.z
                )?;
            }
            if let Some(shift) = diagnostics.stage2_grip_shift_mm {
                writeln!(out, "stage2 grip_shift_mm {shift:.6}")?;
            }
        }
        let scale_threshold = attempt.trace.config.fit.scale_observability_min_m;
        writeln!(out, "scale_observability_min_m {scale_threshold:.6} m")?;
        writeln!(
            out,
            "scale_se_max {:.6}　scale_jackknife_blocks {}",
            attempt.trace.config.fit.scale_se_max, attempt.trace.config.fit.scale_jackknife_blocks,
        )?;
        if let Some(mode) = diagnostics.scale_mode {
            writeln!(out, "scale_mode {}", scale_mode_name(mode))?;
        }
        if let Some(value) = diagnostics.off_pivot_rms_m {
            writeln!(out, "off_pivot_rms_m {value:.6} m")?;
        }
        if let Some(value) = diagnostics.scale_se {
            writeln!(out, "scale_se {value:.6}")?;
        } else if diagnostics.scale_mode == Some(ScaleMode::FixedImprecise) {
            writeln!(out, "scale_se 見積もれず")?;
        }
        if let Some(value) = diagnostics.estimated_scale {
            writeln!(out, "estimated_scale {value:.6}")?;
        }
        for (name, value) in [
            ("scale_se_hac", diagnostics.scale_se_hac),
            ("scale_se_used", diagnostics.scale_se_used),
            ("scale_weight", diagnostics.scale_weight),
            ("scale_post_sd", diagnostics.scale_post_sd),
            ("tilt_deg", diagnostics.tilt_deg),
            ("tilt_up_x", diagnostics.tilt_up_x),
            ("tilt_up_z", diagnostics.tilt_up_z),
            (
                "tilt_orientation_spread_rad",
                diagnostics.tilt_orientation_spread_rad,
            ),
            ("scale_tilt_removed", diagnostics.scale_tilt_removed),
        ] {
            if let Some(value) = value {
                writeln!(out, "{name} {value:.6}")?;
            }
        }
        if let Some(refinement) = diagnostics.refinement {
            writeln!(
                out,
                "仕上げ　位置の時刻差 δ_p {} ms　向きの時刻差 δ_o {} ms　theta_orientation_weight {:.6}　位置だけの θ {:.6} 度",
                refinement.position_offset_ms,
                refinement.orientation_offset_ms,
                refinement.theta_orientation_weight,
                refinement.position_only_yaw_rad.to_degrees(),
            )?;
            if let Some(fit) = diagnostics.fit {
                let config = &attempt.trace.config.fit;
                let residual = (fit.position_rms_m / config.axis_position_unit_m)
                    .hypot(fit.orientation_spread_rad / config.axis_orientation_unit_rad);
                writeln!(
                    out,
                    "仕上げの θ {:.6} 度　仕上げの J {residual:.6}",
                    fit.calibration.yaw_rad.to_degrees(),
                )?;
            }
        }
        if let Some(fit) = diagnostics.fit {
            write!(
                out,
                "当てはめ　軸 {}　時刻差 {} ms　位置の残差 {:.6} m　向きのばらつき {:.6} 度　倍率 {:.6}　lever_m {:.6} m　lever_se_m {:.6} m",
                fit.axis_map,
                fit.offset_ms,
                fit.position_rms_m,
                fit.orientation_spread_rad.to_degrees(),
                fit.calibration.scale,
                fit.lever_m,
                fit.lever_se_m,
            )?;
            if include_translation {
                let t = fit.calibration.translation;
                write!(out, "　t_m x {:.6} y {:.6} z {:.6}", t.x, t.y, t.z)?;
            }
            writeln!(out)?;
        }
        for score in &diagnostics.axis_scores {
            writeln!(
                out,
                "軸 {}　J {:.6}　倍率 {:.6}",
                score.axis_map, score.residual, score.scale
            )?;
        }
        if let Some(ratio) = diagnostics.residual_ratio {
            writeln!(out, "組の J の比 {ratio:.6}")?;
        }
        if diagnostics.known_axis_mismatch {
            let known = attempt.trace.config.fit.known_axis_group;
            let known_score = diagnostics
                .axis_scores
                .iter()
                .find(|score| Some(score.axis_map.group()) == known);
            let alternative = diagnostics
                .axis_scores
                .iter()
                .filter(|score| Some(score.axis_map.group()) != known)
                .min_by(|a, b| a.residual.total_cmp(&b.residual));
            let group = known.map_or_else(
                || "なし".to_owned(),
                |group| group.representative().to_string(),
            );
            let score = |score: Option<&openut_space::calib::AxisScore>| {
                score.map_or_else(
                    || "なし".to_owned(),
                    |score| format!("{:.6}", score.residual),
                )
            };
            let other =
                alternative.map_or_else(|| "なし".to_owned(), |score| score.axis_map.to_string());
            writeln!(
                out,
                "既知の組と食い違う　既知の組 {group}　J {}　ほかの組 {other}　J {}",
                score(known_score),
                score(alternative),
            )?;
        }
    }
    Ok(())
}

/// Contains only aggregate counts and timings; no device or filesystem identifiers.
pub fn write_dashboard_summary(
    out: &mut impl Write,
    stats: &crate::calib_attempt::DashboardDiagnostics,
) -> io::Result<()> {
    let paths = if stats.uploads != 0 && stats.texture_uploads == 0 && stats.raw_uploads == 0 {
        "渡し方未記録".to_owned()
    } else {
        format!(
            "Texture {} 回、Raw {} 回",
            stats.texture_uploads, stats.raw_uploads
        )
    };
    writeln!(
        out,
        "キャリブレーションの画面: 描画 {} 回（中央値 {:.3} ms、最大 {:.3} ms）、受け渡し {} 回（中央値 {:.3} ms、最大 {:.3} ms）、{paths}、間隔の引き下げ {}",
        stats.draws,
        stats.draw_median_ms,
        stats.draw_max_ms,
        stats.uploads,
        stats.upload_median_ms,
        stats.upload_max_ms,
        u8::from(stats.lowered)
    )
}

fn write_steamvr_diagnostics(
    out: &mut impl Write,
    diagnostics: &PoseDiagnostics,
) -> io::Result<()> {
    let class_count = |class| diagnostics.classes.get(&class).copied().unwrap_or_default();
    writeln!(
        out,
        "SteamVR のデバイス　HMD {} 台　コントローラー {} 台　その他 {} 台",
        class_count(TrackedDeviceClass::Hmd),
        class_count(TrackedDeviceClass::Controller),
        class_count(TrackedDeviceClass::Other),
    )?;
    writeln!(
        out,
        "SteamVR の姿勢を除外した件数　未接続 {}　行列が無効 {}　対象外のクラス {}　姿勢が無効（eTrackingResult 別）{:?}　キュー送信失敗 {}　接続の世代違い {}　試行の時間外 {}　保存した姿勢 {}",
        diagnostics.disconnected,
        diagnostics.invalid_matrix,
        diagnostics.unsupported_class,
        diagnostics.invalid_tracking,
        diagnostics.queue_dropped,
        diagnostics.epoch_dropped,
        diagnostics.time_dropped,
        diagnostics.rejected_controllers.len(),
    )
}

fn time(at: Option<Duration>) -> String {
    at.map_or_else(
        || "未到達".to_owned(),
        |value| format!("{:.3} 秒", value.as_secs_f64()),
    )
}

fn fit_error_name(error: FitError) -> &'static str {
    match error {
        FitError::Unsolved => "当てはめできず",
        FitError::AxisMismatch => "軸の判定に失敗",
        FitError::AxisConflict => "既知の組と食い違う",
        FitError::GripSlipped => "残差または向きのばらつきが上限を超過",
        FitError::ScaleOutOfRange => "倍率が範囲外",
    }
}

fn scale_prior_source_name(source: ScalePriorSource) -> &'static str {
    match source {
        ScalePriorSource::History => "history",
        ScalePriorSource::TooFew => "too_few",
        ScalePriorSource::Suspended => "suspended",
        ScalePriorSource::Disabled => "disabled",
        ScalePriorSource::MapChanged => "map_changed",
    }
}

fn scale_history_skip_name(reason: ScaleHistorySkip) -> &'static str {
    match reason {
        ScaleHistorySkip::NotStaged => "not_staged",
        ScaleHistorySkip::Fixed => "fixed",
        ScaleHistorySkip::StaticFallback => "static_fallback",
        ScaleHistorySkip::OutOfRange => "out_of_range",
        ScaleHistorySkip::Imprecise => "imprecise",
    }
}

fn scale_mode_name(mode: ScaleMode) -> &'static str {
    match mode {
        ScaleMode::Estimated => "Estimated",
        ScaleMode::Shrunk => "Shrunk",
        ScaleMode::FixedUnobservable => "FixedUnobservable",
        ScaleMode::FixedByConfig => "FixedByConfig",
        ScaleMode::FixedImprecise => "FixedImprecise",
    }
}

fn failure_name(failure: CalibrationFailure) -> &'static str {
    match failure {
        CalibrationFailure::NoMotion => "八の字の見本が不足",
        CalibrationFailure::Small => "八の字の広がりが不足",
        CalibrationFailure::Uncorrelated => "トラッカーとコントローラーの動きが合わない",
        CalibrationFailure::GripSlipped => fit_error_name(FitError::GripSlipped),
        CalibrationFailure::AxisMismatch => fit_error_name(FitError::AxisMismatch),
        CalibrationFailure::AxisConflict => fit_error_name(FitError::AxisConflict),
        CalibrationFailure::ScaleOutOfRange => fit_error_name(FitError::ScaleOutOfRange),
        CalibrationFailure::SpaceUnavailable => "SteamVR の空間を取得できず",
        CalibrationFailure::SpaceChanged => "SteamVR の空間が変化",
        CalibrationFailure::SaveFailed => "キャリブレーション結果の保存に失敗",
    }
}

fn estimator_name(estimator: ScaleEstimator) -> &'static str {
    match estimator {
        ScaleEstimator::Static => "static",
        ScaleEstimator::Accel => "accel",
    }
}

fn accel_fallback_name(reason: AccelFallback) -> &'static str {
    match reason {
        AccelFallback::TooFewSamples => "too_few_samples",
        AccelFallback::Unsolved => "unsolved",
        AccelFallback::BetaOutOfRange => "beta_out_of_range",
        AccelFallback::JackknifeFailed => "jackknife_failed",
    }
}

fn optional_metric(value: Option<f64>) -> String {
    value.map_or_else(|| "-".to_owned(), |value| format!("{value:.6}"))
}
