use super::*;
use serde_json::{Value, json};

fn rows() -> Vec<Row> {
    let mut rows = flat(16);
    let mut second = Vec::new();
    let origin = [1.234567_f32, 0.0, -7.654321];
    for row in &mut rows {
        match row {
            Row::Vr(vr) => {
                for device in &mut vr.dev {
                    device.p = Some(origin);
                }
            }
            Row::Pose(p) => {
                p.p = Some([
                    origin[0] + if p.t == 2_000_000 { 3.0 } else { 0.0 },
                    origin[1],
                    origin[2],
                ]);
                second.push(pose(
                    p.t,
                    'B',
                    2,
                    [
                        origin[0] + if p.t == 9_000_000 { 0.3 } else { 0.0 },
                        origin[1],
                        origin[2],
                    ],
                    [1.0, 0.0, 0.0, 0.0],
                    2,
                ));
            }
            _ => {}
        }
    }
    rows.extend(second);
    rows.sort_by_key(|row| row.t().unwrap_or(0));
    rows
}

fn output(paths: &[&Path], extra: &[&str]) -> Vec<u8> {
    let args = paths
        .iter()
        .map(|path| path.as_os_str().to_owned())
        .chain(extra.iter().map(OsString::from));
    let mut out = Vec::new();
    let mut diagnostics = Vec::new();
    run_with_diagnostics(args, &mut out, &mut diagnostics).unwrap();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let text = std::str::from_utf8(&out).unwrap();
    for private in ["1.234567", "7.654321"] {
        assert!(!text.contains(private), "{private}");
    }
    out
}

fn assert_counters(report: &Value, factor: u64, enabled: bool) {
    let own = u64::from(enabled);
    assert_eq!(
        report["trackers"]["A / 1"]["learning_guard"],
        json!({"hmd": factor, "jump": 2 * factor,
            "starts": own * factor, "samples": 51 * own * factor})
    );
    assert_eq!(
        report["trackers"]["B / 2"]["learning_guard"],
        json!({"hmd": 0, "jump": 2 * factor,
            "starts": own * factor, "samples": 51 * own * factor})
    );
    assert_eq!(
        report["combined"]["learning_guard"],
        json!({"hmd": factor, "jump": 4 * factor,
            "starts": 2 * own * factor, "samples": 102 * own * factor})
    );
}

#[test]
fn learning_guard_counts_unmasked_training_once_per_tracker_and_recording() {
    let fixture = Fixture::new(&rows());
    let bytes = output(&[&fixture.0, &fixture.0], &["--json"]);
    assert_eq!(bytes, output(&[&fixture.0, &fixture.0], &["--json"]));
    let report: Value = serde_json::from_slice(&bytes).unwrap();
    assert_counters(&report, 2, true);
    let text = output(&[&fixture.0], &[]);
    let text = std::str::from_utf8(&text).unwrap();
    assert_eq!(text.matches("走り出した姿勢の除外:").count(), 3);
    assert!(text.contains(
        "走り出した姿勢の除外: HMDからの距離による検知=1 姿勢 急な移動による検知=4 姿勢 期間開始=2 回 学習から外した見本=102 件"
    ));
}

#[test]
fn learning_guard_variant_counters_do_not_include_artificial_loss_forks() {
    let fixture = Fixture::new(&rows());
    let args = [
        "--variant",
        "off=joint,learn_guard=0",
        "--variant",
        "on=joint,learn_guard=1",
        "--variant",
        "ridge=ridge,learn_guard=1",
        "--together",
        "--json",
    ];
    let bytes = output(&[&fixture.0], &args);
    let report: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(report["scenarios"].as_array().unwrap().len(), 2);
    for scenario in report["scenarios"].as_array().unwrap() {
        for actual in scenario["actual"].as_array().unwrap() {
            assert_counters(&actual["report"], 1, actual["variant"] != "off");
        }
    }
    let text_args: Vec<_> = args
        .iter()
        .copied()
        .filter(|arg| *arg != "--json")
        .collect();
    let text = output(&[&fixture.0], &text_args);
    let text = std::str::from_utf8(&text).unwrap();
    assert_eq!(text.matches("走り出した姿勢の除外:").count(), 18);
    for variant in ["off", "on", "ridge"] {
        assert!(text.contains(&format!("実際の喪失と通常の追跡: 夜=1 方式={variant}")));
    }
}
