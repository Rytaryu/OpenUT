//! Which options go together: LE-30 (8) and (10).

use std::ffi::OsString;

use super::super::super::{DENSE_HELP, HELP, Unseen};
use super::*;

fn parsed(args: &[&str]) -> Result<Options, String> {
    parse_args(args.iter().map(OsString::from)).map(Option::unwrap)
}

fn dense(args: &[&str]) -> Result<DenseSettings, String> {
    parsed(&[&["night", "other", "--dense", "5"], args].concat())
        .map(|options| options.dense.unwrap())
}

#[test]
fn dense_works_with_the_documented_options_in_any_order() {
    let defaults = dense(&[]).unwrap();
    assert_eq!(
        defaults,
        DenseSettings {
            step_us: us(5.0),
            lengths_us: vec![us(10.0), us(30.0)],
            together_feet: false,
            segments: Vec::new(),
            skips: Vec::new(),
            novel_lev: 8.0,
        }
    );
    assert!(parsed(&["night"]).unwrap().dense.is_none());
    let options = parsed(&[
        "--skip",
        "2:0-10.5:C",
        "--segment",
        "try_1=2:139-425",
        "--set",
        "novel_lev=4.5",
        "--set",
        "posture_low_m=0.7",
        "--set",
        "posture_stand_m=1.3",
        "--together-feet",
        "--lengths",
        "90,0.6",
        "--variant",
        "v=ridge,gate=turn,unseen=sit",
        "--json",
        "--intervals",
        "--together",
        "--prior",
        "chain",
        "--prior-swap",
        "one",
        "--dense",
        "1.5",
        "two",
    ])
    .unwrap();
    assert!(options.json && options.intervals && options.together && options.prior_swap);
    assert_eq!(options.variants[0].unseen, Unseen::Sit);
    assert_eq!(options.long_settings.posture_low_m, 0.7);
    assert_eq!(options.long_settings.posture_stand_m, 1.3);
    let range = |from, to| Range {
        night: 2,
        from_us: us(from),
        to_us: us(to),
    };
    assert_eq!(
        options.dense.unwrap(),
        DenseSettings {
            step_us: us(1.5),
            lengths_us: vec![us(0.6), us(90.0)],
            together_feet: true,
            segments: vec![Segment {
                name: "try_1".to_owned(),
                range: range(139.0, 425.0),
            }],
            skips: vec![Skip {
                range: range(0.0, 10.5),
                slot: Some('C'),
            }],
            novel_lev: 4.5,
        }
    );
}

#[test]
fn dense_rejects_other_modes_and_misplaced_or_invalid_values() {
    for mode in ["--cv", "--runaways", "--long", "--losses"] {
        for args in [
            ["a", "b", "c", "--dense", "5", mode],
            ["a", "b", "c", mode, "--dense", "5"],
        ] {
            assert_eq!(parsed(&args).unwrap_err(), USAGE, "{mode}");
        }
    }
    // These mean nothing without `--dense`.
    for args in [
        &["--lengths", "10"][..],
        &["--together-feet"],
        &["--segment", "a=1:0-10"],
        &["--skip", "1:0-10"],
    ] {
        assert_eq!(parsed(&[&["night"], args].concat()).unwrap_err(), USAGE);
        assert!(dense(args).is_ok());
    }
    for value in ["0.9", "30.1", "-5", "1e1", "NaN", "inf", "", "private"] {
        assert_eq!(parsed(&["night", "--dense", value]).unwrap_err(), USAGE);
    }
    for value in ["10,10", "5", "10,", "", "10;30", "private"] {
        assert_eq!(dense(&["--lengths", value]).unwrap_err(), USAGE, "{value}");
    }
    for repeated in [
        &["--dense", "5"][..],
        &["--lengths", "10", "--lengths", "30"],
        &["--together-feet", "--together-feet"],
        &["--segment"],
    ] {
        assert_eq!(dense(repeated).unwrap_err(), USAGE);
    }
    for range in [
        "",
        "1",
        "1:",
        "1:5",
        "1:-5",
        "1:5-",
        "1:5-5",
        "1:9-5",
        "0:0-5",
        "3:0-5",
        "1:0-5-9",
        "1:0-1e2",
        "private:0-5",
    ] {
        for (flag, value) in [
            ("--segment", format!("private={range}")),
            ("--skip", range.to_owned()),
            ("--skip", format!("{range}:A")),
        ] {
            let error = dense(&[flag, &value]).unwrap_err();
            assert!(!error.contains("private"), "{value}");
        }
    }
    for value in ["1:0-5", "=1:0-5", "a b=1:0-5", "日本=1:0-5", "a=1:0-5:A"] {
        assert!(dense(&["--segment", value]).is_err(), "{value}");
    }
    for value in ["1:0-5:", "1:0-5:AB", "1:0-5:A:B", "1:0-5:/"] {
        assert!(dense(&["--skip", value]).is_err(), "{value}");
    }
    // Segments of one night may touch but not overlap, whatever their names.
    let segments = |a, b| dense(&["--segment", a, "--segment", b]);
    assert!(segments("a=1:0-10", "b=1:10-20").is_ok());
    assert!(segments("a=1:0-10", "a=2:0-10").is_ok());
    for (a, b) in [("a=1:0-10", "b=1:9.9-20"), ("a=1:5-6", "a=1:0-10")] {
        assert!(segments(a, b).unwrap_err().contains("重なって"));
    }
    assert!(dense(&["--skip", "1:0-10", "--skip", "1:5-20"]).is_ok());
}

#[test]
fn values_belong_to_the_evaluations_that_use_them() {
    let modes = [
        &[][..],
        &["--dense", "5"],
        &["--long"],
        &["--losses"],
        &["--runaways"],
    ];
    let usable = |more: &[&str]| -> Vec<bool> {
        modes
            .iter()
            .map(|mode| parsed(&[&["night"], *mode, more].concat()).is_ok())
            .collect()
    };
    for (setting, expected) in [
        ("novel_lev=8", [false, true, false, false, false]),
        ("posture_low_m=0.7", [false, true, true, true, false]),
        ("posture_stand_m=1.3", [false, true, true, true, false]),
        ("long_step_s=600", [false, false, true, false, false]),
        ("long_truth_guard_s=5", [false, false, true, false, false]),
        ("loss_list_min_s=30", [false, false, false, true, false]),
    ] {
        assert_eq!(usable(&["--set", setting]), expected, "{setting}");
        // A variant with its own values would get other intervals.
        let variant = format!("v=ridge,{setting}");
        assert_eq!(usable(&["--variant", &variant]), [false; 5], "{setting}");
    }
    for (value, expected) in [
        ("unseen=low", [false, true, true, false, false]),
        ("unseen=sit", [false, true, true, false, false]),
        ("unseen=stand", [false, true, true, false, false]),
        ("unseen=none", [false, true, true, false, false]),
        ("unseen=unknown", [false; 5]),
        ("unseen=", [false; 5]),
        ("yaw_drift=1", [false, false, true, false, false]),
        ("standby_s=60", [false, false, true, false, false]),
        ("standby=ridge", [false, false, true, false, false]),
    ] {
        let variant = format!("v=ridge,{value}");
        assert_eq!(usable(&["--variant", &variant]), expected, "{value}");
        assert_eq!(usable(&["--set", value]), [false; 5], "{value}");
    }
    for value in ["0", "-1", "NaN", "inf", "", "private"] {
        let error = dense(&["--set", &format!("novel_lev={value}")]).unwrap_err();
        assert!(!error.contains("private"), "{value}");
    }
    assert!(dense(&["--set", "posture_low_m=1.4"]).is_err());
}

#[test]
fn help_explains_every_part_of_the_dense_evaluation() {
    let mut out = Vec::new();
    run_with_diagnostics(
        [OsString::from("--help")].into_iter(),
        &mut out,
        &mut Vec::new(),
    )
    .unwrap();
    let help = String::from_utf8(out).unwrap();
    assert!(help.contains(HELP) && help.contains(DENSE_HELP));
    for name in [
        "--dense",
        "--lengths",
        "--together-feet",
        "--segment",
        "--skip",
        "novel_lev",
        "unseen=",
        "posture_low_m",
        "posture_stand_m",
        "in",
        "edge",
        "out",
        "none",
        "block",
    ] {
        assert!(DENSE_HELP.contains(name), "{name}");
    }
}
