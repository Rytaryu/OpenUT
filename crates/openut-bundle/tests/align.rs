use openut_bundle::align::{
    AlignConfig, Alignment, BundleSample, ByteSample, ByteSource, OmittedSample, PoseSample,
    estimate_offset, public_table, raw_correlate, raw_range,
};
use openut_bundle::loss::{Kind, Loss, LossReport, LossValues, Reason};
use openut_bundle::{TimeBase, Timestamp};
use std::collections::BTreeMap;

fn stamp(at: i64) -> Timestamp {
    Timestamp {
        micros: at,
        base: TimeBase::Absolute,
    }
}

fn bundle(at: i64, position: [f64; 3], status: u32, inlier: f64) -> BundleSample {
    BundleSample {
        at: stamp(at),
        session: 1,
        status,
        imu_position: Some(position),
        inlier: Some(inlier),
    }
}

fn pose(at: i64, position: [f64; 3], state: i8) -> PoseSample {
    PoseSample {
        at,
        position: Some(position),
        rotation_wxyz: None,
        angular_velocity_rad_s: None,
        state: Some(state),
        high_flags: 0,
        rotation_invalid: false,
        other_invalid: false,
    }
}

fn alignment(offset_s: f64) -> Alignment {
    Alignment {
        offset_s,
        paired_displacements: 1,
        squared_error: 0.0,
    }
}

fn near(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual} differs from {expected} by more than {tolerance}"
    );
}

fn motion(t: f64) -> [f64; 3] {
    [
        0.3 * (0.7 * t).sin() + 0.08 * (3.2 * t).sin(),
        0.1 * t + 0.2 * (1.6 * t).cos(),
        0.16 * (2.3 * t).sin() + 0.04 * (4.9 * t).cos(),
    ]
}

fn trajectories(offset: i64, lost: bool) -> (Vec<BundleSample>, Vec<PoseSample>) {
    let mut bundle_rows = Vec::new();
    let mut poses = Vec::new();
    for i in 0..=1_100 {
        let at = i * 20_000;
        let t = at as f64 / 1_000_000.0;
        let p = motion(t);
        let untracked = lost && (6.0..8.0).contains(&t);
        let mut b = bundle(
            at + offset,
            [-p[1] + 17.3, p[0] - 29.7, p[2] + 4.9],
            if untracked { 301 } else { 200 },
            60.0,
        );
        let mut d = pose(at, p, if untracked { 0 } else { 2 });
        if untracked {
            // Opposite unrelated paths must not influence movement matching.
            b.imu_position = Some([t * 8.0, 0.0, 0.0]);
            d.position = Some([0.0, -t * 13.0, 0.0]);
        }
        bundle_rows.push(b);
        if (1.0..=19.0).contains(&t) {
            poses.push(d);
        }
    }
    (bundle_rows, poses)
}

#[test]
fn movement_matching_recovers_clock_shift_despite_coordinate_transform_edges_and_loss() {
    let (bundle, poses) = trajectories(1_700_000, true);
    let result = estimate_offset(&bundle, &poses, AlignConfig::default()).unwrap();
    near(result.offset_s, 1.7, 0.040_000_001);
    assert!(result.paired_displacements >= 25);
    assert!(result.squared_error.is_finite());
}

#[test]
fn movement_matching_preserves_negative_clock_shift() {
    let (bundle, poses) = trajectories(-1_700_000, false);
    let result = estimate_offset(&bundle, &poses, AlignConfig::default()).unwrap();
    near(result.offset_s, -1.7, 0.040_000_001);
}

#[test]
fn movement_matching_requires_both_inputs_to_be_tracked() {
    let (mut bundle, mut poses) = trajectories(1_700_000, false);
    for row in &mut bundle {
        row.status = 301;
    }
    assert!(estimate_offset(&bundle, &poses, AlignConfig::default()).is_err());
    for row in &mut bundle {
        row.status = 200;
    }
    for row in &mut poses {
        row.state = Some(0);
    }
    assert!(estimate_offset(&bundle, &poses, AlignConfig::default()).is_err());
}

#[test]
fn second_table_uses_sets_last_state_flags_median_and_net_displacement() {
    let mut poses = vec![
        pose(100_000, [123.456, 0.0, 0.0], 2),
        pose(300_000, [126.456, 4.0, 0.0], 1),
        pose(600_000, [123.456, 0.0, 0.0], 2),
        pose(900_000, [123.456, 0.0, 0.0], 4),
        pose(1_100_000, [130.0, 0.0, 0.0], -1),
    ];
    poses[1].high_flags = 0x10;
    poses[2].high_flags = 0x80;
    let bundle = vec![
        bundle(100_000, [23.456, 0.0, 0.0], 200, 2.0),
        bundle(300_000, [26.456, 4.0, 0.0], 301, 100.0),
        bundle(600_000, [23.456, 0.0, 0.0], 200, 6.0),
        bundle(900_000, [23.456, 0.0, 0.0], 301, 10.0),
    ];
    let table = public_table(
        &bundle,
        &poses,
        &[OmittedSample { at: 450_000 }, OmittedSample { at: 950_000 }],
        alignment(0.0),
    )
    .unwrap();
    let first = table.iter().find(|row| row.at == 0).unwrap();
    assert_eq!(first.dongle_states, [1, 2, 4]);
    assert_eq!(first.dongle_last_state, Some(4));
    assert_eq!(first.high_flag_poses, 2);
    assert_eq!(first.omitted, 2);
    assert_eq!(first.bundle_statuses, [200, 301]);
    near(first.dongle_distance_m.unwrap(), 0.0, 1e-10);
    near(first.imu_distance_m.unwrap(), 0.0, 1e-10);
    near(first.inlier_median.unwrap(), 8.0, 1e-10);
    // DTO Debug output must not accidentally disclose the absolute coordinates.
    let shown = format!("{first:?}");
    assert!(!shown.contains("123.456"));
    assert!(!shown.contains("23.456"));
    assert!(!shown.contains("check_failed"));
    assert!(!shown.contains("rotation"));
}

#[test]
fn second_table_shifts_recording_clock_once_and_keeps_omitted_only_seconds() {
    let table = public_table(
        &[bundle(1_950_000, [0.0; 3], 200, 14.0)],
        &[pose(250_000, [0.0; 3], 2)],
        &[OmittedSample { at: 2_400_000 }],
        alignment(1.7),
    )
    .unwrap();
    let common = table.iter().find(|row| row.at == 1_000_000).unwrap();
    assert_eq!(common.dongle_last_state, Some(2));
    assert_eq!(common.bundle_statuses, [200]);
    let omitted = table.iter().find(|row| row.at == 4_000_000).unwrap();
    assert_eq!(omitted.omitted, 1);
    assert!(omitted.dongle_states.is_empty());
    assert!(omitted.bundle_statuses.is_empty());
    assert_eq!(omitted.dongle_distance_m, None);
    assert_eq!(omitted.inlier_median, None);
}

#[test]
fn byte_correlations_find_synthetic_inlier_byte_without_reporting_values() {
    let mut bundle_rows = Vec::new();
    let mut bytes = Vec::new();
    let mut random = 0x3912_cafe_u32;
    for second in 0..512_i64 {
        let at = second * 1_000_000 + 500_000;
        let value = (second % 128) as u8;
        bundle_rows.push(bundle(at, [0.0; 3], 301, 2.0 * f64::from(value)));
        for offset in 37..50 {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let value = match offset {
                40 => value,
                49 => 17,
                _ => (random >> 24) as u8,
            };
            bytes.push(ByteSample {
                at: at - 1_700_000,
                source: ByteSource::Pose,
                offset,
                value,
            });
        }
        for offset in 0..8 {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            bytes.push(ByteSample {
                at: at - 1_700_000,
                source: ByteSource::Report29,
                offset,
                value: (random >> 24) as u8,
            });
        }
    }
    // An unmatched observation must not become an extra pair or distinct value.
    bytes.push(ByteSample {
        at: 900_000_000,
        source: ByteSource::Pose,
        offset: 40,
        value: 255,
    });
    bytes.push(ByteSample {
        at: 500_000 - 1_700_000,
        source: ByteSource::Pose,
        offset: 36,
        value: 255,
    });
    let correlations = raw_correlate(&bundle_rows, &bytes, alignment(1.7)).unwrap();
    assert_eq!(correlations.len(), 21);
    for row in &correlations {
        assert_eq!(row.pairs, 512);
        if row.source == ByteSource::Pose && row.offset == 40 {
            assert!(row.correlation.unwrap() >= 0.9);
            assert_eq!(row.distinct_values, 128);
        } else if row.source == ByteSource::Pose && row.offset == 49 {
            assert_eq!(row.correlation, None);
            assert_eq!(row.distinct_values, 1);
        } else {
            assert!(row.correlation.unwrap().abs() < 0.3, "{row:?}");
            assert!(row.distinct_values > 100);
        }
    }
}

#[test]
fn correlation_uses_second_median_and_ignores_missing_inlier() {
    let rows = vec![
        bundle(100_000, [0.0; 3], 200, 0.0),
        bundle(500_000, [0.0; 3], 200, 20.0),
        bundle(900_000, [0.0; 3], 200, 100.0),
        bundle(1_100_000, [0.0; 3], 301, 40.0),
        BundleSample {
            inlier: None,
            ..bundle(2_100_000, [0.0; 3], 301, 0.0)
        },
    ];
    let bytes = [
        ByteSample {
            at: 800_000,
            source: ByteSource::Pose,
            offset: 40,
            value: 10,
        },
        ByteSample {
            at: 1_800_000,
            source: ByteSource::Pose,
            offset: 40,
            value: 20,
        },
        ByteSample {
            at: 2_800_000,
            source: ByteSource::Pose,
            offset: 40,
            value: 250,
        },
    ];
    let correlations = raw_correlate(&rows, &bytes, alignment(0.0)).unwrap();
    assert_eq!(correlations.len(), 1);
    assert_eq!(correlations[0].pairs, 2);
    assert_eq!(correlations[0].distinct_values, 2);
    near(correlations[0].correlation.unwrap(), 1.0, 1e-12);
}

fn loss(id: u64, session: u64, from: i64, to: i64) -> Loss {
    Loss {
        id,
        session,
        start: stamp(from),
        end: stamp(to),
        duration_s: (to - from) as f64 / 1_000_000.0,
        frames: 1,
        unfinished: false,
        kind: Kind::Unknown,
        chain: id,
        in_chain: false,
        checks: BTreeMap::new(),
        unchecked: BTreeMap::new(),
        reason: Reason::default(),
        drift_m: None,
        drift: None,
        drift_max_at: None,
        drift_end_m: None,
        weak_recovery: None,
        post_inlier: None,
        jump_m: None,
        values: LossValues::default(),
        runaway: None,
        runaway_nearest: None,
        crash: None,
    }
}

#[test]
fn raw_range_uses_last_tracked_baseline_and_keeps_independent_failure_counts() {
    let report = LossReport {
        losses: vec![loss(7, 4, 2_000_000, 4_000_000)],
        ..LossReport::default()
    };
    let mut invalid_rotation = pose(2_100_000, [10.0, 0.0, 0.0], 0);
    invalid_rotation.rotation_invalid = true;
    let poses = [
        pose(100_000, [50.0, 0.0, 0.0], 2),
        pose(200_000, [60.123, 0.0, 0.0], 2),
        pose(250_000, [70.0, 0.0, 0.0], 0),
        pose(500_000, [-101.0, 0.0, 0.0], 0),
        invalid_rotation,
        pose(2_500_000, [90.0, 0.0, 0.0], 2),
    ];
    let rows = raw_range(&report, &poses, alignment(1.7)).unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!((row.loss, row.session, row.poses), (7, 4, 2));
    assert_eq!((row.over_100m, row.rotation, row.other), (1, 1, 0));
    near(row.max_distance_m.unwrap(), 161.1, 1e-9);
    near(row.end_distance_m.unwrap(), 50.1, 1e-9);
    let shown = format!("{row:?}");
    assert!(!shown.contains("60.123"));
    assert!(!shown.contains("-101.0"));
}

#[test]
fn raw_range_counts_one_pose_in_every_failed_check_and_unreadable_pose_only_as_other() {
    let report = LossReport {
        losses: vec![loss(1, 1, 1_000_000, 3_000_000)],
        ..LossReport::default()
    };
    let mut all_failures = pose(1_500_000, [-101.0, 0.0, 0.0], 0);
    all_failures.rotation_invalid = true;
    all_failures.other_invalid = true;
    let unreadable = PoseSample {
        at: 2_500_000,
        position: None,
        rotation_wxyz: None,
        angular_velocity_rad_s: None,
        state: None,
        high_flags: 0,
        rotation_invalid: false,
        other_invalid: true,
    };
    let rows = raw_range(
        &report,
        &[
            pose(900_000, [60.123, 0.0, 0.0], 2),
            all_failures,
            unreadable,
        ],
        alignment(0.0),
    )
    .unwrap();
    assert_eq!(rows[0].poses, 2);
    assert_eq!(
        (rows[0].over_100m, rows[0].rotation, rows[0].other),
        (1, 1, 2)
    );
    near(rows[0].max_distance_m.unwrap(), 161.1, 1e-9);
    assert_eq!(rows[0].end_distance_m, None);
}

#[test]
fn raw_range_keeps_loss_scope_and_does_not_invent_a_baseline() {
    let report = LossReport {
        losses: vec![
            loss(1, 1, 1_000_000, 2_000_000),
            loss(2, 2, 4_000_000, 5_000_000),
        ],
        ..LossReport::default()
    };
    let rows = raw_range(
        &report,
        &[
            pose(1_500_000, [2.0, 0.0, 0.0], 0),
            pose(3_500_000, [10.0, 0.0, 0.0], 2),
            pose(4_500_000, [13.0, 4.0, 0.0], 0),
        ],
        alignment(0.0),
    )
    .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].poses, 1);
    assert_eq!(rows[0].max_distance_m, None);
    assert_eq!(rows[0].end_distance_m, None);
    assert_eq!(rows[1].poses, 1);
    near(rows[1].max_distance_m.unwrap(), 5.0, 1e-12);
    near(rows[1].end_distance_m.unwrap(), 5.0, 1e-12);
}

#[test]
fn empty_relative_nonfinite_and_extreme_time_inputs_do_not_produce_fake_alignment() {
    assert!(estimate_offset(&[], &[], AlignConfig::default()).is_err());
    let (mut bundle_rows, mut poses) = trajectories(1_700_000, false);
    for row in &mut bundle_rows {
        row.at.base = TimeBase::Relative;
    }
    assert!(estimate_offset(&bundle_rows, &poses, AlignConfig::default()).is_err());
    for row in &mut bundle_rows {
        row.at.base = TimeBase::Absolute;
        row.imu_position = Some([f64::NAN; 3]);
    }
    assert!(estimate_offset(&bundle_rows, &poses, AlignConfig::default()).is_err());
    for row in &mut poses {
        row.position = Some([f64::INFINITY; 3]);
    }
    assert!(estimate_offset(&bundle_rows, &poses, AlignConfig::default()).is_err());
    assert!(
        public_table(
            &[],
            &[pose(i64::MAX, [0.0; 3], 2)],
            &[],
            alignment(f64::NAN)
        )
        .is_err()
    );
    assert!(public_table(&[], &[pose(i64::MAX, [0.0; 3], 2)], &[], alignment(1.0)).is_err());
    assert!(raw_correlate(&[], &[], alignment(f64::INFINITY)).is_err());
    assert!(raw_range(&LossReport::default(), &[], alignment(f64::NAN)).is_err());
}

#[test]
fn offset_matching_cannot_bridge_sparse_gaps() {
    let bundle = [
        bundle(0, [0.0; 3], 200, 10.0),
        bundle(10_000_000, [1.0; 3], 200, 10.0),
    ];
    let poses = [pose(0, [0.0; 3], 2), pose(10_000_000, [1.0; 3], 2)];
    assert!(estimate_offset(&bundle, &poses, AlignConfig::default()).is_err());
}

#[test]
fn short_motion_clusters_separated_by_a_century_cannot_form_clock_evidence() {
    let century = 100_i64 * 365 * 24 * 60 * 60 * 1_000_000;
    let mut bundles = Vec::new();
    let mut poses = Vec::new();
    for start in [0, century] {
        for index in 0..=100 {
            let elapsed = index * 20_000;
            let position = motion(elapsed as f64 / 1_000_000.0);
            bundles.push(bundle(start + elapsed + 1_700_000, position, 200, 20.0));
            poses.push(pose(start + elapsed, position, 2));
        }
    }
    assert!(estimate_offset(&bundles, &poses, AlignConfig::default()).is_err());
}
