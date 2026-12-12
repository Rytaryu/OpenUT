use super::*;
use crate::{AxisMap, Calibration, Pose, Quat};

const GRIP: Vec3 = Vec3::new(0.12, -0.03, 0.04);

fn identity() -> OverlapTransform {
    OverlapTransform {
        axis_map: AxisMap::IDENTITY,
        calibration: Calibration::new(0.0, Vec3::ZERO, 1.0),
        position_offset_ms: 0,
    }
}

fn streams() -> (Vec<TimedSample>, Vec<TimedSample>) {
    let transform = OverlapTransform {
        calibration: Calibration::new(0.4, Vec3::new(0.3, -0.1, 0.2), 1.03),
        ..identity()
    };
    let mut tracker = Vec::new();
    let mut controller = Vec::new();
    for tick in 0..=600 {
        let t = tick as f64 * 0.01;
        let pitch = 0.4 * (t * 1.3).sin();
        let pose = Pose {
            position: Vec3::new((t * 2.1).sin() * 0.3, 1.2 + t * 0.03, (t * 0.7).cos() * 0.2),
            rotation: Quat::yaw(0.8 * (t * 0.9).sin())
                * Quat::new((pitch * 0.5).cos(), (pitch * 0.5).sin(), 0.0, 0.0),
        };
        let at = Duration::from_millis(tick * 10);
        tracker.push(TimedSample { at, pose });
        if tick % 2 == 0 {
            let mapped = transform.apply(pose);
            controller.push(TimedSample {
                at,
                pose: Pose {
                    position: mapped.position
                        + mapped.rotation.rotate(GRIP)
                        + Vec3::new((t * 13.0).sin(), (t * 17.0).cos(), (t * 19.0).sin()) * 0.001,
                    rotation: mapped.rotation,
                },
            });
        }
    }
    (tracker, controller)
}

fn anchor() -> OverlapTransform {
    OverlapTransform {
        calibration: Calibration::new(0.4, Vec3::new(0.3, -0.1, 0.2), 1.03),
        ..identity()
    }
}

fn separated(error: f64, last_separated: Option<u64>) -> (Vec<TimedSample>, Vec<TimedSample>) {
    let mut tracker = Vec::new();
    let mut controller = Vec::new();
    for tick in 0..=600 {
        let at = Duration::from_millis(tick * 10);
        let pose = Pose {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        };
        tracker.push(TimedSample { at, pose });
        controller.push(TimedSample {
            at,
            pose: Pose {
                position: if tick >= 400 && last_separated.is_none_or(|last| tick <= last) {
                    Vec3::new(error, 0.0, 0.0)
                } else {
                    Vec3::ZERO
                },
                ..pose
            },
        });
    }
    (tracker, controller)
}

#[test]
fn anchor_uses_the_existing_sixty_mm_and_half_second_cutoff() {
    for (error, until, duration) in [
        (0.060, None, 6),
        (0.061, Some(449), 6),
        (0.061, Some(450), 4),
        (0.061, None, 4),
    ] {
        let (tracker, controller) = separated(error, until);
        let interval = select_overlap_interval(&tracker, &controller, identity()).unwrap();
        let old = super::super::evaluate_overlap(&tracker, &controller, identity()).unwrap();
        assert_eq!(interval.start, Duration::ZERO);
        assert_eq!(interval.duration(), Duration::from_secs(duration));
        assert_eq!(interval.duration(), old.duration);
        assert_eq!(
            interval.controller_times.len(),
            old.motions.iter().map(|m| m.count).sum()
        );
        if duration == 4 {
            assert_eq!(interval.controller_times.len(), 400);
            assert!(
                interval
                    .controller_times
                    .iter()
                    .all(|at| *at < interval.end)
            );
        }
    }
}

#[test]
fn every_transform_keeps_anchor_bounds_even_when_its_residual_is_large() {
    let (tracker, controller) = streams();
    let interval = select_overlap_interval(&tracker, &controller, anchor()).unwrap();
    let bad = OverlapTransform {
        calibration: Calibration::new(-0.2, Vec3::new(-0.4, 0.2, 0.6), 2.0),
        ..identity()
    };
    let before = interval.clone();
    let batch =
        evaluate_overlap_batch_on_interval(&tracker, &controller, &interval, &[anchor(), bad])
            .unwrap();
    assert_eq!(interval, before);
    assert_eq!(batch.controller_times, interval.controller_times);
    assert_eq!(interval.duration(), Duration::from_secs(6));
    assert!(batch.statistics[1].rms_m > 0.060);
    assert!(
        batch
            .statistics
            .iter()
            .all(|value| value.sample_count == batch.controller_times.len())
    );
}

#[test]
fn clock_offsets_and_gaps_use_one_shared_mask_without_dropping_per_method() {
    let (mut tracker, controller) = streams();
    tracker.retain(|sample| {
        !(Duration::from_millis(2000)..=Duration::from_millis(2150)).contains(&sample.at)
    });
    let interval = select_overlap_interval(&tracker, &controller, anchor()).unwrap();
    let transforms = [
        anchor(),
        OverlapTransform {
            position_offset_ms: 15,
            ..anchor()
        },
        OverlapTransform {
            position_offset_ms: -15,
            ..anchor()
        },
    ];
    let batch =
        evaluate_overlap_batch_on_interval(&tracker, &controller, &interval, &transforms).unwrap();
    assert!(batch.controller_times.len() < interval.controller_times.len());
    for (transform, stats) in transforms.into_iter().zip(&batch.statistics) {
        assert_eq!(stats.sample_count, batch.controller_times.len());
        assert_eq!(
            *stats,
            evaluate_overlap_on_times(&tracker, &controller, transform, &batch.controller_times)
                .unwrap()
        );
    }
    assert_eq!(
        evaluate_overlap_on_times(
            &tracker,
            &controller,
            transforms[1],
            &interval.controller_times
        ),
        Err(OverlapError::NoSamples),
    );
    assert_eq!(interval.duration(), Duration::from_secs(6));
}

#[test]
fn each_grip_and_unrounded_statistic_matches_an_independent_calculation() {
    let (tracker, controller) = streams();
    let interval = select_overlap_interval(&tracker, &controller, anchor()).unwrap();
    let transforms = [
        anchor(),
        OverlapTransform {
            calibration: Calibration::new(0.47, Vec3::new(0.4, -0.08, 0.1), 0.97),
            ..identity()
        },
    ];
    let batch =
        evaluate_overlap_batch_on_interval(&tracker, &controller, &interval, &transforms).unwrap();
    for (transform, actual) in transforms.into_iter().zip(&batch.statistics) {
        let positions: Vec<_> = batch
            .controller_times
            .iter()
            .map(|at| {
                let raw = tracker.iter().find(|s| s.at == *at).unwrap().pose;
                let mapped = transform.apply(raw);
                let target = controller
                    .iter()
                    .find(|s| s.at == *at)
                    .unwrap()
                    .pose
                    .position;
                (mapped, target)
            })
            .collect();
        let grip = positions.iter().fold(Vec3::ZERO, |sum, (pose, target)| {
            sum + pose.rotation.conjugate().rotate(*target - pose.position)
        }) * (positions.len() as f64).recip();
        let mut errors: Vec<_> = positions
            .iter()
            .map(|(pose, target)| (*target - pose.position - pose.rotation.rotate(grip)).norm())
            .collect();
        let rms = (errors.iter().map(|e| e * e).sum::<f64>() / errors.len() as f64).sqrt();
        errors.sort_by(f64::total_cmp);
        let middle = errors.len() / 2;
        let median = if errors.len().is_multiple_of(2) {
            (errors[middle - 1] + errors[middle]) * 0.5
        } else {
            errors[middle]
        };
        assert!((actual.grip_m - grip).norm() < 1e-12);
        assert!((actual.rms_m - rms).abs() < 1e-12);
        assert!((actual.median_m - median).abs() < 1e-12);
    }
    assert!((batch.statistics[0].grip_m - batch.statistics[1].grip_m).norm() > 0.01);
}

#[test]
fn explicit_masks_preserve_short_sample_span_at_an_exclusive_interval_end() {
    let (tracker, controller) = separated(0.0, None);
    let interval = OverlapInterval {
        start: Duration::ZERO,
        end: Duration::from_secs(1),
        controller_times: (0..100).map(|i| Duration::from_millis(i * 10)).collect(),
    };
    let batch = evaluate_overlap_batch_on_interval(&tracker, &controller, &interval, &[identity()])
        .unwrap();
    assert_eq!(batch.statistics[0].sample_count, 100);
    assert_eq!(batch.statistics[0].rms_m, 0.0);
}

#[test]
fn malformed_inputs_return_errors_and_input_order_does_not_change_results() {
    let (mut tracker, mut controller) = streams();
    let interval = select_overlap_interval(&tracker, &controller, anchor()).unwrap();
    let expected =
        evaluate_overlap_batch_on_interval(&tracker, &controller, &interval, &[anchor()]).unwrap();
    tracker.reverse();
    controller.reverse();
    assert_eq!(
        expected,
        evaluate_overlap_batch_on_interval(&tracker, &controller, &interval, &[anchor()]).unwrap()
    );
    let invalid = OverlapTransform {
        calibration: Calibration::new(f64::NAN, Vec3::ZERO, 1.0),
        ..identity()
    };
    assert_eq!(
        select_overlap_interval(&tracker, &controller, invalid),
        Err(OverlapError::InvalidTransform)
    );
    assert_eq!(
        evaluate_overlap_batch_on_interval(&tracker, &controller, &interval, &[invalid]),
        Err(OverlapError::InvalidTransform)
    );
    assert_eq!(
        evaluate_overlap_on_times(&tracker, &controller, anchor(), &[]),
        Err(OverlapError::NoSamples)
    );
    assert_eq!(
        evaluate_overlap_on_times(&tracker, &controller, anchor(), &[Duration::ZERO]),
        Err(OverlapError::TooShort)
    );
    assert_eq!(
        evaluate_overlap_on_times(
            &tracker,
            &controller,
            anchor(),
            &[Duration::from_secs(1), Duration::ZERO]
        ),
        Err(OverlapError::NoSamples)
    );
    let mut missing = interval.controller_times.clone();
    missing[1] = Duration::from_micros(12_345);
    assert_eq!(
        evaluate_overlap_on_times(&tracker, &controller, anchor(), &missing),
        Err(OverlapError::NoSamples)
    );
    let backwards = OverlapInterval {
        start: Duration::from_secs(9),
        end: Duration::from_secs(2),
        ..interval.clone()
    };
    assert_eq!(
        evaluate_overlap_batch_on_interval(&tracker, &controller, &backwards, &[anchor()]),
        Err(OverlapError::TooShort)
    );
    assert_eq!(
        evaluate_overlap_batch_on_interval(&tracker, &controller, &interval, &[]),
        Err(OverlapError::NoSamples)
    );
    for sample in &mut tracker {
        sample.pose.position.x = f64::NAN;
    }
    assert_eq!(
        select_overlap_interval(&tracker, &controller, anchor()),
        Err(OverlapError::NoSamples)
    );
}
