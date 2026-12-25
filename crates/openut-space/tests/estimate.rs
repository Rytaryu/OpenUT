use openut_space::estimate::{
    Estimator, EventKind, Offset, Params, Phase, Reason, Reference, ReferenceId, TrackerSample,
};
use openut_space::{HeldPose, Pose, PoseHold, Quat, Vec3};

fn rx(angle: f64) -> Quat {
    let (s, c) = (angle * 0.5).sin_cos();
    Quat::new(c, s, 0.0, 0.0)
}
fn sample(t: f64, p: Vec3, q: Quat, status: i8) -> TrackerSample {
    TrackerSample {
        dev: 1,
        at_us: (t * 1e6).round() as u64,
        status,
        position: p,
        rotation: q,
        velocity: Vec3::ZERO,
        state: if status == 2 { 0 } else { 1 },
    }
}
fn reference(t: f64, p: Vec3, q: Quat) -> Reference {
    Reference {
        id: ReferenceId::Hmd,
        at_us: (t * 1e6).round() as u64,
        position: p,
        rotation: q,
        valid: true,
        worn: Some(true),
    }
}
fn body(t: f64, loss: bool) -> (TrackerSample, Reference) {
    let yaw = 0.8 * (t * 0.12).sin();
    let initial_lean = std::f64::consts::PI / 12.0 * (1.0 + (300.0f64 * 0.23).sin());
    let lean = if loss {
        let u = t - 300.0;
        if u < 15.0 {
            initial_lean + (0.5 - initial_lean) * u / 15.0
        } else if u < 35.0 {
            0.5 + (std::f64::consts::FRAC_PI_2 - 0.5) * (u - 15.0) / 20.0
        } else {
            std::f64::consts::FRAC_PI_2 * (1.0 - (u - 35.0) / 25.0)
        }
    } else {
        std::f64::consts::PI / 12.0 * (1.0 + (t * 0.23).sin())
    };
    let torso = Quat::yaw(yaw) * rx(lean);
    let head = torso * Quat::yaw(0.9 * (t * 0.31).sin()) * rx(0.65 * (t * 0.19).sin());
    let p = Vec3::new(
        0.4 * (t * 0.18).sin(),
        if loss {
            1.65 + 0.2 * (300.0f64 * 0.11).sin() - 0.95 * (lean.sin() - initial_lean.sin())
        } else {
            1.65 + 0.2 * (t * 0.11).sin()
        },
        0.3 * (t * 0.15).sin(),
    );
    let tracker =
        p + head.rotate(Vec3::new(0.0, -0.10, 0.08)) + torso.rotate(Vec3::new(0.0, -0.25, 0.10));
    (
        sample(t, tracker, torso, if loss { 4 } else { 2 }),
        reference(t, p, head),
    )
}
fn train(noise: bool) -> Estimator {
    train_with_params(noise, Params::default())
}
fn train_with(noise: bool, ridge: f64) -> Estimator {
    train_with_params(
        noise,
        Params {
            ridge,
            ..Params::default()
        },
    )
}
fn train_with_params(noise: bool, params: Params) -> Estimator {
    let mut e = Estimator::new(params).unwrap();
    e.set_calibrated(true, 0);
    e.observe_floor(0.0);
    let mut random = 1u64;
    for i in 0..3000 {
        let (mut s, r) = body(i as f64 * 0.1, false);
        if noise {
            let mut n = || {
                let mut sum = 0.0;
                for _ in 0..12 {
                    random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
                    sum += (random >> 11) as f64 / (1u64 << 53) as f64;
                }
                (sum - 6.0) * 0.01
            };
            s.position = s.position + Vec3::new(n(), n(), n());
        }
        let o = e.step(s, &[r]);
        assert_eq!(o.position, s.position);
        assert_eq!(o.state, s.state);
    }
    e
}
fn norm(a: Vec3, b: Vec3) -> f64 {
    (a - b).norm()
}

fn synthetic_loss_error(mut e: Estimator) -> f64 {
    let learned = e.pair_status(1, ReferenceId::Hmd).unwrap();
    assert!(learned.ready, "{learned:?}");
    let mut maximum: f64 = 0.0;
    let last = body(299.9, false).0.position;
    for i in 0..6001 {
        let (mut s, r) = body(300.0 + i as f64 * 0.01, true);
        let truth = s.position;
        s.position = last;
        let o = e.step(s, &[r]);
        maximum = maximum.max(norm(o.position, truth));
        assert_eq!(o.phase, Phase::Estimating);
        assert_eq!(o.state, 1);
        assert_eq!(o.velocity, Vec3::ZERO);
        assert_eq!(
            e.pair_status(1, ReferenceId::Hmd).unwrap().theta,
            learned.theta
        );
    }
    maximum
}

#[test]
fn synthetic_body_tracks_sixty_seconds_sitting_lying_and_rising() {
    for (noise, limit) in [(false, 0.02), (true, 0.03)] {
        // The acceptance path must exercise the complete production defaults,
        // so a future default change cannot silently retain a passing override.
        let e = train(noise);
        assert_eq!(e.params(), &Params::default());
        assert_eq!(e.params().ridge, 0.001);
        let maximum = synthetic_loss_error(e);
        println!("default ridge=0.001 noise={noise} maximum_error_m={maximum:.12}");
        assert!(maximum <= limit, "noise={noise}, maximum={maximum}");
    }
}

#[test]
fn ridge_comparison_preserves_the_original_design_diagnostic() {
    for (ridge, noise, limit) in [
        (0.0001, false, 0.02),
        (0.0001, true, 0.03),
        (0.01, false, 0.07),
    ] {
        let maximum = synthetic_loss_error(train_with(noise, ridge));
        println!("override ridge={ridge} noise={noise} maximum_error_m={maximum:.12}");
        assert!(
            maximum <= limit,
            "ridge={ridge}, noise={noise}, maximum={maximum}"
        );
        if ridge == 0.01 {
            assert!(
                maximum > 0.02,
                "original ridge diagnostic must expose the design conflict"
            );
        }
    }
}

#[test]
fn stationary_desk_chooses_exact_pose_hold_and_random_motion_rejects_model() {
    let mut e = Estimator::default();
    e.set_calibrated(true, 0);
    let p = Vec3::new(0.1234567, 0.8, -0.2345678);
    let mut hold = PoseHold::default();
    for i in 0..1500 {
        let t = i as f64 * 0.1;
        let r = reference(t, Vec3::new(t.sin(), 1.7, t.cos()), Quat::yaw(t));
        let s = sample(t, p, Quat::yaw(t * 0.1), 2);
        e.step(s, &[r]);
        hold.apply(
            2,
            Pose {
                position: s.position,
                rotation: s.rotation,
            },
        );
    }
    for i in 1500..2100 {
        let t = i as f64 * 0.1;
        let r = reference(t, Vec3::new(t.sin(), 1.7, t.cos()), Quat::yaw(t));
        let s = sample(t, Vec3::ZERO, Quat::yaw(t), 4);
        let o = e.step(s, &[r]);
        let HeldPose::RotationOnly(expected) = hold.apply(
            4,
            Pose {
                position: s.position,
                rotation: s.rotation,
            },
        ) else {
            panic!()
        };
        assert_eq!(o.position, expected.position);
        assert_eq!(o.phase, Phase::Holding);
    }
    let mut e = Estimator::default();
    e.set_calibrated(true, 0);
    let mut random = 23u64;
    let mut p = Vec3::new(0.0, 1.0, 0.0);
    for i in 0..3000 {
        let t = i as f64 * 0.1;
        random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
        let dx = if random & 8 == 0 { 0.2 } else { -0.2 };
        p.x = (p.x + dx).clamp(-2.0, 2.0);
        let s = sample(t, p, Quat::IDENTITY, 2);
        e.step(
            s,
            &[reference(t, Vec3::new(t.sin(), 1.7, t.cos()), Quat::yaw(t))],
        );
    }
    let p = e.pair_status(1, ReferenceId::Hmd).unwrap();
    assert!(p.score_m.unwrap() > 0.15);
    assert!(!p.ready);
}

#[test]
fn offset_branches_use_same_exact_function() {
    let p = Params::default();
    let small = Offset::new(Vec3::new(0.2, 0.0, 0.0), 0.0, &p);
    assert!(!small.fixing);
    assert!((small.value(10.0, &p).x - 0.2 * (-1.0f64).exp()).abs() < 1e-15);
    let big = Offset::new(Vec3::new(1.5, 0.0, 0.0), 0.0, &p);
    assert!(big.fixing);
    assert_eq!(big.value(0.0, &p).x, 1.5);
    assert!((big.value(0.7, &p).x - 0.8).abs() < 1e-15);
    assert_eq!(big.value(2.0, &p), Vec3::ZERO);
}

fn holding_at(p: Vec3) -> Estimator {
    let mut e = Estimator::default();
    e.step(sample(0.0, p, Quat::IDENTITY, 2), &[]);
    e.step(sample(1.0, p, Quat::IDENTITY, 4), &[]);
    e
}
#[test]
fn recovery_blends_exact_difference_even_when_measured_pose_moves() {
    for (distance, duration) in [(0.6, 0.4), (1.5, 1.0), (0.1, 0.1), (3.0, 1.0)] {
        for speed in [0.0, 1.2] {
            let mut e = holding_at(Vec3::new(distance, 1.0, 0.0));
            for i in 0..101 {
                let u = duration * i as f64 / 100.0;
                let m = Vec3::new(speed * u, 1.0, 0.0);
                let mut s = sample(2.0 + u, m, Quat::IDENTITY, 2);
                s.velocity = Vec3::new(speed, 0.0, 0.0);
                let o = e.step(s, &[]);
                let expected = Vec3::new(distance * (1.0 - u / duration).max(0.0), 0.0, 0.0);
                assert!(
                    norm(o.position - m, expected) < 1e-9,
                    "{distance} {duration} {u}: {o:?}"
                );
                assert_eq!(o.state, 0);
                if i < 100 {
                    assert_eq!(o.velocity, Vec3::ZERO);
                } else {
                    assert_eq!(o.position, s.position);
                }
            }
        }
    }
    let mut e = holding_at(Vec3::new(0.009, 1.0, 0.0));
    let s = sample(2.0, Vec3::new(0.0, 1.0, 0.0), Quat::IDENTITY, 2);
    let o = e.step(s, &[]);
    assert_eq!(o.position, s.position);
    assert_eq!(o.phase, Phase::Tracking);
}

#[test]
fn loss_during_blend_and_reference_loss_preserve_continuity() {
    let mut e = train(false);
    let (s, r) = body(300.0, true);
    e.step(s, &[r]);
    let (mut s, r) = body(300.1, true);
    s.status = 2;
    s.state = 0;
    s.position.x += 0.6;
    let o = e.step(s, &[r]);
    assert_eq!(o.phase, Phase::Blending);
    let (s, r) = body(300.2, true);
    let next = e.step(s, &[r]);
    assert_eq!(next.position, o.position);
    assert_eq!(next.phase, Phase::Estimating);
    let (s, mut r) = body(300.3, true);
    r.worn = Some(false);
    let stopped = e.step(s, &[r]);
    assert_eq!(stopped.position, next.position);
    assert_eq!(stopped.phase, Phase::Holding);
    let (s, r) = body(300.4, true);
    let resumed = e.step(s, &[r]);
    assert_eq!(resumed.position, stopped.position);
    assert!(resumed.events.iter().any(|e| e.kind == EventKind::Resume));
}

#[test]
fn freshness_boundaries_future_and_unworn_hmd_do_not_train() {
    let mut e = Estimator::default();
    e.set_calibrated(true, 0);
    for i in 0..20 {
        let t = i as f64 * 0.1;
        let s = sample(t, Vec3::ZERO, Quat::IDENTITY, 2);
        let mut r = reference(t, Vec3::ZERO, Quat::IDENTITY);
        r.worn = Some(false);
        e.step(s, &[r]);
    }
    assert!(e.pair_status(1, ReferenceId::Hmd).is_none());
    let s = sample(2.0, Vec3::ZERO, Quat::IDENTITY, 2);
    let r = reference(1.9, Vec3::ZERO, Quat::IDENTITY);
    e.step(s, &[r]);
    assert_eq!(e.pair_status(1, ReferenceId::Hmd).unwrap().samples, 1);
    let s = sample(2.1, Vec3::ZERO, Quat::IDENTITY, 2);
    let r = reference(1.999999, Vec3::ZERO, Quat::IDENTITY);
    e.step(s, &[r]);
    assert_eq!(e.pair_status(1, ReferenceId::Hmd).unwrap().samples, 1);
    let s = sample(2.2, Vec3::ZERO, Quat::IDENTITY, 2);
    let r = reference(2.21, Vec3::ZERO, Quat::IDENTITY);
    e.step(s, &[r]);
    assert_eq!(e.pair_status(1, ReferenceId::Hmd).unwrap().samples, 1);
}

#[test]
fn learning_is_separate_and_tracking_bits_are_unchanged() {
    let mut e = Estimator::default();
    e.set_calibrated(true, 0);
    for i in 0..2000 {
        let t = i as f64 * 0.008;
        let s = sample(
            t,
            Vec3::new(-0.0, t.sin(), t.cos()),
            Quat::new(0.99, 0.001, 0.002, 0.003),
            2,
        );
        let r = reference(t, Vec3::ZERO, Quat::IDENTITY);
        let before = e.pair_status(1, ReferenceId::Hmd).map(|p| p.samples);
        let o = e.prepare(s, &[r]);
        assert_eq!(o.position.x.to_bits(), s.position.x.to_bits());
        assert_eq!(o.position.y.to_bits(), s.position.y.to_bits());
        assert_eq!(o.position.z.to_bits(), s.position.z.to_bits());
        assert_eq!(o.rotation, s.rotation);
        assert_eq!(o.state, s.state);
        assert_eq!(
            e.pair_status(1, ReferenceId::Hmd).map(|p| p.samples),
            before
        );
        e.learn(s, &[r]);
    }
}

#[test]
fn reset_scopes_require_relearning_and_state3_holds() {
    for reason in [Reason::Calibration, Reason::SpaceChange, Reason::Reconnect] {
        let mut e = train(false);
        assert!(e.pair_status(1, ReferenceId::Hmd).unwrap().ready);
        e.reset_tracker(1, reason, 300_000_000);
        assert!(e.pair_status(1, ReferenceId::Hmd).is_none());
        for i in 0..610 {
            let (s, r) = body(300.0 + i as f64 * 0.1, false);
            e.step(s, &[r]);
        }
        assert!(e.pair_status(1, ReferenceId::Hmd).unwrap().ready);
    }
    let mut e = train(false);
    let (mut s, r) = body(300.0, true);
    s.status = 3;
    let o = e.step(s, &[r]);
    assert_eq!(o.phase, Phase::Holding);
    assert_eq!(o.state, 1);
    assert!(e.pair_status(1, ReferenceId::Hmd).is_none());
    assert!(o.events.iter().any(|e| e.reason == Some(Reason::State3)));
}

#[test]
fn invalid_and_backward_input_is_deterministic_without_panics() {
    let mut a = train(false);
    let mut b = a.clone();
    let mut inputs = Vec::new();
    for i in 0..100 {
        let (s, r) = body(300.0 + i as f64 * 0.01, true);
        inputs.push((s, r));
    }
    inputs[10].0.position.x = f64::NAN;
    inputs[20].0.rotation.w = f64::INFINITY;
    inputs[30].0.at_us = 0;
    inputs[40].1.position.z = f64::NEG_INFINITY;
    for (s, r) in inputs {
        assert_eq!(a.step(s, &[r]), b.step(s, &[r]));
    }
    assert_eq!(a.statistics().nonfinite, 2);
    assert_eq!(a.statistics().backwards, 1);
    assert_eq!(a.statistics().invalid_references, 1);
}

#[test]
fn named_parameters_validate_atomically() {
    let mut p = Params::default();
    let original = p.clone();
    for (name, value) in [
        ("unknown", "1"),
        ("ridge", "nan"),
        ("horizon_s", "30,3"),
        ("sample_hz", "0"),
        ("ready_pairs", "1.5"),
    ] {
        assert!(p.set(name, value).is_err());
        assert_eq!(p, original);
    }
    p.set("horizon_s", "2,20").unwrap();
    assert_eq!(p.horizon_s, [2.0, 20.0]);
    p.set("offset_tau_s", "inf").unwrap();
    assert!(p.offset_tau_s.is_infinite());
}

#[test]
fn large_start_offset_returns_at_one_metre_per_second() {
    let mut e = train(false);
    let (base, r) = body(300.0, false);
    for i in 0..76 {
        let t = 300.0 + i as f64 * 0.01;
        let mut s = base;
        s.at_us = (t * 1e6).round() as u64;
        s.position.x += 2.0 * i as f64 * 0.01;
        let mut r = r;
        r.at_us = s.at_us;
        e.step(s, &[r]);
    }
    let start = sample(300.76, base.position, base.rotation, 4);
    let mut r = r;
    r.at_us = start.at_us;
    let first = e.step(start, &[r]);
    assert!((first.position.x - (base.position.x + 1.5)).abs() < 1e-12);
    let mut previous = first.position;
    for i in 1..151 {
        let mut s = start;
        s.at_us += i * 10_000;
        r.at_us = s.at_us;
        let o = e.step(s, &[r]);
        if i < 140 {
            assert!((norm(o.position, previous) - 0.01).abs() < 0.0001);
        }
        previous = o.position;
    }
    assert!(norm(previous, base.position) < 0.05);
}

#[test]
fn unavailable_reference_switches_then_holds_and_resumes() {
    let mut e = Estimator::default();
    e.set_calibrated(true, 0);
    e.observe_floor(0.0);
    for i in 0..3000 {
        let (s, r) = body(i as f64 * 0.1, false);
        let mut left = r;
        left.id = ReferenceId::Left;
        e.step(s, &[r, left]);
    }
    let (s, r) = body(300.0, true);
    let mut left = r;
    left.id = ReferenceId::Left;
    let first = e.step(s, &[r, left]);
    assert_eq!(
        first.events.last().unwrap().reference,
        Some(ReferenceId::Hmd)
    );
    let (s, mut r) = body(300.1, true);
    left = r;
    left.id = ReferenceId::Left;
    r.valid = false;
    let switched = e.step(s, &[r, left]);
    assert_eq!(switched.position, first.position);
    assert!(
        switched
            .events
            .iter()
            .any(|e| e.kind == EventKind::Switch && e.reference == Some(ReferenceId::Left))
    );
    let (s, mut r) = body(300.2, true);
    left = r;
    left.id = ReferenceId::Left;
    r.valid = false;
    left.valid = false;
    let held = e.step(s, &[r, left]);
    assert_eq!(held.position, switched.position);
    assert_eq!(held.phase, Phase::Holding);
    let (s, r) = body(300.3, true);
    let resumed = e.step(s, &[r]);
    assert_eq!(resumed.position, held.position);
    assert!(resumed.events.iter().any(|e| e.kind == EventKind::Resume));
    e.forget_reference(ReferenceId::Hmd, s.at_us);
    assert!(e.pair_status(1, ReferenceId::Hmd).is_none());
}

#[test]
fn estimates_obey_floor_and_speed_bounds_and_report_setting() {
    let mut e = train(false);
    e.set_report_tracked(true);
    let (s, r) = body(300.0, true);
    let first = e.step(s, &[r]);
    assert_eq!(first.state, 0);
    let (mut s, mut r) = body(300.01, true);
    r.position.y = -100.0;
    s.position.y = -100.0;
    let o = e.step(s, &[r]);
    assert!(o.clamped);
    assert!(o.position.y >= -0.05);
    assert!(norm(first.position, o.position) <= 0.04 + 1e-12);
    let (s, mut r) = body(300.02, true);
    r.position.x += 100.0;
    let next = e.step(s, &[r]);
    assert!(next.clamped);
    assert!(norm(o.position, next.position) <= 0.04 + 1e-12);
}

/// The values which restore the runaway stop as it was before LE-28.
fn before_le28() -> Params {
    Params {
        runaway_rule: 3.0,
        runaway_return: 0.0,
        runaway_back_s: 0.0,
        runaway_resid_move_m: 0.0,
        ..Params::default()
    }
}
fn frozen_training(params: Params) -> (Estimator, TrackerSample, Reference) {
    let e = train_with_params(false, params);
    let (s, r) = body(300.0, false);
    (e, s, r)
}
#[test]
fn runaway_detection_is_optional_and_short_kicks_are_not_runaways() {
    for enabled in [false, true] {
        let (mut e, base, reference) = frozen_training(before_le28());
        e.set_runaway(enabled);
        let mut detected = None;
        for i in 0..151 {
            let mut s = base;
            s.at_us += i * 10_000;
            s.position.x += 2.0 * i as f64 * 0.01;
            let mut r = reference;
            r.at_us = s.at_us;
            let o = e.step(s, &[r]);
            if o.events.iter().any(|e| e.kind == EventKind::Runaway) {
                detected = Some(i);
                break;
            }
        }
        // The first 0.5-second reference-speed baseline is available at tick 50;
        // all detector conditions must then persist for 0.3 seconds.
        if enabled {
            assert!(
                detected.is_some_and(|i| (79..=81).contains(&i)),
                "{detected:?}"
            );
        } else {
            assert!(detected.is_none());
        }
    }
    let (mut e, base, reference) = frozen_training(before_le28());
    e.set_runaway(true);
    for i in 0..201 {
        let mut s = base;
        s.at_us += i * 10_000;
        if (60..80).contains(&i) {
            s.position.y += 0.6;
        }
        let mut r = reference;
        r.at_us = s.at_us;
        let o = e.step(s, &[r]);
        assert!(!o.events.iter().any(|e| e.kind == EventKind::Runaway));
    }
    let (mut e, base, reference) = frozen_training(before_le28());
    e.set_runaway(true);
    for i in 0..201 {
        let mut s = base;
        s.at_us += i * 10_000;
        s.position.x += 1.5 * i as f64 * 0.01;
        let mut r = reference;
        r.at_us = s.at_us;
        r.position.x += 1.5 * i as f64 * 0.01;
        let o = e.step(s, &[r]);
        assert!(!o.events.iter().any(|e| e.kind == EventKind::Runaway));
    }
}

fn runaway_started(params: Params) -> (Estimator, TrackerSample, Reference) {
    let (mut e, base, reference) = frozen_training(params);
    e.set_runaway(true);
    for i in 0..151 {
        let mut s = base;
        s.at_us += i * 10_000;
        s.position.x += 2.0 * i as f64 * 0.01;
        let mut r = reference;
        r.at_us = s.at_us;
        let o = e.step(s, &[r]);
        if o.phase == Phase::Runaway {
            return (e, s, r);
        }
    }
    panic!("synthetic drift was not detected")
}
#[test]
fn runaway_endings_cover_loss_recovery_and_timeout_reset() {
    let (mut e, mut s, mut r) = runaway_started(before_le28());
    s.at_us += 10_000;
    r.at_us = s.at_us;
    s.status = 4;
    let o = e.step(s, &[r]);
    assert_eq!(o.phase, Phase::Estimating);
    let (mut e, mut s, mut r) = runaway_started(before_le28());
    let base = body(300.0, false).0.position;
    let mut recovered = false;
    for _ in 0..201 {
        s.at_us += 10_000;
        r.at_us = s.at_us;
        s.position = base;
        let o = e.step(s, &[r]);
        recovered |= o.events.iter().any(|e| e.kind == EventKind::Recover);
    }
    assert!(recovered);
    let (mut e, mut s, mut r) = runaway_started(before_le28());
    let mut reset = false;
    for _ in 0..1001 {
        s.at_us += 10_000;
        r.at_us = s.at_us;
        let o = e.step(s, &[r]);
        reset |= o
            .events
            .iter()
            .any(|e| e.kind == EventKind::Reset && e.reason == Some(Reason::Outlier));
    }
    assert!(reset);
    assert!(e.pair_status(1, ReferenceId::Hmd).is_none());
}

#[test]
fn continuous_outliers_reset_but_unobserved_intervals_do_not_count() {
    // The abrupt 2 m target shift exercises the legacy continuous-outlier
    // reset, independently of the new five-second learning exclusion.
    let legacy_training = || {
        let e = train_with_params(
            false,
            Params {
                learn_guard: 0.0,
                ..Params::default()
            },
        );
        let (s, r) = body(300.0, false);
        (e, s, r)
    };
    let (mut e, mut s, mut r) = legacy_training();
    s.position.x += 2.0;
    let mut reset = false;
    for i in 0..101 {
        s.at_us = 300_000_000 + i * 100_000;
        r.at_us = s.at_us;
        let o = e.step(s, &[r]);
        reset |= o.events.iter().any(|e| e.reason == Some(Reason::Outlier));
    }
    assert!(reset);
    assert!(!e.pair_status(1, ReferenceId::Hmd).unwrap().ready);
    let (mut e, mut s, mut r) = legacy_training();
    s.position.x += 2.0;
    for i in 0..50 {
        s.at_us = 300_000_000 + i * 100_000;
        r.at_us = s.at_us;
        e.step(s, &[r]);
    }
    s.at_us = 320_000_000;
    r.at_us = s.at_us;
    r.valid = false;
    e.step(s, &[r]);
    s.at_us = 320_100_000;
    r.at_us = s.at_us;
    r.valid = true;
    let o = e.step(s, &[r]);
    assert!(!o.events.iter().any(|e| e.reason == Some(Reason::Outlier)));
    assert!(e.pair_status(1, ReferenceId::Hmd).unwrap().ready);
}

#[test]
fn distance_limit_and_source_resets_cover_dependent_pairs() {
    let mut e = Estimator::default();
    e.set_calibrated(true, 0);
    for i in 0..3000 {
        let t = i as f64 * 0.1;
        let p = Vec3::new(0.3 * (t * 0.13).sin(), 1.5 + 0.3 * (t * 0.2).sin(), 0.0);
        let s = sample(
            t,
            p + Vec3::new(0.0, 4.0 * (p.y - 1.5), 0.0),
            Quat::IDENTITY,
            2,
        );
        e.step(s, &[reference(t, p, Quat::IDENTITY)]);
    }
    assert!(e.pair_status(1, ReferenceId::Hmd).unwrap().ready);
    let rpos = Vec3::new(0.3 * (299.9f64 * 0.13).sin(), 2.5, 0.0);
    let mut any = false;
    for i in 0..1001 {
        let t = 300.0 + i as f64 * 0.01;
        let r = reference(t, rpos, Quat::IDENTITY);
        let o = e.step(sample(t, Vec3::ZERO, Quat::IDENTITY, 4), &[r]);
        any |= o.clamped;
        assert!(norm(o.position, r.position) <= 2.0 + 1e-12);
    }
    assert!(any);
    let mut e = Estimator::default();
    e.set_calibrated(true, 0);
    for i in 0..700 {
        let (s, r) = body(i as f64 * 0.1, false);
        e.step(s, &[r]);
        let mut other = s;
        other.dev = 2;
        let mut tr = reference(i as f64 * 0.1, s.position, s.rotation);
        tr.id = ReferenceId::Tracker(1);
        e.step(other, &[tr]);
    }
    assert!(e.pair_status(2, ReferenceId::Tracker(1)).is_some());
    let (mut s, r) = body(70.0, false);
    s.status = 3;
    e.step(s, &[r]);
    assert!(e.pair_status(2, ReferenceId::Tracker(1)).is_none());
    let events = e.reset_all(Reason::SpaceChange, 70_100_000);
    assert_eq!(events.len(), 2);
    assert!(e.pair_status(1, ReferenceId::Hmd).is_none());
}

#[test]
fn very_large_finite_inputs_never_create_nonfinite_estimates() {
    let mut e = train(false);
    let (s, r) = body(300.0, true);
    e.step(s, &[r]);
    let (mut s, mut r) = body(300.1, true);
    s.position = Vec3::new(f64::MAX, 0.0, 0.0);
    r.position = Vec3::new(-f64::MAX, f64::MAX, 0.0);
    let o = e.step(s, &[r]);
    assert!(
        [o.position.x, o.position.y, o.position.z]
            .into_iter()
            .all(f64::is_finite)
    );
}

#[test]
fn runaway_uses_ready_model_even_when_hold_has_the_lower_historical_score() {
    let mut e = Estimator::new(before_le28()).unwrap();
    e.set_calibrated(true, 0);
    e.set_runaway(true);
    for i in 0..1000 {
        let t = i as f64 * 0.1;
        e.step(
            sample(t, Vec3::new(0.0, 1.0, 0.0), Quat::IDENTITY, 2),
            &[reference(t, Vec3::new(0.0, 1.5, 0.0), Quat::IDENTITY)],
        );
    }
    let p = e.pair_status(1, ReferenceId::Hmd).unwrap();
    assert!(p.ready);
    assert!(p.hold_score_m.unwrap() <= p.score_m.unwrap());
    let mut found = false;
    for i in 0..100 {
        let t = 100.0 + i as f64 * 0.01;
        let o = e.step(
            sample(
                t,
                Vec3::new(2.0 * i as f64 * 0.01, 1.0, 0.0),
                Quat::IDENTITY,
                2,
            ),
            &[reference(t, Vec3::new(0.0, 1.5, 0.0), Quat::IDENTITY)],
        );
        found |= o.events.iter().any(|e| e.kind == EventKind::Runaway);
    }
    assert!(found);
}

#[test]
fn runaway_to_loss_emits_start_without_restarting_the_frozen_offset() {
    let (mut actual, mut s, mut r) = runaway_started(Params::default());
    for _ in 0..50 {
        s.at_us += 10_000;
        r.at_us = s.at_us;
        actual.step(s, &[r]);
    }
    let theta = actual.pair_status(1, ReferenceId::Hmd).unwrap().theta;
    let mut still_runaway = actual.clone();
    s.at_us += 10_000;
    r.at_us = s.at_us;
    let expected = still_runaway.step(s, &[r]);
    s.status = 4;
    let first = actual.step(s, &[r]);
    assert_eq!(first.position, expected.position);
    assert_eq!(first.phase, Phase::Estimating);
    assert_eq!(
        first
            .events
            .iter()
            .filter(|e| e.kind == EventKind::Start)
            .count(),
        1
    );
    assert_eq!(
        first.events.last().unwrap().reference,
        Some(ReferenceId::Hmd)
    );
    for _ in 0..100 {
        s.at_us += 10_000;
        r.at_us = s.at_us;
        let mut tracked = s;
        tracked.status = 2;
        let expected = still_runaway.step(tracked, &[r]);
        let got = actual.step(s, &[r]);
        assert_eq!(got.position, expected.position);
        assert!(!got.events.iter().any(|e| e.kind == EventKind::Start));
    }
    assert_eq!(
        actual.pair_status(1, ReferenceId::Hmd).unwrap().theta,
        theta
    );
}

#[test]
fn invalid_reference_counter_counts_latest_input_once_not_learning_again() {
    let mut e = Estimator::default();
    e.set_calibrated(true, 0);
    let s = sample(1.0, Vec3::ZERO, Quat::IDENTITY, 2);
    let mut older = reference(0.9, Vec3::ZERO, Quat::IDENTITY);
    older.position.x = f64::NAN;
    let current = reference(1.0, Vec3::ZERO, Quat::IDENTITY);
    e.step(s, &[older, current]);
    assert_eq!(e.statistics().invalid_references, 0);
    let mut s = s;
    s.at_us += 100_000;
    let mut bad = current;
    bad.at_us = s.at_us;
    bad.rotation.w = f64::NAN;
    e.prepare(s, &[bad]);
    assert_eq!(e.statistics().invalid_references, 1);
    e.learn(s, &[bad]);
    assert_eq!(e.statistics().invalid_references, 1);
    assert_eq!(e.statistics().nonfinite, 0);
}

#[test]
fn nontracking_statuses_restart_the_continuous_runaway_detection_interval() {
    for status in [1, 0, -1] {
        let (mut e, base, reference) = frozen_training(before_le28());
        e.set_runaway(true);
        for i in 0..100 {
            let mut s = base;
            s.at_us += i * 10_000;
            let mut r = reference;
            r.at_us = s.at_us;
            e.step(s, &[r]);
        }
        for i in 0..37 {
            let mut s = base;
            s.at_us += 1_000_000 + i * 10_000;
            s.position.x += 2.0 * i as f64 * 0.01;
            let mut r = reference;
            r.at_us = s.at_us;
            let o = e.step(s, &[r]);
            assert_eq!(o.phase, Phase::Tracking);
        }
        let mut interrupted = base;
        interrupted.at_us += 1_370_000;
        interrupted.status = status;
        interrupted.position.x += 0.72;
        let mut r = reference;
        r.at_us = interrupted.at_us;
        e.step(interrupted, &[r]);
        assert!(e.pair_status(1, ReferenceId::Hmd).unwrap().ready);
        let mut recovered = base;
        recovered.at_us += 1_400_000;
        recovered.position = interrupted.position;
        r.at_us = recovered.at_us;
        let o = e.step(recovered, &[r]);
        assert_eq!(o.phase, Phase::Tracking);
        let mut detected_ms = None;
        for i in 1..100 {
            let mut s = recovered;
            s.at_us += i * 10_000;
            s.position.x += 2.0 * i as f64 * 0.01;
            r.at_us = s.at_us;
            let o = e.step(s, &[r]);
            if o.events.iter().any(|e| e.kind == EventKind::Runaway) {
                detected_ms = Some(i * 10);
                break;
            }
        }
        assert!(
            detected_ms.is_some_and(|ms| (300..=850).contains(&ms)),
            "status={status}, detected_ms={detected_ms:?}"
        );
    }
}

#[test]
fn nontracking_statuses_restart_the_runaway_recovery_interval() {
    for status in [1, 0, -1] {
        let (mut e, mut s, mut r) = runaway_started(Params::default());
        s.position = body(300.0, false).0.position;
        for _ in 0..71 {
            s.at_us += 10_000;
            r.at_us = s.at_us;
            assert_eq!(e.step(s, &[r]).phase, Phase::Runaway);
        }
        s.at_us += 10_000;
        r.at_us = s.at_us;
        s.status = status;
        e.step(s, &[r]);
        assert!(e.pair_status(1, ReferenceId::Hmd).unwrap().ready);
        s.at_us += 10_000;
        r.at_us = s.at_us;
        s.status = 2;
        assert_eq!(e.step(s, &[r]).phase, Phase::Runaway);
        for _ in 0..99 {
            s.at_us += 10_000;
            r.at_us = s.at_us;
            assert_eq!(
                e.step(s, &[r]).phase,
                Phase::Runaway,
                "recovery timer continued through status {status}"
            );
        }
        s.at_us += 10_000;
        r.at_us = s.at_us;
        assert!(matches!(
            e.step(s, &[r]).phase,
            Phase::Blending | Phase::Tracking
        ));
    }
}
