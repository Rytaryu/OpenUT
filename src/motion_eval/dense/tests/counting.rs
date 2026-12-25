//! What the tables count: LE-30 (7), and the forms of the output in (10).

use std::collections::BTreeSet;

use super::*;

/// No model ever becomes ready, so the estimate is the fixed position.
const NO_MODEL: [&str; 4] = ["--set", "ready_samples=1000000", "--variant", "v=joint"];

#[test]
fn shares_ends_and_blocks_match_hand_counted_errors() {
    // The tracker moves 40 cm in three steps, first at 30 and again at 330
    // seconds. Of the ten-second intervals, one starts five seconds before it
    // moves and one just as it does. All the others see no movement.
    let recording = record(620.0, 100, |t, frame| {
        frame.keep(1);
        let moved = |from: f64| match t - from {
            ..0.0 => 0.0,
            0.0..2.0 => 0.07,
            2.0..4.0 => 0.25,
            _ => 0.4,
        };
        frame.tracker(1).p[0] = (moved(30.0) + moved(330.0)) as f32;
    });
    let args = [&["--dense", "5", "--lengths", "10"], &NO_MODEL[..]].concat();
    let Output { json, lines, .. } = evaluated(&[&recording], &args);
    // Starts at 5, 10, ... 610.
    assert_eq!(lines.len(), 122);
    let row = |start: f64| lines.iter().find(|row| row["start_s"] == start).unwrap();
    for from in [30.0, 330.0] {
        for (start, motion, within, over) in [
            (from - 5.0, "late", 70.0, 10.0),
            (from, "moving", 20.0, 60.0),
        ] {
            let row = row(start);
            assert_eq!(row["motion"], motion);
            assert_eq!(row["block"], (start / 300.0).floor() as u64);
            for errors in [&row["hold"], &row["variants"]["v"]] {
                assert_eq!(errors["within_10"], within);
                assert_eq!(errors["over_30"], over);
                assert_eq!(errors["end_cm"], 40.0);
            }
        }
    }
    let part = ("part", "unknown".into());
    for (variant, worse) in [("hold", Value::Null), ("v", 0.0.into())] {
        // Time adds up before the shares: 7 + 2 of 20 seconds, twice.
        for (motion, intervals, blocks, end, p95, within, over) in [
            ("moving", 4, 2, 40.0, 40.0, 45.0, 35.0),
            ("late", 2, 2, 40.0, 40.0, 70.0, 10.0),
            ("still", 118, 3, 0.0, 0.0, 100.0, 0.0),
            ("all", 122, 3, 0.0, 0.0, 98.2, 1.1),
        ] {
            let group = group(
                &json,
                &[
                    ("motion", motion.into()),
                    ("variant", variant.into()),
                    part.clone(),
                ],
            );
            assert_eq!(group["intervals"], intervals, "{motion}");
            assert_eq!(group["blocks"], blocks, "{motion}");
            assert_eq!(group["end_cm"], end, "{motion}");
            assert_eq!(group["end_p95_cm"], p95, "{motion}");
            assert_eq!(group["within_10"], within, "{motion}");
            assert_eq!(group["over_30"], over, "{motion}");
            assert_eq!(group["worse_end_by_10cm"], worse, "{motion}");
        }
    }
}

#[test]
fn an_end_is_worse_from_ten_centimetres_on() {
    use super::super::report::ends_worse;
    for hold in [0.0, 0.2, 1.7] {
        assert!(ends_worse(hold + 0.10, hold));
        assert!(ends_worse(hold + 0.5, hold));
        assert!(!ends_worse(hold + 0.0999, hold));
        assert!(!ends_worse(hold, hold));
        assert!(!ends_worse(0.0, hold + 0.10));
    }
}

/// Two nights with every kind of table row that a short recording can have.
fn nights() -> [Recording; 2] {
    let body = |t: f64, frame: &mut Frame| {
        sway(t, frame);
        frame.tracker(2).q = yawed(40.0 * (t * 0.31).sin());
        frame.tracker(3).q = yawed(35.0 * (t * 0.43).cos());
    };
    [
        // The head walks away from the body, and the estimate follows it.
        record(100.0, 100, move |t, frame| {
            body(t, frame);
            let away = ((t - 70.0) * 0.5).clamp(0.0, 0.8);
            frame.hmd.as_mut().unwrap().p[0] += away as f32;
        }),
        // It stands still first. The head gets lower, and one foot is lost for
        // a moment.
        record(50.0, 100, move |t, frame| {
            if t > 25.0 {
                body(t - 25.0, frame);
            }
            if t > 35.0 {
                frame.hmd.as_mut().unwrap().p[1] -= 0.5;
            }
            if (42.0..42.5).contains(&t) {
                frame.tracker(3).st = 4;
            }
        }),
    ]
}

const ALL_FORMS: [&str; 18] = [
    "--dense",
    "5",
    "--lengths",
    "3,10",
    "--together",
    "--together-feet",
    "--segment",
    "walk=1:70-90",
    "--skip",
    "2:20-25:A",
    "--set",
    "ridge_ready_samples=100",
    "--set",
    "ready_samples=100",
    "--variant",
    "a=ridge,gate=turn",
    "--variant",
    "b=joint,unseen=sit",
];

/// How the text shows a JSON value.
fn text(value: &Value) -> String {
    match value {
        Value::Null => "-".to_owned(),
        Value::String(text) => text.clone(),
        value => value.to_string(),
    }
}

fn with_tenth(value: &Value) -> String {
    value
        .as_f64()
        .map_or_else(|| "-".to_owned(), |value| format!("{value:.1}"))
}

#[test]
fn text_json_and_interval_rows_have_the_same_numbers() {
    let nights = nights();
    let Output {
        text: table,
        json,
        lines,
    } = evaluated(&[&nights[0], &nights[1]], &ALL_FORMS);
    let mut expected: Vec<String> = Vec::new();
    for row in json["counts"].as_array().unwrap() {
        let reasons = [
            "state",
            "gap",
            "unknown_transform",
            "position_jump",
            "speed",
            "hmd_distance",
            "coverage",
            "invalid_pose",
        ];
        let numbers = ["starts", "used", "skipped"].map(|name| text(&row[name]));
        expected.push(format!(
            "{} {} {} {} {}",
            row["night"],
            text(&row["tracker"]),
            row["length_s"].as_f64().unwrap(),
            numbers.join(" "),
            reasons.map(|name| text(&row["rejected"][name])).join(" ")
        ));
    }
    for row in json["feet"].as_array().unwrap() {
        expected.push(format!(
            "{} {} {}",
            row["night"],
            row["length_s"].as_f64().unwrap(),
            row["without_torso"]
        ));
    }
    let groups = json["groups"].as_array().unwrap();
    for row in groups {
        let night = if row["night"].is_null() {
            "all".to_owned()
        } else {
            text(&row["night"])
        };
        let names = ["part", "segment", "novel", "posture", "motion"].map(|name| text(&row[name]));
        let variant = if row["hold"] == true {
            "<hold>".to_owned()
        } else {
            text(&row["variant"])
        };
        let numbers = [
            "end_cm",
            "end_p95_cm",
            "within_10",
            "over_30",
            "worse_end_by_10cm",
        ];
        expected.push(format!(
            "{night} {} {} {} {variant} {} {} {}",
            text(&row["set"]),
            row["length_s"].as_f64().unwrap(),
            names.join(" "),
            row["intervals"],
            row["blocks"],
            numbers.map(|name| with_tenth(&row[name])).join(" ")
        ));
    }
    let is_row =
        |line: &&str| line.starts_with(|c: char| c.is_ascii_digit()) || line.starts_with("all ");
    let actual: Vec<_> = table.lines().filter(is_row).collect();
    assert_eq!(actual, expected);
    for part in [
        "記録の数=2 間隔(秒)=5 長さ(秒)=3,10 novel_lev=8 posture_low_m=0.8 posture_stand_m=1.4",
        "\nsegment: walk=1:70-90\n",
        "\nskip: 2:20-25:A\n",
        "\nvariant=a method=ridge gate=turn runaway=false set={",
        "\"unseen\": \"sit\"",
    ] {
        assert!(table.contains(part), "{part}\n{table}");
    }
    assert_eq!(json["values"]["segments"][0]["name"], "walk");
    assert_eq!(json["values"]["skips"][0]["slot"], "A");

    // The rows of the intervals lead to the same groups.
    let mut worse_seen = 0.0_f64;
    for group in groups {
        let same = |row: &&Value| {
            let is = |name: &str| group[name] == "all" || group[name] == row[name];
            (group["night"].is_null() || group["night"] == row["night"])
                && ["set", "length_s", "part", "segment"]
                    .iter()
                    .all(|name| group[*name] == row[*name])
                && is("novel")
                && is("posture")
                && (is("motion") || (group["motion"] == "moving" && row["motion"] == "late"))
        };
        let rows: Vec<_> = lines.iter().filter(same).collect();
        assert_eq!(group["intervals"], rows.len());
        let blocks: BTreeSet<_> = rows
            .iter()
            .map(|row| (row["night"].to_string(), row["block"].to_string()))
            .collect();
        assert_eq!(group["blocks"], blocks.len());
        let hold = group["hold"] == true;
        let errors = |row: &Value| {
            if hold {
                row["hold"].clone()
            } else {
                row["variants"][group["variant"].as_str().unwrap()].clone()
            }
        };
        // Equal lengths have equal weights. The rows are rounded to a tenth.
        for share in ["within_10", "over_30"] {
            let sum: f64 = rows
                .iter()
                .map(|row| errors(row)[share].as_f64().unwrap())
                .sum();
            let mean = sum / rows.len() as f64;
            assert!(
                (mean - group[share].as_f64().unwrap()).abs() < 0.11,
                "{share}"
            );
        }
        let end = |errors: &Value| errors["end_cm"].as_f64().unwrap();
        // Rounding may hide which side of 10 cm a difference is on.
        let worse = |limit: f64| {
            let differences = rows.iter().map(|row| end(&errors(row)) - end(&row["hold"]));
            let worse = differences
                .filter(|difference| *difference >= limit)
                .count();
            worse as f64 * 100.0 / rows.len() as f64
        };
        if hold {
            assert!(group["worse_end_by_10cm"].is_null());
        } else {
            let share = group["worse_end_by_10cm"].as_f64().unwrap();
            assert!(worse(10.15) - 0.06 <= share && share <= worse(9.85) + 0.06);
            worse_seen = worse_seen.max(share);
        }
    }
    assert!(worse_seen > 0.0);
    // Every kind of division appears.
    for (column, values) in [
        ("set", &["one", "feet", "all"][..]),
        ("part", &["torso", "foot", "unknown"]),
        ("novel", &["in", "out", "none"]),
        ("posture", &["sit", "stand"]),
        ("motion", &["still", "moving", "late"]),
    ] {
        for value in values {
            assert!(groups.iter().any(|g| g[column] == *value), "{value}");
        }
    }
}

#[test]
fn interval_rows_have_exactly_the_documented_columns() {
    let nights = nights();
    let args = [
        &ALL_FORMS[..],
        &["--prior", "chain", "--set", "prior_min_samples=100"],
    ]
    .concat();
    // The second night twice, so that a record of the previous one is used.
    let lines = evaluated(&[&nights[1], &nights[1]], &args).lines;
    let columns = |value: &Value| -> BTreeSet<String> {
        value.as_object().unwrap().keys().cloned().collect()
    };
    let set = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
    let row_columns: BTreeSet<String> = set(&[
        "night",
        "tracker",
        "length_s",
        "start_s",
        "learn_min",
        "motion",
        "together",
        "set",
        "part",
        "novel",
        "segment",
        "posture",
        "block",
        "hold",
        "variants",
    ]);
    let hold: BTreeSet<String> = set(&["mean_cm", "end_cm", "max_cm", "over_30", "within_10"]);
    let variant: BTreeSet<String> = set(&[
        "model",
        "ridge",
        "used",
        "refs",
        "reason",
        "score_cm",
        "mean_cm",
        "end_cm",
        "max_cm",
        "clamped",
        "switched",
        "fixing",
        "turn_s",
        "turn_deg",
        "switches",
        "model_swaps",
        "swap_cm",
        "ood_s",
        "guard",
        "over_30",
        "within_10",
        "part",
        "prior",
        "hip",
    ]);
    let mut order = Vec::new();
    for row in &lines {
        assert_eq!(columns(row), row_columns);
        assert_eq!(columns(&row["hold"]), hold);
        let variants = row["variants"].as_object().unwrap();
        assert_eq!(variants.keys().collect::<Vec<_>>(), ["a", "b"]);
        for errors in variants.values() {
            assert_eq!(columns(errors), variant);
        }
        assert_eq!(row["together"] == true, row["set"] == "all");
        let set = ["one", "feet", "all"]
            .iter()
            .position(|set| row["set"] == *set);
        order.push((
            row["night"].as_u64(),
            set,
            row["tracker"].as_str(),
            row["length_s"].as_f64().map(f64::to_bits),
            row["start_s"].as_f64().map(f64::to_bits),
        ));
    }
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn every_form_repeats_byte_for_byte_without_coordinates() {
    // Coordinates that no distance or time can produce.
    let recording = record(40.0, 100, |t, frame| {
        frame.keep(2);
        sway(t, frame);
        let shift = |p: &mut [f32; 3]| {
            p[0] += 1234.567;
            p[2] -= 7654.321;
        };
        shift(&mut frame.hmd.as_mut().unwrap().p);
        for tracker in &mut frame.trackers {
            shift(&mut tracker.p);
        }
    });
    let args = ["--dense", "10", "--variant", "a=ridge,gate=turn"];
    for form in [&[][..], &["--json"], &["--intervals"]] {
        let args = [&args[..], form].concat();
        let first = output(&[&recording], &args);
        assert_eq!(first, output(&[&recording], &args));
        assert!(first.len() > 500, "{first}");
        for private in ["1234", "7654", "openut-long-test"] {
            assert!(!first.contains(private), "{private}");
        }
    }
}

#[test]
fn a_recording_without_a_usable_start_has_no_groups() {
    let recording = record(20.0, 100, |_, _| {});
    let args = ["--dense", "5", "--lengths", "30"];
    let Output { text, json, lines } = evaluated(&[&recording], &args);
    assert_eq!(json["groups"], Value::Array(Vec::new()));
    assert!(lines.is_empty());
    assert!(text.lines().last().unwrap().starts_with("誤差: "));
    for row in json["counts"].as_array().unwrap() {
        assert_eq!((&row["starts"], &row["used"]), (&5.into(), &0.into()));
        assert_eq!(row["rejected"]["coverage"], 5);
    }
}
