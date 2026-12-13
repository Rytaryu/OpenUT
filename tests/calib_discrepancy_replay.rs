//! Exercises the installed replay command, including LT-4 stream extraction.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use openut::calib_attempt::{self, AfterEnd, AfterTrace, AttemptEnd, AttemptEvent, AttemptTrace};
use openut::calib_attempt_report;
use openut::calib_flow::{replay_attempt, replay_attempt_with_motion};
use openut_space::calib::{FigureEightFit, TimedSample, estimate_vr_timing};
use openut_space::{Pose, Quat, Vec3};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "openut-discrepancy-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn write(&self, trace: &AttemptTrace) -> PathBuf {
        calib_attempt::write(&self.0, trace).unwrap();
        std::fs::read_dir(&self.0)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/calib-attempts")
        .join(name)
}

fn cli(path: &Path) -> Vec<u8> {
    let output = Command::new(env!("CARGO_BIN_EXE_openut"))
        .arg("calib-replay")
        .arg(path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn successful_trace() -> AttemptTrace {
    let source = calib_attempt::read(&fixture("2026-12-01-grip-slipped.json")).unwrap();
    let result = replay_attempt(&source, source.config.clone()).unwrap();
    assert_eq!(result.trace.end, AttemptEnd::Completed);
    result.trace
}

fn fit(trace: &AttemptTrace) -> FigureEightFit {
    trace
        .diagnostics
        .as_ref()
        .unwrap()
        .fit
        .as_ref()
        .unwrap()
        .fit
        .unwrap()
}

fn sample(at: Duration, pose: Pose) -> TimedSample {
    TimedSample { at, pose }
}

fn mapped_pose(t: f64) -> Pose {
    let (position, rotation) = if t < 3.0 {
        (Vec3::new(0.4, 1.2, -0.3), Quat::IDENTITY)
    } else if t < 15.0 {
        let t = t - 3.0;
        let angle = 1.1 * (std::f64::consts::PI * t).sin();
        let angle_x = 0.7 * (1.3 * t).sin();
        (
            Vec3::new(0.4, 1.2, -0.3),
            Quat::yaw(angle) * Quat::new((angle_x * 0.5).cos(), (angle_x * 0.5).sin(), 0.0, 0.0),
        )
    } else {
        let t = t - 15.0;
        (
            Vec3::new(0.4 + 0.4 * (std::f64::consts::PI * t).sin(), 1.2, -0.3),
            Quat::IDENTITY,
        )
    };
    Pose { position, rotation }
}

fn controller_pose(t: f64) -> Pose {
    let tracker = mapped_pose(t);
    Pose {
        position: tracker.position + tracker.rotation.rotate(Vec3::new(0.13, 0.0, 0.0)),
        rotation: tracker.rotation,
    }
}

fn inverse_mapped(value: Pose, fit: FigureEightFit) -> Pose {
    let yaw_inverse = Quat::yaw(-fit.calibration.yaw_rad);
    Pose {
        position: fit.axis_map.inverse().apply_position(
            yaw_inverse.rotate(value.position - fit.calibration.translation)
                * (1.0 / fit.calibration.scale),
        ),
        rotation: fit
            .axis_map
            .inverse()
            .apply_rotation(yaw_inverse * value.rotation),
    }
}

fn shifted_at(at: Duration, offset_ms: i32) -> Duration {
    let offset = Duration::from_millis(u64::from(offset_ms.unsigned_abs()));
    if offset_ms >= 0 {
        at - offset
    } else {
        at + offset
    }
}

fn with_after(
    mut trace: AttemptTrace,
    include_steamvr: bool,
    orientation_lag_s: f64,
) -> AttemptTrace {
    let applied = fit(&trace);
    let origin = trace.elapsed + Duration::from_secs(2);
    let mut events = Vec::new();
    // A dense raw stream and the actual 30 Hz SteamVR stream use the same clock.
    for frame in 0..=3750 {
        let t = frame as f64 / 125.0;
        let at = origin + Duration::from_secs_f64(t);
        events.push(AttemptEvent::Tracker {
            device: 0,
            sample: sample(
                shifted_at(at, applied.offset_ms),
                inverse_mapped(mapped_pose(t), applied),
            ),
        });
    }
    for frame in 0..=900 {
        let t = frame as f64 / 30.0;
        let at = origin + Duration::from_secs_f64(t);
        events.push(AttemptEvent::Controller {
            device: 0,
            sample: sample(at, controller_pose(t)),
        });
        if include_steamvr {
            let mut zero = mapped_pose(t);
            zero.rotation = mapped_pose(t - orientation_lag_s).rotation;
            events.push(AttemptEvent::SteamvrTracker {
                device: 0,
                sample: sample(at, zero),
                velocity_mps: Vec3::ZERO,
                angular_velocity_rps: Vec3::ZERO,
            });
            let horizon_s = 0.02;
            let mut predicted = mapped_pose(t + horizon_s);
            predicted.rotation = mapped_pose(t + horizon_s - orientation_lag_s).rotation;
            events.push(AttemptEvent::SteamvrTrackerDisplay {
                device: 0,
                sample: sample(at, predicted),
                horizon_s,
            });
            events.push(AttemptEvent::ControllerDisplay {
                device: 0,
                sample: sample(at, controller_pose(t + horizon_s)),
                horizon_s,
            });
            // Unselected anonymous slots must not enter the diagnostic streams.
            events.push(AttemptEvent::SteamvrTracker {
                device: 1,
                sample: sample(
                    at,
                    Pose {
                        position: Vec3::new(98.7654321, 87.654321, 76.54321),
                        rotation: Quat::IDENTITY,
                    },
                ),
                velocity_mps: Vec3::ZERO,
                angular_velocity_rps: Vec3::ZERO,
            });
        }
    }
    trace.after = Some(AfterTrace {
        tracker: 0,
        controller: 0,
        end: AfterEnd::Elapsed,
        events,
    });
    trace
}

fn field(line: &str, name: &str) -> f64 {
    let words: Vec<_> = line.split_whitespace().collect();
    let index = words.iter().position(|word| *word == name).unwrap();
    words[index + 1]
        .split('（')
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn actual_cli_adds_all_three_forms_and_keeps_vr_position_separate_from_orientation() {
    let scratch = Scratch::new();
    let source = with_after(successful_trace(), true, 0.016);
    let path = scratch.write(&source);
    let original = std::fs::read(&path).unwrap();
    let first = cli(&path);
    let second = cli(&path);
    assert_eq!(first, second);
    assert_eq!(std::fs::read(&path).unwrap(), original);
    let text = String::from_utf8(first).unwrap();
    assert_eq!(text.matches("ずれの切り分け").count(), 1);
    let section = text
        .split_once("ずれの切り分け\n")
        .unwrap()
        .1
        .split("速さの診断")
        .next()
        .unwrap();
    assert_eq!(section.matches("保存された変換").count(), 1);
    assert_eq!(section.matches("再生した変換").count(), 1);
    for form in ["raw", "steamvr_zero", "display"] {
        assert_eq!(
            section
                .matches(&format!("residual_bin {form} speed_m_s "))
                .count(),
            10
        );
        assert_eq!(
            section
                .matches(&format!("residual_bin {form} angular_speed_deg_s "))
                .count(),
            10
        );
    }
    assert!(section.contains("samples 0 median_mm −"));
    assert!(section.contains("slow_angle_bin angle_deg"));
    assert!(section.contains("slow_transform correction_add_to_t_mm"));
    assert!(section.contains("stationary_jitter rms_mm"));
    assert!(section.contains("grip_timing figure_eight"));
    assert!(section.contains("grip_timing after"));
    for form in ["zero", "display"] {
        assert_eq!(
            section
                .lines()
                .filter(|line| line.starts_with(&format!("vr_timing {form} position ")))
                .count(),
            2
        );
        assert_eq!(
            section
                .lines()
                .filter(|line| line.starts_with(&format!("vr_timing {form} orientation ")))
                .count(),
            2
        );
        for line in section
            .lines()
            .filter(|line| line.starts_with(&format!("vr_timing {form} position ")))
        {
            assert!(field(line, "delay_ms").abs() <= 1.0, "{line}");
            assert!(field(line, "se_ms") <= 2.0, "{line}");
        }
        for line in section
            .lines()
            .filter(|line| line.starts_with(&format!("vr_timing {form} orientation ")))
        {
            assert!((field(line, "delay_ms") - 16.0).abs() <= 1.0, "{line}");
            assert!(field(line, "eta") >= 0.25, "{line}");
        }
    }
    assert!(section.contains("prediction_error tracker speed_m_s"));
    assert!(section.contains("prediction_error controller angular_speed_deg_s"));
    assert!(!section.contains("98.7654321"));
    assert!(!section.contains("position x"));
    assert!(!section.contains("translation_m"));
}

#[test]
fn actual_cli_reads_old_after_records_and_explains_the_missing_steamvr_channels() {
    let scratch = Scratch::new();
    let trace = with_after(successful_trace(), false, 0.0);
    let path = scratch.write(&trace);
    let text = String::from_utf8(cli(&path)).unwrap();
    let section = text
        .split_once("ずれの切り分け\n")
        .unwrap()
        .1
        .split("速さの診断")
        .next()
        .unwrap();
    assert_eq!(
        section
            .matches("vr_timing 記録に SteamVR の中の姿勢がない")
            .count(),
        2
    );
    assert_eq!(
        section
            .matches("prediction_error 記録に SteamVR の中の姿勢がない")
            .count(),
        2
    );
    assert!(section.contains("grip_timing after"));
    assert!(section.contains("slow_angle_bin"));
    assert!(section.contains("stationary_jitter"));
    assert!(section.contains("residual_bin raw"));
}

#[test]
fn legacy_fixture_cli_bytes_equal_the_unchanged_pre_lt5_report_pipeline() {
    for name in [
        "2026-12-01-grip-slipped.json",
        "2026-12-01-scale-out-of-range.json",
    ] {
        let path = fixture(name);
        let original = std::fs::read(&path).unwrap();
        let (trace, defaults) = calib_attempt::read_with_refinement_defaults(&path).unwrap();
        assert!(trace.after.is_none());
        let (replayed, motion) = replay_attempt_with_motion(&trace, trace.config.clone()).unwrap();
        let mut expected = Vec::new();
        if defaults {
            expected.extend_from_slice("仕上げの設定が未記録の項目には、記録形式に応じた既定値を使います（コマンドの指定があれば優先）。\n".as_bytes());
        }
        calib_attempt_report::write_report(&mut expected, &replayed).unwrap();
        calib_attempt_report::write_motion_report(&mut expected, motion.as_ref()).unwrap();
        assert_eq!(cli(&path), expected, "{name}");
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }
}

#[test]
fn actual_cli_withholds_all_grip_offsets_when_uniform_rotation_is_unidentifiable() {
    let scratch = Scratch::new();
    let mut trace = successful_trace();
    let applied = fit(&trace);
    let origin = trace.elapsed + Duration::from_secs(2);
    let mut events = Vec::new();
    for frame in 0..=750 {
        let t = frame as f64 / 125.0;
        let at = origin + Duration::from_secs_f64(t);
        let pose = Pose {
            position: Vec3::new(0.4, 1.2, -0.3),
            rotation: Quat::yaw(std::f64::consts::PI * t),
        };
        events.push(AttemptEvent::Tracker {
            device: 0,
            sample: sample(
                shifted_at(at, applied.offset_ms),
                inverse_mapped(pose, applied),
            ),
        });
    }
    for frame in 0..=180 {
        let t = frame as f64 / 30.0;
        let at = origin + Duration::from_secs_f64(t);
        let rotation = Quat::yaw(std::f64::consts::PI * t);
        events.push(AttemptEvent::Controller {
            device: 0,
            sample: sample(
                at,
                Pose {
                    position: Vec3::new(0.4, 1.2, -0.3)
                        + rotation.rotate(Vec3::new(0.13, 0.0, 0.0)),
                    rotation,
                },
            ),
        });
    }
    trace.after = Some(AfterTrace {
        tracker: 0,
        controller: 0,
        end: AfterEnd::Elapsed,
        events,
    });
    let path = scratch.write(&trace);
    let text = String::from_utf8(cli(&path)).unwrap();
    let rows: Vec<_> = text
        .lines()
        .filter(|line| line.starts_with("grip_timing after "))
        .collect();
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(
            row,
            "grip_timing after 決まらない（時刻のずれが握りのずれに吸収される）"
        );
        assert!(!row.contains("delta_"));
        assert!(!row.contains("se_ms"));
    }
}

#[test]
fn actual_cli_requires_zero_prediction_stationary_grip_for_display_position_timing() {
    let scratch = Scratch::new();
    let mut trace = with_after(successful_trace(), true, 0.0);
    let origin = trace.elapsed + Duration::from_secs(2);
    let after = trace.after.as_mut().unwrap();
    // Retain only fast translation samples in the zero stream. The display
    // stream still contains all three seconds of stationary grip evidence.
    after.events.retain(|event| match *event {
        AttemptEvent::SteamvrTracker {
            device: 0, sample, ..
        } => {
            let t = sample.at.saturating_sub(origin).as_secs_f64();
            t > 15.0 && (std::f64::consts::PI * (t - 15.0)).cos().abs() > 0.5
        }
        _ => true,
    });
    let tracker: Vec<_> = after
        .events
        .iter()
        .filter_map(|event| match *event {
            AttemptEvent::SteamvrTrackerDisplay {
                device: 0, sample, ..
            } => Some(sample),
            _ => None,
        })
        .collect();
    let controller: Vec<_> = after
        .events
        .iter()
        .filter_map(|event| match *event {
            AttemptEvent::ControllerDisplay {
                device: 0, sample, ..
            } => Some(sample),
            _ => None,
        })
        .collect();
    let times: Vec<_> = controller.iter().map(|sample| sample.at).collect();
    assert!(
        estimate_vr_timing(&tracker, &controller, &times, None)
            .position
            .estimate
            .is_some()
    );
    let path = scratch.write(&trace);
    let text = String::from_utf8(cli(&path)).unwrap();
    for form in ["zero", "display"] {
        let prefix = format!("vr_timing {form} position ");
        let rows: Vec<_> = text
            .lines()
            .filter(|line| line.starts_with(&prefix))
            .collect();
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert_eq!(row, format!("{prefix}決まらない（静止した見本が足りない）"));
            assert!(!row.contains("delay_ms"));
            assert!(!row.contains("se_ms"));
        }
    }
}

fn unit_scale_trace() -> AttemptTrace {
    let mut source = calib_attempt::read(&fixture("2026-12-01-grip-slipped.json")).unwrap();
    source.config.fit.fix_scale = true;
    let result = replay_attempt(&source, source.config.clone()).unwrap();
    assert_eq!(result.trace.end, AttemptEnd::Completed);
    assert_eq!(fit(&result.trace).calibration.scale, 1.0);
    result.trace
}

fn white_noise_sign(state: &mut u64) -> f64 {
    // Deterministic independent signs keep the synthetic standard deviation at
    // 0.5 mm without requiring another dependency or a platform RNG.
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    if *state & (1_u64 << 63) == 0 {
        -0.0005
    } else {
        0.0005
    }
}

fn stationary_jitter_rows(trace: &AttemptTrace) -> Vec<String> {
    let scratch = Scratch::new();
    let path = scratch.write(trace);
    let text = String::from_utf8(cli(&path)).unwrap();
    let rows: Vec<_> = text
        .lines()
        .filter(|line| line.starts_with("stationary_jitter rms_mm "))
        .map(str::to_owned)
        .collect();
    assert_eq!(rows.len(), 2);
    rows
}

#[test]
fn actual_cli_measures_controller_vector_jitter_independently_of_saved_translation() {
    // AC (5)(a): all post-calibration controller positions receive independent
    // SteamVR-x noise; the raw tracker and the scale-one transform stay exact.
    let mut trace = with_after(unit_scale_trace(), true, 0.0);
    let mut random = 0xb3e1_f7c5_2d49_a681_u64;
    for event in &mut trace.after.as_mut().unwrap().events {
        match event {
            AttemptEvent::Controller { device: 0, sample }
            | AttemptEvent::ControllerDisplay {
                device: 0, sample, ..
            } => {
                sample.pose.position.x += white_noise_sign(&mut random);
            }
            _ => {}
        }
    }
    let original = stationary_jitter_rows(&trace);
    for row in &original {
        let rms_mm = field(row, "rms_mm");
        assert!((0.4..=0.6).contains(&rms_mm), "{row}");
    }

    // AC (5)(b): a constant 20 mm error orthogonal to the noise must cancel in
    // the centred vector moving average, including after the grip is refitted.
    let saved_fit = trace
        .diagnostics
        .as_mut()
        .unwrap()
        .fit
        .as_mut()
        .unwrap()
        .fit
        .as_mut()
        .unwrap();
    saved_fit.calibration.translation.z += 0.02;
    let shifted = stationary_jitter_rows(&trace);
    assert!(
        (field(&shifted[0], "rms_mm") - field(&original[0], "rms_mm")).abs() <= 0.01,
        "saved transform: before={}, after={}",
        original[0],
        shifted[0]
    );
    assert_eq!(
        shifted[1], original[1],
        "the replayed transform is unchanged"
    );
}

#[test]
fn actual_cli_measures_interpolated_raw_tracker_vector_jitter() {
    // AC (5)(c): the same one-axis white noise is interpolated from the dense
    // raw tracker stream onto the controller timestamps, reducing its RMS.
    let mut trace = with_after(unit_scale_trace(), true, 0.0);
    let mut random = 0x6a59_d41b_c3e7_28f1_u64;
    for event in &mut trace.after.as_mut().unwrap().events {
        if let AttemptEvent::Tracker { device: 0, sample } = event {
            sample.pose.position.x += white_noise_sign(&mut random);
        }
    }
    for row in stationary_jitter_rows(&trace) {
        let rms_mm = field(&row, "rms_mm");
        assert!((0.3..=0.5).contains(&rms_mm), "{row}");
    }
}

#[test]
fn actual_cli_omits_jitter_when_every_stationary_run_is_shorter_than_300_ms() {
    // AC (5)(d): alternate a quarter-second hold with a quarter-second wrist
    // rotation. Static observations exist, but no continuous run reaches 0.3 s.
    let scratch = Scratch::new();
    let mut trace = unit_scale_trace();
    let applied = fit(&trace);
    let origin = trace.elapsed + Duration::from_secs(2);
    let pose_at = |t: f64| {
        let phase = t.rem_euclid(1.0);
        let yaw = if phase < 0.25 {
            -0.5
        } else if phase < 0.5 {
            -0.5 + 4.0 * (phase - 0.25)
        } else if phase < 0.75 {
            0.5
        } else {
            0.5 - 4.0 * (phase - 0.75)
        };
        Pose {
            position: Vec3::new(0.4, 1.2, -0.3),
            rotation: Quat::yaw(yaw),
        }
    };
    let mut events = Vec::new();
    for frame in 0..=1500 {
        let t = frame as f64 / 125.0;
        let at = origin + Duration::from_secs_f64(t);
        events.push(AttemptEvent::Tracker {
            device: 0,
            sample: sample(
                shifted_at(at, applied.offset_ms),
                inverse_mapped(pose_at(t), applied),
            ),
        });
    }
    for frame in 0..=360 {
        let t = frame as f64 / 30.0;
        let at = origin + Duration::from_secs_f64(t);
        let tracker = pose_at(t);
        events.push(AttemptEvent::Controller {
            device: 0,
            sample: sample(
                at,
                Pose {
                    position: tracker.position + tracker.rotation.rotate(Vec3::new(0.13, 0.0, 0.0)),
                    rotation: tracker.rotation,
                },
            ),
        });
    }
    trace.after = Some(AfterTrace {
        tracker: 0,
        controller: 0,
        end: AfterEnd::Elapsed,
        events,
    });
    let path = scratch.write(&trace);
    let text = String::from_utf8(cli(&path)).unwrap();
    let stationary_rows: Vec<_> = text
        .lines()
        .filter(|line| line.starts_with("overlap_motion 静止 samples "))
        .collect();
    assert_eq!(stationary_rows.len(), 2);
    for row in stationary_rows {
        assert!(field(row, "samples") >= 5.0, "{row}");
    }
    let jitter_rows: Vec<_> = text
        .lines()
        .filter(|line| line.starts_with("stationary_jitter rms_mm "))
        .collect();
    assert_eq!(jitter_rows.len(), 2);
    for row in jitter_rows {
        assert!(row.starts_with("stationary_jitter rms_mm −"), "{row}");
    }
}
