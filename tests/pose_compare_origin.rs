//! BO-2 acceptance inputs contain only generated poses and numeric device names.
use std::{
    fs,
    io::Cursor,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, UNIX_EPOCH},
};

use openut::pose_compare::{
    self,
    analyze::{OriginFailure, OriginStats},
    csv,
    sample::*,
    summary,
};
use openut_space::{Quat, Vec3};

fn axis(axis: usize, angle: f64) -> Quat {
    let (s, c) = (angle * 0.5).sin_cos();
    match axis {
        0 => Quat::new(c, s, 0.0, 0.0),
        1 => Quat::new(c, 0.0, s, 0.0),
        _ => Quat::new(c, 0.0, 0.0, s),
    }
}

#[derive(Clone, Copy)]
enum Motion {
    MovingCenter,
    FixedCenter,
    SingleAxis,
}

fn capture(motion: Motion, offset: Vec3) -> Capture {
    let mut rows = Vec::new();
    let r = Quat::yaw((-0.9_f64).to_radians());
    let fixed = matches!(motion, Motion::FixedCenter);
    for ms in 0..20_000 {
        // Faster traversal keeps the existing >0.3 m/s pairing and >1 rad/s
        // rotation gates observable; the exact 20 s design input is tested in
        // analyze/origin_tests.rs without changing those legacy gates.
        let t = ms as f64 / 500.0;
        let q = if matches!(motion, Motion::SingleAxis) {
            axis(1, 0.7 * (1.3 * t).sin())
        } else {
            axis(2, 0.2 * (0.91 * t).cos())
                * axis(1, 0.7 * (0.73 * t + 0.4).sin())
                * axis(0, 0.7 * (1.3 * t).sin())
        };
        let center = if fixed {
            Vec3::ZERO
        } else {
            Vec3::new(
                0.3 * (0.37 * t).sin(),
                0.15 * (0.53 * t + 1.0).sin(),
                0.3 * (0.29 * t).cos(),
            )
        };
        let x = center + q.rotate(Vec3::new(0.30, 0.12, -0.08));
        let qh = if fixed {
            q
        } else {
            r * q * axis(0, std::f64::consts::PI)
        };
        let y = if fixed { x } else { r.rotate(x) * 1.004 }
            + Vec3::new(0.3, 0.0, -0.2)
            + qh.rotate(offset);
        for (index, driver, position, rotation) in
            [(1, Driver::OpenUt, x, q), (2, Driver::Other, y, qh)]
        {
            let now = DevicePose {
                device: index,
                connected: true,
                valid: true,
                result: 200,
                position,
                rotation,
                velocity: Vec3::ZERO,
                angular_velocity: Vec3::ZERO,
            };
            rows.push(Row {
                t_us: ms * 1_000,
                frame: Some(ms),
                h_s: Some(0.025),
                device: Device {
                    index,
                    driver,
                    name_number: (driver == Driver::OpenUt).then_some(7),
                },
                now,
                predicted: Some(now),
            });
        }
    }
    Capture {
        seconds: 20,
        reads: 20_000,
        long_gaps: 0,
        display: Some(DisplayTiming {
            frequency_hz: 100.0,
            seconds_to_photons: 0.02,
        }),
        horizons_s: vec![0.025; 20_000],
        rows,
    }
}

struct SavedRun(PathBuf);

impl Drop for SavedRun {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn check_saved_text_and_console(capture: &Capture, text: &str) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let saved = SavedRun(std::env::temp_dir().join(format!(
        "openut-origin-SYNTHETIC-SERIAL-private-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed),
    )));
    pose_compare::save(capture, text, &saved.0, UNIX_EPOCH + Duration::from_secs(1)).unwrap();
    let files: Vec<_> = fs::read_dir(&saved.0)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    let txt = files
        .iter()
        .find(|path| path.extension().is_some_and(|extension| extension == "txt"))
        .unwrap();
    let csv = files
        .iter()
        .find(|path| path.extension().is_some_and(|extension| extension == "csv"))
        .unwrap();
    assert_eq!(fs::read(txt).unwrap(), text.as_bytes());
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_openut"))
            .args(["pose-compare", "--from"])
            .arg(csv)
            .output()
            .unwrap()
    };
    let first = run();
    let second = run();
    assert!(first.status.success() && second.status.success());
    assert!(first.stderr.is_empty() && second.stderr.is_empty());
    assert_eq!(first.stdout, second.stdout);
    let console = String::from_utf8(first.stdout).unwrap();
    assert_eq!(
        console[console.find("デバイス　").unwrap()..],
        text[text.find("デバイス　").unwrap()..]
    );
    for marker in ["SYNTHETIC-SERIAL", "private", saved.0.to_str().unwrap()] {
        assert!(!console.contains(marker) && !text.contains(marker));
    }
}

#[test]
fn identified_origin_and_model_angle_survive_csv_and_format_byte_identically() {
    let d = Vec3::new(-0.017, -0.010, -0.0155);
    let capture = capture(Motion::MovingCenter, d);
    let live = pose_compare::analyze_capture(&capture);
    assert_eq!(live.pairs.len(), 1);
    let pair = &live.pairs[0];
    let spatial = pair.spatial.unwrap_or_else(|| panic!("{pair:?}"));
    let OriginStats::Identified { offset_m, error_m } = spatial.origin else {
        panic!("{pair:?}")
    };
    assert!((offset_m - d).norm() < 0.001, "{pair:?}");
    assert!((spatial.rotation_deg.unwrap() - 0.9).abs() < 0.1);
    assert!((spatial.scale - 1.004).abs() < 0.001);
    assert!(error_m.is_finite());
    assert!(spatial.residual_rms_m < 0.0015);
    assert!(pair.separation.unwrap().rms_m < 0.0015, "{pair:?}");
    assert!((pair.rotation.separation.unwrap().model_rotation_deg - 180.0).abs() < 1.0);
    let text = summary::format_summary(&capture, &live);
    assert!(text.contains("原点のずれ ") && text.contains("誤りの目安 "));
    assert!(text.contains("空間と原点の違いを除く"));
    assert!(text.contains("模型の違い 180.0°"));
    assert!(!text.contains("原点のずれ 決まらない"));
    let mut bytes = Vec::new();
    csv::write_csv(&capture.rows, &mut bytes).unwrap();
    assert_eq!(
        std::str::from_utf8(&bytes).unwrap().lines().next(),
        Some(csv::HEADER)
    );
    let restored = csv::capture_from_rows(csv::read_csv(Cursor::new(bytes)).unwrap()).unwrap();
    let replay = pose_compare::analyze_capture(&restored);
    assert_eq!(live, replay);
    let replay_text = summary::format_replay_summary(&restored, &replay);
    assert_eq!(
        text[text.find("デバイス　").unwrap()..],
        replay_text[replay_text.find("デバイス　").unwrap()..]
    );
    assert_eq!(
        text.as_bytes(),
        summary::format_summary(&capture, &pose_compare::analyze_capture(&capture)).as_bytes()
    );
    // Capture source positions are deliberately not part of the diagnostics.
    for row in capture.rows.iter().take(6) {
        for component in [row.now.position.x, row.now.position.y, row.now.position.z] {
            assert!(!text.contains(&format!("{component:.12}")));
        }
    }
    assert!(!text.contains(".csv") && !text.contains(".txt"));
    check_saved_text_and_console(&capture, &text);
}

#[test]
fn scale_origin_ambiguity_reports_its_reason_without_any_offset_numbers() {
    let capture = capture(Motion::FixedCenter, Vec3::new(0.30, 0.12, -0.08) * 0.075);
    let result = pose_compare::analyze_capture(&capture);
    let pair = &result.pairs[0];
    let spatial = pair.spatial.unwrap_or_else(|| panic!("{pair:?}"));
    assert_eq!(
        spatial.origin,
        OriginStats::Unavailable(OriginFailure::CoupledMotion)
    );
    assert!((spatial.scale - 1.075).abs() < 1e-6);
    let text = summary::format_summary(&capture, &result);
    assert!(text.contains("原点のずれ 決まらない（位置の変化を向きの変化と見分けられない）"));
    assert!(text.contains("倍率 1.0750（どちらも原点のずれを 0 とした値）"));
    assert!(text.contains("表示の時刻。空間の違いを除く"));
    assert!(!text.contains("誤りの目安") && !text.contains(" mm"));
    check_saved_text_and_console(&capture, &text);
}

#[test]
fn one_rotation_axis_uses_legacy_space_values_and_qualifies_them() {
    let capture = capture(Motion::SingleAxis, Vec3::new(-0.017, -0.010, -0.0155));
    let result = pose_compare::analyze_capture(&capture);
    assert_eq!(
        result.pairs[0].spatial.unwrap().origin,
        OriginStats::Unavailable(OriginFailure::InsufficientOrientation)
    );
    let text = summary::format_summary(&capture, &result);
    assert!(text.contains("原点のずれ 決まらない（向きの変化が足りない）"));
    assert!(text.contains("どちらも原点のずれを 0 とした値"));
    assert!(!text.contains("誤りの目安"));
    for (reason, message) in [
        (OriginFailure::Nonconvergent, "解が収束しない"),
        (OriginFailure::OneDirection, "動きが 1 方向だけ"),
    ] {
        let mut unavailable = result.clone();
        unavailable.pairs[0].spatial.as_mut().unwrap().origin = OriginStats::Unavailable(reason);
        let text = summary::format_summary(&capture, &unavailable);
        assert!(text.contains(&format!("原点のずれ 決まらない（{message}）")));
        assert!(!text.contains("誤りの目安") && !text.contains(" mm"));
    }
}
