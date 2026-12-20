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
    assert_eq!(first.params.turn_deg, 20.0);
    assert_eq!(second.params.turn_deg, 5.0);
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
