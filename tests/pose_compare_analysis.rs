//! Synthetic, replayable client reads. No hardware or captured room coordinates.

use openut::pose_compare::analyze::{Device, Sample, analyze};
use openut_space::{Quat, Vec3};

const TAU: f64 = std::f64::consts::TAU;

fn sample(t_us: u64, position: Vec3, velocity: Vec3) -> Sample {
    Sample {
        t_us,
        h_seconds: Some(0.05),
        connected: true,
        valid: true,
        running_ok: true,
        p0: position,
        q0: Quat::IDENTITY,
        ph: Some(position),
        qh: Some(Quat::IDENTITY),
        velocity,
        angular_velocity: Vec3::ZERO,
    }
}

fn replay(device: u32, openut: bool, milliseconds: u64, f: impl Fn(f64) -> Sample) -> Device {
    Device {
        device,
        openut,
        name_number: openut.then_some(device + 1),
        samples: (0..=milliseconds)
            .step_by(2)
            .map(|ms| {
                let mut row = f(ms as f64 / 1_000.0);
                row.t_us = ms * 1_000;
                row
            })
            .collect(),
    }
}

fn axis_rotation(degrees: f64) -> Quat {
    let axis = Vec3::new(0.6, 0.3, 0.8);
    let axis = axis * (1.0 / axis.norm());
    let (s, c) = (degrees.to_radians() * 0.5).sin_cos();
    Quat::new(c, axis.x * s, axis.y * s, axis.z * s)
}

/// Successive smooth excursions in different directions, separated by rests.
fn motion(t: f64, one_direction: bool) -> (Vec3, Vec3) {
    if t < 0.0 {
        return (Vec3::ZERO, Vec3::ZERO);
    }
    let segment = (t / 1.35).floor() as usize;
    let phase = t - segment as f64 * 1.35;
    if segment >= 8 || phase >= 1.0 {
        return (Vec3::ZERO, Vec3::ZERO);
    }
    let direction = if one_direction {
        Vec3::new(0.6, -0.3, 0.8)
    } else {
        [
            Vec3::new(0.8, 0.2, 0.3),
            Vec3::new(-0.2, 0.9, 0.15),
            Vec3::new(0.3, -0.2, 0.85),
        ][segment % 3]
    };
    let direction = direction * (1.0 / direction.norm());
    let amplitude = 0.31 + (segment % 4) as f64 * 0.045;
    (
        direction * (amplitude * (1.0 - (TAU * phase).cos()) * 0.5),
        direction * (amplitude * TAU * (TAU * phase).sin() * 0.5),
    )
}

fn pair(delay: f64, transformed: bool, one_direction: bool) -> Vec<Device> {
    let rotation = axis_rotation(10.0);
    let scale = 1.02;
    let translation = Vec3::new(0.7, -0.5, 0.9);
    let other = replay(7, false, 12_000, |t| {
        let (p, _) = motion(t, one_direction);
        sample(0, p, Vec3::ZERO)
    });
    let openut = replay(2, true, 12_000, |t| {
        let (mut p, _) = motion(t - delay, one_direction);
        if transformed {
            p = rotation.rotate(p) * scale + translation;
        }
        sample(0, p, Vec3::ZERO)
    });
    vec![openut, other]
}

#[test]
fn delayed_tilted_translated_scaled_replay_recovers_lag_and_physical_separation() {
    let plain = analyze(&pair(0.04, false, false));
    let transformed = analyze(&pair(0.04, true, false));
    assert_eq!(transformed.pairs.len(), 1);
    let pair = &transformed.pairs[0];
    assert_eq!((pair.openut_device, pair.other_device), (2, 7));
    assert!((pair.delay_0_ms.unwrap() - 40.0).abs() <= 1.0, "{pair:?}");
    assert!((pair.delay_h_ms.unwrap() - 40.0).abs() <= 1.0);
    let baseline = plain.pairs[0].separation.unwrap().rms_m;
    let actual = pair.separation.unwrap().rms_m;
    assert!(
        (actual / baseline - 1.0).abs() <= 0.02,
        "{actual} / {baseline}"
    );

    // The expected distance uses the trajectory equation and the same moving
    // union, independently of the fitted transform and analysis internals.
    let mut square = 0.0;
    let mut n = 0;
    for ms in 8..=11_992 {
        let t = ms as f64 / 1_000.0;
        let speed = |time: f64| {
            (motion(time + 0.008, false).0 - motion(time - 0.008, false).0).norm() / 0.016
        };
        if speed(t) > 0.3 || speed(t - 0.04) > 0.3 {
            square += (motion(t, false).0 - motion(t - 0.04, false).0)
                .norm()
                .powi(2);
            n += 1;
        }
    }
    let expected = (square / n as f64).sqrt();
    assert!(
        (baseline / expected - 1.0).abs() <= 0.05,
        "{baseline} / {expected}"
    );
}

#[test]
fn zero_lag_full_similarity_is_removed_but_only_numbers_are_returned() {
    let result = analyze(&pair(0.0, true, false));
    let pair = &result.pairs[0];
    let spatial = pair.spatial.unwrap();
    assert!(
        (spatial.rotation_deg.unwrap() - 10.0).abs() <= 0.1,
        "{spatial:?}"
    );
    assert!((spatial.scale - 1.0 / 1.02).abs() <= 0.002);
    assert!(spatial.residual_rms_m < 0.001);
    assert!(pair.separation.unwrap().rms_m < 0.001);
    assert!(pair.separation.unwrap().p95_m < 0.001);
}

#[test]
fn rank_one_motion_does_not_claim_a_unique_rotation_and_keeps_distance() {
    let plain = analyze(&pair(0.04, false, true));
    let transformed = analyze(&pair(0.04, true, true));
    let pair = &transformed.pairs[0];
    assert_eq!(pair.spatial.unwrap().rotation_deg, None);
    let a = pair.separation.unwrap().rms_m;
    let b = plain.pairs[0].separation.unwrap().rms_m;
    assert!((a / b - 1.0).abs() <= 0.02, "{a} / {b}");
}

#[test]
fn unrelated_spatial_noise_marks_separation_as_a_reference() {
    let mut devices = pair(0.0, false, false);
    for row in &mut devices[0].samples {
        let t = row.t_us as f64 / 1_000_000.0;
        row.p0.y += 0.02 * (TAU * 2.37 * t).sin();
        row.ph = Some(row.p0);
    }
    let result = analyze(&devices);
    assert_eq!(result.pairs.len(), 1);
    assert!(result.pairs[0].spatial.unwrap().residual_rms_m > 0.01);
    assert!(result.pairs[0].separation.unwrap().spatial_mismatch);
}

#[test]
fn half_velocity_and_angular_velocity_are_detected_without_a_partner() {
    let supplied = replay(5, true, 12_000, |t| {
        let (p, v) = motion(t, false);
        let mut row = sample(0, p, v * 0.5);
        row.q0 = Quat::yaw(2.4 * t);
        row.qh = Some(row.q0);
        row.angular_velocity = Vec3::new(0.0, 1.2, 0.0);
        row
    });
    let mut absent = supplied.clone();
    absent.device = 9;
    absent.openut = false;
    for row in &mut absent.samples {
        row.velocity = Vec3::ZERO;
        row.angular_velocity = Vec3::ZERO;
    }
    let result = analyze(&[supplied, absent]);
    assert_eq!(result.devices[0].velocity.provided, Some(true));
    assert!((result.devices[0].velocity.slope.unwrap() - 0.5).abs() < 0.02);
    assert!(result.devices[0].velocity.correlation.unwrap() > 0.99);
    assert_eq!(result.devices[1].velocity.provided, Some(false));
    assert_eq!(result.devices[0].angular_velocity_provided, Some(true));
    assert_eq!(result.devices[1].angular_velocity_provided, Some(false));
    let orphan = analyze(&[replay(5, true, 12_000, |t| {
        let (p, v) = motion(t, false);
        sample(0, p, v * 0.5)
    })]);
    assert!(orphan.pairs.is_empty());
    assert_eq!(orphan.unpaired, [5]);
    assert!(orphan.devices[0].velocity.slope.is_some());
}

#[test]
fn too_little_motion_preserves_pair_but_withholds_delay_and_space() {
    let mut devices = pair(0.04, false, false);
    for device in &mut devices {
        for row in &mut device.samples {
            row.p0 = row.p0 * 0.03;
            row.ph = Some(row.p0);
        }
    }
    let result = analyze(&devices);
    assert_eq!(result.pairs.len(), 1);
    assert!(result.pairs[0].insufficient_motion);
    assert_eq!(result.pairs[0].delay_0_ms, None);
    assert_eq!(result.pairs[0].delay_h_ms, None);
    assert_eq!(result.pairs[0].spatial, None);
    assert_eq!(result.pairs[0].separation, None);
}

#[test]
fn an_invalid_read_excludes_fifty_milliseconds_on_each_side_before_derivation() {
    let clean = replay(0, true, 4_000, |t| {
        sample(0, Vec3::new(t * 0.5, 0.0, 0.0), Vec3::ZERO)
    });
    let clean_seconds = analyze(std::slice::from_ref(&clean)).devices[0].moving_seconds;
    for kind in 0..3 {
        let mut invalid = clean.clone();
        let row = &mut invalid.samples[1_000];
        match kind {
            0 => row.connected = false,
            1 => row.valid = false,
            _ => row.running_ok = false,
        }
        row.p0 = Vec3::new(100_000.0, 0.0, 0.0);
        row.ph = Some(row.p0);
        let result = analyze(&[invalid]);
        assert!((clean_seconds - result.devices[0].moving_seconds - 0.117).abs() < 1e-9);
    }
}

#[test]
fn invalid_second_read_masks_its_neighborhood_without_erasing_valid_first_reads() {
    let clean = pair(0.0, false, false);
    let clean_result = analyze(&clean);
    let mut devices = clean;
    devices[0].samples[1_000].ph = None;
    devices[0].samples[1_000].qh = None;
    // A large neighboring predicted position must be inside the exclusion,
    // even though it is many raw reads away from the invalid observation.
    devices[0].samples[1_020].ph = Some(Vec3::new(100.0, 200.0, 300.0));
    let result = analyze(&devices);
    assert_eq!(
        result.devices[0].moving_seconds,
        clean_result.devices[0].moving_seconds
    );
    assert!(result.pairs[0].separation.unwrap().rms_m < 0.001);
    assert!(result.pairs[0].delay_h_ms.unwrap().abs() < 1.0);
}

/// Acceleration, cruising, constant deceleration, and half a second at rest.
fn stopping(t: f64, deceleration: f64) -> (f64, f64) {
    let accelerating = 0.1;
    let braking = 0.8;
    if t < 0.0 {
        (0.0, 0.0)
    } else if t < accelerating {
        (5.0 * t * t, 10.0 * t)
    } else if t < braking {
        (0.05 + t - accelerating, 1.0)
    } else {
        let d = (t - braking).min(1.0 / deceleration);
        (
            0.75 + d - deceleration * d * d * 0.5,
            (1.0 - deceleration * (t - braking)).max(0.0),
        )
    }
}

#[test]
fn overshoot_includes_deceleration_and_uses_first_pass_only_for_direction() {
    let axis = Vec3::new(2.0, 3.0, -4.0);
    let axis = axis * (1.0 / axis.norm());
    for (deceleration, first_prediction, delay, velocity, expected) in [
        (10.0, 0.0, 0.0, true, 0.0125),
        (50.0, 0.0, 0.0, true, 0.0400),
        (10.0, 0.005, 0.0, true, 0.0125),
        (10.0, 0.0, 0.04, false, 0.0),
    ] {
        let device = replay(3, true, 1_500, |t| {
            let (p, v) = stopping(t - delay, deceleration);
            let mut row = sample(
                0,
                axis * (p + v * first_prediction),
                if velocity { axis * v } else { Vec3::ZERO },
            );
            row.ph = Some(axis * (p + if velocity { v * 0.05 } else { 0.0 }));
            row
        });
        let result = analyze(&[device]);
        let overshoot = result.devices[0].overshoot.unwrap();
        assert_eq!(overshoot.count, 1);
        assert!(
            (overshoot.max_m - expected).abs() <= 0.0005,
            "a={deceleration},first={first_prediction},delay={delay}: {overshoot:?}"
        );
    }
}

#[test]
fn discrete_eight_millisecond_updates_have_a_125_hz_visible_lower_bound() {
    let device = replay(1, true, 5_000, |t| {
        sample(
            0,
            Vec3::new((t / 0.008 + 1e-9).floor() * 0.004, 0.0, 0.0),
            Vec3::ZERO,
        )
    });
    let result = analyze(&[device]);
    let changes = result.devices[0].changes;
    assert!(changes.observable);
    assert!(
        (changes.per_second.unwrap() - 125.0).abs() <= 2.0,
        "{changes:?}"
    );
    let interval = changes.interval_ms.unwrap();
    assert_eq!(
        (interval.median, interval.p95, interval.max),
        (8.0, 8.0, 8.0)
    );
}

#[test]
fn extrapolated_constant_velocity_cannot_reveal_four_or_eleven_ms_publication() {
    let devices: Vec<_> = [0.004, 0.0111]
        .into_iter()
        .enumerate()
        .map(|(i, period)| {
            replay(i as u32, i == 0, 5_000, |t| {
                let publication = (t / period).floor() * period;
                let position = Vec3::new(publication + (t - publication), 0.0, 0.0);
                sample(0, position, Vec3::new(1.0, 0.0, 0.0))
            })
        })
        .collect();
    let result = analyze(&devices);
    for device in &result.devices {
        assert!(!device.changes.observable);
        assert_eq!(device.changes.per_second, None);
        assert_eq!(device.changes.interval_ms, None);
    }
}

#[test]
fn global_highest_correlation_claims_its_devices_before_weaker_candidates() {
    let make = |index, openut, a: f64, b: f64| {
        replay(index, openut, 10_000, |t| {
            let p = 0.8 * t
                - 0.2 * a * (TAU * 0.7 * t).cos() / (TAU * 0.7)
                - 0.2 * b * (TAU * 1.3 * t).cos() / (TAU * 1.3);
            sample(0, Vec3::new(p, 0.0, 0.0), Vec3::ZERO)
        })
    };
    let devices = [
        make(0, true, 0.5, 0.866025403784),
        make(1, true, 0.0, 1.0),
        make(10, false, 1.0, 0.0),
        make(11, false, 0.0, 1.0),
    ];
    let result = analyze(&devices);
    assert_eq!(result.pairs.len(), 1, "{:?}", result.pairs);
    assert_eq!(
        (result.pairs[0].openut_device, result.pairs[0].other_device),
        (1, 11)
    );
    assert_eq!(result.unpaired, [0, 10]);
}

#[test]
fn horizons_are_unique_by_read_and_bad_predictions_do_not_enter_comparisons() {
    let mut devices = pair(0.0, false, false);
    for device in &mut devices {
        for row in &mut device.samples {
            row.h_seconds = Some(if row.t_us % 4_000 == 0 { 0.01 } else { 0.02 });
        }
    }
    let result = analyze(&devices);
    assert!((result.h_ms.unwrap().median - 10.0).abs() < 1e-9);
    for device in &mut devices {
        for row in &mut device.samples {
            row.h_seconds = Some(0.201);
        }
    }
    let result = analyze(&devices);
    assert_eq!(result.h_ms, None);
    assert_eq!(result.pairs[0].delay_h_ms, None);
    assert_eq!(result.pairs[0].separation, None);
    assert!(result.pairs[0].delay_0_ms.is_some());
}

#[test]
fn missing_nonfinite_and_out_of_order_samples_do_not_produce_nonfinite_diagnostics() {
    assert_eq!(analyze(&[]), Default::default());
    let mut empty = replay(4, true, 0, |_| sample(0, Vec3::ZERO, Vec3::ZERO));
    empty.samples.clear();
    let result = analyze(&[empty]);
    assert_eq!(result.devices[0].moving_seconds, 0.0);
    assert_eq!(result.devices[0].velocity.provided, None);
    let mut device = replay(4, true, 4_000, |t| {
        sample(0, Vec3::new(t, 0.0, 0.0), Vec3::ZERO)
    });
    device.samples.reverse();
    device.samples[1_000].p0.x = f64::NAN;
    device.samples[1_000].h_seconds = Some(f64::INFINITY);
    let result = analyze(&[device]);
    assert!(result.devices[0].moving_seconds.is_finite());
    assert!(result.h_ms.unwrap().max.is_finite());
}
