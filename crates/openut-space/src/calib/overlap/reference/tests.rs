use super::*;
use crate::{AxisMap, Calibration, Pose, Quat, Vec3};

fn fixture(
    scale: f64,
    noise: f64,
) -> (
    Vec<TimedSample>,
    Vec<TimedSample>,
    OverlapTransform,
    OverlapInterval,
) {
    let (mut tracker, mut controller) = (Vec::new(), Vec::new());
    let yaw = Quat::yaw(0.83);
    let e = Vec3::new(0.14, -0.06, 0.09);
    let translation = Vec3::new(-0.4, 0.7, 0.3);
    for tick in 0..=600 {
        let t = tick as f64 * 0.01;
        let pitch = 0.8 * (t * 1.7).sin();
        let pose = Pose {
            position: Vec3::new(
                0.6 * (t * 1.1).sin(),
                0.35 * (t * 1.9).cos(),
                0.5 * (t * 0.7).sin(),
            ),
            rotation: Quat::yaw(0.7 * (t * 1.3).cos())
                * Quat::new((pitch * 0.5).cos(), (pitch * 0.5).sin(), 0.0, 0.0),
        };
        let at = Duration::from_millis(tick * 10);
        tracker.push(TimedSample { at, pose });
        controller.push(TimedSample {
            at: at + Duration::from_millis(30),
            pose: Pose {
                position: yaw.rotate(pose.position * scale + pose.rotation.rotate(e))
                    + translation
                    + Vec3::new((t * 7.0).sin(), (t * 6.0).cos(), (t * 8.0).sin()) * noise,
                // These rotations deliberately disagree with the position yaw.
                rotation: Quat::yaw(-1.5),
            },
        });
    }
    // The saved fit is used for interval selection/alignment, not as a free-fit constraint.
    let anchor = OverlapTransform {
        axis_map: AxisMap::IDENTITY,
        calibration: Calibration::new(-0.4, Vec3::new(4.0, -2.0, 3.0), 0.7),
        position_offset_ms: 30,
    };
    let interval = OverlapInterval {
        start: controller[0].at,
        end: controller.last().unwrap().at,
        controller_times: controller.iter().map(|sample| sample.at).collect(),
    };
    (tracker, controller, anchor, interval)
}

#[test]
fn free_reference_recovers_scale_with_nonzero_yaw_translation_and_rotating_grip() {
    for scale in [0.72, 1.07, 1.4] {
        let (tracker, controller, anchor, interval) = fixture(scale, 0.0);
        let result = fit_after_reference(&tracker, &controller, anchor, &interval).unwrap();
        assert!((result.scale - scale).abs() < 0.0001, "{result:?}");
        assert!(result.relative_hac_se < 0.0001, "{result:?}");
        assert_eq!(result.duration, Duration::from_secs(6));
        assert_eq!(result.sample_count, 601);
    }
}

#[test]
fn reference_hac_reports_correlated_position_error_and_is_input_order_independent() {
    let (mut tracker, mut controller, anchor, interval) = fixture(1.07, 0.01);
    let result = fit_after_reference(&tracker, &controller, anchor, &interval).unwrap();
    assert!(result.relative_hac_se > 0.0001, "{result:?}");
    assert!(result.relative_hac_se < 0.1, "{result:?}");
    tracker.reverse();
    controller.reverse();
    let reordered = fit_after_reference(&tracker, &controller, anchor, &interval).unwrap();
    assert_eq!(result, reordered);
}

#[test]
fn reference_uses_only_selected_interval_and_saved_position_delay() {
    let (tracker, mut controller, anchor, mut interval) = fixture(1.07, 0.0);
    interval.end = interval.start + Duration::from_secs(3);
    interval.controller_times.retain(|at| *at <= interval.end);
    let before = fit_after_reference(&tracker, &controller, anchor, &interval).unwrap();
    for sample in &mut controller {
        if sample.at > interval.end {
            sample.pose.position = sample.pose.position * 100.0;
        }
    }
    let after = fit_after_reference(&tracker, &controller, anchor, &interval).unwrap();
    assert_eq!(before, after);
    assert!((after.scale - 1.07).abs() < 0.001);
    let wrong_delay = OverlapTransform {
        position_offset_ms: 0,
        ..anchor
    };
    let unaligned = fit_after_reference(&tracker, &controller, wrong_delay, &interval).unwrap();
    assert!((unaligned.scale - after.scale).abs() > 0.001);
}

#[test]
fn reference_rejects_short_sparse_missing_and_invalid_selected_samples() {
    let (tracker, controller, anchor, interval) = fixture(1.07, 0.0);
    let mut short = interval.clone();
    short.end = short.start + Duration::from_millis(1999);
    assert_eq!(
        fit_after_reference(&tracker, &controller, anchor, &short),
        Err(AfterReferenceError::TooShort)
    );
    let mut sparse = interval.clone();
    sparse.controller_times.truncate(19);
    assert_eq!(
        fit_after_reference(&tracker, &controller, anchor, &sparse),
        Err(AfterReferenceError::TooFewSamples)
    );
    let mut missing = controller.clone();
    missing.remove(30);
    assert_eq!(
        fit_after_reference(&tracker, &missing, anchor, &interval),
        Err(AfterReferenceError::Unsolved)
    );
    let mut duplicate = interval.clone();
    duplicate.controller_times[1] = duplicate.controller_times[0];
    assert_eq!(
        fit_after_reference(&tracker, &controller, anchor, &duplicate),
        Err(AfterReferenceError::Unsolved)
    );
    let mut invalid = controller;
    invalid[30].pose.rotation.w = f64::NAN;
    assert_eq!(
        fit_after_reference(&tracker, &invalid, anchor, &interval),
        Err(AfterReferenceError::Unsolved)
    );
}

#[test]
fn reference_accepts_exact_two_seconds_and_twenty_samples() {
    let (tracker, controller, anchor, mut interval) = fixture(1.07, 0.0);
    interval.end = interval.start + Duration::from_secs(2);
    interval.controller_times = (0..20)
        .map(|index| interval.start + Duration::from_millis(index * 100))
        .collect();
    let result = fit_after_reference(&tracker, &controller, anchor, &interval).unwrap();
    assert_eq!(result.duration, Duration::from_secs(2));
    assert_eq!(result.sample_count, 20);
    assert!((result.scale - 1.07).abs() < 0.01);
}

#[test]
fn reference_distinguishes_singular_equations_and_no_positive_scale() {
    let (mut tracker, mut controller, mut anchor, interval) = fixture(1.07, 0.0);
    for sample in &mut tracker {
        sample.pose.position = Vec3::ZERO;
    }
    assert_eq!(
        fit_after_reference(&tracker, &controller, anchor, &interval),
        Err(AfterReferenceError::Unsolved)
    );
    anchor.position_offset_ms = 0;
    for (index, (tracker, controller)) in tracker.iter_mut().zip(&mut controller).enumerate() {
        tracker.at = controller.at;
        tracker.pose.position = Vec3::new(0.0, (index as f64 * 0.03).sin(), 0.0);
        controller.pose.position = tracker.pose.position * -1.0;
    }
    assert_eq!(
        fit_after_reference(&tracker, &controller, anchor, &interval),
        Err(AfterReferenceError::NonPositiveScale)
    );
}
