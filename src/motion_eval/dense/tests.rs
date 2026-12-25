use serde_json::Value;

use super::super::long::tests::{Frame, Recording, record, sway, us, yawed};
use super::super::{Options, USAGE, parse_args, run_with_diagnostics};
use super::plan::{NightPlan, plan};
use super::*;

mod counting;
mod intervals;
mod learning;
mod options;

fn options(paths: &[&Recording], args: &[&str]) -> Options {
    parse_args(
        paths
            .iter()
            .map(|path| path.0.clone().into_os_string())
            .chain(args.iter().map(Into::into)),
    )
    .unwrap()
    .unwrap()
}

/// The command's output, through the same entry point as the command line.
fn output(paths: &[&Recording], args: &[&str]) -> String {
    let mut out = Vec::new();
    let mut diagnostics = Vec::new();
    run_with_diagnostics(
        paths
            .iter()
            .map(|path| path.0.clone().into_os_string())
            .chain(args.iter().map(Into::into)),
        &mut out,
        &mut diagnostics,
    )
    .unwrap();
    assert!(diagnostics.is_empty());
    String::from_utf8(out).unwrap()
}

/// One evaluation in all three forms, to keep the slow replays few.
struct Output {
    text: String,
    json: Value,
    lines: Vec<Value>,
}

fn evaluated(paths: &[&Recording], args: &[&str]) -> Output {
    let options = options(paths, args);
    let report = evaluate(&options, options.dense.as_ref().unwrap()).unwrap();
    let written = |write: &dyn Fn(&mut Vec<u8>)| {
        let mut out = Vec::new();
        write(&mut out);
        String::from_utf8(out).unwrap()
    };
    Output {
        text: written(&|out| report::write_text(&report, out).unwrap()),
        json: serde_json::from_str(&written(&|out| report::write_json(&report, out).unwrap()))
            .unwrap(),
        lines: json_lines(&written(&|out| {
            report::write_intervals(&report, out).unwrap()
        })),
    }
}

fn json_lines(text: &str) -> Vec<Value> {
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn planned(recording: &Recording, args: &[&str]) -> NightPlan {
    let options = options(&[recording], args);
    let dense = options.dense.as_ref().unwrap();
    plan(&recording.0, 1, &options.long_settings, dense).unwrap()
}

/// The starts in seconds of one length of one tracker.
fn starts(plan: &NightPlan, dev: u8, length: f64) -> Vec<f64> {
    plan.starts
        .iter()
        .filter(|start| {
            start.targets.iter().any(|target| {
                target.key.1 == dev && target.windows.iter().any(|w| w.length_us == us(length))
            })
        })
        .map(|start| (start.at_us - plan.origin_us) as f64 / 1e6)
        .collect()
}

/// `from`, `from + step`, ... up to `to`.
fn every(step: f64, from: f64, to: f64) -> impl Iterator<Item = f64> {
    (0..)
        .map(move |n| from + step * f64::from(n))
        .take_while(move |t| *t <= to)
}

/// The rows of a tracker, by its number.
fn of<'a>(lines: &'a [Value], set: &'a str, dev: u8) -> impl Iterator<Item = &'a Value> {
    lines.iter().filter(move |row| {
        row["set"] == set
            && row["tracker"]
                .as_str()
                .unwrap()
                .ends_with(&format!(" {dev}"))
    })
}

/// The table row with these columns; columns not named must be totals.
fn group<'a>(json: &'a Value, columns: &[(&str, Value)]) -> &'a Value {
    let expected = |name: &str| {
        let named = columns.iter().find(|(column, _)| *column == name);
        named.map_or_else(
            || match name {
                "night" | "segment" => Value::Null,
                "set" => "one".into(),
                _ => "all".into(),
            },
            |(_, value)| value.clone(),
        )
    };
    let mut found = json["groups"].as_array().unwrap().iter().filter(|group| {
        ["night", "set", "segment", "novel", "posture", "motion"]
            .iter()
            .all(|name| group[*name] == expected(name))
            && columns.iter().all(|(name, value)| group[*name] == *value)
    });
    let group = found.next().unwrap_or_else(|| panic!("{columns:?}"));
    assert!(found.next().is_none(), "{columns:?}");
    group
}
