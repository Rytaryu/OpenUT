//! Pre-LE-21 arithmetic corpus from main 1677878.
//! Captured from 1677878ac64e03aa3b2014c71d31b107be358532, then compared
//! against 483429ea2388c47620e2d62f3b99e62a87dd92e7. All eight fingerprints
//! match in both versions with system hypot and sqrt(x*x+y*y+z*z) norms.
//! Large-start repair and radial reference clamping divide by the norm; keep
//! those branches inactive in this arithmetic corpus so libc rounding does not
//! masquerade as a bit regression. The default speed limit remains enabled.
//! Default repair speeds and spatial limits are exercised by loss_runaway.rs.
//! Every outgoing float bit and event field is still checked exactly.

use openut_space::estimate::{
    EstimateOutput, Estimator, Event, EventKind, Gate, Method, Params, Phase, Reason, Reference,
    ReferenceId, TrackerSample,
};
use openut_space::{Quat, Vec3};

fn legacy_params() -> Params {
    Params {
        // LE-23 keeps this pre-change corpus at its original global 10 degrees.
        turn_torso_deg: 10.0,
        turn_foot_deg: 10.0,
        turn_undecided_deg: 10.0,
        guard_start: 0.0,
        start_m: 1e300,
        ref_max_m: 1e300,
        ridge_refs: 1.0,
        ridge_hip: 0.0,
        ridge_mu: 0.001,
        turn_ood: 0.0,
        settle_s: 0.0,
        ready_samples: 5,
        ready_pairs: 2,
        ridge_ready_samples: 5,
        ridge_solve_s: 0.1,
        horizon_s: [0.2, 0.5],
        fit_tau_s: 1e300,
        ridge_tau_s: 1e300,
        score_tau_s: 1e300,
        offset_tau_s: 0.0,
        ridge_offset_tau_s: 0.0,
        blend_min_s: 1.0,
        blend_max_s: 1.0,
        ridge_range_margin: 10.0,
        use_max_m: 10.0,
        ..Params::default()
    }
}

fn reference(id: ReferenceId, at_us: u64, position: Vec3) -> Reference {
    Reference {
        id,
        at_us,
        position,
        rotation: Quat::IDENTITY,
        valid: true,
        worn: Some(true),
    }
}

fn scene(tick: u64) -> ([TrackerSample; 3], Vec<Reference>) {
    let at_us = tick * 100_000;
    let a = ((tick % 32) as f64 - 16.0) / 64.0;
    let b = ((tick % 23) as f64 - 11.0) / 64.0;
    let positions = [
        Vec3::new(0.0, 0.875, 0.0),
        Vec3::new(-0.125, 0.125, b / 2.0),
        Vec3::new(a / 2.0 + b / 4.0, 0.125, 0.0),
    ];
    let samples = std::array::from_fn(|i| TrackerSample {
        dev: i as u32 + 1,
        at_us,
        status: 2,
        position: positions[i],
        rotation: Quat::IDENTITY,
        velocity: Vec3::new(-0.0, 0.0, -0.0),
        state: 0,
    });
    let mut refs = vec![
        reference(ReferenceId::Hmd, at_us, Vec3::new(0.0, 1.625, 0.0)),
        reference(ReferenceId::Left, at_us, Vec3::new(a, 1.25, 0.0)),
        reference(ReferenceId::Right, at_us, Vec3::new(b, 1.125, 0.0)),
    ];
    refs.extend(
        samples
            .iter()
            .map(|s| reference(ReferenceId::Tracker(s.dev), at_us, s.position)),
    );
    refs.push(reference(
        ReferenceId::Vr(77),
        at_us,
        Vec3::new(0.25, 0.5, -0.125),
    ));
    (samples, refs)
}

fn fold(hash: &mut u64, value: u64) {
    for byte in value.to_le_bytes() {
        *hash ^= u64::from(byte);
        *hash = hash.wrapping_mul(0x100000001b3);
    }
}

fn ref_code(value: Option<ReferenceId>) -> u64 {
    match value {
        None => 0,
        Some(ReferenceId::Hmd) => 1,
        Some(ReferenceId::Left) => 2,
        Some(ReferenceId::Right) => 3,
        Some(ReferenceId::Tracker(id)) => 0x100000000 | u64::from(id),
        Some(ReferenceId::Vr(id)) => 0x200000000 | u64::from(id),
        Some(ReferenceId::Ridge) => 4,
    }
}

fn fold_events(hash: &mut u64, events: &[Event]) {
    fold(hash, events.len() as u64);
    for e in events {
        fold(hash, e.at_us);
        fold(hash, u64::from(e.dev));
        fold(
            hash,
            match e.kind {
                EventKind::Start => 0,
                EventKind::Hold => 1,
                EventKind::Switch => 2,
                EventKind::Resume => 3,
                EventKind::Recover => 4,
                EventKind::Tracked => 5,
                EventKind::Runaway => 6,
                EventKind::Reset => 7,
            },
        );
        fold(hash, ref_code(e.reference));
        fold(hash, u64::from(e.score_mm.is_some()));
        fold(hash, e.score_mm.unwrap_or(0));
        fold(hash, e.offset_mm);
        fold(
            hash,
            match e.reason {
                None => 0,
                Some(Reason::Calibration) => 1,
                Some(Reason::SpaceChange) => 2,
                Some(Reason::Reconnect) => 3,
                Some(Reason::State3) => 4,
                Some(Reason::Outlier) => 5,
                Some(Reason::RefLost) => 6,
                Some(Reason::NoModel) => 7,
                Some(Reason::NotReady) => 8,
                Some(Reason::Still) => 9,
                Some(Reason::Ood) => 10,
                Some(Reason::Far) => 11,
                Some(Reason::Residual) => 12,
                Some(Reason::Agreed) => 13,
                Some(Reason::Timeout) => 14,
                Some(Reason::Runaway) => 15,
                Some(Reason::Guarded) => 16,
                Some(Reason::Return) => 17,
                Some(Reason::Continued) => 18,
                Some(Reason::Near) => 19,
            },
        );
    }
}

fn fold_output(hash: &mut u64, out: &EstimateOutput) {
    for value in [
        out.position.x,
        out.position.y,
        out.position.z,
        out.rotation.w,
        out.rotation.x,
        out.rotation.y,
        out.rotation.z,
        out.velocity.x,
        out.velocity.y,
        out.velocity.z,
    ] {
        fold(hash, value.to_bits());
    }
    fold(hash, u64::from(out.state));
    fold(
        hash,
        match out.phase {
            Phase::Tracking => 0,
            Phase::Estimating => 1,
            Phase::Holding => 2,
            Phase::Blending => 3,
            Phase::Runaway => 4,
        },
    );
    fold(hash, u64::from(out.clamped));
    fold_events(hash, &out.events);
}

fn corpus(method: Method, gate: Gate, drift: bool) -> (u64, u64, u64) {
    let mut estimator = Estimator::new(legacy_params()).unwrap();
    estimator.set_method(method);
    estimator.set_gate(gate);
    estimator.set_calibrated(true, 0);
    estimator.observe_floor(0.0);
    let mut hash = 0xcbf29ce484222325;
    let mut estimated = 0;
    let mut ridge_events = 0;
    for tick in 0..300 {
        if tick == 180 {
            fold_events(&mut hash, &estimator.disconnect_tracker(2, tick * 100_000));
        }
        if tick == 200 {
            fold_events(
                &mut hash,
                &estimator.reset_tracker(2, Reason::Reconnect, tick * 100_000),
            );
        }
        let (samples, references) = scene(tick);
        let target_lost =
            (80..120).contains(&tick) || (130..150).contains(&tick) || (240..260).contains(&tick);
        let both_lost = (130..150).contains(&tick);
        for mut sample in samples {
            if sample.dev == 2 && (180..200).contains(&tick) {
                continue;
            }
            if (sample.dev == 3 && target_lost) || (sample.dev == 2 && both_lost) {
                sample.status = 4;
                sample.state = 1;
                if tick % 20 >= 2 {
                    sample.rotation = Quat::new(0.0, 1.0, 0.0, 0.0);
                }
            }
            if sample.dev == 3 && tick == 150 {
                sample.status = 3;
            }
            if sample.dev == 3 && tick == 280 {
                sample.position.x = f64::NAN;
            }
            if sample.dev == 3 && tick == 281 {
                sample.at_us -= 200_000;
            }
            if drift && sample.dev == 3 && (60..80).contains(&tick) {
                sample.position.x += (tick - 60) as f64 / 4.0;
            }
            let refs: Vec<_> = references
                .iter()
                .copied()
                .filter(|r| {
                    if (100..115).contains(&tick) && r.id == ReferenceId::Hmd {
                        return false;
                    }
                    match r.id {
                        ReferenceId::Tracker(dev) => {
                            dev != sample.dev
                                && !(dev == 3 && target_lost)
                                && !(dev == 2 && (both_lost || (180..200).contains(&tick)))
                        }
                        _ => true,
                    }
                })
                .collect();
            let output = estimator.step(sample, &refs);
            estimated += u64::from(output.phase == Phase::Estimating);
            ridge_events += output
                .events
                .iter()
                .filter(|e| e.reference == Some(ReferenceId::Ridge))
                .count() as u64;
            fold(&mut hash, tick);
            fold(&mut hash, u64::from(sample.dev));
            fold_output(&mut hash, &output);
        }
    }
    (hash, estimated, ridge_events)
}

#[test]
fn disabled_runaway_preserves_the_pre_le21_output_bits() {
    // Captured by running this corpus on the unmodified engine at main 1677878.
    let expected = [
        1835376443423346869,
        8666989364929373348,
        6687097220700497835,
        8777424060917603827,
        10146530108000866532,
        12844787207766077196,
        11094074676065633213,
        901734575253965717,
    ];
    let mut index = 0;
    for method in [Method::Joint, Method::Ridge] {
        for gate in [Gate::Score, Gate::Turn] {
            for drift in [false, true] {
                let actual = corpus(method, gate, drift);
                assert!(
                    actual.1 > 0,
                    "{method:?}/{gate:?}/drift={drift}: no estimation exercised"
                );
                if method == Method::Ridge {
                    assert!(
                        actual.2 > 0,
                        "{gate:?}/drift={drift}: no ridge selection exercised"
                    );
                }
                assert_eq!(
                    actual.0, expected[index],
                    "{method:?}/{gate:?}/drift={drift}"
                );
                index += 1;
            }
        }
    }
}

/// Departures of tracker 3 which reach every rule and ending from before
/// LE-28. Displacements stay on one axis, and the speed limit is out of
/// reach, so that no output bit depends on the platform's `hypot`.
fn departure(tick: u64) -> (f64, i8) {
    let x = match tick {
        // Growing residual, then the timeout.
        100..160 => (tick - 100).min(10) as f64 / 8.0,
        // Growing residual, then agreement.
        260..280 => (tick - 260).min(10) as f64 / 8.0,
        // Beyond the reach of the body at once, with losses while far away.
        340..380 => 2.25 + (tick - 340) as f64 / 8.0,
        // Far away for more than ten seconds, then within reach.
        440..580 => (tick - 440).min(20) as f64 / 4.0,
        580..600 => 1.0,
        _ => 0.0,
    };
    let status = match tick {
        360..364 | 372..380 | 620..640 => 4,
        660 => 3,
        _ => 2,
    };
    (x, status)
}

fn runaway_corpus(method: Method, gate: Gate, params: Params, runaway: bool) -> (u64, Vec<Event>) {
    let mut estimator = Estimator::new(params).unwrap();
    estimator.set_method(method);
    estimator.set_gate(gate);
    estimator.set_runaway(runaway);
    estimator.set_calibrated(true, 0);
    estimator.observe_floor(0.0);
    let mut hash = 0xcbf29ce484222325;
    let mut events = Vec::new();
    for tick in 0..700 {
        let (samples, references) = scene(tick);
        let (x, status) = departure(tick);
        for mut sample in samples {
            if sample.dev == 3 {
                sample.position.x += x;
                sample.status = status;
                sample.state = u8::from(status != 2);
            }
            let refs: Vec<_> = references
                .iter()
                .copied()
                .filter(|r| match r.id {
                    ReferenceId::Tracker(dev) => dev != sample.dev && dev != 3,
                    _ => true,
                })
                .collect();
            let output = estimator.step(sample, &refs);
            fold(&mut hash, tick);
            fold(&mut hash, u64::from(sample.dev));
            fold_output(&mut hash, &output);
            events.extend(output.events);
        }
    }
    (hash, events)
}

fn runaway_params() -> Params {
    Params {
        max_speed_m_s: 1e300,
        runaway_m: 0.5,
        runaway_sigma: 0.0,
        runaway_ref_speed_m_s: 1e300,
        ..legacy_params()
    }
}

#[test]
fn runaway_stops_preserve_the_pre_le28_output_bits_with_the_named_values() {
    // Captured by running this corpus on the unmodified engine at main de76cc0.
    // The same values come out with a sqrt(x*x+y*y+z*z) norm in its place.
    let expected = [
        6320568124009518716,
        12478289989505795855,
        14075948193483049358,
        16868495531484003559,
        1391907481622896622,
        5533752120392603380,
        7802423052150544127,
        5533752120392603380,
    ];
    let mut index = 0;
    for runaway in [true, false] {
        for method in [Method::Joint, Method::Ridge] {
            for gate in [Gate::Score, Gate::Turn] {
                let params = if runaway {
                    Params {
                        runaway_rule: 3.0,
                        runaway_return: 0.0,
                        runaway_back_s: 0.0,
                        runaway_resid_move_m: 0.0,
                        ..runaway_params()
                    }
                } else {
                    // Off, the new defaults must not change a single bit.
                    runaway_params()
                };
                let (hash, events) = runaway_corpus(method, gate, params, runaway);
                let context = format!("runaway={runaway}/{method:?}/{gate:?}");
                for (kind, reason) in [
                    (EventKind::Runaway, Reason::Far),
                    (EventKind::Runaway, Reason::Residual),
                    (EventKind::Recover, Reason::Agreed),
                    (EventKind::Recover, Reason::Timeout),
                    (EventKind::Start, Reason::Runaway),
                    (EventKind::Reset, Reason::State3),
                ] {
                    assert_eq!(
                        events
                            .iter()
                            .any(|e| e.kind == kind && e.reason == Some(reason)),
                        runaway || reason == Reason::State3,
                        "{context}: {kind:?}/{reason:?}"
                    );
                }
                assert_eq!(hash, expected[index], "{context}");
                index += 1;
            }
        }
    }
}
