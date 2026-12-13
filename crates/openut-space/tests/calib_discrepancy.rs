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
    for angular_speed_deg_s in [180.0_f64, 360.0] {
        for amplitude in [0.0, 0.001] {
            let (tracker, mut controller) = streams(6.0, |t| Pose {
                position: Vec3::ZERO,
                rotation: Quat::yaw(angular_speed_deg_s.to_radians() * t),
            });
            for (index, row) in controller.iter_mut().enumerate() {
                row.pose.position =
                    row.pose.position + Vec3::new(amplitude * noise(index), 0.0, 0.0);
            }
            let result =
                estimate_grip_timing(&tracker, &controller, identity(0), &times(&controller));
            assert_eq!(
                result.reason,
                Some(TimeSearchReason::AbsorbedByGrip),
                "angular_speed_deg_s={angular_speed_deg_s}, noise_m={amplitude}: {result:?}"
            );
            assert!(result.estimate.is_none(), "{result:?}");
            assert!(result.eta.unwrap() <= 0.05, "{result:?}");
        }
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
    for speed_m_s in [0.5, 2.0] {
        let (tracker, controller) = streams(9.0, |t| Pose {
            position: if t < 3.0 {
                Vec3::ZERO
            } else {
                Vec3::new((t - 3.0) * speed_m_s, 0.0, 0.0)
            },
            rotation: Quat::IDENTITY,
        });
        let selected: Vec<_> = controller
            .iter()
            .filter(|row| {
                // sample() adds the shared one-second origin. Keep the initial
                // stationary grip evidence and omit the acceleration boundary.
                let t = row.at.as_secs_f64() - 1.0;
                t < 2.9 || t > 3.2
            })
            .map(|row| row.at)
            .collect();
        let result = estimate_vr_timing(&tracker, &controller, &selected, None);
        assert!(result.grip_m.is_some(), "speed_m_s={speed_m_s}: {result:?}");
        assert_eq!(
            result.position.reason,
            Some(TimeSearchReason::AbsorbedByConstant),
            "speed_m_s={speed_m_s}: {result:?}"
        );
        assert!(result.position.estimate.is_none(), "{result:?}");
        assert!(result.position.eta.unwrap() <= 0.05, "{result:?}");
    }
    for angular_speed_deg_s in [180.0_f64, 360.0] {
        let (dense_tracker, controller) = streams(6.0, |t| Pose {
            position: Vec3::ZERO,
            rotation: Quat::yaw(angular_speed_deg_s.to_radians() * t),
        });
        for tracker_rate_hz in [125, 30] {
            // Exercise both the raw mixed-rate recording and LT-4's matched
            // 30 Hz SteamVR tracker/controller streams without added noise.
            let tracker = if tracker_rate_hz == 125 {
                dense_tracker.clone()
            } else {
                controller
                    .iter()
                    .map(|row| TimedSample {
                        at: row.at,
                        pose: Pose {
                            position: Vec3::ZERO,
                            rotation: row.pose.rotation,
                        },
                    })
                    .collect()
            };
            let result = estimate_vr_timing(&tracker, &controller, &times(&controller), None);
            assert_eq!(
                result.orientation.reason,
                Some(TimeSearchReason::AbsorbedByConstant),
                "angular_speed_deg_s={angular_speed_deg_s}, tracker_rate_hz={tracker_rate_hz}: {result:?}"
            );
            assert!(result.orientation.estimate.is_none(), "{result:?}");
            assert!(result.orientation.eta.unwrap() <= 0.05, "{result:?}");
            assert_eq!(
                result.position.reason,
                Some(TimeSearchReason::InsufficientStationary),
                "{result:?}"
            );
        }
    }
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

fn binary_noise(index: usize) -> f64 {
    if noise(index) < 0.0 { -0.0005 } else { 0.0005 }
}

fn jitter_mm(
    tracker: &[TimedSample],
    controller: &[TimedSample],
    transform: OverlapTransform,
) -> f64 {
    residual_diagnostics(tracker, controller, transform, &times(controller))
        .unwrap()
        .stationary_jitter_rms_m
        .unwrap()
        * 1000.0
}

#[test]
fn stationary_vector_jitter_recovers_independent_half_mm_controller_noise() {
    // The prescribed held motion has a 13-cm grip and unit scale. Controller
    // samples enter the residual directly, without tracker interpolation.
    let (tracker, mut controller) = streams(27.0, |t| held_motion(t, true));
    for (index, row) in controller.iter_mut().enumerate() {
        row.pose.position.x += binary_noise(index);
    }
    let value = jitter_mm(&tracker, &controller, identity(0));
    assert!((value - 0.5).abs() <= 0.1, "{value}");
}

#[test]
fn stationary_vector_jitter_is_invariant_to_a_perpendicular_translation_error() {
    let (tracker, mut controller) = streams(27.0, |t| held_motion(t, true));
    for (index, row) in controller.iter_mut().enumerate() {
        row.pose.position.x += binary_noise(index);
    }
    let baseline = jitter_mm(&tracker, &controller, identity(0));
    let mut shifted = identity(0);
    shifted.calibration.translation.z += 0.02;
    let value = jitter_mm(&tracker, &controller, shifted);
    assert!(
        (value - baseline).abs() <= 0.01,
        "baseline={baseline}, shifted={value}"
    );
}

#[test]
fn interpolating_received_tracker_noise_reduces_the_measured_vector_jitter() {
    let (mut tracker, controller) = streams(27.0, |t| held_motion(t, true));
    for (index, row) in tracker.iter_mut().enumerate() {
        row.pose.position.x += binary_noise(index);
    }
    let value = jitter_mm(&tracker, &controller, identity(0));
    assert!((0.3..=0.5).contains(&value), "{value}");
}

#[test]
fn stationary_runs_shorter_than_three_tenths_of_a_second_have_no_jitter_value() {
    let (tracker, controller) = streams(5.0, |t| {
        let cycle = (t / 0.4).floor();
        let phase = t - cycle * 0.4;
        Pose {
            position: Vec3::new(cycle * 0.1 + (phase - 0.2).max(0.0) * 0.5, 0.0, 0.0),
            rotation: Quat::IDENTITY,
        }
    });
    let result =
        residual_diagnostics(&tracker, &controller, identity(0), &times(&controller)).unwrap();
    assert!(result.speed_bins[0].sample_count > 10);
    assert!(result.stationary_jitter_rms_m.is_none());
}
