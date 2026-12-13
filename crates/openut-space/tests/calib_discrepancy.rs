use std::f64::consts::PI;
use std::time::Duration;

use openut_space::calib::{
    OverlapTransform, PredictionSample, TimeSearch, TimeSearchReason, TimedSample,
    estimate_grip_timing, estimate_vr_timing, prediction_errors, residual_diagnostics,
};
use openut_space::{AxisMap, Calibration, Pose, Quat, Vec3};

const GRIP: Vec3 = Vec3::new(0.13, 0.0, 0.0);

fn identity(offset_ms: i32) -> OverlapTransform {
    OverlapTransform {
        axis_map: AxisMap::IDENTITY,
        calibration: Calibration::IDENTITY,
        position_offset_ms: offset_ms,
    }
}

fn roll(angle: f64) -> Quat {
    Quat::new((angle * 0.5).cos(), 0.0, 0.0, (angle * 0.5).sin())
}

fn pitch(angle: f64) -> Quat {
    Quat::new((angle * 0.5).cos(), (angle * 0.5).sin(), 0.0, 0.0)
}

fn motion(t: f64) -> Pose {
    Pose {
        position: Vec3::new(
            0.2 * (1.7 * t).sin(),
            0.12 * (0.8 * t).sin(),
            0.1 * (2.4 * t).cos(),
        ),
        rotation: Quat::yaw(1.1 * (3.1 * t).sin()) * pitch(0.8 * (2.3 * t).sin()),
    }
}

fn held_motion(t: f64, translation: bool) -> Pose {
    if t < 3.0 {
        return Pose {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
        };
    }
    if t < 15.0 {
        let rotation = roll((PI * (t - 3.0)).sin());
        return Pose {
            position: rotation.rotate(GRIP),
            rotation,
        };
    }
    Pose {
        position: if translation {
            Vec3::new(0.2 * (PI * (t - 15.0)).sin(), 0.0, 0.0) + GRIP
        } else {
            GRIP
        },
        rotation: Quat::IDENTITY,
    }
}

fn sample(t: f64, pose: Pose) -> TimedSample {
    TimedSample {
        at: Duration::from_secs_f64(t + 1.0),
        pose,
    }
}

fn times(samples: &[TimedSample]) -> Vec<Duration> {
    samples.iter().map(|sample| sample.at).collect()
}

fn streams(duration: f64, pose: impl Fn(f64) -> Pose) -> (Vec<TimedSample>, Vec<TimedSample>) {
    let tracker = (0..=(duration * 125.0) as usize)
        .map(|index| {
            let t = index as f64 / 125.0;
            sample(t, pose(t))
        })
        .collect();
    let controller = (0..=(duration * 30.0) as usize)
        .map(|index| {
            let t = index as f64 / 30.0;
            let tracker = pose(t);
            sample(
                t,
                Pose {
                    position: tracker.position + tracker.rotation.rotate(GRIP),
                    rotation: tracker.rotation,
                },
            )
        })
        .collect();
    (tracker, controller)
}

fn noise(index: usize) -> f64 {
    // Independent deterministic uniform variates with unit variance.
    let mut state = (index as u64 + 1)
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    state ^= state >> 21;
    state = state.wrapping_mul(2_862_933_555_777_941_757);
    ((state >> 11) as f64 / (1_u64 << 53) as f64 - 0.5) * 12.0_f64.sqrt()
}

fn determined(search: TimeSearch, expected: i32) {
    let estimate = search
        .estimate
        .unwrap_or_else(|| panic!("expected {expected} ms, got {search:?}"));
    assert!((estimate.offset_ms - expected).abs() <= 1, "{estimate:?}");
    assert!(estimate.standard_error_ms <= 2.0, "{estimate:?}");
    assert!(estimate.eta >= 0.25, "{estimate:?}");
}

#[test]
fn grip_timing_separates_tracker_orientation_and_controller_position_delays_with_noise() {
    for phase in [motion as fn(f64) -> Pose, |t| held_motion(t, true)] {
        for (tracker_orientation_ms, controller_position_ms) in [(8, 0), (0, 8)] {
            let (mut tracker, mut controller) = streams(27.0, phase);
            for row in &mut tracker {
                let t = row.at.as_secs_f64() - 1.0;
                row.pose.rotation = phase(t - f64::from(tracker_orientation_ms) / 1000.0).rotation;
            }
            for (index, row) in controller.iter_mut().enumerate() {
                let t = row.at.as_secs_f64() - 1.0 - f64::from(controller_position_ms) / 1000.0;
                let pose = phase(t);
                row.pose.position = pose.position
                    + pose.rotation.rotate(GRIP)
                    + Vec3::new(
                        noise(index) * 0.001,
                        noise(index + 1_000) * 0.001,
                        noise(index + 2_000) * 0.001,
                    );
            }
            let result = estimate_grip_timing(
                &tracker,
                &controller,
                identity(controller_position_ms),
                &times(&controller),
            );
            let expected_l = controller_position_ms - tracker_orientation_ms;
            determined(result, expected_l);
            let l = result.estimate.unwrap().offset_ms;
            let delta_o = -tracker_orientation_ms;
            assert!((controller_position_ms - l - tracker_orientation_ms).abs() <= 1);
            assert!((l - delta_o - controller_position_ms).abs() <= 1);
        }
    }
}

#[test]
fn grip_timing_rejects_insufficient_rotation_absorbed_uniform_rotation_and_search_edges() {
    let (tracker, controller) = streams(8.0, |t| Pose {
        position: Vec3::new(t, 0.0, 0.0),
        rotation: Quat::IDENTITY,
    });
    assert_eq!(
        estimate_grip_timing(&tracker, &controller, identity(0), &times(&controller)).reason,
        Some(TimeSearchReason::InsufficientRotation)
    );
    for amplitude in [0.0, 0.001] {
        let (tracker, mut controller) = streams(6.0, |t| Pose {
            position: Vec3::ZERO,
            rotation: Quat::yaw(PI * t),
        });
        for (index, row) in controller.iter_mut().enumerate() {
            row.pose.position = row.pose.position + Vec3::new(amplitude * noise(index), 0.0, 0.0);
        }
        let result = estimate_grip_timing(&tracker, &controller, identity(0), &times(&controller));
        assert_eq!(
            result.reason,
            Some(TimeSearchReason::AbsorbedByGrip),
            "{result:?}"
        );
        assert!(result.estimate.is_none());
        assert!(result.eta.unwrap() <= 0.05, "{result:?}");
    }
    let (mut tracker, controller) = streams(12.0, motion);
    for row in &mut tracker {
        row.pose.rotation = motion(row.at.as_secs_f64() - 1.018).rotation;
    }
    let result = estimate_grip_timing(&tracker, &controller, identity(0), &times(&controller));
    assert_eq!(result.reason, Some(TimeSearchReason::Edge), "{result:?}");
    assert!(result.estimate.is_none());
}

fn vr_streams(
    position_lag: f64,
    orientation_lag: f64,
    translation: bool,
) -> (Vec<TimedSample>, Vec<TimedSample>) {
    let tracker = (0..=810)
        .map(|index| {
            let t = index as f64 / 30.0;
            let mut pose = held_motion(t - position_lag, translation);
            pose.rotation = held_motion(t - orientation_lag, translation).rotation;
            sample(t, pose)
        })
        .collect();
    let controller = (0..=810)
        .map(|index| {
            let t = index as f64 / 30.0;
            let pose = held_motion(t, translation);
            sample(
                t,
                Pose {
                    position: pose.position + pose.rotation.rotate(GRIP),
                    rotation: pose.rotation,
                },
            )
        })
        .collect();
    (tracker, controller)
}

#[test]
fn vr_position_and_orientation_delays_have_independent_signs_and_reuse_the_zero_grip() {
    for (position_ms, orientation_ms) in [(10, 10), (0, 16)] {
        let (tracker, controller) = vr_streams(
            f64::from(position_ms) / 1000.0,
            f64::from(orientation_ms) / 1000.0,
            true,
        );
        let result = estimate_vr_timing(&tracker, &controller, &times(&controller), None);
        determined(result.position, position_ms);
        determined(result.orientation, orientation_ms);
        let display = estimate_vr_timing(&tracker, &controller, &times(&controller), result.grip_m);
        determined(display.position, position_ms);
        determined(display.orientation, orientation_ms);
    }
}

#[test]
fn orientation_only_motion_cannot_leak_into_vr_position_delay() {
    for lag_ms in [10, 16] {
        let (tracker, controller) = vr_streams(0.0, f64::from(lag_ms) / 1000.0, false);
        let result = estimate_vr_timing(&tracker, &controller, &times(&controller), None);
        assert_eq!(
            result.position.reason,
            Some(TimeSearchReason::InsufficientTranslation),
            "{result:?}"
        );
        assert!(result.position.estimate.is_none());
        determined(result.orientation, lag_ms);
    }
}

#[test]
fn constant_velocity_and_constant_angular_velocity_are_not_identifiable() {
    let (tracker, controller) = streams(9.0, |t| Pose {
        position: if t < 3.0 {
            Vec3::ZERO
        } else {
            Vec3::new((t - 3.0) * 0.5, 0.0, 0.0)
        },
        rotation: Quat::IDENTITY,
    });
    let selected: Vec<_> = controller
        .iter()
        .filter(|row| row.at.as_secs_f64() < 3.9 || row.at.as_secs_f64() > 4.2)
        .map(|row| row.at)
        .collect();
    let result = estimate_vr_timing(&tracker, &controller, &selected, None);
    assert_eq!(
        result.position.reason,
        Some(TimeSearchReason::AbsorbedByConstant),
        "{result:?}"
    );
    assert!(result.position.eta.unwrap() <= 0.05);
    let (tracker, controller) = streams(6.0, |t| Pose {
        position: Vec3::ZERO,
        rotation: Quat::yaw(PI * t),
    });
    let result = estimate_vr_timing(&tracker, &controller, &times(&controller), None);
    assert_eq!(
        result.orientation.reason,
        Some(TimeSearchReason::AbsorbedByConstant),
        "{result:?}"
    );
    assert!(result.orientation.eta.unwrap() <= 0.05);
    assert_eq!(
        result.position.reason,
        Some(TimeSearchReason::InsufficientStationary)
    );
}

#[test]
fn short_stationary_segment_cannot_supply_the_vr_grip() {
    let (tracker, controller) = streams(15.0, |t| {
        if t < 0.7 {
            Pose {
                position: Vec3::ZERO,
                rotation: Quat::IDENTITY,
            }
        } else {
            motion(t - 0.7)
        }
    });
    let result = estimate_vr_timing(&tracker, &controller, &times(&controller), None);
    assert_eq!(
        result.position.reason,
        Some(TimeSearchReason::InsufficientStationary)
    );
    assert!(result.grip_m.is_none());
}

#[test]
fn prediction_errors_detect_correct_prediction_and_wrong_rotation_axis() {
    let horizon_s = 0.04;
    for wrong_axis in [false, true] {
        let zero: Vec<_> = (0..=300)
            .map(|index| {
                let t = index as f64 / 30.0;
                sample(
                    t,
                    Pose {
                        position: Vec3::new(0.8 * t, 0.0, 0.0),
                        rotation: Quat::yaw(4.0 * t),
                    },
                )
            })
            .collect();
        let display: Vec<_> = zero
            .iter()
            .map(|row| PredictionSample {
                sample: TimedSample {
                    at: row.at,
                    pose: Pose {
                        position: row.pose.position + Vec3::new(0.8 * horizon_s, 0.0, 0.0),
                        rotation: if wrong_axis {
                            roll(4.0 * horizon_s) * row.pose.rotation
                        } else {
                            Quat::yaw(4.0 * horizon_s) * row.pose.rotation
                        },
                    },
                },
                horizon_s,
            })
            .collect();
        let result = prediction_errors(&zero, &display);
        assert!(result.speed_bins[1].baseline_ratio.unwrap() <= 0.05);
        let angular = result.angular_speed_bins[1].baseline_ratio.unwrap();
        assert!(
            if wrong_axis {
                angular > 1.0
            } else {
                angular <= 0.05
            },
            "{result:?}"
        );
    }
}

#[test]
fn residual_bins_keep_counts_and_suppress_sparse_medians() {
    let (tracker, controller) = streams(12.0, motion);
    let result =
        residual_diagnostics(&tracker, &controller, identity(0), &times(&controller)).unwrap();
    assert!(
        result
            .speed_bins
            .iter()
            .map(|bin| bin.sample_count)
            .sum::<usize>()
            > 300
    );
    for bin in result.speed_bins.iter().chain(&result.angular_speed_bins) {
        if bin.sample_count < 5 {
            assert!(bin.median_m.is_none());
        } else {
            assert!(bin.median_m.unwrap() < 0.0001);
        }
    }
    let mut reversed = tracker.clone();
    reversed.reverse();
    reversed.extend(tracker.iter().take(3));
    assert_eq!(
        result,
        residual_diagnostics(&reversed, &controller, identity(0), &times(&controller)).unwrap()
    );
}

#[test]
fn slow_angle_bins_reveal_world_up_tilt_after_refitting_the_grip_orientation() {
    for tilt_deg in [0.0_f64, 3.0] {
        let (tracker, mut controller) = streams(36.0, |t| Pose {
            position: Vec3::ZERO,
            rotation: Quat::yaw(t * 10.0_f64.to_radians()),
        });
        for row in &mut controller {
            row.pose.rotation = pitch(tilt_deg.to_radians()) * row.pose.rotation;
        }
        let result =
            residual_diagnostics(&tracker, &controller, identity(0), &times(&controller)).unwrap();
        assert!(
            result
                .slow_angle_bins
                .iter()
                .all(|bin| bin.sample_count >= 5)
        );
        for bin in &result.slow_angle_bins {
            let error = bin.orientation_median_rad.unwrap().to_degrees();
            assert!(
                (error - tilt_deg).abs() <= 0.3,
                "tilt={tilt_deg}, bin={bin:?}"
            );
        }
    }
}

#[test]
fn scalar_stationary_jitter_matches_white_noise_about_a_nonzero_remaining_residual() {
    // A symmetric set of held orientations prevents the grip fit from absorbing
    // a constant world translation. During each stop d is about 10 mm, so its
    // 0.5-second deviations retain the 0.5-mm one-axis white-noise amplitude.
    let mut tracker = Vec::new();
    let mut controller = Vec::new();
    for index in 0..1_800 {
        let t = index as f64 / 30.0;
        let orientation_index = index / 300;
        let rotation = Quat::yaw(orientation_index as f64 * PI / 3.0);
        let position = Vec3::new(noise(index) * 0.0005, 0.0, 0.0);
        tracker.push(sample(t, Pose { position, rotation }));
        controller.push(sample(
            t,
            Pose {
                position: rotation.rotate(GRIP) + Vec3::new(0.01, 0.0, 0.0),
                rotation,
            },
        ));
    }
    let result =
        residual_diagnostics(&tracker, &controller, identity(0), &times(&controller)).unwrap();
    let jitter_mm = result.stationary_jitter_rms_m.unwrap() * 1000.0;
    assert!((jitter_mm - 0.5).abs() <= 0.1, "{jitter_mm}");
}

#[test]
fn zero_baseline_scalar_jitter_is_the_half_normal_deviation_not_vector_rms() {
    // The specified d is a nonnegative norm. With a zero remaining residual,
    // one-axis Gaussian position noise becomes half-normal d: its deviation
    // is sigma*sqrt(1-2/pi), rather than sigma. Box-Muller supplies Gaussian
    // noise here; the moving-average subtraction reduces the value slightly.
    let mut tracker = Vec::new();
    let mut controller = Vec::new();
    for index in 0..1_800 {
        let t = index as f64 / 30.0;
        let u1 = ((noise(index * 2) / 12.0_f64.sqrt()) + 0.5).clamp(1e-10, 1.0);
        let u2 = noise(index * 2 + 1) / 12.0_f64.sqrt() + 0.5;
        let gaussian = (-2.0 * u1.ln()).sqrt() * (2.0 * PI * u2).cos();
        tracker.push(sample(
            t,
            Pose {
                position: Vec3::new(gaussian * 0.0005, 0.0, 0.0),
                rotation: Quat::IDENTITY,
            },
        ));
        controller.push(sample(
            t,
            Pose {
                position: GRIP,
                rotation: Quat::IDENTITY,
            },
        ));
    }
    let result =
        residual_diagnostics(&tracker, &controller, identity(0), &times(&controller)).unwrap();
    let jitter_mm = result.stationary_jitter_rms_m.unwrap() * 1000.0;
    let expected_mm = 0.5 * (1.0 - 2.0 / PI).sqrt();
    assert!((jitter_mm - expected_mm).abs() <= 0.05, "{jitter_mm}");
}
