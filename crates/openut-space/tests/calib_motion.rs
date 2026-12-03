use std::time::Duration;

use openut_space::calib::{
    FigureEightCollector, FigureEightConfig, FigureEightDiagnostics, MotionComparison,
    MotionDiagnostics, TimedSample,
};
use openut_space::{Pose, Quat, Vec3};

const START: Duration = Duration::from_secs(10);
const STEP: f64 = 0.03;

fn config() -> FigureEightConfig {
    let mut config = FigureEightConfig {
        max_offset_ms: 0,
        fine_offset_ms: 0,
        orientation_offset_ms: 0,
        min_correlation: 0.0,
        theta_orientation_weight: 0.0,
        fix_scale: true,
        max_position_rms_m: 1000.0,
        ..FigureEightConfig::default()
    };
    config.pair.refine_window_ms = 0;
    // These fixtures test the offline calculations, not the unchanged motion
    // acceptance gates. Admit every finite, paired, moving sample.
    config.count.min_moving_speed_m_s = 0.0;
    config.count.paired_base_m_s = 1000.0;
    config.count.min_turn_rad = 0.0;
    config.count.min_turn_second_std_m = 0.0;
    config.count.required_horizontal_std_m = 0.0;
    config.count.required_second_std_m = 0.0;
    config
}

fn pitch(angle: f64) -> Quat {
    let (sin, cos) = (angle * 0.5).sin_cos();
    Quat::new(cos, sin, 0.0, 0.0)
}

fn roll(angle: f64) -> Quat {
    let (sin, cos) = (angle * 0.5).sin_cos();
    Quat::new(cos, 0.0, 0.0, sin)
}

fn rich_position(seconds: f64) -> Vec3 {
    Vec3::new(
        0.32 * (2.1 * seconds).sin() + 0.04 * (4.3 * seconds).cos(),
        0.21 * (3.2 * seconds + 0.2).sin(),
        0.15 * (2.7 * seconds + 0.6).cos() + 0.03 * (5.1 * seconds).sin(),
    )
}

fn quadratic(seconds: f64) -> Vec3 {
    Vec3::new(
        1.0 + 2.0 * seconds + 3.0 * seconds * seconds,
        -2.0 + 4.0 * seconds - 5.0 * seconds * seconds,
        0.5 - 3.0 * seconds + 2.0 * seconds * seconds,
    )
}

fn quadratic_velocity(seconds: f64) -> Vec3 {
    Vec3::new(
        2.0 + 6.0 * seconds,
        4.0 - 10.0 * seconds,
        -3.0 + 4.0 * seconds,
    )
}

fn collect(
    times: &[Duration],
    positions: impl Fn(f64) -> (Vec3, Vec3),
    config: &FigureEightConfig,
) -> FigureEightCollector {
    collect_with_times(times, positions, config).0
}

fn collect_with_times(
    times: &[Duration],
    positions: impl Fn(f64) -> (Vec3, Vec3),
    config: &FigureEightConfig,
) -> (FigureEightCollector, Vec<Duration>) {
    let mut collector = FigureEightCollector::new(START);
    let mut recorded = Vec::new();
    let mut ready = false;
    for &elapsed in times {
        recorded.push(elapsed);
        let seconds = elapsed.as_secs_f64();
        let (tracker, controller) = positions(seconds);
        let rotation = pitch(0.3 * (1.3 * seconds).sin()) * roll(0.3 * (1.7 * seconds).cos());
        let at = START + elapsed;
        assert!(collector.add_tracker(
            1,
            TimedSample {
                at,
                pose: Pose {
                    position: tracker,
                    rotation
                }
            }
        ));
        assert!(collector.add_controller(
            2,
            TimedSample {
                at,
                pose: Pose {
                    position: controller,
                    rotation
                }
            }
        ));
        ready = collector.update(at, config).ready;
        if ready {
            break;
        }
    }
    assert!(
        ready,
        "the test fixture must reach the relaxed offline gates"
    );
    assert!(collector.lock_pair());
    collector.flush_mature_fit_samples(config);
    (collector, recorded)
}

fn analyze(collector: &FigureEightCollector, config: &FigureEightConfig) -> MotionDiagnostics {
    let (fit, evidence) = collector.fit(config);
    assert!(fit.is_ok(), "{fit:?}: {evidence:#?}");
    let before = evidence.clone();
    let result = collector
        .motion_diagnostics(config, &evidence)
        .expect("offline diagnostics");
    assert_eq!(evidence, before, "the accepted fit evidence is read-only");
    result
}

fn admitted_times(collector: &FigureEightCollector) -> Vec<Duration> {
    let pair = collector.pair().unwrap();
    collector
        .observations()
        .iter()
        .filter(|sample| {
            sample.conditions.figure_eight()
                && sample.pair.is_some_and(|selected| {
                    selected.tracker == pair.tracker && selected.controller == pair.controller
                })
        })
        .map(|sample| sample.at - START)
        .collect()
}

fn assert_close(actual: Vec3, expected: Vec3, tolerance: f64) {
    assert!(
        (actual - expected).norm() <= tolerance,
        "{actual:?} != {expected:?}"
    );
}

#[test]
fn seven_point_quadratic_velocity_is_exact_on_irregular_times_and_never_bridges_a_gap() {
    let config = config();
    let mut time_ms = 0_u64;
    let mut times = Vec::new();
    for frame in 0..400 {
        if frame == 100 {
            time_ms += 600;
        }
        times.push(Duration::from_millis(time_ms));
        time_ms += [30, 31, 29, 33, 27, 32, 28][frame % 7];
    }
    let (collector, raw_times) = collect_with_times(
        &times,
        |seconds| (quadratic(seconds), quadratic(seconds)),
        &config,
    );
    let result = analyze(&collector, &config);
    let admitted = admitted_times(&collector);
    let centers: Vec<_> = admitted
        .iter()
        .copied()
        .filter(|at| {
            let index = raw_times.binary_search(at).unwrap();
            index >= 3
                && index + 3 < raw_times.len()
                && raw_times[index - 3..=index + 3]
                    .windows(2)
                    .all(|pair| pair[1] - pair[0] <= config.max_sample_gap)
        })
        .collect();
    let interior = admitted
        .iter()
        .filter(|at| {
            let index = raw_times.binary_search(at).unwrap();
            index >= 3 && index + 3 < raw_times.len()
        })
        .count();
    assert!(
        centers.len() < interior,
        "the gap must remove centers beyond the raw stream edges"
    );
    let mut squares = Vec3::ZERO;
    for at in &centers {
        let velocity = quadratic_velocity(at.as_secs_f64());
        squares = squares + Vec3::new(velocity.x.powi(2), velocity.y.powi(2), velocity.z.powi(2));
    }
    let n = centers.len() as f64;
    let expected = Vec3::new(
        (squares.x / n).sqrt(),
        (squares.y / n).sqrt(),
        (squares.z / n).sqrt(),
    );
    assert_close(result.controller_rms_velocity_m_s.unwrap(), expected, 1e-7);
    assert_eq!(result.full.admitted_sample_count, admitted.len());
    assert_eq!(result.full.velocity_sample_count, centers.len());
    assert_eq!(
        result.full.without_velocity.as_ref().unwrap().sample_count,
        centers.len()
    );
}

#[test]
fn the_free_joint_velocity_fit_recovers_a_known_scale_without_changing_the_accepted_fit() {
    let mut config = config();
    config.max_orientation_spread_rad = 1.0;
    let yaw = 0.43;
    let times: Vec<_> = (0..400)
        .map(|frame| Duration::from_millis(frame * 30))
        .collect();
    let collector = collect(
        &times,
        |seconds| {
            // The central derivative of a quadratic fit on seven equally spaced
            // samples has these closed-form weights, independent of the solver.
            let velocity = (-3..=3).fold(Vec3::ZERO, |sum, offset| {
                sum + rich_position(seconds + f64::from(offset) * STEP) * f64::from(offset)
            }) * (28.0 * STEP).recip();
            let error = Vec3::new(0.01 * velocity.y, -0.04 * velocity.z, 0.005 * velocity.x);
            (
                Quat::yaw(-yaw).rotate((rich_position(seconds) - error) * (1.0 / 0.96)),
                rich_position(seconds),
            )
        },
        &config,
    );
    let (before, evidence) = collector.fit(&config);
    let before = before.unwrap();
    let diagnostics = collector.motion_diagnostics(&config, &evidence).unwrap();
    let joint = diagnostics.full.with_velocity.as_ref().unwrap();
    assert!(
        (joint.calibration.scale - 0.96).abs() < 1e-5,
        "{diagnostics:#?}"
    );
    assert!(joint.position_rms_m < 1e-6, "{diagnostics:#?}");
    assert!(
        (joint.calibration.yaw_rad - yaw).abs() < 1e-5,
        "{diagnostics:#?}"
    );
    let matrix = joint.velocity_matrix_s.unwrap();
    let expected = [[0.0, 0.01, 0.0], [0.0, 0.0, -0.04], [0.005, 0.0, 0.0]];
    for (actual, expected) in matrix
        .rows
        .into_iter()
        .flatten()
        .zip(expected.into_iter().flatten())
    {
        assert!((actual - expected).abs() < 1e-5, "{diagnostics:#?}");
    }
    assert_eq!(
        joint.sample_count,
        diagnostics
            .full
            .without_velocity
            .as_ref()
            .unwrap()
            .sample_count
    );
    assert_eq!(collector.fit(&config).0.unwrap(), before);
}

fn compare_prefix(actual: &MotionComparison, expected: &MotionComparison) {
    assert_eq!(actual.admitted_sample_count, expected.admitted_sample_count);
    assert_eq!(actual.velocity_sample_count, expected.velocity_sample_count);
    assert!((actual.counted_seconds - expected.counted_seconds).abs() < 1e-12);
    for (actual, expected) in [
        (
            actual.without_velocity.as_ref(),
            expected.without_velocity.as_ref(),
        ),
        (
            actual.with_velocity.as_ref(),
            expected.with_velocity.as_ref(),
        ),
    ] {
        let (actual, expected) = (actual.unwrap(), expected.unwrap());
        assert_eq!(actual.sample_count, expected.sample_count);
        assert!((actual.calibration.yaw_rad - expected.calibration.yaw_rad).abs() < 1e-8);
        assert!((actual.calibration.scale - expected.calibration.scale).abs() < 1e-8);
        assert_close(
            actual.calibration.translation,
            expected.calibration.translation,
            1e-8,
        );
    }
}

#[test]
fn counted_prefixes_reuse_raw_velocity_and_need_only_three_lookahead_samples() {
    let config = config();
    let times: Vec<_> = (0..400)
        .map(|frame| Duration::from_millis(frame * 30))
        .collect();
    let base = collect(
        &times,
        |seconds| (rich_position(seconds), rich_position(seconds)),
        &config,
    );
    let pair = base.pair().unwrap();
    let mut counted = Duration::ZERO;
    let cutoff = base
        .observations()
        .iter()
        .find_map(|sample| {
            if sample.conditions.figure_eight()
                && sample.pair.is_some_and(|selected| {
                    selected.tracker == pair.tracker && selected.controller == pair.controller
                })
            {
                let next = counted + sample.interval.min(config.count.max_sample_interval);
                if next > Duration::from_secs(4) {
                    return Some((sample.at - START).as_secs_f64());
                }
                counted = next;
            }
            None
        })
        .unwrap();
    let changed = collect(
        &times,
        |seconds| {
            // The first excluded sample and its next two neighbors are the three
            // permitted lookahead samples for the last included prefix sample.
            let position = if seconds <= cutoff + 2.0 * STEP + 1e-9 {
                rich_position(seconds)
            } else {
                rich_position(seconds)
                    + Vec3::new(2.0 * (11.0 * seconds).sin(), seconds - cutoff, 1.0)
            };
            (position, position)
        },
        &config,
    );
    let before = analyze(&base, &config);
    let after = analyze(&changed, &config);
    compare_prefix(&after.first_four_seconds, &before.first_four_seconds);
    for (prefix, seconds) in [
        (&before.first_four_seconds, 4.0),
        (&before.first_six_seconds, 6.0),
    ] {
        assert!(prefix.counted_seconds <= seconds && prefix.counted_seconds > seconds - 0.1);
        assert_eq!(prefix.velocity_sample_count, prefix.admitted_sample_count);
        assert_eq!(
            prefix.without_velocity.as_ref().unwrap().sample_count,
            prefix.admitted_sample_count
        );
        assert_eq!(
            prefix.with_velocity.as_ref().unwrap().sample_count,
            prefix.admitted_sample_count
        );
    }
    assert!(before.full.admitted_sample_count > before.first_six_seconds.admitted_sample_count);
}

#[test]
fn missing_or_unexcited_inputs_return_absent_diagnostics_instead_of_nonfinite_numbers() {
    let config = config();
    let empty = FigureEightCollector::new(START);
    assert!(
        empty
            .motion_diagnostics(&config, &FigureEightDiagnostics::default())
            .is_none()
    );
    let times: Vec<_> = (0..400)
        .map(|frame| Duration::from_millis(frame * 30))
        .collect();
    let line = collect(
        &times,
        |seconds| {
            let point = Vec3::new(seconds + 0.1 * seconds * seconds, 0.0, 0.0);
            (point, point)
        },
        &config,
    );
    let diagnostics = analyze(&line, &config);
    assert_eq!(diagnostics.residual_velocity_matrix_s, None);
    assert_eq!(diagnostics.held_out_r_squared, None);
    assert_eq!(diagnostics.full.with_velocity, None);
    assert!(
        diagnostics.full.velocity_sample_count > 0,
        "velocity coverage survives an unidentifiable fit"
    );
    let rms = diagnostics.controller_rms_velocity_m_s.unwrap();
    assert!(rms.x.is_finite() && rms.x > 0.0);
    assert_eq!((rms.y, rms.z), (0.0, 0.0));
}
