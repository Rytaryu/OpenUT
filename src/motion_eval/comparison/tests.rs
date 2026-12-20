use super::*;

fn sample(max: f64, early: f64, length_us: u64) -> IntervalSample {
    IntervalSample {
        tracker: "a / 0".to_owned(),
        length_us,
        hold: Measures {
            mean_m: max / 2.0,
            end_m: max,
            max_m: max,
        },
        early_hold_max_m: early,
        ..IntervalSample::default()
    }
}

#[test]
fn motion_physical_boundaries_survive_f32_recording_precision() {
    for boundary in [0.03, f64::from(0.03_f32)] {
        assert_eq!(classify(&sample(boundary, 0.0, 3_000_000)), Motion::Other);
    }
    assert_eq!(classify(&sample(0.0299, 0.0, 3_000_000)), Motion::Still);
    assert_eq!(classify(&sample(0.0999, 0.0, 3_000_000)), Motion::Other);
    for boundary in [0.10, f64::from(0.10_f32)] {
        assert_eq!(classify(&sample(boundary, 0.03, 3_000_000)), Motion::Late);
        assert_eq!(
            classify(&sample(boundary, f64::from(0.03_f32), 3_000_000)),
            Motion::Late
        );
        assert_eq!(
            classify(&sample(boundary, 0.0301, 3_000_000)),
            Motion::Moving
        );
        assert_eq!(classify(&sample(boundary, 0.0, 2_999_999)), Motion::Moving);
    }
}

fn run(values: &[f64], hold: f64) -> VariantReplay {
    VariantReplay {
        nights: vec![NightReplay {
            night: 1,
            intervals: values
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let mut s = sample(hold, 0.0, 3_000_000);
                    s.start_us = i as u64 * 10_000_000;
                    s.learn_us = i as u64 * 300_000_000;
                    s.estimate.mean_m = *v;
                    s.estimate.end_m = *v;
                    s.estimate.max_m = *v;
                    s
                })
                .collect(),
            ..NightReplay::default()
        }],
    }
}

#[test]
fn paired_values_match_manual_arithmetic_at_published_precision() {
    let names = vec!["base".to_owned(), "trial".to_owned()];
    let result = assemble(
        &names,
        vec![
            run(&[0.2, 0.4, 0.1, 0.3], 0.6),
            run(&[0.1, 0.5, 0.1, 0.1], 0.6),
        ],
        1,
        false,
        false,
    )
    .unwrap();
    let p = result
        .paired
        .iter()
        .find(|p| p.night.is_none() && p.tracker == "all")
        .unwrap();
    assert_eq!(p.intervals, 4);
    assert_eq!(p.improved_fraction, Some(0.5));
    assert!((p.delta_median_cm.0.unwrap() + 0.05).abs() < 1e-12);
    assert!((p.delta_p95_cm.0.unwrap() - 0.1).abs() < 1e-12);
    let bins: Vec<_> = result
        .learning
        .iter()
        .filter(|r| r.tracker == "all" && r.variant == "base")
        .collect();
    assert_eq!(
        bins.iter().map(|r| r.intervals).collect::<Vec<_>>(),
        [1, 1, 2, 0, 0, 0]
    );
    assert_eq!(
        result
            .groups
            .iter()
            .find(|g| g.night.is_none() && g.tracker == "all" && g.variant == "base")
            .unwrap()
            .moving
            .mean_cm,
        Cm(Some(0.25))
    );
}

#[test]
fn variant_named_hold_does_not_alias_fixed_baseline() {
    let result = assemble(
        &["base".to_owned(), "hold".to_owned()],
        vec![run(&[0.1], 1.0), run(&[0.3], 1.0)],
        1,
        false,
        false,
    )
    .unwrap();
    let fixed = result
        .groups
        .iter()
        .find(|g| g.night.is_none() && g.tracker == "all" && g.hold)
        .unwrap();
    let named = result
        .groups
        .iter()
        .find(|g| g.night.is_none() && g.tracker == "all" && !g.hold && g.variant == "hold")
        .unwrap();
    assert_eq!(fixed.all.mean_cm, Cm(Some(0.5)));
    assert_eq!(named.all.mean_cm, Cm(Some(0.3)));
    assert_eq!(result.paired[0].delta_median_cm, Cm(Some(0.2)));
}

#[test]
fn mismatched_windows_are_rejected_instead_of_silently_unpaired() {
    let names = vec!["base".to_owned(), "trial".to_owned()];
    assert!(
        assemble(
            &names,
            vec![run(&[0.1, 0.2], 0.6), run(&[0.1], 0.6)],
            1,
            false,
            false
        )
        .is_err()
    );
    let mut shifted = run(&[0.1, 0.2], 0.6);
    shifted.nights[0].intervals[0].start_us += 1;
    assert!(
        assemble(
            &names,
            vec![run(&[0.1, 0.2], 0.6), shifted],
            1,
            false,
            false
        )
        .is_err()
    );
}

#[test]
fn scalar_distance_presentation_rounds_after_aggregation_and_has_no_negative_zero() {
    assert_eq!(serde_json::to_string(&Cm(Some(1.234567))).unwrap(), "123.5");
    assert_eq!(
        serde_json::to_string(&Cm(Some(-0.00000001))).unwrap(),
        "0.0"
    );
    assert_eq!(serde_json::to_string(&Cm(None)).unwrap(), "null");
    let s = run(&[1.234567], 1.0);
    let scenario = assemble(&["base".to_owned()], vec![s], 1, true, false).unwrap();
    let out = serde_json::to_string(&scenario.intervals[0]).unwrap();
    assert!(!out.contains("1.234567"));
    assert!(out.contains("\"mean_cm\":123.5"));
    assert!(out.contains("\"turn_s\":null"));
    assert!(out.contains("\"ood_s\":0.0"));
    assert!(out.contains("\"guard\":0"));
}

#[test]
fn readiness_preserves_each_reset_and_calculates_medians_from_full_precision() {
    let mut run = run(&[0.1], 1.0);
    run.nights[0].readiness = vec![
        ReadySample {
            tracker: "a / 0".to_owned(),
            full_min: Some(1.23),
            empty_min: Some(0.6),
            joint_min: None,
            ..ReadySample::default()
        },
        ReadySample {
            tracker: "a / 0".to_owned(),
            reset_us: 60_000_000,
            full_min: Some(2.34),
            empty_min: None,
            joint_min: Some(0.9),
        },
    ];
    let result = assemble(&["base".to_owned()], vec![run], 1, false, false).unwrap();
    assert_eq!(result.readiness.len(), 2);
    assert_eq!(result.readiness[1].reset_s, 60.0);
    assert!((result.readiness_medians[0].full_min.unwrap() - 1.785).abs() < 1e-12);
    assert_eq!(result.readiness_medians[0].empty_min, Some(0.6));
    assert_eq!(result.readiness_medians[0].joint_min, Some(0.9));
}

#[test]
fn paired_wins_and_deltas_use_the_published_tenth_centimetre_values() {
    let names = vec!["base".to_owned(), "trial".to_owned()];
    let result = assemble(
        &names,
        vec![
            run(&[0.01234, 0.01249, 0.01251], 1.0),
            run(&[0.01233, 0.01251, 0.01249], 1.0),
        ],
        1,
        false,
        false,
    )
    .unwrap();
    let p = result
        .paired
        .iter()
        .find(|p| p.night.is_none() && p.tracker == "all")
        .unwrap();
    assert_eq!(p.improved_fraction, Some(1.0 / 3.0));
    assert_eq!(p.delta_median_cm, Cm(Some(0.0)));
    assert_eq!(p.delta_p95_cm, Cm(Some(0.001)));
    let first = &result.intervals[0];
    assert_eq!(
        serde_json::to_string(&first.variants["base"].mean_cm).unwrap(),
        "1.2"
    );
    assert_eq!(
        serde_json::to_string(&first.variants["trial"].mean_cm).unwrap(),
        "1.2"
    );
    assert_eq!(serde_json::to_string(&p.delta_p95_cm).unwrap(), "0.1");
}

#[test]
fn ridge_fraction_counts_any_ridge_use_without_changing_the_first_selected_model() {
    let mut input = run(&[0.1], 1.0);
    let value = &mut input.nights[0].intervals[0].estimate;
    value.model = true;
    value.used = Some("hmd".to_owned());
    value.ridge = true;
    let result = assemble(&["base".to_owned()], vec![input], 1, false, false).unwrap();
    let row = result
        .groups
        .iter()
        .find(|g| g.night.is_none() && g.tracker == "all" && !g.hold)
        .unwrap();
    assert_eq!(row.ridge_fraction, 1.0);
    assert_eq!(
        result.intervals[0].variants["base"].used.as_deref(),
        Some("hmd")
    );
    assert!(result.intervals[0].variants["base"].ridge);
}
