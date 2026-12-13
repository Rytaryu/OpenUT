use super::*;

fn linear(n: u64) -> Vec<Sample> {
    (0..n)
        .map(|i| Sample {
            t_us: i * 8_000,
            state: 2,
            position: Vec3::new(i as f64 * 0.008 * 0.5, 0.0, 0.0),
            rotation: Quat::yaw(i as f64 * 0.008 * 2.0),
            velocity: Vec3::new(0.5, 0.0, 0.0),
            angular_velocity: Vec3::new(0.0, 2.0, 0.0),
        })
        .collect()
}

#[test]
fn constant_motion_matches_derivatives_and_both_prediction_horizons() {
    let result = analyze(&linear(1000), 10).unwrap();
    let m = result.overall;
    assert_eq!(m.samples, 1000);
    assert_eq!(m.position_jumps, 0);
    assert_eq!(m.orientation_jumps, 0);
    assert!(m.velocity_rms_mps.unwrap() < 1e-12);
    assert!(m.angular_velocity_rms_rps.unwrap() < 1e-12);
    assert_eq!(m.receive_interval_median_ms, Some(8.0));
    assert_eq!(m.receive_interval_p95_ms, Some(8.0));
    for prediction in m.predictions {
        assert!(prediction.position[0].samples > 900);
        assert!(prediction.position[0].ratio.unwrap() < 1e-10);
        assert!(prediction.orientation[0].ratio.unwrap() < 1e-10);
    }
}

#[test]
fn angular_inconsistency_uses_linear_movement_while_prediction_keeps_rotation_bins() {
    let mut samples = linear(1000);
    // Slow angular motion still belongs to the linear movement cohort.
    for sample in &mut samples {
        sample.rotation = Quat::yaw(sample.t_us as f64 / 1e6 * 0.2);
        sample.angular_velocity = Vec3::new(0.0, 0.3, 0.0);
    }
    let moving = analyze(&samples, 10).unwrap().overall;
    assert!((moving.angular_velocity_rms_rps.unwrap() - 0.1).abs() < 1e-12);

    // A turn in place remains eligible for angular prediction, not RMS mismatch.
    let mut samples = linear(1000);
    for sample in &mut samples {
        sample.position = Vec3::ZERO;
        sample.velocity = Vec3::ZERO;
    }
    let turning = analyze(&samples, 10).unwrap().overall;
    assert_eq!(turning.velocity_rms_mps, None);
    assert_eq!(turning.angular_velocity_rms_rps, None);
    for prediction in turning.predictions {
        assert!(prediction.orientation[0].samples > 900);
        assert!(prediction.orientation[0].ratio.unwrap() < 1e-10);
    }
}

#[test]
fn lost_invalid_duplicate_and_gapped_samples_break_motion_comparisons() {
    let mut samples = linear(400);
    samples[100].state = 3;
    samples[101].position.x += 10.0;
    samples[101].state = 4;
    samples[200].position.x = f64::NAN;
    samples[250].t_us = samples[249].t_us;
    for sample in &mut samples[300..] {
        sample.t_us += 30_000;
        sample.position.x += 4.0;
    }
    let metrics = analyze(&samples, 10).unwrap().overall;
    assert_eq!(metrics.samples, 396);
    assert_eq!(metrics.position_jumps, 0);
    assert_eq!(metrics.receive_gaps, 1);
    assert_eq!(metrics.orientation_jumps, 0);
}

#[test]
fn windows_and_invalid_windows_are_checked_without_overflow() {
    assert_eq!(analyze(&[], 0).unwrap_err(), AnalyzeError::InvalidWindow);
    assert_eq!(analyze(&[], 61).unwrap_err(), AnalyzeError::InvalidWindow);
    let mut samples = linear(20);
    samples.extend(linear(20).into_iter().map(|mut sample| {
        sample.t_us += 60_000_000;
        sample
    }));
    let result = analyze(&samples, 1).unwrap();
    assert_eq!(result.windows.len(), 2);
    assert_eq!(result.windows[0].index, 0);
    assert_eq!(result.windows[1].index, 1);
    assert_eq!(result.windows[1].start_s, 60.0);
    assert_eq!(result.overall.receive_gaps, 1);
    assert_eq!(result.overall.position_jumps, 0);
    assert_eq!(result.overall.samples, 40);
}

#[test]
fn opposite_quaternion_signs_do_not_create_orientation_noise() {
    let samples: Vec<_> = (0..600)
        .map(|i| Sample {
            t_us: i * 8_000,
            state: 2,
            position: Vec3::new(1.0, 2.0, 3.0),
            rotation: if i % 2 == 0 {
                Quat::IDENTITY
            } else {
                Quat::new(-1.0, 0.0, 0.0, 0.0)
            },
            velocity: Vec3::ZERO,
            angular_velocity: Vec3::ZERO,
        })
        .collect();
    let result = analyze(&samples, 10).unwrap().overall;
    assert!(result.stationary_samples > 500);
    assert!(result.position_jitter_rms_mm.unwrap() < 1e-9);
    assert_eq!(result.orientation_jitter_rms_deg, Some(0.0));
    assert_eq!(result.orientation_jumps, 0);
}
