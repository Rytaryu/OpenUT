//! Options and the three output forms: LE-25 (12) and (13).

use std::ffi::OsString;

use openut_space::estimate::StandbyMethod;
use sha2::{Digest, Sha256};

use super::super::super::{HELP, LONG_HELP, USAGE};
use super::*;

fn parsed(args: &[&str]) -> Result<Options, String> {
    parse_args(args.iter().map(OsString::from)).map(Option::unwrap)
}

#[test]
fn long_works_with_the_documented_options() {
    let options = parsed(&[
        "night-1",
        "night-2",
        "--long",
        "--json",
        "--intervals",
        "--prior",
        "chain",
        "--prior-swap",
        "--set",
        "long_step_s=300",
        "--set",
        "long_max_s=60",
        "--set",
        "long_learn_s=600",
        "--set",
        "long_truth_guard_s=0",
        "--set",
        "posture_low_m=0.7",
        "--set",
        "posture_stand_m=1.25",
        "--variant",
        "base=ridge,gate=turn",
        "--variant",
        "other=ridge,unseen=low,yaw_drift=0.5",
        "--variant",
        "last=joint,unseen=none,yaw_drift=60,standby_s=60,standby=follow",
    ])
    .unwrap();
    assert!(options.long && options.json && options.intervals && options.prior_swap);
    assert_eq!(
        options.long_settings,
        LongSettings {
            long_step_s: 300.0,
            long_max_s: 60.0,
            long_learn_s: 600.0,
            long_truth_guard_s: 0.0,
            posture_low_m: 0.7,
            posture_stand_m: 1.25,
        }
    );
    let values: Vec<_> = options
        .variants
        .iter()
        .map(|variant| (variant.unseen, variant.yaw_drift, variant.standby_s))
        .collect();
    assert_eq!(
        values,
        [
            (Unseen::None, 0.0, 0.0),
            (Unseen::Low, 0.5, 0.0),
            (Unseen::None, 60.0, 60.0)
        ]
    );
    let methods: Vec<_> = options.variants.iter().map(|v| v.standby).collect();
    let hold = StandbyMethod::Hold;
    assert_eq!(methods, [hold, hold, StandbyMethod::Follow]);
    assert_eq!(options.variants[1].overrides["unseen"], "low");
    let defaults = parsed(&["night", "--long"]).unwrap().long_settings;
    assert_eq!(defaults, LongSettings::default());
    assert!(!parsed(&["night"]).unwrap().long);
}

#[test]
fn long_rejects_other_modes_and_misplaced_or_invalid_values() {
    for mode in ["--together", "--cv", "--runaways", "--long"] {
        for args in [["night", "--long", mode], ["night", mode, "--long"]] {
            assert_eq!(parsed(&args).unwrap_err(), USAGE);
        }
    }
    let set = |setting: &str| parsed(&["night", "--long", "--set", setting]);
    let variant = |field: &str| {
        let variant = format!("v=ridge,{field}");
        parsed(&["night", "--long", "--variant", &variant])
    };
    for (name, inside, outside) in [
        ("long_step_s", "60", ["59.9", "86400.1"]),
        ("long_max_s", "900", ["59.9", "900.1"]),
        ("long_learn_s", "1", ["0.9", "86400.1"]),
        ("long_truth_guard_s", "60", ["-0.1", "60.1"]),
        ("posture_low_m", "0", ["-0.1", "1.4"]),
        ("posture_stand_m", "3", ["3.1", "0.8"]),
    ] {
        let setting = |value: &str| format!("{name}={value}");
        assert!(set(&setting(inside)).is_ok(), "{name}");
        for value in outside.into_iter().chain(["NaN", "inf", "", "private"]) {
            let error = set(&setting(value)).unwrap_err();
            assert!(!error.contains("private"), "{name}={value}");
        }
        // These values belong to every variant, and only to `--long`.
        assert!(variant(&setting(inside)).is_err(), "{name}");
        assert!(parsed(&["night", "--set", &setting(inside)]).is_err());
    }
    for value in [
        "unseen=unknown",
        "unseen=",
        "yaw_drift=-0.1",
        "yaw_drift=60.1",
        "yaw_drift=NaN",
        "standby_s=59.9",
        "standby_s=840.1",
        "standby_s=-60",
        "standby_s=NaN",
        "standby=joint",
        "standby=",
    ] {
        assert!(variant(value).is_err(), "{value}");
    }
    for value in [
        "unseen=low",
        "unseen=sit",
        "unseen=stand",
        "yaw_drift=1",
        "standby_s=0",
        "standby_s=60",
        "standby_s=840",
        "standby=hold",
        "standby=ridge",
    ] {
        assert!(variant(value).is_ok(), "{value}");
        assert!(set(value).is_err(), "{value}");
        let variant = format!("v=ridge,{value}");
        assert!(parsed(&["night", "--variant", &variant]).is_err());
        assert!(parsed(&["night", "--runaways", "--variant", &variant]).is_err());
    }
}

#[test]
fn help_explains_every_value_of_the_long_evaluation() {
    let mut out = Vec::new();
    run_with_diagnostics(
        [OsString::from("--help")].into_iter(),
        &mut out,
        &mut Vec::new(),
    )
    .unwrap();
    let help = String::from_utf8(out).unwrap();
    assert!(help.contains(HELP) && help.contains(LONG_HELP) && help.contains("[--long]"));
    for name in [
        "long_step_s",
        "long_max_s",
        "long_learn_s",
        "long_truth_guard_s",
        "posture_low_m",
        "posture_stand_m",
        "unseen=low",
        "yaw_drift",
        "standby_s",
        "standby=hold",
        "standby=follow",
        "standby=ridge",
    ] {
        assert!(LONG_HELP.contains(name), "{name}");
    }
}

/// Two short nights whose every interval has both postures and an estimate.
fn nights() -> [Recording; 2] {
    let night = |lost: f64| {
        record(85.0, 100, move |t, frame| {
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
            if t >= lost {
                frame.tracker(3).st = 4;
            }
        })
    };
    [night(f64::INFINITY), night(80.0)]
}

const ARGS: [&str; 8] = [
    "--set",
    "long_learn_s=20",
    "--set",
    "ridge_ready_samples=100",
    "--variant",
    "base=ridge,gate=turn",
    "--variant",
    "hold=joint,gate=turn",
];

/// `ARGS`, and a variant whose trackers go to standby after a minute.
fn with_standby() -> Vec<&'static str> {
    let asleep = "asleep=ridge,gate=turn,standby_s=60,standby=ridge";
    [&ARGS[..], &["--variant", asleep]].concat()
}

/// Lengths and hashes of the output before the standby values existed.
const BEFORE_STANDBY: [(&[&str], usize, &str); 3] = [
    (
        &[],
        34_241,
        "d2c1e49faacc21e68e399c8f0916056288fa7b7c2a2dba18ffb7c74f342a5670",
    ),
    (
        &["--json"],
        228_013,
        "11e1678d2a8fc796fa7199028229c96ff6d346c14e9759a2f4be183e3c482353",
    ),
    (
        &["--intervals"],
        13_352,
        "c8ce26a52d247400fa122e859e0ecbc905a2b781a1de62b0febbb5a61ee64cad",
    ),
];

#[test]
fn output_without_standby_is_unchanged_byte_for_byte() {
    let [first, second] = nights();
    for (form, length, hash) in BEFORE_STANDBY {
        let shown = output(&[&first, &second], &[&ARGS[..], form].concat());
        let actual: String = Sha256::digest(shown.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!((shown.len(), actual.as_str()), (length, hash), "{form:?}");
    }
}

#[test]
fn a_standby_variant_changes_no_other_variant() {
    let [first, second] = nights();
    let plain = evaluated(&[&first, &second], &ARGS);
    let mut mixed = evaluated(&[&first, &second], &with_standby());
    // Rows of text name their variant in the fifth column.
    let others: Vec<_> = mixed
        .text
        .lines()
        .take_while(|line| !line.starts_with("スタンバイのあとの誤差"))
        .filter(|line| !line.starts_with("variant=asleep "))
        .filter(|line| line.split(' ').nth(4) != Some("asleep"))
        .collect();
    assert_eq!(others, plain.text.lines().collect::<Vec<_>>());
    let groups = mixed.json["groups"].as_array_mut().unwrap();
    let count = groups.len();
    groups.retain(|group| group.get("standby").is_none());
    assert_eq!(count - groups.len(), groups.len() / 3);
    assert_eq!(mixed.json["groups"], plain.json["groups"]);
    for (mixed, plain) in mixed.lines.iter_mut().zip(&plain.lines) {
        let asleep = mixed["variants"].as_object_mut().unwrap().remove("asleep");
        assert!(asleep.is_some());
        assert_eq!(mixed, plain);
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

#[test]
fn text_and_json_have_the_same_numbers() {
    let [first, second] = nights();
    let Output {
        text: plain,
        json: report,
        lines,
    } = evaluated(&[&first, &second], &with_standby());
    let night = |row: &Value| match &row["night"] {
        Value::Null => "all".to_owned(),
        night => night.to_string(),
    };
    let fields = |row: &Value, names: &[&str]| -> Vec<String> {
        names.iter().map(|name| text(&row[*name])).collect()
    };
    let mut expected: Vec<Vec<String>> = Vec::new();
    for row in report["nights"].as_array().unwrap() {
        expected.push([vec![night(row)], fields(row, &["slots", "unused_slots"])].concat());
    }
    for row in report["sets"].as_array().unwrap() {
        let names = [
            "set",
            "intervals",
            "shorter_than_60_s",
            "full",
            "reset",
            "reconnect",
            "idle",
            "end",
        ];
        expected.push([vec![night(row)], fields(row, &names)].concat());
    }
    let groups = report["groups"].as_array().unwrap();
    assert!(groups.iter().any(|group| group["posture"] == "sit"));
    type Columns<'a> = Box<dyn Fn(&Value) -> Option<Vec<String>> + 'a>;
    let tables: [Columns<'_>; 6] = [
        Box::new(|group| {
            Some(fields(
                group,
                &[
                    "intervals",
                    "reached_5_min",
                    "reached_10_min",
                    "reached_15_min",
                    "counted_s",
                    "within_5",
                    "within_10",
                    "within_15",
                    "over_15",
                    "over_30",
                    "over_50",
                    "over_100",
                    "over_100_s",
                    "over_30_run_s",
                ],
            ))
        }),
        Box::new(|group| {
            let mut row = fields(group, &["median_cm", "p95_cm"]);
            for elapsed in group["elapsed"].as_array().unwrap() {
                row.extend(fields(elapsed, &["median_cm", "p95_cm"]));
            }
            row.push(text(&group["drift_cm"]));
            Some(row)
        }),
        Box::new(|group| {
            let names = ["count", "median_cm", "p95_cm", "over_1", "over_2", "over_5"];
            Some(fields(&group["still"], &names))
        }),
        Box::new(|group| {
            let names = ["median_cm", "p95_cm", "measured", "unmeasured"];
            Some(fields(&group["end"], &names))
        }),
        Box::new(|group| {
            let sources = group["sources"].as_array()?;
            Some(
                sources
                    .iter()
                    .flat_map(|row| fields(row, &["share", "share_over_30"]))
                    .collect(),
            )
        }),
        Box::new(|group| {
            let names = [
                "intervals",
                "counted_s",
                "found",
                "within_10",
                "over_30",
                "over_100",
                "median_cm",
                "p95_cm",
                "median_deg",
                "p95_deg",
            ];
            Some(fields(group.get("standby")?, &names))
        }),
    ];
    for table in &tables {
        for group in groups {
            let mut row = vec![night(group)];
            row.extend(fields(group, &["set", "part", "posture"]));
            // A variant may itself be called hold.
            row.push(if group["hold"] == true {
                "<hold>".to_owned()
            } else {
                text(&group["variant"])
            });
            if let Some(columns) = table(group) {
                row.extend(columns);
                expected.push(row);
            }
        }
    }
    let shown: Vec<Vec<String>> = plain
        .lines()
        .filter(|line| line.starts_with("all ") || line.starts_with(|c: char| c.is_ascii_digit()))
        .map(|line| line.split(' ').map(str::to_owned).collect())
        .collect();
    assert_eq!(shown, expected);
    // Each table's heading names as many columns as its rows have.
    let mut heading = None;
    for line in plain
        .lines()
        .skip_while(|line| !line.starts_with("区切り:"))
    {
        if let Some((_, columns)) = line.split_once(": ") {
            heading = Some(columns.split(' ').count());
        } else {
            assert_eq!(Some(line.split(' ').count()), heading, "{line}");
        }
    }
    for private in [
        "1.234",
        "123.4",
        "3.217",
        "321.7",
        "position",
        "rotation",
        "synthetic",
    ] {
        assert!(!plain.contains(private), "{private}");
        assert!(!report.to_string().contains(private), "{private}");
        assert!(!Value::Array(lines.clone()).to_string().contains(private));
    }
}

#[test]
fn interval_rows_have_exactly_the_documented_fields() {
    let [first, second] = nights();
    let args = [&ARGS[..], &["--prior", "chain"]].concat();
    let Output {
        json: report,
        lines: rows,
        ..
    } = evaluated(&[&first, &second], &args);
    assert_eq!(rows.len(), 16);
    let keys =
        |value: &Value| -> Vec<String> { value.as_object().unwrap().keys().cloned().collect() };
    let sorted = |names: &[&str]| -> Vec<String> {
        let mut names: Vec<_> = names.iter().map(|name| (*name).to_owned()).collect();
        names.sort_unstable();
        names
    };
    let errors = [
        "within_10",
        "over_30",
        "over_100",
        "over_100_s",
        "over_30_run_s",
        "median_cm",
        "p95_cm",
        "end_cm",
    ];
    let sources = ["ridge_s", "joint_s", "still_s", "ood_s", "stop_s"];
    for row in &rows {
        let mut fields = keys(row);
        fields.sort_unstable();
        assert_eq!(
            fields,
            sorted(&[
                "night",
                "tracker",
                "start_s",
                "learn_min",
                "set",
                "part",
                "length_s",
                "stop",
                "counted_s",
                "hmd_lost_s",
                "posture_s",
                "learned_min",
                "hold",
                "variants",
            ])
        );
        let mut hold = keys(&row["hold"]);
        hold.sort_unstable();
        assert_eq!(hold, sorted(&errors));
        assert_eq!(keys(&row["variants"]), ["base", "hold"]);
        for variant in row["variants"].as_object().unwrap().values() {
            let mut fields = keys(variant);
            fields.sort_unstable();
            assert_eq!(fields, sorted(&[&errors[..], &sources[..]].concat()));
        }
        assert_eq!(
            (&row["start_s"], &row["learn_min"]),
            (&20.0.into(), &0.3.into())
        );
    }
    // The table's totals are the sums of the rows.
    let counted: f64 = rows
        .iter()
        .filter(|row| row["set"] == "feet")
        .map(|row| row["counted_s"].as_f64().unwrap())
        .sum();
    let feet = report["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["set"] == "feet" && group["posture"] == "all")
        .unwrap();
    assert_eq!(feet["night"], Value::Null);
    assert_eq!(feet["counted_s"].as_f64(), Some(counted));
    // Both feet of a night share one interval.
    assert_eq!(feet["intervals"], 2);
}

#[test]
fn every_form_repeats_byte_for_byte_through_the_command() {
    let recording = record(85.0, 100, |t, frame| {
        frame.keep(1);
        sway(t, frame);
    });
    let paths = [&recording];
    let args = ["--set", "long_learn_s=20"];
    let standby = "v=joint,standby_s=60,standby=follow";
    let asleep = [&args[..], &["--variant", standby]].concat();
    assert_eq!(output(&paths, &asleep), output(&paths, &asleep));
    let mut forms = Vec::new();
    for form in [
        &[][..],
        &["--json"],
        &["--intervals"],
        &["--json", "--intervals"],
    ] {
        let args = [&args[..], form].concat();
        let shown = output(&paths, &args);
        assert_eq!(shown, output(&paths, &args));
        forms.push(shown);
    }
    let once = evaluated(&paths, &args);
    assert_eq!(forms[0], once.text);
    assert_eq!(serde_json::from_str::<Value>(&forms[1]).unwrap(), once.json);
    assert_eq!(forms[2].lines().count(), 1);
    // `--intervals` decides the form, as in the other comparisons.
    assert_eq!(forms[2], forms[3]);
}

#[test]
fn an_empty_recording_reports_no_groups() {
    let report = json(&[&record(20.0, 100, |_, _| {})], &[]);
    assert_eq!(report["nights"][0]["unused_slots"], 1);
    assert_eq!(report["groups"], Value::Array(Vec::new()));
}
