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

fn output_with_legacy_rules(path: &Path, extra: &[&str]) -> String {
    let mut args = legacy_learning_args().collect::<Vec<_>>();
    args.extend_from_slice(extra);
    output(path, &args)
}

#[test]
fn learning_rules_are_reported_only_by_the_variants_which_use_them() {
    let fixture = Fixture::new(&rows());
    let label = "学習の決まり: ";
    assert!(!output_with_legacy_rules(&fixture.0, &[]).contains(label));
    assert!(!output_with_legacy_rules(&fixture.0, &["--json"]).contains("learning_rules"));
    let text = output(&fixture.0, &[]);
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
    let bytes = output_with_legacy_rules(&fixture.0, &variants);
    assert_eq!(bytes, output_with_legacy_rules(&fixture.0, &variants));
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
fn ridge_turn_losses_match_explicit_step_one() {
    let fixture = Fixture::new(&rows());
    let evaluate = |variant: &str| -> Value {
        let args = [
            "--losses",
            "--json",
            "--set",
            "loss_list_min_s=1",
            "--variant",
            variant,
        ];
        serde_json::from_str(&output(&fixture.0, &args)).unwrap()
    };
    let default = evaluate("step1=ridge,gate=turn");
    let mut explicit = evaluate(concat!(
        "step1=ridge,gate=turn,outlier_keep=1,loss_solve=1,prior_early=1,",
        "torso_far=1,floor_self=1,resume_guard=1"
    ));
    assert_eq!(default["losses"].as_array().unwrap().len(), 1);
    let overrides = explicit["settings"][0]["overrides"]
        .as_object_mut()
        .unwrap();
    for setting in LEGACY_LEARNING_RULE_SETTINGS {
        let (name, _) = setting.split_once('=').unwrap();
        assert_eq!(overrides.remove(name), Some(json!("1")), "{name}");
    }
    assert_eq!(default, explicit);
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
        "resume_side_m=0.2",
        "resume_hold_s=360",
    ] {
        let variant = format!("rules=ridge,gate=turn,{value}");
        for extra in [["--set", value], ["--variant", &variant]] {
            let args = std::iter::once(fixture.0.as_os_str().to_owned())
                .chain(extra.iter().map(OsString::from));
            assert!(parse_args(args).unwrap().is_some(), "{extra:?}");
        }
    }
}

#[test]
fn return_list_replays_each_variant_once_and_is_coordinate_free() {
    let fixture = Fixture::new(&rows());
    let args = [
        "--returns",
        "--json",
        "--variant",
        "off=ridge,gate=turn,resume_guard=0",
        "--variant",
        "on=ridge,gate=turn",
        "--prior",
        "chain",
    ];
    let first = output(&fixture.0, &args);
    let parallel = [&args[..], &["--jobs", "2"]].concat();
    assert_eq!(first, output(&fixture.0, &parallel));
    let json: Value = serde_json::from_str(&first).unwrap();
    let rows = json["returns"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row["night"], 1);
    assert_eq!(row["variant"], "on");
    assert!(row["tracker"].is_string());
    assert_eq!(row["part"], "unknown");
    assert_eq!(row["kind"], "loss");
    assert_eq!(row["at_s"], 6.0);
    assert_eq!(row["length_s"], 2.0);
    assert!((row["jump_cm"].as_f64().unwrap() - 50.0).abs() < 1e-4);
    assert_eq!(row["turn_loss_deg"], 0.0);
    assert_eq!(row["turn_return_deg"], 0.0);
    assert_eq!(row["moved_cm"], 0.0);
    assert_eq!(row["side"], "no_model");
    assert!(row["before_cm"].is_null());
    assert!(row["after_cm"].is_null());
    assert!(row["limit_cm"].is_null());
    assert!(row["suspect_s"].as_f64().is_some_and(|s| s > 10.0));
    assert_eq!(row["misplaced_s"], 0.0);
    assert_eq!(row["ended"], "end");
    assert_eq!(json["summary"][0]["no_model"], 0);
    assert_eq!(json["summary"][1]["no_model"], 1);
    assert!(json["summary"][3]["night"].is_null());
    assert_eq!(json["summary"][3]["no_model"], 1);

    let table = output(&fixture.0, &["--returns"]);
    assert!(table.contains("turn_loss_deg turn_return_deg moved_cm side"));
    assert!(table.contains("total joint 0 0 0 1"));
    assert!(
        output(
            &fixture.0,
            &["--returns", "--json", "--set", "resume_guard=0"]
        )
        .contains("\"returns\": []")
    );
    for conflicting in ["--losses", "--runaways", "--intervals", "--long", "--cv"] {
        let args = std::iter::once(fixture.0.as_os_str().to_owned())
            .chain(["--returns", conflicting].into_iter().map(OsString::from));
        assert!(parse_args(args).is_err(), "{conflicting}");
    }
}
