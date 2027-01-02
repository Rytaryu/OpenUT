use super::*;

fn parse(values: &[&str]) -> Result<Options, String> {
    parse_args(values.iter().map(OsString::from)).map(Option::unwrap)
}

#[test]
fn variants_inherit_global_settings_and_override_regardless_of_argument_order() {
    let options = parse(&[
        "night",
        "--variant",
        "first=joint,gate=turn,turn_deg=20,runaway=false",
        "--set",
        "turn_deg=5",
        "--set",
        "ridge_mu=0.01",
        "--set",
        "runaway=true",
        "--variant",
        "second=ridge",
    ])
    .unwrap();
    assert_eq!(options.variants.len(), 2);
    let first = &options.variants[0];
    let second = &options.variants[1];
    assert_eq!(first.name, "first");
    assert_eq!(first.method, Method::Joint);
    assert_eq!(first.gate, Gate::Turn);
    assert_eq!(first.params.turn_torso_deg, 20.0);
    assert_eq!(first.params.turn_foot_deg, 20.0);
    assert_eq!(first.params.turn_undecided_deg, 20.0);
    assert_eq!(second.params.turn_torso_deg, 5.0);
    assert_eq!(second.params.turn_foot_deg, 5.0);
    assert_eq!(second.params.turn_undecided_deg, 5.0);
    assert_eq!(second.method, Method::Ridge);
    assert_eq!(second.gate, Gate::Score);
    assert_eq!(first.params.ridge_mu, 0.01);
    assert_eq!(second.params.ridge_mu, 0.01);
    assert!(!first.runaway);
    assert!(second.runaway);
}

#[test]
fn invalid_variants_do_not_echo_operands() {
    for value in [
        "",
        "joint",
        "=joint",
        "private-name=joint",
        "日本語=joint",
        "private=unknown",
        "private=joint,gate=unknown",
        "private=joint,gate=turn,gate=score",
        "private=joint,turn_deg=5,turn_deg=10",
        "private=ridge,unknown=1",
        "private=ridge,ridge_mu=NaN",
        "private=ridge,ridge_slots=99",
        "private=ridge,runaway=1",
        "private=joint,",
        "private=joint,method=ridge",
    ] {
        let error = parse(&["secret-path", "--variant", value]).unwrap_err();
        assert!(!error.contains("private"));
        assert!(!error.contains("secret-path"));
    }
    assert!(
        parse(&[
            "night",
            "--variant",
            "same=joint",
            "--variant",
            "same=ridge"
        ])
        .is_err()
    );
}

#[test]
fn cv_requires_three_nights_and_two_explicit_variants() {
    for values in [
        vec![
            "one",
            "two",
            "--cv",
            "--variant",
            "a=joint",
            "--variant",
            "b=ridge",
        ],
        vec!["one", "two", "three", "--cv", "--variant", "a=joint"],
        vec!["one", "two", "three", "--cv"],
    ] {
        assert!(parse(&values).is_err());
    }
    let options = parse(&[
        "one",
        "two",
        "three",
        "--cv",
        "--variant",
        "a=joint",
        "--variant",
        "b=ridge",
    ])
    .unwrap();
    assert!(options.cv);
}

#[test]
fn advanced_flags_are_single_use_and_operands_after_separator_stay_paths() {
    for flag in ["--json", "--intervals", "--together", "--cv"] {
        assert!(parse(&["night", flag, flag]).is_err());
    }
    let options = parse(&["--intervals", "--together", "--", "--variant", "-night"]).unwrap();
    assert!(options.intervals && options.together);
    assert!(options.variants.is_empty());
    assert_eq!(
        options.paths,
        vec![PathBuf::from("--variant"), PathBuf::from("-night")]
    );
    let legacy = parse(&["night"]).unwrap();
    assert!(!legacy.comparison());
    assert_eq!(legacy.default_variant().method, Method::Joint);
    assert_eq!(legacy.default_variant().gate, Gate::Score);
}

#[test]
fn all_ridge_provisional_names_are_available_per_variant() {
    for setting in [
        "ridge_slots=3",
        "ridge_mu=0.01",
        "ridge_tau_s=600",
        "ridge_solve_s=5",
        "ridge_ready_samples=300",
        "ridge_offset_tau_s=0",
        "ridge_range_margin=0.2",
        "turn_deg=20",
        "ref_guard_hmd_m=2.5",
        "ref_guard_jump_m=0.4",
        "ref_guard_s=2",
        "fit_tau_s=300",
        "offset_tau_s=0",
        "ready_pairs=10",
    ] {
        assert!(
            parse(&["night", "--variant", &format!("v=ridge,{setting}")]).is_ok(),
            "{setting}"
        );
    }
}

fn turn_angles(params: &Params) -> [f64; 3] {
    [
        params.turn_torso_deg,
        params.turn_foot_deg,
        params.turn_undecided_deg,
    ]
}

#[test]
fn part_turn_cli_names_and_alias_apply_in_written_order_with_variant_priority() {
    assert_eq!(
        turn_angles(&parse(&["night"]).unwrap().params),
        [5.0, 10.0, 10.0]
    );
    for (first, second, expected) in [
        ("turn_deg=10", "turn_torso_deg=3", [3.0, 10.0, 10.0]),
        ("turn_torso_deg=3", "turn_deg=10", [10.0, 10.0, 10.0]),
    ] {
        let options = parse(&["night", "--set", first, "--set", second]).unwrap();
        assert_eq!(turn_angles(&options.params), expected);
        let value = format!("test=ridge,gate=turn,{first},{second}");
        let options = parse(&["night", "--variant", &value]).unwrap();
        assert_eq!(turn_angles(&options.variants[0].params), expected);
    }
    let options = parse(&[
        "night",
        "--variant",
        "test=ridge,turn_torso_deg=2.25,turn_foot_deg=0",
        "--set",
        "turn_deg=180",
    ])
    .unwrap();
    assert_eq!(turn_angles(&options.params), [180.0; 3]);
    assert_eq!(turn_angles(&options.variants[0].params), [2.25, 0.0, 180.0]);
}

#[test]
fn part_turn_cli_angles_accept_closed_endpoints_and_decimals_but_reject_invalid_or_duplicate_names()
{
    for name in [
        "turn_deg",
        "turn_torso_deg",
        "turn_foot_deg",
        "turn_undecided_deg",
    ] {
        for value in ["0", "180", "2.25"] {
            let setting = format!("{name}={value}");
            assert!(parse(&["night", "--set", &setting]).is_ok(), "{setting}");
            assert!(
                parse(&["night", "--variant", &format!("test=ridge,{setting}")]).is_ok(),
                "{setting}"
            );
        }
        for value in ["-0.1", "180.1", "NaN", "inf", "private-invalid-angle"] {
            let setting = format!("{name}={value}");
            assert!(parse(&["night", "--set", &setting]).is_err(), "{setting}");
            assert!(
                parse(&["night", "--variant", &format!("test=ridge,{setting}")]).is_err(),
                "{setting}"
            );
        }
        let setting = format!("{name}=10");
        assert!(parse(&["night", "--set", &setting, "--set", &setting]).is_err());
        assert!(
            parse(&[
                "night",
                "--variant",
                &format!("test=ridge,{setting},{setting}")
            ])
            .is_err()
        );
    }
}

#[test]
fn reported_settings_drop_part_angles_that_a_later_turn_deg_replaced() {
    let set = |values: &[(&str, &str)]| -> BTreeMap<String, String> {
        values
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    };
    for (first, second, expected) in [
        (
            "turn_deg=10",
            "turn_torso_deg=3",
            set(&[("turn_deg", "10"), ("turn_torso_deg", "3")]),
        ),
        (
            "turn_torso_deg=3",
            "turn_deg=10",
            set(&[("turn_deg", "10")]),
        ),
    ] {
        let options = parse(&["night", "--set", first, "--set", second]).unwrap();
        assert_eq!(options.overrides, expected);
        let value = format!("test=ridge,{first},{second}");
        let options = parse(&["night", "--variant", &value]).unwrap();
        assert_eq!(options.variants[0].overrides, expected);
        // A variant starts from the global settings, then applies its own.
        let value = format!("test=ridge,{second}");
        let options = parse(&["night", "--set", first, "--variant", &value]).unwrap();
        assert_eq!(options.variants[0].overrides, expected);
    }
    // A replaced name is still a repeated name.
    let repeated = ["turn_foot_deg=3", "turn_deg=10", "turn_foot_deg=4"];
    let mut args = vec!["night"];
    for value in repeated {
        args.extend(["--set", value]);
    }
    assert!(parse(&args).is_err());
    let value = format!("test=ridge,{}", repeated.join(","));
    assert!(parse(&["night", "--variant", &value]).is_err());
}

#[test]
fn part_turn_help_names_the_defaults_alias_and_order() {
    for word in [
        "turn_torso_deg",
        "turn_foot_deg",
        "turn_undecided_deg",
        "turn_deg",
        "既定 5°",
        "既定 10°",
        "書いた順",
        "0〜180°",
    ] {
        assert!(HELP.contains(word), "{word}");
    }
}

#[test]
fn torso_est_accepts_each_mix_value_in_globals_and_variants() {
    for values in [
        vec!["night", "--set", "torso_est=1", "--set", "ood_mix=2"],
        vec!["night", "--set", "ood_mix=2", "--set", "torso_est=1"],
        vec!["night", "--variant", "m=ridge,torso_est=1,ood_mix=2"],
        vec!["night", "--variant", "m=ridge,ood_mix=2,torso_est=1"],
    ] {
        let options = parse(&values).unwrap();
        let params = options
            .variants
            .first()
            .map_or(&options.params, |v| &v.params);
        assert_eq!((params.torso_est, params.ood_mix), (1.0, 2.0));
    }
    let zero = parse(&["night", "--set", "torso_est=1"]).unwrap();
    assert_eq!((zero.params.torso_est, zero.params.ood_mix), (1.0, 0.0));
    let one = parse(&["night", "--set", "ood_mix=1", "--set", "torso_est=1"]).unwrap();
    assert_eq!((one.params.torso_est, one.params.ood_mix), (1.0, 1.0));
    let zero_variant = parse(&["night", "--variant", "m=ridge,torso_est=1,ood_mix=0"]).unwrap();
    assert_eq!(zero_variant.variants[0].params.ood_mix, 0.0);
    let one_variant = parse(&[
        "night",
        "--set",
        "ood_mix=2",
        "--set",
        "torso_est=1",
        "--variant",
        "m=ridge,ood_mix=1",
    ])
    .unwrap();
    assert_eq!(one_variant.variants[0].params.ood_mix, 1.0);
    let error = parse(&["private-night", "--set", "torso_est=2"]).unwrap_err();
    assert!(!error.contains("private-night"));
}

#[test]
fn explicit_zero_and_a_variant_disabling_the_global_torso_are_recorded() {
    let zero = parse(&["night", "--set", "torso_est=0"]).unwrap();
    assert_eq!(zero.params.torso_est, 0.0);
    assert_eq!(
        zero.overrides.get("torso_est").map(String::as_str),
        Some("0")
    );
    let o = parse(&[
        "night",
        "--set",
        "ood_mix=2",
        "--set",
        "torso_est=1",
        "--variant",
        "off=ridge,torso_est=0",
    ])
    .unwrap();
    assert_eq!(o.variants[0].params.torso_est, 0.0);
    assert_eq!(
        o.variants[0].overrides.get("torso_est").map(String::as_str),
        Some("0")
    );
}

#[test]
fn leg_requires_fit_watch_after_resolving_all_overrides() {
    let off = parse(&["night"]).unwrap();
    assert_eq!(off.params.leg, 0.0);
    for values in [
        vec![
            "night",
            "--set",
            "leg=1",
            "--set",
            "fit_watch=1",
            "--set",
            "ood_mix=2",
        ],
        vec![
            "night",
            "--variant",
            "feet=ridge,leg=1,fit_watch=1,ood_mix=2",
        ],
        vec![
            "night",
            "--set",
            "ood_mix=2",
            "--set",
            "fit_watch=1",
            "--variant",
            "feet=ridge,leg=1",
        ],
    ] {
        let opts = parse(&values).unwrap();
        let params = opts.variants.first().map_or(&opts.params, |v| &v.params);
        assert_eq!(
            (params.leg, params.ood_mix, params.fit_watch),
            (1.0, 2.0, 1.0)
        );
    }
    let zero = parse(&["night", "--set", "leg=1", "--set", "fit_watch=1"]).unwrap();
    assert_eq!((zero.params.leg, zero.params.ood_mix), (1.0, 0.0));
    let one = parse(&[
        "night",
        "--variant",
        "feet=ridge,leg=1,fit_watch=1,ood_mix=1",
    ])
    .unwrap();
    assert_eq!(one.variants[0].params.ood_mix, 1.0);
    for values in [
        vec!["night", "--set", "leg=1", "--set", "ood_mix=2"],
        vec!["night", "--variant", "feet=ridge,leg=1,ood_mix=2"],
        vec![
            "night",
            "--set",
            "ood_mix=2",
            "--set",
            "fit_watch=1",
            "--set",
            "leg=1",
            "--variant",
            "feet=ridge,fit_watch=0",
        ],
        vec![
            "night",
            "--variant",
            "feet=ridge,leg=2,fit_watch=1,ood_mix=2",
        ],
    ] {
        assert!(parse(&values).is_err(), "{values:?}");
    }
    assert!(
        parse(&[
            "night",
            "--set",
            "ood_mix=2",
            "--set",
            "fit_watch=1",
            "--set",
            "leg=1",
            "--variant",
            "off=ridge,leg=0,fit_watch=0,ood_mix=0",
        ])
        .is_ok()
    );
}
