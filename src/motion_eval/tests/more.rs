use super::*;

#[test]
fn tracker_velocity_matches_recorded_pipeline_settings_and_transition_gates() {
    let Row::Space(space) = space(0) else {
        unreachable!()
    };
    let Row::Header(mut h) = header() else {
        unreachable!()
    };
    h.settings.send_velocity = true;
    let mut context = replay::Context::default();
    context.observe_row(&Row::Header(h));
    for (i, status, raw, expected) in [
        (0, 2, 1.0, 0.0),
        (1, 2, 1.0, 1.0),
        (2, 2, 20.1, 0.0),
        (3, 4, 1.0, 0.0),
        (4, 2, 1.0, 0.0),
        (5, 2, 1.0, 1.0),
    ] {
        let Row::Pose(mut p) = pose(i * 100_000, 'A', 1, [0.0; 3], [1.0, 0.0, 0.0, 0.0], status)
        else {
            unreachable!()
        };
        p.v = Some([raw, 0.0, 0.0]);
        let value = context.convert(&p, Some(&space), false).unwrap();
        assert_eq!(value.sample.velocity.x, expected);
        assert_eq!(value.raw_velocity.x, f64::from(raw));
    }
    let Row::Pose(mut invalid) = pose(600_000, 'A', 1, [0.0; 3], [1.0, 0.0, 0.0, 0.0], -1) else {
        unreachable!()
    };
    invalid.q = None;
    assert!(context.convert(&invalid, Some(&space), false).is_none());
    let Row::Pose(mut p) = pose(700_000, 'A', 1, [0.0; 3], [1.0, 0.0, 0.0, 0.0], 2) else {
        unreachable!()
    };
    p.v = Some([1.0, 0.0, 0.0]);
    assert_eq!(
        context
            .convert(&p, Some(&space), false)
            .unwrap()
            .sample
            .velocity,
        Vec3::ZERO
    );
    context.observe_row(&header());
    assert_eq!(
        context
            .convert(&p, Some(&space), false)
            .unwrap()
            .sample
            .velocity,
        Vec3::ZERO
    );
}

#[test]
fn known_transform_matches_axis_body_calibration_and_physical_origin() {
    let Row::Space(mut space) = space(0) else {
        unreachable!()
    };
    space.axis_map = "+z+x+y".to_owned();
    space.body_rotation = "+x-y-z".to_owned();
    space.calibration = Some(mr::Calibration {
        yaw_rad: std::f64::consts::FRAC_PI_2,
        translation: [10.0, 20.0, 30.0],
        scale: 2.0,
    });
    space.origin_offset = [0.1, 0.0, 0.0];
    let Row::Pose(p) = pose(
        0,
        'A',
        1,
        [1.0, 2.0, 3.0],
        q32(Quat::yaw(std::f64::consts::FRAC_PI_2)),
        2,
    ) else {
        unreachable!()
    };
    let mut context = replay::Context::default();
    let v = context.convert(&p, Some(&space), false).unwrap();
    assert_eq!(v.sample.position, Vec3::new(14.0, 22.0, f64::from(24.1f32)));
    let expected = Quat::yaw(std::f64::consts::FRAC_PI_2)
        * Quat::new(
            std::f64::consts::FRAC_1_SQRT_2,
            0.0,
            0.0,
            std::f64::consts::FRAC_1_SQRT_2,
        )
        * Quat::new(0.0, 1.0, 0.0, 0.0);
    let q = v.sample.rotation;
    assert!(
        (q.w * expected.w + q.x * expected.x + q.y * expected.y + q.z * expected.z).abs()
            > 0.999999
    );
}

#[test]
fn worn_hmd_is_qualified_but_controller_worn_flag_is_not_a_gate() {
    let Row::Vr(mut row) = vr(0, [0.0; 3], [1.0, 0.0, 0.0, 0.0]) else {
        unreachable!()
    };
    row.dev[0].worn = Some(false);
    row.dev[1].worn = Some(false);
    let parsed = mr::parse_line(&serde_json::to_vec(&Row::Vr(row.clone())).unwrap()).unwrap();
    assert_eq!(parsed.unknown_fields, 0);
    let Row::Vr(parsed) = parsed.row.unwrap() else {
        unreachable!()
    };
    assert_eq!(parsed.dev[0].worn, Some(false));
    assert_eq!(parsed.dev[1].worn, None);
    let mut context = replay::Context::default();
    context.observe_row(&Row::Vr(row.clone()));
    assert!(context.hmd(0).is_none());
    row.dev[0].worn = Some(true);
    context.observe_row(&Row::Vr(row));
    assert!(context.hmd(100_000).is_some());
    assert!(context.hmd(100_001).is_none());
}

#[test]
fn text_contains_complete_error_tables_ranges_and_a4_counts() {
    let d = report::Distribution {
        count: 2,
        median: Some(0.21),
        p95: Some(0.32),
        min: Some(0.13),
        max: Some(0.47),
    };
    let e = report::Errors {
        mean_m: d.clone(),
        end_m: d.clone(),
        max_m: d.clone(),
        drift_m: Default::default(),
    };
    let h = report::Horizon {
        length_s: 10.0,
        estimate: e.clone(),
        hold: e.clone(),
        model_estimate: e.clone(),
        model_hold: e,
        worse_max_by_30cm: 7,
        hold_max_below_50cm_estimate_above_1m: 9,
        ..Default::default()
    };
    let mut r = Report::default();
    r.combined.artificial.insert("10.0".to_owned(), h);
    r.combined.real_losses.insert(
        "group".to_owned(),
        report::RealLoss {
            count: 2,
            duration_s: d.clone(),
            recovery_estimate_m: d.clone(),
            recovery_hold_m: d,
            ..Default::default()
        },
    );
    let mut text = Vec::new();
    report::write_text(&r, &mut text).unwrap();
    let text = String::from_utf8(text).unwrap();
    for line in [
        "推定 全区間 E_mean 2 21.0 32.0 13.0 47.0",
        "推定 全区間 E_max 2 21.0 32.0 13.0 47.0",
        "固定 モデル区間 E_max 2 21.0 32.0 13.0 47.0",
        "長さ(s) 2 0.210 0.320 0.130 0.470",
        "復帰時の飛び・推定(cm) 2 21.0 32.0 13.0 47.0",
        "30cm以上大きい区間=7",
        "推定が1m超の区間=9",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
}

#[test]
fn override_and_recorded_edge_cases_produce_clamp_switch_fixing_and_score_counts() {
    let mut rows = vec![header(), space(0)];
    for i in 0..=3200 {
        let t = i as f64 * 0.1;
        let (mut tracker, torso, hmd, head) = body(t);
        if t >= 294.0 {
            tracker.x += ((t - 294.0) / 5.0).clamp(0.0, 1.0);
        }
        let at = i * 100_000;
        let mut reference = vr(at, p32(hmd), q32(head));
        if (303.0..305.0).contains(&t)
            && let Row::Vr(row) = &mut reference
        {
            row.dev[0].ok = false;
        }
        rows.push(reference);
        rows.push(pose(at, 'A', 1, p32(tracker), q32(torso), 2));
    }
    let fixture = Fixture::new(&rows);
    let mut opts = options(&fixture.0);
    opts.params.set("ref_max_m", "0.1").unwrap();
    opts.overrides
        .insert("ref_max_m".to_owned(), "0.1".to_owned());
    let result = evaluate(&opts).unwrap();
    let h = &result.trackers["A / 1"].artificial["10.0"];
    assert!(h.model_intervals > 0);
    assert!(h.clamped_intervals > 0, "{h:?}");
    assert!(h.switched_or_held_intervals > 0, "{h:?}");
    assert!(h.offset_fixing_intervals > 0, "{h:?}");
    assert!(!h.score_bins_5cm.is_empty());
    assert_eq!(
        h.score_bins_5cm.values().map(|v| v.count).sum::<u64>(),
        h.model_intervals
    );
    assert_eq!(result.overrides["ref_max_m"], "0.1");
    assert!(h.estimate.end_m.median.unwrap() > 0.1);
}
