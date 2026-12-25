use super::*;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use openut_space::Quat;
use serde_json::{Value, json};

mod stops;

static NEXT: AtomicU64 = AtomicU64::new(0);

/// The values which restore the runaway stop as it was before LE-28, for the
/// bookkeeping tests which need stops entered by the residual rule.
const BEFORE_LE28: [&str; 8] = [
    "--set",
    "runaway_rule=3",
    "--set",
    "runaway_return=0",
    "--set",
    "runaway_back_s=0",
    "--set",
    "runaway_resid_move_m=0",
];

struct Fixture(PathBuf);
impl Fixture {
    fn new(rows: Vec<Value>, calibrated: bool) -> Self {
        let path = std::env::temp_dir().join(format!(
            "openut-runaway-eval-{}-{}.jsonl",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut all = vec![
            json!({"type":"header","format":"openut.motion-record","version":1,
            "tool":"synthetic","session":"synthetic-night","started_wall_ms":0,
            "dongle_session":null,"vr_rate_hz":60,"settings":{"send_velocity":false,
            "angular_velocity":"off","extra_prediction_ms":0,"stop_horizon_ms":0}}),
            json!({"type":"space","t":0,"cause":"file","axis_map":"+x+y+z",
                "calibration": calibrated.then(|| json!({"yaw_rad":0,"translation":[0,0,0],"scale":1})),
                "body_rotation":"+x+y+z","body_origin":"dongle","origin_offset":[0,0,0]}),
        ];
        all.extend(rows);
        let text: String = all.into_iter().map(|row| format!("{row}\n")).collect();
        fs::write(&path, text).unwrap();
        Self(path)
    }
    fn options_before_le28(&self, extra: &[&str]) -> Options {
        self.options(&[&BEFORE_LE28[..], extra].concat())
    }
    fn options(&self, extra: &[&str]) -> Options {
        let args = std::iter::once(self.0.as_os_str().to_owned())
            .chain(extra.iter().map(std::ffi::OsString::from));
        super::super::parse_args(args).unwrap().unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn frame(t: u64, x: f64, status: i8, velocity: f64, hmd: Option<bool>) -> Vec<Value> {
    let s = seconds(t);
    let pitch = |a: f64| Quat::new((a / 2.0).cos(), (a / 2.0).sin(), 0.0, 0.0);
    let q = Quat::yaw((s * 0.7).sin()) * pitch(0.8 * (s * 0.41).sin());
    let head = Quat::yaw(0.9 * (s * 0.29).sin()) * pitch(0.7 * (s * 0.53).sin());
    let mut rows = Vec::new();
    if let Some(worn) = hmd {
        rows.push(json!({"type":"vr","t":t,"dev":[{"i":0,"c":"hmd",
            "on":true,"ok":true,"r":200,"p":[0,0,0],
            "q":[head.w,head.x,head.y,head.z],"worn":worn}]}));
    }
    rows.push(
        json!({"type":"pose","t":t,"slot":"A","dev":1,"seq":(t/100_000)%256,
        "st":status,"fl":0,"p":[x,0,0],"q":[q.w,q.x,q.y,q.z],
        "v":[velocity,0,0],"w":[0,0,0],"tt":0,"out":null}),
    );
    rows
}

#[test]
fn raw_labels_require_hmd_and_calibration_and_merge_ten_seconds_inclusively() {
    let rows = [
        (0, 0.0),
        (SECOND, 4.0),
        (11 * SECOND, 4.0),
        (21 * SECOND + 1, 4.0),
    ]
    .into_iter()
    .flat_map(|(t, x)| frame(t, x, 2, 0.0, Some(true)))
    .collect();
    let fixture = Fixture::new(rows, true);
    let raw = raw_night(&fixture.0, 3.0).unwrap();
    assert_eq!(raw.labels.len(), 2);
    assert_eq!(
        (raw.labels[0].reference, raw.labels[0].end),
        (SECOND, 11 * SECOND)
    );
    assert_eq!(raw.labels[1].reference, 21 * SECOND + 1);
    for (calibrated, hmd) in [(false, Some(true)), (true, None), (true, Some(false))] {
        let fixture = Fixture::new(frame(SECOND, 4.0, 2, 0.0, hmd), calibrated);
        assert!(raw_night(&fixture.0, 3.0).unwrap().labels.is_empty());
    }
    let exact = Fixture::new(frame(SECOND, 3.0, 2, 0.0, Some(true)), true);
    assert!(raw_night(&exact.0, 3.0).unwrap().labels.is_empty());
}

#[test]
fn far_followed_by_loss_extends_to_recovery_and_is_not_a_second_near_label() {
    let points = [
        (0, 0.0, 2),
        (100_000, 4.0, 2),
        (200_000, 4.0, 4),
        (300_000, 0.0, 2),
        (10 * SECOND, 0.5, 2),
        (10 * SECOND + 100_000, 0.5, 2),
        (10 * SECOND + 200_000, 0.5, 4),
        (10 * SECOND + 300_000, 2.0, 2),
    ];
    let fixture = Fixture::new(
        points
            .into_iter()
            .flat_map(|(t, x, st)| frame(t, x, st, 1.2, Some(true)))
            .collect(),
        true,
    );
    let raw = raw_night(&fixture.0, 3.0).unwrap();
    assert_eq!(raw.labels.len(), 2);
    assert_eq!(
        (
            raw.labels[0].kind,
            raw.labels[0].reference,
            raw.labels[0].end
        ),
        ("far", 100_000, 300_000)
    );
    assert_eq!(
        (
            raw.labels[1].kind,
            raw.labels[1].reference,
            raw.labels[1].end
        ),
        ("near_loss", 10 * SECOND + 200_000, 10 * SECOND + 300_000)
    );
}

/// One synthetic row every 0.1 s, so that rows and times agree.
fn row_at(t: f64) -> usize {
    (t * 10.0).round() as usize
}

fn label(id: usize, reference: f64, end: f64) -> Label {
    Label {
        night: 1,
        tracker: "A / 1".into(),
        id,
        kind: "far".into(),
        reference_s: reference,
        end_s: end,
        reference_row: row_at(reference),
        variants: [("on".into(), LabelMetrics::default())].into(),
    }
}
fn entry(id: usize, at: f64, end: f64, offset: f64) -> Entry {
    Entry {
        night: 1,
        tracker: "A / 1".into(),
        variant: "on".into(),
        id,
        at_s: at,
        duration_s: end - at,
        start_row: row_at(at),
        end_row: row_at(end),
        offset_cm: Some(offset),
        rule: "residual".into(),
        ..Entry::default()
    }
}

#[test]
fn overlapping_windows_assign_each_entry_once_and_later_entries_reach_later_labels() {
    let mut labels = vec![label(1, 100.0, 105.0), label(2, 130.0, 135.0)];
    let mut entries = vec![entry(1, 80.0, 90.0, 60.0)];
    associate(&mut labels, &mut entries);
    assert_eq!(entries[0].label_id, Some(1));
    assert!(labels[0].variants["on"].detected);
    assert!(!labels[1].variants["on"].detected);
    entries.push(entry(2, 120.0, 125.0, 70.0));
    associate(&mut labels, &mut entries);
    assert_eq!(entries[1].label_id, Some(2));
    assert!(labels[1].variants["on"].detected);
    assert!(entries.iter().all(|entry| entry.label_id.is_some()));
}

#[test]
fn continuing_stop_detects_both_labels_with_one_entry_and_metrics_prefer_still_active() {
    let mut labels = vec![label(1, 100.0, 105.0), label(2, 130.0, 135.0)];
    let mut entries = vec![entry(1, 80.0, 140.0, 60.0)];
    associate(&mut labels, &mut entries);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].label_id, Some(1));
    assert!(labels.iter().all(|label| label.variants["on"].detected));
    assert_eq!(labels[1].variants["on"].entry_id, Some(1));
    let mut labels = vec![label(1, 100.0, 105.0)];
    let mut entries = vec![entry(1, 50.0, 52.0, 60.0), entry(2, 100.0, 110.0, 190.0)];
    associate(&mut labels, &mut entries);
    assert_eq!(labels[0].variants["on"].entry_id, Some(2));
    assert_eq!(labels[0].variants["on"].offset_cm, Some(190.0));
    let mut labels = vec![label(1, 100.0, 105.0)];
    let mut entries = vec![entry(1, 50.0, 52.0, 60.0), entry(2, 80.0, 90.0, 190.0)];
    associate(&mut labels, &mut entries);
    assert_eq!(labels[0].variants["on"].entry_id, Some(2));
}

#[test]
fn a_stop_ended_by_the_reference_pose_covers_it_only_when_that_pose_is_a_loss() {
    for (lost, detected) in [(true, true), (false, false)] {
        let mut labels = vec![label(1, 100.0, 105.0), label(2, 130.0, 135.0)];
        let mut entries = vec![Entry {
            lost,
            ..entry(1, 100.0, 130.0, 60.0)
        }];
        associate(&mut labels, &mut entries);
        assert_eq!(entries[0].label_id, Some(1));
        assert!(labels[0].variants["on"].detected);
        assert_eq!(labels[1].variants["on"].detected, detected, "lost={lost}");
    }
}

#[test]
fn neighbor_crop_keeps_own_interval_and_disabled_maxima_do_not_include_previous_runaway() {
    let rows = [
        (0, 0.5),
        (99 * SECOND, 0.5),
        (100 * SECOND, 4.0),
        (105 * SECOND, 4.0),
        (107 * SECOND, 0.5),
        (108 * SECOND, 0.5),
        (129 * SECOND, 0.5),
        (130 * SECOND, 3.5),
        (135 * SECOND, 3.5),
        (137 * SECOND, 0.5),
    ]
    .into_iter()
    .flat_map(|(t, x)| frame(t, x, 2, 0.0, Some(true)))
    .collect();
    let fixture = Fixture::new(rows, true);
    let report = evaluate(&fixture.options(&[])).unwrap();
    assert_eq!(report.labels.len(), 2);
    assert_eq!(report.labels[0].variants["joint"].max_hmd_cm, Some(400.0));
    assert_eq!(report.labels[1].variants["joint"].max_hmd_cm, Some(350.0));
    let labels = vec![
        RawLabel {
            key: Key('A', 1),
            id: 1,
            kind: "far",
            reference: 100 * SECOND,
            end: 132 * SECOND,
            row: 0,
        },
        RawLabel {
            key: Key('A', 1),
            id: 2,
            kind: "far",
            reference: 130 * SECOND,
            end: 135 * SECOND,
            row: 1,
        },
    ];
    assert!(
        distance_window(&labels, 0, 131 * SECOND),
        "own interval overrides next-reference crop"
    );
    assert!(
        distance_window(&labels, 1, 130 * SECOND),
        "own interval overrides previous-tail crop"
    );
}

#[test]
fn labels_ignore_variant_reference_age_and_model_less_offsets_are_unknown() {
    let mut rows = Vec::new();
    for (t, x) in [(0, 0.0), (2 * SECOND, 0.0), (2 * SECOND + 100_000, 4.0)] {
        let mut pair = frame(t, x, 2, 0.0, Some(true));
        pair.last_mut().unwrap()["t"] = json!(t + 50_000);
        rows.extend(pair);
    }
    let fixture = Fixture::new(rows, true);
    let options = fixture.options(&[
        "--variant",
        "on=joint,runaway=true",
        "--variant",
        "stale=joint,runaway=true,ref_max_age_ms=1",
    ]);
    let report = evaluate(&options).unwrap();
    assert_eq!(report.labels.len(), 1);
    assert_eq!(report.labels[0].variants.len(), 2);
    assert!(report.labels[0].variants["on"].detected);
    assert!(!report.labels[0].variants["stale"].detected);
    assert_eq!(report.labels[0].variants["on"].offset_cm, None);
    assert_eq!(report.summaries[0].detected_within_1m, 0);
}

#[test]
fn synthetic_night_has_two_labels_two_false_positives_and_analytic_scalars() {
    let mut rows = Vec::new();
    for i in 0..=2800 {
        let t = i * 100_000;
        let mut x = 0.0;
        let mut status = 2;
        let mut velocity = 0.0;
        for onset in [70, 80, 160, 260] {
            let dt = t as i64 - onset * SECOND as i64;
            if dt < 0 {
                continue;
            }
            let elapsed = dt as u64;
            let (ramp, finish) = if onset == 160 {
                (3_400_000, 5 * SECOND)
            } else if onset == 260 {
                (1_500_000, 3 * SECOND)
            } else {
                (800_000, 3 * SECOND)
            };
            if elapsed < finish {
                x = seconds(elapsed.min(ramp)) * 1.2;
                velocity = 1.2;
                if onset == 260 && elapsed >= 1_600_000 {
                    status = 4;
                }
            }
            if onset == 80 && elapsed == 3 * SECOND {
                status = 3;
            }
        }
        rows.extend(frame(t, x, status, velocity, Some(true)));
    }
    let fixture = Fixture::new(rows, true);
    let options = fixture.options_before_le28(&[
        "--set",
        "ready_samples=20",
        "--set",
        "ready_pairs=10",
        "--set",
        "outlier_m=0.05",
        "--set",
        "offset_tau_s=0",
        "--variant",
        "off=joint,gate=turn",
        "--variant",
        "on=joint,gate=turn,runaway=true",
    ]);
    let report = evaluate(&options).unwrap();
    let view = serde_json::to_string_pretty(&report).unwrap();
    assert_eq!(report.labels.len(), 2, "{view}");
    let on = report
        .summaries
        .iter()
        .find(|summary| summary.variant == "on")
        .unwrap();
    let off = report
        .summaries
        .iter()
        .find(|summary| summary.variant == "off")
        .unwrap();
    assert_eq!(
        (
            on.far_labels,
            on.near_loss_labels,
            on.detected,
            on.false_positives
        ),
        (1, 1, 2, 2),
        "{view}"
    );
    assert_eq!((off.detected, off.false_positives), (0, 0));
    for (label, reference, end, off_max, lead) in [
        (&report.labels[0], 162.6, 164.9, 408.0, 1.8),
        (&report.labels[1], 261.6, 263.0, 180.0, 0.8),
    ] {
        assert!((label.reference_s - reference).abs() <= 0.1, "{view}");
        assert!((label.end_s - end).abs() <= 0.1, "{view}");
        assert!(
            (label.variants["off"].max_hmd_cm.unwrap() - off_max).abs() <= 1.0,
            "{view}"
        );
        let metrics = &label.variants["on"];
        assert!((metrics.offset_cm.unwrap() - 84.0).abs() <= 1.0, "{view}");
        assert!(
            (metrics.entry_hmd_cm.unwrap() - 84.0).abs() <= 1.0,
            "{view}"
        );
        assert!((metrics.max_hmd_cm.unwrap() - 84.0).abs() <= 1.0, "{view}");
        assert!((metrics.lead_s.unwrap() - lead).abs() <= 0.1, "{view}");
    }
    let false_entries: Vec<_> = report
        .entries
        .iter()
        .filter(|entry| entry.variant == "on" && entry.label_id.is_none())
        .collect();
    assert_eq!(false_entries.len(), 2);
    for (entry, duration, ending) in [
        (&false_entries[0], 3.2, "agreed"),
        (&false_entries[1], 2.2, "other"),
    ] {
        assert!((entry.duration_s - duration).abs() <= 0.1, "{view}");
        assert!(
            (entry.separation_max_cm.unwrap() - 96.0).abs() <= 1.0,
            "{view}"
        );
        assert_eq!(entry.ending, ending, "{view}");
        assert_eq!(entry.hmd_speed_m_s, Some(0.0));
    }
    assert!((on.tracking_seconds - 278.3).abs() < 1e-6, "{view}");
    assert!((on.use_seconds - 280.0).abs() < 1e-6);
    assert!((on.false_per_tracking_hour.unwrap() - 7200.0 / 278.3).abs() < 1e-9);
    assert!((on.false_per_use_hour.unwrap() - 7200.0 / 280.0).abs() < 1e-9);
    assert_eq!(on.detected_within_1m, 2);
    let true_entries: Vec<_> = report
        .entries
        .iter()
        .filter(|entry| entry.variant == "on" && entry.label_id.is_some())
        .collect();
    assert_eq!(true_entries.len(), 2);
    for (entry, duration, ending) in [
        (&true_entries[0], 5.2, "agreed"),
        (&true_entries[1], 0.8, "loss"),
    ] {
        assert!((entry.duration_s - duration).abs() <= 0.1, "{view}");
        assert_eq!(entry.ending, ending, "{view}");
    }
    // Intervals ending in state 3/4 are excluded from tracked-time denominators.
    assert!((on.replaced_tracking_seconds - 11.2).abs() <= 0.1, "{view}");
    assert!(
        (on.replaced_tracking_fraction.unwrap() - 11.2 / 278.3).abs() < 0.001,
        "{view}"
    );
}

#[test]
fn a_continued_stop_is_not_entered_again_and_the_new_reasons_have_names() {
    // A stop with a loss in the middle, and one entered on the return itself.
    let mut rows = Vec::new();
    for i in 0..=150_u64 {
        let t = i * 100_000;
        let (x, status) = match i {
            30..=34 | 40..=59 => (4.0, 2),
            35..=39 => (4.0, 4),
            90..=94 => (0.0, 4),
            95..=109 => (4.0, 2),
            _ => (0.0, 2),
        };
        rows.extend(frame(t, x, status, 0.0, Some(true)));
    }
    let fixture = Fixture::new(rows, true);
    let options = fixture.options(&[
        "--variant",
        "on=joint,runaway=true",
        "--variant",
        "before=joint,runaway=true,runaway_rule=3,runaway_return=0,runaway_back_s=0,runaway_resid_move_m=0",
    ]);
    let report = evaluate(&options).unwrap();
    let view = serde_json::to_string_pretty(&report).unwrap();
    let entries = |variant: &str| -> Vec<_> {
        report
            .entries
            .iter()
            .filter(|entry| entry.variant == variant)
            .map(|entry| (entry.at_s, entry.rule.as_str(), entry.ending.as_str()))
            .collect()
    };
    // One row per stop; without `runaway_return` the loss still closes it.
    assert_eq!(
        entries("on"),
        [(3.0, "far", "near"), (9.5, "return", "near")],
        "{view}"
    );
    assert_eq!(entries("before"), [(3.0, "far", "loss")], "{view}");
}

#[test]
fn model_less_holding_ends_at_the_real_loss_even_without_a_start_event() {
    let rows = [
        (0, 0.0, 2),
        (2 * SECOND, 0.0, 2),
        (2 * SECOND + 100_000, 4.0, 2),
        (2 * SECOND + 200_000, 4.0, 4),
        (2 * SECOND + 300_000, 0.0, 2),
    ]
    .into_iter()
    .flat_map(|(t, x, st)| frame(t, x, st, 0.0, Some(true)))
    .collect();
    let fixture = Fixture::new(rows, true);
    let options = fixture.options(&[
        "--variant",
        "on=joint,runaway=true",
        "--variant",
        "ends=joint,runaway=true,runaway_return=0",
    ]);
    let report = evaluate(&options).unwrap();
    for (variant, ending, duration, losses) in [("on", "other", 0.2, 1), ("ends", "loss", 0.1, 0)] {
        let entries: Vec<_> = report
            .entries
            .iter()
            .filter(|entry| entry.variant == variant)
            .collect();
        assert_eq!(entries.len(), 1, "{variant}");
        assert_eq!(entries[0].offset_cm, None);
        assert_eq!(entries[0].ending, ending, "{variant}");
        assert!((entries[0].duration_s - duration).abs() < 1e-9, "{variant}");
        assert!((entries[0].hold_s - duration).abs() < 1e-9, "{variant}");
        assert_eq!(entries[0].losses, losses, "{variant}");
        assert_eq!(entries[0].return_cm, None, "{variant}");
    }
    let mut estimator = new_estimator(&options, Some(&options.variants[0]), None).unwrap();
    let mut context = Context::default();
    let mut observed = false;
    for record in Reader::open(&fixture.0).unwrap() {
        let record = record.unwrap();
        context.before_row_resets(&record, &mut estimator);
        let Row::Pose(pose) = &record.row else {
            continue;
        };
        let value = context
            .convert(pose, record.space.as_deref(), false)
            .unwrap();
        let output = estimator.step(value.sample, &context.refs());
        if base(pose.st) == 4 {
            observed = true;
            assert_eq!(output.phase, openut_space::estimate::Phase::Holding);
            assert!(
                !output
                    .events
                    .iter()
                    .any(|event| event.kind == EventKind::Start)
            );
        }
        context.remember(Key(pose.slot, pose.dev.unwrap()), value.sample, &output);
    }
    assert!(observed);
}

#[test]
fn entry_uses_previous_sent_position_and_half_second_hmd_speed() {
    for age in [0, 50_000] {
        let mut rows = Vec::new();
        for (t, drift) in [
            (0, 0.0),
            (SECOND + 500_000, 0.0),
            (SECOND + 600_000, 0.0),
            (SECOND + 700_000, 0.0),
            (SECOND + 800_000, 0.0),
            (SECOND + 900_000, 0.0),
            (2 * SECOND, 0.0),
            (2 * SECOND + 100_000, 4.0),
            (2 * SECOND + 200_000, 4.0),
        ] {
            let hmd = seconds(t).powi(2) * 0.25;
            let mut pair = frame(t, hmd + drift, 2, 0.0, Some(true));
            pair[0]["dev"][0]["p"] = json!([hmd, 0, 0]);
            pair[1]["t"] = json!(t + age);
            rows.extend(pair);
        }
        let fixture = Fixture::new(rows, true);
        // Hold the entry position, whose separation is easy to state.
        let report =
            evaluate(&fixture.options(&["--variant", "on=joint,runaway=true,runaway_back_s=0"]))
                .unwrap();
        assert_eq!(report.entries.len(), 1);
        let entry = &report.entries[0];
        // Mean speed over HMD timestamps [1.6, 2.1], including a 50 ms old sample.
        assert!(
            (entry.hmd_speed_m_s.unwrap() - 0.925).abs() < 1e-5,
            "age={age}"
        );
        assert!((entry.entry_hmd_cm.unwrap() - 10.25).abs() < 0.01);
        assert!((entry.separation_max_cm.unwrap() - 421.0).abs() < 0.01);
        assert_eq!(entry.ending, "other");
        assert!((entry.duration_s - 0.1).abs() < 1e-9);
    }
}

#[test]
fn non_pose_reset_and_end_of_record_close_at_their_actual_timestamps() {
    let start = || {
        [(0, 0.0), (2 * SECOND, 0.0), (2 * SECOND + 100_000, 4.0)]
            .into_iter()
            .flat_map(|(t, x)| frame(t, x, 2, 0.0, Some(true)))
            .collect::<Vec<_>>()
    };
    let mut rows = start();
    rows.push(
        json!({"type":"space","t":2*SECOND+150_000,"cause":"calibration",
        "axis_map":"+x+y+z","calibration":{"yaw_rad":0,"translation":[0,0,0],"scale":1},
        "body_rotation":"+x+y+z","body_origin":"dongle","origin_offset":[0,0,0]}),
    );
    rows.extend(frame(3 * SECOND, 0.0, 2, 0.0, Some(true)));
    let fixture = Fixture::new(rows, true);
    let report = evaluate(&fixture.options(&["--variant", "on=joint,runaway=true"])).unwrap();
    assert_eq!(report.entries[0].ending, "other");
    assert!((report.entries[0].duration_s - 0.05).abs() < 1e-9);
    assert!((report.summaries[0].replaced_tracking_seconds - 0.05).abs() < 1e-9);
    let mut rows = start();
    rows.push(frame(2 * SECOND + 600_000, 0.0, 2, 0.0, Some(true)).remove(0));
    let fixture = Fixture::new(rows, true);
    let report = evaluate(&fixture.options(&["--variant", "on=joint,runaway=true"])).unwrap();
    assert_eq!(report.entries[0].ending, "other");
    assert!((report.entries[0].duration_s - 0.5).abs() < 1e-9);
}

#[test]
fn a_near_residual_stop_times_out_without_becoming_a_ground_truth_label() {
    let mut rows = Vec::new();
    for i in 0..=820 {
        let t = i * 100_000;
        let x = if t < 70 * SECOND {
            0.0
        } else {
            seconds((t - 70 * SECOND).min(800_000)) * 1.2
        };
        rows.extend(frame(t, x, 2, 0.0, Some(true)));
    }
    let fixture = Fixture::new(rows, true);
    let options = fixture.options_before_le28(&[
        "--set",
        "ready_samples=20",
        "--set",
        "ready_pairs=10",
        "--set",
        "outlier_m=0.05",
        "--set",
        "offset_tau_s=0",
        "--variant",
        "on=joint,gate=turn,runaway=true",
    ]);
    let report = evaluate(&options).unwrap();
    assert!(report.labels.is_empty());
    assert_eq!(report.entries.len(), 1);
    assert_eq!(report.entries[0].ending, "timeout");
    assert!((report.entries[0].duration_s - 10.0).abs() <= 0.1);
    assert_eq!(report.summaries[0].false_positives, 1);
}

#[test]
fn actual_cli_is_deterministic_and_never_prints_source_names_or_coordinates() {
    let fixture = Fixture::new(
        [(0, 0.0), (2 * SECOND, 0.0), (2 * SECOND + 100_000, 4.0)]
            .into_iter()
            .flat_map(|(t, x)| frame(t, x, 2, 0.0, Some(true)))
            .collect(),
        true,
    );
    let run = |json: bool| {
        let mut flags = vec!["--runaways", "--variant", "on=joint,runaway=true"];
        if json {
            flags.push("--json");
        }
        let args = std::iter::once(fixture.0.as_os_str().to_owned())
            .chain(flags.into_iter().map(std::ffi::OsString::from));
        let (mut out, mut diagnostic) = (Vec::new(), Vec::new());
        super::super::run_with_diagnostics(args, &mut out, &mut diagnostic).unwrap();
        assert!(diagnostic.is_empty());
        String::from_utf8(out).unwrap()
    };
    let json = run(true);
    assert_eq!(json, run(true));
    let text = run(false);
    assert_eq!(text, run(false));
    for out in [json, text] {
        for secret in [
            fixture.0.to_str().unwrap(),
            "synthetic-night",
            "\"position\"",
            "\"rotation\"",
            "\"translation\"",
            "\"p\":",
            "\"q\":",
        ] {
            assert!(
                !out.contains(secret),
                "output contains a prohibited source field"
            );
        }
    }
}

/// One stop entered in the first runaway, held at 2.8 m through the gap, and
/// whatever `at_reference` puts around the reference time of the second one.
fn two_runaways(at_reference: Vec<Value>) -> Fixture {
    let mut rows = Vec::new();
    for i in 0..1300_u64 {
        let t = i * 100_000;
        let ramp = seconds(t.saturating_sub(97_450_000)) * 1.2;
        let (x, velocity) = if t < 97_450_000 {
            (0.0, 0.0)
        } else if t <= 105 * SECOND {
            (ramp.min(4.0), 1.2)
        } else {
            (2.8, 1.2)
        };
        rows.extend(frame(t, x, 2, velocity, Some(true)));
    }
    rows.extend(at_reference);
    Fixture::new(rows, true)
}

fn calibration_row(t: u64) -> Value {
    json!({"type":"space","t":t,"cause":"calibration",
        "axis_map":"+x+y+z","calibration":{"yaw_rad":0,"translation":[0,0,0],"scale":1},
        "body_rotation":"+x+y+z","body_origin":"dongle","origin_offset":[0,0,0]})
}

#[test]
fn a_stop_covers_the_next_runaway_only_while_it_holds_at_the_reference_pose() {
    const REFERENCE: u64 = 130 * SECOND;
    let far = |from: u64| -> Vec<Value> {
        (from..=50)
            .flat_map(|i| frame(REFERENCE + i * 100_000, 3.5, 2, 0.0, Some(true)))
            .collect()
    };
    let around = |t: u64, before_the_pose: bool| -> Vec<Value> {
        let mut rows = far(0);
        // `frame` writes the HMD row and then the pose row.
        rows.insert(if before_the_pose { 0 } else { 2 }, calibration_row(t));
        rows
    };
    let loss = |status: i8| -> Vec<Value> {
        let mut rows = frame(REFERENCE, 2.8, status, 1.2, Some(true));
        rows.extend(frame(REFERENCE + 100_000, 2.8, 4, 1.2, Some(true)));
        rows.extend(frame(REFERENCE + 200_000, 0.5, 2, 0.0, Some(true)));
        rows
    };
    let cases = [
        (
            "reset 1 us before",
            around(REFERENCE - 1, true),
            "far",
            1,
            30.0,
        ),
        (
            "reset at the same time, before the pose",
            around(REFERENCE, true),
            "far",
            1,
            30.0,
        ),
        (
            "reset at the same time, after the pose",
            around(REFERENCE, false),
            "far",
            2,
            30.0,
        ),
        (
            "reset 1 us after",
            around(REFERENCE + 1, false),
            "far",
            2,
            30.0,
        ),
        ("no reset", far(0), "far", 2, 35.0),
        (
            "end of the recording at the reference pose",
            frame(REFERENCE, 3.5, 2, 0.0, Some(true)),
            "far",
            2,
            30.0,
        ),
        ("loss at the reference", loss(4), "near_loss", 2, 30.0),
        (
            "loss that starts with state 3 at the reference",
            loss(3),
            "near_loss",
            2,
            30.0,
        ),
    ];
    for (name, rows, kind, detected, duration) in cases {
        let fixture = two_runaways(rows);
        let options = fixture.options_before_le28(&[
            "--set",
            "ready_samples=20",
            "--set",
            "ready_pairs=10",
            "--set",
            "outlier_m=0.05",
            "--set",
            "offset_tau_s=0",
            "--variant",
            "joint=joint,runaway=true",
            "--variant",
            "ridge=ridge,gate=turn,runaway=true",
        ]);
        let report = evaluate(&options).unwrap();
        let view = serde_json::to_string_pretty(&report).unwrap();
        assert_eq!(report.labels.len(), 2, "{name}: {view}");
        assert_eq!(report.labels[0].reference_s, 100.0, "{name}");
        assert_eq!(report.labels[1].reference_s, 130.0, "{name}");
        assert_eq!(report.labels[1].kind, kind, "{name}");
        for summary in &report.summaries {
            let variant = &summary.variant;
            let entries: Vec<_> = report
                .entries
                .iter()
                .filter(|entry| entry.variant == *variant)
                .collect();
            assert_eq!(entries.len(), 1, "{name}, {variant}: {view}");
            let entry = entries[0];
            assert_eq!(entry.label_id, Some(1), "{name}, {variant}");
            let end = entry.at_s + entry.duration_s;
            assert!(
                (end - 100.0 - duration).abs() < 0.001,
                "{name}, {variant}: {end}"
            );
            assert_eq!(summary.detected, detected, "{name}, {variant}: {view}");
            assert_eq!(
                summary.detected_within_1m, detected,
                "{name}, {variant}: {view}"
            );
            assert_eq!(summary.false_positives, 0, "{name}, {variant}");
            assert_eq!(
                report.labels[1].variants[variant].entry_id,
                (detected == 2).then_some(entry.id),
                "{name}, {variant}"
            );
        }
    }
}
