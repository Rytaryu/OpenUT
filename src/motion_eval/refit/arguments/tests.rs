use super::*;
use crate::motion_eval::{Options, REFIT_HELP, USAGE, parse_args};
use std::ffi::OsString;

fn options(values: &[&str]) -> Result<Options, String> {
    parse_args(values.iter().map(OsString::from)).map(Option::unwrap)
}

fn close(actual: Vec3, expected: Vec3) {
    assert!(
        (actual - expected).norm() < 1e-12,
        "{actual:?} != {expected:?}"
    );
}

#[test]
fn units_parts_and_fractional_seconds_are_converted_once() {
    for (name, part) in [
        ("torso", Part::Torso),
        ("left", Part::Left),
        ("right", Part::Right),
    ] {
        let spec = parse(&format!("2:1.25:{name}:100/-2/0.5:0/0/0")).unwrap();
        assert_eq!(spec.night, 2);
        assert_eq!(spec.at_us, 1_250_000);
        assert_eq!(spec.part, part);
        assert_eq!(spec.offset_m, Vec3::new(1.0, -0.02, 0.005));
        assert_eq!(spec.rotation, Quat::IDENTITY);
    }
    for (seconds, expected) in [
        ("0", 0),
        ("0.00000049", 0),
        ("0.0000005", 1),
        ("1.23456789", 1_234_568),
    ] {
        assert_eq!(
            parse(&format!("1:{seconds}:left:0/0/0:0/0/0"))
                .unwrap()
                .at_us,
            expected
        );
    }
}

#[test]
fn rotations_are_right_handed_and_use_rz_ry_rx_order() {
    let cases = [
        ("90/0/0", Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 0.0, 1.0)),
        (
            "0/90/0",
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, -1.0),
        ),
        ("0/0/90", Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0)),
        (
            "90/90/0",
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
        ),
    ];
    for (angles, vector, expected) in cases {
        let spec = parse(&format!("1:0:right:0/0/0:{angles}")).unwrap();
        close(spec.rotation.rotate(vector), expected);
    }
}

#[test]
fn malformed_fields_and_nonfinite_values_are_rejected_without_echoing_them() {
    for value in [
        "",
        "1:0:left:0/0/0",
        "1:0:left:0/0/0:0/0/0:extra",
        "0:0:left:0/0/0:0/0/0",
        "-1:0:left:0/0/0:0/0/0",
        "184467440737095516160:0:left:0/0/0:0/0/0",
        "1:-1:left:0/0/0:0/0/0",
        "1:0:Left:0/0/0:0/0/0",
        "1:0:synthetic-private:0/0/0:0/0/0",
        "1:0:left:0/0:0/0/0",
        "1:0:left:0/0/0/0:0/0/0",
        "1:0:left:0//0:0/0/0",
        "1:0:left:0/0/0:0/0",
        "1:0:left:0/0/0:0/0/0/0",
    ] {
        assert_eq!(parse(value).unwrap_err(), ERROR, "{value}");
    }
    for value in ["NaN", "inf", "-inf", "1e999", "", "synthetic-private"] {
        assert_eq!(
            parse(&format!("1:{value}:left:0/0/0:0/0/0")).unwrap_err(),
            ERROR
        );
        for vector in [
            format!("{value}/0/0"),
            format!("0/{value}/0"),
            format!("0/0/{value}"),
        ] {
            assert_eq!(
                parse(&format!("1:0:left:{vector}:0/0/0")).unwrap_err(),
                ERROR
            );
            assert_eq!(
                parse(&format!("1:0:left:0/0/0:{vector}")).unwrap_err(),
                ERROR
            );
        }
    }
}

#[test]
fn time_overflow_is_an_error_instead_of_a_saturated_instant() {
    let below = parse("1:18446744073709:left:0/0/0:0/0/0").unwrap();
    assert!(below.at_us < u64::MAX);
    for seconds in ["18446744073710", "1e100", "1.7976931348623157e308"] {
        assert_eq!(
            parse(&format!("1:{seconds}:left:0/0/0:0/0/0")).unwrap_err(),
            ERROR
        );
    }
}

#[test]
fn every_evaluation_mode_accepts_global_refits_without_requiring_dense() {
    for flags in [
        vec![],
        vec!["--json"],
        vec!["--intervals"],
        vec!["--together"],
        vec!["--cv"],
        vec!["--long"],
        vec!["--long", "--intervals"],
        vec!["--losses"],
        vec!["--runaways"],
        vec!["--dense", "5"],
        vec!["--prior", "chain"],
    ] {
        let mut values = vec![
            "one",
            "two",
            "three",
            "--variant",
            "a=joint",
            "--variant",
            "b=ridge",
        ];
        values.extend(flags);
        values.extend(["--refit", "2:1800:left:0/6/-4:50/0/0"]);
        let options = options(&values).unwrap();
        assert_eq!(
            options.refits,
            [parse("2:1800:left:0/6/-4:50/0/0").unwrap()]
        );
        assert!(options.resolved_refits.is_empty());
        assert!(
            options
                .variants
                .iter()
                .all(|variant| !variant.overrides.contains_key("refit"))
        );
    }
}

#[test]
fn repeated_and_simultaneous_refits_preserve_argument_order() {
    let first = "2:20:left:1/0/0:0/10/0";
    let second = "1:10:torso:0/1/0:10/0/0";
    let third = "2:20:right:0/0/1:0/0/10";
    let options = options(&[
        "--refit", first, "one", "--refit", second, "two", "--refit", third, "--refit", first,
    ])
    .unwrap();
    assert_eq!(
        options.refits,
        [
            parse(first).unwrap(),
            parse(second).unwrap(),
            parse(third).unwrap(),
            parse(first).unwrap()
        ]
    );
}

#[test]
fn missing_values_night_bounds_and_variant_or_set_scope_are_rejected() {
    for args in [
        vec!["one", "--refit"],
        vec!["one", "--refit", "2:0:left:0/0/0:0/0/0"],
        vec!["one", "--refit", "synthetic-private"],
    ] {
        assert_eq!(options(&args).unwrap_err(), ERROR);
    }
    assert!(options(&["one", "--variant", "a=ridge,refit=1"]).is_err());
    assert!(options(&["one", "--set", "refit=1"]).is_err());
    let literal = options(&["--", "--refit"]).unwrap();
    assert!(literal.refits.is_empty());
    assert!(literal.resolved_refits.is_empty());
    assert_eq!(literal.paths, [std::path::PathBuf::from("--refit")]);
}

#[cfg(unix)]
#[test]
fn non_unicode_refit_values_do_not_reach_the_dataset_loader() {
    use std::os::unix::ffi::OsStringExt;
    let args = [
        OsString::from("one"),
        OsString::from("--refit"),
        OsString::from_vec(vec![0xff]),
    ];
    assert_eq!(parse_args(args.into_iter()).unwrap_err(), ERROR);
}

#[test]
fn defaults_remain_empty_and_both_usage_and_help_explain_the_global_option() {
    let default = options(&["one"]).unwrap();
    assert!(default.refits.is_empty());
    assert!(default.resolved_refits.is_empty());
    let mut output = Vec::new();
    crate::motion_eval::run([OsString::from("--help")].into_iter(), &mut output).unwrap();
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains(REFIT_HELP));
    assert!(USAGE.contains("[--refit NIGHT:SECONDS:PART:dx/dy/dz:rx/ry/rz]..."));
    for text in [
        "cm",
        "度",
        "右ねじ",
        "Rz(rz)·Ry(ry)·Rx(rx)",
        "引数の順",
        "すべての評価モード",
        "開始5秒前",
    ] {
        assert!(REFIT_HELP.contains(text), "{text}");
    }
}
