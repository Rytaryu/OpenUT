use super::*;

const GRIP: Vec3 = Vec3::new(0.12, -0.03, 0.04);

fn transform() -> OverlapTransform {
    OverlapTransform {
        axis_map: AxisMap::IDENTITY,
        calibration: Calibration::new(40.0_f64.to_radians(), Vec3::new(0.3, -0.1, 0.2), 1.03),
        position_offset_ms: 0,
    }
}

fn rotation(t: f64) -> Quat {
    let yaw = Quat::yaw(0.7 * (t * 5.3).sin());
    let pitch = 0.6 * (t * 6.7).sin();
    let roll = 0.5 * (t * 4.1).sin();
    yaw * Quat::new((pitch * 0.5).cos(), (pitch * 0.5).sin(), 0.0, 0.0)
        * Quat::new((roll * 0.5).cos(), 0.0, 0.0, (roll * 0.5).sin())
}

// Five seconds rotating in place, then five stopped out-and-back translations,
// followed by separating the devices. Input noise is bounded by one millimetre.
fn synthetic(acceleration_error: bool) -> (Vec<TimedSample>, Vec<TimedSample>, Duration) {
    let true_transform = transform();
    let mut tracker = Vec::new();
    let mut controller = Vec::new();
    let separation = Duration::from_secs(29);
    for step in 0..=3_875 {
        let t = step as f64 * 0.008;
        let at = Duration::from_millis(step * 8);
        let rotation = rotation(t.min(5.0));
        let mut position = Vec3::new(0.8, 1.2, -0.3);
        if t >= 6.0 {
            let part = ((t - 6.0) / 2.0).floor() as usize;
            let local = (t - 6.0) % 2.0;
            let movements = [
                Vec3::new(0.6, 0.0, 0.0),
                Vec3::ZERO,
                Vec3::new(0.6, 0.0, 0.0),
                Vec3::ZERO,
                Vec3::new(0.6, 0.0, 0.0),
                Vec3::ZERO,
                Vec3::new(0.0, 0.5, 0.0),
                Vec3::ZERO,
                Vec3::new(0.0, 0.5, 0.0),
                Vec3::ZERO,
            ];
            let current = movements.get(part).copied().unwrap_or(Vec3::ZERO);
            let previous = part
                .checked_sub(1)
                .and_then(|i| movements.get(i))
                .copied()
                .unwrap_or(Vec3::ZERO);
            // Smooth minimum-jerk motion for one second, then one second stopped.
            let u = local.min(1.0);
            let blend = 10.0 * u.powi(3) - 15.0 * u.powi(4) + 6.0 * u.powi(5);
            position = position + previous * (1.0 - blend) + current * blend;
        }
        let noise = Vec3::new((t * 47.0).sin(), (t * 31.0).cos(), (t * 59.0).sin()) * 0.0005;
        let true_pose = Pose { position, rotation };
        let mut observed = true_pose;
        if acceleration_error && (6.0..26.0).contains(&t) {
            let part = ((t - 6.0) / 2.0).floor() as usize;
            let u = (t - 6.0) % 2.0;
            if u < 1.0 {
                let acceleration = 60.0 * u - 180.0 * u.powi(2) + 120.0 * u.powi(3);
                let sign = if part.is_multiple_of(2) { 1.0 } else { -1.0 };
                let direction = if part < 6 {
                    Vec3::new(0.6, 0.0, 0.0)
                } else {
                    Vec3::new(0.0, 0.5, 0.0)
                };
                observed.position = observed.position + direction * (-sign * 0.002 * acceleration);
            }
        }
        observed.position = observed.position + noise;
        tracker.push(TimedSample { at, pose: observed });
        if step % 5 == 0 {
            let mapped = true_transform.apply(true_pose);
            let displaced = if at >= separation {
                Vec3::new(0.25, 0.0, 0.0)
            } else {
                Vec3::ZERO
            };
            controller.push(TimedSample {
                at,
                pose: Pose {
                    position: mapped.position
                        + mapped.rotation.rotate(GRIP)
                        + noise * -0.5
                        + displaced,
                    rotation: mapped.rotation,
                },
            });
        }
    }
    (tracker, controller, separation)
}

#[test]
fn true_transform_has_millimetre_static_overlap_and_stops_at_separation() {
    let (tracker, controller, separation) = synthetic(false);
    let result = evaluate_overlap(&tracker, &controller, transform()).unwrap();
    assert!((result.duration.as_secs_f64() - separation.as_secs_f64()).abs() <= 0.1);
    assert!((result.grip_m - GRIP).norm() < 0.001);
    let still = result
        .motions
        .iter()
        .find(|s| s.kind == OverlapMotion::Stationary)
        .unwrap();
    assert!(still.p95_m.unwrap() < 0.003, "{result:?}");
    assert!(result.static_scale.unwrap().rho.abs() < 0.001, "{result:?}");
    assert!(
        result.translation_correction.unwrap().correction_m.norm() < 0.001,
        "{result:?}"
    );
    assert!(result.stops.count >= 10);
    assert!(result.motions.iter().all(|s| s.count > 0));
}

#[test]
fn translation_correction_is_opposite_the_steamvr_error_at_nonzero_yaw() {
    let (tracker, controller, _) = synthetic(false);
    for shift in [Vec3::new(0.010, 0.0, 0.0), Vec3::new(-0.010, 0.005, -0.008)] {
        let mut evaluation = transform();
        evaluation.calibration.translation = evaluation.calibration.translation + shift;
        let result = evaluate_overlap(&tracker, &controller, evaluation).unwrap();
        let correction = result.translation_correction.unwrap().correction_m;
        for error in [
            correction.x + shift.x,
            correction.y + shift.y,
            correction.z + shift.z,
        ] {
            assert!(error.abs() < 0.001, "{result:?}");
        }
        assert!(result.static_scale.unwrap().rho.abs() < 0.001);
    }
}

#[test]
fn stopped_points_recover_the_inverse_scale_error_and_ignore_acceleration() {
    for acceleration in [false, true] {
        let (tracker, controller, _) = synthetic(acceleration);
        for factor in [1.0, 1.02, 0.98] {
            let mut evaluation = transform();
            evaluation.calibration.scale *= factor;
            let result = evaluate_overlap(&tracker, &controller, evaluation).unwrap();
            let static_scale = result.static_scale.unwrap();
            assert!(
                (static_scale.rho - (factor.recip() - 1.0)).abs() < 0.001,
                "acceleration={acceleration} factor={factor} {result:?}"
            );
            assert!((static_scale.scale - transform().calibration.scale).abs() < 0.001);
            assert!(static_scale.interval_count >= 10);
        }
    }
}

#[test]
fn motion_classification_matches_rotation_translation_and_stopping_phases() {
    let (tracker, controller, _) = synthetic(false);
    let result = evaluate_overlap(&tracker, &controller, transform()).unwrap();
    let rotation = result
        .motions
        .iter()
        .find(|s| s.kind == OverlapMotion::Rotation)
        .unwrap();
    assert!(rotation.duration.as_secs_f64() > 4.5, "{result:?}");
    let translation = result
        .motions
        .iter()
        .find(|s| s.kind == OverlapMotion::Translation)
        .unwrap();
    // Ten one-second smooth translations have short low-speed endpoints.
    assert!(translation.duration.as_secs_f64() > 7.0, "{result:?}");
    let stopping = result
        .motions
        .iter()
        .find(|s| s.kind == OverlapMotion::Stopping)
        .unwrap();
    assert!(
        (stopping.duration.as_secs_f64() - 5.2).abs() < 0.3,
        "{result:?}"
    );
}

#[test]
fn constant_orientation_cannot_separate_grip_from_translation_and_continuous_motion_has_no_scale() {
    let mut tracker = Vec::new();
    let mut controller = Vec::new();
    for step in 0..=500 {
        let t = step as f64 * 0.020;
        let pose = Pose {
            position: Vec3::new(t * 0.2, 0.0, 0.0),
            rotation: Quat::IDENTITY,
        };
        let at = Duration::from_millis(step * 20);
        tracker.push(TimedSample { at, pose });
        let mapped = transform().apply(pose);
        controller.push(TimedSample {
            at,
            pose: Pose {
                position: mapped.position + mapped.rotation.rotate(GRIP),
                rotation: mapped.rotation,
            },
        });
    }
    let result = evaluate_overlap(&tracker, &controller, transform()).unwrap();
    assert_eq!(
        result.translation_correction,
        Err(OverlapError::UnobservableTranslation)
    );
    assert_eq!(
        result.static_scale,
        Err(OverlapError::InsufficientStopIntervals)
    );
}

#[test]
fn invalid_empty_short_and_gapped_observations_are_rejected_without_panicking() {
    assert_eq!(
        evaluate_overlap(&[], &[], transform()),
        Err(OverlapError::NoSamples)
    );
    let sample = TimedSample {
        at: Duration::ZERO,
        pose: Pose {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        },
    };
    assert_eq!(
        evaluate_overlap(&[sample], &[sample], transform()),
        Err(OverlapError::TooShort)
    );
    let mut invalid = transform();
    invalid.calibration.scale = f64::NAN;
    assert_eq!(
        evaluate_overlap(&[sample], &[sample], invalid),
        Err(OverlapError::InvalidTransform)
    );
    let tracker = [
        sample,
        TimedSample {
            at: Duration::from_secs(2),
            ..sample
        },
    ];
    let controller = [TimedSample {
        at: Duration::from_secs(1),
        ..sample
    }];
    assert_eq!(
        evaluate_overlap(&tracker, &controller, transform()),
        Err(OverlapError::NoSamples)
    );
}

#[test]
fn transform_differences_include_the_first_scale_and_use_the_same_map_points() {
    let first = transform();
    let point = Vec3::new(0.4, 1.2, -0.8);
    assert_eq!(
        compare_transforms(first, first, point)
            .unwrap()
            .hand_distance_m,
        0.0
    );
    let mut second = first;
    second.calibration.scale *= 1.01;
    let difference = compare_transforms(first, second, point).unwrap();
    assert!(
        (difference.hand_distance_m - 0.01 * first.calibration.scale * point.norm()).abs() < 1e-9
    );
    assert!(
        (difference.below_distance_m
            - 0.01 * first.calibration.scale * (point - Vec3::new(0.0, 1.0, 0.0)).norm())
        .abs()
            < 1e-9
    );
}

#[test]
fn counted_mean_uses_the_signed_clock_alignment_and_drops_large_interpolation_gaps() {
    let pose = |x| Pose {
        position: Vec3::new(x, 0.0, 0.0),
        rotation: Quat::IDENTITY,
    };
    let tracker = [
        TimedSample {
            at: Duration::from_millis(20),
            pose: pose(1.0),
        },
        TimedSample {
            at: Duration::from_millis(60),
            pose: pose(3.0),
        },
        TimedSample {
            at: Duration::from_millis(120),
            pose: pose(50.0),
        },
    ];
    let times = [Duration::from_millis(50), Duration::from_millis(100)];
    assert_eq!(
        mean_tracker_position(&tracker, &times, 10),
        Some(Vec3::new(2.0, 0.0, 0.0))
    );
    assert_eq!(mean_tracker_position(&tracker, &[], 0), None);
}

#[test]
fn repeated_times_keep_the_last_valid_sample_in_input_order() {
    let sample = |at, x| TimedSample {
        at: Duration::from_millis(at),
        pose: Pose {
            position: Vec3::new(x, 0.0, 0.0),
            rotation: Quat::IDENTITY,
        },
    };
    let observations = [
        sample(40, 7.0),
        sample(20, 1.0),
        sample(20, 3.0),
        sample(20, f64::NAN),
    ];
    let times = [Duration::from_millis(20), Duration::from_millis(40)];
    assert_eq!(
        mean_tracker_position(&observations, &times, 0),
        Some(Vec3::new(5.0, 0.0, 0.0))
    );
}

#[test]
fn created_motion_phases_are_classified_with_at_least_ninety_percent_accuracy() {
    let mut pairs = Vec::new();
    let mut expected = Vec::new();
    let origin = Vec3::new(0.5, 1.1, -0.2);
    for step in 0..1_300 {
        let t = step as f64 * 0.020;
        let (position, rotation, kind) = if t < 5.0 {
            (origin, rotation(t), OverlapMotion::Rotation)
        } else if t < 6.0 {
            (origin, rotation(5.0), OverlapMotion::Stationary)
        } else {
            let part = ((t - 6.0) / 2.0).floor() as usize;
            let local = (t - 6.0) % 2.0;
            let to = if part.is_multiple_of(2) { 0.6 } else { 0.0 };
            let from = if part.is_multiple_of(2) { 0.0 } else { 0.6 };
            let x = from + (to - from) * local.min(1.0);
            let kind = if local < 1.0 {
                OverlapMotion::Translation
            } else if local < 1.5 {
                OverlapMotion::Stopping
            } else {
                OverlapMotion::Stationary
            };
            (origin + Vec3::new(x, 0.0, 0.0), rotation(5.0), kind)
        };
        let tracker = transform().apply(Pose { position, rotation });
        pairs.push(Pair {
            at: Duration::from_millis(step * 20),
            tracker,
            controller: tracker.position + tracker.rotation.rotate(GRIP),
        });
        expected.push(kind);
    }
    let (actual, stops) = classify(&pairs, &rates(&pairs));
    let correct = actual.iter().zip(&expected).filter(|(a, b)| a == b).count();
    assert!(correct as f64 / expected.len() as f64 >= 0.9);
    for kind in [
        OverlapMotion::Stationary,
        OverlapMotion::Rotation,
        OverlapMotion::Translation,
        OverlapMotion::Stopping,
    ] {
        let indices: Vec<_> = expected
            .iter()
            .enumerate()
            .filter_map(|(index, &phase)| (phase == kind).then_some(index))
            .collect();
        assert!(
            indices.iter().any(|&index| actual[index] == kind),
            "{kind:?}"
        );
    }
    assert_eq!(stops.len(), 10);
}

#[test]
fn signed_axis_maps_preserve_the_overlap_measurements_and_comparison_points() {
    let (tracker, controller, _) = synthetic(false);
    let baseline = evaluate_overlap(&tracker, &controller, transform()).unwrap();
    for text in ["+z+y-x", "+x+y-z", "+z-x+y"] {
        let map: AxisMap = text.parse().unwrap();
        let inverse = map.inverse();
        let raw: Vec<_> = tracker
            .iter()
            .map(|sample| TimedSample {
                at: sample.at,
                pose: Pose {
                    position: inverse.apply_position(sample.pose.position),
                    rotation: inverse.apply_rotation(sample.pose.rotation),
                },
            })
            .collect();
        let mut evaluated = transform();
        evaluated.axis_map = map;
        let result = evaluate_overlap(&raw, &controller, evaluated).unwrap();
        assert!((result.grip_m - baseline.grip_m).norm() < 1e-12);
        assert!(
            (result.static_scale.unwrap().rho - baseline.static_scale.unwrap().rho).abs() < 1e-12
        );
    }
    let first = transform();
    let mut equivalent = first;
    equivalent.axis_map = "+z+y-x".parse().unwrap();
    equivalent.calibration.yaw_rad -= std::f64::consts::FRAC_PI_2;
    let difference = compare_transforms(first, equivalent, Vec3::new(0.4, 1.0, -0.3)).unwrap();
    assert!(difference.hand_distance_m < 1e-12);
    assert!(difference.below_distance_m < 1e-12);
}

#[test]
fn static_scale_rejects_short_spans_and_different_stop_orientations() {
    let (mut tracker, _, _) = synthetic(false);
    let mut controller = Vec::new();
    for sample in &mut tracker {
        sample.pose.position = sample.pose.position * 0.1;
        if sample.at.as_millis() % 40 == 0 {
            let mapped = transform().apply(sample.pose);
            controller.push(TimedSample {
                at: sample.at,
                pose: Pose {
                    position: mapped.position + mapped.rotation.rotate(GRIP),
                    rotation: mapped.rotation,
                },
            });
        }
    }
    let result = evaluate_overlap(&tracker, &controller, transform()).unwrap();
    assert_eq!(result.static_scale, Err(OverlapError::StopSpanTooSmall));

    // Stop positions remain valid, but their body orientations differ by 15°.
    let (mut tracker, _, _) = synthetic(false);
    let mut controller = Vec::new();
    for sample in &mut tracker {
        if sample.at >= Duration::from_secs(6) {
            let phase = ((sample.at.as_secs_f64() - 6.0) / 2.0).floor() as usize;
            sample.pose.rotation = Quat::yaw(if phase.is_multiple_of(2) {
                0.0
            } else {
                15.0_f64.to_radians()
            });
        }
        if sample.at.as_millis() % 40 == 0 {
            let mapped = transform().apply(sample.pose);
            controller.push(TimedSample {
                at: sample.at,
                pose: Pose {
                    position: mapped.position + mapped.rotation.rotate(GRIP),
                    rotation: mapped.rotation,
                },
            });
        }
    }
    let result = evaluate_overlap(&tracker, &controller, transform()).unwrap();
    assert_eq!(
        result.static_scale,
        Err(OverlapError::StopOrientationsTooDifferent)
    );
}

#[test]
fn rate_classification_requires_both_fifty_millisecond_endpoints_near_thresholds() {
    for (speed, angular_speed, expected) in [
        (0.029, 0.0, OverlapMotion::Stationary),
        (0.101, 0.0, OverlapMotion::Translation),
        (0.0, 31.0_f64.to_radians(), OverlapMotion::Rotation),
    ] {
        let pairs: Vec<_> = (0..=8)
            .map(|step| {
                let at = Duration::from_millis(step * 25);
                let position = Vec3::new(speed * at.as_secs_f64(), 0.0, 0.0);
                Pair {
                    at,
                    tracker: Pose {
                        position,
                        rotation: Quat::yaw(angular_speed * at.as_secs_f64()),
                    },
                    controller: position,
                }
            })
            .collect();
        let measured = rates(&pairs);
        let (kinds, _) = classify(&pairs, &measured);
        // A one-sided difference would classify these constant-rate boundary
        // samples too, changing counts at the stationary/translation thresholds.
        for index in [0, 1, 7, 8] {
            assert!(measured[index].is_none());
            assert_eq!(kinds[index], OverlapMotion::Other);
        }
        assert!(measured[2].is_some());
        assert!(measured[6].is_some());
        assert_eq!(kinds[4], expected);
    }
}

#[test]
fn an_accelerating_boundary_sample_does_not_cross_the_translation_threshold_from_clamping() {
    let pairs: Vec<_> = (0..=50)
        .map(|step| {
            let at = Duration::from_millis(step * 20);
            let position = Vec3::new(2.0 * at.as_secs_f64().powi(2), 0.0, 0.0);
            Pair {
                at,
                tracker: Pose {
                    position,
                    rotation: Quat::IDENTITY,
                },
                controller: position,
            }
        })
        .collect();
    let measured = rates(&pairs);
    let (kinds, _) = classify(&pairs, &measured);
    // At 20 ms the missing -30 ms endpoint cannot be replaced with time zero:
    // that one-sided span reports about 0.14 m/s, above the translation cutoff.
    // The analytic symmetric rate would be 0.08 m/s, below that cutoff.
    let one_sided_width = (pairs[1].at + GAP - pairs[0].at).as_secs_f64();
    assert!(2.0 * one_sided_width.powi(2) / one_sided_width > 0.10);
    assert!(4.0 * pairs[1].at.as_secs_f64() < 0.10);
    assert!(measured[1].is_none());
    assert_eq!(kinds[1], OverlapMotion::Other);
    assert!((measured[3].unwrap().tracker_speed - 0.24).abs() < 1e-12);
}
