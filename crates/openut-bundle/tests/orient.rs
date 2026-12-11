use std::collections::BTreeSet;

use openut_bundle::orient::{
    BundleOrientation, CameraAxis, EulerSpec, OrientConfig, OrientReport, PoseOrientation,
    Rotation, compare,
};

const BASE: i64 = 1_800_000_000_000_000;

fn next(state: &mut u64) -> f64 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    ((*state >> 32) as u32) as f64 / f64::from(u32::MAX)
}

fn angles(state: &mut u64) -> [f64; 3] {
    [
        (next(state) - 0.5) * 5.6,
        (next(state) - 0.5) * 2.4,
        (next(state) - 0.5) * 5.0,
    ]
}

fn pose(at: i64, rotation: Rotation) -> PoseOrientation {
    PoseOrientation {
        at,
        rotation_wxyz: Some(rotation.quaternion()),
        angular_velocity_rad_s: Some([0.0; 3]),
        state: Some(2),
        valid: true,
    }
}

fn identity() -> Rotation {
    Rotation::from_quaternion([1.0, 0.0, 0.0, 0.0]).unwrap()
}

fn yaw(degrees: f64) -> Rotation {
    "Y+yaw,X+pitch,Z+roll"
        .parse::<EulerSpec>()
        .unwrap()
        .rotation([degrees.to_radians(), 0.0, 0.0])
        .unwrap()
}

fn synthetic(
    reading: &str,
    count: usize,
    shift_us: i64,
    roll_zero: bool,
) -> (Vec<BundleOrientation>, Vec<PoseOrientation>) {
    let reading: EulerSpec = reading.parse().unwrap();
    let mut state = 0x8780_0011_2233_4455;
    let mut rows = Vec::with_capacity(count);
    let mut poses = Vec::with_capacity(count);
    for index in 0..count {
        let mut a = angles(&mut state);
        if roll_zero {
            a[2] = 0.0;
        }
        let at = BASE + index as i64 * 500_000;
        rows.push(BundleOrientation { at, angles_rad: a });
        poses.push(pose(at - shift_us, reading.rotation(a).unwrap()));
    }
    (rows, poses)
}

fn config() -> OrientConfig {
    OrientConfig {
        min_pairs: 1,
        ..OrientConfig::default()
    }
}

fn failed(report: &OrientReport, reason: &str) -> bool {
    report
        .failed
        .iter()
        .any(|failure| failure.as_str() == reason)
}

fn report_signature(report: &OrientReport) -> Vec<(String, u64, u64, u64)> {
    report
        .candidates
        .iter()
        .map(|candidate| {
            (
                candidate.euler.to_string(),
                candidate.median_deg.to_bits(),
                candidate.p95_deg.to_bits(),
                candidate.camera_median_deg.to_bits(),
            )
        })
        .collect()
}

fn near(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "actual {actual}, expected {expected}, tolerance {tolerance}"
    );
}

#[test]
fn all_288_readings_have_unique_canonical_round_trips() {
    let candidates = EulerSpec::candidates();
    assert_eq!(candidates.len(), 288);
    let names: Vec<_> = candidates.iter().map(ToString::to_string).collect();
    assert_eq!(names.iter().collect::<BTreeSet<_>>().len(), 288);
    assert!(names.windows(2).all(|pair| pair[0] < pair[1]));
    for name in names {
        assert_eq!(name.parse::<EulerSpec>().unwrap().to_string(), name);
    }
    for invalid in [
        "",
        "Y+yaw,X+pitch",
        "Y+yaw,X+pitch,Z+roll,W+roll",
        "Y+yaw,X+pitch,Z+roll,",
        "Y+yaw,Y+pitch,Z+roll",
        "Y+yaw,X+yaw,Z+roll",
        "Yyaw,X+pitch,Z+roll",
        "Y+yaw,X+pitch,Zroll",
        "Y+yaw,X+pitch,Z+unknown",
        "Y+yaw,X+pitch,Z++roll",
    ] {
        assert!(invalid.parse::<EulerSpec>().is_err(), "{invalid}");
    }
}

#[test]
fn rotations_use_right_handed_yaw_and_the_documented_matrix_order() {
    let reading: EulerSpec = "Y+yaw,X+pitch,Z+roll".parse().unwrap();
    let rotated = reading
        .rotation([90.0_f64.to_radians(), 0.0, 0.0])
        .unwrap()
        .apply([1.0, 0.0, 0.0]);
    for (actual, expected) in rotated.into_iter().zip([0.0, 0.0, -1.0]) {
        near(actual, expected, 1e-12);
    }

    // Independent sequential rotation of a column vector: Z, then X, then Y.
    let [y, x, z] = [0.43_f64, -0.71, 1.13];
    let v = [0.2_f64, -0.4, 0.8];
    let rz = [
        z.cos() * v[0] - z.sin() * v[1],
        z.sin() * v[0] + z.cos() * v[1],
        v[2],
    ];
    let rx = [
        rz[0],
        x.cos() * rz[1] - x.sin() * rz[2],
        x.sin() * rz[1] + x.cos() * rz[2],
    ];
    let expected = [
        y.cos() * rx[0] + y.sin() * rx[2],
        rx[1],
        -y.sin() * rx[0] + y.cos() * rx[2],
    ];
    let actual = reading.rotation([y, x, z]).unwrap().apply(v);
    for (actual, expected) in actual.into_iter().zip(expected) {
        near(actual, expected, 1e-12);
    }
    assert!(reading.rotation([f64::NAN, 0.0, 0.0]).is_none());
}

#[test]
fn quaternion_normalization_sign_and_camera_axis_have_consistent_geometry() {
    let q = yaw(60.0).quaternion();
    let scaled = Rotation::from_quaternion(q.map(|value| value * -3.0)).unwrap();
    near(scaled.angle_deg(yaw(60.0)), 0.0, 1e-5);
    near(identity().angle_deg(yaw(60.0)), 60.0, 1e-10);
    assert!(Rotation::from_quaternion([0.0; 4]).is_none());
    assert!(Rotation::from_quaternion([1.0, 0.0, f64::NAN, 0.0]).is_none());
    assert!(Rotation::from_quaternion([f64::INFINITY, 0.0, 0.0, 0.0]).is_none());
    assert_eq!(CameraAxis::default().to_string(), "-Y");
    for name in ["+X", "-X", "+Y", "-Y", "+Z", "-Z"] {
        let axis: CameraAxis = name.parse().unwrap();
        assert_eq!(axis.to_string(), name);
        let direction = scaled.camera_direction(axis);
        near(
            direction.into_iter().map(|v| v * v).sum::<f64>(),
            1.0,
            1e-12,
        );
    }
    for invalid in ["Y", "x", "+W", "++X", ""] {
        assert!(invalid.parse::<CameraAxis>().is_err(), "{invalid}");
    }
    let down = yaw(60.0).camera_direction(CameraAxis::NegY);
    for (actual, expected) in down.into_iter().zip([0.0, -1.0, 0.0]) {
        near(actual, expected, 1e-12);
    }
}

#[test]
fn three_seeded_readings_are_determined_with_their_true_mapping_first() {
    for name in [
        "Y+yaw,X+pitch,Z+roll",
        "Z-roll,X+pitch,Y-yaw",
        "X+pitch,Y+yaw,Z+roll",
    ] {
        let (rows, poses) = synthetic(name, 620, 0, false);
        let report = compare(
            &rows,
            &poses,
            0.0,
            &OrientConfig::default(),
            CameraAxis::default(),
        )
        .unwrap();
        assert_eq!(report.pairs, 620);
        assert!(report.determined, "{name}: {:?}", report.failed);
        assert_eq!(report.candidates.len(), 5);
        assert_eq!(report.candidates[0].euler.to_string(), name);
        assert!(report.candidates[0].median_deg <= 0.5);
        assert!(report.failed.is_empty());
    }
}

#[test]
fn a_positive_clock_offset_shifts_recording_samples_and_input_order_is_irrelevant() {
    let (mut rows, mut poses) = synthetic("Z-roll,X+pitch,Y-yaw", 620, 1_700_000, false);
    let shifted = compare(
        &rows,
        &poses,
        1.7,
        &OrientConfig::default(),
        CameraAxis::default(),
    )
    .unwrap();
    assert!(shifted.determined);
    assert_eq!(shifted.pairs, 620);
    let (normal_rows, normal_poses) = synthetic("Z-roll,X+pitch,Y-yaw", 620, 0, false);
    let normal = compare(
        &normal_rows,
        &normal_poses,
        0.0,
        &OrientConfig::default(),
        CameraAxis::default(),
    )
    .unwrap();
    assert_eq!(report_signature(&shifted), report_signature(&normal));
    rows.reverse();
    poses.rotate_left(137);
    let shuffled = compare(
        &rows,
        &poses,
        1.7,
        &OrientConfig::default(),
        CameraAxis::default(),
    )
    .unwrap();
    assert_eq!(report_signature(&shifted), report_signature(&shuffled));
    assert_eq!(shuffled.pairs, shifted.pairs);
    assert_eq!(shuffled.determined, shifted.determined);
}

#[test]
fn too_few_pairs_zero_roll_and_unrelated_rotations_have_the_documented_reasons() {
    let (rows, poses) = synthetic("Y+yaw,X+pitch,Z+roll", 599, 0, false);
    let report = compare(
        &rows,
        &poses,
        0.0,
        &OrientConfig::default(),
        CameraAxis::default(),
    )
    .unwrap();
    assert!(!report.determined);
    assert!(failed(&report, "few_pairs"));

    let (rows, poses) = synthetic("Y+yaw,X+pitch,Z+roll", 620, 0, true);
    let report = compare(
        &rows,
        &poses,
        0.0,
        &OrientConfig::default(),
        CameraAxis::default(),
    )
    .unwrap();
    assert!(!report.determined);
    assert!(failed(&report, "ambiguous"));
    assert!(!failed(&report, "no_match"));

    let (rows, mut poses) = synthetic("Y+yaw,X+pitch,Z+roll", 620, 0, false);
    let reading: EulerSpec = "Y+yaw,X+pitch,Z+roll".parse().unwrap();
    let mut independent_state = 0x1928_3746_5544_3322;
    for pose in &mut poses {
        pose.rotation_wxyz = Some(
            reading
                .rotation(angles(&mut independent_state))
                .unwrap()
                .quaternion(),
        );
    }
    let report = compare(
        &rows,
        &poses,
        0.0,
        &OrientConfig::default(),
        CameraAxis::default(),
    )
    .unwrap();
    assert!(!report.determined);
    assert!(failed(&report, "no_match"));
}

#[test]
fn nearest_slow_pose_wins_even_when_a_fast_pose_is_closer() {
    let row = BundleOrientation {
        at: BASE,
        angles_rad: [0.0; 3],
    };
    let mut fast = pose(BASE, yaw(90.0));
    fast.angular_velocity_rad_s = Some([2.0, 0.0, 0.0]);
    let slow = pose(BASE + 10_000, identity());
    let report = compare(&[row], &[fast, slow], 0.0, &config(), CameraAxis::default()).unwrap();
    assert_eq!(report.pairs, 1);
    assert_eq!(report.skipped.fast, 0);
    assert_eq!(report.skipped.no_pose, 0);
    near(report.candidates[0].median_deg, 0.0, 1e-5);
}

#[test]
fn nearest_pose_ties_choose_the_earlier_sample_and_time_limits_are_inclusive() {
    let row = BundleOrientation {
        at: BASE,
        angles_rad: [0.0; 3],
    };
    let report = compare(
        std::slice::from_ref(&row),
        &[
            pose(BASE + 20_000, yaw(90.0)),
            pose(BASE - 20_000, identity()),
        ],
        0.0,
        &config(),
        CameraAxis::default(),
    )
    .unwrap();
    assert_eq!(report.pairs, 1);
    near(report.candidates[0].median_deg, 0.0, 1e-5);

    let report = compare(
        &[row],
        &[
            pose(BASE + 20_001, identity()),
            pose(BASE - 20_001, identity()),
        ],
        0.0,
        &config(),
        CameraAxis::default(),
    )
    .unwrap();
    assert_eq!(report.pairs, 0);
    assert_eq!(report.skipped.no_pose, 1);
}

#[test]
fn skipped_fast_and_missing_samples_are_counted_before_downsampling() {
    let base = BASE / 500_000 * 500_000;
    let rows = [100_000, 200_000, 300_000, 400_000].map(|offset| BundleOrientation {
        at: base + offset,
        angles_rad: [0.0; 3],
    });
    let mut fast = pose(base + 300_000, identity());
    fast.angular_velocity_rad_s = Some([2.0, 0.0, 0.0]);
    let report = compare(
        &rows,
        &[
            pose(base + 100_000, identity()),
            pose(base + 200_000, yaw(90.0)),
            fast,
        ],
        0.0,
        &config(),
        CameraAxis::default(),
    )
    .unwrap();
    assert_eq!(report.pairs, 1);
    assert_eq!(report.skipped.fast, 1);
    assert_eq!(report.skipped.no_pose, 1);
    near(report.candidates[0].median_deg, 0.0, 1e-5);
}

#[test]
fn invalid_recording_samples_do_not_become_pairs() {
    let rows = (0..5)
        .map(|index| BundleOrientation {
            at: BASE + index * 500_000,
            angles_rad: [0.0; 3],
        })
        .collect::<Vec<_>>();
    let mut poses = rows
        .iter()
        .map(|row| pose(row.at, identity()))
        .collect::<Vec<_>>();
    poses[0].state = Some(3);
    poses[1].valid = false;
    poses[2].rotation_wxyz = None;
    poses[3].angular_velocity_rad_s = Some([f64::NAN, 0.0, 0.0]);
    poses[4].rotation_wxyz = Some([0.0; 4]);
    let report = compare(&rows, &poses, 0.0, &config(), CameraAxis::default()).unwrap();
    assert_eq!(report.pairs, 0);
    assert_eq!(report.skipped.fast, 0);
    assert_eq!(report.skipped.no_pose, 5);
    assert!(report.candidates.is_empty());
    for reason in ["few_pairs", "no_match", "ambiguous"] {
        assert!(failed(&report, reason));
    }
}

#[test]
fn rank_percentiles_and_camera_angles_are_independent_of_full_rotation_error() {
    let rows = (0..20)
        .map(|index| BundleOrientation {
            at: BASE + index * 500_000,
            angles_rad: [0.0; 3],
        })
        .collect::<Vec<_>>();
    let poses = rows
        .iter()
        .enumerate()
        .map(|(index, row)| pose(row.at, yaw(index as f64)))
        .collect::<Vec<_>>();
    let report = compare(&rows, &poses, 0.0, &config(), CameraAxis::NegY).unwrap();
    for candidate in &report.candidates {
        near(candidate.median_deg, 9.5, 1e-8);
        near(candidate.p95_deg, 18.0, 1e-8);
        near(candidate.camera_median_deg, 0.0, 1e-5);
    }
    let names: Vec<_> = report
        .candidates
        .iter()
        .map(|candidate| candidate.euler.to_string())
        .collect();
    assert!(names.windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn reloaded_nonidentity_rotation_stays_an_exact_match_with_zero_thresholds() {
    let angles_rad = [0.3, 0.7, 1.1];
    let reading: EulerSpec = "Y+yaw,X+pitch,Z+roll".parse().unwrap();
    let original = reading.rotation(angles_rad).unwrap();
    let reloaded = Rotation::from_quaternion(original.quaternion()).unwrap();
    assert_eq!(original.angle_deg(reloaded), 0.0);
    let exact = OrientConfig {
        min_pairs: 1,
        max_dt_s: 0.0,
        max_rate_dps: 0.0,
        max_deg: 0.0,
        margin_deg: 0.0,
        ..OrientConfig::default()
    };
    let report = compare(
        &[BundleOrientation {
            at: BASE,
            angles_rad,
        }],
        &[pose(BASE, original)],
        0.0,
        &exact,
        CameraAxis::default(),
    )
    .unwrap();
    assert_eq!(report.pairs, 1);
    assert!(report.determined, "{:?}", report.failed);
    assert_eq!(report.candidates[0].median_deg, 0.0);
    assert_eq!(report.candidates[0].camera_median_deg, 0.0);
}

#[test]
fn zero_bounds_are_supported_but_invalid_settings_and_overflowing_clocks_are_rejected() {
    let exact = OrientConfig {
        max_dt_s: 0.0,
        max_rate_dps: 0.0,
        max_deg: 0.0,
        margin_deg: 0.0,
        ..config()
    };
    exact.validate().unwrap();
    let row = BundleOrientation {
        at: BASE,
        angles_rad: [0.0; 3],
    };
    let report = compare(
        &[row],
        &[pose(BASE, identity())],
        0.0,
        &exact,
        CameraAxis::default(),
    )
    .unwrap();
    assert_eq!(report.pairs, 1);
    OrientConfig {
        max_rate_dps: 1e200,
        max_deg: 1e200,
        margin_deg: 1e200,
        ..config()
    }
    .validate()
    .unwrap();
    let invalid: [fn(&mut OrientConfig); 10] = [
        |c| c.max_dt_s = -1.0,
        |c| c.max_dt_s = f64::NAN,
        |c| c.step_s = -1.0,
        |c| c.step_s = 1e-9,
        |c| c.max_rate_dps = f64::INFINITY,
        |c| c.min_pairs = 0,
        |c| c.max_deg = -1.0,
        |c| c.max_deg = f64::NAN,
        |c| c.margin_deg = f64::NAN,
        |c| c.margin_deg = -1.0,
    ];
    for change in invalid {
        let mut bad = OrientConfig::default();
        change(&mut bad);
        assert!(bad.validate().is_err(), "{bad:?}");
        assert!(compare(&[], &[], 0.0, &bad, CameraAxis::default()).is_err());
    }
    assert!(compare(&[], &[], f64::NAN, &config(), CameraAxis::default()).is_err());
    let rows = [BundleOrientation {
        at: i64::MAX,
        angles_rad: [0.0; 3],
    }];
    assert!(
        compare(
            &rows,
            &[pose(i64::MAX, identity())],
            1.0,
            &config(),
            CameraAxis::default(),
        )
        .is_err()
    );
}
