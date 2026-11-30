//! Shared text for live and replayed calibration attempts.

use std::io::{self, Write};
use std::time::Duration;

use openut_space::calib::{CalibrationError, CalibrationStage};

use crate::calib_attempt::AttemptEnd;
use crate::calib_flow::{CalibrationAttempt, CalibrationFailure};
use crate::steamvr::client::{PoseDiagnostics, TrackedDeviceClass};

/// Writes only the attempt outcome, device indices, and numeric diagnostics.
pub fn write_report(out: &mut impl Write, attempt: &CalibrationAttempt) -> io::Result<()> {
    let stage = attempt
        .fit
        .as_ref()
        .map(|fit| fit.stage)
        .or_else(|| attempt.collection.pending_stage())
        .map_or("未実施", stage_name);
    let outcome = match &attempt.trace.end {
        AttemptEnd::Completed => "完了",
        AttemptEnd::Cancelled => "中止",
        AttemptEnd::Incomplete => "記録の範囲では判定未完了",
        AttemptEnd::Failed(failure) => failure_name(*failure),
    };
    writeln!(
        out,
        "キャリブレーションの試行　終了 {}　開始から {:.3} 秒　最後の判定 {}",
        outcome,
        attempt.trace.elapsed.as_secs_f64(),
        stage,
    )?;
    if let Some(steamvr) = &attempt.trace.steamvr {
        write_steamvr_diagnostics(out, steamvr)?;
    }
    for tracker in &attempt.collection.trackers {
        writeln!(
            out,
            "トラッカー番号 {}　サンプル {} 件　上限を超えた間隔 {} 件　OneAxis {}　Ready {}",
            tracker.device,
            tracker.sample_count,
            tracker.excessive_gaps,
            milestone(tracker.one_axis_at),
            milestone(tracker.ready_at),
        )?;
    }
    for controller in &attempt.collection.controllers {
        writeln!(
            out,
            "コントローラー {}　サンプル {} 件　上限を超えた間隔 {} 件　相関に使える間隔 {} 件",
            controller.device,
            controller.sample_count,
            controller.excessive_gaps,
            controller.usable_intervals,
        )?;
    }
    for pair in attempt.pairs() {
        let correlation = pair
            .correlation
            .map_or_else(|| "測定なし".to_owned(), |value| format!("{value:.6}"));
        let offset = pair
            .offset_ms
            .map_or_else(|| "測定なし".to_owned(), |value| format!("{value} ms"));
        let motion = if pair.sufficient_motion {
            "十分"
        } else {
            "不足"
        };
        writeln!(
            out,
            "トラッカー番号 {} とコントローラー {}　最高相関 {correlation}　時刻差 {offset}　組にしたサンプル {} 件　組の回転 {motion}",
            pair.tracker, pair.controller, pair.sample_count,
        )?;
    }
    if let Some(fit) = attempt.fit.as_ref().and_then(|diagnostics| diagnostics.fit) {
        let runner_up_ratio = fit
            .axis_residual_ratio
            .map_or_else(|| "なし".to_owned(), |value| format!("{value:.6}"));
        writeln!(
            out,
            "当てはめ　位置の残差 {:.6} m　向きのばらつき {:.6} 度　縦軸の誤差 {:.6}　倍率 {:.6}　軸 {}　2番手との残差の比 {runner_up_ratio}",
            fit.position_rms_m,
            fit.orientation_spread_rad.to_degrees(),
            fit.vertical_axis_error,
            fit.scale,
            fit.axis_map,
        )?;
    }
    Ok(())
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

fn milestone(at: Option<Duration>) -> String {
    at.map_or_else(
        || "未到達".to_owned(),
        |value| format!("{:.3} 秒", value.as_secs_f64()),
    )
}

fn stage_name(stage: CalibrationStage) -> &'static str {
    match stage {
        CalibrationStage::MissingControllerSamples => "コントローラーのサンプル不足",
        CalibrationStage::InsufficientTrackerMotion => "トラッカーの動きが不足",
        CalibrationStage::Uncorrelated => "相関なし",
        CalibrationStage::InsufficientPairedMotion => "組にしたサンプルの動きが不足",
        CalibrationStage::AxisSolveFailed => "どの軸でも当てはめできず",
        CalibrationStage::GripSlipped => "残差または向きのばらつきが上限を超過",
        CalibrationStage::AxisMismatch => "軸の判定に失敗",
        CalibrationStage::ScaleOutOfRange => "倍率が範囲外",
        CalibrationStage::Success => "当てはめ成功",
    }
}

fn failure_name(failure: CalibrationFailure) -> &'static str {
    match failure {
        CalibrationFailure::MissingControllerSamples => {
            stage_name(CalibrationStage::MissingControllerSamples)
        }
        CalibrationFailure::InsufficientTrackerMotion => {
            stage_name(CalibrationStage::InsufficientTrackerMotion)
        }
        CalibrationFailure::InsufficientPairedMotion => {
            stage_name(CalibrationStage::InsufficientPairedMotion)
        }
        CalibrationFailure::AxisSolveFailed => stage_name(CalibrationStage::AxisSolveFailed),
        CalibrationFailure::Fit(CalibrationError::Uncorrelated) => {
            stage_name(CalibrationStage::Uncorrelated)
        }
        CalibrationFailure::Fit(CalibrationError::GripSlipped) => {
            stage_name(CalibrationStage::GripSlipped)
        }
        CalibrationFailure::Fit(CalibrationError::AxisMismatch) => {
            stage_name(CalibrationStage::AxisMismatch)
        }
        CalibrationFailure::Fit(CalibrationError::ScaleOutOfRange) => {
            stage_name(CalibrationStage::ScaleOutOfRange)
        }
        CalibrationFailure::Fit(CalibrationError::MoreRotation | CalibrationError::TimedOut) => {
            "時間切れ"
        }
        CalibrationFailure::SpaceUnavailable => "SteamVR の空間を取得できず",
        CalibrationFailure::SpaceChanged => "SteamVR の空間が変化",
        CalibrationFailure::SaveFailed => "キャリブレーション結果の保存に失敗",
    }
}

#[cfg(test)]
mod tests {
    use openut_space::AxisMap;
    use openut_space::calib::{
        CalibrationConfig, CollectionDiagnostics, ControllerDiagnostic, FitDiagnostic,
        FitDiagnostics, PairDiagnostic, TrackerDiagnostic,
    };

    use crate::calib_attempt::AttemptTrace;

    use super::*;

    #[test]
    fn reports_distinct_stages_with_counts_offsets_and_fit_metrics() {
        let mut attempt = CalibrationAttempt {
            trace: AttemptTrace {
                started_at_unix_ms: 0,
                config: CalibrationConfig::default(),
                elapsed: Duration::from_secs(20),
                events: Vec::new(),
                end: AttemptEnd::Completed,
                steamvr: None,
            },
            collection: CollectionDiagnostics {
                trackers: vec![TrackerDiagnostic {
                    device: 1,
                    sample_count: 39,
                    excessive_gaps: 2,
                    one_axis_at: Some(Duration::from_millis(800)),
                    ready_at: Some(Duration::from_millis(1_400)),
                }],
                controllers: vec![ControllerDiagnostic {
                    device: 2,
                    sample_count: 33,
                    excessive_gaps: 1,
                    usable_intervals: 31,
                }],
            },
            fit: Some(FitDiagnostics {
                stage: CalibrationStage::Success,
                pairs: vec![PairDiagnostic {
                    tracker: 1,
                    controller: 2,
                    correlation: Some(0.95),
                    offset_ms: Some(-15),
                    sample_count: 30,
                    sufficient_motion: true,
                }],
                fit: Some(FitDiagnostic {
                    axis_map: AxisMap::IDENTITY,
                    position_rms_m: 0.008,
                    orientation_spread_rad: 0.02,
                    vertical_axis_error: 0.09,
                    scale: 1.07,
                    axis_residual_ratio: Some(1.8),
                }),
            }),
            unfit_pairs: Vec::new(),
        };
        for (stage, expected) in [
            (
                CalibrationStage::MissingControllerSamples,
                "コントローラーのサンプル不足",
            ),
            (
                CalibrationStage::InsufficientTrackerMotion,
                "トラッカーの動きが不足",
            ),
            (CalibrationStage::Uncorrelated, "相関なし"),
            (
                CalibrationStage::InsufficientPairedMotion,
                "組にしたサンプルの動きが不足",
            ),
            (
                CalibrationStage::AxisSolveFailed,
                "どの軸でも当てはめできず",
            ),
            (
                CalibrationStage::GripSlipped,
                "残差または向きのばらつきが上限を超過",
            ),
            (CalibrationStage::AxisMismatch, "軸の判定に失敗"),
            (CalibrationStage::ScaleOutOfRange, "倍率が範囲外"),
            (CalibrationStage::Success, "当てはめ成功"),
        ] {
            attempt.fit.as_mut().unwrap().stage = stage;
            let mut bytes = Vec::new();
            write_report(&mut bytes, &attempt).unwrap();
            let report = String::from_utf8(bytes).unwrap();
            assert_eq!(
                report.lines().next().unwrap(),
                format!(
                    "キャリブレーションの試行　終了 完了　開始から 20.000 秒　最後の判定 {expected}"
                )
            );
            assert!(report.contains("トラッカー番号 1　サンプル 39 件　上限を超えた間隔 2 件　OneAxis 0.800 秒　Ready 1.400 秒"));
            assert!(report.contains("コントローラー 2　サンプル 33 件　上限を超えた間隔 1 件"));
            assert!(report.contains(
                "最高相関 0.950000　時刻差 -15 ms　組にしたサンプル 30 件　組の回転 十分"
            ));
            assert!(report.contains("位置の残差 0.008000 m　向きのばらつき 1.145916 度　縦軸の誤差 0.090000　倍率 1.070000"));
            assert!(report.contains("2番手との残差の比 1.800000"));
        }

        attempt.unfit_pairs = attempt.fit.take().unwrap().pairs;
        attempt.trace.end = AttemptEnd::Cancelled;
        let mut bytes = Vec::new();
        write_report(&mut bytes, &attempt).unwrap();
        let report = String::from_utf8(bytes).unwrap();
        assert!(report.contains("終了 中止"));
        assert!(report.contains("最高相関 0.950000"));
        assert!(!report.contains("位置の残差"));
    }
}
