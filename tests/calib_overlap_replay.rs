use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use openut::calib_attempt::{self, AfterEnd, AfterTrace, AttemptEnd, AttemptEvent, AttemptTrace};
use openut::calib_attempt_report;
use openut::calib_flow::{CalibrationAttempt, replay_attempt};
use openut_space::calib::{FigureEightFit, TimedSample};
use openut_space::{Pose, Quat, Vec3};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "openut-overlap-replay-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, trace: &AttemptTrace) -> PathBuf {
        let before: Vec<_> = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        calib_attempt::write(&self.0, trace).unwrap();
        std::fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| !before.contains(path))
            .unwrap()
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

fn successful_trace() -> CalibrationAttempt {
    let trace = calib_attempt::read(&fixture("2026-12-01-grip-slipped.json")).unwrap();
    let attempt = replay_attempt(&trace, trace.config.clone()).unwrap();
    assert_eq!(attempt.trace.end, AttemptEnd::Completed);
    attempt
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

fn cli(path: &Path, args: &[&str]) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_openut"))
        .arg("calib-replay")
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}

fn pair_samples(at: Duration, mapped: Pose, fit: FigureEightFit, grip: Vec3) -> [AttemptEvent; 2] {
    let raw = Pose {
        position: fit.axis_map.inverse().apply_position(mapped.position),
        rotation: fit.axis_map.inverse().apply_rotation(mapped.rotation),
    };
    let aligned = fit.calibration.apply(mapped);
    let controller = Pose {
        position: aligned.position + aligned.rotation.rotate(grip),
        rotation: aligned.rotation,
    };
    let shift = Duration::from_millis(u64::from(fit.offset_ms.unsigned_abs()));
    let tracker_at = if fit.offset_ms >= 0 {
        at - shift
    } else {
        at + shift
    };
    [
        AttemptEvent::Tracker {
            device: 0,
            sample: TimedSample {
                at: tracker_at,
                pose: raw,
            },
        },
        AttemptEvent::Controller {
            device: 0,
            sample: TimedSample {
                at,
                pose: controller,
            },
        },
    ]
}

#[test]
fn actual_cli_reports_both_transforms_and_preserves_live_summary_and_legacy_fixtures() {
    for name in [
        "2026-12-01-grip-slipped.json",
        "2026-12-01-scale-out-of-range.json",
    ] {
        let path = fixture(name);
        let original = std::fs::read(&path).unwrap();
        let source = calib_attempt::read(&path).unwrap();
        let replayed = replay_attempt(&source, source.config.clone()).unwrap();
        let mut live = Vec::new();
        calib_attempt_report::write_summary(&mut live, &replayed).unwrap();
        let live = String::from_utf8(live).unwrap();
        assert!(!live.contains("t_m"));
        assert!(!live.contains("完了後"));
        let output = cli(&path, &[]);
        assert!(output.contains("　t_m x "));
        assert_eq!(output.matches("完了後の記録がありません。").count(), 1);
        let restored: String = output
            .lines()
            .map(|line| line.split("　t_m x ").next().unwrap())
            .filter(|line| *line != "完了後の記録がありません。")
            // CA-9 adds the replay-only method line; the live log stays unchanged.
            .filter(|line| !line.starts_with("scale_method "))
            .map(|line| format!("{line}\n"))
            .collect();
        assert!(restored.contains(&live));
        assert_eq!(std::fs::read(path).unwrap(), original);
    }

    let scratch = Scratch::new();
    let mut trace = successful_trace().trace;
    let fit = fit(&trace);
    let mut events = Vec::new();
    for frame in 0..=150 {
        let t = frame as f64 / 30.0;
        let at = trace.elapsed + Duration::from_secs_f64(1.0 + t);
        let rotation =
            Quat::yaw(0.9 * t.sin()) * Quat::new((0.3 * t).cos(), (0.3 * t).sin(), 0.0, 0.0);
        events.extend(pair_samples(
            at,
            Pose {
                position: Vec3::new(0.0, 1.0, -0.5),
                rotation,
            },
            fit,
            Vec3::new(0.13, 0.0, 0.0),
        ));
    }
    trace.after = Some(AfterTrace {
        tracker: 0,
        controller: 0,
        end: AfterEnd::Elapsed,
        events,
    });
    let path = scratch.write(&trace);
    let output = cli(&path, &[]);
    assert!(output.contains("保存された変換\n"));
    assert!(output.contains("再生した変換\n"));
    assert_eq!(output.matches("overlap duration_s ").count(), 2);
    assert!(output.contains("translation_correction_add_to_t_steamvr_mm x "));
    assert!(output.contains("静止点の倍率を算出できません：静止区間が4つ未満です。"));
    for field in ["静止", "回転", "移動", "止める", "その他"] {
        assert!(output.contains(&format!("overlap_motion {field} samples ")));
    }
    assert!(!output.contains(&scratch.0.to_string_lossy().to_string()));
}

#[test]
fn another_record_can_evaluate_an_incomplete_straight_attempt_and_compare_with_identical_overrides()
{
    let scratch = Scratch::new();
    let reference = successful_trace().trace;
    let reference_path = scratch.write(&reference);
    let fit = fit(&reference);
    let mut incomplete = reference.clone();
    incomplete.started_at_unix_ms += 1;
    incomplete.diagnostics = None;
    incomplete.end = AttemptEnd::Incomplete;
    incomplete.after = None;
    incomplete.elapsed = Duration::from_secs(20);
    incomplete.events.clear();
    for frame in 0..=600 {
        let t = frame as f64 / 30.0;
        // A flat trajectory has correlated translation but no figure eight.
        let position = Vec3::new(0.3 * (2.0 * t).sin(), 1.0, -0.5);
        let at = Duration::from_secs_f64(1.0 + t);
        incomplete.events.extend(pair_samples(
            at,
            Pose {
                position,
                rotation: Quat::IDENTITY,
            },
            fit,
            fit.lever_arm_m,
        ));
        incomplete.events.push(AttemptEvent::Tick { at });
    }
    let source_path = scratch.write(&incomplete);
    let output = cli(
        &source_path,
        &["--transform-from", reference_path.to_str().unwrap()],
    );
    assert!(output.contains("再生した変換\n"));
    assert!(output.contains("overlap duration_s "), "{output}");
    assert!(output.contains("静止点の倍率を算出できません：静止区間が4つ未満です。"));

    let comparison = cli(
        &reference_path,
        &[
            "--compare-with",
            reference_path.to_str().unwrap(),
            "--fix-scale",
            "true",
        ],
    );
    let line = comparison
        .lines()
        .find(|line| line.starts_with("transform_difference "))
        .unwrap();
    for value in line
        .split_whitespace()
        .filter_map(|word| word.parse::<f64>().ok())
    {
        assert!(value.abs() < 1e-9, "{line}");
    }
    assert!(!comparison.contains(reference_path.to_str().unwrap()));
}

#[test]
fn empty_missing_pair_and_failed_replay_have_explicit_reasons_without_panicking() {
    let reference = successful_trace();
    let mut source = reference.clone();
    source.trace.after = Some(AfterTrace {
        tracker: 0,
        controller: 0,
        end: AfterEnd::Elapsed,
        events: Vec::new(),
    });
    let mut output = Vec::new();
    calib_attempt_report::write_overlap_report(
        &mut output,
        &source.trace,
        &source,
        &reference.trace,
        &reference,
    )
    .unwrap();
    let output = String::from_utf8(output).unwrap();
    assert_eq!(
        output
            .matches("評価できません：対応する見本がありません。")
            .count(),
        2
    );

    source.trace.after = None;
    source.trace.diagnostics = None;
    let mut output = Vec::new();
    calib_attempt_report::write_overlap_report(
        &mut output,
        &source.trace,
        &source,
        &reference.trace,
        &reference,
    )
    .unwrap();
    assert!(
        String::from_utf8(output)
            .unwrap()
            .contains("使用する組がありません")
    );

    source.trace.after = Some(AfterTrace {
        tracker: 0,
        controller: 0,
        end: AfterEnd::Elapsed,
        events: Vec::new(),
    });
    source.trace.end = AttemptEnd::Incomplete;
    let mut output = Vec::new();
    calib_attempt_report::write_overlap_report(
        &mut output,
        &source.trace,
        &source,
        &source.trace,
        &source,
    )
    .unwrap();
    let output = String::from_utf8(output).unwrap();
    let (overlap, discrepancy) = output.split_once("ずれの切り分け\n").unwrap();
    assert_eq!(overlap.matches("評価できる変換がありません").count(), 2);
    assert_eq!(discrepancy.matches("評価できる変換がありません").count(), 2);
}
