use super::*;
use serde_json::{Value, json};

/// Tracker A is lost for two seconds and resumes half a metre away, while the
/// HMD does not move.
fn rows() -> Vec<Row> {
    let mut rows = flat(20);
    for row in &mut rows {
        match row {
            Row::Vr(vr) => {
                for device in &mut vr.dev {
                    device.p = Some([1.234567, 0.0, -7.654321]);
                }
            }
            Row::Pose(p) => {
                let moved = if p.t >= 8_000_000 { 0.5 } else { 0.0 };
                p.p = Some([1.234567 + moved, 0.0, -7.654321]);
                if (6_000_000..8_000_000).contains(&p.t) {
                    p.st = 4;
                }
            }
            _ => {}
        }
    }
    rows
}

fn output(path: &Path, extra: &[&str]) -> String {
    let args = std::iter::once(path.as_os_str().to_owned()).chain(extra.iter().map(OsString::from));
    let (mut out, mut diagnostics) = (Vec::new(), Vec::new());
    run_with_diagnostics(args, &mut out, &mut diagnostics).unwrap();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let text = String::from_utf8(out).unwrap();
    for private in ["1.234567", "1.734567", "7.654321"] {
        assert!(!text.contains(private), "{private}");
    }
    text
}

#[test]
fn learning_rules_are_reported_only_by_the_variants_which_use_them() {
    let fixture = Fixture::new(&rows());
    let label = "学習の決まり: ";
    assert!(!output(&fixture.0, &[]).contains(label));
    assert!(!output(&fixture.0, &["--json"]).contains("learning_rules"));
    let text = output(&fixture.0, &["--set", "resume_guard=1"]);
    // The tracker and the total.
    assert_eq!(text.matches(label).count(), 2);
    assert_eq!(
        text.matches(
            "学習の決まり: 外れの継続=0 回 使い始めてから外した過去の記録=0 件 HMDが胴から離れていた時間=0.0 秒 誤った位置への復帰の疑い=1 回"
        )
        .count(),
        2
    );

    let variants = [
        "--variant",
        "base=ridge,gate=turn",
        "--variant",
        "resume=ridge,gate=turn,resume_guard=1",
        "--variant",
        "keep=ridge,gate=turn,outlier_keep=1",
        "--json",
    ];
    let bytes = output(&fixture.0, &variants);
    assert_eq!(bytes, output(&fixture.0, &variants));
    let report: Value = serde_json::from_str(&bytes).unwrap();
    let actual = report["scenarios"][0]["actual"].as_array().unwrap();
    assert_eq!(actual.len(), 3);
    for night in actual {
        let rules = &night["report"]["combined"]["learning_rules"];
        let expected = match night["variant"].as_str().unwrap() {
            "base" => Value::Null,
            "resume" => json!({"long_outliers": 0, "removed_priors": 0,
                "torso_far_s": 0.0, "wrong_resumes": 1}),
            _ => json!({"long_outliers": 0, "removed_priors": 0,
                "torso_far_s": 0.0, "wrong_resumes": 0}),
        };
        assert_eq!(*rules, expected);
    }
}

#[test]
fn every_learning_value_is_accepted_by_set_and_variant() {
    let fixture = Fixture::new(&flat(1));
    for value in [
        "outlier_keep=1",
        "loss_solve=1",
        "prior_early=1",
        "prior_watch_samples=200",
        "prior_watch_m=0.15",
        "torso_far=1",
        "torso_far_m=0.2",
        "floor_self=1",
        "resume_guard=1",
        "resume_jump_m=0.3",
    ] {
        let variant = format!("rules=ridge,gate=turn,{value}");
        for extra in [["--set", value], ["--variant", &variant]] {
            let args = std::iter::once(fixture.0.as_os_str().to_owned())
                .chain(extra.iter().map(OsString::from));
            assert!(parse_args(args).unwrap().is_some(), "{extra:?}");
        }
    }
}
