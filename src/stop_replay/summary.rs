//! Numeric-only output: no recorded names, timestamps, paths or coordinates.

use std::fmt::Write;

use super::analyze::{Distribution, StopStats, TrackerAnalysis};

fn distribution(
    out: &mut String,
    name: &str,
    value: Option<Distribution>,
    factor: f64,
    unit: &str,
) {
    if let Some(value) = value {
        let _ = writeln!(
            out,
            "  {name}（中央値／95%／最大） {:.3}／{:.3}／{:.3} {unit}（{}件）",
            value.median * factor,
            value.p95 * factor,
            value.max * factor,
            value.count
        );
    } else {
        let _ = writeln!(out, "  {name} 算出できず（0件）");
    }
}

fn stops(out: &mut String, name: &str, value: &StopStats) {
    let _ = writeln!(out, "{name} {}回", value.count);
    distribution(out, "記録の姿勢の行き過ぎ", value.raw, 1_000.0, "mm");
    distribution(out, "減速の最大", value.deceleration, 1.0, "m/s²");
    for horizon in &value.horizons {
        distribution(
            out,
            &format!("表示の行き過ぎ（いま、T={} ms）", horizon.horizon_ms),
            horizon.current,
            1_000.0,
            "mm",
        );
        distribution(
            out,
            &format!("表示の行き過ぎ（候補、T={} ms）", horizon.horizon_ms),
            horizon.candidate,
            1_000.0,
            "mm",
        );
    }
}

pub fn render(trackers: &[TrackerAnalysis], horizon_ms: u32) -> String {
    let mut out = format!("止まるときの行き過ぎ（候補の見込み {horizon_ms} ms）\n");
    for (index, tracker) in trackers.iter().enumerate() {
        let _ = writeln!(out, "\nトラッカー {}", index + 1);
        stops(&mut out, "止まり", &tracker.stops);
        if tracker.stops.count == 0 {
            let _ = writeln!(
                out,
                "  静止 {}回、うち速い近づき {}回、うち値と向きがそろった {}回",
                tracker.stationary_intervals,
                tracker.approaching_intervals,
                tracker.complete_intervals
            );
        }
        if let Some(downward) = &tracker.downward {
            stops(&mut out, "下向きの止まり", downward);
        }
        distribution(
            &mut out,
            "減速中の候補の表示の遅れ（T=25 ms）",
            tracker.deceleration_lag,
            1_000.0,
            "mm",
        );
        distribution(
            &mut out,
            "加速・一定速度の表示の差（T=25 ms）",
            tracker.other_difference,
            1_000.0,
            "mm",
        );
        match (tracker.velocity_delay_ms, tracker.velocity_gain) {
            (Some(delay), Some(gain)) => {
                let _ = writeln!(
                    out,
                    "  速度の時間のずれ {delay:.1} ms（正は速度が遅れる）、位置の差分に対する比 {gain:.5}"
                );
            }
            _ => out.push_str("  速度の時間のずれと比 算出できず\n"),
        }
        if let Some(rms) = tracker.still_velocity_rms {
            let _ = writeln!(out, "  静止中の速度の揺れ（RMS） {rms:.5} m/s");
        } else {
            out.push_str("  静止中の速度の揺れ（RMS） 算出できず\n");
        }
    }
    out
}
