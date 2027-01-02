//! Options and the two output forms: LE-26 (8).

use super::*;
use crate::motion_eval::comparison::Cm;

fn parsed(args: &[&str]) -> Result<Options, String> {
    parse_args(args.iter().map(OsString::from)).map(Option::unwrap)
}

/// What the command prints.
fn output(paths: &[&Recording], args: &[&str]) -> String {
    let mut out = Vec::new();
    let mut diagnostics = Vec::new();
    run_with_diagnostics(
        paths
            .iter()
            .map(|path| path.0.clone().into_os_string())
            .chain(std::iter::once("--losses".into()))
            .chain(args.iter().map(Into::into)),
        &mut out,
        &mut diagnostics,
    )
    .unwrap();
    assert!(diagnostics.is_empty());
    String::from_utf8(out).unwrap()
}

#[test]
fn losses_work_with_the_documented_options() {
    let options = parsed(&[
        "night-1",
        "night-2",
        "--losses",
        "--json",
        "--prior",
        "chain",
        "--prior-swap",
        "--set",
        "loss_list_min_s=30",
        "--set",
        "posture_low_m=0.7",
        "--set",
        "posture_stand_m=1.25",
        "--variant",
        "base=ridge,gate=turn",
        "--variant",
        "other=joint",
    ])
    .unwrap();
    assert!(options.losses && options.json && options.prior_swap);
    assert_eq!(options.loss_list_min_s, 30.0);
    assert_eq!(options.long_settings.posture_low_m, 0.7);
    assert_eq!(options.long_settings.posture_stand_m, 1.25);
    let defaults = parsed(&["night", "--losses"]).unwrap();
    assert_eq!(defaults.loss_list_min_s, 10.0);
    assert!(!parsed(&["night"]).unwrap().losses);
}

#[test]
fn losses_reject_other_modes_and_misplaced_or_invalid_values() {
    let modes = [
        "--long",
        "--intervals",
        "--together",
        "--cv",
        "--runaways",
        "--losses",
    ];
    for mode in modes {
        for args in [["night", "--losses", mode], ["night", mode, "--losses"]] {
            assert_eq!(parsed(&args).unwrap_err(), USAGE);
        }
    }
    let set = |setting: &str| parsed(&["night", "--losses", "--set", setting]);
    for (value, valid) in [
        ("0", true),
        ("900", true),
        ("-0.1", false),
        ("900.1", false),
        ("NaN", false),
        ("private", false),
    ] {
        let setting = format!("loss_list_min_s={value}");
        assert_eq!(set(&setting).is_ok(), valid, "{value}");
        if let Err(error) = set(&setting) {
            assert!(!error.contains("private"));
        }
    }
    // The value has no meaning anywhere else.
    let setting = "loss_list_min_s=30";
    assert!(parsed(&["night", "--set", setting]).is_err());
    assert!(parsed(&["night", "--long", "--set", setting]).is_err());
    let variant = |field: &str| {
        let variant = format!("v=ridge,{field}");
        parsed(&["night", "--losses", "--variant", &variant])
    };
    assert!(variant("gate=turn").is_ok());
    for field in [
        setting,
        "posture_low_m=0.7",
        "unseen=low",
        "yaw_drift=1",
        "standby_s=60",
        "standby=hold",
        "long_max_s=60",
    ] {
        assert!(variant(field).is_err(), "{field}");
    }
    // Nor do the intervals of `--long`.
    for setting in [
        "long_step_s=600",
        "long_max_s=900",
        "long_learn_s=300",
        "long_truth_guard_s=5",
    ] {
        assert!(set(setting).is_err(), "{setting}");
    }
    assert!(set("posture_low_m=1.5").is_err());
}

#[test]
fn help_explains_the_losses() {
    let mut out = Vec::new();
    run_with_diagnostics(
        [OsString::from("--help")].into_iter(),
        &mut out,
        &mut Vec::new(),
    )
    .unwrap();
    let help = String::from_utf8(out).unwrap();
    assert!(help.contains(HELP) && help.contains(LOSSES_HELP) && help.contains("[--losses]"));
    for name in [
        "loss_list_min_s",
        "posture_low_m",
        "posture_stand_m",
        "end_mix_l",
        "end_lev",
        "end_s_cm",
    ] {
        assert!(LOSSES_HELP.contains(name), "{name}");
    }
}

/// A value as the text shows it.
fn text(value: &Value) -> String {
    match value {
        Value::Null => "-".to_owned(),
        Value::Number(n) if n.is_f64() => format!("{:.1}", n.as_f64().unwrap()),
        Value::String(text) => text.clone(),
        value => value.to_string(),
    }
}

/// Every value below `value`, in the order of `fields`, with nested objects in
/// the place of their own field.
fn cells(value: &Value, fields: &[(&str, &[&str])]) -> Vec<String> {
    fields
        .iter()
        .flat_map(|(name, inner)| match inner {
            [] => vec![text(&value[*name])],
            inner => inner
                .iter()
                .map(|field| text(&value[*name][*field]))
                .collect(),
        })
        .collect()
}

#[test]
fn text_and_json_have_the_same_numbers() {
    let night = |ended: f64| {
        Recording::new(&rows(80.0, 100, |t, frame| {
            sway(t, frame);
            for tracker in &mut frame.trackers {
                tracker.q = yawed(25.0 * (t * 0.8).sin());
                // A distinctive offset must never reach the output.
                tracker.p[2] -= 3.217_654;
            }
            let hmd = frame.hmd.as_mut().unwrap();
            hmd.p[2] -= 3.217_654;
            if t >= 60.0 {
                hmd.p[1] = 1.234_567;
            }
            if (45.0..ended).contains(&t) {
                frame.tracker(3).st = 4;
                frame.tracker(3).q = yawed(12.0);
            }
        }))
    };
    let [first, second] = [60.3, f64::INFINITY].map(night);
    // Not in alphabetical order.
    let args = [
        "--set",
        "ridge_ready_samples=100",
        "--variant",
        "ridge=ridge,gate=turn",
        "--variant",
        "joint=joint",
        "--prior",
        "chain",
    ];
    let result = evaluate(&options(&[&first, &second], &args)).unwrap();
    let written = |write: &dyn Fn(&mut Vec<u8>)| {
        let mut out = Vec::new();
        write(&mut out);
        String::from_utf8(out).unwrap()
    };
    let plain = written(&|out| report::write_text(&result, out).unwrap());
    let json = written(&|out| report::write_json(&result, out).unwrap());
    let report: Value = serde_json::from_str(&json).unwrap();

    let sources = [
        "recover_cm",
        "ridge_s",
        "joint_s",
        "still_s",
        "ood_s",
        "stop_s",
    ];
    let mut expected: Vec<String> = Vec::new();
    let listed = report["losses"].as_array().unwrap();
    assert_eq!(listed.len(), 2);
    for loss in listed {
        let mut row = cells(
            loss,
            &[
                ("night", &[]),
                ("tracker", &[]),
                ("part", &[]),
                ("start_s", &[]),
                ("length_s", &[]),
                ("end", &[]),
                ("others_s", &["zero", "one", "two_or_more"]),
                ("posture_s", &["low", "sit", "stand", "unknown"]),
                ("hmd_lost_s", &[]),
                ("fast", &[]),
                ("turned_deg", &[]),
                ("yaw_deg", &[]),
                ("tilt_deg", &[]),
                ("far", &[]),
                ("next_loss_s", &[]),
                ("hold_cm", &[]),
            ],
        );
        // The variants keep the order of the command line.
        for name in ["ridge", "joint"] {
            row.extend(cells(&loss["variants"], &[(name, &sources)]));
        }
        expected.push(row.join(" "));
    }
    for row in report["lengths"].as_array().unwrap() {
        let row = cells(
            row,
            &[
                ("length", &[]),
                ("count", &[]),
                ("not_recovered", &[]),
                ("far", &[]),
                ("over_8_deg", &[]),
                ("angles", &[]),
                ("yaw_deg", &["median", "max"]),
                ("tilt_deg", &["median", "max"]),
            ],
        );
        expected.push(row.join(" "));
    }
    let row = cells(
        &report["quarter_hour"],
        &[
            ("high_deg", &["median", "max"]),
            ("low_deg", &["median", "max"]),
            ("losses", &[]),
            ("nights", &[]),
            ("b_deg", &[]),
            ("b_losses", &[]),
        ],
    );
    expected.push(row.join(" "));

    // Below its title and heading, each table has only rows.
    let tables: Vec<Vec<&str>> = plain
        .split("\n\n")
        .skip(1)
        .map(|table| table.lines().collect())
        .collect();
    let shown: Vec<_> = tables.iter().flat_map(|table| &table[2..]).collect();
    assert_eq!(shown, expected.iter().collect::<Vec<_>>());
    for table in &tables {
        let columns = |line: &str| line.replace(" / ", "/").split(' ').count();
        for row in &table[2..] {
            assert_eq!(columns(row), columns(table[1]), "{row}");
        }
    }
    for private in ["1.234", "123.4", "3.217", "321.7", "position", "synthetic"] {
        assert!(!plain.contains(private), "{private}");
        assert!(!report.to_string().contains(private), "{private}");
    }
}

#[test]
fn both_forms_repeat_byte_for_byte_through_the_command() {
    let recording = Recording::new(&rows(60.0, 100, |t, frame| {
        frame.keep(1);
        sway(t, frame);
        if (30.0..45.0).contains(&t) {
            frame.tracker(1).st = 4;
        }
    }));
    let result = evaluate(&options(&[&recording], &[])).unwrap();
    let mut plain = Vec::new();
    report::write_text(&result, &mut plain).unwrap();
    let mut json = Vec::new();
    report::write_json(&result, &mut json).unwrap();
    for (args, expected) in [(&[][..], &plain), (&["--json"], &json)] {
        for _ in 0..2 {
            assert_eq!(output(&[&recording], args).as_bytes(), expected);
        }
    }
}

#[test]
fn last_lost_packet_supplies_json_only_diagnostics_for_enabled_variants() {
    let mut input = rows(156.0, 100, |t, frame| {
        frame.keep(1);
        sway(t, frame);
        let target = frame.tracker(1);
        target.q = yawed(60.0 * (t * 0.31).sin());
        if (116.0..130.0).contains(&t) || (131.0..142.0).contains(&t) || t >= 143.0 {
            target.st = 4;
        }
    });
    for row in &mut input {
        if let Row::Pose(pose) = row
            && pose.t == us(141.9)
        {
            // The final lost packet has no usable orientation. The previous
            // packet's diagnostic must not be re-used at this recovery.
            pose.q = None;
        }
    }
    let recording = Recording::new(&input);
    let opts = options(
        &[&recording],
        &[
            "--set",
            "ridge_ready_samples=20",
            "--variant",
            "plain=ridge,gate=turn,turn_deg=0",
            "--variant",
            "mix=ridge,gate=turn,turn_deg=0,ood_mix=2",
            "--variant",
            "leg=ridge,gate=turn,leg=1,fit_watch=1",
            "--variant",
            "torso=ridge,gate=turn,torso_est=1",
            "--variant",
            "score=ridge,gate=score,ood_mix=2",
        ],
    );
    let mut final_pose = None;
    let mut before_missing = None;
    replay::observe_actual_with_fit(&recording.0, &opts, &opts.variants[1], None, &mut |seen| {
        if let Some((value, _)) = seen.pose
            && base(value.sample.status) == 4
        {
            if value.sample.at_us == us(129.9) {
                final_pose = seen.estimator.loss_diagnostics(value.sample.dev);
            }
            if value.sample.at_us == us(141.8) {
                before_missing = seen.estimator.loss_diagnostics(value.sample.dev);
            }
        }
    })
    .unwrap();
    let expected = final_pose.expect("trained mixture at the last lost pose");
    assert!(expected.leverage.is_some());
    assert!(expected.sigma_m.is_some());
    assert!(
        before_missing.is_some(),
        "the preceding packet had diagnostics"
    );

    let result = evaluate(&opts).unwrap();
    let mut json = Vec::new();
    report::write_json(&result, &mut json).unwrap();
    let decoded: Value = serde_json::from_slice(&json).unwrap();
    let rows = decoded["losses"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["end"], "recovered");
    assert_eq!(rows[1]["end"], "recovered");
    assert_eq!(rows[2]["end"], "end");
    let fields = ["end_mix_l", "end_lev", "end_s_cm"];
    let mixed = &rows[0]["variants"]["mix"];
    assert!((number(&mixed["end_mix_l"]) - expected.hold_weight).abs() < 1e-12);
    assert!((number(&mixed["end_lev"]) - expected.leverage.unwrap()).abs() < 1e-12);
    assert_eq!(
        mixed["end_s_cm"],
        serde_json::to_value(Cm(expected.sigma_m)).unwrap()
    );
    for field in fields {
        for name in ["mix", "leg", "torso"] {
            assert!(rows[0]["variants"][name].get(field).is_some());
            assert_eq!(rows[1]["variants"][name].get(field), Some(&Value::Null));
            assert_eq!(rows[2]["variants"][name].get(field), Some(&Value::Null));
        }
        for row in rows {
            for name in ["plain", "score"] {
                assert!(row["variants"][name].get(field).is_none());
            }
        }
    }

    let mut with_fields = Vec::new();
    report::write_text(&result, &mut with_fields).unwrap();
    let mut without_fields = Vec::new();
    let mut legacy_result = result;
    for loss in &mut legacy_result.losses {
        for variant in loss.variants.values_mut() {
            variant.end = None;
        }
    }
    report::write_text(&legacy_result, &mut without_fields).unwrap();
    assert_eq!(with_fields, without_fields);
}

#[test]
fn a_recording_without_losses_has_an_empty_list() {
    let report = evaluated(&[&Recording::new(&rows(20.0, 100, |_, _| {}))], &[]);
    assert_eq!(report["losses"], Value::Array(Vec::new()));
    assert_eq!(report["lengths"].as_array().unwrap().len(), 3);
    assert_eq!(report["quarter_hour"]["losses"], 0);
    // Without `--variant`, the same method as in the other evaluations.
    assert_eq!(report["variant_order"], serde_json::json!(["joint"]));
}
