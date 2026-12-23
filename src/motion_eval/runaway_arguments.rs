use super::*;

fn parse(values: &[&str]) -> Result<Option<Options>, String> {
    parse_args(values.iter().map(OsString::from))
}

#[test]
fn runaways_accept_json_variants_global_settings_and_both_prior_modes() {
    for mode in ["chain", "cyclic"] {
        let options = parse(&[
            "night.jsonl",
            "--runaways",
            "--json",
            "--variant",
            "base=ridge,gate=turn",
            "--variant",
            "both=ridge,runaway=true",
            "--set",
            "runaway_label_far_m=4.25",
            "--set",
            "runaway_rule=2",
            "--prior",
            mode,
            "--prior-swap",
        ])
        .unwrap()
        .unwrap();
        assert!(options.runaways && options.json && options.prior_swap);
        assert_eq!(options.runaway_label_far_m, 4.25);
        assert_eq!(options.variants.len(), 2);
        assert!(!options.variants[0].runaway);
        assert!(options.variants[1].runaway);
        assert_eq!(options.overrides["runaway_label_far_m"], "4.25");
        assert_eq!(options.variants[0].overrides["runaway_rule"], "2");
    }
}

#[test]
fn runaways_reject_incompatible_modes_before_their_own_validation() {
    for mode in ["--intervals", "--together", "--cv"] {
        for flags in [["--runaways", mode], [mode, "--runaways"]] {
            assert_eq!(
                parse(&["night.jsonl", flags[0], flags[1]]).unwrap_err(),
                USAGE
            );
        }
    }
    assert_eq!(
        parse(&["night.jsonl", "--runaways", "--runaways"]).unwrap_err(),
        USAGE
    );
    assert_eq!(
        parse(&["night.jsonl", "--runaways", "--prior-swap"]).unwrap_err(),
        USAGE
    );
}

#[test]
fn label_threshold_is_global_finite_positive_and_does_not_become_a_variant_parameter() {
    let default = parse(&["night.jsonl", "--runaways"]).unwrap().unwrap();
    assert_eq!(default.runaway_label_far_m, 3.0);
    for value in ["0", "-0", "-1", "NaN", "inf", "-inf", "1e999", "", "no"] {
        assert!(
            parse(&[
                "night.jsonl",
                "--runaways",
                "--set",
                &format!("runaway_label_far_m={value}")
            ])
            .is_err(),
            "{value}"
        );
    }
    assert!(
        parse(&[
            "night.jsonl",
            "--runaways",
            "--set",
            "runaway_label_far_m=3",
            "--set",
            "runaway_label_far_m=4"
        ])
        .is_err()
    );
    for prefix in [vec!["night.jsonl"], vec!["night.jsonl", "--runaways"]] {
        let mut args = prefix;
        args.extend(["--variant", "test=ridge,runaway_label_far_m=4"]);
        assert_eq!(parse(&args).unwrap_err(), VARIANT_ERROR);
    }
}

#[test]
fn runaways_flag_preserves_operand_separator_and_describes_the_new_modes() {
    let options = parse(&["--", "--runaways"]).unwrap().unwrap();
    assert!(!options.runaways);
    assert_eq!(options.paths, [PathBuf::from("--runaways")]);
    let mut out = Vec::new();
    run([OsString::from("--help")].into_iter(), &mut out).unwrap();
    let help = String::from_utf8(out).unwrap();
    assert!(help.contains(RUNAWAYS_HELP));
    assert!(help.contains("[--runaways]"));
    assert!(RUNAWAYS_HELP.contains("--intervals、--together、--cv とは併用できません"));
    assert!(RUNAWAYS_HELP.contains("--set runaway_label_far_m=3.0"));
    assert!(RUNAWAYS_HELP.contains("--variant 内では指定できません"));
}

#[test]
fn runaways_dispatches_before_comparison_without_echoing_input_paths_or_headers() {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "synthetic-private-eval-path-{}-{}.jsonl",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let row = crate::motion_record::Row::Header(crate::motion_record::Header::new(
        "test", "synthetic-private-session".to_owned(), 0, None,
        serde_json::from_value(serde_json::json!({
            "send_velocity": false, "angular_velocity": "off", "extra_prediction_ms": 0, "stop_horizon_ms": 0,
        })).unwrap(),
    ));
    let mut bytes = serde_json::to_vec(&row).unwrap();
    bytes.push(b'\n');
    std::fs::write(&path, bytes).unwrap();
    let flags = [
        "--runaways",
        "--variant",
        "v=ridge,gate=turn,runaway=true",
        "--prior",
        "chain",
        "--prior-swap",
    ];
    let mut json = Vec::new();
    let mut diagnostics = Vec::new();
    let mut args = vec![path.clone().into_os_string(), OsString::from("--json")];
    args.extend(flags.iter().map(OsString::from));
    run_with_diagnostics(args.into_iter(), &mut json, &mut diagnostics).unwrap();
    let parsed: serde_json::Value = serde_json::from_slice(&json).unwrap();
    assert!(parsed.get("labels").is_some());
    assert!(parsed.get("entries").is_some());
    assert!(parsed.get("summaries").is_some());
    assert!(parsed.get("scenarios").is_none());
    let mut text = Vec::new();
    let mut args = vec![path.clone().into_os_string()];
    args.extend(flags.iter().map(OsString::from));
    run_with_diagnostics(args.into_iter(), &mut text, &mut diagnostics).unwrap();
    for output in [&json, &text] {
        let output = String::from_utf8_lossy(output);
        assert!(!output.contains("synthetic-private"));
        assert!(!output.contains(path.to_str().unwrap()));
    }
    assert!(diagnostics.is_empty());
    std::fs::remove_file(path).unwrap();
}
