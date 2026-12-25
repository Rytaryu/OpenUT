//! LE-21 synthetic replay: the unchanged analytic three-tracker leg fixture.
//! Tests of behavior which LE-28 changed name the earlier values explicitly;
//! LE-28 itself is covered by src/estimate/runaway_tests.rs.
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use openut_space::estimate::{
    EstimateOutput, Estimator, EventKind, Gate, Method, Params, Phase, Reason, Reference,
    ReferenceId, TrackerSample,
};
use openut_space::{Quat, Vec3};

#[path = "common/loss_ridge_body.rs"]
mod leg;

const START: u64 = 660_000_000;
const STEP: u64 = 10_000;
const TARGET: u32 = leg::LEFT_ANKLE;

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

fn trained_for(rule: u8, guard_start: bool) -> Estimator {
    trained_with(rule, guard_start, false)
}

fn trained_with(rule: u8, guard_start: bool, legacy: bool) -> Estimator {
    type Trained = BTreeMap<(u8, bool, bool), Estimator>;
    static BASE: OnceLock<Mutex<Trained>> = OnceLock::new();
    BASE.get_or_init(Mutex::default)
        .lock()
        .unwrap()
        .entry((rule, guard_start, legacy))
        .or_insert_with(|| {
            let mut engine = Estimator::new(Params {
                runaway_rule: f64::from(rule),
                guard_start: f64::from(guard_start),
                ..if legacy {
                    before_le28()
                } else {
                    Params::default()
                }
            })
            .unwrap();
            engine.set_method(Method::Ridge);
            engine.set_gate(Gate::Turn);
            engine.set_report_tracked(true);
            engine.set_calibrated(true, 0);
            engine.observe_floor(0.0);
            for tick in 0..6000 {
                let scene = leg::body(20_000_000 + tick * 100_000);
                for sample in scene.samples {
                    engine.step(sample, &scene.references_for(sample.dev, &[]));
                }
            }
            assert_eq!(engine.parts_status().left, Some(TARGET));
            engine
        })
        .clone()
}

fn frozen(at: u64, displacement: Vec3, status: i8) -> (TrackerSample, Vec<Reference>) {
    let mut scene = leg::body(START);
    for sample in &mut scene.samples {
        sample.at_us = at;
    }
    for reference in &mut scene.references {
        reference.at_us = at;
    }
    let mut sample = scene.samples[1];
    sample.position = sample.position + displacement;
    sample.status = status;
    sample.state = u8::from(status != 2);
    (sample, scene.references_for(TARGET, &[]))
}

fn configured(rule: &str) -> Estimator {
    let mut engine = trained_for(rule.parse().unwrap(), true);
    engine.set_runaway(true);
    engine
}

fn configured_before_le28(rule: &str) -> Estimator {
    let mut engine = trained_with(rule.parse().unwrap(), true, true);
    engine.set_runaway(true);
    engine
}

fn has(output: &EstimateOutput, kind: EventKind, reason: Reason) -> bool {
    output
        .events
        .iter()
        .any(|event| event.kind == kind && event.reason == Some(reason))
}

fn accelerated(
    engine: &mut Estimator,
    seconds: f64,
) -> Vec<(TrackerSample, Vec<Reference>, EstimateOutput)> {
    (0..=(seconds * 100.0) as u64)
        .map(|tick| {
            let t = tick as f64 * 0.01;
            let (sample, references) =
                frozen(START + tick * STEP, Vec3::new(0.65 * t * t, 0.0, 0.0), 2);
            let output = engine.step(sample, &references);
            (sample, references, output)
        })
        .collect()
}

#[test]
fn horizontal_far_detection_reaches_the_reference_limit_and_repairs_at_the_specified_speed() {
    let mut engine = configured("1");
    let rows = accelerated(&mut engine, 4.0);
    let index = rows
        .iter()
        .position(|(_, _, output)| has(output, EventKind::Runaway, Reason::Far))
        .unwrap();
    let detected = &rows[index];
    assert_eq!(
        detected
            .2
            .events
            .iter()
            .find(|e| e.kind == EventKind::Runaway)
            .unwrap()
            .reference,
        Some(ReferenceId::Ridge)
    );
    let hmd = detected
        .1
        .iter()
        .find(|r| r.id == ReferenceId::Hmd)
        .unwrap();
    assert!((detected.0.position - hmd.position).norm() > 2.5);
    for (_, refs, output) in &rows {
        let hmd = refs.iter().find(|r| r.id == ReferenceId::Hmd).unwrap();
        assert!((output.position - hmd.position).norm() <= 2.5 + 1e-9);
    }
    // Frozen references/rotation have a fixed learned position. Two seconds
    // later the offset is fully repaired; compare against that same prediction.
    let settled = rows.last().unwrap().2.position;
    assert!(
        !rows.last().unwrap().2.clamped,
        "the settled output is the model prediction, without an active clamp"
    );
    let reference_limit_us = rows[index..]
        .iter()
        .find(|(_, refs, output)| {
            let hmd = refs.iter().find(|r| r.id == ReferenceId::Hmd).unwrap();
            (output.position - hmd.position).norm() <= engine.params().ref_max_m + 1e-9
        })
        .map(|(sample, _, _)| sample.at_us - detected.0.at_us);
    assert!(reference_limit_us.is_some_and(|us| us <= 200_000));
    let offset_mm = detected
        .2
        .events
        .iter()
        .find(|e| e.kind == EventKind::Runaway)
        .unwrap()
        .offset_mm;
    let settle_deadline_s =
        (offset_mm as f64 / 1000.0 - 0.1).max(0.0) / engine.params().fix_speed_m_s + 0.1;
    let settle_us = rows[index..]
        .iter()
        .find(|(_, _, out)| (out.position - settled).norm() <= 0.1)
        .map(|(sample, _, _)| sample.at_us - detected.0.at_us);
    println!(
        "far start={} offset_mm={} settled_us={settle_us:?} error_at_1_5s={}",
        detected.0.at_us - START,
        detected
            .2
            .events
            .iter()
            .find(|e| e.kind == EventKind::Runaway)
            .unwrap()
            .offset_mm,
        (rows[index + 150].2.position - settled).norm()
    );
    // Design answer #1141 replaces the fixed 1.5s deadline with the
    // recorded starting offset and the unchanged §5.8 repair speed.
    assert!(settle_us.is_some_and(|us| us as f64 / 1e6 <= settle_deadline_s));
    println!(
        "far reference_limit_us={reference_limit_us:?} settle_deadline_s={settle_deadline_s:.6}"
    );
    // Retain the measured counterexample to the superseded fixed deadline.
    assert!((rows[index + 150].2.position - settled).norm() > 0.4);
    assert!((detected.2.position - detected.0.position).norm() > 0.01);
    assert!(engine.runaway_active(TARGET));
}

#[test]
fn residual_detection_prefers_ridge_then_joint_and_ignores_a_moving_reference() {
    for method in [Method::Ridge, Method::Joint] {
        let mut engine = configured_before_le28("2");
        engine.set_method(method);
        let rows = accelerated(&mut engine, 3.0);
        let event = rows
            .iter()
            .flat_map(|(_, _, out)| &out.events)
            .find(|e| e.kind == EventKind::Runaway)
            .unwrap();
        assert_eq!(event.reason, Some(Reason::Residual));
        assert!(
            event.offset_mm <= 1000,
            "{method:?}: {} mm",
            event.offset_mm
        );
        assert_eq!(
            event.reference == Some(ReferenceId::Ridge),
            method == Method::Ridge
        );
    }
    let mut engine = configured_before_le28("2");
    let mut seen = false;
    for tick in 0..1600 {
        let t = tick as f64 * 0.01;
        let (sample, refs) = frozen(START + tick * STEP, Vec3::new(0.2 * t, 0.0, 0.0), 2);
        seen |= has(
            &engine.step(sample, &refs),
            EventKind::Runaway,
            Reason::Residual,
        );
    }
    assert!(seen, "slow drift must be detected by the residual rule");
    let mut engine = configured_before_le28("2");
    for tick in 0..500 {
        let t = tick as f64 * 0.01;
        let (mut sample, mut refs) =
            frozen(START + tick * STEP, Vec3::new(0.65 * t * t, 0.0, 0.0), 2);
        sample.position.z += t;
        for reference in &mut refs {
            reference.position.z += t;
        }
        assert!(
            !engine
                .step(sample, &refs)
                .events
                .iter()
                .any(|e| e.kind == EventKind::Runaway)
        );
    }
}

#[test]
fn hmd_motion_alone_never_stops_a_stationary_tracker_but_learning_still_excludes_it() {
    for jump in [false, true] {
        let mut engine = configured("1");
        for tick in 0..501 {
            let (sample, mut refs) = frozen(START + tick * STEP, Vec3::ZERO, 2);
            let distance = if jump {
                if tick == 0 { 0.0 } else { 3.0 }
            } else {
                tick as f64 * 0.006
            };
            refs.iter_mut()
                .find(|r| r.id == ReferenceId::Hmd)
                .unwrap()
                .position
                .x += distance;
            let out = engine.step(sample, &refs);
            assert!(!out.events.iter().any(|e| e.kind == EventKind::Runaway));
            assert_eq!(out.position, sample.position);
        }
        assert!(engine.learning_guard_statistics(TARGET).hmd > 0);
    }
}

#[test]
fn runaway_to_loss_keeps_the_offset_and_does_not_wait_for_a_turn() {
    let mut engine = configured_before_le28("1");
    let rows = accelerated(&mut engine, 2.5);
    let previous = rows.last().unwrap().2.position;
    let (sample, refs) = frozen(START + 2_510_000, Vec3::new(4.0, 0.0, 0.0), 4);
    let out = engine.step(sample, &refs);
    assert!(has(&out, EventKind::Start, Reason::Runaway));
    assert!(!has(&out, EventKind::Hold, Reason::Still));
    assert!((out.position - previous).norm() <= 4.0 * 0.01 + 1e-9);
    assert!(!engine.runaway_active(TARGET));
    let (sample, refs) = frozen(START + 2_520_000, Vec3::ZERO, 2);
    let out = engine.step(sample, &refs);
    assert!(matches!(out.phase, Phase::Blending | Phase::Tracking));
}

#[test]
fn far_positions_never_timeout_but_nearby_model_disagreement_does() {
    let mut engine = configured_before_le28("1");
    accelerated(&mut engine, 2.5);
    for tick in 251..2251 {
        let (sample, refs) = frozen(START + tick * STEP, Vec3::new(5.0, 0.0, 0.0), 2);
        let out = engine.step(sample, &refs);
        assert!(engine.runaway_active(TARGET));
        assert!(!out.events.iter().any(|e| e.kind == EventKind::Recover));
        assert!((out.position - sample.position).norm() > 1.0);
    }
    let (sample, refs) = frozen(START + 22_510_000, Vec3::new(0.8, 0.0, 0.0), 2);
    let out = engine.step(sample, &refs);
    assert!(has(&out, EventKind::Recover, Reason::Timeout));
    assert!(has(&out, EventKind::Reset, Reason::Outlier));
    assert!(engine.ridge_status(TARGET).is_none());
    assert!(
        engine.pair_status(TARGET, ReferenceId::Hmd).is_some(),
        "timeout forgets only the used model"
    );
}

#[test]
fn guarded_loss_starts_without_turning_only_for_a_large_excluded_offset() {
    for (guard_start, displacement, expected) in
        [(1.0, 4.0, true), (0.0, 4.0, false), (1.0, 0.1, false)]
    {
        let mut engine = trained_for(3, guard_start == 1.0);
        for tick in 0..3 {
            let (sample, refs) = frozen(
                START + tick * 100_000,
                Vec3::new(
                    if displacement == 0.1 && tick == 0 {
                        0.6
                    } else {
                        displacement
                    },
                    0.0,
                    0.0,
                ),
                2,
            );
            engine.step(sample, &refs);
        }
        if displacement == 0.1 {
            assert!(
                engine.learning_guard_statistics(TARGET).starts > 0,
                "the small offset must also be tested inside an exclusion interval"
            );
        }
        let (sample, refs) = frozen(START + 300_000, Vec3::new(displacement, 0.0, 0.0), 4);
        let out = engine.step(sample, &refs);
        assert_eq!(has(&out, EventKind::Start, Reason::Guarded), expected);
        if expected {
            assert_eq!(out.phase, Phase::Estimating);
        } else {
            assert!(has(&out, EventKind::Hold, Reason::Still));
        }
    }
}

#[test]
fn runaway_parameters_reject_unsupported_and_nonfinite_values() {
    for (name, accepted, rejected) in [
        (
            "runaway_rule",
            vec!["1", "2", "3"],
            vec!["0", "4", "1.5", "NaN", "inf"],
        ),
        (
            "guard_start",
            vec!["0", "1"],
            vec!["2", "0.5", "NaN", "-inf"],
        ),
        (
            "runaway_far_move_m",
            vec!["0", "0.5"],
            vec!["-1", "NaN", "inf"],
        ),
        (
            "runaway_far_window_s",
            vec!["0.1", "2"],
            vec!["0", "-1", "NaN", "inf"],
        ),
        (
            "runaway_return",
            vec!["0", "1"],
            vec!["2", "0.5", "-1", "NaN", "inf"],
        ),
        (
            "runaway_back_s",
            vec!["0", "4", "6.5"],
            vec!["-1", "NaN", "inf", "-inf"],
        ),
        (
            "runaway_resid_move_m",
            vec!["0", "0.3"],
            vec!["-0.1", "NaN", "inf", "-inf"],
        ),
    ] {
        for value in accepted {
            Params::default().set(name, value).unwrap();
        }
        for value in rejected {
            assert!(
                Params::default().set(name, value).is_err(),
                "{name}={value}"
            );
        }
    }
    assert_eq!(Params::default().guard_start, 1.0);
    let params = Params::default();
    assert_eq!(params.runaway_rule, 1.0);
    assert_eq!(params.runaway_return, 1.0);
    assert_eq!(params.runaway_back_s, 4.0);
    assert_eq!(params.runaway_resid_move_m, 0.5);
}

fn stationary(method: Method, gate: Gate, reference_id: ReferenceId) -> Estimator {
    let mut engine = Estimator::new(Params {
        settle_s: 0.0,
        ready_samples: 10,
        ready_pairs: 2,
        horizon_s: [0.1, 0.2],
        ridge_ready_samples: 10,
        ridge_solve_s: 0.1,
        ..Params::default()
    })
    .unwrap();
    engine.set_method(method);
    engine.set_gate(gate);
    engine.set_calibrated(true, 0);
    engine.set_runaway(true);
    for tick in 0..100 {
        let (sample, mut refs) = frozen(tick * 100_000, Vec3::ZERO, 2);
        let mut reference = *refs.iter_mut().find(|r| r.id == ReferenceId::Hmd).unwrap();
        reference.id = reference_id;
        engine.step(sample, &[reference]);
    }
    assert!(engine.pair_status(TARGET, reference_id).unwrap().ready);
    engine
}

#[test]
fn holding_a_far_tracker_resumes_when_a_trained_reference_returns() {
    let mut engine = stationary(Method::Joint, Gate::Turn, ReferenceId::Left);
    let (sample, refs) = frozen(20_000_000, Vec3::ZERO, 2);
    let hmd = *refs.iter().find(|r| r.id == ReferenceId::Hmd).unwrap();
    engine.step(sample, &[hmd]);
    let (sample, refs) = frozen(20_100_000, Vec3::new(3.0, 0.0, 0.0), 2);
    let hmd = *refs.iter().find(|r| r.id == ReferenceId::Hmd).unwrap();
    let out = engine.step(sample, &[hmd]);
    assert_eq!(out.phase, Phase::Holding);
    assert_eq!(out.state, 1);
    assert!(out.events.iter().any(|e| e.kind == EventKind::Hold));
    assert!(has(&out, EventKind::Runaway, Reason::Far));
    assert!(engine.runaway_active(TARGET));
    let mut holding = engine.clone();
    let (sample, refs) = frozen(20_110_000, Vec3::new(3.0, 0.0, 0.0), 2);
    let mut left = *refs.iter().find(|r| r.id == ReferenceId::Hmd).unwrap();
    left.id = ReferenceId::Left;
    let hmd = *refs.iter().find(|r| r.id == ReferenceId::Hmd).unwrap();
    let resumed = engine.step(sample, &[hmd, left]);
    assert_eq!(resumed.phase, Phase::Runaway);
    assert!(resumed.events.iter().any(|e| e.kind == EventKind::Resume));
    assert_eq!(resumed.position, out.position);
    let (sample, refs) = frozen(31_000_000, Vec3::new(0.8, 0.0, 0.0), 2);
    let hmd = *refs.iter().find(|r| r.id == ReferenceId::Hmd).unwrap();
    let timed_out = holding.step(sample, &[hmd]);
    assert!(has(&timed_out, EventKind::Recover, Reason::Timeout));
    assert!(!timed_out.events.iter().any(|e| e.kind == EventKind::Reset));
    assert!(holding.pair_status(TARGET, ReferenceId::Left).is_some());
}

#[test]
fn runaway_selection_ignores_hold_scores_for_every_gate_and_method() {
    for method in [Method::Joint, Method::Ridge] {
        for gate in [Gate::Score, Gate::Turn] {
            let mut engine = stationary(method, gate, ReferenceId::Hmd);
            let pair = engine.pair_status(TARGET, ReferenceId::Hmd).unwrap();
            assert!(pair.hold_score_m.unwrap() <= pair.score_m.unwrap());
            let mut seen = false;
            for tick in 0..300 {
                let t = tick as f64 * 0.01;
                let (sample, refs) = frozen(
                    20_000_000 + tick * STEP,
                    Vec3::new(0.65 * t * t, 0.0, 0.0),
                    2,
                );
                let hmd = *refs.iter().find(|r| r.id == ReferenceId::Hmd).unwrap();
                let out = engine.step(sample, &[hmd]);
                if out.events.iter().any(|e| e.kind == EventKind::Runaway) {
                    assert_eq!(out.phase, Phase::Runaway, "{method:?}/{gate:?}");
                    seen = true;
                    break;
                }
            }
            assert!(seen);
        }
    }
}

#[test]
fn false_detection_agrees_for_one_second_before_recovery_and_records_output_separation() {
    let mut engine = configured("2");
    let mut detected = None;
    let mut agreed = None;
    let mut max_separation: f64 = 0.0;
    for tick in 0..700 {
        let t = tick as f64 * 0.01;
        let lift = if t < 0.6 {
            0.8 * t / 0.6
        } else if t < 2.6 {
            0.8
        } else if t < 3.2 {
            0.8 * (3.2 - t) / 0.6
        } else {
            0.0
        };
        let (sample, refs) = frozen(START + tick * STEP, Vec3::new(0.0, lift, 0.0), 2);
        let out = engine.step(sample, &refs);
        if has(&out, EventKind::Runaway, Reason::Residual) {
            detected = Some(tick);
        }
        if has(&out, EventKind::Recover, Reason::Agreed) {
            agreed.get_or_insert(tick);
        }
        if detected.is_some() {
            max_separation = max_separation.max((out.position - sample.position).norm());
        }
    }
    assert!(detected.is_some());
    // The camera reaches the model at 3.2s; the threshold is half D_run, so
    // agreement begins while lowering and must persist for a full second.
    assert!(
        agreed.is_some_and(|tick| (390..=430).contains(&tick)),
        "{agreed:?}"
    );
    println!("LE21 false lift maximum output separation: {max_separation:.6} m");
    assert!(max_separation > 0.5 && max_separation <= 0.9);
    assert!(!engine.runaway_active(TARGET));
}

#[test]
fn ordinary_unguarded_losses_keep_output_bits_with_the_default_guard_start() {
    let mut enabled = trained_for(3, true);
    let mut disabled = trained_for(3, false);
    for tick in 0..300 {
        let scene = leg::body(620_000_000 + tick * 100_000);
        for mut sample in scene.samples {
            if sample.dev == TARGET && (50..80).contains(&tick) {
                sample.status = 4;
                sample.state = 1;
            }
            let refs = scene.references_for(
                sample.dev,
                if (50..80).contains(&tick) {
                    &[TARGET]
                } else {
                    &[]
                },
            );
            let a = enabled.step(sample, &refs);
            let b = disabled.step(sample, &refs);
            assert_eq!(
                [a.position.x, a.position.y, a.position.z].map(f64::to_bits),
                [b.position.x, b.position.y, b.position.z].map(f64::to_bits)
            );
            assert_eq!(
                [a.velocity.x, a.velocity.y, a.velocity.z].map(f64::to_bits),
                [b.velocity.x, b.velocity.y, b.velocity.z].map(f64::to_bits)
            );
            assert_eq!(a.state, b.state);
            assert_eq!(a.events, b.events);
        }
    }
    assert_eq!(enabled.learning_guard_statistics(TARGET).starts, 0);
}

#[test]
fn guarded_score_losses_preserve_the_preexisting_selection_and_output_bits() {
    let mut enabled = trained_for(3, true);
    let mut disabled = trained_for(3, false);
    enabled.set_gate(Gate::Score);
    disabled.set_gate(Gate::Score);
    for tick in 0..100 {
        let (sample, refs) = frozen(
            START + tick * STEP,
            Vec3::new(4.0, 0.0, 0.0),
            if tick < 20 { 2 } else { 4 },
        );
        let a = enabled.step(sample, &refs);
        let b = disabled.step(sample, &refs);
        assert_eq!(a, b);
        assert_eq!(
            [a.position.x, a.position.y, a.position.z].map(f64::to_bits),
            [b.position.x, b.position.y, b.position.z].map(f64::to_bits)
        );
    }
    assert!(enabled.learning_guard_statistics(TARGET).starts > 0);
}
