//! Changes between the ridge model and the per-reference models, counted on
//! synthetic losses whose HMD height leaves and re-enters the learned range.

use super::*;
use serde_json::Value;

fn output(path: &Path, extra: &[&str]) -> Vec<u8> {
    let args = std::iter::once(path.as_os_str().to_owned()).chain(extra.iter().map(OsString::from));
    let mut out = Vec::new();
    let mut diagnostics = Vec::new();
    run_with_diagnostics(args, &mut out, &mut diagnostics).unwrap();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    out
}

/// One tracker and the HMD. The tracker turns during learning and rests in the
/// first ten-second window (30 s). In the second (60 s) it turns by 15 degrees
/// after one second. `raised` lists the seconds, end exclusive, with the HMD 0.35 m
/// above every learned height, which only the ridge treats as outside its range.
fn rows(raised: &[(u64, u64)]) -> Vec<Row> {
    let mut rows = vec![header(), space(0)];
    for tick in 0..=750 {
        let t = tick * 100_000;
        let second = t / 1_000_000;
        let height = if raised
            .iter()
            .any(|&(start, end)| (start..end).contains(&second))
        {
            2.1
        } else {
            1.75
        };
        let mut reference = vr(t, [0.0, height, 0.0], [1.0, 0.0, 0.0, 0.0]);
        if let Row::Vr(vr) = &mut reference {
            vr.dev.truncate(1);
        }
        rows.push(reference);
        let degrees: f64 = match second {
            30..40 | 60 => 0.0,
            61.. => 15.0,
            _ => 20.0 * (t as f64 / 1_000_000.0).sin(),
        };
        let q = Quat::yaw(degrees.to_radians());
        rows.push(pose(t, 'A', 1, [0.0, 1.0, 0.0], q32(q), 2));
    }
    rows
}

const SETUP: [&str; 18] = [
    "--set",
    "settle_s=0",
    "--set",
    "ready_samples=1",
    "--set",
    "ready_pairs=1",
    "--set",
    "ridge_ready_samples=1",
    "--set",
    "ridge_solve_s=1",
    "--variant",
    "back=ridge,gate=turn",
    "--variant",
    "stay=ridge,gate=turn,turn_ood=1",
    "--variant",
    "stop=ridge,gate=turn,turn_ood=0",
    "--variant",
    "joint=joint,gate=turn",
];

fn arguments<'a>(extra: &[&'a str]) -> Vec<&'a str> {
    SETUP.iter().chain(extra).copied().collect()
}

fn intervals(rows: &[Row]) -> Vec<Value> {
    let fixture = Fixture::new(rows);
    String::from_utf8(output(&fixture.0, &arguments(&["--intervals"])))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn variants(rows: &[Value], start_s: f64) -> &Value {
    let row = rows
        .iter()
        .find(|row| row["length_s"] == 10.0 && row["start_s"] == start_s)
        .expect("the synthetic recording has both ten-second windows");
    &row["variants"]
}

#[test]
fn model_swaps_match_the_number_of_times_the_loss_left_and_reentered_the_range() {
    for (raised, crossings) in [
        (vec![], 0),
        (vec![(63, 75)], 1),
        (vec![(63, 64)], 2),
        (vec![(63, 64), (65, 66), (67, 75)], 5),
        (vec![(63, 64), (65, 66), (67, 68)], 6),
    ] {
        let rows = intervals(&rows(&raised));
        let turned = variants(&rows, 60.0);
        let back = &turned["back"];
        assert_eq!(back["used"], "ridge");
        assert_eq!(back["model_swaps"], crossings, "{raised:?} {back}");
        assert_eq!(back["switches"], crossings, "{raised:?} {back}");
        let stay = &turned["stay"];
        assert_eq!(stay["model_swaps"], crossings.min(1), "{raised:?} {stay}");
        for value in [back, stay] {
            // The first departure starts at the ridge output, while the joint
            // prediction follows the raised HMD. Published in centimetres.
            if crossings == 0 {
                assert!(value["swap_cm"].is_null(), "{value}");
            } else {
                let offset = value["swap_cm"].as_f64().unwrap();
                assert!((20.0..=40.0).contains(&offset), "{value}");
            }
            // Entering after the initial still hold already set this flag.
            assert_eq!(value["switched"], true);
        }
        // Stopping outside the range and the joint method use one kind only.
        for name in ["stop", "joint"] {
            assert_eq!(turned[name]["model"], true);
            assert_eq!(turned[name]["switches"], 0, "{name}");
            assert_eq!(turned[name]["model_swaps"], 0, "{name}");
            assert!(turned[name]["swap_cm"].is_null(), "{name}");
        }
        // Without a turn, the tracker keeps holding and selects no model.
        for value in variants(&rows, 30.0).as_object().unwrap().values() {
            assert_eq!(value["model"], false);
            assert!(value["used"].is_null());
            assert_eq!(value["switches"], 0);
            assert_eq!(value["model_swaps"], 0);
            assert!(value["swap_cm"].is_null());
        }
    }
}

#[test]
fn a_calibration_inside_the_interval_leaves_no_model_to_continue_the_count() {
    // The reset discards every model of the masked tracker, which cannot learn
    // again before the interval ends. Later crossings therefore add nothing.
    let mut rows = rows(&[(63, 64), (65, 66), (67, 68)]);
    let Row::Space(mut calibration) = space(65_500_000) else {
        unreachable!()
    };
    calibration.cause = mr::SpaceCause::Calibration;
    rows.push(Row::Space(calibration));
    rows.sort_by_key(|row| row.t().unwrap_or(0));
    let rows = intervals(&rows);
    assert_eq!(variants(&rows, 60.0)["back"]["model_swaps"], 3);
}

#[test]
fn comparison_reports_repeated_swaps_without_changing_the_optionless_output() {
    let fixture = Fixture::new(&rows(&[(63, 64), (65, 66), (67, 68)]));
    let args = arguments(&["--json"]);
    let json = output(&fixture.0, &args);
    assert_eq!(json, output(&fixture.0, &args));
    let summary: Value = serde_json::from_slice(&json).unwrap();
    let group = |variant: &str, hold: bool| {
        summary["scenarios"][0]["groups"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| {
                row["night"].is_null()
                    && row["tracker"] == "all"
                    && row["length_s"] == 10.0
                    && row["variant"] == variant
                    && row["hold"] == hold
            })
            .unwrap()
    };
    for (variant, hold, fraction, maximum) in [
        ("back", false, 0.5, 6),
        ("stay", false, 0.0, 1),
        ("stop", false, 0.0, 0),
        ("joint", false, 0.0, 0),
        ("hold", true, 0.0, 0),
    ] {
        let row = group(variant, hold);
        assert_eq!(row["intervals"], 2);
        assert_eq!(row["repeated_swaps_fraction"], fraction, "{row}");
        assert_eq!(row["max_model_swaps"], maximum, "{row}");
    }

    let args = arguments(&[]);
    let text = output(&fixture.0, &args);
    assert_eq!(text, output(&fixture.0, &args));
    let text = String::from_utf8(text).unwrap();
    let heading = text
        .lines()
        .find(|line| line.starts_with("夜 tracker 秒 方式"))
        .unwrap();
    assert!(heading.ends_with(" 行き来2回以上の区間% 行き来の最大回数"));
    for (prefix, end) in [
        ("all all 10.0 back 2 ", " 50.0% 6"),
        ("all all 10.0 stay 2 ", " 0.0% 1"),
        ("all all 10.0 <hold> 2 ", " 0.0% 0"),
    ] {
        let line = text.lines().find(|line| line.starts_with(prefix)).unwrap();
        assert!(line.ends_with(end), "{line}");
        // "A / 1" would split into three columns, but "all" keeps one each.
        assert_eq!(line.split(' ').count(), heading.split(' ').count());
    }

    for args in [vec![], vec!["--json"]] {
        let plain = String::from_utf8(output(&fixture.0, &args)).unwrap();
        for absent in ["行き来", "model_swaps", "repeated_swaps", "swap_cm"] {
            assert!(!plain.contains(absent), "{absent}");
        }
    }
    for private in ["position", "rotation", "\"p\"", "\"q\""] {
        assert!(!std::str::from_utf8(&json).unwrap().contains(private));
    }
}

#[test]
fn help_explains_the_counts_and_the_offset() {
    for word in ["switches", "model_swaps", "swap_cm", "行き来"] {
        assert!(HELP.contains(word), "{word}");
    }
}
