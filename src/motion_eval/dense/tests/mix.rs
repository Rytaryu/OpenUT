//! LE-33 option combinations and diagnostics from actual mixed target poses.

use std::ffi::OsString;

use super::super::super::runaways::settings;
use super::super::masked::{Seen, replay};
use super::*;

fn parsed(values: &[&str]) -> Result<Options, String> {
    parse_args(values.iter().map(OsString::from)).map(Option::unwrap)
}

#[test]
fn mixture_combinations_are_validated_after_all_global_and_variant_overrides() {
    for values in [
        vec!["night", "--set", "mix_joint=1", "--set", "ood_mix=2"],
        vec!["night", "--set", "ood_mix=2", "--set", "mix_joint=1"],
        vec!["night", "--variant", "m=ridge,mix_joint=1,ood_mix=2"],
        vec!["night", "--variant", "m=ridge,ood_mix=2,mix_joint=1"],
    ] {
        let options = parsed(&values).unwrap();
        let params = options
            .variants
            .first()
            .map_or(&options.params, |v| &v.params);
        assert_eq!((params.ood_mix, params.mix_joint), (2.0, 1.0));
    }
    let inherited = parsed(&[
        "night",
        "--variant",
        "m=ridge,gate=turn,mix_joint=1",
        "--set",
        "ood_mix=2",
    ])
    .unwrap();
    assert_eq!(inherited.variants[0].params.ood_mix, 2.0);
    assert_eq!(inherited.variants[0].params.mix_joint, 1.0);
    for values in [
        vec!["night", "--set", "mix_joint=1"],
        vec!["night", "--variant", "m=ridge,mix_joint=1"],
        vec![
            "night",
            "--set",
            "ood_mix=2",
            "--set",
            "mix_joint=1",
            "--variant",
            "m=ridge,ood_mix=1",
        ],
        // A variant cannot repair an invalid final global combination.
        vec![
            "night",
            "--set",
            "mix_joint=1",
            "--variant",
            "m=ridge,ood_mix=2",
        ],
    ] {
        assert!(parsed(&values).is_err(), "{values:?}");
    }
}

#[test]
fn all_five_mixture_parameters_reject_invalid_values_without_echoing_operands() {
    for value in [
        "ood_mix=3",
        "ood_mix=1.5",
        "ood_mix=NaN",
        "mix_gain=-0.1",
        "mix_gain=100.1",
        "mix_gain=inf",
        "mix_range=0",
        "mix_range=-1",
        "mix_range=NaN",
        "mix_offset_tau_s=-0.1",
        "mix_offset_tau_s=inf",
        "mix_joint=2",
        "mix_joint=NaN",
    ] {
        for args in [
            vec!["private-path", "--set", value],
            vec!["private-path", "--variant", "private=ridge"],
        ] {
            let args: Vec<String> = if args[1] == "--variant" {
                vec![
                    args[0].to_owned(),
                    args[1].to_owned(),
                    format!("private=ridge,{value}"),
                ]
            } else {
                args.iter().map(|v| (*v).to_owned()).collect()
            };
            let error = parse_args(args.into_iter().map(OsString::from)).unwrap_err();
            assert!(!error.contains("private"));
            assert!(!error.contains(value));
        }
    }
    let options = parsed(&[
        "night",
        "--set",
        "ood_mix=2",
        "--set",
        "mix_gain=0",
        "--set",
        "mix_range=0.000001",
        "--set",
        "mix_offset_tau_s=0",
        "--set",
        "mix_joint=1",
    ])
    .unwrap();
    assert_eq!(options.params.mix_gain, 0.0);
    assert_eq!(options.params.mix_offset_tau_s, 0.0);
}

#[test]
fn interval_diagnostics_match_the_actual_mixture_samples_and_are_repeatable() {
    let recording = record(124.0, 100, |t, frame| {
        frame.keep(1);
        sway(t, frame);
        frame.tracker(1).q = yawed(60.0 * (t * 0.31).sin());
    });
    let args = [
        "--dense",
        "30",
        "--lengths",
        "3",
        "--set",
        "ridge_ready_samples=20",
        "--variant",
        "m=ridge,gate=turn,turn_deg=0,ood_mix=2",
    ];
    let options = options(&[&recording], &args);
    let dense = options.dense.as_ref().unwrap();
    let plan = planned(&recording, &args);
    let runs = plan.runs(false, false);
    let variant = &options.variants[0];
    let mut expected = vec![Vec::<(f64, f64)>::new(); runs.len()];
    let measured = replay(&recording.0, &options, variant, None, &runs, &mut |seen| {
        if let Seen::Hidden {
            run,
            sample,
            estimator,
            ..
        } = seen
            && let Some(diagnostic) = estimator.mix_diagnostics(sample.dev)
        {
            let index = runs
                .iter()
                .position(|candidate| std::ptr::eq(candidate, run))
                .unwrap();
            expected[index].push((diagnostic.leverage, diagnostic.hold_weight));
        }
    })
    .unwrap();
    let mut observed = 0;
    let mut empty_intervals = 0;
    for (index, results) in measured.iter().enumerate() {
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].len(), 1);
        let summary = results[0][0].mix.unwrap();
        let samples = &expected[index];
        if samples.is_empty() {
            empty_intervals += 1;
            assert_eq!(summary.leverage_max, None);
            assert_eq!(summary.hold_weight_mean(), None);
        } else {
            observed += samples.len();
            let max = samples.iter().map(|p| p.0).fold(0.0, f64::max);
            let mean = samples.iter().map(|p| p.1).sum::<f64>() / samples.len() as f64;
            assert_eq!(summary.leverage_max, Some(max));
            assert!((summary.hold_weight_mean().unwrap() - mean).abs() < 1e-12);
        }
    }
    assert!(
        observed > 10,
        "trained intervals must actually use a mixture"
    );
    assert!(
        empty_intervals > 0,
        "not-ready intervals must retain null diagnostics"
    );
    let report = report::assemble(
        &options,
        dense,
        vec![settings(variant)],
        vec![report::night(1, plan, &runs, vec![measured]).unwrap()],
    );
    let mut first = Vec::new();
    let mut second = Vec::new();
    report::write_intervals(&report, &mut first).unwrap();
    let again = evaluate(&options, dense).unwrap();
    report::write_intervals(&again, &mut second).unwrap();
    assert_eq!(first, second);
    let lines = json_lines(std::str::from_utf8(&first).unwrap());
    assert!(
        lines
            .iter()
            .any(|row| row["variants"]["m"]["mix_l"].is_number())
    );
    for row in lines {
        assert!(row["variants"]["m"].get("lev_max").is_some());
        assert!(row["variants"]["m"].get("mix_l").is_some());
        assert!(row["hold"].get("lev_max").is_none());
        assert!(row["hold"].get("mix_l").is_none());
    }
}

fn inactive_mixture_intervals_remain_byte_identical(method: &str, gate: &str) {
    let recording = record(36.0, 100, |t, frame| {
        frame.keep(1);
        sway(t, frame);
        frame.tracker(1).q = yawed(60.0 * (t * 0.31).sin());
    });
    let baseline_variant = format!("same={method},gate={gate}");
    let baseline = output(
        &[&recording],
        &[
            "--dense",
            "10",
            "--lengths",
            "3",
            "--intervals",
            "--variant",
            &baseline_variant,
        ],
    );
    assert!(!json_lines(&baseline).is_empty());
    for values in [
        "ood_mix=1,mix_gain=0,mix_range=2,mix_offset_tau_s=5,mix_joint=0",
        "ood_mix=2,mix_gain=100,mix_range=0.0001,mix_offset_tau_s=0,mix_joint=1",
    ] {
        let variant = format!("{baseline_variant},{values}");
        let actual = output(
            &[&recording],
            &[
                "--dense",
                "10",
                "--lengths",
                "3",
                "--intervals",
                "--variant",
                &variant,
            ],
        );
        assert_eq!(actual.as_bytes(), baseline.as_bytes());
        for row in json_lines(&actual) {
            assert!(row["variants"]["same"].get("lev_max").is_none());
            assert!(row["variants"]["same"].get("mix_l").is_none());
        }
    }
}

#[test]
fn score_gate_ignores_all_mixture_values_in_serialized_interval_fields() {
    inactive_mixture_intervals_remain_byte_identical("ridge", "score");
}

#[test]
fn joint_method_omits_mixture_fields_even_with_the_turn_gate() {
    inactive_mixture_intervals_remain_byte_identical("joint", "turn");
}

#[test]
fn leg_diagnostics_are_opt_in_in_text_aggregates_and_intervals() {
    // One tracker cannot establish the torso/ankle fit, so the enabled
    // variant has no measured geometry even when it sends a mixed prediction.
    let recording = record(36.0, 100, |t, frame| {
        frame.keep(1);
        sway(t, frame);
        frame.tracker(1).q = yawed(60.0 * (t * 0.31).sin());
    });
    let mut args = vec![
        "--dense",
        "10",
        "--lengths",
        "3",
        "--set",
        "ood_mix=2",
        "--set",
        "fit_watch=1",
        "--variant",
        "base=ridge,gate=turn",
    ];
    let baseline = evaluated(&[&recording], &args);
    assert!(!baseline.text.contains(" s_k_m leg_used%"));
    args.extend([
        "--variant",
        "try_leg2=ridge,gate=turn,leg=1",
        "--variant",
        "try_leg1=ridge,gate=turn,leg=1,ood_mix=1",
        "--variant",
        "try_leg0=ridge,gate=turn,leg=1,ood_mix=0",
    ]);
    let enabled = evaluated(&[&recording], &args);
    assert!(enabled.text.contains(" s_k_m leg_used%"));
    assert!(enabled.text.lines().any(|line| line.ends_with(" - 0.0")));
    let variants = ["try_leg0", "try_leg1", "try_leg2"];
    let is_enabled = |row: &Value| {
        row["variant"]
            .as_str()
            .is_some_and(|name| variants.contains(&name))
    };
    let groups = enabled.json["groups"].as_array().unwrap();
    for name in variants {
        assert!(groups.iter().any(|row| row["variant"] == name));
    }
    for row in groups {
        if is_enabled(row) {
            assert_eq!(row.get("s_k_m"), Some(&Value::Null));
            assert_eq!(row["leg_used"].as_f64(), Some(0.0));
        } else {
            assert!(row.get("s_k_m").is_none());
            assert!(row.get("leg_used").is_none());
        }
    }

    let mut rows = 0;
    for row in enabled
        .lines
        .iter()
        .filter(|row| row.get("variants").is_some())
    {
        rows += 1;
        for name in variants {
            assert_eq!(row["variants"][name].get("s_k_m"), Some(&Value::Null));
            assert_eq!(row["variants"][name]["leg_used"].as_f64(), Some(0.0));
        }
        assert!(row["variants"]["try_leg0"].get("lev_max").is_none());
        assert!(row["variants"]["base"].get("s_k_m").is_none());
        assert!(row["variants"]["base"].get("leg_used").is_none());
        assert!(row["hold"].get("s_k_m").is_none());
        assert!(row["hold"].get("leg_used").is_none());
    }
    assert!(rows > 0);
}
