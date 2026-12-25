use super::*;

fn sample() -> RunawayReport {
    let metrics = LabelMetrics {
        detected: true,
        entry_id: Some(1),
        rule: Some("far".to_owned()),
        lead_s: Some(-0.04),
        offset_cm: None,
        entry_hmd_cm: Some(250.06),
        max_hmd_cm: Some(304.94),
    };
    let entry = Entry {
        night: 2,
        tracker: "A:1".to_owned(),
        variant: "v".to_owned(),
        id: 1,
        at_s: 1.26,
        label_id: Some(7),
        rule: "far".to_owned(),
        duration_s: 2.74,
        ending: "agreed".to_owned(),
        separation_max_cm: Some(12.56),
        hmd_speed_m_s: Some(0.26),
        offset_cm: None,
        entry_hmd_cm: Some(250.06),
        losses: 2,
        hold_s: 1.26,
        hold_hmd_cm: Some(150.06),
        return_cm: Some(33.33),
        learning_discarded: true,
        ..Entry::default()
    };
    RunawayReport {
        recordings: 2,
        label_far_m: 3.0123,
        overrides: BTreeMap::from([("runaway_label_far_m".to_owned(), "3.0123".to_owned())]),
        settings: vec![VariantSettings {
            name: "v".to_owned(),
            method: "ridge",
            gate: "turn",
            runaway: true,
            overrides: BTreeMap::new(),
        }],
        labels: vec![Label {
            night: 2,
            tracker: "A:1".to_owned(),
            id: 7,
            kind: "far".to_owned(),
            reference_s: 1.26,
            end_s: 4.94,
            reference_row: 0,
            variants: BTreeMap::from([("v".to_owned(), metrics)]),
        }],
        entries: vec![
            entry.clone(),
            Entry {
                id: 2,
                at_s: 10.06,
                label_id: None,
                ..entry
            },
        ],
        away: vec![
            AwayTime {
                night: 2,
                tracker: "A:1".to_owned(),
                variant: None,
                over_2m_s: 7.06,
                over_2_5m_s: 6.04,
                tracked_over_2m_s: 7.06,
                tracked_over_2_5m_s: 6.04,
                max_hmd_cm: Some(910.06),
            },
            AwayTime {
                night: 2,
                tracker: "A:1".to_owned(),
                variant: Some("v".to_owned()),
                over_2m_s: 5.06,
                over_2_5m_s: 4.04,
                tracked_over_2m_s: 3.06,
                tracked_over_2_5m_s: 2.04,
                max_hmd_cm: None,
            },
        ],
        summaries: vec![Summary {
            variant: "v".to_owned(),
            far_labels: 1,
            near_loss_labels: 0,
            detected: 1,
            detected_within_1m: 0,
            max_hmd_cm: Distribution::from_values([304.94]),
            false_positives: 1,
            false_per_tracking_hour: Some(360.06),
            false_per_use_hour: Some(180.04),
            false_separation_cm: Distribution::from_values([12.56, 32.56]),
            false_duration_s: Distribution::from_values([2.74]),
            replaced_tracking_seconds: 1.2345,
            tracking_seconds: 10.04,
            use_seconds: 20.04,
            replaced_tracking_fraction: Some(0.12345),
            over_2m_s: 5.06,
            over_2_5m_s: 4.04,
            tracked_over_2m_s: 3.06,
            tracked_over_2_5m_s: 2.04,
            away_returns: 3,
            away_returns_stopped: 2,
            hold_s: 1.26,
            hold_max_s: Some(1.26),
            learning_discarded: 1,
            false_far: 1,
            false_residual: 4,
            false_return: 5,
        }],
        ..RunawayReport::default()
    }
}

#[test]
fn text_and_json_share_scalar_rounding_unknowns_and_percent_units() {
    let report = sample();
    let mut json = Vec::new();
    let mut text = Vec::new();
    write_json(&report, &mut json).unwrap();
    write_text(&report, &mut text).unwrap();
    let value: Value = serde_json::from_slice(&json).unwrap();
    let text = String::from_utf8(text).unwrap();
    assert_eq!(value["label_far_m"], 3.0123);
    assert_eq!(value["labels"][0]["reference_s"], 1.3);
    assert_eq!(value["labels"][0]["end_s"], 4.9);
    let metrics = &value["labels"][0]["variants"]["v"];
    assert_eq!(metrics["lead_s"], 0.0);
    assert!(metrics["offset_cm"].is_null());
    assert_eq!(metrics["entry_hmd_cm"], 250.1);
    assert_eq!(metrics["max_hmd_cm"], 304.9);
    assert!(text.contains("正解の距離(m): 3.0123\n"));
    assert!(text.lines().any(|line| line == "2 A:1 7 far 1.3 4.9"));
    assert!(
        text.lines()
            .any(|line| line == "7 v true 1 far 0.0 - 250.1 304.9")
    );
    assert!(text.lines().any(
        |line| line == "2 A:1 v 1 1.3 7 far 2.7 agreed 12.6 0.3 - 250.1 2 1.3 150.1 33.3 true"
    ));
    for (key, expected) in [
        ("losses", serde_json::json!(2)),
        ("hold_s", serde_json::json!(1.3)),
        ("hold_hmd_cm", serde_json::json!(150.1)),
        ("return_cm", serde_json::json!(33.3)),
        ("learning_discarded", serde_json::json!(true)),
    ] {
        assert_eq!(value["entries"][0][key], expected, "{key}");
    }
    // The row without a variant is the position from the dongle.
    assert!(value["away"][0]["variant"].is_null());
    assert_eq!(value["away"][0]["over_2_5m_s"], 6.0);
    assert_eq!(value["away"][1]["tracked_over_2m_s"], 3.1);
    for line in [
        "2 A:1 - 7.1 6.0 7.1 6.0 910.1",
        "2 A:1 v 5.1 4.0 3.1 2.0 -",
        "v 5.1 4.0 3.1 2.0 3 2 1.3 1.3 1 1 4 5",
    ] {
        assert!(text.lines().any(|other| other == line), "{line}: {text}");
    }
    assert!(
        text.lines()
            .any(|line| line == "v 1 0 1 0 1 360.060000 180.040000 1.2 10.0 20.0 12.3%")
    );
    assert_eq!(value["summaries"][0]["replaced_tracking_fraction"], 0.123);
    assert!(
        text.lines()
            .any(|line| line == "v false_separation_cm cm 2 22.6 32.6 12.6 32.6")
    );
    assert_eq!(value["summaries"][0]["false_separation_cm"]["median"], 22.6);
    // Presentation must never change matching inputs or classify unknown offsets as zero.
    assert_eq!(report.labels[0].reference_s, 1.26);
    assert!(report.labels[0].variants["v"].offset_cm.is_none());
}

#[test]
fn output_is_deterministic_and_has_no_coordinate_or_identifier_fields() {
    let report = sample();
    type Writer = fn(&RunawayReport, &mut Vec<u8>) -> io::Result<()>;
    let writers: [Writer; 2] = [write_json, write_text];
    for writer in writers {
        let mut first = Vec::new();
        let mut second = Vec::new();
        writer(&report, &mut first).unwrap();
        writer(&report, &mut second).unwrap();
        assert_eq!(first, second);
        let text = String::from_utf8(first).unwrap();
        for private in [
            "position",
            "rotation",
            "translation",
            "quaternion",
            "serial",
            "path",
            "\"p\"",
            "\"q\"",
        ] {
            assert!(!text.contains(private), "{private}");
        }
    }
}

#[test]
fn nonfinite_metrics_and_negative_zero_do_not_create_fabricated_zero_offsets() {
    let mut report = sample();
    let metric = report.labels[0].variants.get_mut("v").unwrap();
    metric.offset_cm = Some(f64::NAN);
    metric.max_hmd_cm = Some(f64::INFINITY);
    metric.lead_s = Some(-0.0);
    let mut json = Vec::new();
    let mut text = Vec::new();
    write_json(&report, &mut json).unwrap();
    write_text(&report, &mut text).unwrap();
    let value: Value = serde_json::from_slice(&json).unwrap();
    assert!(value["labels"][0]["variants"]["v"]["offset_cm"].is_null());
    assert!(value["labels"][0]["variants"]["v"]["max_hmd_cm"].is_null());
    assert!(
        String::from_utf8(text)
            .unwrap()
            .lines()
            .any(|line| line == "7 v true 1 far 0.0 - 250.1 -")
    );
    let json = String::from_utf8(json).unwrap();
    assert!(!json.contains("NaN") && !json.contains("Infinity") && !json.contains("-0.0"));
}

#[test]
fn both_formats_propagate_output_errors() {
    struct Broken;
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("synthetic"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    assert!(write_json(&sample(), &mut Broken).is_err());
    assert!(write_text(&sample(), &mut Broken).is_err());
}

#[test]
fn false_positive_rates_preserve_the_one_per_three_hours_boundary_in_both_formats() {
    for (hours, expected, above_limit) in [(2.99, 0.334448, true), (3.01, 0.332226, false)] {
        let mut report = sample();
        let summary = &mut report.summaries[0];
        summary.false_per_tracking_hour = Some(1.0 / hours);
        summary.false_per_use_hour = Some(1.0 / hours);
        summary.tracking_seconds = hours * 3600.0;
        summary.use_seconds = hours * 3600.0;
        let mut json = Vec::new();
        let mut text = Vec::new();
        write_json(&report, &mut json).unwrap();
        write_text(&report, &mut text).unwrap();
        let json: Value = serde_json::from_slice(&json).unwrap();
        let text = String::from_utf8(text).unwrap();
        let row = text
            .lines()
            .find(|line| line.starts_with("v 1 0 1 0 1 "))
            .unwrap();
        for (field, column) in [("false_per_tracking_hour", 6), ("false_per_use_hour", 7)] {
            let value = json["summaries"][0][field].as_f64().unwrap();
            assert_eq!(value, expected);
            assert_eq!(value > 1.0 / 3.0, above_limit);
            assert_eq!(
                row.split_whitespace()
                    .nth(column)
                    .unwrap()
                    .parse::<f64>()
                    .unwrap(),
                value
            );
        }
    }
    let mut report = sample();
    report.summaries[0].false_per_tracking_hour = None;
    report.summaries[0].false_per_use_hour = Some(0.0);
    let mut json = Vec::new();
    let mut text = Vec::new();
    write_json(&report, &mut json).unwrap();
    write_text(&report, &mut text).unwrap();
    let json: Value = serde_json::from_slice(&json).unwrap();
    assert!(json["summaries"][0]["false_per_tracking_hour"].is_null());
    assert_eq!(json["summaries"][0]["false_per_use_hour"], 0.0);
    let text = String::from_utf8(text).unwrap();
    let row = text
        .lines()
        .find(|line| line.starts_with("v 1 0 1 0 1 "))
        .unwrap();
    assert_eq!(row.split_whitespace().nth(6), Some("-"));
    assert_eq!(row.split_whitespace().nth(7), Some("0.000000"));
}
