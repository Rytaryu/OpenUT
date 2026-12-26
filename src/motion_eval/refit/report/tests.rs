use super::*;
use crate::motion_eval::refit::data::{Candidate, Night, PartCounts, Refit, Window};
use serde_json::{Value, json};

fn distances(index: u64) -> Distances {
    let shift = index as f64 * 0.01;
    Distances {
        count: 11 + index,
        median: Cm(Some(0.01234567 + shift)),
        p95: Cm(Some(0.02556 + shift)),
        min: Cm(Some(-0.0)),
        max: Cm(Some(0.12356 + shift)),
    }
}

fn fixture() -> Report {
    Report {
        nights: vec![Night {
            night: 2,
            variant: "selected".to_owned(),
            parts: vec![
                PartCounts {
                    part: "torso".to_owned(),
                    created: 1,
                    rebuilt: 2,
                    detected: 3,
                },
                PartCounts {
                    part: "left".to_owned(),
                    created: 4,
                    rebuilt: 5,
                    detected: 6,
                },
                PartCounts {
                    part: "right".to_owned(),
                    created: 0,
                    rebuilt: 0,
                    detected: 0,
                },
            ],
            refits: vec![Refit {
                id: 7,
                part: "left".to_owned(),
                tracker: "B / 2".to_owned(),
                at_s: 12.34567,
                detected_s: Some(15.6789),
                delay_s: Some(3.3333),
                windows: [
                    ("before", 12.34567, 15.6789, 3.3333),
                    ("after_5m", 15.6789, 315.6789, 300.0),
                    ("after_20m", 15.6789, 1215.6789, 1200.0),
                ]
                .into_iter()
                .map(|(period, from_s, to_s, length_s)| Window {
                    period: period.to_owned(),
                    set: "one".into(),
                    tracker: "B / 2".to_owned(),
                    from_s,
                    to_s,
                    length_s,
                    intervals: 16,
                    estimate_mean_cm: distances(0),
                    estimate_end_cm: distances(1),
                    estimate_max_cm: distances(2),
                    hold_mean_cm: distances(3),
                    hold_end_cm: distances(4),
                    hold_max_cm: distances(5),
                })
                .collect(),
                candidates: vec![
                    Candidate {
                        target: "left".to_owned(),
                        tracker: "B / 2".to_owned(),
                        references: vec!["torso".to_owned(), "right".to_owned()],
                        hip: true,
                        source: "current".to_owned(),
                        samples: 42,
                        before: 31,
                        after: 7,
                        unknown: 4,
                    },
                    Candidate {
                        target: "right".to_owned(),
                        tracker: "C / 3".to_owned(),
                        references: vec![],
                        hip: false,
                        source: "reference_closed".to_owned(),
                        samples: 0,
                        before: 0,
                        after: 0,
                        unknown: 0,
                    },
                    Candidate {
                        target: "torso".to_owned(),
                        tracker: "A / 1".to_owned(),
                        references: vec!["HMD".to_owned()],
                        hip: true,
                        source: "target_closed".to_owned(),
                        samples: 5,
                        before: 0,
                        after: 0,
                        unknown: 5,
                    },
                ],
            }],
            skipped_intervals: 19,
        }],
    }
}

fn render(report: &Report) -> (String, Value) {
    let (mut text, mut json) = (Vec::new(), Vec::new());
    write_text(report, &mut text).unwrap();
    write_json(report, &mut json).unwrap();
    assert_eq!(json.last(), Some(&b'\n'));
    (
        String::from_utf8(text).unwrap(),
        serde_json::from_slice(&json).unwrap(),
    )
}

fn keys(value: &Value) -> Vec<&str> {
    let mut keys: Vec<_> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

#[test]
fn every_report_scalar_is_rendered_and_json_keeps_the_coordinate_free_schema() {
    let report = fixture();
    let (text, value) = render(&report);
    assert_eq!(keys(&value), ["nights"]);
    let night = &value["nights"][0];
    assert_eq!(
        keys(night),
        ["night", "parts", "refits", "skipped_intervals", "variant"]
    );
    assert_eq!(night["night"], 2);
    assert_eq!(night["variant"], "selected");
    assert_eq!(night["skipped_intervals"], 19);
    assert!(text.contains("夜=2 方式=selected 除外区間数=19 着け替え指定数=1\n"));
    for (index, part) in report.nights[0].parts.iter().enumerate() {
        assert_eq!(
            night["parts"][index],
            json!({"part":part.part,"created":part.created,"rebuilt":part.rebuilt,"detected":part.detected})
        );
        assert!(text.contains(&format!(
            "{} {} {} {}\n",
            part.part, part.created, part.rebuilt, part.detected
        )));
    }
    let refit = &night["refits"][0];
    assert_eq!(
        keys(refit),
        [
            "at_s",
            "candidates",
            "delay_s",
            "detected_s",
            "id",
            "part",
            "tracker",
            "windows"
        ]
    );
    assert_eq!(
        (
            refit["id"].as_u64(),
            refit["part"].as_str(),
            refit["tracker"].as_str()
        ),
        (Some(7), Some("left"), Some("B / 2"))
    );
    assert_eq!(
        (
            refit["at_s"].as_f64(),
            refit["detected_s"].as_f64(),
            refit["delay_s"].as_f64()
        ),
        (Some(12.3), Some(15.7), Some(3.3))
    );
    assert!(text.contains("着け替え=7 部位=left トラッカー=B / 2 指定時刻(s)=12.3 判定時刻(s)=15.7 判定まで(s)=3.3 集計範囲数=3 保存候補数=3\n"));
    for candidate in &report.nights[0].refits[0].candidates {
        assert!(text.contains(&format!("保存候補 対象={} トラッカー={} 参照=[{}] 腰の特徴={} 出所={} 見本数={} 前={} 後={} 不明={}\n", candidate.target,candidate.tracker,candidate.references.join(","),candidate.hip,candidate.source,candidate.samples,candidate.before,candidate.after,candidate.unknown)));
    }
    assert_eq!(
        refit["candidates"],
        json!([
            {"target":"left","tracker":"B / 2","references":["torso","right"],"hip":true,"source":"current","samples":42,"before":31,"after":7,"unknown":4},
            {"target":"right","tracker":"C / 3","references":[],"hip":false,"source":"reference_closed","samples":0,"before":0,"after":0,"unknown":0},
            {"target":"torso","tracker":"A / 1","references":["HMD"],"hip":true,"source":"target_closed","samples":5,"before":0,"after":0,"unknown":5}
        ])
    );
}

#[test]
fn all_six_distance_distributions_keep_the_same_precision_and_vertical_columns() {
    let (text, value) = render(&fixture());
    let windows = value["nights"][0]["refits"][0]["windows"]
        .as_array()
        .unwrap();
    let metrics = [
        "estimate_mean_cm",
        "estimate_end_cm",
        "estimate_max_cm",
        "hold_mean_cm",
        "hold_end_cm",
        "hold_max_cm",
    ];
    for (index, period, from, to, length) in [
        (0, "before", 12.3, 15.7, 3.3),
        (1, "after_5m", 15.7, 315.7, 300.0),
        (2, "after_20m", 15.7, 1215.7, 1200.0),
    ] {
        let window = &windows[index];
        assert_eq!(window["period"], period);
        assert_eq!(window["set"], "one");
        assert_eq!(window["tracker"], "B / 2");
        assert_eq!(window["from_s"], json!(from));
        assert_eq!(window["to_s"], json!(to));
        assert_eq!(window["length_s"], json!(length));
        assert_eq!(window["intervals"], 16);
        assert!(text.contains(&format!("範囲={period} set=one トラッカー=B / 2 開始(s)={from:.1} 終了(s)={to:.1} 長さ(s)={length:.1} 区間数=16\n")));
        assert_eq!(window.as_object().unwrap().len(), 13);
        for (metric_index, metric) in metrics.iter().enumerate() {
            let d = &window[*metric];
            assert_eq!(keys(d), ["count", "max", "median", "min", "p95"]);
            let i = metric_index as f64;
            assert_eq!(d["count"], json!(11 + metric_index));
            for (name, expected) in [
                ("median", 1.2 + i),
                ("p95", 2.6 + i),
                ("min", 0.0),
                ("max", 12.4 + i),
            ] {
                assert!((d[name].as_f64().unwrap() - expected).abs() < 1e-12);
            }
            assert_eq!(
                text.matches(&format!(
                    "{metric} {:.1} {:.1} 0.0 {:.1} {}\n",
                    1.2 + i,
                    2.6 + i,
                    12.4 + i,
                    11 + metric_index
                ))
                .count(),
                3
            );
        }
    }
    for raw in ["0.01234567", "0.02556", "0.12356", "12.34567", "15.6789"] {
        assert!(!text.contains(raw));
        assert!(!value.to_string().contains(raw));
    }
    for private_field in [
        "filename",
        "path",
        "position",
        "rotation",
        "orientation",
        "offset_m",
        "rpy",
    ] {
        assert!(!value.to_string().contains(&format!("\"{private_field}\":")));
    }
}

#[test]
fn no_refits_still_shows_all_part_counters_and_skipped_intervals_including_zero() {
    let mut report = fixture();
    report.nights[0].refits.clear();
    report.nights[0].skipped_intervals = 0;
    for part in &mut report.nights[0].parts {
        part.created = 0;
        part.rebuilt = 0;
        part.detected = 0;
    }
    let (text, value) = render(&report);
    assert!(text.contains("夜=2 方式=selected 除外区間数=0 着け替え指定数=0\n"));
    for part in ["torso", "left", "right"] {
        assert!(text.contains(&format!("{part} 0 0 0\n")));
    }
    assert_eq!(value["nights"][0]["refits"], json!([]));
    assert_eq!(value["nights"][0]["skipped_intervals"], 0);
}

#[test]
fn null_and_nonfinite_values_are_dashes_while_zero_remains_numeric() {
    let mut report = fixture();
    let refit = &mut report.nights[0].refits[0];
    refit.at_s = -0.0;
    refit.detected_s = None;
    refit.delay_s = Some(0.0);
    refit.windows[0].estimate_mean_cm = Distances::default();
    refit.windows[0].hold_mean_cm = Distances {
        count: 0,
        median: Cm(Some(f64::NAN)),
        p95: Cm(Some(f64::INFINITY)),
        min: Cm(Some(f64::MAX)),
        max: Cm(None),
    };
    let (text, value) = render(&report);
    assert!(text.contains("指定時刻(s)=0.0 判定時刻(s)=- 判定まで(s)=0.0"));
    assert!(text.contains("estimate_mean_cm - - - - 0\n"));
    assert!(text.contains("hold_mean_cm - - - - 0\n"));
    let refit = &value["nights"][0]["refits"][0];
    assert_eq!(refit["at_s"], 0.0);
    assert!(refit["detected_s"].is_null());
    assert_eq!(refit["delay_s"], 0.0);
    for metric in ["estimate_mean_cm", "hold_mean_cm"] {
        for field in ["median", "p95", "min", "max"] {
            assert!(refit["windows"][0][metric][field].is_null());
        }
    }
    assert!(!text.contains("NaN"));
    assert!(!text.contains("inf"));
    assert!(!text.contains("-0.0"));
}

#[test]
fn rendering_is_deterministic_and_writer_failures_are_propagated() {
    let report = fixture();
    assert_eq!(render(&report), render(&report));
    struct Broken;
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::from(io::ErrorKind::BrokenPipe))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    assert!(write_text(&report, &mut Broken).is_err());
    assert!(write_json(&report, &mut Broken).is_err());
    let (_, empty) = render(&Report::default());
    assert_eq!(empty, json!({"nights":[]}));
}
