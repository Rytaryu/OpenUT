use super::*;
mod arguments;
mod host_change;
mod learning_guard;
mod learning_rules;
mod more;
mod pipeline;
mod prior;
mod swaps;
mod variants;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::motion_record::{self as mr, Row};
use openut_space::{Quat, Vec3};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new(rows: &[Row]) -> Self {
        let path = std::env::temp_dir().join(format!(
            "openut-eval-test-{}-{}.jsonl",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut bytes = Vec::new();
        for row in rows {
            serde_json::to_writer(&mut bytes, row).unwrap();
            bytes.push(b'\n');
        }
        fs::write(&path, bytes).unwrap();
        Self(path)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
fn options(path: &Path) -> Options {
    parse_args([path.as_os_str().to_owned()].into_iter())
        .unwrap()
        .unwrap()
}

const LEGACY_LEARNING_RULE_SETTINGS: [&str; 6] = [
    "outlier_keep=0",
    "loss_solve=0",
    "prior_early=0",
    "torso_far=0",
    "floor_self=0",
    "resume_guard=0",
];

fn legacy_learning_args() -> impl Iterator<Item = &'static str> {
    LEGACY_LEARNING_RULE_SETTINGS
        .into_iter()
        .flat_map(|setting| ["--set", setting])
}

pub(super) fn legacy_options(args: impl Iterator<Item = OsString>) -> Options {
    let mut options = parse_args(args.chain(legacy_learning_args().map(OsString::from)))
        .unwrap()
        .unwrap();
    // These switches were implicit in the old captures. Keep the original
    // report settings so their expected bytes still describe the same run.
    for setting in LEGACY_LEARNING_RULE_SETTINGS {
        let (name, _) = setting.split_once('=').unwrap();
        options.overrides.remove(name);
        for variant in &mut options.variants {
            variant.overrides.remove(name);
        }
    }
    options
}

pub(super) fn run_legacy(
    args: impl Iterator<Item = OsString>,
    out: &mut impl Write,
    diagnostics: &mut impl Write,
) -> Result<(), String> {
    let mut options = legacy_options(args);
    refit::prepare(&mut options)?;
    run_options(&options, out, diagnostics)
}

fn header() -> Row {
    Row::Header(mr::Header::new(
        "test",
        "synthetic".to_owned(),
        0,
        None,
        // Exercise the original recorded header while allowing later optional
        // settings to acquire their production deserialization defaults.
        serde_json::from_value(serde_json::json!({
            "send_velocity": false,
            "angular_velocity": "off",
            "extra_prediction_ms": 0,
            "stop_horizon_ms": 0,
        }))
        .unwrap(),
    ))
}
fn space(t: u64) -> Row {
    Row::Space(mr::Space {
        t,
        cause: mr::SpaceCause::Start,
        axis_map: "+x+y+z".to_owned(),
        calibration: Some(mr::Calibration {
            yaw_rad: 0.0,
            translation: [0.0; 3],
            scale: 1.0,
        }),
        body_rotation: "+x+y+z".to_owned(),
        body_origin: mr::BodyOrigin::Dongle,
        origin_offset: [0.0; 3],
    })
}
fn pose(t: u64, slot: char, dev: u8, p: [f32; 3], q: [f32; 4], st: i8) -> Row {
    Row::Pose(mr::Pose {
        t,
        slot,
        dev: Some(dev),
        seq: (t / 100_000) as u8,
        st,
        fl: 0,
        p: Some(p),
        q: Some(q),
        v: Some([0.0; 3]),
        w: Some([0.0; 3]),
        tt: 0,
        out: None,
    })
}
fn vr(t: u64, p: [f32; 3], q: [f32; 4]) -> Row {
    Row::Vr(mr::Vr {
        t,
        dev: vec![
            mr::VrDevice::new(0, mr::DeviceClass::Hmd, None, true, true, 200).with_pose(p, q),
            mr::VrDevice::new(
                1,
                mr::DeviceClass::Controller,
                Some(mr::Hand::Left),
                true,
                true,
                200,
            )
            .with_pose([0.0; 3], [1.0, 0.0, 0.0, 0.0]),
        ],
    })
}
fn flat(seconds: u64) -> Vec<Row> {
    let mut rows = vec![header(), space(0)];
    for i in 0..=seconds * 10 {
        let t = i * 100_000;
        rows.push(vr(t, [0.0; 3], [1.0, 0.0, 0.0, 0.0]));
        rows.push(pose(t, 'A', 1, [0.0; 3], [1.0, 0.0, 0.0, 0.0], 2));
    }
    rows
}
fn first_window(rows: &[Row]) -> Vec<GridWindow> {
    select_windows(&Fixture::new(rows).0, 10_000_000).unwrap()
}

#[test]
fn parameters_are_validated_without_echoing_operands() {
    let args = [
        "input.jsonl",
        "--set",
        "ridge=0.003",
        "--set",
        "runaway=true",
        "--json",
    ]
    .map(OsString::from);
    let options = parse_args(args.into_iter()).unwrap().unwrap();
    assert_eq!(options.params.ridge, 0.003);
    assert!(options.runaway);
    assert!(options.json);
    for setting in ["secret_name=1", "ridge=invalid-private-value", "runaway=no"] {
        let error = parse_args(
            ["private-path", "--set", setting]
                .map(OsString::from)
                .into_iter(),
        )
        .unwrap_err();
        assert!(!error.contains("private"));
        assert!(!error.contains(setting));
    }
}

#[test]
fn turn_experiment_parameters_validate_binary_flags_and_ternary_ood() {
    for flags in 0..8 {
        let settings = [
            format!("turn_select={}", flags & 1),
            format!("turn_ood={}", (flags >> 1) & 1),
            format!("resume_fix={}", (flags >> 2) & 1),
        ];
        let mut args = vec![OsString::from("input.jsonl")];
        for setting in &settings {
            args.extend([OsString::from("--set"), OsString::from(setting)]);
        }
        let options = parse_args(args.into_iter()).unwrap().unwrap();
        assert_eq!(options.params.turn_select, f64::from(flags & 1));
        assert_eq!(options.params.turn_ood, f64::from((flags >> 1) & 1));
        assert_eq!(options.params.resume_fix, f64::from((flags >> 2) & 1));
    }
    for value in 0..=2 {
        let setting = format!("turn_ood={value}");
        let options = parse_args(
            ["input.jsonl", "--set", &setting]
                .map(OsString::from)
                .into_iter(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(options.params.turn_ood, f64::from(value));
    }
    for name in ["turn_select", "turn_ood", "resume_fix"] {
        let invalid_integer = if name == "turn_ood" { "3" } else { "2" };
        for value in [invalid_integer, "0.5", "-1", "NaN", "inf", "-inf"] {
            let setting = format!("{name}={value}");
            let error = parse_args(
                ["private-path", "--set", &setting]
                    .map(OsString::from)
                    .into_iter(),
            )
            .unwrap_err();
            assert!(!error.contains("private-path"));
            assert!(!error.contains(&setting));
        }
    }
}

#[test]
fn grouping_boundaries_use_the_longer_and_faster_bucket() {
    assert_eq!(replay::duration_group(999_999), "<1s");
    assert_eq!(replay::duration_group(1_000_000), "1-5s");
    assert_eq!(replay::duration_group(5_000_000), "5-20s");
    assert_eq!(replay::duration_group(20_000_000), "20-60s");
    assert_eq!(replay::duration_group(60_000_000), ">=60s");
    assert_eq!(replay::speed_group(0.299999), "<0.3m/s");
    assert_eq!(replay::speed_group(0.3), "0.3-1m/s");
    assert_eq!(replay::speed_group(1.0), ">=1m/s");
}

#[test]
fn summaries_use_deterministic_quantiles() {
    let d = report::Distribution::from_values([0.4, 0.1, 0.3, 0.2]);
    assert_eq!(d.median, Some(0.25));
    assert_eq!(d.p95, Some(0.4));
    assert_eq!(d.min, Some(0.1));
    assert_eq!(d.max, Some(0.4));
}

#[test]
fn grid_boundaries_and_each_rejection_reason_are_independent() {
    let rows = flat(45);
    let selected = first_window(&rows);
    assert_eq!(
        selected.iter().map(|w| w.start_us).collect::<Vec<_>>(),
        vec![30_000_000]
    );
    for (position, velocity, accepted) in [
        (0.2, 4.0, true),
        (0.2001, 4.0, false),
        (0.0, 4.0001, false),
        (2.5, 0.0, true),
        (2.5001, 0.0, false),
    ] {
        let mut modified = rows.clone();
        for row in &mut modified {
            if let Row::Pose(p) = row {
                if position >= 2.0 {
                    p.p = Some([position, 0.0, 0.0]);
                }
                if p.t == 30_000_000 {
                    p.p = Some([position, 0.0, 0.0]);
                    p.v = Some([velocity, 0.0, 0.0]);
                }
            }
        }
        assert_eq!(
            !first_window(&modified).is_empty(),
            accepted,
            "position={position} velocity={velocity}"
        );
    }
    let mut bad_state = rows.clone();
    for row in &mut bad_state {
        if let Row::Pose(p) = row
            && p.t == 30_000_000
        {
            p.st = 4;
        }
    }
    assert!(first_window(&bad_state).is_empty());
    let mut gap = rows.clone();
    gap.push(Row::Gap(mr::Gap::client_queue(30_000_000, 1)));
    // Reader intentionally rejects a row arriving more than ten seconds late.
    gap.sort_by_key(|row| row.t().unwrap_or(0));
    assert!(first_window(&gap).is_empty());
    let mut unknown = rows;
    unknown.retain(|row| !matches!(row, Row::Space(_)));
    assert!(first_window(&unknown).is_empty());
}

#[test]
fn missing_grid_cells_are_counted_without_iterating_timestamp_span() {
    let rows = vec![
        header(),
        space(0),
        pose(0, 'A', 1, [0.0; 3], [1.0, 0.0, 0.0, 0.0], 2),
        pose(u64::MAX, 'A', 1, [0.0; 3], [1.0, 0.0, 0.0, 0.0], 2),
    ];
    let f = Fixture::new(&rows);
    let selected = select::select(&f.0, 10_000_000).unwrap();
    assert!(selected.windows.values().all(Vec::is_empty));
    assert!(selected.rejected.values().any(|r| r.coverage > 1_000_000));
}

#[test]
fn masking_preserves_orientation_and_freezes_fitted_coefficients() {
    let Row::Space(space) = space(0) else {
        unreachable!()
    };
    let mut context = replay::Context::default();
    let mut estimator = openut_space::estimate::Estimator::default();
    estimator.set_calibrated(true, 0);
    for i in 0..1000 {
        let t = i * 100_000;
        context.observe_row(&vr(t, [0.0, 1.7, 0.0], [1.0, 0.0, 0.0, 0.0]));
        let Row::Pose(p) = pose(t, 'A', 1, [0.0, 1.0, 0.0], [1.0, 0.0, 0.0, 0.0], 2) else {
            unreachable!()
        };
        let value = context.convert(&p, Some(&space), false).unwrap();
        let refs = [openut_space::estimate::Reference {
            id: openut_space::estimate::ReferenceId::Hmd,
            at_us: t,
            position: Vec3::new(0.0, 1.7, 0.0),
            rotation: Quat::IDENTITY,
            valid: true,
            worn: None,
        }];
        estimator.step(value.sample, &refs);
    }
    let before = estimator
        .pair_status(1, openut_space::estimate::ReferenceId::Hmd)
        .unwrap()
        .theta;
    for i in 1000..1100 {
        let t = i * 100_000;
        let q = Quat::yaw(i as f64 * 0.01);
        let Row::Pose(mut p) = pose(
            t,
            'A',
            1,
            [0.5, 1.2, 0.1],
            [q.w as f32, q.x as f32, q.y as f32, q.z as f32],
            2,
        ) else {
            unreachable!()
        };
        p.v = Some([1.0, 2.0, 3.0]);
        p.w = Some([0.1, 0.2, 0.3]);
        let value = context.convert(&p, Some(&space), true).unwrap();
        assert_eq!(value.sample.status, 4);
        assert_eq!(value.sample.position, Vec3::new(0.0, 1.0, 0.0));
        assert_eq!(value.sample.velocity, Vec3::ZERO);
        assert!((value.sample.rotation.w - q.w).abs() < 1e-6);
        assert_eq!(p.w, Some([0.1, 0.2, 0.3]));
        let refs = [openut_space::estimate::Reference {
            id: openut_space::estimate::ReferenceId::Hmd,
            at_us: t,
            position: Vec3::new(0.0, 1.7, 0.0),
            rotation: Quat::IDENTITY,
            valid: true,
            worn: None,
        }];
        estimator.step(value.sample, &refs);
        assert_eq!(
            estimator
                .pair_status(1, openut_space::estimate::ReferenceId::Hmd)
                .unwrap()
                .theta,
            before
        );
    }
}

#[test]
fn real_loss_boundaries_include_reports_without_usable_quaternions() {
    let mut rows = vec![
        header(),
        space(0),
        pose(0, 'A', 1, [0.0; 3], [1.0, 0.0, 0.0, 0.0], 2),
    ];
    for t in [500_000, 1_000_000, 1_500_000] {
        let Row::Pose(mut p) = pose(t, 'A', 1, [0.0; 3], [1.0, 0.0, 0.0, 0.0], -1) else {
            unreachable!()
        };
        p.q = None;
        p.p = None;
        rows.push(Row::Pose(p));
    }
    rows.push(pose(2_000_000, 'A', 1, [0.0; 3], [1.0, 0.0, 0.0, 0.0], 4));
    rows.push(pose(
        2_500_000,
        'A',
        1,
        [0.25, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        2,
    ));
    let fixture = Fixture::new(&rows);
    let result = evaluate(&options(&fixture.0)).unwrap();
    let loss = &result.trackers["A / 1"].real_losses["<0.3m/s/1-5s"];
    assert_eq!(loss.count, 1);
    assert_eq!(loss.duration_s.median, Some(2.0));
    assert_eq!(loss.recovery_hold_m.median, Some(0.25));
}

#[test]
fn output_is_deterministic_coordinate_free_and_ignores_recorded_estimates() {
    let mut rows = flat(45);
    for row in &mut rows {
        if let Row::Pose(p) = row {
            p.p = Some([1.234567, 0.0, -7.654321]);
        }
    }
    let one = Fixture::new(&rows);
    let mut baseline = Vec::new();
    run(
        [one.0.as_os_str().to_owned(), OsString::from("--json")].into_iter(),
        &mut baseline,
    )
    .unwrap();
    let mut again = Vec::new();
    run(
        [one.0.as_os_str().to_owned(), OsString::from("--json")].into_iter(),
        &mut again,
    )
    .unwrap();
    assert_eq!(baseline, again);
    for row in &mut rows {
        if let Row::Pose(p) = row {
            p.out = Some(mr::OutputPose {
                s: 1,
                p: Some([9.876543, 2.345678, 7.891234]),
                q: Some([1.0, 0.0, 0.0, 0.0]),
            });
        }
    }
    let two = Fixture::new(&rows);
    let mut recorded_estimates = Vec::new();
    run(
        [two.0.as_os_str().to_owned(), OsString::from("--json")].into_iter(),
        &mut recorded_estimates,
    )
    .unwrap();
    assert_eq!(baseline, recorded_estimates);
    let mut text = Vec::new();
    run([two.0.as_os_str().to_owned()].into_iter(), &mut text).unwrap();
    for output in [&baseline, &text] {
        let output = std::str::from_utf8(output).unwrap();
        for coordinate in ["1.234567", "7.654321", "9.876543", "2.345678", "7.891234"] {
            assert!(!output.contains(coordinate));
        }
        assert!(!output.contains(one.0.to_str().unwrap()));
    }
}

fn rx(angle: f64) -> Quat {
    let (s, c) = (angle * 0.5).sin_cos();
    Quat::new(c, s, 0.0, 0.0)
}
fn body(t: f64) -> (Vec3, Quat, Vec3, Quat) {
    let loss = t >= 300.0;
    let initial = std::f64::consts::PI / 12.0 * (1.0 + (300.0f64 * 0.23).sin());
    let lean = if loss {
        let u = t - 300.0;
        if u < 15.0 {
            initial + (0.5 - initial) * u / 15.0
        } else if u < 35.0 {
            0.5 + (std::f64::consts::FRAC_PI_2 - 0.5) * (u - 15.0) / 20.0
        } else {
            std::f64::consts::FRAC_PI_2 * (1.0 - (u - 35.0) / 25.0)
        }
    } else {
        std::f64::consts::PI / 12.0 * (1.0 + (t * 0.23).sin())
    };
    let torso = Quat::yaw(0.8 * (t * 0.12).sin()) * rx(lean);
    let head = torso * Quat::yaw(0.9 * (t * 0.31).sin()) * rx(0.65 * (t * 0.19).sin());
    let hmd = Vec3::new(
        0.4 * (t * 0.18).sin(),
        if loss {
            1.65 + 0.2 * (300.0f64 * 0.11).sin() - 0.95 * (lean.sin() - initial.sin())
        } else {
            1.65 + 0.2 * (t * 0.11).sin()
        },
        0.3 * (t * 0.15).sin(),
    );
    let tracker =
        hmd + head.rotate(Vec3::new(0.0, -0.10, 0.08)) + torso.rotate(Vec3::new(0.0, -0.25, 0.10));
    (tracker, torso, hmd, head)
}
fn p32(p: Vec3) -> [f32; 3] {
    [p.x as f32, p.y as f32, p.z as f32]
}
fn q32(q: Quat) -> [f32; 4] {
    [q.w as f32, q.x as f32, q.y as f32, q.z as f32]
}

#[test]
fn recorded_synthetic_body_and_desk_meet_default_acceptance_and_drift_is_present() {
    let mut rows = vec![header(), space(0)];
    for i in 0..=3600 {
        let t = i as f64 * 0.1;
        let (tracker, torso, hmd, head) = body(t);
        let at = i * 100_000;
        rows.push(vr(at, p32(hmd), q32(head)));
        rows.push(pose(at, 'A', 1, p32(tracker), q32(torso), 2));
        rows.push(pose(
            at,
            'B',
            2,
            [0.1234567, 0.8, -0.2345678],
            q32(Quat::yaw(t * 0.1)),
            2,
        ));
    }
    let fixture = Fixture::new(&rows);
    let opts = options(&fixture.0);
    assert_eq!(opts.params, Params::tracking_defaults());
    let result = evaluate(&opts).unwrap();
    let chest = &result.trackers["A / 1"].artificial["10.0"];
    assert!(chest.estimate.end_m.median.unwrap() <= 0.02, "{chest:?}");
    assert!(chest.hold.end_m.median > chest.estimate.end_m.median);
    println!(
        "default synthetic 10s chest E_end median_m={:.12} hold_m={:.12}",
        chest.estimate.end_m.median.unwrap(),
        chest.hold.end_m.median.unwrap()
    );
    let desk = &result.trackers["B / 2"].artificial["10.0"];
    assert_eq!(desk.estimate.end_m, desk.hold.end_m);
    assert_eq!(desk.estimate.mean_m, desk.hold.mean_m);
    let long = &result.trackers["A / 1"].artificial["90.0"];
    for at in ["10", "30", "60", "90"] {
        assert!(long.estimate.drift_m[at].count > 0);
    }
    for tracker in result.trackers.values() {
        assert_eq!(tracker.tracking.differences_other, 0);
    }
}
