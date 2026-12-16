//! Shareable scalar results. Capture positions and driver strings are never formatted.

use std::fmt::Write;

use super::{
    analyze::{Analysis, DeviceAnalysis, Distribution, OriginFailure, OriginStats},
    sample::{Capture, Driver},
};

fn value(value: Option<f64>, places: usize) -> String {
    value.filter(|value| value.is_finite()).map_or_else(
        || "算出できず".to_owned(),
        |value| format!("{value:.places$}"),
    )
}

fn label(device: &DeviceAnalysis) -> String {
    if device.openut {
        device.name_number.map_or_else(
            || format!("OpenUT の番号 {}", device.device),
            |number| format!("OpenUT-tracker-{number}"),
        )
    } else {
        format!("ほかの番号 {}", device.device)
    }
}

fn percentiles(distribution: Option<&Distribution>, factor: f64) -> String {
    distribution.map_or_else(
        || "算出できず".to_owned(),
        |stats| {
            format!(
                "中央値 {}、95% {}、最大 {}",
                value(Some(stats.median * factor), 1),
                value(Some(stats.p95 * factor), 1),
                value(Some(stats.max * factor), 1)
            )
        },
    )
}

pub fn format_summary(capture: &Capture, analysis: &Analysis) -> String {
    format_inner(capture, analysis, false)
}

/// Recomputed metrics use the same formatting without inventing unsaved capture metadata.
pub fn format_replay_summary(capture: &Capture, analysis: &Analysis) -> String {
    format_inner(capture, analysis, true)
}

fn format_inner(capture: &Capture, analysis: &Analysis, replay: bool) -> String {
    let mut text = String::new();
    if replay {
        let span_seconds = capture
            .rows
            .first()
            .zip(capture.rows.last())
            .map_or(0.0, |(first, last)| {
                last.t_us.saturating_sub(first.t_us) as f64 / 1_000_000.0
            });
        let _ = writeln!(
            text,
            "pose-compare（保存した CSV から） デバイスのある読み取り {} 回、最初の行から最後の行まで {} 秒（行の時刻の間隔が 10 ms を超えた所 {} 回）",
            capture.reads,
            value(Some(span_seconds), 1),
            capture.long_gaps
        );
        if let Some(stats) = analysis.h_ms.as_ref() {
            let _ = writeln!(
                text,
                "表示までの時間 H 中央値 {} ms、95% {} ms（デバイスのある読み取りから）",
                value(Some(stats.median), 1),
                value(Some(stats.p95), 1)
            );
        } else {
            let _ = writeln!(text, "表示までの時間 H 算出できず（CSV に H がない）");
        }
    } else {
        let _ = writeln!(
            text,
            "pose-compare　{} 秒　読み取り {} 回（10 ms を超えた間隔 {} 回）",
            capture.seconds, capture.reads, capture.long_gaps
        );
        if let Some(display) = capture.display {
            let horizon = analysis.h_ms.as_ref().map_or_else(
                || "算出できず（表示の時刻の読み取りなし）".to_owned(),
                |stats| {
                    format!(
                        "中央値 {} ms、95% {} ms",
                        value(Some(stats.median), 1),
                        value(Some(stats.p95), 1)
                    )
                },
            );
            let _ = writeln!(
                text,
                "表示までの時間 H　{horizon}（表示 {} Hz、vsync から表示まで {} ms）",
                value(Some(display.frequency_hz), 1),
                value(Some(display.seconds_to_photons * 1_000.0), 1)
            );
        } else {
            let _ = writeln!(
                text,
                "表示の情報を読めなかったため、表示の時刻の読み取りを省きました。"
            );
        }
    }
    let openut = analysis
        .devices
        .iter()
        .filter(|device| device.openut)
        .count();
    let _ = writeln!(
        text,
        "デバイス　OpenUT {openut} 個、ほか {} 個",
        analysis.devices.len() - openut
    );
    for (index, pair) in analysis.pairs.iter().enumerate() {
        let Some(openut) = analysis
            .devices
            .iter()
            .find(|device| device.device == pair.openut_device)
        else {
            continue;
        };
        let Some(other) = analysis
            .devices
            .iter()
            .find(|device| device.device == pair.other_device)
        else {
            continue;
        };
        let _ = writeln!(
            text,
            "組 {}　{} と{}（相関 {}）",
            index + 1,
            label(openut),
            label(other),
            value(Some(pair.correlation), 2)
        );
        if pair.insufficient_motion {
            let _ = writeln!(text, "  遅れ　動きが足りない");
        } else {
            let _ = writeln!(
                text,
                "  遅れ（OpenUT − ほか）　先読みなし {} ms、表示の時刻 {} ms",
                value(pair.delay_0_ms, 2),
                value(pair.delay_h_ms, 2)
            );
        }
        if let Some(spatial) = &pair.spatial {
            let angle = spatial.rotation_deg.map_or_else(
                || "回転は決まらない（動きが 1 方向だけ）".to_owned(),
                |angle| format!("回転 {}°", value(Some(angle), 2)),
            );
            let (fallback, origin) = match spatial.origin {
                OriginStats::Identified { offset_m, error_m } => (
                    "",
                    format!(
                        "原点のずれ {} mm（{}, {}, {}。誤りの目安 {} mm）",
                        value(Some(offset_m.norm() * 1_000.0), 1),
                        value(Some(offset_m.x * 1_000.0), 1),
                        value(Some(offset_m.y * 1_000.0), 1),
                        value(Some(offset_m.z * 1_000.0), 1),
                        value(Some(error_m * 1_000.0), 1),
                    ),
                ),
                OriginStats::Unavailable(reason) => {
                    let reason = match reason {
                        OriginFailure::OneDirection => "動きが 1 方向だけ",
                        OriginFailure::InsufficientOrientation => "向きの変化が足りない",
                        OriginFailure::CoupledMotion => "位置の変化を向きの変化と見分けられない",
                        OriginFailure::Nonconvergent => "解が収束しない",
                    };
                    (
                        "（どちらも原点のずれを 0 とした値）",
                        format!("原点のずれ 決まらない（{reason}）"),
                    )
                }
            };
            let _ = writeln!(
                text,
                "  空間の違い（OpenUT → ほか）　{angle}、倍率 {}{fallback}、{origin}、合わせたあとの残り {} cm",
                value(Some(spatial.scale), 4),
                value(Some(spatial.residual_rms_m * 100.0), 2)
            );
        }
        if let Some(separation) = &pair.separation {
            let warning = if separation.spatial_mismatch {
                "　参考（空間が合わない）"
            } else {
                ""
            };
            let excluded = if pair
                .spatial
                .is_some_and(|s| matches!(s.origin, OriginStats::Identified { .. }))
            {
                "空間と原点の違いを除く"
            } else {
                "空間の違いを除く"
            };
            let _ = writeln!(
                text,
                "  動いているあいだの離れ方（表示の時刻。{excluded}）　RMS {} cm、95% {} cm{warning}",
                value(Some(separation.rms_m * 100.0), 2),
                value(Some(separation.p95_m * 100.0), 2)
            );
        }
        let rotation = &pair.rotation;
        if rotation.insufficient_motion {
            let _ = writeln!(text, "  向きの遅れ　回す動きが足りない");
        } else {
            let _ = writeln!(
                text,
                "  向きの遅れ（OpenUT − ほか）　先読みなし {} ms、表示の時刻 {} ms",
                value(rotation.delay_0_ms, 2),
                value(rotation.delay_h_ms, 2)
            );
            if rotation.spatial_rotation_unavailable {
                let _ = writeln!(text, "  向きは合わせられない（動きが1方向だけ）");
            } else if let Some(stats) = &rotation.separation {
                let warning = if stats.orientation_mismatch {
                    "　参考（向きが合わない）"
                } else {
                    ""
                };
                let _ = writeln!(
                    text,
                    "  回しているあいだの向きの離れ方（表示の時刻。空間と模型の違いを除く）　RMS {}°、95% {}°（合わせたあとの残り {}°、模型の違い {}°）{warning}",
                    value(Some(stats.rms_deg), 2),
                    value(Some(stats.p95_deg), 2),
                    value(Some(stats.residual_rms_deg), 2),
                    value(Some(stats.model_rotation_deg), 1)
                );
            } else {
                let _ = writeln!(text, "  回しているあいだの向きの離れ方　算出できず");
            }
        }
    }
    for device in &analysis.devices {
        let _ = writeln!(text, "デバイスごとの数　{}", label(device));
        let velocity = match device.velocity.provided {
            Some(true) => format!(
                "渡している（傾き {}、相関 {}）",
                value(device.velocity.slope, 2),
                value(device.velocity.correlation, 2)
            ),
            Some(false) => "渡していない".to_owned(),
            None => "動きが足りない".to_owned(),
        };
        let _ = writeln!(text, "  速度　{velocity}");
        let angular = match device.angular_velocity_provided {
            Some(true) => "渡している",
            Some(false) => "渡していない",
            None => "動きが足りない",
        };
        let _ = writeln!(text, "  角速度　{angular}");
        if let Some(overshoot) = &device.overshoot {
            let _ = writeln!(
                text,
                "  止まるときの行き過ぎ（表示の時刻。中央値／最大）　{}／{} cm（{} 回）",
                value(Some(overshoot.median_m * 100.0), 2),
                value(Some(overshoot.max_m * 100.0), 2),
                overshoot.count
            );
        } else {
            let counts = device.stop_candidates;
            let _ = writeln!(
                text,
                "  止まるときの行き過ぎ（表示の時刻）　算出できず（静止 {} 回、うち速い近づき {} 回、うち値と向きがそろった {} 回）",
                counts.stationary, counts.fast_approach, counts.complete
            );
        }
        if device.changes.observable {
            let _ = writeln!(
                text,
                "  姿勢の値の変化（動いているあいだ。ドライバーが渡した回数の下限）　1 秒に {} 回（間隔 {} ms）",
                value(device.changes.per_second, 1),
                percentiles(device.changes.interval_ms.as_ref(), 1.0)
            );
        } else {
            let _ = writeln!(
                text,
                "  姿勢の値の変化（ドライバーが渡した回数の下限）　変化が見えない（渡した回数は分からない）"
            );
        }
    }
    let unpaired: Vec<_> = analysis
        .unpaired
        .iter()
        .filter_map(|index| {
            analysis
                .devices
                .iter()
                .find(|device| device.device == *index)
        })
        .map(label)
        .collect();
    let _ = writeln!(
        text,
        "組にならなかったデバイス　{}",
        if unpaired.is_empty() {
            "なし".to_owned()
        } else {
            unpaired.join("、")
        }
    );
    let classified: std::collections::BTreeSet<_> = capture
        .rows
        .iter()
        .map(|row| {
            (
                row.device.index,
                row.device.driver == Driver::OpenUt,
                row.device.name_number,
            )
        })
        .collect();
    if classified
        .iter()
        .map(|(index, _, _)| index)
        .collect::<std::collections::BTreeSet<_>>()
        .len()
        < classified.len()
    {
        let _ = writeln!(
            text,
            "測定中に区分が変わったデバイスは、計算から除きました。"
        );
    }
    text
}
