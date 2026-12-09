use std::{io::Cursor, num::NonZeroU32};

use openut::{config::AngularVelocity, run::pipeline::Pipeline};
use openut_bridge::{Packet, Payload, Pose};
use openut_dongle::{
    decode::{DongleEvent, PoseSample},
    replay::Replay,
};
use openut_space::{AxisMap, BodyRotation, Calibration, Vec3};

fn pipeline(horizon: u8, extra: u8, enabled: bool) -> Pipeline {
    Pipeline::new(
        NonZeroU32::new(17).unwrap(),
        0,
        AxisMap::IDENTITY,
        BodyRotation::IDENTITY,
    )
    .with_prediction(enabled, extra)
    .with_angular_velocity(AngularVelocity::Body)
    .with_stop_horizon_ms(horizon)
}

fn event(label: char, state: i8, position: Vec3, velocity: Vec3) -> DongleEvent {
    DongleEvent::Pose {
        tracker: openut_dongle::record::TrackerLabel(label),
        sample: PoseSample {
            sequence: 0,
            buttons_raw: 0,
            position_m: [position.x as f32, position.y as f32, position.z as f32],
            rotation_wxyz: [1.0, 0.0, 0.0, 0.0],
            velocity_m_s: [velocity.x as f32, velocity.y as f32, velocity.z as f32],
            angular_velocity_rad_s: [0.1, 0.2, 0.3],
            unknown_34_35: [0; 2],
            tracking_status: state,
            tracking_flags: 0,
            extra: Vec::new(),
        },
    }
}

fn pose(packets: &[Packet]) -> Pose {
    let Payload::Pose(value) = packets.last().unwrap().payload else {
        panic!("pose packet expected")
    };
    value
}

fn apply(pipeline: &mut Pipeline, at: u64, label: char, state: i8, velocity: Vec3) -> Pose {
    pose(&pipeline.apply_event(at, at + 2_300, &event(label, state, Vec3::ZERO, velocity)))
}

fn vector(value: [f32; 3]) -> Vec3 {
    Vec3::new(
        f64::from(value[0]),
        f64::from(value[1]),
        f64::from(value[2]),
    )
}

fn direction() -> Vec3 {
    Vec3::new(2.0 / 7.0, -3.0 / 7.0, 6.0 / 7.0)
}

// Analytic M2: raised-cosine acceleration for 250 ms, then deceleration
// for 150 ms. Its exact displacement is 350 mm and peak speed 1.75 m/s.
fn m2(t: f64) -> (f64, f64) {
    let peak = 1.75;
    let pi = std::f64::consts::PI;
    if t <= 0.0 {
        (0.0, 0.0)
    } else if t < 0.25 {
        (
            peak / 2.0 * (t - 0.25 / pi * (pi * t / 0.25).sin()),
            peak / 2.0 * (1.0 - (pi * t / 0.25).cos()),
        )
    } else if t < 0.4 {
        let u = t - 0.25;
        (
            peak * 0.25 / 2.0 + peak / 2.0 * (u + 0.15 / pi * (pi * u / 0.15).sin()),
            peak / 2.0 * (1.0 + (pi * u / 0.15).cos()),
        )
    } else {
        (0.35, 0.0)
    }
}

#[test]
fn m2_stops_in_three_dimensions_reduce_overshoot_without_changing_other_wire_fields() {
    for phase in 0..8 {
        let mut original = pipeline(0, 0, true);
        let mut compensated = pipeline(25, 0, true);
        let u = direction();
        let mut before = 0.0_f64;
        let mut after = 0.0_f64;
        let mut previous_speed = 0.0;
        for tick in 0..90 {
            let at = tick * 8_000;
            let (position, speed) = m2((at as f64 - 80_000.0 - phase as f64 * 1_000.0) / 1e6);
            let input = event('A', 2, u * position, u * speed);
            let baseline = original.apply_event(at, at + 2_300, &input);
            let actual = compensated.apply_event(at, at + 2_300, &input);
            assert_eq!(actual.len(), baseline.len());
            let a = pose(&actual);
            let b = pose(&baseline);
            let mut untouched = a;
            untouched.velocity = b.velocity;
            assert_eq!(untouched, b, "phase {phase}, tick {tick}");
            if speed >= previous_speed {
                assert_eq!(a.velocity.map(f32::to_bits), b.velocity.map(f32::to_bits));
            }
            previous_speed = speed;
            before = before.max((vector(b.position) + vector(b.velocity) * 0.025).dot(u) - 0.35);
            after = after.max((vector(a.position) + vector(a.velocity) * 0.025).dot(u) - 0.35);
        }
        assert!(before > 0.003, "baseline {before}, phase {phase}");
        assert!(after < 0.0005, "compensated {after}, phase {phase}");
        assert!(compensated.take_reduced_velocity_samples() > 0);
        assert_eq!(compensated.take_reduced_velocity_samples(), 0);
    }
}

#[test]
fn reacceleration_and_cruising_do_not_reuse_earlier_deceleration() {
    for speeds in [
        vec![1.0, 0.8, 0.6, 0.5, 0.6],
        vec![1.0, 0.8, 0.6, 0.5, 0.5, 0.5, 0.5],
    ] {
        let mut baseline = pipeline(0, 0, true);
        let mut candidate = pipeline(25, 0, true);
        for p in [&mut baseline, &mut candidate] {
            apply(p, 0, 'A', 2, direction());
        }
        for (index, speed) in speeds.into_iter().enumerate() {
            let at = (index as u64 + 1) * 8_000;
            let expected = apply(&mut baseline, at, 'A', 2, direction() * speed);
            let actual = apply(&mut candidate, at, 'A', 2, direction() * speed);
            if index >= 4 {
                assert_eq!(
                    actual.velocity.map(f32::to_bits),
                    expected.velocity.map(f32::to_bits)
                );
            }
        }
    }
}

#[test]
fn the_latest_deceleration_caps_the_five_sample_estimate_and_prediction_is_added() {
    for (extra, expected) in [(0, 0.474_375), (10, 0.468_125)] {
        let mut candidate = pipeline(25, extra, true);
        apply(&mut candidate, 0, 'A', 2, direction());
        let mut last = None;
        for (index, speed) in [1.0, 0.8, 0.6, 0.5, 0.49].into_iter().enumerate() {
            last = Some(apply(
                &mut candidate,
                (index as u64 + 1) * 8_000,
                'A',
                2,
                direction() * speed,
            ));
        }
        let last = last.unwrap();
        assert!((vector(last.velocity).norm() - expected).abs() < 3e-7);
        assert_eq!(last.age_us, extra as u32 * 1_000 + 2_300);
    }
}

#[test]
fn invalid_state_velocity_clock_and_long_gaps_discard_history() {
    for reset in 0..5 {
        let mut candidate = pipeline(25, 0, true);
        apply(&mut candidate, 0, 'A', 2, direction());
        for (i, speed) in [1.0, 0.8, 0.6, 0.5].into_iter().enumerate() {
            apply(
                &mut candidate,
                (i as u64 + 1) * 8_000,
                'A',
                2,
                direction() * speed,
            );
        }
        let next = match reset {
            0 => {
                apply(&mut candidate, 40_000, 'A', 3, direction());
                assert_eq!(
                    apply(&mut candidate, 48_000, 'A', 2, direction()).velocity,
                    [0.0; 3]
                );
                56_000
            }
            1 => {
                assert_eq!(
                    apply(
                        &mut candidate,
                        40_000,
                        'A',
                        2,
                        Vec3::new(f64::NAN, 0.0, 0.0)
                    )
                    .velocity,
                    [0.0; 3]
                );
                48_000
            }
            2 => 84_000,
            3 => 32_000,
            _ => 31_000,
        };
        for (index, speed) in [0.4, 0.3].into_iter().enumerate() {
            let result = apply(
                &mut candidate,
                next + index as u64 * 8_000,
                'A',
                2,
                direction() * speed,
            );
            let raw = [
                direction().x as f32 * speed as f32,
                direction().y as f32 * speed as f32,
                direction().z as f32 * speed as f32,
            ];
            assert!(
                (vector(result.velocity) - vector(raw)).norm() < 1e-7,
                "reset {reset}, sample {index}"
            );
        }
    }
}

#[test]
fn histories_belong_to_individual_trackers_and_disabled_output_never_counts_reductions() {
    let mut candidate = pipeline(25, 0, true);
    for index in 0..8 {
        let at = index * 8_000;
        let a = apply(
            &mut candidate,
            at,
            'A',
            2,
            direction() * (1.0 - index as f64 * 0.1),
        );
        let b = apply(&mut candidate, at, 'B', 2, direction());
        if index > 0 {
            assert_eq!(
                b.velocity.map(f32::to_bits),
                [
                    direction().x as f32,
                    direction().y as f32,
                    direction().z as f32
                ]
                .map(f32::to_bits)
            );
        }
        assert!(vector(a.velocity).norm() <= 1.01);
    }
    assert!(candidate.take_reduced_velocity_samples() > 0);
    let poses_before = candidate.stats().poses;
    assert_eq!(candidate.take_reduced_velocity_samples(), 0);
    assert_eq!(candidate.stats().poses, poses_before);
    let mut disabled = pipeline(60, 50, false);
    for index in 0..8 {
        assert_eq!(
            apply(
                &mut disabled,
                index * 8_000,
                'A',
                2,
                direction() * (1.0 - index as f64 * 0.1)
            )
            .velocity,
            [0.0; 3]
        );
    }
    assert_eq!(disabled.take_reduced_velocity_samples(), 0);
}

#[test]
fn calibration_changes_reset_history_instead_of_differentiating_two_spaces() {
    let mut candidate = pipeline(25, 0, true);
    for index in 0..8 {
        apply(
            &mut candidate,
            index * 8_000,
            'A',
            2,
            direction() * (1.0 - index as f64 * 0.1),
        );
    }
    candidate.set_calibration(
        "-z+x+y".parse().unwrap(),
        Calibration::new(0.4, Vec3::new(1.0, 2.0, 3.0), 0.9),
    );
    let mut baseline = pipeline(0, 0, true);
    baseline.set_calibration(
        "-z+x+y".parse().unwrap(),
        Calibration::new(0.4, Vec3::new(1.0, 2.0, 3.0), 0.9),
    );
    apply(&mut baseline, 56_000, 'A', 2, direction());
    let actual = apply(&mut candidate, 64_000, 'A', 2, direction() * 0.2);
    let expected = apply(&mut baseline, 64_000, 'A', 2, direction() * 0.2);
    assert_eq!(actual.velocity, expected.velocity);
}

#[test]
fn saved_synthetic_reports_preserve_default_wire_bytes_and_enable_only_explicit_compensation() {
    const SAVED: &str = include_str!("fixtures/stop_overshoot/deceleration.jsonl");
    let mut replay = Replay::new(Cursor::new(SAVED)).unwrap();
    let mut implicit = pipeline(0, 0, true);
    let mut explicit = pipeline(0, 0, true).with_stop_horizon_ms(0);
    let mut candidate = pipeline(25, 0, true);
    let mut changed = 0;
    while let Some(step) = replay.read_step().unwrap() {
        if let Some(event) = step.event {
            let baseline = implicit.apply_event(step.mono_us, step.mono_us + 2_300, &event);
            assert_eq!(
                baseline,
                explicit.apply_event(step.mono_us, step.mono_us + 2_300, &event)
            );
            let compensated = candidate.apply_event(step.mono_us, step.mono_us + 2_300, &event);
            for (a, b) in compensated.iter().zip(&baseline) {
                let mut a = a.clone();
                if let (Payload::Pose(actual), Payload::Pose(expected)) =
                    (&mut a.payload, &b.payload)
                {
                    changed += usize::from(actual.velocity != expected.velocity);
                    actual.velocity = expected.velocity;
                }
                assert_eq!(&a, b);
                let wire = openut_bridge::encode(b).unwrap();
                assert_eq!(openut_bridge::decode(&wire).unwrap(), *b);
            }
        }
    }
    assert!(changed > 0);
}
