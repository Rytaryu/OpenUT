//! Synthetic trajectories with independent timing and rigid-body expectations.

use openut::pose_compare::analyze::{Device, Sample, analyze};
use openut::pose_compare::{sample::Capture, summary::format_summary};
use openut_space::{Quat, Vec3};

const TAU: f64 = std::f64::consts::TAU;

fn angle(t: f64) -> f64 {
    2.5 * t + 0.4 * (TAU * 0.7 * t).sin() + 0.25 * (TAU * 1.3 * t).sin()
}

fn angular_speed(t: f64) -> f64 {
    2.5 + 0.4 * TAU * 0.7 * (TAU * 0.7 * t).cos() + 0.25 * TAU * 1.3 * (TAU * 1.3 * t).cos()
}

fn position(t: f64, rank_one: bool) -> Vec3 {
    Vec3::new(
        0.3 * (TAU * 0.6 * t).sin(),
        if rank_one {
            0.0
        } else {
            0.2 * (TAU * 0.8 * t).sin()
        },
        if rank_one {
            0.0
        } else {
            0.25 * (TAU * 0.43 * t).cos()
        },
    )
}

fn axis_rotation(axis: Vec3, radians: f64) -> Quat {
    let axis = axis * (1.0 / axis.norm());
    let (s, c) = (radians * 0.5).sin_cos();
    Quat::new(c, axis.x * s, axis.y * s, axis.z * s)
}

#[derive(Clone, Copy)]
enum Prediction {
    Same,
    Delayed,
    CorrectAxis,
    WrongAxis,
}

fn pair(delay: f64, prediction: Prediction, rank_one: bool, short: bool) -> Vec<Device> {
    let space = axis_rotation(Vec3::new(0.6, 0.3, 0.8), 23_f64.to_radians());
    let body = axis_rotation(Vec3::new(0.2, 0.9, -0.3), 31_f64.to_radians());
    [true, false]
        .into_iter()
        .map(|openut| Device {
            device: if openut { 2 } else { 7 },
            openut,
            name_number: openut.then_some(3),
            samples: (0..=6_000)
                .step_by(2)
                .map(|ms| {
                    let t = ms as f64 / 1_000.0;
                    let rotation_time = if short { t.min(1.5) } else { t };
                    let q = Quat::yaw(angle(rotation_time - if openut { delay } else { 0.0 }));
                    let qh = if openut {
                        match prediction {
                            Prediction::Same => q,
                            Prediction::Delayed => Quat::yaw(angle(rotation_time - 0.024)),
                            Prediction::CorrectAxis => Quat::yaw(
                                angle(rotation_time - 0.024)
                                    + angular_speed(rotation_time - 0.024) * 0.024,
                            ),
                            Prediction::WrongAxis => {
                                axis_rotation(
                                    Vec3::new(1.0, 0.0, 0.0),
                                    angular_speed(rotation_time - 0.024) * 0.024,
                                ) * Quat::yaw(angle(rotation_time - 0.024))
                            }
                        }
                    } else {
                        q
                    };
                    let p = position(t, rank_one);
                    let p = if openut {
                        p
                    } else {
                        space.rotate(p) * 1.02 + Vec3::new(0.7, -0.5, 0.9)
                    };
                    let rotate = |q: Quat| {
                        let q = if openut { q } else { space * q * body };
                        // Equivalent antipodal quaternions cannot change the result.
                        if !openut && ms % 6 == 0 {
                            Quat::new(-q.w, -q.x, -q.y, -q.z)
                        } else {
                            q
                        }
                    };
                    Sample {
                        t_us: ms * 1_000,
                        h_seconds: Some(0.024),
                        connected: true,
                        valid: true,
                        running_ok: true,
                        p0: p,
                        ph: Some(p),
                        q0: rotate(q),
                        qh: Some(rotate(qh)),
                        velocity: Vec3::ZERO,
                        angular_velocity: Vec3::ZERO,
                    }
                })
                .collect(),
        })
        .collect()
}

#[test]
fn angular_delay_is_positive_for_twenty_millisecond_delayed_openut() {
    let result = analyze(&pair(0.020, Prediction::Same, false, false));
    assert_eq!(result.pairs.len(), 1);
    let rotation = &result.pairs[0].rotation;
    assert!(!rotation.insufficient_motion);
    assert!(
        (rotation.delay_0_ms.unwrap() - 20.0).abs() <= 1.0,
        "{rotation:?}"
    );
    assert!(
        (rotation.delay_h_ms.unwrap() - 20.0).abs() <= 1.0,
        "{rotation:?}"
    );
    assert!(rotation.separation.as_ref().unwrap().residual_rms_deg < 0.1);
}

#[test]
fn invalid_display_rotation_excludes_nearby_outliers_and_preserves_first_read_metrics() {
    let clean = pair(0.0, Prediction::Same, false, false);
    let baseline = analyze(&clean);
    let mut devices = clean;
    // A zero quaternion invalidates only the second read. The other prediction
    // is forty milliseconds away, within the required exclusion neighborhood.
    devices[0].samples[1_000].qh = Some(Quat::new(0.0, 0.0, 0.0, 0.0));
    devices[0].samples[1_020].qh = Some(Quat::yaw(2.0));
    let result = analyze(&devices);
    assert_eq!(
        result.devices[0].moving_seconds,
        baseline.devices[0].moving_seconds
    );
    assert_eq!(
        result.pairs[0].rotation.delay_0_ms,
        baseline.pairs[0].rotation.delay_0_ms
    );
    let rotation = &result.pairs[0].rotation;
    assert!(rotation.delay_h_ms.unwrap().abs() < 1.0, "{rotation:?}");
    let separation = rotation.separation.unwrap();
    assert!(separation.rms_deg < 0.001, "{separation:?}");
    assert!(separation.residual_rms_deg < 0.001, "{separation:?}");
}

#[test]
fn space_and_body_rotation_are_removed_and_display_delay_matches_physical_angles() {
    let zero = analyze(&pair(0.0, Prediction::Same, false, false));
    let fitted = zero.pairs[0].rotation.separation.unwrap();
    assert!(fitted.rms_deg < 0.1, "{fitted:?}");
    assert!(fitted.residual_rms_deg < 0.1, "{fitted:?}");
    assert!((zero.pairs[0].spatial.unwrap().rotation_deg.unwrap() - 23.0).abs() < 0.1);
    let delayed = analyze(&pair(0.0, Prediction::Delayed, false, false));
    let rotation = &delayed.pairs[0].rotation;
    assert!(
        (rotation.delay_h_ms.unwrap() - 24.0).abs() <= 1.0,
        "{rotation:?}"
    );
    let mut square = 0.0;
    let mut count = 0;
    for ms in 8..=5_992 {
        let t = ms as f64 / 1_000.0;
        let fd = (angle(t + 0.008) - angle(t - 0.008)).abs() / 0.016;
        if fd > 1.0 {
            let angle = (angle(t) - angle(t - 0.024)).abs().to_degrees();
            square += angle * angle;
            count += 1;
        }
    }
    let expected = (square / count as f64).sqrt();
    let measured = rotation.separation.as_ref().unwrap().rms_deg;
    assert!(
        (measured - expected).abs() < 0.01,
        "{measured} vs {expected}"
    );
}

#[test]
fn predicting_about_the_correct_axis_improves_the_delay_and_wrong_axis_worsens_it() {
    let rms = |prediction| {
        analyze(&pair(0.0, prediction, false, false)).pairs[0]
            .rotation
            .separation
            .unwrap()
            .rms_deg
    };
    let absent = rms(Prediction::Delayed);
    let correct = rms(Prediction::CorrectAxis);
    let wrong = rms(Prediction::WrongAxis);
    assert!(correct < absent * 0.3, "{correct} vs absent {absent}");
    assert!(wrong > absent * 1.1, "{wrong} vs absent {absent}");
}

fn summary(analysis: &openut::pose_compare::analyze::Analysis) -> String {
    format_summary(
        &Capture {
            seconds: 6,
            reads: 3_001,
            long_gaps: 0,
            display: None,
            horizons_s: Vec::new(),
            rows: Vec::new(),
        },
        analysis,
    )
}

#[test]
fn short_rotation_and_rank_one_space_have_the_documented_unavailable_messages() {
    let short = analyze(&pair(0.0, Prediction::Same, false, true));
    assert!(short.pairs[0].rotation.insufficient_motion);
    assert!(short.pairs[0].rotation.separation.is_none());
    let text = summary(&short);
    assert!(text.contains("向きの遅れ　回す動きが足りない"));
    assert!(!text.contains("回しているあいだの向きの離れ方"));
    let rank_one = analyze(&pair(0.0, Prediction::Same, true, false));
    assert!(rank_one.pairs[0].rotation.spatial_rotation_unavailable);
    assert!(rank_one.pairs[0].rotation.separation.is_none());
    assert!(summary(&rank_one).contains("向きは合わせられない（動きが1方向だけ）"));
}

fn stop_motion(t: f64) -> (f64, f64) {
    if t < 0.5 {
        (0.0, 0.0)
    } else if t < 0.8 {
        (t - 0.5, 1.0)
    } else {
        let d = (t - 0.8).min(0.2);
        (0.3 + d - 2.5 * d * d, (1.0 - 5.0 * (t - 0.8)).max(0.0))
    }
}

fn noise(t: f64) -> f64 {
    if t < 1.0 {
        0.0
    } else {
        0.0005 * (TAU * 10.0 * t).sin() + 0.0003 * (TAU * 23.1 * t + 0.3).sin()
    }
}

fn noisy_stop(predicted: bool) -> Device {
    Device {
        device: 3,
        openut: true,
        name_number: Some(1),
        samples: (0..=2_000)
            .step_by(2)
            .map(|ms| {
                let t = ms as f64 / 1_000.0;
                let (p, v) = stop_motion(t);
                Sample {
                    t_us: ms * 1_000,
                    h_seconds: Some(0.05),
                    connected: true,
                    valid: true,
                    running_ok: true,
                    p0: Vec3::new(p + noise(t), 0.0, 0.0),
                    q0: Quat::IDENTITY,
                    ph: predicted.then_some(Vec3::new(p + v * 0.05 + noise(t), 0.0, 0.0)),
                    qh: predicted.then_some(Quat::IDENTITY),
                    velocity: Vec3::ZERO,
                    angular_velocity: Vec3::ZERO,
                }
            })
            .collect(),
    }
}

#[test]
fn smoothed_stop_detection_counts_hand_tremor_and_measures_deceleration_overshoot() {
    // Independently apply the former 8 ms / 300 ms stop test to the signal.
    let position = |ms: usize| stop_motion(ms as f64 / 1_000.0).0 + noise(ms as f64 / 1_000.0);
    let speed = |ms: usize| (position(ms + 8) - position(ms - 8)).abs() / 0.016;
    let mut old_stops = 0;
    let mut i = 8;
    while i <= 1_992 {
        if speed(i) >= 0.05 {
            i += 1;
            continue;
        }
        let start = i;
        while i <= 1_992 && speed(i) < 0.05 {
            i += 1;
        }
        if i - start >= 300 && start >= 300 && (start - 300..=start).any(|j| speed(j.max(8)) >= 0.5)
        {
            old_stops += 1;
        }
    }
    assert_eq!(old_stops, 0);
    let result = analyze(&[noisy_stop(true)]);
    let device = &result.devices[0];
    assert!(device.stop_candidates.stationary >= 1);
    assert_eq!(device.stop_candidates.fast_approach, 1);
    assert_eq!(device.stop_candidates.complete, 1);
    let overshoot = device.overshoot.unwrap();
    assert_eq!(overshoot.count, 1);
    let expected = 5.0 * 0.05 * 0.05 / 2.0;
    assert!((overshoot.max_m - expected).abs() < 0.0005, "{overshoot:?}");
}

#[test]
fn rejected_stops_report_the_stage_that_could_not_be_evaluated() {
    let mut continuous = noisy_stop(true);
    for sample in &mut continuous.samples {
        sample.p0 = Vec3::new(sample.t_us as f64 / 1_000_000.0, 0.0, 0.0);
        sample.ph = Some(sample.p0 + Vec3::new(0.05, 0.0, 0.0));
    }
    let no_stops = analyze(&[continuous]);
    assert!(no_stops.devices[0].overshoot.is_none());
    assert_eq!(no_stops.devices[0].stop_candidates, Default::default());
    assert!(
        summary(&no_stops).contains("静止 0 回、うち速い近づき 0 回、うち値と向きがそろった 0 回")
    );

    let result = analyze(&[noisy_stop(false)]);
    assert!(result.devices[0].overshoot.is_none());
    assert_eq!(result.devices[0].stop_candidates.fast_approach, 1);
    assert_eq!(result.devices[0].stop_candidates.complete, 0);
    let text = summary(&result);
    assert!(text.contains("静止 "));
    assert!(text.contains("うち速い近づき 1 回"));
    assert!(text.contains("うち値と向きがそろった 0 回"));
}
