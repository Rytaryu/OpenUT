//! Pre-LE-17 output fingerprints on a fixed-duration arithmetic corpus.
//!
//! Captured from commit c5a5053c676806c900c320f2bcdae45878079863.
//! Inputs use binary fractions and exact identity/half-turn rotations. Decay
//! times are huge so each exponential rounds to one; offset decay is zero.
//! Fix recovery duration so platform-specific hypot precision cannot change
//! position bits through a norm-derived blend duration. Baseline and current
//! outputs also match under both system hypot and a sqrt(x*x+y*y) substitute.
//! The fingerprints cover output float bits and every legacy event field.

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

fn corpus(method: Method, gate: Gate) -> (u64, u64, u64) {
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
fn legacy_method_and_gate_outputs_match_the_pre_le17_corpus_bits() {
    for (method, gate, name, expected) in [
        (
            Method::Joint,
            Gate::Score,
            "joint,score",
            0x19789126ab5e50b5,
        ),
        (Method::Joint, Gate::Turn, "joint,turn", 0x5ccd577e125ae7ab),
        (
            Method::Ridge,
            Gate::Score,
            "ridge,score",
            0x8ccfb75fe63290e4,
        ),
        (Method::Ridge, Gate::Turn, "ridge,turn", 0x99f61223928c83bd),
    ] {
        let (hash, estimated, ridge_events) = corpus(method, gate);
        println!(
            "LE17 baseline variant={name} fingerprint={hash:016x} estimated={estimated} ridge_events={ridge_events}"
        );
        assert!(estimated > 0);
        assert_eq!(hash, expected, "{name}: pre-LE-17 output bits changed");
        if method == Method::Ridge {
            assert!(ridge_events > 0, "the corpus must actually select ridge");
        }
    }
}
